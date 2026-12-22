//! Where every allocation lives, decided for the whole program before
//! anything is counted.
//!
//! Every fast system this compiler is measured against settles at compile time
//! where an object lives and who lets go of it: Rust by ownership, Swift by
//! stack promotion, scriptc by result slots and region groups, bun by
//! points-to and frame allocation. Counting each reference and walking for
//! cycles at run time is what is left for the objects none of that places.
//! This pass is the placing: `docs/plans/memory.md` has the storage classes
//! and the order they arrive in.
//!
//! It reads the MIR after building and inlining, as a graph of which value
//! holds which. Each body is summarised relative to its parameters, what it
//! keeps, what it stores into what, what it answers, so a call is read
//! through its callee's summary at each call site rather than merged across
//! all of them. The summaries are solved optimistically to a fixed point over
//! the call graph. A body is then read once more with its own allocations as
//! the values in question, and the ones nothing outside the body can reach
//! when it returns go in its frame.
//!
//! An object in the frame carries no count, so a cycle through one holds
//! nothing: when the body returns and the frame lets go of what its objects
//! hold, counting frees the rest. That only holds where every cycle passes
//! through a frame object. Objects that hold each other on the heap outlive
//! the frame, and a frame object any of them points at is not placed.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::infer::Analysis;
use crate::mir::*;
use crate::rt::{Answer, Flag, Keeps};

/// A value a body's walk follows: something it was handed, something it
/// built, or the sink everything that outlives the walk ends in.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
enum Node {
    Param(u32),
    /// What a parameter's object holds, as one value: the walk reads into the
    /// caller's objects but does not lay them out.
    ParamInside(u32),
    /// An allocation, by where it was made: `(block, statement)`, with
    /// `usize::MAX` for the result of the block's call.
    Site(BlockId, usize),
    /// What a callee stored inside an allocation, which this walk saw only
    /// as the callee's summary.
    SiteInside(BlockId, usize),
    /// What a callee made at that call and left somewhere other than its
    /// answer, which its summary shows does not hold the answer.
    Made(BlockId, usize),
    Out,
}

impl Node {
    /// The object an interior belongs to, which holds it.
    fn owner(self) -> Option<Node> {
        match self {
            Node::ParamInside(i) => Some(Node::Param(i)),
            Node::SiteInside(b, i) => Some(Node::Site(b, i)),
            _ => None,
        }
    }

    /// Pack `Node` into a collision-free `u64` for fast hashing in `Walk`.
    #[inline]
    fn pack(self) -> u64 {
        match self {
            Node::Out => 0,
            Node::Param(i) => (1u64 << 61) | i as u64,
            Node::ParamInside(i) => (2u64 << 61) | i as u64,
            Node::Site(b, i) => (3u64 << 61) | ((b as u64 & 0x1fff_ffff) << 32) | (i.min(u32::MAX as usize) as u64),
            Node::SiteInside(b, i) => (4u64 << 61) | ((b as u64 & 0x1fff_ffff) << 32) | (i.min(u32::MAX as usize) as u64),
            Node::Made(b, i) => (5u64 << 61) | ((b as u64 & 0x1fff_ffff) << 32) | (i.min(u32::MAX as usize) as u64),
        }
    }

    #[inline]
    fn edge_key(held: Node, holder: Node) -> u128 {
        ((held.pack() as u128) << 64) | (holder.pack() as u128)
    }

    /// What a read out of this object may answer besides what was stored
    /// into it where this walk could see.
    fn inside(self) -> Node {
        match self {
            Node::Param(i) | Node::ParamInside(i) => Node::ParamInside(i),
            Node::Site(b, i) | Node::SiteInside(b, i) => Node::SiteInside(b, i),
            Node::Made(b, i) => Node::Made(b, i),
            Node::Out => Node::Out,
        }
    }
}

/// What a body does with what it is handed.
#[derive(Clone, Default, PartialEq, Debug)]
struct Summary {
    /// Argument `i` outlives the call.
    keeps: Vec<bool>,
    /// Argument `i` is held by argument `j`, or by something `j` holds.
    held_by: Vec<Vec<bool>>,
    /// The answer may be argument `i` or something it holds.
    answers: Vec<bool>,
    /// The answer may be an object the body built (that does not itself
    /// escape globally), which holds argument `i` where `fresh_holds[i]`.
    fresh: bool,
    fresh_holds: Vec<bool>,
    /// The answer may be a globally-reachable object (loaded from a global,
    /// returned from an opaque call, or a fresh allocation that also escaped).
    answers_out: bool,
    /// Argument `i` is left held by objects that hold each other, which can
    /// outlive any frame it is in.
    cyclic: Vec<bool>,
    /// The body leaves an object it made held by argument `i`.
    fills: Vec<bool>,
    /// That object may be the answer itself. Where it is only something
    /// else the body made, a value it caches on its receiver, the answer
    /// stays the caller's alone.
    fills_answer: Vec<bool>,
    /// The body may store into argument `i` a value it cannot name, which
    /// is what a helper's answer is: a frame object handed here may come
    /// back holding something its release has to let go of.
    dirties: Vec<bool>,
    /// The body may change the length of the array argument `i` is, or
    /// write its elements: one packed in a caller's frame cannot grow there,
    /// and one shared with the caller must not change under it.
    grows: Vec<bool>,
}

impl Summary {
    fn unknown(n: usize) -> Summary {
        Summary {
            keeps: vec![true; n],
            held_by: vec![vec![false; n]; n],
            answers: vec![true; n],
            fresh: true,
            fresh_holds: vec![true; n],
            answers_out: true,
            cyclic: vec![true; n],
            fills: vec![true; n],
            fills_answer: vec![true; n],
            dirties: vec![true; n],
            grows: vec![true; n],
        }
    }

    fn empty(n: usize) -> Summary {
        Summary {
            keeps: vec![false; n],
            held_by: vec![vec![false; n]; n],
            answers: vec![false; n],
            fresh: false,
            fresh_holds: vec![false; n],
            answers_out: false,
            cyclic: vec![false; n],
            fills: vec![false; n],
            fills_answer: vec![false; n],
            dirties: vec![false; n],
            grows: vec![false; n],
        }
    }

    fn join(&mut self, o: &Summary) -> bool {
        fn or(a: &mut Vec<bool>, b: &[bool]) -> bool {
            let mut changed = false;
            if a.len() < b.len() {
                a.resize(b.len(), false);
                changed = true;
            }
            for (x, &y) in a.iter_mut().zip(b) {
                if y && !*x {
                    *x = true;
                    changed = true;
                }
            }
            changed
        }
        let mut changed = false;
        changed |= or(&mut self.keeps, &o.keeps);
        changed |= or(&mut self.answers, &o.answers);
        changed |= or(&mut self.fresh_holds, &o.fresh_holds);
        changed |= or(&mut self.cyclic, &o.cyclic);
        changed |= or(&mut self.fills, &o.fills);
        changed |= or(&mut self.fills_answer, &o.fills_answer);
        changed |= or(&mut self.dirties, &o.dirties);
        changed |= or(&mut self.grows, &o.grows);
        if o.fresh && !self.fresh {
            self.fresh = true;
            changed = true;
        }
        if o.answers_out && !self.answers_out {
            self.answers_out = true;
            changed = true;
        }
        if self.held_by.len() < o.held_by.len() {
            self.held_by.resize(o.held_by.len(), Vec::new());
            changed = true;
        }
        for (a, b) in self.held_by.iter_mut().zip(&o.held_by) {
            changed |= or(a, b);
        }
        changed
    }

    fn flag(v: &[bool], i: usize) -> bool {
        v.get(i).copied().unwrap_or(false)
    }
}

/// Pre-joined summary across every witness implementation of a `(view, slot)`
/// `Callee::Bound` dispatch target.
#[derive(Clone, Default)]
struct BoundSummary {
    summary: Summary,
    /// Minimum parameter count across all targets (for `p >= target.len()` checks).
    min_arity: usize,
    /// `true` at `j` iff at least one target has `fills[j] && !fills_answer[j]`,
    /// preserving `Walk::apply`'s `if fills_answer { .. } else if fills { .. }`
    /// semantics across heterogeneous targets.
    fills_non_answer: Vec<bool>,
}

impl BoundSummary {
    fn from_targets(targets: &[String], by_name: &HashMap<String, Summary>) -> Option<Self> {
        if targets.is_empty() {
            return None;
        }
        let mut min_arity = usize::MAX;
        let mut max_arity = 0usize;
        for name in targets {
            let s = by_name.get(name.as_str())?;
            let n = s.keeps.len();
            min_arity = min_arity.min(n);
            max_arity = max_arity.max(n);
        }
        let mut bs = BoundSummary {
            summary: Summary::empty(max_arity),
            min_arity,
            fills_non_answer: vec![false; max_arity],
        };
        for name in targets {
            let s = &by_name[name.as_str()];
            bs.join_one(s);
        }
        Some(bs)
    }

    fn join_one(&mut self, s: &Summary) {
        let max_arity = self.summary.keeps.len();
        self.summary.join(s);
        let n = s.keeps.len();
        // A target with fewer parameters treats indices `n..max_arity` as
        // out-of-bounds (`true`) for `keeps`, `grows`, and `dirties`.
        for i in n..max_arity {
            self.summary.keeps[i] = true;
            self.summary.grows[i] = true;
            self.summary.dirties[i] = true;
        }
        if self.fills_non_answer.len() < n {
            self.fills_non_answer.resize(n, false);
        }
        for (j, slot) in self.fills_non_answer.iter_mut().enumerate().take(n) {
            if !Summary::flag(&s.fills_answer, j) && Summary::flag(&s.fills, j) {
                *slot = true;
            }
        }
    }
}

struct Summaries {
    by_name: HashMap<String, Summary>,
    bound: HashMap<(u32, u32), BoundSummary>,
    virtuals: HashMap<String, HashMap<u32, BoundSummary>>,
}

impl Summaries {
    fn get(&self, name: &str) -> Option<&Summary> {
        self.by_name.get(name)
    }

    fn bound_get(&self, key: &(u32, u32)) -> Option<&BoundSummary> {
        self.bound.get(key)
    }

    fn virtual_get(&self, class: &str, slot: u32) -> Option<&BoundSummary> {
        self.virtuals.get(class).and_then(|slots| slots.get(&slot))
    }

    fn join_body(
        &mut self,
        name: &str,
        new_s: &Summary,
        bound_keys: &[(u32, u32)],
        virtual_keys: &[(String, u32)],
        view: &LayoutView<'_>,
    ) -> bool {
        let cur = self.by_name.get_mut(name).expect("a summary for every body");
        let lost_non_answer = (!bound_keys.is_empty() || !virtual_keys.is_empty())
            && cur.fills.iter().enumerate().any(|(j, &f)| {
                f && !Summary::flag(&cur.fills_answer, j)
                    && Summary::flag(&new_s.fills_answer, j)
            });
        if !cur.join(new_s) {
            return false;
        }
        if !bound_keys.is_empty() {
            if lost_non_answer {
                for &key in bound_keys {
                    if let Some(targets) = view.bound.get(&key) {
                        if let Some(bs) = BoundSummary::from_targets(targets, &self.by_name) {
                            self.bound.insert(key, bs);
                        } else {
                            self.bound.remove(&key);
                        }
                    }
                }
            } else {
                let updated = &self.by_name[name];
                for &key in bound_keys {
                    if let Some(bs) = self.bound.get_mut(&key) {
                        bs.join_one(updated);
                    }
                }
            }
        }
        if !virtual_keys.is_empty() {
            if lost_non_answer {
                for (class, slot) in virtual_keys {
                    if let Some(targets) = view.virtual_targets(class, *slot) {
                        if let Some(bs) = BoundSummary::from_targets(targets, &self.by_name) {
                            self.virtuals.entry(class.clone()).or_default().insert(*slot, bs);
                        } else if let Some(slots) = self.virtuals.get_mut(class) {
                            slots.remove(slot);
                        }
                    }
                }
            } else {
                let updated = &self.by_name[name];
                for (class, slot) in virtual_keys {
                    if let Some(bs) = self.virtuals.get_mut(class).and_then(|m| m.get_mut(slot)) {
                        bs.join_one(updated);
                    }
                }
            }
        }
        true
    }
}

/// One body's walk: what each local may name, and which value holds which.
struct Walk<'x, 'a> {
    body: &'x Body,
    sums: &'x Summaries,
    a: &'x LayoutView<'a>,
    params: HashMap<LocalId, u32>,
    pts: Vec<Vec<Node>>,
    /// Lazily allocated hash sets for locals whose `pts[l]` exceeds 16 nodes.
    pts_set: Vec<Option<HashSet<u64>>>,
    /// Last `pass_id` on which `pts[l]` grew (0 = never).
    pts_ver: Vec<u32>,
    /// Last `pass_id` on which a new edge `(held, holder)` was inserted for `holder.pack()`.
    holder_ver: HashMap<u64, u32>,
    /// Current pass number (1-based).
    pass_id: u32,
    /// RPO block order with pre-filtered active statement indices per block.
    rpo: Vec<(BlockId, Vec<usize>)>,
    edge_keys: HashSet<u128>,
    edges: Vec<(Node, Node)>,
    /// Adjacency indices over `edges` keyed by packed `Node` for O(degree) lookups.
    by_holder: HashMap<u64, Vec<Node>>,
    by_held: HashMap<u64, Vec<Node>>,
    answers: Vec<Node>,
    /// Values a callee left held by a cycle of heap objects.
    cyclic: HashSet<Node>,
    /// True once `edges` exceeds `WALK_EDGE_BUDGET`; callers bail out to their
    /// sound conservative fallback (`Summary::unknown`, no stack/region promotion).
    overflowed: bool,
}

/// Cap on points-to graph edges per body to prevent O(N^2) blowup on massive
/// switch/dispatcher CFGs while remaining 100% sound via conservative fallback.
const WALK_EDGE_BUDGET: usize = 32_768;

fn rvalue_may_act(rv: &RValue) -> bool {
    matches!(
        rv,
        RValue::Use(_)
            | RValue::Load(_)
            | RValue::New { .. }
            | RValue::Array { .. }
            | RValue::Tuple { .. }
            | RValue::Object { .. }
            | RValue::NewCell(_)
            | RValue::Closure { .. }
            | RValue::Cast { .. }
            | RValue::ToBits(_)
            | RValue::FromBits(..)
            | RValue::Unbox(..)
            | RValue::SumGet { .. }
            | RValue::SumRetag { .. }
            | RValue::Recast { .. }
            | RValue::SumNew { .. }
            | RValue::Box(..)
            | RValue::IfaceNew { .. }
            | RValue::ViewOf { .. }
            | RValue::Call { .. }
            | RValue::Member { .. }
            | RValue::NapiFrom(_)
            | RValue::NapiInto(_)
            | RValue::NapiCall(_)
            | RValue::NapiNew(_)
    )
}

fn rvalue_has_side_effect(rv: &RValue) -> bool {
    matches!(
        rv,
        RValue::New { .. }
            | RValue::Array { .. }
            | RValue::Tuple { .. }
            | RValue::Object { .. }
            | RValue::NewCell(_)
            | RValue::Closure { .. }
            | RValue::SumNew { .. }
            | RValue::Box(..)
            | RValue::IfaceNew { .. }
            | RValue::ViewOf { .. }
            | RValue::Recast { .. }
            | RValue::Call { .. }
            | RValue::Member { .. }
            | RValue::NapiFrom(_)
            | RValue::NapiInto(_)
            | RValue::NapiCall(_)
            | RValue::NapiNew(_)
    )
}

impl<'x, 'a> Walk<'x, 'a> {
    fn new(body: &'x Body, sums: &'x Summaries, a: &'x LayoutView<'a>, params: bool) -> Self {
        let mut rpo_blocks = body.rpo();
        // Include unreachable blocks if any exist so behaviour matches iterating `0..blocks.len()`.
        if rpo_blocks.len() < body.blocks.len() {
            let mut seen = vec![false; body.blocks.len()];
            for &b in &rpo_blocks {
                seen[b as usize] = true;
            }
            for (b, was_seen) in seen.iter().enumerate() {
                if !was_seen {
                    rpo_blocks.push(b as BlockId);
                }
            }
        }
        let rpo: Vec<(BlockId, Vec<usize>)> = rpo_blocks
            .into_iter()
            .map(|b| {
                let blk = &body.blocks[b as usize];
                let mut active = Vec::new();
                for (i, st) in blk.stmts.iter().enumerate() {
                    match &st.kind {
                        StmtKind::Assign(place, rv) => {
                            if !rvalue_may_act(rv) {
                                continue;
                            }
                            if matches!(rv, RValue::Use(Operand::Const(_))) {
                                continue;
                            }
                            if let Place::Local(l) = place
                                && scalar(&body.locals[*l as usize])
                                && derived_or_answer(rv)
                                && !rvalue_has_side_effect(rv)
                            {
                                continue;
                            }
                            active.push(i);
                        }
                        StmtKind::Eval(rv) if rvalue_has_side_effect(rv) => active.push(i),
                        _ => {}
                    }
                }
                (b, active)
            })
            .collect();
        let nlocals = body.locals.len();
        let mut w = Walk {
            body,
            sums,
            a,
            params: HashMap::default(),
            pts: vec![Vec::new(); nlocals],
            pts_set: vec![None; nlocals],
            pts_ver: vec![0; nlocals],
            holder_ver: HashMap::default(),
            pass_id: 0,
            rpo,
            edge_keys: HashSet::default(),
            edges: Vec::new(),
            by_holder: HashMap::default(),
            by_held: HashMap::default(),
            answers: Vec::new(),
            cyclic: HashSet::default(),
            overflowed: false,
        };
        if params {
            for (i, &p) in body.params.iter().enumerate() {
                let d = &body.locals[p as usize];
                // Primitive number/boolean parameters hold no heap objects and
                // need no release; seeding them with `Param(i)` would add bogus
                // external-object edges whenever they are stored into a class
                // field (e.g. `this.id = id`), blocking `seal()`.
                if !d.boxed && !d.cell && matches!(d.ty.inner(), crate::ty::Ty::Num | crate::ty::Ty::Bool) {
                    continue;
                }
                w.params.insert(p, i as u32);
                w.pts[p as usize].push(Node::Param(i as u32));
                w.pts_ver[p as usize] = 1;
            }
        }
        w
    }

    #[inline]
    fn pts_of(&self, l: LocalId) -> &[Node] {
        self.pts.get(l as usize).map(Vec::as_slice).unwrap_or_default()
    }

    #[inline]
    fn add_edge(&mut self, held: Node, holder: Node) {
        if self.overflowed {
            return;
        }
        if self.edge_keys.insert(Node::edge_key(held, holder)) {
            if self.edges.len() >= WALK_EDGE_BUDGET {
                self.overflowed = true;
                return;
            }
            self.edges.push((held, holder));
            let hp = holder.pack();
            self.by_holder.entry(hp).or_default().push(held);
            self.by_held.entry(held.pack()).or_default().push(holder);
            if holder != Node::Out {
                self.holder_ver.insert(hp, self.pass_id);
            }
        }
    }

    fn of(&self, o: &Operand) -> Vec<Node> {
        match o.place() {
            Some(p) => self.of_place(p),
            None => Vec::new(),
        }
    }

    fn of_place(&self, p: &Place) -> Vec<Node> {
        match p {
            Place::Local(l) => self.pts_of(*l).to_vec(),
            // A read out of an object is what was stored into it where this
            // walk saw, and its interior for what it did not.
            Place::Field { base, .. } | Place::Index { base, .. } | Place::Cell(base) => {
                let of = self.pts_of(*base);
                if of.is_empty() {
                    return Vec::new();
                }
                let mut v: Vec<Node> = Vec::with_capacity(of.len() * 2);
                let mut seen: Option<HashSet<u64>> = None;
                let mut push_unique = |n: Node| {
                    if let Some(s) = seen.as_mut() {
                        if s.insert(n.pack()) {
                            v.push(n);
                        }
                    } else if !v.contains(&n) {
                        v.push(n);
                        if v.len() > 16 {
                            seen = Some(v.iter().map(|x| x.pack()).collect());
                        }
                    }
                };
                for &o in of {
                    push_unique(o.inside());
                    if o != Node::Out
                        && o.owner().is_none()
                        && let Some(helds) = self.by_holder.get(&o.pack())
                    {
                        for &held in helds {
                            push_unique(held);
                        }
                    }
                }
                v
            }
            // A module binding is reachable from anywhere.
            Place::Global(_) => vec![Node::Out],
        }
    }

    fn point(&mut self, l: LocalId, v: &[Node]) -> bool {
        if v.is_empty() {
            return false;
        }
        for &n in v {
            self.own(n);
        }
        let idx = l as usize;
        let set = &mut self.pts[idx];
        let before = set.len();
        if let Some(hash) = self.pts_set[idx].as_mut() {
            for &n in v {
                if hash.insert(n.pack()) {
                    set.push(n);
                }
            }
        } else {
            for &n in v {
                if !set.contains(&n) {
                    set.push(n);
                    if set.len() > 16 {
                        let hash: HashSet<u64> = set.iter().map(|x| x.pack()).collect();
                        self.pts_set[idx] = Some(hash);
                        break;
                    }
                }
            }
            if let Some(hash) = self.pts_set[idx].as_mut() {
                for &n in v {
                    if hash.insert(n.pack()) {
                        set.push(n);
                    }
                }
            }
        }
        if set.len() != before {
            self.pts_ver[idx] = self.pass_id;
            true
        } else {
            false
        }
    }

    /// An interior is held by its object, and may hold it back: what a
    /// constructor builds inside `this` often points at `this`, so an
    /// interior that leaves takes its object with it.
    #[inline]
    fn own(&mut self, n: Node) {
        if let Some(o) = n.owner() {
            self.add_edge(n, o);
            self.add_edge(o, n);
        }
    }

    fn hold(&mut self, held: &[Node], holders: &[Node]) {
        if held.is_empty() {
            return;
        }
        for &n in held.iter().chain(holders) {
            self.own(n);
        }
        if holders.is_empty() {
            for &h in held {
                self.add_edge(h, Node::Out);
            }
            return;
        }
        for &h in held {
            if self.overflowed {
                return;
            }
            for &holder in holders {
                self.add_edge(h, holder);
                if self.overflowed {
                    return;
                }
            }
        }
    }

    fn leave(&mut self, v: &[Node]) {
        for &h in v {
            self.add_edge(h, Node::Out);
        }
    }

    /// What an rvalue may be, recording what building it holds. `at` names
    /// the allocation if this is one.
    fn rvalue(&mut self, rv: &RValue, at: Node) -> Vec<Node> {
        match rv {
            RValue::Use(o) => self.of(o),
            RValue::Load(p) => self.of_place(p),
            RValue::New { args, .. } => {
                for a in args {
                    let v = self.of(a);
                    self.hold(&v, &[at]);
                }
                vec![at]
            }
            RValue::Array { items, .. } | RValue::Tuple { items, .. } => {
                for a in items {
                    let v = self.of(a);
                    self.hold(&v, &[at]);
                }
                vec![at]
            }
            RValue::Object { fields, spread, .. } => {
                for a in fields {
                    let v = self.of(a);
                    self.hold(&v, &[at]);
                }
                for (o, _) in spread {
                    let v = self.of(o);
                    self.hold(&v, &[at]);
                }
                vec![at]
            }
            RValue::NewCell(o) => {
                let v = self.of(o);
                self.hold(&v, &[at]);
                vec![at]
            }
            RValue::Closure { func, env, .. } => {
                let mut captured: Vec<Node> = Vec::new();
                for a in env {
                    let v = self.of(a);
                    self.hold(&v, &[at]);
                    captured.extend(v);
                }
                // Its body runs wherever it is called, with its environment
                // as its first parameter: one that keeps what it captured,
                // or may answer it to whoever called, has let it out.
                let lets_out = match self.sums.get(func.trim_start_matches('@')) {
                    Some(s) => Summary::flag(&s.keeps, 0) || Summary::flag(&s.answers, 0) || s.keeps.is_empty(),
                    None => true,
                };
                if lets_out {
                    self.leave(&captured);
                }
                vec![at]
            }
            // A value carried in another word is the same value.
            RValue::Cast { val, .. } => self.of(val),
            RValue::ToBits(o) | RValue::FromBits(o, _) | RValue::Unbox(o, _) => self.of(o),
            RValue::SumGet { value, .. } | RValue::SumRetag { value, .. } => self.of(value),
            // A described box or witness is an allocation of its own, which the
            // frame can hold where nothing keeps it. What it wraps it owns, and
            // is released as itself, which a frame object cannot be.
            RValue::SumNew { value: o, slot: crate::ty::SumSlot::Desc, .. }
            | RValue::IfaceNew { value: o, unwrapped: false, .. } => {
                let v = self.of(o);
                self.leave(&v);
                vec![at]
            }
            // An unwrapped witness returns `o` directly (no `TsIface` wrapper
            // An unwrapped `IfaceNew` or Phase-2 zero-instruction `Recast` is a
            // direct pointer alias (no heap allocation), so it aliases `o` rather
            // than creating a new site and leaves `o` on the heap.
            RValue::IfaceNew { value: o, unwrapped: true, .. }
            | RValue::Recast { value: o, .. } => {
                let v = self.of(o);
                self.leave(&v);
                v
            }
            // A box or a sum owns the value it wraps, which a frame object
            // cannot survive.
            RValue::Box(o, _) | RValue::SumNew { value: o, .. } => {
                let v = self.of(o);
                self.leave(&v);
                Vec::new()
            }
            // A view wraps `o` (or returns `o` on same-view hit): if the witness
            // `at` escapes, `o` escapes via `hold(&v, &[at])`; if `o` is a
            // same-frame local `IfaceNew`, `at` sits in `by_held[o]` so `alone(o)`
            // stays false.
            RValue::ViewOf { value: o, .. } => {
                let mut v = self.of(o);
                self.hold(&v, &[at]);
                v.push(at);
                v
            }
            RValue::Call { func, args } => self.call(func, args, at),
            RValue::Member { of, .. } => {
                let v = self.of(of);
                self.leave(&v);
                Vec::new()
            }
            RValue::NapiFrom(b) => {
                let v = self.of(&b.0);
                self.leave(&v);
                Vec::new()
            }
            RValue::NapiInto(b) => {
                let v = self.of(&b.0);
                self.leave(&v);
                Vec::new()
            }
            RValue::NapiCall(b) => {
                for o in std::iter::once(&b.0).chain(std::iter::once(&b.1)).chain(b.2.iter()).chain(std::iter::once(&b.3)) {
                    let v = self.of(o);
                    self.leave(&v);
                }
                Vec::new()
            }
            RValue::NapiNew(b) => {
                for o in std::iter::once(&b.0).chain(b.1.iter()).chain(std::iter::once(&b.2)) {
                    let v = self.of(o);
                    self.leave(&v);
                }
                Vec::new()
            }
            // Everything else answers a number, a boolean, a string or a tag,
            // none of which holds anything this walk follows.
            _ => Vec::new(),
        }
    }

    fn call(&mut self, func: &Callee, args: &[Operand], at: Node) -> Vec<Node> {
        let vals: Vec<Vec<Node>> = args.iter().map(|a| self.of(a)).collect();
        match func {
            // A `.region` variant is verified directly by `seal()` via `s.calls`
            // (keyed by `at`) and `s.handed`, so its answer is the call site `at`
            // rather than `Node::Out`.
            Callee::Static(name) if name.trim_start_matches('@').ends_with(REGION) => vec![at],
            Callee::Static(name) => {
                let Some(s) = self.sums.get(name.trim_start_matches('@')) else {
                    for v in &vals {
                        self.leave(v);
                    }
                    return vec![Node::Out];
                };
                self.apply(s, &vals, at)
            }
            Callee::Runtime(name) => self.runtime(name, &vals, at),
            Callee::Native(sig) => {
                for (i, v) in vals.iter().enumerate() {
                    let nocapture = sig.params.get(i).is_some_and(|p| p.nocapture);
                    if !nocapture {
                        self.leave(v);
                    }
                }
                if sig.ret.is_pointer_param() {
                    let made = match at {
                        Node::Site(b, i) => Node::Made(b, i),
                        other => other.inside(),
                    };
                    vec![made]
                } else {
                    Vec::new()
                }
            }
            Callee::Intrinsic(..) => Vec::new(),
            // Calling a closure keeps neither it nor what it captured: what
            // its body does with those was read where it was made. What it is
            // handed it may keep, and what it returns may be globally reachable.
            Callee::Closure(_) => {
                for v in &vals {
                    self.leave(v);
                }
                vec![Node::Out]
            }
            Callee::Lambda { func, .. } => {
                let bare = func.trim_start_matches('@');
                if let Some(s) = self.sums.get(bare)
                    && let Some(&has_argc) = self.a.lambda_has_argc.get(bare)
                {
                    let user_vals = if has_argc {
                        &vals[..]
                    } else {
                        &vals[..vals.len().saturating_sub(1)]
                    };
                    let mut shifted = Vec::with_capacity(1 + user_vals.len());
                    // Param 0 of a lambda body is `env`: passing `Node::Out` ensures
                    // any store into a captured variable/cell escapes the stored arg.
                    shifted.push(vec![Node::Out]);
                    shifted.extend_from_slice(user_vals);
                    return self.apply(s, &shifted, at);
                }
                for v in &vals {
                    self.leave(v);
                }
                vec![Node::Out]
            }
            Callee::Bound { witness: recv, slot, .. } => {
                if *slot == WitnessTable::ALWAYS_NULL_SLOT {
                    return Vec::new();
                }
                let r = self.of(recv);
                // `Callee::Bound` only loads `witness->data` and `witness->vt[3 + slot]`
                // in the caller and never passes the `TsIface*` wrapper itself to the
                // callee. Partition out local wrapped `IfaceNew` sites so they do not
                // escape merely from being dispatched through; their wrapped `data` was
                // already left in `Walk::rvalue`.
                let is_iface_new = |n: &Node| {
                    matches!(
                        n,
                        Node::Site(b, i)
                            if self
                                .body
                                .blocks
                                .get(*b as usize)
                                .and_then(|blk| blk.stmts.get(*i))
                                .is_some_and(|st| matches!(st.kind, StmtKind::Assign(_, RValue::IfaceNew { unwrapped: false, .. })))
                    )
                };
                let mut other = Vec::new();
                for n in r {
                    if !is_iface_new(&n) {
                        other.push(n);
                    }
                }
                let a = self.a;
                let sums = self.sums;
                if let Some(view) = bound_view(self.body, recv, a)
                    && let Some(bs) = sums.bound_get(&(view, *slot))
                {
                    // `witness->data` may be an already-escaping heap object even when
                    // the witness itself does not escape, so include `Node::Out` at
                    // param 0 so any store into `this` (`held_by[i][0]` / `fills[0]`)
                    // escapes the stored value, while `other` (e.g. a `Param` or
                    // `ViewOf` receiver) only escapes when `bs` actually escapes param 0.
                    let recv_nodes = if other.is_empty() {
                        vec![Node::Out]
                    } else {
                        if !other.contains(&Node::Out) {
                            other.push(Node::Out);
                        }
                        other
                    };
                    let mut bound_vals = Vec::with_capacity(1 + vals.len());
                    bound_vals.push(recv_nodes);
                    bound_vals.extend(vals);
                    return self.apply_bound(bs, &bound_vals, at);
                }
                self.leave(&other);
                for v in &vals {
                    self.leave(v);
                }
                vec![Node::Out]
            }
            Callee::Virtual { recv, class, slot } => {
                if let Some(vs) = self.sums.virtual_get(class, *slot)
                    && !vals.is_empty()
                {
                    // `Callee::Virtual` already carries `this` as `args[0]`; union
                    // `self.of(recv)` into `vals[0]` so both stay in sync.
                    let mut v_vals = vals;
                    for n in self.of(recv) {
                        if !v_vals[0].contains(&n) {
                            v_vals[0].push(n);
                        }
                    }
                    return self.apply_bound(vs, &v_vals, at);
                }
                let r = self.of(recv);
                self.leave(&r);
                for v in &vals {
                    self.leave(v);
                }
                vec![Node::Out]
            }
            Callee::Foreign { ptr: recv, .. } => {
                // A body this walk cannot name: everything handed to it, the
                // receiver included, may be kept, and its answer may be global.
                let r = self.of(recv);
                self.leave(&r);
                for v in &vals {
                    self.leave(v);
                }
                vec![Node::Out]
            }
        }
    }

    fn apply(&mut self, s: &Summary, vals: &[Vec<Node>], at: Node) -> Vec<Node> {
        let n = vals.len();
        let mut answer = Vec::new();
        for i in 0..n {
            if Summary::flag(&s.keeps, i) || i >= s.keeps.len() {
                self.leave(&vals[i]);
            }
            for j in 0..n {
                if s.held_by.get(i).is_some_and(|row| Summary::flag(row, j)) {
                    self.hold(&vals[i], &vals[j]);
                }
            }
            if Summary::flag(&s.cyclic, i) {
                self.cyclic.extend(vals[i].iter().copied());
            }
            if Summary::flag(&s.answers, i) {
                answer.extend(vals[i].iter().copied());
            }
        }
        if s.fresh {
            for (i, v) in vals.iter().enumerate() {
                if Summary::flag(&s.fresh_holds, i) {
                    self.hold(v, &[at]);
                }
            }
            answer.push(at);
        }
        if s.answers_out {
            answer.push(Node::Out);
        }
        // What the callee made and left in an argument: its answer where the
        // summary says so, and otherwise the rest of what it made, which the
        // answer may hold and which does not hold the answer.
        for (j, v) in vals.iter().enumerate() {
            if Summary::flag(&s.fills_answer, j) {
                self.hold(&[at], v);
            } else if Summary::flag(&s.fills, j) {
                let made = match at {
                    Node::Site(b, i) => Node::Made(b, i),
                    other => other.inside(),
                };
                self.hold(&[made], v);
                self.hold(&[made], &[at]);
            }
        }
        answer
    }

    fn apply_bound(&mut self, bs: &BoundSummary, vals: &[Vec<Node>], at: Node) -> Vec<Node> {
        let s = &bs.summary;
        let n = vals.len();
        let mut answer = Vec::new();
        for i in 0..n {
            if Summary::flag(&s.keeps, i) || i >= s.keeps.len() {
                self.leave(&vals[i]);
            }
            for j in 0..n {
                if s.held_by.get(i).is_some_and(|row| Summary::flag(row, j)) {
                    self.hold(&vals[i], &vals[j]);
                }
            }
            if Summary::flag(&s.cyclic, i) {
                self.cyclic.extend(vals[i].iter().copied());
            }
            if Summary::flag(&s.answers, i) {
                for &node in &vals[i] {
                    if !answer.contains(&node) {
                        answer.push(node);
                    }
                }
            }
        }
        if s.fresh {
            for (i, v) in vals.iter().enumerate() {
                if Summary::flag(&s.fresh_holds, i) {
                    self.hold(v, &[at]);
                }
            }
            if !answer.contains(&at) {
                answer.push(at);
            }
        }
        if s.answers_out && !answer.contains(&Node::Out) {
            answer.push(Node::Out);
        }
        for (j, v) in vals.iter().enumerate() {
            if Summary::flag(&s.fills_answer, j) {
                self.hold(&[at], v);
            }
            if Summary::flag(&bs.fills_non_answer, j) {
                let made = match at {
                    Node::Site(b, i) => Node::Made(b, i),
                    other => other.inside(),
                };
                self.hold(&[made], v);
                self.hold(&[made], &[at]);
            }
        }
        answer
    }

    fn runtime(&mut self, name: &str, vals: &[Vec<Node>], at: Node) -> Vec<Node> {
        let Some(r) = crate::rt::find(name) else {
            for v in vals {
                self.leave(v);
            }
            return Vec::new();
        };
        let quiet = r.flags.has(Flag::READONLY) || r.flags.has(Flag::PURE);
        match r.own.keeps {
            Keeps::Any if !quiet => {
                for v in vals {
                    self.leave(v);
                }
            }
            Keeps::Into(which) => {
                let first = vals.first().map(Vec::as_slice).unwrap_or_default();
                for &i in which {
                    if let Some(v) = vals.get(i as usize) {
                        self.hold(v, first);
                    }
                }
            }
            Keeps::Any | Keeps::Nothing => {}
        }
        match r.own.answers {
            Answer::Slot(i) | Answer::Arg(i) => vals.get(i as usize).cloned().unwrap_or_default(),
            Answer::From(i) => {
                if let Some(held) = vals.get(i as usize) {
                    self.hold(held, &[at]);
                }
                vec![at]
            }
            // A container a region could hold is followed as a `Site`; any other
            // fresh heap container returned by a runtime helper (e.g. `ts_array_slice`)
            // is followed as a `Made` node so stores into it still propagate escape
            // when the container itself escapes.
            Answer::Fresh if r.own.region.is_some() => vec![at],
            Answer::Fresh => {
                let made = match at {
                    Node::Site(b, i) => Node::Made(b, i),
                    other => other.inside(),
                };
                vec![made]
            }
        }
    }

    #[inline]
    fn place_changed(&self, p: &Place, prev: u32) -> bool {
        match p {
            Place::Local(l) => self.pts_ver[*l as usize] >= prev,
            Place::Field { base, .. } | Place::Index { base, .. } | Place::Cell(base) => {
                self.pts_ver[*base as usize] >= prev
                    || self.pts_of(*base).iter().any(|o| {
                        *o != Node::Out
                            && o.owner().is_none()
                            && self.holder_ver.get(&o.pack()).copied().unwrap_or(0) >= prev
                    })
            }
            Place::Global(_) => false,
        }
    }

    #[inline]
    fn operand_changed(&self, o: &Operand, prev: u32) -> bool {
        o.place().is_some_and(|p| self.place_changed(p, prev))
    }

    #[inline]
    fn dest_changed(&self, p: &Place, prev: u32) -> bool {
        match p {
            Place::Field { base, .. } | Place::Index { base, .. } | Place::Cell(base) => {
                self.pts_ver[*base as usize] >= prev
            }
            Place::Local(_) | Place::Global(_) => false,
        }
    }

    fn call_changed(&self, func: &Callee, args: &[Operand], prev: u32) -> bool {
        let recv_changed = match func {
            Callee::Virtual { recv, .. } | Callee::Bound { witness: recv, .. } | Callee::Foreign { ptr: recv, .. } => {
                self.operand_changed(recv, prev)
            }
            _ => false,
        };
        recv_changed || args.iter().any(|a| self.operand_changed(a, prev))
    }

    fn rvalue_changed(&self, rv: &RValue, prev: u32) -> bool {
        match rv {
            RValue::Use(o)
            | RValue::NewCell(o)
            | RValue::Cast { val: o, .. }
            | RValue::ToBits(o)
            | RValue::FromBits(o, _)
            | RValue::Unbox(o, _)
            | RValue::SumGet { value: o, .. }
            | RValue::SumRetag { value: o, .. }
            | RValue::Recast { value: o, .. }
            | RValue::SumNew { value: o, .. }
            | RValue::Box(o, _)
            | RValue::IfaceNew { value: o, .. }
            | RValue::ViewOf { value: o, .. }
            | RValue::Member { of: o, .. } => self.operand_changed(o, prev),
            RValue::Load(p) => self.place_changed(p, prev),
            RValue::New { args, .. } | RValue::Array { items: args, .. } | RValue::Tuple { items: args, .. } => {
                args.iter().any(|a| self.operand_changed(a, prev))
            }
            RValue::Object { fields, spread, .. } => {
                fields.iter().any(|a| self.operand_changed(a, prev))
                    || spread.iter().any(|(o, _)| self.operand_changed(o, prev))
            }
            RValue::Closure { env, .. } => env.iter().any(|a| self.operand_changed(a, prev)),
            RValue::Call { func, args } => self.call_changed(func, args, prev),
            RValue::NapiFrom(b) => self.operand_changed(&b.0, prev),
            RValue::NapiInto(b) => self.operand_changed(&b.0, prev),
            RValue::NapiCall(b) => {
                self.operand_changed(&b.0, prev)
                    || self.operand_changed(&b.1, prev)
                    || b.2.iter().any(|o| self.operand_changed(o, prev))
                    || self.operand_changed(&b.3, prev)
            }
            RValue::NapiNew(b) => {
                self.operand_changed(&b.0, prev)
                    || b.1.iter().any(|o| self.operand_changed(o, prev))
                    || self.operand_changed(&b.2, prev)
            }
            _ => false,
        }
    }

    /// One pass over the body. Answers whether any local came to name more.
    fn pass(&mut self) -> bool {
        self.pass_id += 1;
        let incremental = self.pass_id > 1;
        let prev = self.pass_id - 1;
        let edges_before = self.edges.len();
        let mut grew = false;
        let body = self.body;
        let rpo = std::mem::take(&mut self.rpo);
        for &(b, ref active) in &rpo {
            if self.overflowed {
                break;
            }
            let blk = &body.blocks[b as usize];
            for &i in active {
                if self.overflowed {
                    break;
                }
                let st = &blk.stmts[i];
                let at = Node::Site(b, i);
                match &st.kind {
                    StmtKind::Assign(place, rv) => {
                        if incremental && !self.rvalue_changed(rv, prev) && !self.dest_changed(place, prev) {
                            continue;
                        }
                        let mut v = self.rvalue(rv, at);
                        // A number, a boolean or a string read out of an
                        // object, or answered by a call, is not an object and
                        // holds none. A pointer carried as bits is still one.
                        if let Place::Local(l) = place
                            && scalar(&body.locals[*l as usize])
                            && derived_or_answer(rv)
                        {
                            v.clear();
                        }
                        match place {
                            Place::Local(l) => {
                                // A parameter written is a value of the
                                // caller's no longer, so what it holds
                                // afterwards is left alone here.
                                if !self.params.contains_key(l) {
                                    grew |= self.point(*l, &v);
                                } else {
                                    self.leave(&v);
                                }
                            }
                            Place::Field { base, .. } | Place::Index { base, .. } | Place::Cell(base) => {
                                if !v.is_empty() {
                                    let holders = self.pts_of(*base).to_vec();
                                    self.hold(&v, &holders);
                                }
                            }
                            Place::Global(_) => self.leave(&v),
                        }
                    }
                    StmtKind::Eval(rv) => {
                        if incremental && !self.rvalue_changed(rv, prev) {
                            continue;
                        }
                        self.rvalue(rv, at);
                    }
                    StmtKind::Dup(_) | StmtKind::Drop(_) | StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                }
            }
            if self.overflowed {
                break;
            }
            let at = Node::Site(b, usize::MAX);
            match &blk.term {
                Term::Call { func, args, dest, .. } => {
                    if incremental
                        && !self.call_changed(func, args, prev)
                        && !dest.as_ref().is_some_and(|p| self.dest_changed(p, prev))
                    {
                        continue;
                    }
                    let mut v = self.call(func, args, at);
                    if let Some(Place::Local(l)) = dest
                        && scalar(&body.locals[*l as usize])
                    {
                        v.clear();
                    }
                    match dest {
                        Some(Place::Local(l)) if !self.params.contains_key(l) => grew |= self.point(*l, &v),
                        Some(Place::Field { base, .. }) | Some(Place::Index { base, .. }) | Some(Place::Cell(base)) => {
                            if !v.is_empty() {
                                let holders = self.pts_of(*base).to_vec();
                                self.hold(&v, &holders);
                            }
                        }
                        Some(_) => self.leave(&v),
                        None => {}
                    }
                }
                Term::Return(Some(o)) => {
                    if incremental && !self.operand_changed(o, prev) {
                        continue;
                    }
                    let v = self.of(o);
                    for n in v {
                        if !self.answers.contains(&n) {
                            self.answers.push(n);
                        }
                    }
                }
                Term::Throw { value, .. } | Term::Yield { value, .. } => {
                    if incremental && !self.operand_changed(value, prev) {
                        continue;
                    }
                    let v = self.of(value);
                    self.leave(&v);
                }
                Term::Await { promise, dest, .. } => {
                    if incremental
                        && !self.operand_changed(promise, prev)
                        && !dest.as_ref().is_some_and(|p| self.dest_changed(p, prev))
                    {
                        continue;
                    }
                    let v = self.of(promise);
                    self.leave(&v);
                    match dest {
                        Some(Place::Local(l)) if !scalar(&body.locals[*l as usize]) => {
                            if !self.params.contains_key(l) {
                                grew |= self.point(*l, &[Node::Out]);
                            }
                        }
                        Some(Place::Field { base, .. } | Place::Index { base, .. } | Place::Cell(base)) => {
                            let holders = self.pts_of(*base).to_vec();
                            self.hold(&[Node::Out], &holders);
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        self.rpo = rpo;
        grew || self.edges.len() != edges_before
    }

    fn settle(&mut self) {
        for _ in 0..32 {
            if self.overflowed || !self.pass() {
                return;
            }
        }
        if self.overflowed {
            return;
        }
        let all: Vec<Node> = self.pts.iter().flatten().copied().collect();
        self.leave(&all);
    }

    /// Every object this body makes or a callee made for it.
    fn made(&self) -> Vec<Node> {
        let mut out: HashSet<Node> = HashSet::default();
        for v in &self.pts {
            out.extend(v.iter().copied().filter(|n| matches!(n, Node::Site(..) | Node::Made(..))));
        }
        for &(a, b) in &self.edges {
            out.extend([a, b].into_iter().filter(|n| matches!(n, Node::Site(..) | Node::Made(..))));
        }
        out.extend(self.answers.iter().copied().filter(|n| matches!(n, Node::Site(..))));
        let mut v: Vec<Node> = out.into_iter().collect();
        v.sort();
        v
    }

    /// Everything held, through any chain, by what has left.
    fn gone(&self) -> HashSet<Node> {
        let mut out: HashSet<Node> = HashSet::default();
        out.insert(Node::Out);
        let mut work = vec![Node::Out];
        while let Some(n) = work.pop() {
            for &h in self.by_holder.get(&n.pack()).map(Vec::as_slice).unwrap_or_default() {
                if out.insert(h) {
                    work.push(h);
                }
            }
        }
        out
    }

    /// All nodes (packed) that are held, through any chain, by any node in `targets`.
    fn reached_by(&self, targets: &[Node]) -> HashSet<u64> {
        let mut out: HashSet<u64> = HashSet::default();
        let mut work: Vec<Node> = Vec::with_capacity(targets.len());
        for &t in targets {
            if out.insert(t.pack()) {
                work.push(t);
            }
        }
        while let Some(n) = work.pop() {
            if let Some(helds) = self.by_holder.get(&n.pack()) {
                for &h in helds {
                    if out.insert(h.pack()) {
                        work.push(h);
                    }
                }
            }
        }
        out
    }

    /// Whether `from` is held, through any chain, by `to`.
    fn reaches(&self, from: Node, to: Node) -> bool {
        let mut seen: HashSet<u64> = HashSet::default();
        let mut work = vec![from];
        while let Some(n) = work.pop() {
            if n == to {
                return true;
            }
            if !seen.insert(n.pack()) {
                continue;
            }
            if let Some(holders) = self.by_held.get(&n.pack()) {
                work.extend(holders.iter().copied());
            }
        }
        false
    }

    /// Whether anything `n` holds holds `n` in turn.
    /// An object's link to its own interior is not a holding of it for
    /// this question: what the interior lets out is `gone`'s to answer.
    fn reaches_back(&self, n: Node) -> bool {
        let inner = n.inside();
        self.edge_keys.contains(&Node::edge_key(n, n))
            || self
                .by_holder
                .get(&n.pack())
                .is_some_and(|helds| helds.iter().any(|&held| held != n && held != inner && self.reaches_outside(n, held, inner)))
    }

    /// `reaches`, not through `n`'s own interior.
    fn reaches_outside(&self, from: Node, to: Node, skip: Node) -> bool {
        let mut seen: HashSet<u64> = HashSet::default();
        let mut work = vec![from];
        while let Some(m) = work.pop() {
            if m == to {
                return true;
            }
            if m == skip || !seen.insert(m.pack()) {
                continue;
            }
            if let Some(holders) = self.by_held.get(&m.pack()) {
                work.extend(holders.iter().copied());
            }
        }
        false
    }

    /// What may outlive the frame though nothing outside holds it: heap
    /// objects on a cycle no frame object breaks, whatever such a cycle
    /// holds, and what a callee left held by one.
    fn outliving(&self, framed: &HashSet<Node>) -> HashSet<Node> {
        let heap = |n: &Node| matches!(n, Node::Site(..) | Node::Made(..)) && !framed.contains(n);
        let mut nodes: Vec<Node> = Vec::new();
        let mut idx_of: HashMap<Node, usize> = HashMap::default();
        for &(held, holder) in &self.edges {
            if heap(&held) && heap(&holder) {
                for n in [held, holder] {
                    idx_of.entry(n).or_insert_with(|| {
                        let id = nodes.len();
                        nodes.push(n);
                        id
                    });
                }
            }
        }
        let mut out: HashSet<Node> = HashSet::default();
        if !nodes.is_empty() {
            let mut adj: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
            for &(held, holder) in &self.edges {
                if let (Some(&u), Some(&v)) = (idx_of.get(&held), idx_of.get(&holder)) {
                    adj[u].push(v);
                }
            }
            // O(V + E) iterative Tarjan SCC to find every heap node on a cycle.
            let n = nodes.len();
            let mut index = vec![usize::MAX; n];
            let mut low = vec![0usize; n];
            let mut on_stack = vec![false; n];
            let mut tarjan_stack: Vec<usize> = Vec::new();
            let mut call_stack: Vec<(usize, usize)> = Vec::new();
            let mut next_idx = 0usize;
            for start in 0..n {
                if index[start] != usize::MAX {
                    continue;
                }
                index[start] = next_idx;
                low[start] = next_idx;
                next_idx += 1;
                tarjan_stack.push(start);
                on_stack[start] = true;
                call_stack.push((start, 0));
                while let Some((v, ei)) = call_stack.last_mut() {
                    let v = *v;
                    if *ei < adj[v].len() {
                        let w = adj[v][*ei];
                        *ei += 1;
                        if index[w] == usize::MAX {
                            index[w] = next_idx;
                            low[w] = next_idx;
                            next_idx += 1;
                            tarjan_stack.push(w);
                            on_stack[w] = true;
                            call_stack.push((w, 0));
                        } else if on_stack[w] {
                            low[v] = low[v].min(index[w]);
                        }
                    } else {
                        if low[v] == index[v] {
                            let mut comp: Vec<usize> = Vec::new();
                            while let Some(w) = tarjan_stack.pop() {
                                on_stack[w] = false;
                                comp.push(w);
                                if w == v {
                                    break;
                                }
                            }
                            if comp.len() > 1 || adj[v].contains(&v) {
                                for u in comp {
                                    out.insert(nodes[u]);
                                }
                            }
                        }
                        call_stack.pop();
                        if let Some((parent, _)) = call_stack.last() {
                            low[*parent] = low[*parent].min(low[v]);
                        }
                    }
                }
            }
        }
        out.extend(self.cyclic.iter().copied());
        if out.is_empty() {
            return out;
        }
        let mut work: Vec<Node> = out.iter().copied().collect();
        while let Some(n) = work.pop() {
            if let Some(helds) = self.by_holder.get(&n.pack()) {
                for &h in helds {
                    if out.insert(h) {
                        work.push(h);
                    }
                }
            }
        }
        out
    }
}

/// A read out of an object, or a call's answer: what a value of a scalar type
/// assigned from one names nothing.
fn derived_or_answer(rv: &RValue) -> bool {
    match rv {
        RValue::Load(p) | RValue::Use(Operand::Copy(p) | Operand::Move(p)) => {
            matches!(p, Place::Field { .. } | Place::Index { .. } | Place::Cell(_))
        }
        RValue::Call { .. } => true,
        _ => false,
    }
}

/// Whether a value of this type can be one of the objects this pass
/// follows, or hold one. A string or a bigint is counted and holds nothing.
fn objectish(ty: &crate::ty::Ty) -> bool {
    crate::mir::rc_managed(ty) && !matches!(ty.inner(), crate::ty::Ty::Str | crate::ty::Ty::BigInt)
}

/// A local that can name none of this pass's objects. A slot a runtime
/// helper handed back points into one, whatever its element is.
fn scalar(d: &LocalDecl) -> bool {
    !objectish(&d.ty) && !d.boxed && !d.cell
}

/// A body whose locals live in a coroutine frame or whose frame is not one a
/// summary can describe.
fn opaque(body: &Body) -> bool {
    body.coroutine.is_some() || body.is_async || body.is_generator
}

/// Whether this body has already been split into a coroutine state machine.
fn already_split(body: &Body) -> bool {
    body.coroutine.as_ref().is_some_and(|c| c.state_slot.is_some())
        || body.blocks.iter().any(|blk| matches!(blk.term, Term::Park))
}

/// Locals whose values must survive a coroutine suspension (`Term::Yield` or
/// `Term::Await`), so nothing they name or hold can live on the C stack frame.
fn suspended_locals(body: &Body) -> Vec<LocalId> {
    let suspends: Vec<BlockId> = (0..body.blocks.len() as BlockId)
        .filter(|&b| matches!(body.blocks[b as usize].term, Term::Yield { .. } | Term::Await { .. }))
        .collect();
    if suspends.is_empty() {
        return Vec::new();
    }
    let live_out = crate::mir::live_out_sets(body);
    let mut seen: HashSet<LocalId> = HashSet::default();
    for b in suspends {
        if let Some(live) = live_out.get(&b) {
            seen.extend(live.iter().copied());
        }
        if let Term::Await { dest: Some(dest), .. } = &body.blocks[b as usize].term {
            match dest {
                Place::Field { base, .. } | Place::Cell(base) => {
                    seen.insert(*base);
                }
                Place::Index { base, index } => {
                    seen.insert(*base);
                    if let Some(l) = index.local() {
                        seen.insert(l);
                    }
                }
                Place::Local(_) | Place::Global(_) => {}
            }
        }
    }
    let mut out: Vec<LocalId> = seen.into_iter().collect();
    out.sort_unstable();
    out
}

/// Closed-world dispatch targets for `Callee::Bound`, keyed by `(view_id, slot)`.
///
/// Maps each resolved interface slot to the bare names of all live witness-table
/// entry bodies reachable at runtime. Slots absent from this map (unknown or
/// missing entry, empty target list, or `WitnessTable::ALWAYS_NULL_SLOT`) are
/// treated conservatively as opaque.
type BoundTargets = HashMap<(u32, u32), Vec<String>>;

fn build_bound_targets(
    bodies: &[Body],
    witnesses: &std::collections::BTreeMap<String, WitnessTable>,
) -> BoundTargets {
    if witnesses.is_empty() {
        return HashMap::default();
    }
    let known_bodies: HashSet<&str> = bodies.iter().map(|b| b.name.as_str()).collect();
    let mut targets: BoundTargets = HashMap::default();
    let mut opaque_slots: HashSet<(u32, u32)> = HashSet::default();
    let mut opaque_all_views: HashSet<u32> = HashSet::default();

    for table in witnesses.values() {
        let Some(view) = table.view else {
            for (slot, entry) in table.entries.iter().chain(&table.properties).enumerate() {
                if entry.is_some() {
                    opaque_all_views.insert(slot as u32);
                }
            }
            continue;
        };
        for (slot, entry) in table.entries.iter().chain(&table.properties).enumerate() {
            let Some(fn_name) = entry.as_deref() else {
                continue;
            };
            let slot = slot as u32;
            let bare = fn_name.trim_start_matches('@');
            if !known_bodies.contains(bare) {
                opaque_slots.insert((view, slot));
                continue;
            }
            targets.entry((view, slot)).or_default().push(bare.to_string());
        }
    }

    targets.retain(|&(view, slot), list| {
        !opaque_slots.contains(&(view, slot))
            && !opaque_all_views.contains(&slot)
            && !list.is_empty()
    });
    for list in targets.values_mut() {
        list.sort_unstable();
        list.dedup();
    }
    targets
}

/// Interface view ID carried by a `Callee::Bound` witness operand, if statically
/// typed as `Ty::Iface(v)` (including optional `Ty::Opt`).
fn bound_view(body: &Body, witness: &Operand, a: &LayoutView<'_>) -> Option<u32> {
    use crate::ty::Ty;
    let ty = match witness {
        Operand::Copy(p) | Operand::Move(p) => match p {
            Place::Local(l) | Place::Cell(l) => body.locals.get(*l as usize).map(|d| &d.ty),
            Place::Field { owner, index, .. } => {
                let i = *index as usize;
                match owner {
                    FieldOwner::Class(c) => a.classes.get(c)?.fields.get(i).map(|f| &f.ty),
                    FieldOwner::Shape(s) | FieldOwner::Tuple(s) => {
                        a.shapes.get(*s as usize)?.fields.get(i).map(|f| &f.ty)
                    }
                    _ => None,
                }
            }
            Place::Index { base, .. } => match body.locals.get(*base as usize).map(|d| d.ty.inner()) {
                Some(Ty::Array(e) | Ty::Dict(e)) => Some(e.as_ref()),
                _ => None,
            },
            Place::Global(_) => None,
        },
        _ => None,
    }?;
    match ty.inner() {
        Ty::Iface(v) => Some(*v),
        _ => None,
    }
}

/// Closed-world dispatch targets for `Callee::Virtual`, keyed by
/// `class -> (vtable_slot -> bare body names)`.
///
/// Mirrors `BoundTargets`: vtable slots start at index 2 (slots 0 and 1 are
/// release and finaliser). Any slot with an unbuilt or missing concrete
/// implementation is omitted and treated conservatively as opaque.
type VirtualTargets = HashMap<String, HashMap<u32, Vec<String>>>;

fn build_virtual_targets(a: &Analysis, bodies: &[Body]) -> VirtualTargets {
    if a.classes.is_empty() {
        return HashMap::default();
    }
    let known_bodies: HashSet<&str> = bodies.iter().map(|b| b.name.as_str()).collect();
    let mut targets: VirtualTargets = HashMap::default();

    for (class, info) in &a.classes {
        if info.vslots.is_empty() {
            continue;
        }
        let subs: Vec<&String> = a
            .class_order
            .iter()
            .filter(|k| crate::infer::Infer::derives_from(a, k, class))
            .collect();
        if subs.is_empty() {
            continue;
        }
        let mut class_slots: HashMap<u32, Vec<String>> = HashMap::default();
        for (idx, vslot) in info.vslots.iter().enumerate() {
            let any_instantiated = subs.iter().any(|k| {
                a.instantiated.contains(*k)
                    && a.classes.get(*k).is_some_and(|c| !c.abstract_members.contains(vslot))
            });
            let mut list: Vec<String> = Vec::new();
            let mut complete = true;
            for &k in &subs {
                if any_instantiated && !a.instantiated.contains(k) {
                    continue;
                }
                if a.classes.get(k).is_some_and(|c| c.abstract_members.contains(vslot)) {
                    continue;
                }
                let Some(sym) = a.slot_impl(k, vslot) else {
                    complete = false;
                    break;
                };
                let bare = sym.trim_start_matches('@');
                if !known_bodies.contains(bare) {
                    complete = false;
                    break;
                }
                list.push(bare.to_string());
            }
            if complete && !list.is_empty() {
                list.sort_unstable();
                list.dedup();
                // Vtable slots 0 and 1 are release and finaliser; methods start at 2.
                class_slots.insert(idx as u32 + 2, list);
            }
        }
        if !class_slots.is_empty() {
            targets.insert(class.clone(), class_slots);
        }
    }
    targets
}

/// Immutable `Sync` projection of the `Analysis` fields read during storage
/// planning so per-body summary, placement, and region walks can run in
/// parallel across CPU cores without any `unsafe`.
struct LayoutView<'a> {
    classes: &'a HashMap<String, crate::infer::ClassInfo>,
    shapes: &'a [crate::infer::Shape],
    slot_shapes: Vec<bool>,
    slot_classes: HashSet<&'a str>,
    bound: BoundTargets,
    virtuals: VirtualTargets,
    /// For every lambda body (`body.env_shape.is_some()`), whether its `params`
    /// ends with `argc` (`body.argc.is_some()`).
    lambda_has_argc: HashMap<String, bool>,
}

impl<'a> LayoutView<'a> {
    fn new(
        a: &'a Analysis,
        bodies: &[Body],
        witnesses: &std::collections::BTreeMap<String, WitnessTable>,
    ) -> Self {
        let mut union_shapes: HashSet<u32> = HashSet::default();
        let mut union_classes: HashSet<&'a str> = HashSet::default();
        for u in &a.unions {
            for (_, m) in &u.members {
                match m {
                    FieldOwner::Shape(i) => {
                        union_shapes.insert(*i);
                    }
                    FieldOwner::Class(c) => {
                        union_classes.insert(c.as_str());
                    }
                    _ => {}
                }
            }
        }
        let mut widened_shapes: HashSet<u32> = HashSet::default();
        for (&narrow, widers) in &a.widened {
            widened_shapes.insert(narrow);
            widened_shapes.extend(widers.iter().copied());
        }
        let slot_shapes: Vec<bool> = a
            .shapes
            .iter()
            .enumerate()
            .map(|(idx, sh)| {
                let i = idx as u32;
                !sh.open
                    && sh.key_orders.len() <= 1
                    && crate::infer::shape_presence_words(a, i) == 0
                    && !widened_shapes.contains(&i)
                    && !union_shapes.contains(&i)
            })
            .collect();
        let slot_classes: HashSet<&'a str> = a
            .classes
            .iter()
            .filter(|(c, info)| {
                info.presence_words == 0 && !info.open
                    && crate::infer::Infer::native_of(a, c).is_none()
                    && !union_classes.contains(c.as_str())
            })
            .map(|(c, _)| c.as_str())
            .collect();
        let bound = build_bound_targets(bodies, witnesses);
        let virtuals = build_virtual_targets(a, bodies);
        let lambda_has_argc: HashMap<String, bool> = bodies
            .iter()
            .filter(|b| b.env_shape.is_some())
            .map(|b| (b.name.clone(), b.argc.is_some()))
            .collect();
        Self {
            classes: &a.classes,
            shapes: &a.shapes,
            slot_shapes,
            slot_classes,
            bound,
            virtuals,
            lambda_has_argc,
        }
    }

    fn virtual_targets(&self, class: &str, slot: u32) -> Option<&[String]> {
        self.virtuals.get(class).and_then(|m| m.get(&slot)).map(Vec::as_slice)
    }
}

fn place_mentions_local(p: &Place, target: LocalId) -> bool {
    match p {
        Place::Local(l) | Place::Cell(l) | Place::Field { base: l, .. } => *l == target,
        Place::Index { base, index } => *base == target || index.local() == Some(target),
        Place::Global(_) => false,
    }
}

fn operand_mentions_local(o: &Operand, target: LocalId) -> bool {
    o.place().is_some_and(|p| place_mentions_local(p, target))
}

/// Conservative summary for an opaque or edge-budget-overflowed body, refined
/// by a linear scan over `body.blocks` for array parameters that are strictly
/// read-only (`RValue::Len` and element loads) and `Ty::Iface` parameters that
/// are only read via non-escaping `Callee::Bound` dispatch, identity checks, or
/// null checks.
fn unknown_with_readonly_params(body: &Body, sums: &Summaries, a: &LayoutView<'_>) -> Summary {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ReadonlyKind {
        Array,
        Iface,
    }

    let n = body.params.len();
    let mut s = Summary::unknown(n);
    let suspended: HashSet<LocalId> = if opaque(body) {
        suspended_locals(body).into_iter().collect()
    } else {
        HashSet::default()
    };
    let readonly: Vec<(usize, LocalId, ReadonlyKind)> = body
        .params
        .iter()
        .enumerate()
        .filter_map(|(i, &p)| {
            let d = &body.locals[p as usize];
            if d.boxed || d.cell {
                return None;
            }
            if matches!(d.ty, crate::ty::Ty::Array(_)) {
                return Some((i, p, ReadonlyKind::Array));
            }
            if matches!(d.ty.inner(), crate::ty::Ty::Iface(_))
                && !body.is_generator
                && !suspended.contains(&p)
            {
                return Some((i, p, ReadonlyKind::Iface));
            }
            None
        })
        .collect();
    if readonly.is_empty() {
        return s;
    }

    let bound_recv_readonly = |witness: &Operand, slot: u32, args: &[Operand], p: LocalId| -> bool {
        if !matches!(witness, Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)) if *src == p) {
            return false;
        }
        if args.iter().any(|arg| operand_mentions_local(arg, p)) {
            return false;
        }
        if slot == WitnessTable::ALWAYS_NULL_SLOT {
            return true;
        }
        let Some(view) = bound_view(body, witness, a) else {
            return false;
        };
        let Some(bs) = sums.bound_get(&(view, slot)) else {
            return false;
        };
        bs.min_arity > 0
            && !Summary::flag(&bs.summary.keeps, 0)
            && !Summary::flag(&bs.summary.answers, 0)
            && !Summary::flag(&bs.summary.cyclic, 0)
            && !Summary::flag(&bs.summary.fresh_holds, 0)
            && !bs.summary.held_by.first().is_some_and(|row| row.iter().any(|&b| b))
    };

    let mut ok = vec![true; readonly.len()];
    for blk in &body.blocks {
        for st in &blk.stmts {
            if matches!(st.kind, StmtKind::StorageLive(_) | StmtKind::StorageDead(_)) {
                continue;
            }
            let (reads, write) = crate::mir::statement_effects(&st.kind);
            for (k, &(_, p, kind)) in readonly.iter().enumerate() {
                if !ok[k] {
                    continue;
                }
                if write == Some(p) {
                    ok[k] = false;
                    continue;
                }
                if !reads.contains(&p) {
                    continue;
                }
                let allowed = match kind {
                    ReadonlyKind::Array => match &st.kind {
                        StmtKind::Assign(
                            Place::Local(_),
                            RValue::Len(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))),
                        ) => *src == p,
                        StmtKind::Assign(
                            Place::Local(_),
                            RValue::Load(Place::Index { base, index }),
                        ) => *base == p && !operand_mentions_local(index, p),
                        _ => false,
                    },
                    ReadonlyKind::Iface => match &st.kind {
                        StmtKind::Assign(
                            Place::Local(_),
                            RValue::IfaceIdentity(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))),
                        )
                        | StmtKind::Eval(RValue::IfaceIdentity(
                            Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                        )) => *src == p,
                        StmtKind::Assign(
                            Place::Local(_),
                            RValue::Call { func: Callee::Runtime("ts_iface_is_wrapped" | "ts_iface_identity"), args },
                        )
                        | StmtKind::Eval(RValue::Call {
                            func: Callee::Runtime("ts_iface_is_wrapped" | "ts_iface_identity"),
                            args,
                        }) => args.iter().all(|arg| {
                            !operand_mentions_local(arg, p)
                                || matches!(arg, Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)) if *src == p)
                        }),
                        StmtKind::Assign(
                            Place::Local(_),
                            RValue::Call { func: Callee::Bound { witness, slot, .. }, args },
                        )
                        | StmtKind::Eval(RValue::Call { func: Callee::Bound { witness, slot, .. }, args }) => {
                            bound_recv_readonly(witness, *slot, args, p)
                        }
                        StmtKind::Assign(
                            Place::Local(_),
                            RValue::Binary(BinOp::Eq | BinOp::Ne, lhs, rhs),
                        ) => {
                            let ok_side = |o: &Operand| {
                                matches!(o, Operand::Const(_))
                                    || matches!(o, Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)) if *src == p)
                            };
                            ok_side(lhs) && ok_side(rhs)
                        }
                        _ => false,
                    },
                };
                if !allowed {
                    ok[k] = false;
                }
            }
        }
        let treads = crate::mir::terminator_reads(&blk.term);
        let twrite = crate::mir::terminator_writes(&blk.term);
        for (k, &(_, p, kind)) in readonly.iter().enumerate() {
            if !ok[k] {
                continue;
            }
            if twrite == Some(p) {
                ok[k] = false;
                continue;
            }
            if !treads.contains(&p) {
                continue;
            }
            let allowed = match (kind, &blk.term) {
                (
                    ReadonlyKind::Iface,
                    Term::Call {
                        func: Callee::Runtime("ts_iface_is_wrapped" | "ts_iface_identity"),
                        args,
                        dest,
                        ..
                    },
                ) => {
                    dest.as_ref().is_none_or(|d| !place_mentions_local(d, p))
                        && args.iter().all(|arg| {
                            !operand_mentions_local(arg, p)
                                || matches!(arg, Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)) if *src == p)
                        })
                }
                (
                    ReadonlyKind::Iface,
                    Term::Call { func: Callee::Bound { witness, slot, .. }, args, dest, .. },
                ) => {
                    dest.as_ref().is_none_or(|d| !place_mentions_local(d, p))
                        && bound_recv_readonly(witness, *slot, args, p)
                }
                _ => false,
            };
            if !allowed {
                ok[k] = false;
            }
        }
    }
    for (k, &(i, _, _)) in readonly.iter().enumerate() {
        if ok[k] {
            s.keeps[i] = false;
            s.grows[i] = false;
            s.dirties[i] = false;
            s.fills[i] = false;
            s.fills_answer[i] = false;
            s.cyclic[i] = false;
            s.answers[i] = false;
            s.fresh_holds[i] = false;
            for row in &mut s.held_by {
                if i < row.len() {
                    row[i] = false;
                }
            }
            s.held_by[i].fill(false);
        }
    }
    s
}

fn summarise(body: &Body, sums: &Summaries, a: &LayoutView<'_>) -> Summary {
    let n = body.params.len();
    if opaque(body) {
        return unknown_with_readonly_params(body, sums, a);
    }
    let mut w = Walk::new(body, sums, a, true);
    w.settle();
    if w.overflowed {
        return unknown_with_readonly_params(body, sums, a);
    }
    let gone = w.gone();
    let outliving = w.outliving(&HashSet::default());
    let mut s = Summary::empty(n);
    let made: Vec<Node> = w.made();
    let fresh: Vec<Node> = w
        .answers
        .iter()
        .copied()
        .filter(|a| matches!(a, Node::Site(..)) && !gone.contains(a))
        .collect();
    s.fresh = !fresh.is_empty();
    s.answers_out = w.answers.iter().any(|a| gone.contains(a));
    let ans_reach = w.reached_by(&w.answers);
    let fresh_reach = if fresh.is_empty() { HashSet::default() } else { w.reached_by(&fresh) };
    for i in 0..n {
        let me = Node::Param(i as u32);
        s.keeps[i] = gone.contains(&me);
        s.answers[i] = ans_reach.contains(&me.pack());
        s.cyclic[i] = outliving.contains(&me);
        s.fresh_holds[i] = fresh_reach.contains(&me.pack());
    }
    for j in 0..n {
        let param_j = Node::Param(j as u32);
        let held_by_j = w.reached_by(&[param_j]);
        let holder = &body.locals[body.params[j] as usize].ty;
        if objectish(holder) {
            for i in 0..n {
                if i != j && held_by_j.contains(&Node::Param(i as u32).pack()) {
                    s.held_by[i][j] = true;
                }
            }
        }
        s.fills[j] = made.iter().any(|&m| held_by_j.contains(&m.pack()));
        s.fills_answer[j] = fresh.iter().any(|&f| held_by_j.contains(&f.pack()));
    }
    for at in dirtied(body, &w, sums, a) {
        if let Node::Param(j) | Node::ParamInside(j) = at
            && let Some(d) = s.dirties.get_mut(j as usize)
        {
            *d = true;
        }
    }
    for at in grown(body, &w, sums, a) {
        if let Node::Param(j) = at
            && let Some(g) = s.grows.get_mut(j as usize)
        {
            *g = true;
        }
    }
    s
}

/// The arrays this body may resize or write the elements of: an index
/// store, a helper that touches what it is handed, a callee that does.
fn grown(body: &Body, w: &Walk<'_, '_>, sums: &Summaries, a: &LayoutView<'_>) -> HashSet<Node> {
    let arrayish = |o: &Operand| match o {
        Operand::Const(_) => false,
        _ => o.local().is_none_or(|l| {
            let d = &body.locals[l as usize];
            objectish(&d.ty) || d.boxed
        }),
    };
    let mut out: HashSet<Node> = HashSet::default();
    let visit = |func: &Callee, args: &[Operand], out: &mut HashSet<Node>| {
        let handed = |which: &dyn Fn(usize) -> bool, out: &mut HashSet<Node>| {
            for (j, a) in args.iter().enumerate() {
                if which(j) && arrayish(a) {
                    out.extend(w.of(a));
                }
            }
        };
        match func {
            Callee::Static(name) => match sums.get(name.trim_start_matches('@')) {
                Some(s) => handed(&|j| Summary::flag(&s.grows, j), out),
                None => handed(&|_| true, out),
            },
            Callee::Runtime(name) => {
                let quiet = crate::rt::find(name).is_some_and(|r| {
                    matches!(r.own.contents, crate::rt::Contents::Untouched)
                        || r.flags.has(Flag::READONLY)
                        || r.flags.has(Flag::PURE)
                });
                if !quiet {
                    handed(&|_| true, out);
                }
            }
            Callee::Native(sig) => {
                let quiet = sig.flags.has(crate::ty::NativeFlags::PURE)
                    || sig.flags.has(crate::ty::NativeFlags::READONLY)
                    || (sig.flags.has(crate::ty::NativeFlags::NO_CALLBACKS)
                        && sig.params.iter().all(|p| !matches!(
                            p.ty,
                            crate::ty::NativeType::TsStrArray | crate::ty::NativeType::TsNumArray
                        )));
                if !quiet {
                    handed(&|_| true, out);
                }
            }
            Callee::Lambda { func, .. } => {
                let bare = func.trim_start_matches('@');
                if let Some(s) = sums.get(bare)
                    && let Some(&has_argc) = a.lambda_has_argc.get(bare)
                {
                    let user_len = if has_argc { args.len() } else { args.len().saturating_sub(1) };
                    handed(
                        &|j| {
                            j < user_len
                                && (j + 1 >= s.grows.len() || Summary::flag(&s.grows, j + 1))
                        },
                        out,
                    );
                } else {
                    handed(&|_| true, out);
                }
            }
            Callee::Virtual { recv, class, slot } => {
                if let Some(vs) = sums.virtual_get(class, *slot) {
                    if (vs.min_arity == 0 || Summary::flag(&vs.summary.grows, 0)) && arrayish(recv) {
                        out.extend(w.of(recv));
                    }
                    handed(
                        &|j| j >= vs.summary.grows.len() || Summary::flag(&vs.summary.grows, j),
                        out,
                    );
                } else {
                    if arrayish(recv) {
                        out.extend(w.of(recv));
                    }
                    handed(&|_| true, out);
                }
            }
            Callee::Bound { witness, slot, .. } => {
                if *slot == WitnessTable::ALWAYS_NULL_SLOT {
                    return;
                }
                if let Some(view) = bound_view(body, witness, a)
                    && let Some(bs) = sums.bound_get(&(view, *slot))
                {
                    if (bs.min_arity == 0 || Summary::flag(&bs.summary.grows, 0)) && arrayish(witness) {
                        out.extend(w.of(witness));
                    }
                    handed(
                        &|j| j + 1 >= bs.summary.grows.len() || Summary::flag(&bs.summary.grows, j + 1),
                        out,
                    );
                } else {
                    if arrayish(witness) {
                        out.extend(w.of(witness));
                    }
                    handed(&|_| true, out);
                }
            }
            Callee::Intrinsic(..) => {}
            _ => handed(&|_| true, out),
        }
    };
    for blk in &body.blocks {
        for st in &blk.stmts {
            match &st.kind {
                StmtKind::Assign(place, rv) => {
                    if let Place::Index { base, .. } | Place::Cell(base) = place {
                        out.extend(w.pts_of(*base).iter().copied());
                    }
                    if let RValue::Call { func, args } = rv {
                        visit(func, args, &mut out);
                    }
                }
                StmtKind::Eval(RValue::Call { func, args }) => visit(func, args, &mut out),
                _ => {}
            }
        }
        if let Term::Call { func, args, .. } = &blk.term {
            visit(func, args, &mut out);
        }
    }
    out
}

/// Whether the walk names what a call answers: a container a helper makes
/// and could make in a region, an argument a helper hands back, or what a
/// body answers where its summary says it answers objects it made or was
/// handed.
fn answer_named(func: &Callee, args: &[Operand], sums: &Summaries, known: &dyn Fn(&Operand) -> bool) -> bool {
    match func {
        Callee::Runtime(name) => crate::rt::find(name).is_some_and(|r| match r.own.answers {
            Answer::Fresh => r.own.region.is_some(),
            Answer::Arg(i) | Answer::From(i) => args.get(i as usize).is_some_and(known),
            Answer::Slot(_) => false,
        }),
        Callee::Static(name) => sums.get(name.trim_start_matches('@')).is_some_and(|s| s.fresh || s.answers.iter().any(|a| *a)),
        _ => false,
    }
}

/// The objects this body may store a value into that it cannot name: an
/// answer of a call, a pointer carried as bits, anything a callee or a
/// helper may leave there unseen.
/// Whether a field can hold an object: one that cannot is never left holding
/// one, whatever is stored into it.
fn objectish_field(a: &LayoutView<'_>, owner: &FieldOwner, index: u32) -> bool {
    let pick = |fs: &[crate::infer::Field]| fs.get(index as usize).map(|f| f.ty.clone());
    let ty = match owner {
        FieldOwner::Class(c) => a.classes.get(c).and_then(|i| pick(&i.fields)),
        FieldOwner::Shape(i) | FieldOwner::Tuple(i) => a.shapes.get(*i as usize).and_then(|s| pick(&s.fields)),
        _ => None,
    };
    ty.is_none_or(|t| objectish(&t))
}

fn rc_managed_field(a: &LayoutView<'_>, owner: &FieldOwner, index: u32) -> bool {
    let pick = |fs: &[crate::infer::Field]| fs.get(index as usize).map(|f| f.ty.clone());
    let ty = match owner {
        FieldOwner::Class(c) => a.classes.get(c).and_then(|i| pick(&i.fields)),
        FieldOwner::Shape(i) | FieldOwner::Tuple(i) => a.shapes.get(*i as usize).and_then(|s| pick(&s.fields)),
        _ => None,
    };
    ty.is_none_or(|t| crate::mir::rc_managed(&t))
}

fn site_field_types(a: &LayoutView<'_>, ty: &crate::ty::Ty) -> Option<Vec<crate::ty::Ty>> {
    use crate::ty::Ty;
    Some(match ty.inner() {
        Ty::Class(c) => a.classes.get(c).map(|i| i.fields.iter().map(|f| f.ty.clone()).collect()).unwrap_or_default(),
        Ty::Shape(s) => a.shapes.get(*s as usize).map(|i| i.fields.iter().map(|f| f.ty.clone()).collect()).unwrap_or_default(),
        Ty::Array(e) | Ty::Set(e) | Ty::Dict(e) => vec![(**e).clone()],
        // A table's string keys are checked where they are kept.
        Ty::Map(k, v) if k.is_str() => vec![(**v).clone()],
        Ty::Map(k, v) => vec![(**k).clone(), (**v).clone()],
        _ => return None,
    })
}

fn dirtied(body: &Body, w: &Walk<'_, '_>, sums: &Summaries, a: &LayoutView<'_>) -> HashSet<Node> {
    let bits: HashSet<LocalId> = body
        .blocks
        .iter()
        .flat_map(|blk| blk.stmts.iter())
        .filter_map(|st| match &st.kind {
            StmtKind::Assign(Place::Local(l), RValue::ToBits(_)) => Some(*l),
            _ => None,
        })
        .collect();
    let objectish_local =
        |l: LocalId| objectish(&body.locals[l as usize].ty) || body.locals[l as usize].boxed || bits.contains(&l);
    let null_only = null_only_locals(body);
    let known = |o: &Operand| match o {
        Operand::Const(_) => true,
        _ => match o.local() {
            Some(l) => !objectish_local(l) || null_only[l as usize] || !w.pts_of(l).is_empty(),
            None => false,
        },
    };
    let mut out: HashSet<Node> = HashSet::default();
    let into = |base: LocalId, out: &mut HashSet<Node>| {
        out.extend(w.pts_of(base).iter().flat_map(|h| [*h, h.inside()]));
    };
    let visit = |func: &Callee, args: &[Operand], out: &mut HashSet<Node>| {
        // Only an argument that can hold an object can be left holding one.
        let handed = |out: &mut HashSet<Node>, which: &mut dyn FnMut(usize) -> bool| {
            for (j, a) in args.iter().enumerate() {
                if which(j) && !matches!(a, Operand::Const(_)) && a.local().is_none_or(objectish_local) {
                    out.extend(w.of(a).into_iter().flat_map(|h| [h, h.inside()]));
                }
            }
        };
        match func {
            // A variant's own stores are what `seal` reads as its purity.
            Callee::Static(name) if name.trim_start_matches('@').ends_with(REGION) => {}
            Callee::Static(name) => match sums.get(name.trim_start_matches('@')) {
                Some(s) => {
                    // An argument the callee keeps inside another, which this
                    // body cannot name, leaves the holder holding it unseen.
                    let unnamed: Vec<bool> = args.iter().map(|a| !known(a)).collect();
                    handed(out, &mut |j| {
                        Summary::flag(&s.dirties, j)
                            || (0..args.len()).any(|i| unnamed[i] && s.held_by.get(i).is_some_and(|row| Summary::flag(row, j)))
                    })
                }
                None => handed(out, &mut |_| true),
            },
            Callee::Runtime(name) => {
                let own = crate::rt::find(name).map_or(crate::rt::Own::DEFAULT, |r| r.own);
                match own.keeps {
                    Keeps::Into(which) => {
                        if which.iter().any(|&j| args.get(j as usize).is_some_and(|a| !known(a))) {
                            handed(out, &mut |j| j == 0);
                        }
                    }
                    Keeps::Any => {
                        if !matches!(own.contents, crate::rt::Contents::Untouched) {
                            handed(out, &mut |_| true);
                        }
                    }
                    Keeps::Nothing => {}
                }
            }
            Callee::Native(sig) => {
                if !sig.flags.has(crate::ty::NativeFlags::NO_CALLBACKS) {
                    handed(out, &mut |_| true);
                } else {
                    handed(out, &mut |j| {
                        sig.params.get(j).is_some_and(|p| !p.nocapture && !p.readonly)
                    });
                }
            }
            Callee::Lambda { func, .. } => {
                let bare = func.trim_start_matches('@');
                if let Some(s) = sums.get(bare)
                    && let Some(&has_argc) = a.lambda_has_argc.get(bare)
                {
                    let user_len = if has_argc { args.len() } else { args.len().saturating_sub(1) };
                    let unnamed: Vec<bool> = args.iter().take(user_len).map(|a| !known(a)).collect();
                    handed(out, &mut |j| {
                        if j >= user_len {
                            return false;
                        }
                        let p = j + 1;
                        p >= s.dirties.len()
                            || Summary::flag(&s.dirties, p)
                            || s.held_by.first().is_some_and(|row| Summary::flag(row, p))
                            || (0..user_len).any(|i| {
                                unnamed[i]
                                    && s.held_by.get(i + 1).is_some_and(|row| Summary::flag(row, p))
                            })
                    });
                } else {
                    handed(out, &mut |_| true);
                }
            }
            Callee::Virtual { recv, class, slot } => {
                if let Some(vs) = sums.virtual_get(class, *slot) {
                    let s = &vs.summary;
                    let unnamed: Vec<bool> = args.iter().map(|a| !known(a)).collect();
                    let recv_dirty = vs.min_arity == 0
                        || Summary::flag(&s.dirties, 0)
                        || (0..args.len()).any(|i| {
                            unnamed[i] && s.held_by.get(i).is_some_and(|row| Summary::flag(row, 0))
                        });
                    if recv_dirty && !matches!(recv, Operand::Const(_)) && recv.local().is_none_or(objectish_local) {
                        out.extend(w.of(recv).into_iter().flat_map(|h| [h, h.inside()]));
                    }
                    handed(out, &mut |j| {
                        j >= s.dirties.len()
                            || Summary::flag(&s.dirties, j)
                            || (0..args.len()).any(|i| {
                                unnamed[i]
                                    && s.held_by.get(i).is_some_and(|row| Summary::flag(row, j))
                            })
                    });
                } else {
                    if !matches!(recv, Operand::Const(_)) && recv.local().is_none_or(objectish_local) {
                        out.extend(w.of(recv).into_iter().flat_map(|h| [h, h.inside()]));
                    }
                    handed(out, &mut |_| true);
                }
            }
            Callee::Bound { witness, slot, .. } => {
                if *slot == WitnessTable::ALWAYS_NULL_SLOT {
                    return;
                }
                if let Some(view) = bound_view(body, witness, a)
                    && let Some(bs) = sums.bound_get(&(view, *slot))
                {
                    let s = &bs.summary;
                    let unnamed: Vec<bool> = args.iter().map(|a| !known(a)).collect();
                    let recv_dirty = bs.min_arity == 0
                        || Summary::flag(&s.dirties, 0)
                        || (0..args.len()).any(|i| {
                            unnamed[i]
                                && s.held_by.get(i + 1).is_some_and(|row| Summary::flag(row, 0))
                        });
                    if recv_dirty && !matches!(witness, Operand::Const(_)) && witness.local().is_none_or(objectish_local) {
                        out.extend(w.of(witness).into_iter().flat_map(|h| [h, h.inside()]));
                    }
                    handed(out, &mut |j| {
                        let p = j + 1;
                        p >= s.dirties.len()
                            || Summary::flag(&s.dirties, p)
                            || s.held_by.first().is_some_and(|row| Summary::flag(row, p))
                            || (0..args.len()).any(|i| {
                                unnamed[i]
                                    && s.held_by.get(i + 1).is_some_and(|row| Summary::flag(row, p))
                            })
                    });
                } else {
                    if !matches!(witness, Operand::Const(_)) && witness.local().is_none_or(objectish_local) {
                        out.extend(w.of(witness).into_iter().flat_map(|h| [h, h.inside()]));
                    }
                    handed(out, &mut |_| true);
                }
            }
            Callee::Intrinsic(..) => {}
            _ => handed(out, &mut |_| true),
        }
    };
    for blk in &body.blocks {
        for st in &blk.stmts {
            match &st.kind {
                StmtKind::Assign(Place::Field { owner, index, .. }, _) if !objectish_field(a, owner, *index) => {}
                StmtKind::Assign(Place::Field { base, .. } | Place::Index { base, .. } | Place::Cell(base), rv) => {
                    let stored_known = match rv {
                        RValue::Use(o) => known(o),
                        RValue::Call { func, args } => answer_named(func, args, sums, &known),
                        _ => false,
                    };
                    if !stored_known {
                        into(*base, &mut out);
                    }
                    if let RValue::Call { func, args } = rv {
                        visit(func, args, &mut out);
                    }
                }
                StmtKind::Assign(_, RValue::Call { func, args }) | StmtKind::Eval(RValue::Call { func, args }) => {
                    visit(func, args, &mut out);
                }
                // A closure's body may store into what it captured, which
                // its summary says of its environment.
                StmtKind::Assign(_, RValue::Closure { func, env, .. })
                    if sums.get(func.trim_start_matches('@')).is_none_or(|s| Summary::flag(&s.dirties, 0)) =>
                {
                    for o in env {
                        out.extend(w.of(o).into_iter().flat_map(|h| [h, h.inside()]));
                    }
                }
                StmtKind::Assign(_, RValue::Member { of, func, .. })
                    if sums.get(func.trim_start_matches('@')).is_none_or(|s| Summary::flag(&s.dirties, 0)) =>
                {
                    out.extend(w.of(of).into_iter().flat_map(|h| [h, h.inside()]));
                }
                _ => {}
            }
        }
        match &blk.term {
            Term::Call { func, args, dest, .. } => {
                visit(func, args, &mut out);
                if let Some(Place::Field { base, .. } | Place::Index { base, .. } | Place::Cell(base)) = dest
                    && !answer_named(func, args, sums, &known)
                {
                    into(*base, &mut out);
                }
            }
            Term::Await { dest: Some(Place::Field { base, .. } | Place::Index { base, .. } | Place::Cell(base)), .. } => {
                into(*base, &mut out);
            }
            _ => {}
        }
    }
    out
}

/// Blocks on a cycle of the control-flow graph: an allocation there is made
/// once per turn into the same frame slot.
fn looping(body: &Body) -> HashSet<BlockId> {
    crate::mir::blocks_on_a_cycle(body)
}

/// The `new`s of a body to place in its frame: those that die with others
/// and so live to the body's exit, and those alone, which nothing holds and
/// which hold nothing that points back, and which die at their own last use
/// like any local, a loop's turn included.
struct Placed {
    /// Calls whose answer goes in this frame: where, and the layout.
    calls: Vec<(BlockId, Option<usize>, crate::ty::Ty)>,
    grouped: Vec<(BlockId, usize, LocalId)>,
    alone: Vec<(BlockId, usize)>,
}

fn place(body: &Body, sums: &Summaries, outs: &HashMap<String, Out>, a: &LayoutView<'_>) -> Placed {
    let mut placed = Placed { calls: Vec::new(), grouped: Vec::new(), alone: Vec::new() };
    let is_coro = opaque(body);
    if is_coro && already_split(body) {
        return placed;
    }
    // Fast pre-check: skip the fixed-point Walk if the body has neither
    // heap allocations eligible for stack placement nor calls to `outs`.
    let has_candidate = body.blocks.iter().any(|blk| {
        blk.stmts.iter().any(|st| match &st.kind {
            StmtKind::Assign(
                Place::Local(_),
                RValue::Array { on_stack: false, .. }
                | RValue::Tuple { on_stack: false, .. }
                | RValue::New { on_stack: false, .. }
                | RValue::Object { on_stack: false, .. }
                | RValue::SumNew { slot: crate::ty::SumSlot::Desc, on_stack: false, .. },
            ) => true,
            StmtKind::Assign(Place::Local(_), RValue::Call { func: Callee::Static(n), .. }) => {
                outs.contains_key(n.trim_start_matches('@'))
            }
            _ => false,
        }) || matches!(
            &blk.term,
            Term::Call { func: Callee::Static(n), dest: Some(Place::Local(_)), .. }
                if outs.contains_key(n.trim_start_matches('@'))
        )
    });
    if !has_candidate {
        return placed;
    }
    let mut w = Walk::new(body, sums, a, false);
    w.settle();
    if w.overflowed {
        return placed;
    }
    // What the body answers belongs to its caller, and its parameters are
    // the caller's objects: a store into either outlives the frame.
    let answered = w.answers.clone();
    w.leave(&answered);
    // In a generator or async body, any local live across a `yield` or `await`
    // is spilled into the heap coroutine frame before the C stack frame returns;
    // marking every node it names as escaping prevents it (and anything it
    // aliases or holds) from being stack-allocated.
    if is_coro {
        let mut suspended: Vec<Node> = Vec::new();
        for l in suspended_locals(body) {
            suspended.extend_from_slice(w.pts_of(l));
        }
        w.leave(&suspended);
    }
    if w.overflowed {
        return placed;
    }
    let gone = w.gone();
    let loops = if is_coro { HashSet::default() } else { looping(body) };
    let mut shared_pts: HashSet<u64> = HashSet::default();
    for v in &w.pts {
        if v.len() > 1 {
            for &n in v {
                shared_pts.insert(n.pack());
            }
        }
    }
    let alone = |me: Node| {
        let pack = me.pack();
        !gone.contains(&me)
            && !shared_pts.contains(&pack)
            && !w.by_held.get(&pack).is_some_and(|hs| hs.iter().any(|&holder| holder != me.inside()))
            && !w.reaches_back(me)
            && !w.cyclic.contains(&me)
    };
    // An answer a callee builds in storage it is handed, where nothing but
    // this frame holds it.
    for site in call_sites(body) {
        let Some(out) = outs.get(site.callee.trim_start_matches('@')) else { continue };
        let dest = match site.stmt {
            Some(i) => match &body.blocks[site.block as usize].stmts[i].kind {
                StmtKind::Assign(Place::Local(d), _) => Some(*d),
                _ => None,
            },
            None => match &body.blocks[site.block as usize].term {
                Term::Call { dest: Some(Place::Local(d)), .. } => Some(*d),
                _ => None,
            },
        };
        let fits = |d: LocalId| body.locals[d as usize].ty == out.ret;
        if dest.is_some_and(fits) && alone(site.at) {
            placed.calls.push((site.block, site.stmt, out.ty.clone()));
        }
    }
    // An array handed only to calls that neither keep it nor change it, a
    // rest packed for the call above all.
    let grows = grown(body, &w, sums, a);
    for (b, blk) in body.blocks.iter().enumerate() {
        for (i, st) in blk.stmts.iter().enumerate() {
            if let StmtKind::Assign(Place::Local(_), RValue::Array { on_stack: false, .. } | RValue::Tuple { on_stack: false, .. }) = &st.kind {
                let me = Node::Site(b as BlockId, i);
                if alone(me) && !grows.contains(&me) {
                    placed.alone.push((b as BlockId, i));
                }
            }
            if let StmtKind::Assign(
                Place::Local(_),
                RValue::SumNew { slot: crate::ty::SumSlot::Desc, on_stack: false, .. },
            ) = &st.kind
                && alone(Node::Site(b as BlockId, i))
            {
                placed.alone.push((b as BlockId, i));
            }
        }
    }
    let mut roots: Vec<(BlockId, usize, LocalId)> = Vec::new();
    for (b, blk) in body.blocks.iter().enumerate() {
        let b = b as BlockId;
        for (i, st) in blk.stmts.iter().enumerate() {
            let l = match &st.kind {
                StmtKind::Assign(Place::Local(l), RValue::New { on_stack: false, .. }) => l,
                // A literal written out a field at a time into a layout of
                // its own, which is what a frame can hold.
                StmtKind::Assign(Place::Local(l), RValue::Object { on_stack: false, spread, .. })
                    if spread.is_empty() && matches!(body.locals[*l as usize].ty, crate::ty::Ty::Shape(_)) =>
                {
                    l
                }
                _ => continue,
            };
            let me = Node::Site(b, i);
            if gone.contains(&me) {
                continue;
            }
            // Every local naming it names it alone. A local that is
            // sometimes this object and sometimes another is one the counting
            // pass keeps on the heap, and a counted local holding a frame
            // object reads its fields after the frame let go of them.
            if shared_pts.contains(&me.pack()) {
                continue;
            }
            // Held by nothing but its own interior, and holding nothing that
            // holds it back.
            let held = w
                .by_held
                .get(&me.pack())
                .is_some_and(|hs| hs.iter().any(|&holder| holder != me.inside()));
            if !held && !w.reaches_back(me) && !w.cyclic.contains(&me) {
                placed.alone.push((b, i));
                continue;
            }
            if !is_coro && !loops.contains(&b) {
                roots.push((b, i, *l));
            }
        }
    }
    if !roots.is_empty() {
        let mut framed: HashSet<Node> = roots.iter().map(|&(b, i, _)| Node::Site(b, i)).collect();
        loop {
            let outliving = w.outliving(&framed);
            let before = framed.len();
            framed.retain(|n| !outliving.contains(n));
            if framed.len() == before {
                break;
            }
        }
        roots.retain(|&(b, i, _)| framed.contains(&Node::Site(b, i)));
        placed.grouped = roots;
    }
    placed
}

fn frame(k: &mut StmtKind) {
    if let StmtKind::Assign(
        _,
        RValue::New { on_stack, .. }
        | RValue::Object { on_stack, .. }
        | RValue::Array { on_stack, .. }
        | RValue::Tuple { on_stack, .. }
        | RValue::SumNew { on_stack, .. },
    ) = k
    {
        *on_stack = true;
    }
}

/// The suffix of a body's answer-slot variant: the same body taking, as its
/// last parameter, the object its answer is built in.
const OUT: &str = ".out";

/// A body that builds an answer nothing else holds, so the storage can be
/// its caller's.
struct Out {
    ty: crate::ty::Ty,
    /// What the body answers, which is what its caller's local holds.
    ret: crate::ty::Ty,
    /// The allocations it answers, by where they are.
    sites: Vec<(BlockId, usize)>,
    /// The calls whose answer it hands on, by where they are: each callee
    /// has a variant of its own, which is handed the same storage.
    handed: Vec<(BlockId, Option<usize>)>,
    /// Some answer is not built in the storage: a constant, a parameter, an
    /// object made elsewhere. The variant then answers what the body does,
    /// the storage where it built there, and its caller holds that answer
    /// and keeps the storage alive for as long as it does.
    answers: bool,
    /// The bodies whose answers it hands on, each of which has to qualify
    /// with the same layout.
    needs: Vec<String>,
}

/// A layout a frame can hold an answer of with nothing about it but its
/// fields: no presence words, no record of what the type does not declare,
/// no view it is read through.
fn slot_layout(a: &LayoutView<'_>, ty: &crate::ty::Ty) -> bool {
    use crate::ty::Ty;
    match ty {
        Ty::Class(c) => a.slot_classes.contains(c.as_str()),
        Ty::Shape(i) => a.slot_shapes.get(*i as usize).copied().unwrap_or(false),
        _ => false,
    }
}

fn answers_fresh(body: &Body, sums: &Summaries, a: &LayoutView<'_>) -> Option<Out> {
    if !regionable(body) || body.is_async || body.is_generator || body.name.ends_with(REGION) || body.name.ends_with(OUT) {
        return None;
    }
    let ret = body.ret.0.clone();
    let ty = match &ret {
        crate::ty::Ty::Opt(inner, _) => (**inner).clone(),
        t => t.clone(),
    };
    if !slot_layout(a, &ty) {
        return None;
    }
    let mut defs: HashMap<LocalId, Vec<(BlockId, usize)>> = HashMap::default();
    for (b, blk) in body.blocks.iter().enumerate() {
        for (i, st) in blk.stmts.iter().enumerate() {
            if let StmtKind::Assign(Place::Local(l), _) = &st.kind {
                defs.entry(*l).or_default().push((b as BlockId, i));
            }
        }
        if let Some(l) = crate::mir::terminator_writes(&blk.term) {
            defs.entry(l).or_default().push((b as BlockId, usize::MAX));
        }
    }
    let mut w = Walk::new(body, sums, a, false);
    w.settle();
    let gone = w.gone();
    let mut sites = Vec::new();
    let mut handed = Vec::new();
    let mut needs: Vec<String> = Vec::new();
    let mut answers = false;
    for blk in &body.blocks {
        let x = match &blk.term {
            Term::Return(Some(Operand::Copy(Place::Local(x)) | Operand::Move(Place::Local(x)))) => *x,
            Term::Return(Some(_)) => {
                answers = true;
                continue;
            }
            Term::Return(None) => {
                answers = true;
                continue;
            }
            _ => continue,
        };
        // Through the copies a join of two branches makes. A parameter, or a
        // local nothing here writes, is an answer the body did not build.
        let mut all: Vec<(BlockId, usize)> = Vec::new();
        let mut seen: HashSet<LocalId> = HashSet::default();
        let mut todo = vec![x];
        while let Some(y) = todo.pop() {
            if !seen.insert(y) {
                continue;
            }
            let ds = defs.get(&y).map(Vec::as_slice).unwrap_or_default();
            if ds.is_empty() || body.params.contains(&y) {
                answers = true;
            }
            for &(b, i) in ds {
                let copied = (i != usize::MAX)
                    .then(|| match &body.blocks[b as usize].stmts[i].kind {
                        StmtKind::Assign(_, RValue::Use(Operand::Copy(Place::Local(z)) | Operand::Move(Place::Local(z)))) => Some(*z),
                        _ => None,
                    })
                    .flatten();
                match copied {
                    Some(z) => todo.push(z),
                    None => all.push((b, i)),
                }
            }
        }
        // Each way the answer is defined is built here, handed on to a body
        // that builds it the same way, or answered as it is.
        for (b, i) in all {
            let me = Node::Site(b, i);
            let held = w.edges.iter().any(|&(h, holder)| h == me && holder != me.inside());
            let call = match i {
                usize::MAX => match &body.blocks[b as usize].term {
                    Term::Call { func: Callee::Static(n), .. } => Some(n.trim_start_matches('@')),
                    _ => None,
                },
                i => match &body.blocks[b as usize].stmts[i].kind {
                    StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. }) => Some(n.trim_start_matches('@')),
                    _ => None,
                },
            };
            if let Some(callee) = call {
                let pos = (b, (i != usize::MAX).then_some(i));
                if callee == body.name || held || gone.contains(&me) {
                    answers = true;
                    continue;
                }
                if !handed.contains(&pos) {
                    handed.push(pos);
                    needs.push(callee.to_string());
                }
                continue;
            }
            let builds = i != usize::MAX
                && match &body.blocks[b as usize].stmts[i].kind {
                    StmtKind::Assign(_, RValue::New { class, on_stack: false, .. }) => ty == crate::ty::Ty::Class(class.clone()),
                    StmtKind::Assign(_, RValue::Object { shape, on_stack: false, spread, .. }) => {
                        spread.is_empty() && ty == crate::ty::Ty::Shape(*shape)
                    }
                    _ => false,
                };
            // An answer holding what this body built is a graph, and its
            // storage is a region the caller makes for the call, which frees
            // it whole: a slot would hold its root alone.
            let graph = w.edges.iter().any(|&(h, holder)| {
                (holder == me || holder == me.inside()) && matches!(h, Node::Site(..) | Node::SiteInside(..)) && h != me && h != me.inside()
            });
            if graph {
                return None;
            }
            if !builds || held || w.reaches_back(me) || w.cyclic.contains(&me) || gone.contains(&me) {
                answers = true;
                continue;
            }
            if !sites.contains(&(b, i)) {
                sites.push((b, i));
            }
        }
    }
    (!sites.is_empty() || !handed.is_empty()).then_some(Out { ty, ret, sites, handed, answers, needs })
}

/// A body's answer-slot variant: each answered allocation written into the
/// slot instead. A body whose every answer is built there answers nothing,
/// the caller knowing it already; one with other answers answers as it did.
fn out_variant(body: &Body, out: &Out, outs: &HashMap<String, Out>, a: &Analysis) -> Body {
    let mut v = body.clone();
    v.name = format!("{}{OUT}", body.name);
    let slot = crate::mir::push_param(&mut v, out.ty.clone(), crate::ty::Repr::F64, "out");
    let to_slot = |dest: LocalId, span| {
        Stmt::new(StmtKind::Assign(Place::Local(dest), RValue::Use(Operand::Copy(Place::Local(slot)))), span)
    };
    let answering = |n: &str| outs.get(n.trim_start_matches('@')).is_some_and(|o| o.answers);
    // Every edit by position, the last first, so none moves another; a
    // handed-on call ending a block goes last, writing at its successor's
    // head.
    let mut edits: Vec<(BlockId, usize, bool)> = out.sites.iter().map(|&(b, i)| (b, i, false)).collect();
    edits.extend(out.handed.iter().filter_map(|&(b, i)| i.map(|i| (b, i, true))));
    edits.sort_by_key(|e| std::cmp::Reverse((e.0, e.1)));
    for (b, i, call) in edits {
        let st = v.blocks[b as usize].stmts[i].clone();
        if call {
            // A handed-on call takes the storage too, and its answer is the
            // storage or whatever that body answers.
            let StmtKind::Assign(Place::Local(x), RValue::Call { func: Callee::Static(n), mut args }) = st.kind else { continue };
            args.push(Operand::Copy(Place::Local(slot)));
            let answers = answering(&n);
            let call = RValue::Call { func: Callee::Static(format!("{}{OUT}", n.trim_start_matches('@'))), args };
            let made = if answers {
                vec![Stmt::new(StmtKind::Assign(Place::Local(x), call), st.span)]
            } else {
                vec![Stmt::new(StmtKind::Eval(call), st.span), to_slot(x, st.span)]
            };
            v.blocks[b as usize].stmts.splice(i..=i, made);
            continue;
        }
        let StmtKind::Assign(Place::Local(x), rv) = st.kind else { continue };
        let mut fill: Vec<Stmt> = Vec::new();
        match rv {
            RValue::Object { shape, fields, .. } => {
                for (k, f) in fields.into_iter().enumerate() {
                    let place = Place::Field { base: slot, index: k as u32, owner: FieldOwner::Shape(shape) };
                    fill.push(Stmt::new(StmtKind::Assign(place, RValue::Use(f)), st.span));
                }
                fill.push(to_slot(x, st.span));
            }
            RValue::New { class, args, ctor, .. } => {
                fill.push(to_slot(x, st.span));
                // What the allocation would have run on the storage: the
                // caller's `new` already wrote its table and absent numbers.
                if crate::infer::Infer::runs_ctor(a, &class, ctor) {
                    let mut given = vec![Operand::Copy(Place::Local(slot))];
                    given.extend(args);
                    let call = RValue::Call { func: Callee::Static(format!("ts.{class}.ctor")), args: given };
                    fill.push(Stmt::new(StmtKind::Eval(call), st.span));
                }
            }
            _ => continue,
        }
        v.blocks[b as usize].stmts.splice(i..=i, fill);
    }
    for &(b, i) in &out.handed {
        if i.is_some() {
            continue;
        }
        let span = v.blocks[b as usize].span;
        let Term::Call { func: Callee::Static(n), args, dest, ret, .. } = &mut v.blocks[b as usize].term else { continue };
        args.push(Operand::Copy(Place::Local(slot)));
        let answers = answering(n);
        *n = format!("{}{OUT}", n.trim_start_matches('@'));
        if answers {
            continue;
        }
        let Some(Place::Local(x)) = dest.take() else { continue };
        let ret = *ret;
        v.blocks[ret as usize].stmts.insert(0, to_slot(x, span));
    }
    if !out.answers {
        for blk in &mut v.blocks {
            if let Term::Return(Some(_)) = blk.term {
                blk.term = Term::Return(None);
            }
        }
        v.ret = (crate::ty::Ty::Void, crate::ty::Repr::Int);
    }
    v
}

/// Zeroed frame storage for an answer of this layout, which the callee
/// fills in.
fn slot_storage(a: &Analysis, ty: &crate::ty::Ty) -> Option<RValue> {
    use crate::ty::{Repr, Ty};
    let zero = |t: &Ty, r: Repr| {
        Operand::Const(match t {
            Ty::Num | Ty::NumSet(_) if r == Repr::Int => Const::Int(0),
            Ty::Num | Ty::NumSet(_) => Const::F64(0),
            Ty::Bool | Ty::BoolLit(_) => Const::Bool(false),
            Ty::Opt(inner, n) if inner.is_num() => Const::F64(crate::ty::opt_num_absent(*n)),
            _ => Const::Undef,
        })
    };
    match ty {
        Ty::Class(class) => Some(RValue::New { class: class.clone(), args: Vec::new(), on_stack: true, ctor: false }),
        Ty::Shape(i) => {
            let shape = a.shapes.get(*i as usize)?;
            let fields = shape.fields.iter().map(|f| zero(&f.ty, f.repr)).collect();
            Some(RValue::Object { shape: *i, fields, present: Presence::default(), spread: Vec::new(), on_stack: true })
        }
        _ => None,
    }
}

/// A call whose answer this frame holds, made to the callee's variant with
/// the storage handed over. A callee answering nothing answers the storage;
/// one that answers is held as it answers, and what holds it keeps the
/// storage alive, since that is what it may name.
fn call_into_slot(body: &mut Body, a: &Analysis, at: (BlockId, Option<usize>, crate::ty::Ty), answers: bool) {
    let (b, stmt, ty) = at;
    let Some(storage) = slot_storage(a, &ty) else { return };
    let slot = body.new_local(ty, crate::ty::Repr::F64, None);
    let span = body.blocks[b as usize].span;
    let make = Stmt::new(StmtKind::Assign(Place::Local(slot), storage), span);
    let hand = |func: &mut Callee, args: &mut Vec<Operand>| {
        if let Callee::Static(name) = func {
            *name = format!("{}{OUT}", name.trim_start_matches('@'));
        }
        args.push(Operand::Copy(Place::Local(slot)));
    };
    let take = |d: LocalId, span| Stmt::new(StmtKind::Assign(Place::Local(d), RValue::Use(Operand::Copy(Place::Local(slot)))), span);
    let d = match stmt {
        Some(i) => {
            let st = body.blocks[b as usize].stmts[i].clone();
            let StmtKind::Assign(Place::Local(d), RValue::Call { mut func, mut args }) = st.kind else { return };
            hand(&mut func, &mut args);
            let made = if answers {
                vec![make, Stmt::new(StmtKind::Assign(Place::Local(d), RValue::Call { func, args }), st.span)]
            } else {
                vec![make, Stmt::new(StmtKind::Eval(RValue::Call { func, args }), st.span), take(d, st.span)]
            };
            body.blocks[b as usize].stmts.splice(i..=i, made);
            d
        }
        None => {
            let next = body.blocks.len() as BlockId;
            let Term::Call { func, args, dest: Some(Place::Local(d)), ret, .. } = &mut body.blocks[b as usize].term else { return };
            hand(func, args);
            let d = *d;
            let ret = if answers { None } else { Some(std::mem::replace(ret, next)) };
            body.blocks[b as usize].stmts.push(make);
            if let Some(ret) = ret {
                if let Term::Call { dest, .. } = &mut body.blocks[b as usize].term {
                    *dest = None;
                }
                // A block of its own, which catches nothing whatever the
                // call's block does.
                let mut after = body.blocks[b as usize].clone();
                after.catches = false;
                after.unlikely = false;
                after.stmts = vec![take(d, span)];
                after.term = Term::Goto(ret);
                body.blocks.push(after);
            }
            d
        }
    };
    if answers {
        body.locals[d as usize].borrows = Some(slot);
    }
}

/// A rest a body takes over on entry, `ts_array_own_rest`, made a plain copy
/// of the parameter, with where it was and which parameter: the summaries
/// then say whether the body keeps or changes it, and where it does the
/// call goes back.
fn read_rests(bodies: &mut [Body]) -> Vec<(usize, BlockId, usize, RValue, u32)> {
    let mut out = Vec::new();
    for (bi, body) in bodies.iter_mut().enumerate() {
        let params = body.params.clone();
        for (b, blk) in body.blocks.iter_mut().enumerate() {
            for (i, st) in blk.stmts.iter_mut().enumerate() {
                let StmtKind::Assign(_, rv @ RValue::Call { func: Callee::Runtime("ts_array_own_rest"), .. }) = &mut st.kind else { continue };
                let RValue::Call { args, .. } = &*rv else { continue };
                let Some(k) = args.first().and_then(Operand::local).and_then(|p| params.iter().position(|q| *q == p)) else { continue };
                let copy = RValue::Use(args[0].clone());
                out.push((bi, b as BlockId, i, std::mem::replace(rv, copy), k as u32));
            }
        }
    }
    out
}

/// Rewrite `dst = ts_array_own_rest(src)` to a plain copy `dst = src` when
/// `src` is a non-parameter local (such as after inlining a rest-parameter
/// callee into a caller that packs a fresh `RValue::Array`).
///
/// Rewrites only when every points-to target of `src` is a local allocation
/// site (`Node::Site`) that never escapes (`!gone`), is never mutated or
/// resized (`!grows`), is never stored into any container (`by_held`), never
/// has pointer identity observed against another value, and is not live across
/// a loop back-edge at its own allocation site.
fn elide_local_rests(bodies: &mut [Body], sums: &Summaries, view: &LayoutView<'_>) {
    for body in bodies.iter_mut() {
        if opaque(body) {
            continue;
        }
        let mut candidates: Vec<(BlockId, usize, LocalId, LocalId, RValue)> = Vec::new();
        for (b, blk) in body.blocks.iter_mut().enumerate() {
            for (i, st) in blk.stmts.iter_mut().enumerate() {
                let StmtKind::Assign(
                    Place::Local(dst),
                    rv @ RValue::Call { func: Callee::Runtime("ts_array_own_rest"), .. },
                ) = &mut st.kind
                else {
                    continue;
                };
                let dst = *dst;
                let RValue::Call { args, .. } = &*rv else { continue };
                if args.len() != 1 {
                    continue;
                }
                let Some(src) = args[0].local() else { continue };
                if body.params.contains(&src)
                    || body.params.contains(&dst)
                    || body.locals[src as usize].boxed
                    || body.locals[src as usize].cell
                    || body.locals[dst as usize].boxed
                    || body.locals[dst as usize].cell
                {
                    continue;
                }
                let copy = RValue::Use(args[0].clone());
                let orig = std::mem::replace(rv, copy);
                candidates.push((b as BlockId, i, dst, src, orig));
            }
        }
        if candidates.is_empty() {
            continue;
        }
        let loops = looping(body);
        let live_out = if loops.is_empty() {
            HashMap::default()
        } else {
            crate::mir::live_out_sets(body)
        };
        let mut active = vec![true; candidates.len()];
        loop {
            let to_restore: Option<Vec<usize>> = {
                let mut w = Walk::new(body, sums, view, false);
                w.settle();
                if w.overflowed {
                    None
                } else {
                    let answered = w.answers.clone();
                    w.leave(&answered);
                    if w.overflowed {
                        None
                    } else {
                        let gone = w.gone();
                        let grows = grown(body, &w, sums, view);

                        let mut identity_observed: HashSet<u64> = HashSet::default();
                        let is_nullish = |o: &Operand| matches!(o, Operand::Const(Const::Null | Const::Undef));
                        let mark_call_aliasing = |func: &Callee, args: &[Operand], w: &Walk<'_, '_>, obs: &mut HashSet<u64>| {
                            let mut seen: HashSet<u64> = HashSet::default();
                            let mut visit_op = |op: &Operand| {
                                let mut op_nodes: HashSet<u64> = HashSet::default();
                                for n in w.of(op) {
                                    op_nodes.insert(n.pack());
                                }
                                for pack in op_nodes {
                                    if !seen.insert(pack) {
                                        obs.insert(pack);
                                    }
                                }
                            };
                            match func {
                                Callee::Virtual { recv, .. } => {
                                    if args.is_empty() {
                                        visit_op(recv);
                                    }
                                }
                                Callee::Bound { witness: recv, .. }
                                | Callee::Foreign { ptr: recv, .. }
                                | Callee::Closure(recv)
                                | Callee::Lambda { closure: recv, .. } => visit_op(recv),
                                Callee::Static(_) | Callee::Runtime(_) | Callee::Native(_) | Callee::Intrinsic(..) => {}
                            }
                            for arg in args {
                                visit_op(arg);
                            }
                        };
                        for blk in &body.blocks {
                            for st in &blk.stmts {
                                let rv = match &st.kind {
                                    StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
                                    _ => continue,
                                };
                                match rv {
                                    RValue::Binary(BinOp::Eq | BinOp::Ne, lhs, rhs)
                                        if !is_nullish(lhs) && !is_nullish(rhs) =>
                                    {
                                        for n in w.of(lhs).into_iter().chain(w.of(rhs)) {
                                            identity_observed.insert(n.pack());
                                        }
                                    }
                                    RValue::ToBits(o) => {
                                        for n in w.of(o) {
                                            identity_observed.insert(n.pack());
                                        }
                                    }
                                    RValue::Call { func, args } => {
                                        mark_call_aliasing(func, args, &w, &mut identity_observed);
                                    }
                                    _ => {}
                                }
                            }
                            if let Term::Call { func, args, .. } = &blk.term {
                                mark_call_aliasing(func, args, &w, &mut identity_observed);
                            }
                        }

                        let mut bad = Vec::new();
                        for (idx, (_, _, _, src, _)) in candidates.iter().enumerate() {
                            if !active[idx] {
                                continue;
                            }
                            let nodes = w.pts_of(*src);
                            let safe = !nodes.is_empty()
                                && nodes.iter().all(|&n| {
                                    let Node::Site(sb, si) = n else {
                                        return false;
                                    };
                                    let pack = n.pack();
                                    if gone.contains(&n)
                                        || grows.contains(&n)
                                        || identity_observed.contains(&pack)
                                        || w.by_held.get(&pack).is_some_and(|hs| hs.iter().any(|&h| h != n.inside()))
                                    {
                                        return false;
                                    }
                                    if loops.contains(&sb) {
                                        let site = CallSite {
                                            block: sb,
                                            stmt: (si != usize::MAX).then_some(si),
                                            callee: String::new(),
                                            at: n,
                                        };
                                        let live = live_at(body, &live_out, &site);
                                        if live.iter().any(|&l| w.pts_of(l).contains(&n)) {
                                            return false;
                                        }
                                    }
                                    true
                                });
                            if !safe {
                                bad.push(idx);
                            }
                        }
                        Some(bad)
                    }
                }
            };
            match to_restore {
                None => {
                    for (idx, (b, i, _, _, orig)) in candidates.iter_mut().enumerate() {
                        if active[idx]
                            && let StmtKind::Assign(_, rv) = &mut body.blocks[*b as usize].stmts[*i].kind
                        {
                            *rv = std::mem::replace(orig, RValue::Use(Operand::Const(Const::Undef)));
                            active[idx] = false;
                        }
                    }
                    break;
                }
                Some(bad) if bad.is_empty() => break,
                Some(bad) => {
                    for idx in bad {
                        let (b, i, _, _, orig) = &mut candidates[idx];
                        if let StmtKind::Assign(_, rv) = &mut body.blocks[*b as usize].stmts[*i].kind {
                            *rv = std::mem::replace(orig, RValue::Use(Operand::Const(Const::Undef)));
                        }
                        active[idx] = false;
                    }
                }
            }
        }
    }
}

/// Places what the program's bodies can keep in their frames, before
/// counting.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct MirPos {
    bb: BlockId,
    /// Statement index within `bb`, or `usize::MAX` for the block's terminator.
    stmt: usize,
}

fn cfg_dominates(body: &Body, a: MirPos, b: MirPos) -> bool {
    if a.bb == b.bb {
        return a.stmt < b.stmt;
    }
    let n = body.blocks.len();
    if a.bb as usize >= n || b.bb as usize >= n {
        return false;
    }
    // Check `b.bb` is reachable from `a.bb`.
    let mut seen = vec![false; n];
    let mut stack = vec![a.bb];
    seen[a.bb as usize] = true;
    while let Some(cur) = stack.pop() {
        if cur == b.bb {
            break;
        }
        for succ in body.blocks[cur as usize].term.successors() {
            if let Some(slot) = seen.get_mut(succ as usize)
                && !*slot
            {
                *slot = true;
                stack.push(succ);
            }
        }
    }
    if !seen[b.bb as usize] {
        return false;
    }
    if a.bb == ENTRY {
        return true;
    }
    // Check `b.bb` is NOT reachable from `ENTRY` without passing through `a.bb`.
    let mut bypass = vec![false; n];
    bypass[a.bb as usize] = true;
    let mut work = vec![ENTRY];
    bypass[ENTRY as usize] = true;
    while let Some(cur) = work.pop() {
        if cur == b.bb {
            return false;
        }
        for succ in body.blocks[cur as usize].term.successors() {
            if let Some(slot) = bypass.get_mut(succ as usize)
                && !*slot
            {
                *slot = true;
                work.push(succ);
            }
        }
    }
    true
}

/// Whether `goal` is reachable strictly after `from` without crossing `barrier`.
fn pos_reaches_without(body: &Body, from: MirPos, goal: MirPos, barrier: MirPos) -> bool {
    // If `barrier` sits at or before `goal` in `goal.bb`, any path entering
    // `goal.bb` from outside crosses `barrier` first, so only an in-block
    // path starting at or after `barrier` can reach `goal`.
    if goal.bb == barrier.bb && barrier.stmt <= goal.stmt {
        return from.bb == goal.bb && from.stmt >= barrier.stmt && from.stmt < goal.stmt;
    }
    if goal.bb == from.bb && goal.stmt > from.stmt {
        if barrier.bb == from.bb && barrier.stmt > from.stmt && barrier.stmt <= goal.stmt {
            return false;
        }
        return true;
    }
    if barrier.bb == from.bb && barrier.stmt > from.stmt {
        return false;
    }
    let n = body.blocks.len();
    let mut seen = vec![false; n];
    let mut stack = Vec::new();
    for succ in body.blocks[from.bb as usize].term.successors() {
        if let Some(slot) = seen.get_mut(succ as usize)
            && !*slot
        {
            *slot = true;
            stack.push(succ);
        }
    }
    while let Some(cur) = stack.pop() {
        if cur == goal.bb && cur == barrier.bb {
            if goal.stmt < barrier.stmt {
                return true;
            }
            continue;
        }
        if cur == goal.bb {
            return true;
        }
        if cur == barrier.bb {
            continue;
        }
        for succ in body.blocks[cur as usize].term.successors() {
            if let Some(slot) = seen.get_mut(succ as usize)
                && !*slot
            {
                *slot = true;
                stack.push(succ);
            }
        }
    }
    false
}

/// Whether there exists a path strictly after `start` to `target` passing
/// through `clobber` without crossing `barrier`.
fn clobbers_between(
    body: &Body,
    start: MirPos,
    target: MirPos,
    barrier: MirPos,
    clobber: MirPos,
) -> bool {
    pos_reaches_without(body, clobber, target, barrier)
        && pos_reaches_without(body, start, clobber, barrier)
}

/// Count every read of every local in `body`, including borrow edges and
/// non-local terminator destinations.
fn count_local_reads(body: &Body) -> Vec<u32> {
    let mut reads = vec![0u32; body.locals.len()];
    for d in &body.locals {
        if let Some(b) = d.borrows
            && let Some(r) = reads.get_mut(b as usize)
        {
            *r += 1;
        }
    }
    for blk in &body.blocks {
        for st in &blk.stmts {
            for l in statement_effects(&st.kind).0 {
                if let Some(r) = reads.get_mut(l as usize) {
                    *r += 1;
                }
            }
        }
        for l in terminator_reads(&blk.term) {
            if let Some(r) = reads.get_mut(l as usize) {
                *r += 1;
            }
        }
        if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } = &blk.term {
            match p {
                Place::Field { base, .. } | Place::Cell(base) => {
                    if let Some(r) = reads.get_mut(*base as usize) {
                        *r += 1;
                    }
                }
                Place::Index { base, index } => {
                    if let Some(r) = reads.get_mut(*base as usize) {
                        *r += 1;
                    }
                    if let Some(l) = index.local()
                        && let Some(r) = reads.get_mut(l as usize)
                    {
                        *r += 1;
                    }
                }
                Place::Local(_) | Place::Global(_) => {}
            }
        }
    }
    reads
}

enum UnwrapRewrite {
    Keep,
    ToParam0,
    ToLocal(LocalId),
    ToIfaceValue(LocalId),
    ToDelegateUnwrap(String),
}

struct UnwrapPlan {
    param0: LocalId,
    ret_locals: HashSet<LocalId>,
    stmt_rewrites: Vec<(usize, usize, UnwrapRewrite)>,
    retype_calls: Vec<(usize, usize, LocalId, String)>,
    direct_iface_rets: Vec<(BlockId, LocalId)>,
    dead_candidates: HashSet<LocalId>,
    delegate_deps: Vec<String>,
}

struct BoundEntrySig {
    params: Vec<&'static str>,
    ret: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SlotSpecKey {
    bare_name: String,
    slot: u32,
    extra_params: Vec<(crate::ty::Ty, crate::ty::Repr)>,
    ret_ty: crate::ty::Ty,
    ret_repr: crate::ty::Repr,
}

enum SlotArmKind {
    KeepCopy,
    InitUndef,
    IfaceNew { value: Operand, value_ll: &'static str, vtable: String },
    BoundIface(LocalId),
    FallbackBound,
}

struct UnboxSlotSkeleton {
    view: u32,
    ret_locals: HashSet<LocalId>,
    arms: Vec<(usize, usize, SlotArmKind)>,
    direct_iface_rets: Vec<(BlockId, LocalId)>,
    sum_get_locals: HashSet<LocalId>,
    dead_candidates: HashSet<LocalId>,
}

struct UnboxViewInfo {
    body_idx: usize,
    view: u32,
    param_is_unknown: bool,
    unwrap_plan: Option<UnwrapPlan>,
    unwrap_already_exists: bool,
    slot_skeleton: Option<UnboxSlotSkeleton>,
    direct_arms: HashMap<crate::ty::Ty, String>,
    has_self_iface_arm: bool,
}

impl UnboxViewInfo {
    fn can_unwrap(&self) -> bool {
        self.unwrap_plan.is_some() || self.unwrap_already_exists
    }
}

struct ElideCtx<'a> {
    desc_slot: Option<(crate::ty::SumSlot, u8)>,
    str_slot: Option<(crate::ty::SumSlot, u8)>,
    witnesses: &'a std::collections::BTreeMap<String, WitnessTable>,
    direct_witness_index: &'a HashMap<(u32, crate::ty::Ty), String>,
    classes: &'a HashMap<String, crate::infer::ClassInfo>,
    widened_or_twin: &'a HashSet<u32>,
    /// Shapes that appear as `!unwrapped` (boxed `TS_OBJ_DESC`) receivers in any
    /// witness table. When a widened shape is absent from this set, no runtime
    /// `Ty::Iface` value can hold a `TS_OBJ_DESC` with its `desc_id`, so
    /// `DescIs(iface, Exact(Ty::Shape(s)), tag=0)` only matches exact
    /// `TS_OBJ_PLAIN | (lid(s) << 8)` objects.
    boxed_shape_witnesses: &'a HashSet<u32>,
    /// Layout twins `t != s` per shape `s` from `Analysis::layout_twins`.
    shape_twins: &'a HashMap<u32, Vec<u32>>,
    /// Non-polymorphic, non-native classes guaranteed `inline_desc_ids` with a
    /// unique layout id in `emit.rs`.
    inline_exact_classes: &'a HashSet<String>,
    aliased_views: &'a std::collections::BTreeSet<u32>,
    shapes: &'a [crate::infer::Shape],
    unbox_views: &'a HashMap<String, UnboxViewInfo>,
    entry_sigs: &'a HashMap<String, BoundEntrySig>,
    existing_names: &'a HashSet<String>,
}

struct SumDescDef {
    pos: MirPos,
    tag: u8,
    value: Operand,
    ty: crate::ty::Ty,
}

struct UnboxDef {
    pos: MirPos,
    raw_name: String,
    bare_name: String,
    input: Operand,
}

#[derive(Clone, Copy)]
enum UnboxUseSite {
    Assign(usize, usize),
    Eval(usize, usize),
    Term(usize),
}

struct PendingSlotElision {
    use_site: UnboxUseSite,
    w_pos: MirPos,
    slot_raw_name: String,
    slot_bare_name: String,
    spec: SlotSpecKey,
    input: Operand,
    bound_args: Vec<Operand>,
    chain_locals: Vec<LocalId>,
    req_recv_stmts: Vec<(usize, usize)>,
    req_recv_terms: Vec<usize>,
}

/// Inspect a `ts.unbox.view.<K>(input: unknown) -> Ty::Iface(view)` body to
/// extract its direct `SumGet(Desc, T) -> IfaceNew(_, vt)` arms and whether it
/// handles `Desc(Ty::Iface(view))` directly.
fn inspect_unbox_view(
    body: &Body,
    witnesses: &std::collections::BTreeMap<String, WitnessTable>,
    view: u32,
) -> (HashMap<crate::ty::Ty, String>, bool) {
    use crate::ty::{SumSlot, Ty};

    let mut direct_arms: HashMap<Ty, String> = HashMap::default();
    let mut has_self_iface_arm = false;
    let Some(&param0) = body.params.first() else {
        return (direct_arms, false);
    };

    let nlocals = body.locals.len();
    let mut def_count = vec![0u32; nlocals];
    let mut is_param = vec![false; nlocals];
    for &p in &body.params {
        if let Some(d) = def_count.get_mut(p as usize) {
            *d += 1;
        }
        if let Some(f) = is_param.get_mut(p as usize) {
            *f = true;
        }
    }
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(l), _) = &st.kind
                && let Some(d) = def_count.get_mut(*l as usize)
            {
                *d += 1;
            }
        }
        if let Some(l) = terminator_writes(&blk.term)
            && let Some(d) = def_count.get_mut(l as usize)
        {
            *d += 1;
        }
    }

    let mut copy_defs: HashMap<LocalId, LocalId> = HashMap::default();
    let mut sum_get_desc_defs: HashMap<LocalId, (LocalId, Ty)> = HashMap::default();
    for blk in &body.blocks {
        for st in &blk.stmts {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            if is_param[*l as usize]
                || def_count[*l as usize] != 1
                || body.locals[*l as usize].cell
                || body.locals[*l as usize].boxed
            {
                continue;
            }
            match rv {
                RValue::Use(
                    Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                ) => {
                    copy_defs.insert(*l, *src);
                }
                RValue::SumGet {
                    value: Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                    ty,
                    slot: SumSlot::Desc,
                } => {
                    sum_get_desc_defs.insert(*l, (*src, ty.clone()));
                }
                _ => {}
            }
        }
    }

    let traces_to_param0 = |start: LocalId| -> bool {
        let mut cur = start;
        let mut seen: HashSet<LocalId> = HashSet::default();
        for _ in 0..16 {
            if cur == param0 {
                return true;
            }
            if !seen.insert(cur) {
                return false;
            }
            let Some(&src) = copy_defs.get(&cur) else {
                return false;
            };
            cur = src;
        }
        cur == param0
    };

    let resolve_desc_sum_get = |start: LocalId| -> Option<&Ty> {
        let mut cur = start;
        let mut seen: HashSet<LocalId> = HashSet::default();
        for _ in 0..16 {
            if !seen.insert(cur) {
                return None;
            }
            if let Some((sg_src, sg_ty)) = sum_get_desc_defs.get(&cur) {
                return traces_to_param0(*sg_src).then_some(sg_ty);
            }
            let &src = copy_defs.get(&cur)?;
            cur = src;
        }
        None
    };

    for bb in body.rpo() {
        for st in &body.blocks[bb as usize].stmts {
            match &st.kind {
                StmtKind::Assign(_, RValue::IfaceNew { value, vtable, .. }) => {
                    let (Operand::Copy(Place::Local(vl)) | Operand::Move(Place::Local(vl))) = value
                    else {
                        continue;
                    };
                    if let Some(sg_ty) = resolve_desc_sum_get(*vl)
                        && !sg_ty.is_opt()
                        && matches!(sg_ty, Ty::Class(_) | Ty::Shape(_) | Ty::Dict(_))
                        && witnesses
                            .get(vtable)
                            .is_some_and(|t| t.view == Some(view) && t.receiver == *sg_ty)
                    {
                        direct_arms.entry(sg_ty.clone()).or_insert_with(|| vtable.clone());
                    }
                }
                StmtKind::Assign(_, RValue::SumGet { value, ty, slot: SumSlot::Desc })
                    if *ty == Ty::Iface(view) =>
                {
                    if let Operand::Copy(Place::Local(vl)) | Operand::Move(Place::Local(vl)) =
                        value
                        && traces_to_param0(*vl)
                    {
                        has_self_iface_arm = true;
                    }
                }
                _ => {}
            }
        }
    }

    (direct_arms, has_self_iface_arm)
}

/// Validate a `ts.unbox.view.<K>(input: unknown | sum) -> Ty::Iface(K)` body
/// and plan its zero-allocation `ts.unbox.view.<K>.unwrap(input) -> unknown`
/// clone without cloning `src`. Returns `None` if any return path uses an
/// unrecognized pattern.
fn plan_unbox_unwrap(src: &Body, view_unbox_names: &HashSet<String>) -> Option<UnwrapPlan> {
    use crate::ty::Ty;

    if src.params.len() != 1 || src.params[0] != 0 {
        return None;
    }
    let param0 = src.params[0];
    let p0 = src.locals.get(param0 as usize)?;
    let param_is_unknown = p0.ty == Ty::Unknown;
    if (!param_is_unknown && !matches!(p0.ty, Ty::Sum(_))) || p0.cell || p0.boxed {
        return None;
    }
    if !matches!(src.ret.0, Ty::Iface(_)) {
        return None;
    }
    if src.is_async
        || src.is_generator
        || src.is_entry
        || src.is_worker
        || src.is_teardown
        || src.returns_bits
    {
        return None;
    }
    let self_bare = src.name.trim_start_matches('@');

    let reachable_order = src.rpo();
    let reachable: HashSet<BlockId> = reachable_order.iter().copied().collect();

    let nlocals = src.locals.len();
    let mut def_count = vec![0u32; nlocals];
    let mut def_pos: Vec<Option<MirPos>> = vec![None; nlocals];
    let mut is_param = vec![false; nlocals];
    for &p in &src.params {
        if let Some(d) = def_count.get_mut(p as usize) {
            *d += 1;
        }
        if let Some(f) = is_param.get_mut(p as usize) {
            *f = true;
        }
    }
    for (bb_idx, blk) in src.blocks.iter().enumerate() {
        let bb = bb_idx as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            if let StmtKind::Assign(Place::Local(l), _) = &st.kind
                && let Some(d) = def_count.get_mut(*l as usize)
            {
                *d += 1;
                def_pos[*l as usize] = Some(MirPos { bb, stmt: si });
            }
        }
        if let Some(l) = terminator_writes(&blk.term)
            && let Some(d) = def_count.get_mut(l as usize)
        {
            *d += 1;
            def_pos[l as usize] = Some(MirPos { bb, stmt: usize::MAX });
        }
    }
    // `param0` must never be reassigned inside the unboxer.
    if def_count[param0 as usize] != 1 {
        return None;
    }

    struct SumGetDef {
        pos: MirPos,
        src: LocalId,
        ty: Ty,
    }

    let mut copy_defs: HashMap<LocalId, (MirPos, LocalId)> = HashMap::default();
    let mut sum_get_defs: HashMap<LocalId, SumGetDef> = HashMap::default();
    let mut iface_new_defs: HashMap<LocalId, (MirPos, Operand)> = HashMap::default();
    let mut delegate_call_defs: HashMap<LocalId, (MirPos, String, String)> = HashMap::default();
    for (bb_idx, blk) in src.blocks.iter().enumerate() {
        let bb = bb_idx as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            if is_param[*l as usize]
                || def_count[*l as usize] != 1
                || src.locals[*l as usize].cell
                || src.locals[*l as usize].boxed
            {
                continue;
            }
            let pos = MirPos { bb, stmt: si };
            match rv {
                RValue::Use(
                    Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)),
                ) => {
                    copy_defs.insert(*l, (pos, *s));
                }
                RValue::SumGet {
                    value: Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)),
                    ty,
                    ..
                } => {
                    sum_get_defs.insert(*l, SumGetDef { pos, src: *s, ty: ty.clone() });
                }
                RValue::IfaceNew { value, .. } => {
                    iface_new_defs.insert(*l, (pos, value.clone()));
                }
                RValue::Call { func: Callee::Static(raw_name), args } if args.len() == 1 => {
                    let bare = raw_name.trim_start_matches('@');
                    if bare != self_bare && view_unbox_names.contains(bare) {
                        delegate_call_defs.insert(*l, (pos, raw_name.clone(), bare.to_string()));
                    }
                }
                _ => {}
            }
        }
    }

    let reads = count_local_reads(src);

    let traces_to_param0 = |start: LocalId| -> Option<Vec<LocalId>> {
        let mut cur = start;
        let mut chain = Vec::new();
        let mut seen: HashSet<LocalId> = HashSet::default();
        for _ in 0..16 {
            if cur == param0 {
                return Some(chain);
            }
            if !seen.insert(cur) {
                return None;
            }
            let &(_, prev) = copy_defs.get(&cur)?;
            chain.push(cur);
            cur = prev;
        }
        (cur == param0).then_some(chain)
    };

    let chase_to_sum_get = |start: LocalId| -> Option<(LocalId, MirPos, &Ty, Vec<LocalId>)> {
        let mut cur = start;
        let mut chain = Vec::new();
        let mut seen: HashSet<LocalId> = HashSet::default();
        for _ in 0..16 {
            if !seen.insert(cur) {
                return None;
            }
            if let Some(sg) = sum_get_defs.get(&cur) {
                traces_to_param0(sg.src)?;
                return Some((cur, sg.pos, &sg.ty, chain));
            }
            let &(_, prev) = copy_defs.get(&cur)?;
            chain.push(cur);
            cur = prev;
        }
        None
    };

    let mut ret_block_count = 0usize;
    let mut ret_locals: HashSet<LocalId> = HashSet::default();
    let mut direct_iface_rets: Vec<(BlockId, LocalId)> = Vec::new();
    for &bb in &reachable_order {
        match &src.blocks[bb as usize].term {
            Term::Return(None) => return None,
            Term::Return(Some(op)) => {
                ret_block_count += 1;
                match op {
                    Operand::Const(Const::Undef | Const::Null) => {}
                    Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                        if *l == param0 {
                            return None;
                        }
                        let decl = src.locals.get(*l as usize)?;
                        if decl.cell || decl.boxed || decl.borrows.is_some() {
                            return None;
                        }
                        if let Some(sg) = sum_get_defs.get(l) {
                            if matches!(sg.ty, Ty::Iface(_))
                                && !sg.ty.is_opt()
                                && traces_to_param0(sg.src).is_some()
                            {
                                direct_iface_rets.push((bb, *l));
                            } else {
                                return None;
                            }
                        } else {
                            ret_locals.insert(*l);
                        }
                    }
                    _ => return None,
                }
            }
            _ => {}
        }
    }
    if ret_block_count == 0 {
        return None;
    }

    // Expand `ret_locals` backward through pure single-def return-forwarding
    // copies (e.g. `ret_tmp = Use(Copy(out))`).
    loop {
        let mut added = Vec::new();
        for &r in &ret_locals {
            if let Some(&(_, src_l)) = copy_defs.get(&r)
                && src_l != param0
                && !ret_locals.contains(&src_l)
                && !sum_get_defs.contains_key(&src_l)
                && !iface_new_defs.contains_key(&src_l)
                && src
                    .locals
                    .get(src_l as usize)
                    .is_some_and(|d| !d.cell && !d.boxed && d.borrows.is_none())
            {
                added.push(src_l);
            }
        }
        if added.is_empty() {
            break;
        }
        ret_locals.extend(added);
    }

    // Verify no `r` in `ret_locals` is borrowed, written by a terminator,
    // touched in an unreachable block, or read outside `Term::Return` /
    // return-carrier forwarding copies.
    for d in &src.locals {
        if d.borrows.is_some_and(|b| ret_locals.contains(&b)) {
            return None;
        }
    }
    for (bb_idx, blk) in src.blocks.iter().enumerate() {
        let bb = bb_idx as BlockId;
        let is_reach = reachable.contains(&bb);
        for st in &blk.stmts {
            let (st_reads, st_write) = statement_effects(&st.kind);
            if !is_reach {
                if st_write.is_some_and(|w| ret_locals.contains(&w))
                    || st_reads.iter().any(|l| ret_locals.contains(l))
                {
                    return None;
                }
                continue;
            }
            if let StmtKind::Assign(
                Place::Local(dst),
                RValue::Use(Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s))),
            ) = &st.kind
                && ret_locals.contains(dst)
                && ret_locals.contains(s)
            {
                continue;
            }
            if st_reads.iter().any(|l| ret_locals.contains(l)) {
                return None;
            }
        }
        if terminator_writes(&blk.term).is_some_and(|w| ret_locals.contains(&w)) {
            return None;
        }
        if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } = &blk.term {
            match p {
                Place::Field { base, .. } | Place::Cell(base) if ret_locals.contains(base) => {
                    return None;
                }
                Place::Index { base, index }
                    if ret_locals.contains(base)
                        || index.local().is_some_and(|l| ret_locals.contains(&l)) =>
                {
                    return None;
                }
                _ => {}
            }
        }
        if !is_reach {
            if terminator_reads(&blk.term).iter().any(|l| ret_locals.contains(l)) {
                return None;
            }
            continue;
        }
        if !matches!(
            &blk.term,
            Term::Return(Some(Operand::Copy(Place::Local(_)) | Operand::Move(Place::Local(_))))
        ) && terminator_reads(&blk.term).iter().any(|l| ret_locals.contains(l))
        {
            return None;
        }
    }

    let classify_iface_val = |val_op: &Operand,
                              use_pos: MirPos,
                              dead: &mut HashSet<LocalId>|
     -> Option<UnwrapRewrite> {
        let val_l = match val_op {
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
            _ => return None,
        };
        if param_is_unknown
            && let Some(chain) = traces_to_param0(val_l)
        {
            dead.extend(chain);
            return Some(UnwrapRewrite::ToParam0);
        }
        if let Some((got_l, sg_pos, sg_ty, chain)) = chase_to_sum_get(val_l) {
            if !cfg_dominates(src, sg_pos, use_pos) {
                return None;
            }
            if matches!(sg_ty, Ty::Iface(_)) && !sg_ty.is_opt() {
                dead.extend(chain);
                return Some(UnwrapRewrite::ToIfaceValue(got_l));
            }
            if param_is_unknown && !sg_ty.is_opt() {
                dead.insert(got_l);
                dead.extend(chain);
                return Some(UnwrapRewrite::ToParam0);
            }
            return None;
        }
        if let Some(d) = src.locals.get(val_l as usize)
            && d.ty == Ty::Unknown
            && !d.cell
            && !d.boxed
            && def_count.get(val_l as usize).copied() == Some(1)
            && def_pos[val_l as usize].is_none_or(|p| cfg_dominates(src, p, use_pos))
        {
            return Some(UnwrapRewrite::ToLocal(val_l));
        }
        None
    };

    let mut stmt_rewrites: Vec<(usize, usize, UnwrapRewrite)> = Vec::new();
    let mut retype_calls: Vec<(usize, usize, LocalId, String)> = Vec::new();
    let mut dead_candidates: HashSet<LocalId> = HashSet::default();
    let mut delegate_deps: Vec<String> = Vec::new();
    for &bb in &reachable_order {
        let bb_idx = bb as usize;
        for (si, st) in src.blocks[bb_idx].stmts.iter().enumerate() {
            let StmtKind::Assign(Place::Local(r), rv) = &st.kind else { continue };
            if !ret_locals.contains(r) {
                continue;
            }
            let use_pos = MirPos { bb, stmt: si };
            let rw = match rv {
                RValue::Use(Operand::Const(Const::Undef | Const::Null)) => UnwrapRewrite::Keep,
                RValue::Use(
                    Operand::Copy(Place::Local(src_l)) | Operand::Move(Place::Local(src_l)),
                ) => {
                    if ret_locals.contains(src_l) {
                        UnwrapRewrite::Keep
                    } else if let Some((got_l, sg_pos, sg_ty, chain)) = chase_to_sum_get(*src_l) {
                        if matches!(sg_ty, Ty::Iface(_))
                            && !sg_ty.is_opt()
                            && cfg_dominates(src, sg_pos, use_pos)
                        {
                            dead_candidates.extend(chain);
                            UnwrapRewrite::ToIfaceValue(got_l)
                        } else {
                            return None;
                        }
                    } else if let Some((in_pos, inner_op)) = iface_new_defs.get(src_l)
                        && reads.get(*src_l as usize).copied() == Some(1)
                        && cfg_dominates(src, *in_pos, use_pos)
                    {
                        let rw = classify_iface_val(inner_op, use_pos, &mut dead_candidates)?;
                        dead_candidates.insert(*src_l);
                        rw
                    } else if let Some((c_pos, raw_name, bare)) = delegate_call_defs.get(src_l)
                        && reads.get(*src_l as usize).copied() == Some(1)
                        && cfg_dominates(src, *c_pos, use_pos)
                        && src
                            .locals
                            .get(*src_l as usize)
                            .is_some_and(|d| d.borrows.is_none())
                        && !src.locals.iter().any(|d| d.borrows == Some(*src_l))
                    {
                        delegate_deps.push(bare.clone());
                        retype_calls.push((
                            c_pos.bb as usize,
                            c_pos.stmt,
                            *src_l,
                            format!("{raw_name}.unwrap"),
                        ));
                        UnwrapRewrite::Keep
                    } else {
                        return None;
                    }
                }
                RValue::IfaceNew { value, .. } => {
                    classify_iface_val(value, use_pos, &mut dead_candidates)?
                }
                RValue::ViewOf { value, .. } | RValue::Recast { value, .. } => {
                    let val_l = match value {
                        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
                        _ => return None,
                    };
                    let (got_l, sg_pos, sg_ty, chain) = chase_to_sum_get(val_l)?;
                    if matches!(sg_ty, Ty::Iface(_))
                        && !sg_ty.is_opt()
                        && cfg_dominates(src, sg_pos, use_pos)
                    {
                        dead_candidates.extend(chain);
                        UnwrapRewrite::ToIfaceValue(got_l)
                    } else {
                        return None;
                    }
                }
                RValue::Call { func: Callee::Static(raw_name), args } if args.len() == 1 => {
                    let bare = raw_name.trim_start_matches('@');
                    if bare != self_bare && view_unbox_names.contains(bare) {
                        delegate_deps.push(bare.to_string());
                        UnwrapRewrite::ToDelegateUnwrap(format!("{raw_name}.unwrap"))
                    } else {
                        return None;
                    }
                }
                _ => return None,
            };
            stmt_rewrites.push((bb_idx, si, rw));
        }
    }

    delegate_deps.sort();
    delegate_deps.dedup();
    Some(UnwrapPlan {
        param0,
        ret_locals,
        stmt_rewrites,
        retype_calls,
        direct_iface_rets,
        dead_candidates,
        delegate_deps,
    })
}

/// Clone `src` (`ts.unbox.view.<K>`) and apply a validated `UnwrapPlan` to
/// synthesize `ts.unbox.view.<K>.unwrap(input) -> unknown`.
fn apply_unbox_unwrap(src: &Body, plan: UnwrapPlan) -> Body {
    use crate::ty::{Repr, Ty};

    let mut body = src.clone();
    let bare = src.name.trim_start_matches('@');
    body.name = format!("{bare}.unwrap");
    body.ret = (Ty::Unknown, Repr::F64);
    body.small = false;
    body.cold = false;
    body.noinline = false;

    for &r in &plan.ret_locals {
        if let Some(d) = body.locals.get_mut(r as usize) {
            d.ty = Ty::Unknown;
            d.repr = Repr::F64;
        }
    }

    for (bb_idx, si, local, unwrap_callee) in plan.retype_calls {
        if let Some(d) = body.locals.get_mut(local as usize) {
            d.ty = Ty::Unknown;
            d.repr = Repr::F64;
        }
        if let StmtKind::Assign(_, RValue::Call { func, .. }) =
            &mut body.blocks[bb_idx].stmts[si].kind
        {
            *func = Callee::Static(unwrap_callee);
        }
    }

    for (bb_idx, si, rw) in plan.stmt_rewrites {
        if let StmtKind::Assign(_, rv) = &mut body.blocks[bb_idx].stmts[si].kind {
            match rw {
                UnwrapRewrite::Keep => {}
                UnwrapRewrite::ToParam0 => {
                    *rv = RValue::Use(Operand::Copy(Place::Local(plan.param0)));
                }
                UnwrapRewrite::ToLocal(l) => {
                    *rv = RValue::Use(Operand::Copy(Place::Local(l)));
                }
                UnwrapRewrite::ToIfaceValue(got_l) => {
                    *rv = RValue::Call {
                        func: Callee::Runtime("ts_iface_value"),
                        args: vec![Operand::Copy(Place::Local(got_l))],
                    };
                }
                UnwrapRewrite::ToDelegateUnwrap(unwrap_callee) => {
                    if let RValue::Call { func, .. } = rv {
                        *func = Callee::Static(unwrap_callee);
                    }
                }
            }
        }
    }

    for (bb, got_l) in plan.direct_iface_rets {
        let ret_unk = body.new_local(Ty::Unknown, Repr::F64, None);
        let blk = &mut body.blocks[bb as usize];
        blk.stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(ret_unk),
                RValue::Call {
                    func: Callee::Runtime("ts_iface_value"),
                    args: vec![Operand::Copy(Place::Local(got_l))],
                },
            ),
            blk.span,
        ));
        blk.term = Term::Return(Some(Operand::Copy(Place::Local(ret_unk))));
    }

    if !plan.dead_candidates.is_empty() {
        loop {
            let reads = count_local_reads(&body);
            let mut removed = false;
            for blk in &mut body.blocks {
                blk.stmts.retain(|st| {
                    if let StmtKind::Assign(
                        Place::Local(l),
                        RValue::SumGet { .. } | RValue::IfaceNew { .. } | RValue::Use(_),
                    ) = &st.kind
                        && plan.dead_candidates.contains(l)
                        && reads.get(*l as usize).copied() == Some(0)
                    {
                        removed = true;
                        return false;
                    }
                    true
                });
            }
            if !removed {
                break;
            }
        }
    }

    body
}

enum SlotLookup<'a> {
    Entry(&'a str),
    Null,
    OutOfBounds,
}

fn lookup_witness_slot(table: &WitnessTable, slot: u32) -> SlotLookup<'_> {
    let idx = slot as usize;
    if idx < table.entries.len() {
        match table.entries[idx].as_deref() {
            Some(name) if !name.is_empty() => SlotLookup::Entry(name),
            _ => SlotLookup::Null,
        }
    } else {
        let pidx = idx - table.entries.len();
        if pidx < table.properties.len() {
            match table.properties[pidx].as_deref() {
                Some(name) if !name.is_empty() => SlotLookup::Entry(name),
                _ => SlotLookup::Null,
            }
        } else {
            SlotLookup::OutOfBounds
        }
    }
}

fn bound_entry_sig_of_body(body: &Body) -> Option<BoundEntrySig> {
    use crate::ty::Ty;

    if body.env_shape.is_some()
        || body.is_entry
        || body.is_worker
        || body.is_teardown
        || body.coroutine.is_some()
        || body.returns_bits
    {
        return None;
    }
    let params: Vec<&'static str> = body
        .params
        .iter()
        .map(|&p| {
            let d = &body.locals[p as usize];
            if d.boxed || d.cell || d.ty == Ty::Void {
                "ptr"
            } else {
                d.ty.ll_repr(body.repr_of(p))
            }
        })
        .collect();
    let ret = body.ret.0.ll_ret_repr(body.ret.1);
    Some(BoundEntrySig { params, ret })
}

fn build_bound_entry_sigs(bodies: &[Body]) -> HashMap<String, BoundEntrySig> {
    let mut out = HashMap::default();
    for body in bodies {
        if let Some(sig) = bound_entry_sig_of_body(body) {
            out.insert(body.name.trim_start_matches('@').to_string(), sig);
        }
    }
    out
}

fn simple_operand_ll(body: &Body, op: &Operand) -> Option<&'static str> {
    match op {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            let d = body.locals.get(*l as usize)?;
            Some(if d.boxed || d.cell { "ptr" } else { d.ty.ll_repr(body.repr_of(*l)) })
        }
        Operand::Const(c) => Some(match c {
            Const::Int(_) | Const::FrameSize(_) => "i64",
            Const::F64(_) => "double",
            Const::Bool(_) => "i1",
            Const::Str(_)
            | Const::Null
            | Const::Undef
            | Const::FnRef(_)
            | Const::Global(_)
            | Const::ElemOps(_)
            | Const::ValueOps(_)
            | Const::CloneOf(_)
            | Const::ShareOf(_)
            | Const::PublishOf(_)
            | Const::AnyOps(_)
            | Const::BigIntSlot(_)
            | Const::IntlSlot(_) => "ptr",
        }),
        _ => None,
    }
}

fn default_const_for_ret(ret_ty: &crate::ty::Ty, ret_repr: crate::ty::Repr) -> Option<Operand> {
    use crate::ty::Ty;

    match ret_ty.ll_ret_repr(ret_repr) {
        "ptr" => Some(Operand::Const(Const::Undef)),
        "i1" => Some(Operand::Const(Const::Bool(false))),
        "i64" => Some(Operand::Const(Const::Int(0))),
        "double" => {
            if matches!(ret_ty, Ty::Opt(inner, _) if inner.is_num()) {
                Some(Operand::Const(Const::F64(crate::ty::OPT_NUM_UNDEF)))
            } else {
                Some(Operand::Const(Const::F64(0.0f64.to_bits())))
            }
        }
        _ => None,
    }
}

fn slot_body_name(
    raw_name: &str,
    slot: u32,
    extra_params: &[(crate::ty::Ty, crate::ty::Repr)],
    ret_ty: &crate::ty::Ty,
    ret_repr: crate::ty::Repr,
) -> String {
    use crate::ty::{Repr, Ty};

    if extra_params == [(Ty::Num, Repr::Int)] && *ret_ty == Ty::Unknown && ret_repr == Repr::F64 {
        return format!("{raw_name}.slot.{slot}");
    }
    let sig = format!("{extra_params:?}|{ret_ty:?}|{ret_repr:?}");
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in sig.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{raw_name}.slot.{slot}.{hash:016x}")
}

/// Compute per-local effective definition counts and positions, treating an
/// `ENTRY`-block `l = undefined` initializer as a non-definition whenever `l`
/// has exactly one real definition that strictly dominates every read of `l`.
fn compute_effective_defs(body: &Body) -> (Vec<u32>, Vec<bool>, Vec<Option<MirPos>>) {
    let nlocals = body.locals.len();
    let mut real_defs = vec![0u32; nlocals];
    let mut entry_undefs = vec![0u32; nlocals];
    let mut is_param = vec![false; nlocals];
    let mut def_pos: Vec<Option<MirPos>> = vec![None; nlocals];
    for &p in &body.params {
        if let Some(d) = real_defs.get_mut(p as usize) {
            *d += 1;
        }
        if let Some(f) = is_param.get_mut(p as usize) {
            *f = true;
        }
    }
    for (bb_idx, blk) in body.blocks.iter().enumerate() {
        let bb = bb_idx as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            if let StmtKind::Assign(Place::Local(l), rv) = &st.kind
                && (*l as usize) < nlocals
            {
                if bb == ENTRY && matches!(rv, RValue::Use(Operand::Const(Const::Undef))) {
                    entry_undefs[*l as usize] += 1;
                } else {
                    real_defs[*l as usize] += 1;
                    def_pos[*l as usize] = Some(MirPos { bb, stmt: si });
                }
            }
        }
        if let Some(l) = terminator_writes(&blk.term)
            && (l as usize) < nlocals
        {
            real_defs[l as usize] += 1;
            def_pos[l as usize] = Some(MirPos { bb, stmt: usize::MAX });
        }
    }
    // Collect candidate locals that have an ENTRY undef init + 1 real def.
    let mut candidates: HashSet<LocalId> = HashSet::default();
    for l in 0..nlocals {
        if !is_param[l] && entry_undefs[l] > 0 && real_defs[l] == 1 && def_pos[l].is_some() {
            candidates.insert(l as LocalId);
        }
    }
    if !candidates.is_empty() {
        let mut invalidated: HashSet<LocalId> = HashSet::default();
        for (bb_idx, blk) in body.blocks.iter().enumerate() {
            let bb = bb_idx as BlockId;
            for (si, st) in blk.stmts.iter().enumerate() {
                let use_pos = MirPos { bb, stmt: si };
                let (reads, _) = statement_effects(&st.kind);
                for r in reads {
                    if candidates.contains(&r)
                        && !invalidated.contains(&r)
                        && let Some(rpos) = def_pos[r as usize]
                        && !cfg_dominates(body, rpos, use_pos)
                    {
                        invalidated.insert(r);
                    }
                }
            }
            let term_pos = MirPos { bb, stmt: usize::MAX };
            for r in terminator_reads(&blk.term) {
                if candidates.contains(&r)
                    && !invalidated.contains(&r)
                    && let Some(rpos) = def_pos[r as usize]
                    && !cfg_dominates(body, rpos, term_pos)
                {
                    invalidated.insert(r);
                }
            }
        }
        for l in invalidated {
            candidates.remove(&l);
        }
    }
    let mut def_count = vec![0u32; nlocals];
    for l in 0..nlocals {
        if candidates.contains(&(l as LocalId)) {
            def_count[l] = 1;
        } else {
            def_count[l] = real_defs[l] + entry_undefs[l];
        }
    }
    (def_count, is_param, def_pos)
}

/// Validate a `ts.unbox.view.<K>(input: unknown) -> Ty::Iface(view)` body once
/// and extract its return-arm skeleton for synthesizing specialized
/// `ts.unbox.view.<K>.slot.<S>` helpers.
fn plan_unbox_slot_skeleton(src: &Body) -> Option<UnboxSlotSkeleton> {
    use crate::ty::Ty;

    if src.params.len() != 1 || src.params[0] != 0 || src.argc.is_some() {
        return None;
    }
    if src.blocks.iter().any(|b| b.catches) {
        return None;
    }
    if let Some(pad) = src.fallback_pad
        && !src
            .blocks
            .get(pad as usize)
            .is_some_and(|b| !b.catches && matches!(b.term, Term::Resume))
    {
        return None;
    }
    let param0 = src.params[0];
    let p0 = src.locals.get(param0 as usize)?;
    if p0.ty != Ty::Unknown || p0.cell || p0.boxed {
        return None;
    }
    let Ty::Iface(view) = src.ret.0 else {
        return None;
    };
    if src.is_async
        || src.is_generator
        || src.is_entry
        || src.is_worker
        || src.is_teardown
        || src.returns_bits
    {
        return None;
    }

    let reachable_order = src.rpo();
    let reachable: HashSet<BlockId> = reachable_order.iter().copied().collect();

    let (def_count, is_param, _) = compute_effective_defs(src);
    if def_count[param0 as usize] != 1 {
        return None;
    }

    struct SumGetDef {
        src: LocalId,
        ty: Ty,
    }

    let mut copy_defs: HashMap<LocalId, (MirPos, LocalId)> = HashMap::default();
    let mut sum_get_defs: HashMap<LocalId, SumGetDef> = HashMap::default();
    let mut sum_get_locals: HashSet<LocalId> = HashSet::default();
    let mut iface_new_defs: HashMap<LocalId, (MirPos, Operand, String)> = HashMap::default();
    for (bb_idx, blk) in src.blocks.iter().enumerate() {
        let bb = bb_idx as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            if is_param[*l as usize]
                || def_count[*l as usize] != 1
                || src.locals[*l as usize].cell
                || src.locals[*l as usize].boxed
            {
                continue;
            }
            let pos = MirPos { bb, stmt: si };
            match rv {
                RValue::Use(
                    Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)),
                ) => {
                    copy_defs.insert(*l, (pos, *s));
                }
                RValue::SumGet {
                    value: Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)),
                    ty,
                    ..
                } => {
                    sum_get_defs.insert(*l, SumGetDef { src: *s, ty: ty.clone() });
                    sum_get_locals.insert(*l);
                }
                RValue::IfaceNew { value, vtable, .. } => {
                    iface_new_defs.insert(*l, (pos, value.clone(), vtable.clone()));
                }
                _ => {}
            }
        }
    }

    let reads = count_local_reads(src);

    let traces_to_param0 = |start: LocalId| -> bool {
        let mut cur = start;
        let mut seen: HashSet<LocalId> = HashSet::default();
        for _ in 0..16 {
            if cur == param0 {
                return true;
            }
            if !seen.insert(cur) {
                return false;
            }
            let Some(&(_, prev)) = copy_defs.get(&cur) else {
                return false;
            };
            cur = prev;
        }
        cur == param0
    };

    let mut ret_block_count = 0usize;
    let mut ret_locals: HashSet<LocalId> = HashSet::default();
    let mut direct_iface_rets: Vec<(BlockId, LocalId)> = Vec::new();
    for &bb in &reachable_order {
        match &src.blocks[bb as usize].term {
            Term::Return(None) => return None,
            Term::Return(Some(op)) => {
                ret_block_count += 1;
                match op {
                    Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                        if *l == param0 {
                            return None;
                        }
                        let decl = src.locals.get(*l as usize)?;
                        if decl.cell || decl.boxed || decl.borrows.is_some() {
                            return None;
                        }
                        if let Some(sg) = sum_get_defs.get(l) {
                            if sg.ty == Ty::Iface(view) && traces_to_param0(sg.src) {
                                direct_iface_rets.push((bb, *l));
                            } else {
                                return None;
                            }
                        } else {
                            ret_locals.insert(*l);
                        }
                    }
                    // Reject null/undef/constant returns so `ts_require_property_receiver`
                    // on a non-optional `ts.unbox.view.<K>` return is provably a no-op.
                    _ => return None,
                }
            }
            _ => {}
        }
    }
    if ret_block_count == 0 {
        return None;
    }

    loop {
        let mut added = Vec::new();
        for &r in &ret_locals {
            if let Some(&(_, src_l)) = copy_defs.get(&r)
                && src_l != param0
                && !ret_locals.contains(&src_l)
                && !sum_get_defs.contains_key(&src_l)
                && !iface_new_defs.contains_key(&src_l)
                && src
                    .locals
                    .get(src_l as usize)
                    .is_some_and(|d| !d.cell && !d.boxed && d.borrows.is_none())
            {
                added.push(src_l);
            }
        }
        if added.is_empty() {
            break;
        }
        ret_locals.extend(added);
    }

    for d in &src.locals {
        if d.borrows.is_some_and(|b| ret_locals.contains(&b)) {
            return None;
        }
    }
    for (bb_idx, blk) in src.blocks.iter().enumerate() {
        let bb = bb_idx as BlockId;
        let is_reach = reachable.contains(&bb);
        for st in &blk.stmts {
            let (st_reads, st_write) = statement_effects(&st.kind);
            if !is_reach {
                if st_write.is_some_and(|w| ret_locals.contains(&w))
                    || st_reads.iter().any(|l| ret_locals.contains(l))
                {
                    return None;
                }
                continue;
            }
            if let StmtKind::Assign(
                Place::Local(dst),
                RValue::Use(Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s))),
            ) = &st.kind
                && ret_locals.contains(dst)
                && ret_locals.contains(s)
            {
                continue;
            }
            if st_reads.iter().any(|l| ret_locals.contains(l)) {
                return None;
            }
        }
        if terminator_writes(&blk.term).is_some_and(|w| ret_locals.contains(&w)) {
            return None;
        }
        if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } = &blk.term {
            match p {
                Place::Field { base, .. } | Place::Cell(base) if ret_locals.contains(base) => {
                    return None;
                }
                Place::Index { base, index }
                    if ret_locals.contains(base)
                        || index.local().is_some_and(|l| ret_locals.contains(&l)) =>
                {
                    return None;
                }
                _ => {}
            }
        }
        if !is_reach {
            if terminator_reads(&blk.term).iter().any(|l| ret_locals.contains(l)) {
                return None;
            }
            continue;
        }
        if !matches!(
            &blk.term,
            Term::Return(Some(Operand::Copy(Place::Local(_)) | Operand::Move(Place::Local(_))))
        ) && terminator_reads(&blk.term).iter().any(|l| ret_locals.contains(l))
        {
            return None;
        }
    }

    let mut arms: Vec<(usize, usize, SlotArmKind)> = Vec::new();
    let mut dead_candidates: HashSet<LocalId> = HashSet::default();
    let mut has_iface_new_arm = false;
    for &bb in &reachable_order {
        let bb_idx = bb as usize;
        for (si, st) in src.blocks[bb_idx].stmts.iter().enumerate() {
            let StmtKind::Assign(Place::Local(r), rv) = &st.kind else { continue };
            if !ret_locals.contains(r) {
                continue;
            }
            let use_pos = MirPos { bb, stmt: si };
            let arm = match rv {
                RValue::Use(Operand::Const(Const::Undef))
                    if bb == ENTRY && !matches!(src.blocks[ENTRY as usize].term, Term::Return(_)) =>
                {
                    SlotArmKind::InitUndef
                }
                RValue::Use(
                    Operand::Copy(Place::Local(src_l)) | Operand::Move(Place::Local(src_l)),
                ) => {
                    if ret_locals.contains(src_l) {
                        SlotArmKind::KeepCopy
                    } else if let Some((in_pos, inner_op, vtable)) = iface_new_defs.get(src_l)
                        && reads.get(*src_l as usize).copied() == Some(1)
                        && cfg_dominates(src, *in_pos, use_pos)
                    {
                        if let Some(value_ll) = simple_operand_ll(src, inner_op) {
                            dead_candidates.insert(*src_l);
                            has_iface_new_arm = true;
                            SlotArmKind::IfaceNew {
                                value: inner_op.clone(),
                                value_ll,
                                vtable: vtable.clone(),
                            }
                        } else {
                            SlotArmKind::FallbackBound
                        }
                    } else if src
                        .locals
                        .get(*src_l as usize)
                        .is_some_and(|d| !d.cell && !d.boxed && d.ty == Ty::Iface(view))
                    {
                        SlotArmKind::BoundIface(*src_l)
                    } else {
                        return None;
                    }
                }
                RValue::IfaceNew { value, vtable, .. } => {
                    if let Some(value_ll) = simple_operand_ll(src, value) {
                        has_iface_new_arm = true;
                        SlotArmKind::IfaceNew {
                            value: value.clone(),
                            value_ll,
                            vtable: vtable.clone(),
                        }
                    } else {
                        SlotArmKind::FallbackBound
                    }
                }
                RValue::ViewOf { .. } | RValue::Recast { .. } | RValue::Call { .. } => {
                    SlotArmKind::FallbackBound
                }
                _ => return None,
            };
            arms.push((bb_idx, si, arm));
        }
    }

    if !has_iface_new_arm {
        return None;
    }

    Some(UnboxSlotSkeleton {
        view,
        ret_locals,
        arms,
        direct_iface_rets,
        sum_get_locals,
        dead_candidates,
    })
}

enum ResolvedSlotArm {
    StaticCall(String),
    Const(Operand),
    VoidNoop,
    FallbackBound,
}

fn extra_param_call_lls(extra_params: &[(crate::ty::Ty, crate::ty::Repr)]) -> Vec<&'static str> {
    let last = extra_params.len().saturating_sub(1);
    extra_params
        .iter()
        .enumerate()
        .map(|(i, (ty, repr))| {
            if i == last {
                "i64"
            } else {
                let ll = ty.ll_repr(*repr);
                if ll == "i64" { "double" } else { ll }
            }
        })
        .collect()
}

fn resolve_iface_slot_arm(
    witnesses: &std::collections::BTreeMap<String, WitnessTable>,
    entry_sigs: &HashMap<String, BoundEntrySig>,
    view: u32,
    vtable: &str,
    slot: u32,
    value_ll: &'static str,
    call_extra_lls: &[&'static str],
    ret_ty: &crate::ty::Ty,
    ret_repr: crate::ty::Repr,
) -> ResolvedSlotArm {
    let Some(table) = witnesses.get(vtable) else {
        return ResolvedSlotArm::FallbackBound;
    };
    if table.view != Some(view) {
        return ResolvedSlotArm::FallbackBound;
    }
    let ret_ll = ret_ty.ll_ret_repr(ret_repr);
    match lookup_witness_slot(table, slot) {
        SlotLookup::OutOfBounds => ResolvedSlotArm::FallbackBound,
        SlotLookup::Null => {
            if ret_ll == "void" {
                ResolvedSlotArm::VoidNoop
            } else if let Some(op) = default_const_for_ret(ret_ty, ret_repr) {
                ResolvedSlotArm::Const(op)
            } else {
                ResolvedSlotArm::FallbackBound
            }
        }
        SlotLookup::Entry(entry_name) => {
            if value_ll != "ptr" {
                return ResolvedSlotArm::FallbackBound;
            }
            let Some(sig) = entry_sigs.get(entry_name.trim_start_matches('@')) else {
                return ResolvedSlotArm::FallbackBound;
            };
            if sig.params.len() == 1 + call_extra_lls.len()
                && sig.params[0] == "ptr"
                && sig.ret == ret_ll
                && sig.params[1..].iter().zip(call_extra_lls).all(|(a, b)| a == b)
            {
                ResolvedSlotArm::StaticCall(entry_name.to_string())
            } else {
                ResolvedSlotArm::FallbackBound
            }
        }
    }
}

fn can_elide_slot(
    skeleton: &UnboxSlotSkeleton,
    slot: u32,
    extra_params: &[(crate::ty::Ty, crate::ty::Repr)],
    ret_ty: &crate::ty::Ty,
    ret_repr: crate::ty::Repr,
    witnesses: &std::collections::BTreeMap<String, WitnessTable>,
    entry_sigs: &HashMap<String, BoundEntrySig>,
) -> bool {
    let call_extra_lls = extra_param_call_lls(extra_params);
    skeleton.arms.iter().any(|(_, _, arm)| {
        let SlotArmKind::IfaceNew { value_ll, vtable, .. } = arm else {
            return false;
        };
        !matches!(
            resolve_iface_slot_arm(
                witnesses,
                entry_sigs,
                skeleton.view,
                vtable,
                slot,
                value_ll,
                &call_extra_lls,
                ret_ty,
                ret_repr,
            ),
            ResolvedSlotArm::FallbackBound
        )
    })
}

fn shift_local_id(l: &mut LocalId, shift: LocalId) {
    if *l >= 1 {
        *l += shift;
    }
}

fn shift_place_locals(p: &mut Place, shift: LocalId) {
    match p {
        Place::Local(l) | Place::Field { base: l, .. } | Place::Cell(l) => {
            shift_local_id(l, shift);
        }
        Place::Index { base, index } => {
            shift_local_id(base, shift);
            shift_operand_locals(index, shift);
        }
        Place::Global(_) => {}
    }
}

fn shift_operand_locals(o: &mut Operand, shift: LocalId) {
    if let Operand::Copy(p) | Operand::Move(p) = o {
        shift_place_locals(p, shift);
    }
}

fn shift_callee_locals(func: &mut Callee, shift: LocalId) {
    match func {
        Callee::Static(_) | Callee::Runtime(_) | Callee::Native(_) | Callee::Intrinsic(..) => {}
        Callee::Virtual { recv, .. }
        | Callee::Closure(recv)
        | Callee::Bound { witness: recv, .. }
        | Callee::Lambda { closure: recv, .. }
        | Callee::Foreign { ptr: recv, .. } => shift_operand_locals(recv, shift),
    }
}

fn shift_rvalue_locals(rv: &mut RValue, shift: LocalId) {
    match rv {
        RValue::Use(o)
        | RValue::Unary(_, o)
        | RValue::Cast { val: o, .. }
        | RValue::Len(o)
        | RValue::Member { of: o, .. }
        | RValue::NewCell(o)
        | RValue::Box(o, _)
        | RValue::Unbox(o, _)
        | RValue::ToBits(o)
        | RValue::FromBits(o, _)
        | RValue::IsInstance { value: o, .. }
        | RValue::IsExactClass { value: o, .. }
        | RValue::UnionTag { value: o, .. }
        | RValue::UnionIndex(o)
        | RValue::SumNew { value: o, .. }
        | RValue::SumTag(o)
        | RValue::DescIs { value: o, .. }
        | RValue::DescWord(o)
        | RValue::DescId(o)
        | RValue::IfaceNew { value: o, .. }
        | RValue::ViewOf { value: o, .. }
        | RValue::Recast { value: o, .. }
        | RValue::IfaceIdentity(o)
        | RValue::SumGet { value: o, .. }
        | RValue::SumRetag { value: o, .. } => shift_operand_locals(o, shift),
        RValue::Binary(_, a, b) => {
            shift_operand_locals(a, shift);
            shift_operand_locals(b, shift);
        }
        RValue::Integer { args, .. }
        | RValue::New { args, .. }
        | RValue::Array { items: args, .. }
        | RValue::Closure { env: args, .. }
        | RValue::ConcatN(args)
        | RValue::AppendN(args) => {
            for a in args {
                shift_operand_locals(a, shift);
            }
        }
        RValue::Object { fields, spread, .. } => {
            for f in fields {
                shift_operand_locals(f, shift);
            }
            for (w, _) in spread {
                shift_operand_locals(w, shift);
            }
        }
        RValue::Tuple { items, length, .. } => {
            shift_operand_locals(length, shift);
            for item in items {
                shift_operand_locals(item, shift);
            }
        }
        RValue::Load(p) => shift_place_locals(p, shift),
        RValue::Call { func, args } => {
            shift_callee_locals(func, shift);
            for a in args {
                shift_operand_locals(a, shift);
            }
        }
        RValue::NapiFrom(inner) => {
            shift_operand_locals(&mut inner.0, shift);
            shift_operand_locals(&mut inner.3, shift);
        }
        RValue::NapiInto(inner) => shift_operand_locals(&mut inner.0, shift),
        RValue::NapiCall(inner) => {
            shift_operand_locals(&mut inner.0, shift);
            shift_operand_locals(&mut inner.1, shift);
            for a in &mut inner.2 {
                shift_operand_locals(a, shift);
            }
            shift_operand_locals(&mut inner.3, shift);
        }
        RValue::NapiNew(inner) => {
            shift_operand_locals(&mut inner.0, shift);
            for a in &mut inner.1 {
                shift_operand_locals(a, shift);
            }
            shift_operand_locals(&mut inner.2, shift);
        }
        RValue::NativeNew { .. } | RValue::FfiPool(_) | RValue::NapiExports(_) => {}
    }
}

fn shift_body_locals_and_insert_params(
    body: &mut Body,
    extra_params: &[(crate::ty::Ty, crate::ty::Repr)],
) {
    let shift = extra_params.len() as LocalId;
    if shift == 0 {
        return;
    }
    for d in body.locals.iter_mut().skip(1) {
        if let Some(b) = &mut d.borrows {
            shift_local_id(b, shift);
        }
        if let Some(f) = &mut d.drop_flag {
            shift_local_id(f, shift);
        }
        if let Some(r) = &mut d.region {
            shift_local_id(r, shift);
        }
    }
    for blk in &mut body.blocks {
        for st in &mut blk.stmts {
            match &mut st.kind {
                StmtKind::Assign(p, rv) => {
                    shift_place_locals(p, shift);
                    shift_rvalue_locals(rv, shift);
                }
                StmtKind::Eval(rv) => shift_rvalue_locals(rv, shift),
                StmtKind::Dup(o) | StmtKind::Drop(o) => shift_operand_locals(o, shift),
                StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => shift_local_id(l, shift),
            }
        }
        match &mut blk.term {
            Term::Goto(_) | Term::Return(None) | Term::Park | Term::Resume | Term::Unreachable => {}
            Term::If { cond, .. } => shift_operand_locals(cond, shift),
            Term::Switch { scrutinee, .. } => shift_operand_locals(scrutinee, shift),
            Term::Call { func, args, dest, .. } => {
                shift_callee_locals(func, shift);
                for a in args {
                    shift_operand_locals(a, shift);
                }
                if let Some(d) = dest {
                    shift_place_locals(d, shift);
                }
            }
            Term::Await { promise, dest, .. } => {
                shift_operand_locals(promise, shift);
                if let Some(d) = dest {
                    shift_place_locals(d, shift);
                }
            }
            Term::Return(Some(o)) | Term::Yield { value: o, .. } | Term::Throw { value: o, .. } => {
                shift_operand_locals(o, shift);
            }
        }
    }
    let inserted = extra_params.iter().map(|(ty, repr)| LocalDecl {
        ty: ty.clone(),
        repr: *repr,
        name: None,
        boxed: false,
        is_temp: false,
        borrows: None,
        on_stack: false,
        borrowed: false,
        nonnull_elems: false,
        frozen_of: None,
        cached_view: false,
        cell: false,
        pinned: false,
        drop_flag: None,
        group: None,
        region: None,
        closed: false,
        trusted: false,
    });
    body.locals.splice(1..1, inserted);
    body.params = (0..=shift).collect();
}

fn shift_operand_as_copy(op: &Operand, shift: LocalId) -> Operand {
    let mut out = match op {
        Operand::Move(Place::Local(l)) => Operand::Copy(Place::Local(*l)),
        other => other.clone(),
    };
    shift_operand_locals(&mut out, shift);
    out
}

/// Clone `src` (`ts.unbox.view.<K>`) and synthesize `ts.unbox.view.<K>.slot.<S>`
/// dispatching directly to each arm's concrete witness entry (or folding null
/// optional slots) without allocating a `TsIface` witness wrapper.
fn apply_unbox_slot(
    src: &Body,
    skeleton: &UnboxSlotSkeleton,
    slot_bare_name: &str,
    spec: &SlotSpecKey,
    witnesses: &std::collections::BTreeMap<String, WitnessTable>,
    entry_sigs: &HashMap<String, BoundEntrySig>,
) -> Body {
    use crate::ty::{Repr, Ty};

    let mut body = src.clone();
    body.name = slot_bare_name.to_string();
    body.ret = (spec.ret_ty.clone(), spec.ret_repr);
    body.small = false;
    body.cold = false;
    body.noinline = false;

    let shift = spec.extra_params.len() as LocalId;
    shift_body_locals_and_insert_params(&mut body, &spec.extra_params);
    let shift_id = |l: LocalId| if l == 0 { 0 } else { l + shift };

    let is_void = spec.ret_ty.ll_ret_repr(spec.ret_repr) == "void";
    let last_extra = spec.extra_params.len().saturating_sub(1);
    let call_extra_lls = extra_param_call_lls(&spec.extra_params);
    let mut call_extra_args: Vec<Operand> = Vec::with_capacity(spec.extra_params.len());
    let mut prep_entry_stmts: Vec<Stmt> = Vec::new();
    let entry_span = body.blocks[ENTRY as usize].span;
    for (i, (ty, repr)) in spec.extra_params.iter().enumerate() {
        let param_id = 1 + i as LocalId;
        if i < last_extra && ty.ll_repr(*repr) == "i64" {
            let f64_tmp = body.new_temp(Ty::Num, Repr::F64);
            prep_entry_stmts.push(Stmt::new(
                StmtKind::Assign(
                    Place::Local(f64_tmp),
                    RValue::Cast {
                        op: CastOp::IntToF64,
                        val: Operand::Copy(Place::Local(param_id)),
                    },
                ),
                entry_span,
            ));
            call_extra_args.push(Operand::Copy(Place::Local(f64_tmp)));
        } else {
            call_extra_args.push(Operand::Copy(Place::Local(param_id)));
        }
    }

    let mut dead_candidates: HashSet<LocalId> =
        skeleton.dead_candidates.iter().map(|&l| shift_id(l)).collect();

    let mut tail_bb: Vec<BlockId> = (0..body.blocks.len() as BlockId).collect();
    let split_block_with_call = |body: &mut Body,
                                 tail_bb: &mut [BlockId],
                                 bb_idx: usize,
                                 split_at: usize,
                                 func: Callee,
                                 args: Vec<Operand>,
                                 dest: Option<Place>| {
        let unwind = body.fallback_pad;
        let tail_stmts = body.blocks[bb_idx].stmts.split_off(split_at);
        let old_term = std::mem::replace(&mut body.blocks[bb_idx].term, Term::Unreachable);
        let blk_span = body.blocks[bb_idx].span;
        let cont_bb = body.new_block();
        body.blocks[cont_bb as usize].stmts = tail_stmts;
        body.blocks[cont_bb as usize].term = old_term;
        body.blocks[cont_bb as usize].span = blk_span;
        body.blocks[bb_idx].term = Term::Call { func, args, dest, ret: cont_bb, unwind };
        if tail_bb[bb_idx] == bb_idx as BlockId {
            tail_bb[bb_idx] = cont_bb;
        }
    };

    // Process arms in descending `(bb_idx, si)` order so in-block removals,
    // fallback insertions, and unwind block splits never shift earlier statement indices.
    let mut order: Vec<usize> = (0..skeleton.arms.len()).collect();
    order.sort_by(|&a, &b| {
        skeleton.arms[b]
            .0
            .cmp(&skeleton.arms[a].0)
            .then_with(|| skeleton.arms[b].1.cmp(&skeleton.arms[a].1))
    });
    for arm_idx in order {
        let (bb_idx, si, ref kind) = skeleton.arms[arm_idx];
        let rewrite_fallback = |body: &mut Body, tail_bb: &mut [BlockId], bb_idx: usize, si: usize| {
            let tmp_w = body.new_local(Ty::Iface(skeleton.view), Repr::F64, None);
            let span = body.blocks[bb_idx].stmts[si].span;
            let orig_stmt = std::mem::replace(
                &mut body.blocks[bb_idx].stmts[si],
                Stmt::new(StmtKind::StorageLive(tmp_w), span),
            );
            let StmtKind::Assign(dest_place, orig_rv) = orig_stmt.kind else {
                body.blocks[bb_idx].stmts[si] = orig_stmt;
                return;
            };
            body.blocks[bb_idx].stmts[si] =
                Stmt::new(StmtKind::Assign(Place::Local(tmp_w), orig_rv), span);
            let func = Callee::Bound {
                witness: Operand::Copy(Place::Local(tmp_w)),
                view: skeleton.view,
                slot: spec.slot,
            };
            let args = call_extra_args.clone();
            if body.fallback_pad.is_some() {
                let dest = if is_void { None } else { Some(dest_place) };
                split_block_with_call(body, tail_bb, bb_idx, si + 1, func, args, dest);
            } else {
                let bound_call = RValue::Call { func, args };
                let call_stmt = if is_void {
                    Stmt::new(StmtKind::Eval(bound_call), span)
                } else {
                    Stmt::new(StmtKind::Assign(dest_place, bound_call), span)
                };
                body.blocks[bb_idx].stmts.insert(si + 1, call_stmt);
            }
        };

        match kind {
            SlotArmKind::KeepCopy => {
                if is_void {
                    body.blocks[bb_idx].stmts.remove(si);
                }
            }
            SlotArmKind::InitUndef => {
                if is_void {
                    body.blocks[bb_idx].stmts.remove(si);
                } else if let Some(default_op) = default_const_for_ret(&spec.ret_ty, spec.ret_repr)
                {
                    if let StmtKind::Assign(_, rv) = &mut body.blocks[bb_idx].stmts[si].kind {
                        *rv = RValue::Use(default_op);
                    }
                } else {
                    body.blocks[bb_idx].stmts.remove(si);
                }
            }
            SlotArmKind::BoundIface(iface_l) => {
                let w = shift_id(*iface_l);
                let func = Callee::Bound {
                    witness: Operand::Copy(Place::Local(w)),
                    view: skeleton.view,
                    slot: spec.slot,
                };
                let args = call_extra_args.clone();
                if body.fallback_pad.is_some() {
                    let orig = body.blocks[bb_idx].stmts.remove(si);
                    let dest = if is_void {
                        None
                    } else if let StmtKind::Assign(p, _) = orig.kind {
                        Some(p)
                    } else {
                        None
                    };
                    split_block_with_call(&mut body, &mut tail_bb, bb_idx, si, func, args, dest);
                } else {
                    let bound_call = RValue::Call { func, args };
                    if is_void {
                        body.blocks[bb_idx].stmts[si].kind = StmtKind::Eval(bound_call);
                    } else if let StmtKind::Assign(_, rv) = &mut body.blocks[bb_idx].stmts[si].kind
                    {
                        *rv = bound_call;
                    }
                }
            }
            SlotArmKind::IfaceNew { value, value_ll, vtable } => {
                match resolve_iface_slot_arm(
                    witnesses,
                    entry_sigs,
                    skeleton.view,
                    vtable,
                    spec.slot,
                    value_ll,
                    &call_extra_lls,
                    &spec.ret_ty,
                    spec.ret_repr,
                ) {
                    ResolvedSlotArm::StaticCall(entry_sym) => {
                        let mut args = Vec::with_capacity(1 + call_extra_args.len());
                        args.push(shift_operand_as_copy(value, shift));
                        args.extend(call_extra_args.iter().cloned());
                        let func = Callee::Static(entry_sym);
                        if body.fallback_pad.is_some() {
                            let orig = body.blocks[bb_idx].stmts.remove(si);
                            let dest = if is_void {
                                None
                            } else if let StmtKind::Assign(p, _) = orig.kind {
                                Some(p)
                            } else {
                                None
                            };
                            split_block_with_call(
                                &mut body,
                                &mut tail_bb,
                                bb_idx,
                                si,
                                func,
                                args,
                                dest,
                            );
                        } else {
                            let call = RValue::Call { func, args };
                            if is_void {
                                body.blocks[bb_idx].stmts[si].kind = StmtKind::Eval(call);
                            } else if let StmtKind::Assign(_, rv) =
                                &mut body.blocks[bb_idx].stmts[si].kind
                            {
                                *rv = call;
                            }
                        }
                    }
                    ResolvedSlotArm::Const(default_op) => {
                        if let StmtKind::Assign(_, rv) = &mut body.blocks[bb_idx].stmts[si].kind {
                            *rv = RValue::Use(default_op);
                        }
                        if let Some(orig_l) = value.local()
                            && skeleton.sum_get_locals.contains(&orig_l)
                        {
                            dead_candidates.insert(shift_id(orig_l));
                        }
                    }
                    ResolvedSlotArm::VoidNoop => {
                        body.blocks[bb_idx].stmts.remove(si);
                        if let Some(orig_l) = value.local()
                            && skeleton.sum_get_locals.contains(&orig_l)
                        {
                            dead_candidates.insert(shift_id(orig_l));
                        }
                    }
                    ResolvedSlotArm::FallbackBound => {
                        rewrite_fallback(&mut body, &mut tail_bb, bb_idx, si);
                    }
                }
            }
            SlotArmKind::FallbackBound => {
                rewrite_fallback(&mut body, &mut tail_bb, bb_idx, si);
            }
        }
    }

    if !prep_entry_stmts.is_empty() {
        body.blocks[ENTRY as usize].stmts.splice(0..0, prep_entry_stmts);
    }

    if !is_void {
        for &r in &skeleton.ret_locals {
            let sr = shift_id(r);
            if let Some(d) = body.locals.get_mut(sr as usize) {
                d.ty = spec.ret_ty.clone();
                d.repr = spec.ret_repr;
            }
        }
    }

    let mut direct_ret_bbs: HashSet<BlockId> = HashSet::default();
    for &(bb, got_l) in &skeleton.direct_iface_rets {
        let target_bb = tail_bb[bb as usize];
        direct_ret_bbs.insert(target_bb);
        let w = shift_id(got_l);
        let func = Callee::Bound {
            witness: Operand::Copy(Place::Local(w)),
            view: skeleton.view,
            slot: spec.slot,
        };
        let args = call_extra_args.clone();
        if body.fallback_pad.is_some() {
            let unwind = body.fallback_pad;
            let span = body.blocks[target_bb as usize].span;
            let ret_bb = body.new_block();
            body.blocks[ret_bb as usize].span = span;
            direct_ret_bbs.insert(ret_bb);
            if is_void {
                body.blocks[ret_bb as usize].term = Term::Return(None);
                body.blocks[target_bb as usize].term =
                    Term::Call { func, args, dest: None, ret: ret_bb, unwind };
            } else {
                let ret_tmp = body.new_local(spec.ret_ty.clone(), spec.ret_repr, None);
                body.blocks[ret_bb as usize].term =
                    Term::Return(Some(Operand::Copy(Place::Local(ret_tmp))));
                body.blocks[target_bb as usize].term = Term::Call {
                    func,
                    args,
                    dest: Some(Place::Local(ret_tmp)),
                    ret: ret_bb,
                    unwind,
                };
            }
        } else {
            let bound_call = RValue::Call { func, args };
            if is_void {
                let blk = &mut body.blocks[target_bb as usize];
                blk.stmts.push(Stmt::new(StmtKind::Eval(bound_call), blk.span));
                blk.term = Term::Return(None);
            } else {
                let ret_tmp = body.new_local(spec.ret_ty.clone(), spec.ret_repr, None);
                let blk = &mut body.blocks[target_bb as usize];
                blk.stmts
                    .push(Stmt::new(StmtKind::Assign(Place::Local(ret_tmp), bound_call), blk.span));
                blk.term = Term::Return(Some(Operand::Copy(Place::Local(ret_tmp))));
            }
        }
    }
    if is_void {
        for (bb_idx, blk) in body.blocks.iter_mut().enumerate() {
            if !direct_ret_bbs.contains(&(bb_idx as BlockId))
                && matches!(blk.term, Term::Return(Some(_)))
            {
                blk.term = Term::Return(None);
            }
        }
    }

    if !dead_candidates.is_empty() {
        loop {
            let reads = count_local_reads(&body);
            let mut removed = false;
            for blk in &mut body.blocks {
                blk.stmts.retain(|st| {
                    if let StmtKind::Assign(
                        Place::Local(l),
                        RValue::SumGet { .. } | RValue::IfaceNew { .. } | RValue::Use(_),
                    ) = &st.kind
                        && dead_candidates.contains(l)
                        && reads.get(*l as usize).copied() == Some(0)
                    {
                        removed = true;
                        return false;
                    }
                    true
                });
            }
            if !removed {
                break;
            }
        }
    }

    body
}

fn operand_reads_any(op: &Operand, locals: &HashSet<LocalId>) -> bool {
    match op {
        Operand::Copy(p) | Operand::Move(p) => match p {
            Place::Local(l) | Place::Field { base: l, .. } | Place::Cell(l) => locals.contains(l),
            Place::Index { base, index } => {
                locals.contains(base) || operand_reads_any(index, locals)
            }
            Place::Global(_) => false,
        },
        Operand::Const(_) => false,
    }
}

type BoundCallSig = (
    Vec<(crate::ty::Ty, crate::ty::Repr)>,
    Vec<Operand>,
    crate::ty::Ty,
    crate::ty::Repr,
);

fn extract_bound_call_sig(
    body: &Body,
    args: &[Operand],
    dest: Option<&Place>,
) -> Option<BoundCallSig> {
    use crate::ty::{Repr, Ty};

    if args.is_empty() {
        return None;
    }
    let (ret_ty, ret_repr) = match dest {
        None => (Ty::Void, Repr::Int),
        Some(Place::Local(dst)) => {
            let d = body.locals.get(*dst as usize)?;
            if d.cell || d.boxed {
                return None;
            }
            (d.ty.clone(), body.repr_of(*dst))
        }
        Some(_) => return None,
    };

    let last = args.len() - 1;
    let mut extra_params = Vec::with_capacity(args.len());
    let mut mapped_args = Vec::with_capacity(args.len());
    for (i, arg) in args.iter().enumerate() {
        if i == last {
            let argc_ok = match arg {
                Operand::Const(Const::Int(_)) => true,
                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                    body.locals.get(*l as usize).is_some_and(|d| {
                        !d.cell && !d.boxed && d.ty.is_num() && body.repr_of(*l) == Repr::Int
                    })
                }
                _ => false,
            };
            if !argc_ok {
                return None;
            }
            extra_params.push((Ty::Num, Repr::Int));
            mapped_args.push(arg.clone());
            continue;
        }
        match arg {
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                let d = body.locals.get(*l as usize)?;
                if d.cell || d.boxed || d.ty == Ty::Void {
                    return None;
                }
                extra_params.push((d.ty.clone(), body.repr_of(*l)));
                mapped_args.push(arg.clone());
            }
            Operand::Const(c) => match c {
                Const::Int(n) => {
                    extra_params.push((Ty::Num, Repr::F64));
                    mapped_args.push(Operand::Const(Const::F64((*n as f64).to_bits())));
                }
                Const::F64(_) => {
                    extra_params.push((Ty::Num, Repr::F64));
                    mapped_args.push(arg.clone());
                }
                Const::Bool(_) => {
                    extra_params.push((Ty::Bool, Repr::Int));
                    mapped_args.push(arg.clone());
                }
                Const::Str(_) => {
                    extra_params.push((Ty::Str, Repr::F64));
                    mapped_args.push(arg.clone());
                }
                Const::Null | Const::Undef => {
                    extra_params.push((Ty::Unknown, Repr::F64));
                    mapped_args.push(arg.clone());
                }
                _ => return None,
            },
            _ => return None,
        }
    }

    Some((extra_params, mapped_args, ret_ty, ret_repr))
}

struct UnboxPathCheck {
    req_recv_stmts: Vec<(usize, usize)>,
    req_recv_terms: Vec<usize>,
    req_reads: HashMap<LocalId, u32>,
}

/// Verify that `w_pos` (`w = ts.unbox.view.<K>(u)`) flows to `use_pos`
/// (`Callee::Bound`) along a unique linear path with matching unwind targets,
/// no side-effecting/throwing statements (other than elidable
/// `ts_require_property_receiver` calls on locals in `chain_set`), and no
/// clobbering of `input_local`.
fn verify_unbox_to_bound_path(
    body: &Body,
    preds: &HashMap<BlockId, Vec<BlockId>>,
    w_pos: MirPos,
    use_pos: MirPos,
    chain_set: &HashSet<LocalId>,
    input_local: Option<LocalId>,
) -> Option<UnboxPathCheck> {
    let w_unwind = if w_pos.stmt == usize::MAX {
        match body.blocks[w_pos.bb as usize].term {
            Term::Call { unwind, .. } => Some(unwind),
            _ => return None,
        }
    } else {
        None
    };
    let use_unwind = if use_pos.stmt == usize::MAX {
        match body.blocks[use_pos.bb as usize].term {
            Term::Call { unwind, .. } => Some(unwind),
            _ => return None,
        }
    } else {
        None
    };
    if w_unwind != use_unwind {
        return None;
    }

    let mut req_recv_stmts: Vec<(usize, usize)> = Vec::new();
    let mut req_recv_terms: Vec<usize> = Vec::new();
    let mut req_reads: HashMap<LocalId, u32> = HashMap::default();

    let mut blocks: Vec<BlockId> = vec![use_pos.bb];
    if w_pos.bb == use_pos.bb {
        if w_pos.stmt >= use_pos.stmt {
            return None;
        }
    } else {
        let mut seen: HashSet<BlockId> = HashSet::default();
        seen.insert(use_pos.bb);
        let mut cur = use_pos.bb;
        let mut reached = false;
        for _ in 0..16 {
            if cur == ENTRY {
                return None;
            }
            let ps = preds.get(&cur)?;
            if ps.len() != 1 {
                return None;
            }
            let p = ps[0];
            if !seen.insert(p) {
                return None;
            }
            match &body.blocks[p as usize].term {
                Term::Goto(next) if *next == cur => {}
                Term::Call { ret, .. } if *ret == cur && p == w_pos.bb && w_pos.stmt == usize::MAX => {}
                Term::Call {
                    func: Callee::Runtime("ts_require_property_receiver"),
                    args,
                    dest: None,
                    ret,
                    unwind,
                } if *ret == cur
                    && Some(*unwind) == use_unwind
                    && args.len() == 1 =>
                {
                    let (Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) =
                        &args[0]
                    else {
                        return None;
                    };
                    if !chain_set.contains(l) {
                        return None;
                    }
                    req_recv_terms.push(p as usize);
                    *req_reads.entry(*l).or_insert(0) += 1;
                }
                _ => return None,
            }
            blocks.push(p);
            if p == w_pos.bb {
                reached = true;
                break;
            }
            cur = p;
        }
        if !reached {
            return None;
        }
        blocks.reverse();
    }

    for (idx, &bb) in blocks.iter().enumerate() {
        let blk = &body.blocks[bb as usize];
        let (lo, hi) = if blocks.len() == 1 {
            (w_pos.stmt + 1, if use_pos.stmt == usize::MAX { blk.stmts.len() } else { use_pos.stmt })
        } else if idx == 0 {
            (
                if w_pos.stmt == usize::MAX { blk.stmts.len() } else { w_pos.stmt + 1 },
                blk.stmts.len(),
            )
        } else if idx + 1 == blocks.len() {
            (0, if use_pos.stmt == usize::MAX { blk.stmts.len() } else { use_pos.stmt })
        } else {
            (0, blk.stmts.len())
        };
        for si in lo..hi {
            match &blk.stmts[si].kind {
                StmtKind::Eval(RValue::Call {
                    func: Callee::Runtime("ts_require_property_receiver"),
                    args,
                }) if args.len() == 1 => {
                    let (Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) =
                        &args[0]
                    else {
                        return None;
                    };
                    if !chain_set.contains(l) {
                        return None;
                    }
                    req_recv_stmts.push((bb as usize, si));
                    *req_reads.entry(*l).or_insert(0) += 1;
                }
                StmtKind::Assign(Place::Local(dst), RValue::Use(op))
                    if Some(*dst) != input_local
                        && matches!(
                            op,
                            Operand::Const(_)
                                | Operand::Copy(Place::Local(_) | Place::Global(_))
                                | Operand::Move(Place::Local(_) | Place::Global(_))
                        ) => {}
                StmtKind::Assign(Place::Local(dst), RValue::Load(Place::Global(_)))
                    if Some(*dst) != input_local => {}
                StmtKind::Assign(Place::Local(dst), RValue::Cast { val, .. })
                    if Some(*dst) != input_local
                        && matches!(
                            val,
                            Operand::Const(_)
                                | Operand::Copy(Place::Local(_))
                                | Operand::Move(Place::Local(_))
                        ) => {}
                StmtKind::StorageLive(_) => {}
                StmtKind::StorageDead(l) if Some(*l) != input_local => {}
                _ => return None,
            }
        }
    }

    Some(UnboxPathCheck { req_recv_stmts, req_recv_terms, req_reads })
}

fn fnv1a_64(s: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in s.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn is_concrete_direct_receiver(ty: &crate::ty::Ty) -> bool {
    matches!(ty, crate::ty::Ty::Class(_) | crate::ty::Ty::Shape(_) | crate::ty::Ty::Tuple(_))
}

struct DirectSynthState<'a> {
    bodies: &'a mut Vec<Body>,
    body_idx: HashMap<String, usize>,
    witnesses: &'a mut std::collections::BTreeMap<String, WitnessTable>,
    direct_witness_index: &'a mut HashMap<(u32, crate::ty::Ty), String>,
    entry_sigs: &'a mut HashMap<String, BoundEntrySig>,
    existing_names: &'a mut HashSet<String>,
    value_by_receiver: HashMap<crate::ty::Ty, String>,
    cloned_entry_cache: HashMap<(String, String), String>,
    failed_pairs: HashSet<(String, String)>,
}

/// Locals (and any source local copied into them, even across multi-def join
/// locals) whose `.data`/field slot is directly read or written via
/// `Place::Field { base, .. }`. Devirtualized witness methods unpack
/// `TsIface.data` via `Place::Field { base: w, index: 0, .. }` assuming the
/// original `t_outer.receiver` type, so `collapse_nested_iface_new` must never
/// change the receiver type of any witness flowing into such a `Place::Field`.
fn collect_field_read_ifaces(body: &Body) -> HashSet<LocalId> {
    fn mark_place(p: &Place, out: &mut HashSet<LocalId>) {
        match p {
            Place::Field { base, .. } => {
                out.insert(*base);
            }
            Place::Index { index, .. } => mark_op(index, out),
            Place::Local(_) | Place::Cell(_) | Place::Global(_) => {}
        }
    }
    fn mark_op(op: &Operand, out: &mut HashSet<LocalId>) {
        match op {
            Operand::Copy(p) | Operand::Move(p) => mark_place(p, out),
            Operand::Const(_) => {}
        }
    }

    let mut tainted: HashSet<LocalId> = HashSet::default();
    let mut copy_edges: Vec<(LocalId, LocalId)> = Vec::new();
    for blk in &body.blocks {
        for st in &blk.stmts {
            match &st.kind {
                StmtKind::Assign(lhs, rv) => {
                    mark_place(lhs, &mut tainted);
                    if let Place::Local(dst) = lhs {
                        match rv {
                            RValue::Use(
                                Operand::Copy(Place::Local(src))
                                | Operand::Move(Place::Local(src)),
                            )
                            | RValue::Load(Place::Local(src)) => {
                                copy_edges.push((*dst, *src));
                            }
                            _ => {}
                        }
                    }
                    if let RValue::Load(p) = rv {
                        mark_place(p, &mut tainted);
                    }
                    crate::mir::rvalue_reads(rv, &mut |op| mark_op(op, &mut tainted));
                }
                StmtKind::Eval(rv) => {
                    if let RValue::Load(p) = rv {
                        mark_place(p, &mut tainted);
                    }
                    crate::mir::rvalue_reads(rv, &mut |op| mark_op(op, &mut tainted));
                }
                StmtKind::Dup(op) | StmtKind::Drop(op) => mark_op(op, &mut tainted),
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
            }
        }
        match &blk.term {
            Term::If { cond, .. } => mark_op(cond, &mut tainted),
            Term::Switch { scrutinee, .. } => mark_op(scrutinee, &mut tainted),
            Term::Return(Some(op))
            | Term::Throw { value: op, .. }
            | Term::Yield { value: op, .. } => {
                mark_op(op, &mut tainted);
            }
            Term::Await { promise, dest, .. } => {
                mark_op(promise, &mut tainted);
                if let Some(p) = dest {
                    mark_place(p, &mut tainted);
                }
            }
            Term::Call { func, args, dest, .. } => {
                if let Some(p) = dest {
                    mark_place(p, &mut tainted);
                }
                match func {
                    Callee::Closure(op)
                    | Callee::Lambda { closure: op, .. }
                    | Callee::Bound { witness: op, .. }
                    | Callee::Virtual { recv: op, .. }
                    | Callee::Foreign { ptr: op, .. } => {
                        mark_op(op, &mut tainted);
                    }
                    Callee::Static(_)
                    | Callee::Runtime(_)
                    | Callee::Native(_)
                    | Callee::Intrinsic(_, _) => {}
                }
                for a in args {
                    mark_op(a, &mut tainted);
                }
            }
            Term::Goto(_)
            | Term::Return(None)
            | Term::Park
            | Term::Resume
            | Term::Unreachable => {}
        }
    }
    if tainted.is_empty() || copy_edges.is_empty() {
        return tainted;
    }
    loop {
        let mut changed = false;
        for &(dst, src) in &copy_edges {
            if tainted.contains(&dst) && tainted.insert(src) {
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    tainted
}

fn collect_nested_iface_candidates(
    bodies: &[Body],
    witnesses: &std::collections::BTreeMap<String, WitnessTable>,
    direct_witness_index: &HashMap<(u32, crate::ty::Ty), String>,
) -> std::collections::BTreeSet<(String, String)> {
    use crate::ty::Ty;

    let mut out = std::collections::BTreeSet::new();
    for body in bodies {
        let mut iface_count = 0usize;
        for blk in &body.blocks {
            for st in &blk.stmts {
                if matches!(st.kind, StmtKind::Assign(Place::Local(_), RValue::IfaceNew { .. })) {
                    iface_count += 1;
                }
            }
        }
        if iface_count < 2 {
            continue;
        }
        let field_read_ifaces = collect_field_read_ifaces(body);
        let mut iface_defs: HashMap<LocalId, &str> = HashMap::default();
        let mut copy_defs: HashMap<LocalId, LocalId> = HashMap::default();
        for blk in &body.blocks {
            for st in &blk.stmts {
                let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
                match rv {
                    RValue::IfaceNew { vtable, .. } => {
                        iface_defs.insert(*l, vtable.as_str());
                    }
                    RValue::Use(
                        Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                    ) => {
                        copy_defs.insert(*l, *src);
                    }
                    _ => {}
                }
            }
        }
        for blk in &body.blocks {
            for st in &blk.stmts {
                let StmtKind::Assign(
                    Place::Local(w_outer),
                    RValue::IfaceNew { value: arg, vtable: vt_outer, .. },
                ) = &st.kind
                else {
                    continue;
                };
                if field_read_ifaces.contains(w_outer) {
                    continue;
                }
                let Some(t_outer) = witnesses.get(vt_outer) else { continue };
                let Some(view_outer) = t_outer.view else { continue };
                let Ty::Iface(view_mid) = t_outer.receiver else { continue };
                let mut cur = match arg {
                    Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
                    _ => continue,
                };
                let mut seen: HashSet<LocalId> = HashSet::default();
                let mut found_vt_mid: Option<&str> = None;
                for _ in 0..16 {
                    if !seen.insert(cur) {
                        break;
                    }
                    if let Some(&vt_mid) = iface_defs.get(&cur) {
                        found_vt_mid = Some(vt_mid);
                        break;
                    }
                    let Some(&src) = copy_defs.get(&cur) else { break };
                    cur = src;
                }
                let Some(vt_mid) = found_vt_mid else { continue };
                let Some(t_mid) = witnesses.get(vt_mid) else { continue };
                if t_mid.view == Some(view_mid)
                    && is_concrete_direct_receiver(&t_mid.receiver)
                    && !direct_witness_index.contains_key(&(view_outer, t_mid.receiver.clone()))
                {
                    out.insert((vt_outer.clone(), vt_mid.to_string()));
                }
            }
        }
    }
    out
}

fn place_touches_any(p: &Place, locals: &HashSet<LocalId>) -> bool {
    match p {
        Place::Local(l) | Place::Field { base: l, .. } | Place::Cell(l) => locals.contains(l),
        Place::Index { base, index } => locals.contains(base) || operand_reads_any(index, locals),
        Place::Global(_) => false,
    }
}

fn body_uses_local_zero(body: &Body) -> bool {
    if body
        .locals
        .iter()
        .any(|d| d.borrows == Some(0) || d.region == Some(0) || d.drop_flag == Some(0))
    {
        return true;
    }
    let mut zero_set: HashSet<LocalId> = HashSet::default();
    zero_set.insert(0);
    for blk in &body.blocks {
        for st in &blk.stmts {
            if matches!(st.kind, StmtKind::StorageLive(_) | StmtKind::StorageDead(_)) {
                continue;
            }
            if let StmtKind::Assign(p, _) = &st.kind
                && place_touches_any(p, &zero_set)
            {
                return true;
            }
            let (reads, write) = statement_effects(&st.kind);
            if write == Some(0) || reads.contains(&0) {
                return true;
            }
        }
        if terminator_writes(&blk.term) == Some(0) || terminator_reads(&blk.term).contains(&0) {
            return true;
        }
        if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } = &blk.term
            && place_touches_any(p, &zero_set)
        {
            return true;
        }
    }
    false
}

/// Match a straight-line forwarding adapter `f_outer(w_mid, extra...)` that only
/// dispatches `Callee::Bound { witness: w_mid, slot: k }` with the exact same
/// `extra...` arguments and returns its result unchanged.
fn match_fast_forward_bound(body: &Body) -> Option<u32> {
    use crate::ty::Ty;

    if body.blocks.is_empty() || body.blocks.iter().any(|b| b.catches) {
        return None;
    }
    let is_void = body.ret.0 == Ty::Void;
    let extra_params = &body.params[1..];
    let mut alias_of: HashMap<LocalId, LocalId> = HashMap::default();
    let resolve = |op: &Operand, aliases: &HashMap<LocalId, LocalId>| -> Option<LocalId> {
        let mut cur = match op {
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
            _ => return None,
        };
        for _ in 0..16 {
            match aliases.get(&cur) {
                Some(&prev) if prev != cur => cur = prev,
                _ => return Some(cur),
            }
        }
        None
    };
    let check_bound_call =
        |witness: &Operand,
         slot: u32,
         args: &[Operand],
         aliases: &HashMap<LocalId, LocalId>|
         -> bool {
            slot != WitnessTable::ALWAYS_NULL_SLOT
                && resolve(witness, aliases) == Some(0)
                && args.len() == extra_params.len()
                && args
                    .iter()
                    .zip(extra_params)
                    .all(|(arg, &p)| resolve(arg, aliases) == Some(p))
        };

    let bb0 = &body.blocks[ENTRY as usize];
    let mut found_call: Option<(u32, Option<LocalId>)> = None;
    for st in &bb0.stmts {
        match &st.kind {
            StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
            StmtKind::Assign(Place::Local(d), RValue::Use(Operand::Const(Const::Undef)))
                if !body.params.contains(d) && found_call.is_none() => {}
            StmtKind::Eval(RValue::Call {
                func: Callee::Runtime("ts_require_property_receiver"),
                args,
            }) if args.len() == 1 && resolve(&args[0], &alias_of) == Some(0) => {}
            StmtKind::Assign(
                Place::Local(d),
                RValue::Use(Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s))),
            ) if !body.params.contains(d) => {
                let root = resolve(&Operand::Copy(Place::Local(*s)), &alias_of)?;
                alias_of.insert(*d, root);
            }
            StmtKind::Assign(
                Place::Local(d),
                RValue::Call { func: Callee::Bound { witness, slot, .. }, args },
            ) if !is_void
                && found_call.is_none()
                && !body.params.contains(d)
                && check_bound_call(witness, *slot, args, &alias_of) =>
            {
                let decl = body.locals.get(*d as usize)?;
                if decl.cell
                    || decl.boxed
                    || decl.ty != body.ret.0
                    || body.repr_of(*d) != body.ret.1
                {
                    return None;
                }
                found_call = Some((*slot, Some(*d)));
            }
            StmtKind::Eval(RValue::Call { func: Callee::Bound { witness, slot, .. }, args })
                if is_void
                    && found_call.is_none()
                    && check_bound_call(witness, *slot, args, &alias_of) =>
            {
                found_call = Some((*slot, None));
            }
            _ => return None,
        }
    }

    if let Some((slot, dest_local)) = found_call {
        return match (&bb0.term, is_void, dest_local) {
            (Term::Return(None), true, None) => Some(slot),
            (Term::Return(Some(op)), false, Some(r)) if resolve(op, &alias_of) == Some(r) => {
                Some(slot)
            }
            _ => None,
        };
    }

    let Term::Call { func: Callee::Bound { witness, slot, .. }, args, dest, ret, unwind } = &bb0.term
    else {
        return None;
    };
    if !check_bound_call(witness, *slot, args, &alias_of) || *ret == ENTRY {
        return None;
    }
    if let Some(pad) = unwind
        && !body
            .blocks
            .get(*pad as usize)
            .is_some_and(|b| b.stmts.is_empty() && matches!(b.term, Term::Resume))
    {
        return None;
    }
    let dest_local = match (is_void, dest) {
        (true, None) => None,
        (false, Some(Place::Local(d))) if !body.params.contains(d) => {
            let decl = body.locals.get(*d as usize)?;
            if decl.cell || decl.boxed || decl.ty != body.ret.0 || body.repr_of(*d) != body.ret.1 {
                return None;
            }
            Some(*d)
        }
        _ => return None,
    };

    let bb1 = body.blocks.get(*ret as usize)?;
    for st in &bb1.stmts {
        match &st.kind {
            StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
            StmtKind::Assign(
                Place::Local(d),
                RValue::Use(Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s))),
            ) if !body.params.contains(d) => {
                let root = resolve(&Operand::Copy(Place::Local(*s)), &alias_of)?;
                alias_of.insert(*d, root);
            }
            _ => return None,
        }
    }
    match (&bb1.term, is_void, dest_local) {
        (Term::Return(None), true, None) => Some(*slot),
        (Term::Return(Some(op)), false, Some(r)) if resolve(op, &alias_of) == Some(r) => {
            Some(*slot)
        }
        _ => None,
    }
}

fn synthesize_bound_substitution(
    f_outer: &Body,
    f_outer_bare: &str,
    vt_mid: &str,
    t_mid: &WitnessTable,
    td_value: Option<&str>,
    state: &DirectSynthState<'_>,
    pending_bodies: &[Body],
) -> Option<Body> {
    use crate::ty::Repr;

    if f_outer.blocks.iter().any(|b| b.catches) {
        return None;
    }
    let (def_count, is_param, _) = compute_effective_defs(f_outer);
    if def_count.first().copied() != Some(1) {
        return None;
    }
    let p0_ty = &f_outer.locals[0].ty;
    let mut p0_aliases: HashSet<LocalId> = HashSet::default();
    p0_aliases.insert(0);
    loop {
        let mut added = Vec::new();
        for blk in &f_outer.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(
                    Place::Local(d),
                    RValue::Use(Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s))),
                ) = &st.kind
                    && p0_aliases.contains(s)
                    && !p0_aliases.contains(d)
                    && !is_param[*d as usize]
                    && def_count[*d as usize] == 1
                    && f_outer.locals.get(*d as usize).is_some_and(|decl| {
                        !decl.cell
                            && !decl.boxed
                            && decl.borrows.is_none()
                            && decl.drop_flag.is_none()
                            && decl.region.is_none()
                            && decl.ty == *p0_ty
                    })
                {
                    added.push(*d);
                }
            }
        }
        if added.is_empty() {
            break;
        }
        p0_aliases.extend(added);
    }

    for d in &f_outer.locals {
        if d.borrows.is_some_and(|b| p0_aliases.contains(&b))
            || d.region.is_some_and(|r| p0_aliases.contains(&r))
            || d.drop_flag.is_some_and(|f| p0_aliases.contains(&f))
        {
            return None;
        }
    }

    let is_p0_op = |op: &Operand| {
        matches!(op, Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) if p0_aliases.contains(l))
    };

    let validate_bound_call =
        |slot: u32, args: &[Operand], dest_opt: Option<&Place>| -> Option<String> {
            if slot == WitnessTable::ALWAYS_NULL_SLOT
                || args.iter().any(|a| operand_reads_any(a, &p0_aliases))
                || dest_opt.is_some_and(|p| place_touches_any(p, &p0_aliases))
            {
                return None;
            }
            let SlotLookup::Entry(f_mid_name) = lookup_witness_slot(t_mid, slot) else {
                return None;
            };
            let mid_sig = state.entry_sigs.get(f_mid_name.trim_start_matches('@'))?;
            if mid_sig.params.len() != 1 + args.len() || mid_sig.params[0] != "ptr" {
                return None;
            }
            for (i, arg) in args.iter().enumerate() {
                if simple_operand_ll(f_outer, arg) != Some(mid_sig.params[1 + i]) {
                    return None;
                }
            }
            match dest_opt {
                None => {
                    if mid_sig.ret != "void" {
                        return None;
                    }
                }
                Some(Place::Local(d)) => {
                    let decl = f_outer.locals.get(*d as usize)?;
                    if mid_sig.ret == "void"
                        || decl.ty.ll_ret_repr(f_outer.repr_of(*d)) != mid_sig.ret
                    {
                        return None;
                    }
                }
                Some(_) => return None,
            }
            Some(f_mid_name.to_string())
        };

    let validate_iface_value_call = |dest_opt: Option<&Place>| -> Option<String> {
        let val_sym = td_value?;
        let val_sig = state.entry_sigs.get(val_sym.trim_start_matches('@'))?;
        if val_sig.params.as_slice() != ["ptr", "i64"] || val_sig.ret != "ptr" {
            return None;
        }
        let Some(Place::Local(d)) = dest_opt else {
            return None;
        };
        if p0_aliases.contains(d) {
            return None;
        }
        let decl = f_outer.locals.get(*d as usize)?;
        if decl.ty.ll_ret_repr(f_outer.repr_of(*d)) != "ptr" {
            return None;
        }
        Some(val_sym.to_string())
    };

    enum DirectBodyEdit {
        StmtBoundToStatic { bb: usize, si: usize, callee: String },
        StmtIfaceValueToStatic { bb: usize, si: usize, callee: String },
        TermBoundToStatic { bb: usize, callee: String },
        TermIfaceValueToStatic { bb: usize, callee: String },
        TermDropReqRecv { bb: usize, ret: BlockId },
    }

    let mut edits: Vec<DirectBodyEdit> = Vec::new();
    let mut drop_req_stmts: Vec<(usize, usize)> = Vec::new();

    for (bb_idx, blk) in f_outer.blocks.iter().enumerate() {
        for (si, st) in blk.stmts.iter().enumerate() {
            match &st.kind {
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                StmtKind::Assign(Place::Local(d), RValue::Use(op))
                    if p0_aliases.contains(d) && is_p0_op(op) => {}
                StmtKind::Eval(RValue::Call {
                    func: Callee::Runtime("ts_require_property_receiver"),
                    args,
                }) if args.len() == 1 && is_p0_op(&args[0]) => {
                    drop_req_stmts.push((bb_idx, si));
                }
                StmtKind::Assign(
                    dest,
                    RValue::Call { func: Callee::Bound { witness, slot, .. }, args },
                ) if is_p0_op(witness) => {
                    let callee = validate_bound_call(*slot, args, Some(dest))?;
                    edits.push(DirectBodyEdit::StmtBoundToStatic { bb: bb_idx, si, callee });
                }
                StmtKind::Eval(RValue::Call { func: Callee::Bound { witness, slot, .. }, args })
                    if is_p0_op(witness) =>
                {
                    let callee = validate_bound_call(*slot, args, None)?;
                    edits.push(DirectBodyEdit::StmtBoundToStatic { bb: bb_idx, si, callee });
                }
                StmtKind::Assign(
                    dest,
                    RValue::Call { func: Callee::Runtime("ts_iface_value"), args },
                ) if args.len() == 1 && is_p0_op(&args[0]) => {
                    let callee = validate_iface_value_call(Some(dest))?;
                    edits.push(DirectBodyEdit::StmtIfaceValueToStatic { bb: bb_idx, si, callee });
                }
                _ => {
                    if let StmtKind::Assign(p, _) = &st.kind
                        && place_touches_any(p, &p0_aliases)
                    {
                        return None;
                    }
                    let (reads, write) = statement_effects(&st.kind);
                    if write.is_some_and(|w| p0_aliases.contains(&w))
                        || reads.iter().any(|r| p0_aliases.contains(r))
                    {
                        return None;
                    }
                }
            }
        }
        match &blk.term {
            Term::Call {
                func: Callee::Runtime("ts_require_property_receiver"),
                args,
                dest: None,
                ret,
                unwind,
            } if args.len() == 1
                && is_p0_op(&args[0])
                && unwind.is_none_or(|pad| {
                    f_outer
                        .blocks
                        .get(pad as usize)
                        .is_some_and(|b| b.stmts.is_empty() && matches!(b.term, Term::Resume))
                }) =>
            {
                edits.push(DirectBodyEdit::TermDropReqRecv { bb: bb_idx, ret: *ret });
            }
            Term::Call { func: Callee::Bound { witness, slot, .. }, args, dest, .. }
                if is_p0_op(witness) =>
            {
                let callee = validate_bound_call(*slot, args, dest.as_ref())?;
                edits.push(DirectBodyEdit::TermBoundToStatic { bb: bb_idx, callee });
            }
            Term::Call { func: Callee::Runtime("ts_iface_value"), args, dest, .. }
                if args.len() == 1 && is_p0_op(&args[0]) =>
            {
                let callee = validate_iface_value_call(dest.as_ref())?;
                edits.push(DirectBodyEdit::TermIfaceValueToStatic { bb: bb_idx, callee });
            }
            _ => {
                if terminator_writes(&blk.term).is_some_and(|w| p0_aliases.contains(&w))
                    || terminator_reads(&blk.term).iter().any(|r| p0_aliases.contains(r))
                {
                    return None;
                }
                if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } =
                    &blk.term
                    && place_touches_any(p, &p0_aliases)
                {
                    return None;
                }
            }
        }
    }

    let hash = fnv1a_64(&format!("{f_outer_bare}|{vt_mid}|{:?}", t_mid.receiver));
    let new_name = format!("{f_outer_bare}.direct.{hash:016x}");
    if state.existing_names.contains(&new_name)
        || pending_bodies.iter().any(|b| b.name == new_name)
    {
        return None;
    }

    let mut cloned = f_outer.clone();
    cloned.name = new_name;
    for &a in &p0_aliases {
        if let Some(d) = cloned.locals.get_mut(a as usize) {
            d.ty = t_mid.receiver.clone();
            d.repr = Repr::F64;
        }
    }
    for edit in edits {
        match edit {
            DirectBodyEdit::StmtBoundToStatic { bb, si, callee } => {
                match &mut cloned.blocks[bb].stmts[si].kind {
                    StmtKind::Assign(_, RValue::Call { func, args })
                    | StmtKind::Eval(RValue::Call { func, args }) => {
                        *func = Callee::Static(callee);
                        args.insert(0, Operand::Copy(Place::Local(0)));
                    }
                    _ => {}
                }
            }
            DirectBodyEdit::StmtIfaceValueToStatic { bb, si, callee } => {
                if let StmtKind::Assign(_, RValue::Call { func, args }) =
                    &mut cloned.blocks[bb].stmts[si].kind
                {
                    *func = Callee::Static(callee);
                    *args = vec![Operand::Copy(Place::Local(0)), Operand::Const(Const::Int(0))];
                }
            }
            DirectBodyEdit::TermBoundToStatic { bb, callee } => {
                if let Term::Call { func, args, .. } = &mut cloned.blocks[bb].term {
                    *func = Callee::Static(callee);
                    args.insert(0, Operand::Copy(Place::Local(0)));
                }
            }
            DirectBodyEdit::TermIfaceValueToStatic { bb, callee } => {
                if let Term::Call { func, args, .. } = &mut cloned.blocks[bb].term {
                    *func = Callee::Static(callee);
                    *args = vec![Operand::Copy(Place::Local(0)), Operand::Const(Const::Int(0))];
                }
            }
            DirectBodyEdit::TermDropReqRecv { bb, ret } => {
                cloned.blocks[bb].term = Term::Goto(ret);
            }
        }
    }
    drop_req_stmts.sort_by_key(|&(bb, si)| std::cmp::Reverse((bb, si)));
    for (bb, si) in drop_req_stmts {
        cloned.blocks[bb].stmts.remove(si);
    }
    Some(cloned)
}

fn synthesize_direct_entry(
    f_outer_name: &str,
    vt_mid: &str,
    t_mid: &WitnessTable,
    td_value: Option<&str>,
    state: &DirectSynthState<'_>,
    pending_bodies: &mut Vec<Body>,
    pending_cache: &mut HashMap<(String, String), String>,
) -> Option<Option<String>> {
    use crate::ty::Ty;

    let f_outer_bare = f_outer_name.trim_start_matches('@');
    let cache_key = (f_outer_bare.to_string(), vt_mid.to_string());
    if let Some(sym) = state.cloned_entry_cache.get(&cache_key).or_else(|| pending_cache.get(&cache_key)) {
        return Some(Some(sym.clone()));
    }
    let f_outer = state.body_idx.get(f_outer_bare).map(|&i| &state.bodies[i])?;
    if f_outer.params.is_empty()
        || f_outer.params[0] != 0
        || f_outer.self_class.is_some()
        || f_outer.env_shape.is_some()
        || f_outer.is_async
        || f_outer.is_generator
        || f_outer.is_entry
        || f_outer.is_worker
        || f_outer.is_teardown
        || f_outer.returns_bits
        || f_outer.coroutine.is_some()
    {
        return None;
    }
    let p0_decl = f_outer.locals.first()?;
    if p0_decl.cell || p0_decl.boxed || p0_decl.ty.ll_repr(f_outer.repr_of(0)) != "ptr" {
        return None;
    }

    // 1. Constant / unread-receiver match: `f_outer` ignores `p0` completely.
    if !body_uses_local_zero(f_outer) {
        return Some(Some(f_outer_name.to_string()));
    }

    let view_mid = t_mid.view?;
    if p0_decl.ty != Ty::Iface(view_mid) {
        return None;
    }

    // 2. Fast forwarding match: reuse `t_mid`'s entry directly with zero wrapper body.
    if let Some(slot_k) = match_fast_forward_bound(f_outer) {
        match lookup_witness_slot(t_mid, slot_k) {
            SlotLookup::Entry(f_mid_name) => {
                if let (Some(outer_sig), Some(mid_sig)) = (
                    state.entry_sigs.get(f_outer_bare),
                    state.entry_sigs.get(f_mid_name.trim_start_matches('@')),
                ) && mid_sig.params == outer_sig.params
                    && mid_sig.ret == outer_sig.ret
                {
                    return Some(Some(f_mid_name.to_string()));
                }
            }
            SlotLookup::Null => {
                if f_outer.ret.0.ll_ret_repr(f_outer.ret.1) != "double" {
                    return Some(None);
                }
                return None;
            }
            SlotLookup::OutOfBounds => return None,
        }
    }

    // 3. Bound-substitution match: clone `f_outer` replacing `Callee::Bound(p0, k)`
    // and `ts_iface_value(p0)` with static calls into `t_mid`.
    let cloned = synthesize_bound_substitution(
        f_outer,
        f_outer_bare,
        vt_mid,
        t_mid,
        td_value,
        state,
        pending_bodies,
    )?;
    let new_name = cloned.name.clone();
    pending_bodies.push(cloned);
    pending_cache.insert(cache_key, new_name.clone());
    Some(Some(new_name))
}

fn synthesize_direct_witness_pair(
    vt_outer: &str,
    vt_mid: &str,
    state: &mut DirectSynthState<'_>,
) -> bool {
    use crate::ty::Ty;

    let pair_key = (vt_outer.to_string(), vt_mid.to_string());
    if state.failed_pairs.contains(&pair_key) {
        return false;
    }
    let (Some(t_outer), Some(t_mid)) =
        (state.witnesses.get(vt_outer).cloned(), state.witnesses.get(vt_mid).cloned())
    else {
        state.failed_pairs.insert(pair_key);
        return false;
    };
    let Some(view_outer) = t_outer.view else {
        state.failed_pairs.insert(pair_key);
        return false;
    };
    let Ty::Iface(view_mid) = t_outer.receiver else {
        state.failed_pairs.insert(pair_key);
        return false;
    };
    if t_mid.view != Some(view_mid) || !is_concrete_direct_receiver(&t_mid.receiver) {
        state.failed_pairs.insert(pair_key);
        return false;
    }
    if state.direct_witness_index.contains_key(&(view_outer, t_mid.receiver.clone())) {
        return false;
    }
    let td_value = t_mid
        .value
        .clone()
        .or_else(|| state.value_by_receiver.get(&t_mid.receiver).cloned());
    if t_outer.value.is_some() && td_value.is_none() {
        state.failed_pairs.insert(pair_key);
        return false;
    }
    let hash = fnv1a_64(&format!("{view_outer}|{vt_outer}|{vt_mid}|{:?}", t_mid.receiver));
    let direct_sym = format!("vt.{view_outer}.direct.{hash:016x}");
    if state.witnesses.contains_key(&direct_sym) {
        state.failed_pairs.insert(pair_key);
        return false;
    }

    let mut pending_bodies: Vec<Body> = Vec::new();
    let mut pending_cache: HashMap<(String, String), String> = HashMap::default();
    let mut new_entries: Vec<Option<String>> = Vec::with_capacity(t_outer.entries.len());
    for entry in &t_outer.entries {
        match entry {
            None => new_entries.push(None),
            Some(name) => {
                let Some(synth) = synthesize_direct_entry(
                    name,
                    vt_mid,
                    &t_mid,
                    td_value.as_deref(),
                    state,
                    &mut pending_bodies,
                    &mut pending_cache,
                ) else {
                    state.failed_pairs.insert(pair_key);
                    return false;
                };
                new_entries.push(synth);
            }
        }
    }
    let mut new_properties: Vec<Option<String>> = Vec::with_capacity(t_outer.properties.len());
    for prop in &t_outer.properties {
        match prop {
            None => new_properties.push(None),
            Some(name) => {
                let Some(synth) = synthesize_direct_entry(
                    name,
                    vt_mid,
                    &t_mid,
                    td_value.as_deref(),
                    state,
                    &mut pending_bodies,
                    &mut pending_cache,
                ) else {
                    state.failed_pairs.insert(pair_key);
                    return false;
                };
                new_properties.push(synth);
            }
        }
    }

    state.witnesses.insert(
        direct_sym.clone(),
        WitnessTable {
            receiver: t_mid.receiver.clone(),
            value: td_value,
            entries: new_entries,
            properties: new_properties,
            view: Some(view_outer),
            unwrapped: t_mid.unwrapped,
        },
    );
    state.direct_witness_index.insert((view_outer, t_mid.receiver), direct_sym);
    for b in pending_bodies {
        let bare = b.name.trim_start_matches('@').to_string();
        if let Some(sig) = bound_entry_sig_of_body(&b) {
            state.entry_sigs.insert(bare.clone(), sig);
        }
        state.existing_names.insert(bare.clone());
        let idx = state.bodies.len();
        state.body_idx.insert(bare, idx);
        state.bodies.push(b);
    }
    state.cloned_entry_cache.extend(pending_cache);
    true
}

struct ElideBodyOut {
    unwraps: HashSet<String>,
    slots: HashMap<String, SlotSpecKey>,
    missed_directs: HashSet<(String, String)>,
    recast_pairs: HashSet<(u32, u32)>,
}

struct ElideThreadOut {
    unwraps: HashSet<String>,
    slots: HashMap<String, SlotSpecKey>,
    missed_bodies: Vec<usize>,
    missed_directs: HashSet<(String, String)>,
    recast_pairs: HashSet<(u32, u32)>,
}

/// Elide redundant witness wrappers, views, recasts, and `ts.unbox.view.*` calls.
///
/// Collapses nested `IfaceNew(IfaceNew(x, vt1), vt2)` wrappers (synthesizing
/// direct witness tables on demand when safe), folds `RValue::ViewOf` /
/// `RValue::Recast`, folds reverse `ts_iface_value` / `SumNew(Desc)` ->
/// `ts.unbox.view.K` round-trips, and elides `RValue::IfaceNew` +
/// `ts_iface_value` and `ts.unbox.view.K` + `Callee::Bound` pairs.
#[cfg(test)]
fn elide_iface_value(
    bodies: &mut Vec<Body>,
    a: &Analysis,
    witnesses: &mut std::collections::BTreeMap<String, WitnessTable>,
) {
    elide_iface_value_with_recasts(bodies, a, witnesses, None);
}

fn elide_iface_value_with_recasts(
    bodies: &mut Vec<Body>,
    a: &Analysis,
    witnesses: &mut std::collections::BTreeMap<String, WitnessTable>,
    recasts: Option<&mut crate::mir::Recasts>,
) {
    use crate::ty::Ty;

    let mut existing_names: HashSet<String> =
        bodies.iter().map(|b| b.name.trim_start_matches('@').to_string()).collect();

    let mut view_unbox_names: HashSet<String> = HashSet::default();
    for body in bodies.iter() {
        let bare = body.name.trim_start_matches('@');
        if !bare.starts_with("ts.unbox.view.")
            || bare.ends_with(".unwrap")
            || bare.contains(".slot.")
        {
            continue;
        }
        if body.params.len() != 1 {
            continue;
        }
        let p0 = body.params[0];
        if !body.locals.get(p0 as usize).is_some_and(|d| {
            (d.ty == Ty::Unknown || matches!(d.ty, Ty::Sum(_))) && !d.cell && !d.boxed
        }) {
            continue;
        }
        if matches!(body.ret.0, Ty::Iface(_)) {
            view_unbox_names.insert(bare.to_string());
        }
    }

    let mut unbox_views: HashMap<String, UnboxViewInfo> = HashMap::default();
    for (idx, body) in bodies.iter().enumerate() {
        let bare = body.name.trim_start_matches('@');
        if !view_unbox_names.contains(bare) {
            continue;
        }
        let p0 = body.params[0];
        let param_is_unknown = body.locals[p0 as usize].ty == Ty::Unknown;
        let Ty::Iface(view) = body.ret.0 else {
            continue;
        };
        let unwrap_already_exists = existing_names.contains(&format!("{bare}.unwrap"));
        let unwrap_plan = if unwrap_already_exists {
            None
        } else {
            plan_unbox_unwrap(body, &view_unbox_names)
        };
        let slot_skeleton =
            if param_is_unknown { plan_unbox_slot_skeleton(body) } else { None };
        let (direct_arms, has_self_iface_arm) = if param_is_unknown {
            inspect_unbox_view(body, witnesses, view)
        } else {
            (HashMap::default(), false)
        };
        unbox_views.insert(
            bare.to_string(),
            UnboxViewInfo {
                body_idx: idx,
                view,
                param_is_unknown,
                unwrap_plan,
                unwrap_already_exists,
                slot_skeleton,
                direct_arms,
                has_self_iface_arm,
            },
        );
    }

    // Inductive least fixed point for delegating `UnwrapPlan`s: only keep a
    // delegating plan when every transitive `ts.unbox.view.B` delegate can
    // itself unwrap acyclically.
    let mut valid_unwraps: HashSet<String> = unbox_views
        .iter()
        .filter(|(_, info)| {
            info.unwrap_already_exists
                || info.unwrap_plan.as_ref().is_some_and(|p| p.delegate_deps.is_empty())
        })
        .map(|(k, _)| k.clone())
        .collect();
    loop {
        let mut added = Vec::new();
        for (bare, info) in &unbox_views {
            if valid_unwraps.contains(bare) {
                continue;
            }
            if let Some(plan) = &info.unwrap_plan
                && plan.delegate_deps.iter().all(|dep| valid_unwraps.contains(dep))
            {
                added.push(bare.clone());
            }
        }
        if added.is_empty() {
            break;
        }
        valid_unwraps.extend(added);
    }
    for (bare, info) in &mut unbox_views {
        if !valid_unwraps.contains(bare) {
            info.unwrap_plan = None;
        }
    }

    if witnesses.is_empty() && unbox_views.is_empty() {
        return;
    }
    let has_iface_receiver_witness =
        witnesses.values().any(|t| matches!(t.receiver, Ty::Iface(_)));
    let mut entry_sigs = if has_iface_receiver_witness
        || unbox_views.values().any(|v| v.slot_skeleton.is_some())
    {
        build_bound_entry_sigs(bodies)
    } else {
        HashMap::default()
    };
    let desc_slot = a.slot_of(&Ty::Unknown, &Ty::Described);
    let str_slot = a.slot_of(&Ty::Unknown, &Ty::Str);

    let mut direct_witness_index: HashMap<(u32, Ty), String> = HashMap::default();
    let mut value_by_receiver: HashMap<Ty, String> = HashMap::default();
    for (sym, table) in witnesses.iter() {
        if let Some(val) = &table.value {
            value_by_receiver.entry(table.receiver.clone()).or_insert_with(|| val.clone());
        }
        if let Some(view) = table.view {
            let key = (view, table.receiver.clone());
            let replace = match direct_witness_index.get(&key) {
                None => true,
                Some(existing) => {
                    witnesses.get(existing).is_some_and(|e| e.value.is_none())
                        && table.value.is_some()
                }
            };
            if replace {
                direct_witness_index.insert(key, sym.clone());
            }
        }
    }

    let mut body_idx: HashMap<String, usize> = if has_iface_receiver_witness {
        bodies
            .iter()
            .enumerate()
            .map(|(i, b)| (b.name.trim_start_matches('@').to_string(), i))
            .collect()
    } else {
        HashMap::default()
    };
    let mut cloned_entry_cache: HashMap<(String, String), String> = HashMap::default();
    let mut failed_pairs: HashSet<(String, String)> = HashSet::default();
    if has_iface_receiver_witness {
        let pre_candidates =
            collect_nested_iface_candidates(bodies, witnesses, &direct_witness_index);
        if !pre_candidates.is_empty() {
            let mut synth_state = DirectSynthState {
                bodies,
                body_idx: std::mem::take(&mut body_idx),
                witnesses,
                direct_witness_index: &mut direct_witness_index,
                entry_sigs: &mut entry_sigs,
                existing_names: &mut existing_names,
                value_by_receiver: std::mem::take(&mut value_by_receiver),
                cloned_entry_cache: std::mem::take(&mut cloned_entry_cache),
                failed_pairs: std::mem::take(&mut failed_pairs),
            };
            for (vt_outer, vt_mid) in pre_candidates {
                synthesize_direct_witness_pair(&vt_outer, &vt_mid, &mut synth_state);
            }
            body_idx = synth_state.body_idx;
            value_by_receiver = synth_state.value_by_receiver;
            cloned_entry_cache = synth_state.cloned_entry_cache;
            failed_pairs = synth_state.failed_pairs;
        }
    }

    let mut widened_or_twin: HashSet<u32> = HashSet::default();
    let mut shape_twins: HashMap<u32, Vec<u32>> = HashMap::default();
    for (&narrow, widers) in &a.widened {
        if widers.iter().any(|&w| w != narrow) {
            widened_or_twin.insert(narrow);
        }
    }
    for (idx, twins) in a.layout_twins.iter().enumerate() {
        let s = idx as u32;
        if twins.iter().any(|&t| t != s) {
            widened_or_twin.insert(s);
            shape_twins.insert(s, twins.iter().copied().filter(|&t| t != s).collect());
        }
    }
    let boxed_shape_witnesses: HashSet<u32> = witnesses
        .values()
        .filter(|t| !t.unwrapped)
        .filter_map(|t| match t.receiver.inner() {
            Ty::Shape(s) => Some(*s),
            _ => None,
        })
        .collect();
    let inline_exact_classes: HashSet<String> = a
        .classes
        .iter()
        .filter(|(c, ci)| {
            !ci.polymorphic
                && ci.native.is_none()
                && !a.unbuilt_classes.contains(c.as_str())
                && crate::infer::Infer::native_of(a, c.as_str()).is_none()
        })
        .map(|(c, _)| c.clone())
        .collect();

    let aliased_views: std::collections::BTreeSet<u32> = a.aliased_views.read().unwrap().clone();
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let max_threads = cores.clamp(1, 16);
    let mut needed_unwraps: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut needed_slots: std::collections::BTreeMap<String, SlotSpecKey> =
        std::collections::BTreeMap::new();
    let mut missed_bodies: Vec<usize> = Vec::new();
    let mut missed_directs: std::collections::BTreeSet<(String, String)> =
        std::collections::BTreeSet::new();
    let mut needed_recasts: std::collections::BTreeSet<(u32, u32)> =
        std::collections::BTreeSet::new();
    {
        let ctx = ElideCtx {
            desc_slot,
            str_slot,
            witnesses,
            direct_witness_index: &direct_witness_index,
            classes: &a.classes,
            widened_or_twin: &widened_or_twin,
            boxed_shape_witnesses: &boxed_shape_witnesses,
            shape_twins: &shape_twins,
            inline_exact_classes: &inline_exact_classes,
            aliased_views: &aliased_views,
            shapes: &a.shapes,
            unbox_views: &unbox_views,
            entry_sigs: &entry_sigs,
            existing_names: &existing_names,
        };
        if bodies.len() >= 64 && max_threads > 1 {
            let chunk_len = bodies.len().div_ceil(max_threads);
            let ctx_ref = &ctx;
            let per_thread: Vec<ElideThreadOut> = std::thread::scope(|s| {
                let handles: Vec<_> = bodies
                    .chunks_mut(chunk_len)
                    .enumerate()
                    .map(|(ci, chunk)| {
                        let base_idx = ci * chunk_len;
                        s.spawn(move || {
                            let mut local_unwraps: HashSet<String> = HashSet::default();
                            let mut local_slots: HashMap<String, SlotSpecKey> = HashMap::default();
                            let mut local_missed_bodies: Vec<usize> = Vec::new();
                            let mut local_missed_directs: HashSet<(String, String)> =
                                HashSet::default();
                            let mut local_recasts: HashSet<(u32, u32)> = HashSet::default();
                            for (off, body) in chunk.iter_mut().enumerate() {
                                let out = elide_iface_value_body(body, ctx_ref);
                                local_unwraps.extend(out.unwraps);
                                local_slots.extend(out.slots);
                                local_recasts.extend(out.recast_pairs);
                                if !out.missed_directs.is_empty() {
                                    local_missed_bodies.push(base_idx + off);
                                    local_missed_directs.extend(out.missed_directs);
                                }
                            }
                            ElideThreadOut {
                                unwraps: local_unwraps,
                                slots: local_slots,
                                missed_bodies: local_missed_bodies,
                                missed_directs: local_missed_directs,
                                recast_pairs: local_recasts,
                            }
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().expect("storage elide_iface_value worker panicked"))
                    .collect()
            });
            for out in per_thread {
                needed_unwraps.extend(out.unwraps);
                needed_slots.extend(out.slots);
                missed_bodies.extend(out.missed_bodies);
                missed_directs.extend(out.missed_directs);
                needed_recasts.extend(out.recast_pairs);
            }
        } else {
            for (bi, body) in bodies.iter_mut().enumerate() {
                let out = elide_iface_value_body(body, &ctx);
                needed_unwraps.extend(out.unwraps);
                needed_slots.extend(out.slots);
                needed_recasts.extend(out.recast_pairs);
                if !out.missed_directs.is_empty() {
                    missed_bodies.push(bi);
                    missed_directs.extend(out.missed_directs);
                }
            }
        }
    }

    // Follow-up rounds for nested `IfaceNew` pairs newly exposed by `ViewOf`/`Recast`
    // folding, reverse unbox folding, or depth-3+ witness chains.
    for _ in 0..2 {
        if missed_directs.is_empty() {
            break;
        }
        let mut any_synth = false;
        {
            let mut synth_state = DirectSynthState {
                bodies,
                body_idx: std::mem::take(&mut body_idx),
                witnesses,
                direct_witness_index: &mut direct_witness_index,
                entry_sigs: &mut entry_sigs,
                existing_names: &mut existing_names,
                value_by_receiver: std::mem::take(&mut value_by_receiver),
                cloned_entry_cache: std::mem::take(&mut cloned_entry_cache),
                failed_pairs: std::mem::take(&mut failed_pairs),
            };
            for (vt_outer, vt_mid) in std::mem::take(&mut missed_directs) {
                any_synth |=
                    synthesize_direct_witness_pair(&vt_outer, &vt_mid, &mut synth_state);
            }
            body_idx = synth_state.body_idx;
            value_by_receiver = synth_state.value_by_receiver;
            cloned_entry_cache = synth_state.cloned_entry_cache;
            failed_pairs = synth_state.failed_pairs;
        }
        if !any_synth {
            break;
        }
        let retry_bodies = std::mem::take(&mut missed_bodies);
        let ctx = ElideCtx {
            desc_slot,
            str_slot,
            witnesses,
            direct_witness_index: &direct_witness_index,
            classes: &a.classes,
            widened_or_twin: &widened_or_twin,
            boxed_shape_witnesses: &boxed_shape_witnesses,
            shape_twins: &shape_twins,
            inline_exact_classes: &inline_exact_classes,
            aliased_views: &aliased_views,
            shapes: &a.shapes,
            unbox_views: &unbox_views,
            entry_sigs: &entry_sigs,
            existing_names: &existing_names,
        };
        for bi in retry_bodies {
            let out = elide_iface_value_body(&mut bodies[bi], &ctx);
            needed_unwraps.extend(out.unwraps);
            needed_slots.extend(out.slots);
            needed_recasts.extend(out.recast_pairs);
            if !out.missed_directs.is_empty() {
                missed_bodies.push(bi);
                missed_directs.extend(out.missed_directs);
            }
        }
    }

    let mut all_needed_unwraps: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();
    let mut unwrap_work: Vec<String> = needed_unwraps.into_iter().collect();
    while let Some(bare) = unwrap_work.pop() {
        if !all_needed_unwraps.insert(bare.clone()) {
            continue;
        }
        if let Some(info) = unbox_views.get(&bare)
            && let Some(plan) = &info.unwrap_plan
        {
            for dep in &plan.delegate_deps {
                if !all_needed_unwraps.contains(dep) {
                    unwrap_work.push(dep.clone());
                }
            }
        }
    }

    for bare in all_needed_unwraps {
        if let Some(info) = unbox_views.get_mut(&bare)
            && !info.unwrap_already_exists
            && let Some(plan) = info.unwrap_plan.take()
        {
            let body_idx = info.body_idx;
            let synthesized = apply_unbox_unwrap(&bodies[body_idx], plan);
            bodies.push(synthesized);
        }
    }

    for (slot_bare_name, spec) in needed_slots {
        if let Some(info) = unbox_views.get(&spec.bare_name)
            && let Some(skeleton) = info.slot_skeleton.as_ref()
        {
            let synthesized = apply_unbox_slot(
                &bodies[info.body_idx],
                skeleton,
                &slot_bare_name,
                &spec,
                witnesses,
                &entry_sigs,
            );
            bodies.push(synthesized);
        }
    }

    // Any `RValue::Recast { from, to }` synthesized by folding `ts_iface_value`
    // -> `ts.unbox.view.K` must be reflected in `recasts` so subsequent
    // reachability/pruning passes keep `to`'s witness tables alive for every
    // live receiver flowing from `from`.
    if let Some(recasts) = recasts {
        for (from, to) in needed_recasts {
            let entry = recasts.entry((from, to)).or_insert_with(|| (Vec::new(), String::new()));
            let existing: HashSet<(String, String)> = entry.0.iter().cloned().collect();
            for (src_sym, src_table) in witnesses.iter() {
                if src_table.view != Some(from) || matches!(src_table.receiver.inner(), Ty::Iface(_)) {
                    continue;
                }
                if let Some(dst_sym) = direct_witness_index.get(&(to, src_table.receiver.clone())) {
                    let pair = (src_sym.clone(), dst_sym.clone());
                    if !existing.contains(&pair) {
                        entry.0.push(pair);
                    }
                }
            }
        }
    }
}

fn collapse_nested_iface_new(
    body: &mut Body,
    def_count: &[u32],
    def_pos: &[Option<MirPos>],
    iface_defs: &mut HashMap<LocalId, (MirPos, Operand, String)>,
    copy_defs: &mut HashMap<LocalId, (MirPos, LocalId)>,
    ctx: &ElideCtx<'_>,
    prune_candidates: &mut HashSet<LocalId>,
    missed_directs: &mut HashSet<(String, String)>,
) -> bool {
    use crate::ty::Ty;

    let witnesses = ctx.witnesses;
    let direct_witness_index = ctx.direct_witness_index;

    enum NestedCollapse {
        DirectVtable(LocalId, String),
        Identity(LocalId),
    }

    let field_read_ifaces = collect_field_read_ifaces(body);
    let mut any_total = false;
    for _ in 0..4 {
        let mut nested_rewrites: Vec<(usize, usize, LocalId, NestedCollapse)> = Vec::new();
    for (bb_idx, blk) in body.blocks.iter().enumerate() {
        let bb = bb_idx as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            let StmtKind::Assign(
                Place::Local(w_outer),
                RValue::IfaceNew { value: arg, vtable: vt_outer, .. },
            ) = &st.kind
            else {
                continue;
            };
            if field_read_ifaces.contains(w_outer) {
                continue;
            }
            let Some(t_outer) = witnesses.get(vt_outer) else { continue };
            let Some(view_outer) = t_outer.view else { continue };
            let Ty::Iface(v) = &t_outer.receiver else { continue };
            let mut expected_view = *v;
            let outer_pos = MirPos { bb, stmt: si };
            let arg_l = match arg {
                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
                _ => continue,
            };

            let mut best: Option<(NestedCollapse, Vec<LocalId>)> = None;
            let mut involved: Vec<LocalId> = Vec::new();
            let mut seen_locals: HashSet<LocalId> = HashSet::default();
            seen_locals.insert(*w_outer);
            let mut cur = arg_l;
            let mut next_use_pos = outer_pos;

            'layers: for _ in 0..8 {
                let mut copy_chain: Vec<(LocalId, MirPos)> = Vec::new();
                for _ in 0..16 {
                    if !seen_locals.insert(cur) {
                        break 'layers;
                    }
                    if iface_defs.contains_key(&cur) {
                        break;
                    }
                    let Some(&(c_pos, src)) = copy_defs.get(&cur) else {
                        break 'layers;
                    };
                    copy_chain.push((cur, c_pos));
                    cur = src;
                }
                let Some((w_pos, inner_op, vt_mid)) = iface_defs.get(&cur) else {
                    break 'layers;
                };
                let w_pos = *w_pos;

                let mut prev = w_pos;
                for &(_, c_pos) in copy_chain.iter().rev() {
                    if !cfg_dominates(body, prev, c_pos)
                        || clobbers_between(body, c_pos, outer_pos, c_pos, prev)
                    {
                        break 'layers;
                    }
                    prev = c_pos;
                }
                if !cfg_dominates(body, prev, next_use_pos)
                    || clobbers_between(body, next_use_pos, outer_pos, next_use_pos, prev)
                {
                    break 'layers;
                }
                if next_use_pos != outer_pos
                    && clobbers_between(body, next_use_pos, outer_pos, next_use_pos, w_pos)
                {
                    break 'layers;
                }

                let inner_l = match inner_op {
                    Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
                    _ => break 'layers,
                };
                if body.locals.get(inner_l as usize).is_none_or(|d| d.cell || d.boxed)
                    || def_count.get(inner_l as usize).copied() != Some(1)
                {
                    break 'layers;
                }
                if let Some(inner_pos) = def_pos[inner_l as usize]
                    && (!cfg_dominates(body, inner_pos, w_pos)
                        || clobbers_between(body, w_pos, outer_pos, w_pos, inner_pos))
                {
                    break 'layers;
                }

                let Some(t_mid) = witnesses.get(vt_mid) else { break 'layers };
                if t_mid.view != Some(expected_view) {
                    break 'layers;
                }
                let inner_ty = &body.locals[inner_l as usize].ty;
                if inner_ty.is_opt()
                    || *inner_ty != t_mid.receiver
                    || matches!(t_mid.receiver, Ty::Undef | Ty::Null | Ty::Never)
                {
                    break 'layers;
                }

                involved.push(cur);
                for (cl, _) in copy_chain {
                    involved.push(cl);
                }

                // Identity round-trip `Iface(A) -> Iface(B) -> ... -> Iface(A)`:
                // reuse `inner_l` directly via `RValue::Use` instead of allocating
                // another witness wrapper.
                if t_mid.receiver == Ty::Iface(view_outer)
                    && inner_l != *w_outer
                    && body.locals.get(*w_outer as usize).is_some_and(|wd| {
                        !wd.cell
                            && !wd.boxed
                            && wd.borrows.is_none()
                            && wd.ty == Ty::Iface(view_outer)
                            && body.repr_of(*w_outer) == body.repr_of(inner_l)
                    })
                {
                    best = Some((NestedCollapse::Identity(inner_l), involved.clone()));
                    break 'layers;
                }

                if let Some(direct_vt) =
                    direct_witness_index.get(&(view_outer, t_mid.receiver.clone()))
                    && direct_vt != vt_outer
                    && let Some(td) = witnesses.get(direct_vt)
                    && td.view == Some(view_outer)
                    && td.receiver == t_mid.receiver
                    && (t_outer.value.is_none() || td.value.is_some())
                    && td.entries.len() == t_outer.entries.len()
                    && td.properties.len() == t_outer.properties.len()
                {
                    best = Some((
                        NestedCollapse::DirectVtable(inner_l, direct_vt.clone()),
                        involved.clone(),
                    ));
                } else if t_outer.receiver == Ty::Iface(expected_view)
                    && is_concrete_direct_receiver(&t_mid.receiver)
                    && !direct_witness_index.contains_key(&(view_outer, t_mid.receiver.clone()))
                {
                    missed_directs.insert((vt_outer.clone(), vt_mid.clone()));
                }

                match &t_mid.receiver {
                    Ty::Iface(next_view) => {
                        expected_view = *next_view;
                        cur = inner_l;
                        next_use_pos = w_pos;
                    }
                    _ => break 'layers,
                }
            }

            if let Some((collapse, inv)) = best {
                nested_rewrites.push((bb_idx, si, *w_outer, collapse));
                prune_candidates.extend(inv);
            }
        }
    }

    let mut any = false;
    for (bb_idx, si, w_outer, collapse) in nested_rewrites {
        match collapse {
            NestedCollapse::DirectVtable(inner_l, direct_vt) => {
                if let StmtKind::Assign(
                    Place::Local(_),
                    RValue::IfaceNew { value, vtable, on_stack, unwrapped },
                ) = &mut body.blocks[bb_idx].stmts[si].kind
                {
                    let is_unwrapped = witnesses.get(&direct_vt).is_some_and(|t| t.unwrapped);
                    *value = Operand::Copy(Place::Local(inner_l));
                    *vtable = direct_vt.clone();
                    *unwrapped = is_unwrapped;
                    if is_unwrapped {
                        *on_stack = false;
                    }
                    any = true;
                    if let Some(entry) = iface_defs.get_mut(&w_outer) {
                        entry.1 = Operand::Copy(Place::Local(inner_l));
                        entry.2 = direct_vt;
                    }
                }
            }
            NestedCollapse::Identity(inner_l) => {
                if let StmtKind::Assign(Place::Local(_), rv) =
                    &mut body.blocks[bb_idx].stmts[si].kind
                {
                    *rv = RValue::Use(Operand::Copy(Place::Local(inner_l)));
                    any = true;
                    iface_defs.remove(&w_outer);
                    if !body.params.contains(&w_outer)
                        && def_count.get(w_outer as usize).copied() == Some(1)
                        && body
                            .locals
                            .get(w_outer as usize)
                            .is_some_and(|d| !d.cell && !d.boxed)
                    {
                        copy_defs.insert(
                            w_outer,
                            (MirPos { bb: bb_idx as BlockId, stmt: si }, inner_l),
                        );
                    }
                }
            }
        }
    }
        if !any {
            break;
        }
        any_total = true;
    }
    any_total
}

fn resolve_iface_erasure(
    body: &Body,
    ctx: &ElideCtx<'_>,
    arg: &Operand,
    use_pos: MirPos,
    def_count: &[u32],
    def_pos: &[Option<MirPos>],
    iface_defs: &HashMap<LocalId, (MirPos, Operand, String)>,
    copy_defs: &HashMap<LocalId, (MirPos, LocalId)>,
) -> Option<(RValue, Vec<LocalId>)> {
    use crate::ty::{SumSlot, Ty};

    let mut cur = match arg {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
        _ => return None,
    };
    let mut cur_use = use_pos;
    let mut seen: HashSet<LocalId> = HashSet::default();
    let mut involved: Vec<LocalId> = Vec::new();
    let mut last_iface_inner: Option<LocalId> = None;

    for _depth in 0..8 {
        let mut chain: Vec<(LocalId, MirPos)> = Vec::new();
        let mut found_iface = false;
        for _ in 0..16 {
            if !seen.insert(cur) {
                break;
            }
            if iface_defs.contains_key(&cur) {
                found_iface = true;
                break;
            }
            let Some(&(c_pos, src)) = copy_defs.get(&cur) else {
                break;
            };
            chain.push((cur, c_pos));
            cur = src;
        }
        if !found_iface {
            break;
        }
        let Some((w_pos, inner_op, vtable)) = iface_defs.get(&cur) else {
            break;
        };
        let w_pos = *w_pos;

        // Verify dominance along `w_pos -> chain.last -> ... -> chain[0] -> cur_use`
        // and that no copy in the chain can observe a re-executed `w_pos` before `use_pos`.
        let mut prev = w_pos;
        let mut ok = true;
        for &(_, c_pos) in chain.iter().rev() {
            if !cfg_dominates(body, prev, c_pos)
                || clobbers_between(body, c_pos, use_pos, c_pos, w_pos)
            {
                ok = false;
                break;
            }
            prev = c_pos;
        }
        if !ok || !cfg_dominates(body, prev, cur_use) {
            break;
        }

        let inner_l = match inner_op {
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
            _ => break,
        };
        if body.locals.get(inner_l as usize).is_none_or(|d| d.cell)
            || def_count.get(inner_l as usize).copied() != Some(1)
        {
            break;
        }
        if let Some(inner_pos) = def_pos[inner_l as usize]
            && (!cfg_dominates(body, inner_pos, w_pos)
                || clobbers_between(body, w_pos, use_pos, w_pos, inner_pos))
        {
            break;
        }

        let Some(table) = ctx.witnesses.get(vtable) else {
            break;
        };
        let inner_ty = &body.locals[inner_l as usize].ty;
        if inner_ty.is_opt() || *inner_ty != table.receiver {
            break;
        }
        let copied_inner = Operand::Copy(Place::Local(inner_l));
        match &table.receiver {
            Ty::Unknown => {
                involved.push(cur);
                for (cl, _) in chain {
                    involved.push(cl);
                }
                return Some((RValue::Use(copied_inner), involved));
            }
            Ty::Class(_) | Ty::Shape(_) => {
                let Some((SumSlot::Desc, tag)) = ctx.desc_slot else {
                    break;
                };
                involved.push(cur);
                for (cl, _) in chain {
                    involved.push(cl);
                }
                return Some((
                    RValue::SumNew {
                        tag,
                        slot: SumSlot::Desc,
                        value: copied_inner,
                        desc: Some(table.receiver.clone()),
                        on_stack: false,
                    },
                    involved,
                ));
            }
            Ty::Str => {
                let Some((slot, tag)) = ctx.str_slot else {
                    break;
                };
                involved.push(cur);
                for (cl, _) in chain {
                    involved.push(cl);
                }
                return Some((
                    RValue::SumNew {
                        tag,
                        slot,
                        value: copied_inner,
                        desc: None,
                        on_stack: false,
                    },
                    involved,
                ));
            }
            Ty::Iface(_) => {
                // `w = IfaceNew { value: inner: Iface(_), .. }`:
                // `ts_iface_value(w)` unwraps `w` and calls `ts_iface_value(inner)`.
                // Peel this wrapper and keep chasing if `inner` is also an `IfaceNew`.
                involved.push(cur);
                for (cl, _) in chain {
                    involved.push(cl);
                }
                last_iface_inner = Some(inner_l);
                cur = inner_l;
                cur_use = w_pos;
            }
            _ => break,
        }
    }

    let inner_l = last_iface_inner?;
    Some((
        RValue::Call {
            func: Callee::Runtime("ts_iface_value"),
            args: vec![Operand::Copy(Place::Local(inner_l))],
        },
        involved,
    ))
}

fn erasure_for_direct_iface_new(
    body: &Body,
    ctx: &ElideCtx<'_>,
    value: &Operand,
    vtable: &str,
    arm_pos: MirPos,
    def_count: &[u32],
    def_pos: &[Option<MirPos>],
    iface_defs: &HashMap<LocalId, (MirPos, Operand, String)>,
    copy_defs: &HashMap<LocalId, (MirPos, LocalId)>,
) -> Option<(RValue, Vec<LocalId>)> {
    use crate::ty::{SumSlot, Ty};

    let table = ctx.witnesses.get(vtable)?;
    let inner_l = match value {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
        _ => return None,
    };
    let d = body.locals.get(inner_l as usize)?;
    if d.cell || d.ty.is_opt() || d.ty != table.receiver {
        return None;
    }
    let copied_inner = Operand::Copy(Place::Local(inner_l));
    match &table.receiver {
        Ty::Unknown => Some((RValue::Use(copied_inner), Vec::new())),
        Ty::Class(_) | Ty::Shape(_) => {
            let (SumSlot::Desc, tag) = ctx.desc_slot? else { return None };
            Some((
                RValue::SumNew {
                    tag,
                    slot: SumSlot::Desc,
                    value: copied_inner,
                    desc: Some(table.receiver.clone()),
                    on_stack: false,
                },
                Vec::new(),
            ))
        }
        Ty::Str => {
            let (slot, tag) = ctx.str_slot?;
            Some((
                RValue::SumNew { tag, slot, value: copied_inner, desc: None, on_stack: false },
                Vec::new(),
            ))
        }
        Ty::Iface(_) => {
            if let Some(res) = resolve_iface_erasure(
                body,
                ctx,
                value,
                arm_pos,
                def_count,
                def_pos,
                iface_defs,
                copy_defs,
            ) {
                return Some(res);
            }
            Some((
                RValue::Call {
                    func: Callee::Runtime("ts_iface_value"),
                    args: vec![copied_inner],
                },
                Vec::new(),
            ))
        }
        _ => None,
    }
}

/// Elide multi-arm join locals of type `Ty::Iface(_)` whose sole read in the
/// body is a single `ts_iface_value(join_local)` call by redirecting every
/// defining arm into a fresh `Ty::Unknown` local, erasing `IfaceNew` arms
/// directly without allocating a `TsIface` wrapper.
fn elide_multi_arm_iface_value(
    body: &mut Body,
    ctx: &ElideCtx<'_>,
    prune_candidates: &mut HashSet<LocalId>,
) -> bool {
    let mut changed = false;
    for _ in 0..64 {
        if !elide_multi_arm_iface_value_step(body, ctx, prune_candidates) {
            break;
        }
        changed = true;
    }
    changed
}

fn elide_multi_arm_iface_value_step(
    body: &mut Body,
    ctx: &ElideCtx<'_>,
    prune_candidates: &mut HashSet<LocalId>,
) -> bool {
    use crate::ty::{Repr, Ty};

    let mut has_ts_iface_value = false;
    let mut has_iface_new = false;
    for blk in &body.blocks {
        for st in &blk.stmts {
            match &st.kind {
                StmtKind::Assign(Place::Local(_), RValue::IfaceNew { .. }) => {
                    has_iface_new = true;
                }
                StmtKind::Assign(_, RValue::Call { func: Callee::Runtime("ts_iface_value"), args })
                | StmtKind::Eval(RValue::Call { func: Callee::Runtime("ts_iface_value"), args })
                    if args.len() == 1 =>
                {
                    has_ts_iface_value = true;
                }
                _ => {}
            }
        }
        if let Term::Call { func: Callee::Runtime("ts_iface_value"), args, .. } = &blk.term
            && args.len() == 1
        {
            has_ts_iface_value = true;
        }
    }
    if !has_ts_iface_value || !has_iface_new {
        return false;
    }

    let (def_count, is_param, def_pos) = compute_effective_defs(body);
    let mut iface_defs: HashMap<LocalId, (MirPos, Operand, String)> = HashMap::default();
    let mut copy_defs: HashMap<LocalId, (MirPos, LocalId)> = HashMap::default();
    for (bb_idx, blk) in body.blocks.iter().enumerate() {
        let bb = bb_idx as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            if is_param[*l as usize]
                || def_count[*l as usize] != 1
                || body.locals[*l as usize].cell
            {
                continue;
            }
            let pos = MirPos { bb, stmt: si };
            match rv {
                RValue::IfaceNew { value, vtable, .. } => {
                    iface_defs.insert(*l, (pos, value.clone(), vtable.clone()));
                }
                RValue::Use(
                    Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                ) => {
                    copy_defs.insert(*l, (pos, *src));
                }
                _ => {}
            }
        }
    }
    let reads = count_local_reads(body);

    enum JoinStmtEdit {
        StmtReplace(usize, usize, RValue),
        StmtWrapTemp(usize, usize),
        UseAssign(usize, usize),
        UseEval(usize, usize),
    }

    let mut sites: Vec<(UnboxUseSite, Operand, MirPos)> = Vec::new();
    for (bb_idx, blk) in body.blocks.iter().enumerate() {
        let bb = bb_idx as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            match &st.kind {
                StmtKind::Assign(
                    _,
                    RValue::Call { func: Callee::Runtime("ts_iface_value"), args },
                ) if args.len() == 1 => {
                    sites.push((
                        UnboxUseSite::Assign(bb_idx, si),
                        args[0].clone(),
                        MirPos { bb, stmt: si },
                    ));
                }
                StmtKind::Eval(RValue::Call {
                    func: Callee::Runtime("ts_iface_value"),
                    args,
                }) if args.len() == 1 => {
                    sites.push((
                        UnboxUseSite::Eval(bb_idx, si),
                        args[0].clone(),
                        MirPos { bb, stmt: si },
                    ));
                }
                _ => {}
            }
        }
        if let Term::Call { func: Callee::Runtime("ts_iface_value"), args, .. } = &blk.term
            && args.len() == 1
        {
            sites.push((
                UnboxUseSite::Term(bb_idx),
                args[0].clone(),
                MirPos { bb, stmt: usize::MAX },
            ));
        }
    }

    for (use_site, arg, use_pos) in sites {
        let arg_l = match arg {
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => l,
            _ => continue,
        };
        let mut chain: Vec<(LocalId, MirPos)> = Vec::new();
        let mut cur = arg_l;
        let mut seen: HashSet<LocalId> = HashSet::default();
        let mut chain_ok = true;
        for _ in 0..16 {
            if !seen.insert(cur) {
                chain_ok = false;
                break;
            }
            if def_count.get(cur as usize).copied().unwrap_or(0) > 1 {
                break;
            }
            let Some(&(c_pos, src)) = copy_defs.get(&cur) else {
                chain_ok = false;
                break;
            };
            if reads.get(cur as usize).copied() != Some(1)
                || body
                    .locals
                    .get(cur as usize)
                    .is_none_or(|d| d.cell || d.boxed || d.borrows.is_some())
            {
                chain_ok = false;
                break;
            }
            chain.push((cur, c_pos));
            cur = src;
        }
        if !chain_ok {
            continue;
        }
        let join_l = cur;
        if def_count.get(join_l as usize).copied().unwrap_or(0) <= 1
            || is_param.get(join_l as usize).copied().unwrap_or(true)
            || body.argc == Some(join_l)
            || reads.get(join_l as usize).copied() != Some(1)
        {
            continue;
        }
        let Some(join_decl) = body.locals.get(join_l as usize) else { continue };
        if join_decl.cell
            || join_decl.boxed
            || join_decl.borrows.is_some()
            || join_decl.drop_flag.is_some()
            || join_decl.region.is_some()
            || join_decl.pinned
            || !matches!(join_decl.ty, Ty::Iface(_))
        {
            continue;
        }

        let mut def_positions: Vec<MirPos> = Vec::new();
        let mut stmt_edits: Vec<JoinStmtEdit> = Vec::new();
        let mut term_wraps: Vec<usize> = Vec::new();
        let mut involved: Vec<LocalId> = Vec::new();
        let mut elided_any = false;
        let mut bad = false;

        for (bb_idx, blk) in body.blocks.iter().enumerate() {
            let bb = bb_idx as BlockId;
            for (si, st) in blk.stmts.iter().enumerate() {
                let (_, w) = statement_effects(&st.kind);
                if w != Some(join_l) {
                    continue;
                }
                let arm_pos = MirPos { bb, stmt: si };
                if arm_pos == use_pos {
                    bad = true;
                    break;
                }
                def_positions.push(arm_pos);
                let StmtKind::Assign(Place::Local(_), rv) = &st.kind else {
                    bad = true;
                    break;
                };
                match rv {
                    RValue::Use(Operand::Const(Const::Undef)) => {
                        stmt_edits.push(JoinStmtEdit::StmtReplace(
                            bb_idx,
                            si,
                            RValue::Use(Operand::Const(Const::Undef)),
                        ));
                    }
                    RValue::IfaceNew { value, vtable, .. } => {
                        if let Some((new_rv, inv)) = erasure_for_direct_iface_new(
                            body,
                            ctx,
                            value,
                            vtable,
                            arm_pos,
                            &def_count,
                            &def_pos,
                            &iface_defs,
                            &copy_defs,
                        ) {
                            elided_any = true;
                            involved.extend(inv);
                            stmt_edits.push(JoinStmtEdit::StmtReplace(bb_idx, si, new_rv));
                        } else {
                            stmt_edits.push(JoinStmtEdit::StmtWrapTemp(bb_idx, si));
                        }
                    }
                    RValue::Use(
                        op @ (Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))),
                    ) => {
                        if let Some((new_rv, inv)) = resolve_iface_erasure(
                            body,
                            ctx,
                            op,
                            arm_pos,
                            &def_count,
                            &def_pos,
                            &iface_defs,
                            &copy_defs,
                        ) {
                            elided_any = true;
                            involved.extend(inv);
                            stmt_edits.push(JoinStmtEdit::StmtReplace(bb_idx, si, new_rv));
                        } else if *src != join_l
                            && body.locals.get(*src as usize).is_some_and(|d| {
                                !d.cell && !d.boxed && matches!(d.ty, Ty::Iface(_))
                            })
                        {
                            stmt_edits.push(JoinStmtEdit::StmtReplace(
                                bb_idx,
                                si,
                                RValue::Call {
                                    func: Callee::Runtime("ts_iface_value"),
                                    args: vec![Operand::Copy(Place::Local(*src))],
                                },
                            ));
                        } else {
                            stmt_edits.push(JoinStmtEdit::StmtWrapTemp(bb_idx, si));
                        }
                    }
                    _ => {
                        stmt_edits.push(JoinStmtEdit::StmtWrapTemp(bb_idx, si));
                    }
                }
            }
            if bad {
                break;
            }
            if terminator_writes(&blk.term) == Some(join_l) {
                let arm_pos = MirPos { bb, stmt: usize::MAX };
                if arm_pos == use_pos {
                    bad = true;
                    break;
                }
                def_positions.push(arm_pos);
                term_wraps.push(bb_idx);
            }
        }
        if bad || !elided_any || def_positions.is_empty() {
            continue;
        }

        if let Some(&(_, c_last_pos)) = chain.last() {
            let mut prev = c_last_pos;
            let mut ok = true;
            for &(_, c_pos) in chain.iter().rev().skip(1) {
                if !cfg_dominates(body, prev, c_pos)
                    || clobbers_between(body, c_pos, use_pos, c_pos, prev)
                {
                    ok = false;
                    break;
                }
                prev = c_pos;
            }
            if !ok
                || !cfg_dominates(body, prev, use_pos)
                || def_positions.iter().any(|&dpos| {
                    clobbers_between(body, c_last_pos, use_pos, c_last_pos, dpos)
                })
            {
                continue;
            }
        }

        // Apply rewrite for `join_l` -> fresh `u_fresh: Ty::Unknown`.
        let join_ty = body.locals[join_l as usize].ty.clone();
        let u_fresh = body.new_local(Ty::Unknown, Repr::F64, None);

        match use_site {
            UnboxUseSite::Assign(bb_idx, si) => {
                stmt_edits.push(JoinStmtEdit::UseAssign(bb_idx, si));
            }
            UnboxUseSite::Eval(bb_idx, si) => {
                stmt_edits.push(JoinStmtEdit::UseEval(bb_idx, si));
            }
            UnboxUseSite::Term(bb_idx) => {
                let blk = &mut body.blocks[bb_idx];
                let old = std::mem::replace(&mut blk.term, Term::Unreachable);
                if let Term::Call { dest, ret, .. } = old {
                    if let Some(place) = dest {
                        blk.stmts.push(Stmt::new(
                            StmtKind::Assign(
                                place,
                                RValue::Use(Operand::Copy(Place::Local(u_fresh))),
                            ),
                            blk.span,
                        ));
                    }
                    blk.term = Term::Goto(ret);
                }
            }
        }

        let edit_key = |e: &JoinStmtEdit| match e {
            JoinStmtEdit::StmtReplace(bb, si, _)
            | JoinStmtEdit::StmtWrapTemp(bb, si)
            | JoinStmtEdit::UseAssign(bb, si)
            | JoinStmtEdit::UseEval(bb, si) => (*bb, *si),
        };
        stmt_edits.sort_by_key(|a| std::cmp::Reverse(edit_key(a)));
        for edit in stmt_edits {
            match edit {
                JoinStmtEdit::StmtReplace(bb_idx, si, new_rv) => {
                    body.blocks[bb_idx].stmts[si].kind =
                        StmtKind::Assign(Place::Local(u_fresh), new_rv);
                }
                JoinStmtEdit::StmtWrapTemp(bb_idx, si) => {
                    let tmp_w = body.new_temp(join_ty.clone(), Repr::F64);
                    let span = body.blocks[bb_idx].stmts[si].span;
                    if let StmtKind::Assign(place, _) = &mut body.blocks[bb_idx].stmts[si].kind {
                        *place = Place::Local(tmp_w);
                    }
                    body.blocks[bb_idx].stmts.insert(
                        si + 1,
                        Stmt::new(
                            StmtKind::Assign(
                                Place::Local(u_fresh),
                                RValue::Call {
                                    func: Callee::Runtime("ts_iface_value"),
                                    args: vec![Operand::Copy(Place::Local(tmp_w))],
                                },
                            ),
                            span,
                        ),
                    );
                }
                JoinStmtEdit::UseAssign(bb_idx, si) => {
                    if let StmtKind::Assign(_, rv) = &mut body.blocks[bb_idx].stmts[si].kind {
                        *rv = RValue::Use(Operand::Copy(Place::Local(u_fresh)));
                    }
                }
                JoinStmtEdit::UseEval(bb_idx, si) => {
                    body.blocks[bb_idx].stmts.remove(si);
                }
            }
        }

        for bb_idx in term_wraps {
            let tmp_w = body.new_temp(join_ty.clone(), Repr::F64);
            let span = body.blocks[bb_idx].span;
            let orig_ret = match &body.blocks[bb_idx].term {
                Term::Call { ret, .. } | Term::Await { ret, .. } => *ret,
                _ => continue,
            };
            let tramp = body.new_block();
            body.blocks[tramp as usize].span = span;
            body.blocks[tramp as usize].stmts.push(Stmt::new(
                StmtKind::Assign(
                    Place::Local(u_fresh),
                    RValue::Call {
                        func: Callee::Runtime("ts_iface_value"),
                        args: vec![Operand::Copy(Place::Local(tmp_w))],
                    },
                ),
                span,
            ));
            body.blocks[tramp as usize].term = Term::Goto(orig_ret);
            match &mut body.blocks[bb_idx].term {
                Term::Call { dest, ret, .. } | Term::Await { dest, ret, .. } => {
                    *dest = Some(Place::Local(tmp_w));
                    *ret = tramp;
                }
                _ => {}
            }
        }

        for blk in &mut body.blocks {
            for st in &mut blk.stmts {
                match &mut st.kind {
                    StmtKind::StorageLive(l) | StmtKind::StorageDead(l) if *l == join_l => {
                        *l = u_fresh;
                    }
                    _ => {}
                }
            }
        }

        // Prune dead copy chain immediately so `join_l` has zero remaining reads.
        if !chain.is_empty() {
            let chain_set: HashSet<LocalId> = chain.iter().map(|&(cl, _)| cl).collect();
            prune_candidates.extend(chain_set.iter().copied());
            loop {
                let cur_reads = count_local_reads(body);
                let mut removed = false;
                for blk in &mut body.blocks {
                    blk.stmts.retain(|st| {
                        if let StmtKind::Assign(Place::Local(l), RValue::Use(_)) = &st.kind
                            && chain_set.contains(l)
                            && cur_reads.get(*l as usize).copied() == Some(0)
                        {
                            removed = true;
                            return false;
                        }
                        true
                    });
                }
                if !removed {
                    break;
                }
            }
        }
        prune_candidates.extend(involved);
        return true;
    }

    false
}

fn elide_iface_value_body(body: &mut Body, ctx: &ElideCtx<'_>) -> ElideBodyOut {
    use crate::ty::{Repr, SumSlot, Ty};

    let witnesses = ctx.witnesses;
    let direct_witness_index = ctx.direct_witness_index;
    let classes = ctx.classes;
    let widened_or_twin = ctx.widened_or_twin;
    let unbox_views = ctx.unbox_views;
    let entry_sigs = ctx.entry_sigs;
    let existing_names = ctx.existing_names;

    let mut needed_unwraps: HashSet<String> = HashSet::default();
    let mut needed_slots: HashMap<String, SlotSpecKey> = HashMap::default();
    let mut missed_directs: HashSet<(String, String)> = HashSet::default();
    let mut recast_pairs: HashSet<(u32, u32)> = HashSet::default();
    if unbox_views.contains_key(body.name.trim_start_matches('@')) {
        return ElideBodyOut { unwraps: needed_unwraps, slots: needed_slots, missed_directs, recast_pairs };
    }

    let mut iface_new_count = 0usize;
    let mut has_iface_value = false;
    let mut has_view_or_recast = false;
    let mut has_unbox_call = false;
    let mut has_bound_call = false;
    for blk in &body.blocks {
        for st in &blk.stmts {
            match &st.kind {
                StmtKind::Assign(Place::Local(_), RValue::IfaceNew { .. }) => {
                    iface_new_count += 1;
                }
                StmtKind::Assign(_, RValue::ViewOf { .. } | RValue::Recast { .. }) => {
                    has_view_or_recast = true;
                }
                StmtKind::Assign(_, RValue::Call { func: Callee::Runtime("ts_iface_value"), .. })
                | StmtKind::Eval(RValue::Call { func: Callee::Runtime("ts_iface_value"), .. }) => {
                    has_iface_value = true;
                }
                StmtKind::Assign(_, RValue::Call { func: Callee::Bound { slot, .. }, args })
                | StmtKind::Eval(RValue::Call { func: Callee::Bound { slot, .. }, args })
                    if *slot != WitnessTable::ALWAYS_NULL_SLOT && !args.is_empty() =>
                {
                    has_bound_call = true;
                }
                StmtKind::Assign(_, RValue::Call { func: Callee::Static(name), args })
                | StmtKind::Eval(RValue::Call { func: Callee::Static(name), args })
                    if args.len() == 1
                        && unbox_views.contains_key(name.trim_start_matches('@')) =>
                {
                    has_unbox_call = true;
                }
                _ => {}
            }
        }
        match &blk.term {
            Term::Call { func: Callee::Runtime("ts_iface_value"), .. } => {
                has_iface_value = true;
            }
            Term::Call { func: Callee::Bound { slot, .. }, args, .. }
                if *slot != WitnessTable::ALWAYS_NULL_SLOT && !args.is_empty() =>
            {
                has_bound_call = true;
            }
            Term::Call { func: Callee::Static(name), args, .. }
                if args.len() == 1 && unbox_views.contains_key(name.trim_start_matches('@')) =>
            {
                has_unbox_call = true;
            }
            _ => {}
        }
    }
    if !has_view_or_recast
        && !has_unbox_call
        && (iface_new_count == 0 || (iface_new_count < 2 && !has_iface_value))
    {
        return ElideBodyOut { unwraps: needed_unwraps, slots: needed_slots, missed_directs, recast_pairs };
    }

    let (def_count, is_param, mut def_pos) = compute_effective_defs(body);

    let mut iface_defs: HashMap<LocalId, (MirPos, Operand, String)> = HashMap::default();
    let mut copy_defs: HashMap<LocalId, (MirPos, LocalId)> = HashMap::default();
    let mut new_defs: HashMap<LocalId, (MirPos, String)> = HashMap::default();
    let mut obj_defs: HashMap<LocalId, (MirPos, u32)> = HashMap::default();
    let mut unbox_defs: HashMap<LocalId, UnboxDef> = HashMap::default();
    let mut iface_value_defs: HashMap<LocalId, (MirPos, Operand)> = HashMap::default();
    let mut sum_desc_defs: HashMap<LocalId, SumDescDef> = HashMap::default();
    for (bb_idx, blk) in body.blocks.iter().enumerate() {
        let bb = bb_idx as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            if is_param[*l as usize]
                || def_count[*l as usize] != 1
                || body.locals[*l as usize].cell
            {
                continue;
            }
            let pos = MirPos { bb, stmt: si };
            match rv {
                RValue::IfaceNew { value, vtable, .. } => {
                    iface_defs.insert(*l, (pos, value.clone(), vtable.clone()));
                }
                RValue::Use(
                    Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                ) => {
                    copy_defs.insert(*l, (pos, *src));
                }
                RValue::New { class, .. } => {
                    new_defs.insert(*l, (pos, class.clone()));
                }
                RValue::Object { shape, .. } => {
                    obj_defs.insert(*l, (pos, *shape));
                }
                RValue::Call { func: Callee::Static(name), args }
                    if args.len() == 1
                        && !body.locals[*l as usize].boxed
                        && body.locals[*l as usize].borrows.is_none() =>
                {
                    let bare = name.trim_start_matches('@');
                    if unbox_views.contains_key(bare) {
                        unbox_defs.insert(
                            *l,
                            UnboxDef {
                                pos,
                                raw_name: name.clone(),
                                bare_name: bare.to_string(),
                                input: args[0].clone(),
                            },
                        );
                    }
                }
                RValue::Call { func: Callee::Runtime("ts_iface_value"), args }
                    if args.len() == 1 =>
                {
                    iface_value_defs.insert(*l, (pos, args[0].clone()));
                }
                RValue::SumNew { tag, slot: SumSlot::Desc, value, desc: Some(ty), .. } => {
                    sum_desc_defs.insert(
                        *l,
                        SumDescDef {
                            pos,
                            tag: *tag,
                            value: value.clone(),
                            ty: ty.clone(),
                        },
                    );
                }
                _ => {}
            }
        }
        if let Term::Call { func, args, dest: Some(Place::Local(l)), .. } = &blk.term
            && args.len() == 1
            && !is_param[*l as usize]
            && def_count[*l as usize] == 1
            && !body.locals[*l as usize].cell
        {
            let pos = MirPos { bb, stmt: usize::MAX };
            match func {
                Callee::Static(name)
                    if !body.locals[*l as usize].boxed
                        && body.locals[*l as usize].borrows.is_none() =>
                {
                    let bare = name.trim_start_matches('@');
                    if unbox_views.contains_key(bare) {
                        unbox_defs.insert(
                            *l,
                            UnboxDef {
                                pos,
                                raw_name: name.clone(),
                                bare_name: bare.to_string(),
                                input: args[0].clone(),
                            },
                        );
                    }
                }
                Callee::Runtime("ts_iface_value") => {
                    iface_value_defs.insert(*l, (pos, args[0].clone()));
                }
                _ => {}
            }
        }
    }
    if !has_view_or_recast
        && !has_unbox_call
        && iface_defs.is_empty()
        && !(iface_new_count > 0 && has_iface_value)
    {
        return ElideBodyOut { unwraps: needed_unwraps, slots: needed_slots, missed_directs, recast_pairs };
    }

    let mut prune_candidates: HashSet<LocalId> = HashSet::default();
    let mut drop_evals: HashSet<(usize, usize)> = HashSet::default();
    let mut any_collapsed = false;

    // 1. Collapse nested `IfaceNew(IfaceNew(x, vt1), vt2)` (including chains of
    // depth 2+) into `IfaceNew(x, direct_vt)` or identity `Use(orig)` before
    // view/recast folding and erasure elision so downstream passes immediately
    // see the unwrapped receiver.
    if iface_new_count >= 2 {
        any_collapsed |= collapse_nested_iface_new(
            body,
            &def_count,
            &def_pos,
            &mut iface_defs,
            &mut copy_defs,
            ctx,
            &mut prune_candidates,
            &mut missed_directs,
        );
    }

    // 2. Fold `RValue::ViewOf` and `RValue::Recast` over known `IfaceNew`s or
    // exact concrete non-polymorphic classes/shapes into `RValue::Use` or
    // direct `RValue::IfaceNew`, walking blocks in RPO so chained views fold
    // in one pass.
    let mut view_made_iface_new = false;
    if has_view_or_recast {
        let rpo = body.rpo();
        for bb in rpo {
            let bb_idx = bb as usize;
            let nstmts = body.blocks[bb_idx].stmts.len();
            for si in 0..nstmts {
                let use_pos = MirPos { bb, stmt: si };
                let folded: Option<(Option<LocalId>, RValue, Vec<LocalId>)> = {
                    let st = &body.blocks[bb_idx].stmts[si];
                    match &st.kind {
                        StmtKind::Assign(dest, RValue::ViewOf { value: arg, view }) => {
                            let dest_local = match dest {
                                Place::Local(l) => Some(*l),
                                _ => None,
                            };
                            let arg_l = match arg {
                                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                                    Some(*l)
                                }
                                _ => None,
                            };
                            arg_l.and_then(|arg_l| {
                                let mut chain: Vec<(LocalId, MirPos)> = Vec::new();
                                let mut cur = arg_l;
                                let mut seen: HashSet<LocalId> = HashSet::default();
                                if let Some(d) = dest_local {
                                    seen.insert(d);
                                }
                                for _ in 0..16 {
                                    if !seen.insert(cur) {
                                        return None;
                                    }
                                    if iface_defs.contains_key(&cur) {
                                        break;
                                    }
                                    let Some(&(c_pos, src)) = copy_defs.get(&cur) else {
                                        break;
                                    };
                                    chain.push((cur, c_pos));
                                    cur = src;
                                }

                                // Case A: `ViewOf(IfaceNew(x, vt), view)`.
                                if let Some((w_pos, _, vt0)) = iface_defs.get(&cur) {
                                    let w_pos = *w_pos;
                                    let mut prev = w_pos;
                                    for &(_, c_pos) in chain.iter().rev() {
                                        if !cfg_dominates(body, prev, c_pos)
                                            || clobbers_between(body, c_pos, use_pos, c_pos, w_pos)
                                        {
                                            return None;
                                        }
                                        prev = c_pos;
                                    }
                                    if !cfg_dominates(body, prev, use_pos) {
                                        return None;
                                    }
                                    let t0 = witnesses.get(vt0)?;
                                    if t0.view == Some(*view) {
                                        let d = body.locals.get(cur as usize)?;
                                        if !d.cell && !d.boxed && !d.ty.is_opt() && d.ty == Ty::Iface(*view) {
                                            let inv: Vec<LocalId> = chain.into_iter().map(|(l, _)| l).collect();
                                            return Some((
                                                dest_local,
                                                RValue::Use(Operand::Copy(Place::Local(cur))),
                                                inv,
                                            ));
                                        }
                                        return None;
                                    }

                                    // Different view: peel `IfaceNew` layers until an exact
                                    // concrete receiver (or a matching inner view) is found.
                                    let mut best: Option<(RValue, Vec<LocalId>)> = None;
                                    let mut involved: Vec<LocalId> = Vec::new();
                                    let mut seen_layers: HashSet<LocalId> = HashSet::default();
                                    if let Some(d) = dest_local {
                                        seen_layers.insert(d);
                                    }
                                    let mut layer_cur = arg_l;
                                    let mut next_use_pos = use_pos;
                                    'layers: for _ in 0..8 {
                                        let mut copy_chain: Vec<(LocalId, MirPos)> = Vec::new();
                                        for _ in 0..16 {
                                            if !seen_layers.insert(layer_cur) {
                                                break 'layers;
                                            }
                                            if iface_defs.contains_key(&layer_cur) {
                                                break;
                                            }
                                            let Some(&(c_pos, src)) = copy_defs.get(&layer_cur) else {
                                                break 'layers;
                                            };
                                            copy_chain.push((layer_cur, c_pos));
                                            layer_cur = src;
                                        }
                                        let Some((lw_pos, inner_op, vt_mid)) = iface_defs.get(&layer_cur) else {
                                            break 'layers;
                                        };
                                        let lw_pos = *lw_pos;
                                        let mut lprev = lw_pos;
                                        for &(_, c_pos) in copy_chain.iter().rev() {
                                            if !cfg_dominates(body, lprev, c_pos)
                                                || clobbers_between(body, c_pos, use_pos, c_pos, lprev)
                                            {
                                                break 'layers;
                                            }
                                            lprev = c_pos;
                                        }
                                        if !cfg_dominates(body, lprev, next_use_pos)
                                            || clobbers_between(body, next_use_pos, use_pos, next_use_pos, lprev)
                                        {
                                            break 'layers;
                                        }
                                        if next_use_pos != use_pos
                                            && clobbers_between(body, next_use_pos, use_pos, next_use_pos, lw_pos)
                                        {
                                            break 'layers;
                                        }
                                        let inner_l = match inner_op {
                                            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
                                            _ => break 'layers,
                                        };
                                        if body.locals.get(inner_l as usize).is_none_or(|d| d.cell || d.boxed)
                                            || def_count.get(inner_l as usize).copied() != Some(1)
                                        {
                                            break 'layers;
                                        }
                                        if let Some(inner_pos) = def_pos[inner_l as usize]
                                            && (!cfg_dominates(body, inner_pos, lw_pos)
                                                || clobbers_between(body, lw_pos, use_pos, lw_pos, inner_pos))
                                        {
                                            break 'layers;
                                        }
                                        let Some(t_mid) = witnesses.get(vt_mid) else { break 'layers };
                                        let inner_ty = &body.locals[inner_l as usize].ty;
                                        if inner_ty.is_opt()
                                            || *inner_ty != t_mid.receiver
                                            || matches!(t_mid.receiver, Ty::Undef | Ty::Null | Ty::Never)
                                        {
                                            break 'layers;
                                        }
                                        involved.push(layer_cur);
                                        for (cl, _) in copy_chain {
                                            involved.push(cl);
                                        }
                                        if t_mid.receiver == Ty::Iface(*view) {
                                            best = Some((
                                                RValue::Use(Operand::Copy(Place::Local(inner_l))),
                                                involved.clone(),
                                            ));
                                            break 'layers;
                                        }
                                        let exact_runtime = match &t_mid.receiver {
                                            Ty::Class(c) => {
                                                classes.get(c).is_some_and(|ci| !ci.polymorphic)
                                                    || new_defs.get(&inner_l).is_some_and(|(n_pos, nc)| {
                                                        nc == c
                                                            && cfg_dominates(body, *n_pos, lw_pos)
                                                            && !clobbers_between(body, lw_pos, use_pos, lw_pos, *n_pos)
                                                    })
                                            }
                                            Ty::Shape(s) => {
                                                !widened_or_twin.contains(s)
                                                    || obj_defs.get(&inner_l).is_some_and(|(o_pos, os)| {
                                                        os == s
                                                            && cfg_dominates(body, *o_pos, lw_pos)
                                                            && !clobbers_between(body, lw_pos, use_pos, lw_pos, *o_pos)
                                                    })
                                            }
                                            Ty::Dict(_) => true,
                                            _ => false,
                                        };
                                        if exact_runtime
                                            && let Some(direct_vt) =
                                                direct_witness_index.get(&(*view, t_mid.receiver.clone()))
                                            && let Some(td) = witnesses.get(direct_vt)
                                            && td.view == Some(*view)
                                            && td.receiver == t_mid.receiver
                                        {
                                            best = Some((
                                                RValue::IfaceNew {
                                                    value: Operand::Copy(Place::Local(inner_l)),
                                                    vtable: direct_vt.clone(),
                                                    on_stack: false,
                                                    unwrapped: td.unwrapped,
                                                },
                                                involved.clone(),
                                            ));
                                        }
                                        match &t_mid.receiver {
                                            Ty::Iface(_) => {
                                                layer_cur = inner_l;
                                                next_use_pos = lw_pos;
                                            }
                                            _ => break 'layers,
                                        }
                                    }
                                    return best.map(|(rv, inv)| (dest_local, rv, inv));
                                }

                                // Case B: `ViewOf(val, view)` on an exact non-optional concrete
                                // class or shape (including through inlined `Use` copy chains).
                                let d = body.locals.get(cur as usize)?;
                                if d.cell || d.boxed || d.ty.is_opt() {
                                    return None;
                                }
                                let root_pos = def_pos[cur as usize];
                                let first_use = if let Some(&(_, first_copy)) = chain.last() {
                                    if def_count.get(cur as usize).copied() != Some(1) {
                                        return None;
                                    }
                                    let mut prev = root_pos;
                                    for &(_, c_pos) in chain.iter().rev() {
                                        if let Some(p) = prev
                                            && (!cfg_dominates(body, p, c_pos)
                                                || clobbers_between(body, c_pos, use_pos, c_pos, p))
                                        {
                                            return None;
                                        }
                                        if let Some(rp) = root_pos
                                            && prev != Some(rp)
                                            && clobbers_between(body, c_pos, use_pos, c_pos, rp)
                                        {
                                            return None;
                                        }
                                        prev = Some(c_pos);
                                    }
                                    if let Some(p) = prev
                                        && !cfg_dominates(body, p, use_pos)
                                    {
                                        return None;
                                    }
                                    first_copy
                                } else {
                                    use_pos
                                };
                                let exact_concrete = match &d.ty {
                                    Ty::Class(c) => {
                                        classes.get(c).is_some_and(|ci| !ci.polymorphic)
                                            || new_defs.get(&cur).is_some_and(|(n_pos, nc)| {
                                                nc == c
                                                    && cfg_dominates(body, *n_pos, first_use)
                                                    && (chain.is_empty()
                                                        || !clobbers_between(body, first_use, use_pos, first_use, *n_pos))
                                            })
                                    }
                                    Ty::Shape(s) => {
                                        !widened_or_twin.contains(s)
                                            || obj_defs.get(&cur).is_some_and(|(o_pos, os)| {
                                                os == s
                                                    && cfg_dominates(body, *o_pos, first_use)
                                                    && (chain.is_empty()
                                                        || !clobbers_between(body, first_use, use_pos, first_use, *o_pos))
                                            })
                                    }
                                    _ => false,
                                };
                                if !exact_concrete {
                                    return None;
                                }
                                let direct_vt = direct_witness_index.get(&(*view, d.ty.clone()))?;
                                let td = witnesses.get(direct_vt)?;
                                if td.view != Some(*view) || td.receiver != d.ty {
                                    return None;
                                }
                                let inv: Vec<LocalId> = chain.into_iter().map(|(l, _)| l).collect();
                                Some((
                                    dest_local,
                                    RValue::IfaceNew {
                                        value: Operand::Copy(Place::Local(cur)),
                                        vtable: direct_vt.clone(),
                                        on_stack: false,
                                        unwrapped: td.unwrapped,
                                    },
                                    inv,
                                ))
                            })
                        }
                        StmtKind::Assign(dest, RValue::Recast { value: arg, from, to }) => {
                            let dest_local = match dest {
                                Place::Local(l) => Some(*l),
                                _ => None,
                            };
                            let arg_l = match arg {
                                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                                    Some(*l)
                                }
                                _ => None,
                            };
                            arg_l.and_then(|arg_l| {
                                let mut chain: Vec<(LocalId, MirPos)> = Vec::new();
                                let mut cur = arg_l;
                                let mut seen: HashSet<LocalId> = HashSet::default();
                                if let Some(d) = dest_local {
                                    seen.insert(d);
                                }
                                for _ in 0..16 {
                                    if !seen.insert(cur) {
                                        return None;
                                    }
                                    if iface_defs.contains_key(&cur) {
                                        break;
                                    }
                                    let &(c_pos, src) = copy_defs.get(&cur)?;
                                    chain.push((cur, c_pos));
                                    cur = src;
                                }
                                let (w_pos, inner_op, vt) = iface_defs.get(&cur)?;
                                let w_pos = *w_pos;
                                let mut prev = w_pos;
                                for &(_, c_pos) in chain.iter().rev() {
                                    if !cfg_dominates(body, prev, c_pos)
                                        || clobbers_between(body, c_pos, use_pos, c_pos, w_pos)
                                    {
                                        return None;
                                    }
                                    prev = c_pos;
                                }
                                if !cfg_dominates(body, prev, use_pos) {
                                    return None;
                                }
                                let inner_l = match inner_op {
                                    Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
                                    _ => return None,
                                };
                                if body.locals.get(inner_l as usize).is_none_or(|d| d.cell || d.boxed)
                                    || def_count.get(inner_l as usize).copied() != Some(1)
                                {
                                    return None;
                                }
                                if let Some(inner_pos) = def_pos[inner_l as usize]
                                    && (!cfg_dominates(body, inner_pos, w_pos)
                                        || clobbers_between(body, w_pos, use_pos, w_pos, inner_pos))
                                {
                                    return None;
                                }
                                let t = witnesses.get(vt)?;
                                if t.view != Some(*from) {
                                    return None;
                                }
                                let inner_ty = &body.locals[inner_l as usize].ty;
                                if inner_ty.is_opt()
                                    || *inner_ty != t.receiver
                                    || matches!(t.receiver, Ty::Undef | Ty::Null | Ty::Never)
                                {
                                    return None;
                                }
                                let direct_vt = direct_witness_index.get(&(*to, t.receiver.clone()))?;
                                let td = witnesses.get(direct_vt)?;
                                if td.view != Some(*to) || td.receiver != t.receiver {
                                    return None;
                                }
                                let mut inv = Vec::with_capacity(chain.len() + 1);
                                inv.push(cur);
                                for (cl, _) in chain {
                                    inv.push(cl);
                                }
                                Some((
                                    dest_local,
                                    RValue::IfaceNew {
                                        value: Operand::Copy(Place::Local(inner_l)),
                                        vtable: direct_vt.clone(),
                                        on_stack: false,
                                        unwrapped: td.unwrapped,
                                    },
                                    inv,
                                ))
                            })
                        }
                        _ => None,
                    }
                };
                if let Some((dest_local, new_rv, inv)) = folded
                    && let StmtKind::Assign(_, rv) = &mut body.blocks[bb_idx].stmts[si].kind
                {
                    if let Some(dst) = dest_local
                        && !is_param[dst as usize]
                        && def_count[dst as usize] == 1
                        && !body.locals[dst as usize].cell
                    {
                        match &new_rv {
                            RValue::IfaceNew { value, vtable, .. } => {
                                iface_defs.insert(dst, (use_pos, value.clone(), vtable.clone()));
                                view_made_iface_new = true;
                            }
                            RValue::Use(Operand::Copy(Place::Local(src))) => {
                                copy_defs.insert(dst, (use_pos, *src));
                            }
                            _ => {}
                        }
                    }
                    *rv = new_rv;
                    any_collapsed = true;
                    prune_candidates.extend(inv);
                }
            }
        }
        if view_made_iface_new && iface_defs.len() >= 2 {
            any_collapsed |= collapse_nested_iface_new(
                body,
                &def_count,
                &def_pos,
                &mut iface_defs,
                &mut copy_defs,
                ctx,
                &mut prune_candidates,
                &mut missed_directs,
            );
        }
    }

    // 2.5. Fold reverse round-trips into `ts.unbox.view.K`:
    //   - `ts_iface_value(iface: Ty::Iface(K)) -> ts.unbox.view.K(u)` => `Use(iface)`
    //   - `SumNew(Desc, raw, Some(T)) -> ts.unbox.view.K(u)` => `IfaceNew(raw, vt)` (or `Use(raw)` for `Ty::Iface(K)`)
    if has_unbox_call && (!iface_value_defs.is_empty() || !sum_desc_defs.is_empty()) {
        let mut reverse_made_iface_new = false;
        let rpo = body.rpo();
        for bb in rpo {
            let bb_idx = bb as usize;
            let nstmts = body.blocks[bb_idx].stmts.len();
            for si in 0..nstmts {
                let use_pos = MirPos { bb, stmt: si };
                let folded: Option<(Option<LocalId>, Option<RValue>, Vec<LocalId>)> = {
                    let st = &body.blocks[bb_idx].stmts[si];
                    let (dest_local, is_eval, name, arg) = match &st.kind {
                        StmtKind::Assign(
                            dest,
                            RValue::Call { func: Callee::Static(name), args },
                        ) if args.len() == 1 => {
                            let dl = match dest {
                                Place::Local(l) => Some(*l),
                                _ => None,
                            };
                            (dl, false, name, &args[0])
                        }
                        StmtKind::Eval(RValue::Call { func: Callee::Static(name), args })
                            if args.len() == 1 =>
                        {
                            (None, true, name, &args[0])
                        }
                        _ => continue,
                    };
                    let Some(view_info) = unbox_views.get(name.trim_start_matches('@')) else {
                        continue;
                    };
                    resolve_reverse_unbox_arg(
                        body,
                        arg,
                        view_info,
                        use_pos,
                        &def_count,
                        &def_pos,
                        &copy_defs,
                        &iface_value_defs,
                        &sum_desc_defs,
                        &new_defs,
                        &obj_defs,
                        ctx,
                    )
                    .map(|(rv, inv)| (dest_local, (!is_eval).then_some(rv), inv))
                };
                if let Some((dest_local, rv_opt, inv)) = folded {
                    match rv_opt {
                        Some(new_rv) => {
                            if let StmtKind::Assign(_, rv) = &mut body.blocks[bb_idx].stmts[si].kind
                            {
                                if let Some(dst) = dest_local {
                                    unbox_defs.remove(&dst);
                                    if !is_param[dst as usize]
                                        && def_count[dst as usize] == 1
                                        && !body.locals[dst as usize].cell
                                    {
                                        match &new_rv {
                                            RValue::IfaceNew { value, vtable, .. } => {
                                                iface_defs.insert(
                                                    dst,
                                                    (use_pos, value.clone(), vtable.clone()),
                                                );
                                                reverse_made_iface_new = true;
                                            }
                                            RValue::Use(Operand::Copy(Place::Local(src))) => {
                                                copy_defs.insert(dst, (use_pos, *src));
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                                if let RValue::Recast { from, to, .. } = &new_rv {
                                    recast_pairs.insert((*from, *to));
                                }
                                *rv = new_rv;
                                any_collapsed = true;
                                prune_candidates.extend(inv);
                            }
                        }
                        None => {
                            drop_evals.insert((bb_idx, si));
                            any_collapsed = true;
                            prune_candidates.extend(inv);
                        }
                    }
                }
            }

            let term_folded: Option<(RValue, Vec<LocalId>)> = match &body.blocks[bb_idx].term {
                Term::Call { func: Callee::Static(name), args, .. } if args.len() == 1 => {
                    unbox_views.get(name.trim_start_matches('@')).and_then(|view_info| {
                        resolve_reverse_unbox_arg(
                            body,
                            &args[0],
                            view_info,
                            MirPos { bb, stmt: usize::MAX },
                            &def_count,
                            &def_pos,
                            &copy_defs,
                            &iface_value_defs,
                            &sum_desc_defs,
                            &new_defs,
                            &obj_defs,
                            ctx,
                        )
                    })
                }
                _ => None,
            };
            if let Some((new_rv, inv)) = term_folded {
                let blk = &mut body.blocks[bb_idx];
                let old = std::mem::replace(&mut blk.term, Term::Unreachable);
                if let Term::Call { dest, ret, .. } = old {
                    if let Some(place) = dest {
                        let new_si = blk.stmts.len();
                        let new_pos = MirPos { bb, stmt: new_si };
                        if let Place::Local(dst) = &place {
                            unbox_defs.remove(dst);
                            def_pos[*dst as usize] = Some(new_pos);
                            if !is_param[*dst as usize]
                                && def_count[*dst as usize] == 1
                                && !body.locals[*dst as usize].cell
                            {
                                match &new_rv {
                                    RValue::IfaceNew { value, vtable, .. } => {
                                        iface_defs.insert(
                                            *dst,
                                            (new_pos, value.clone(), vtable.clone()),
                                        );
                                        reverse_made_iface_new = true;
                                    }
                                    RValue::Use(Operand::Copy(Place::Local(src))) => {
                                        copy_defs.insert(*dst, (new_pos, *src));
                                    }
                                    _ => {}
                                }
                            }
                        }
                        if let RValue::Recast { from, to, .. } = &new_rv {
                            recast_pairs.insert((*from, *to));
                        }
                        blk.stmts.push(Stmt::new(StmtKind::Assign(place, new_rv), blk.span));
                    }
                    blk.term = Term::Goto(ret);
                }
                any_collapsed = true;
                prune_candidates.extend(inv);
            }
        }
        if reverse_made_iface_new && iface_defs.len() >= 2 {
            any_collapsed |= collapse_nested_iface_new(
                body,
                &def_count,
                &def_pos,
                &mut iface_defs,
                &mut copy_defs,
                ctx,
                &mut prune_candidates,
                &mut missed_directs,
            );
        }
    }

    // 3. Elide `IfaceNew` + `ts_iface_value`, `ts.unbox.view.K` +
    // `ts_iface_value`, and single-use `ts.unbox.view.K` + `Callee::Bound` pairs.
    let mut stmt_rewrites: Vec<(usize, usize, Option<RValue>)> = Vec::new();
    let mut term_rewrites: Vec<(usize, RValue)> = Vec::new();
    let mut pending_unbox_elisions: Vec<(UnboxUseSite, MirPos, String, String, Vec<LocalId>)> =
        Vec::new();
    let mut pending_slot_elisions: Vec<PendingSlotElision> = Vec::new();

    let need_reads = !unbox_defs.is_empty() && (has_iface_value || has_bound_call);
    let reads = if need_reads { count_local_reads(body) } else { Vec::new() };
    let mut claimed_unbox: HashSet<LocalId> = HashSet::default();

    if has_iface_value {
        let resolve_erasure = |arg: &Operand, use_pos: MirPos| -> Option<(RValue, Vec<LocalId>)> {
            resolve_iface_erasure(
                body,
                ctx,
                arg,
                use_pos,
                &def_count,
                &def_pos,
                &iface_defs,
                &copy_defs,
            )
        };

        let resolve_unbox_erasure =
            |arg: &Operand,
             use_pos: MirPos,
             claimed: &HashSet<LocalId>|
             -> Option<(LocalId, MirPos, String, String, Vec<LocalId>)> {
                if unbox_defs.is_empty() {
                    return None;
                }
                let arg_l = match arg {
                    Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
                    _ => return None,
                };
                let mut chain: Vec<(LocalId, MirPos)> = Vec::new();
                let mut cur = arg_l;
                let mut seen: HashSet<LocalId> = HashSet::default();
                for _ in 0..16 {
                    if !seen.insert(cur) {
                        return None;
                    }
                    if unbox_defs.contains_key(&cur) {
                        break;
                    }
                    let &(c_pos, src) = copy_defs.get(&cur)?;
                    chain.push((cur, c_pos));
                    cur = src;
                }
                let udef = unbox_defs.get(&cur)?;
                if claimed.contains(&cur)
                    || reads.get(cur as usize).copied() != Some(1)
                    || !unbox_views.get(&udef.bare_name).is_some_and(UnboxViewInfo::can_unwrap)
                {
                    return None;
                }
                for &(cl, _) in &chain {
                    if reads.get(cl as usize).copied() != Some(1)
                        || body
                            .locals
                            .get(cl as usize)
                            .is_none_or(|d| d.cell || d.boxed || d.borrows.is_some())
                    {
                        return None;
                    }
                }
                let w_pos = udef.pos;
                let mut prev = w_pos;
                for &(_, c_pos) in chain.iter().rev() {
                    if !cfg_dominates(body, prev, c_pos)
                        || clobbers_between(body, c_pos, use_pos, c_pos, w_pos)
                    {
                        return None;
                    }
                    prev = c_pos;
                }
                if !cfg_dominates(body, prev, use_pos) {
                    return None;
                }
                let chain_locals: Vec<LocalId> = chain.into_iter().map(|(cl, _)| cl).collect();
                Some((cur, w_pos, udef.raw_name.clone(), udef.bare_name.clone(), chain_locals))
            };

        for (bb_idx, blk) in body.blocks.iter().enumerate() {
            let bb = bb_idx as BlockId;
            for (si, st) in blk.stmts.iter().enumerate() {
                let use_pos = MirPos { bb, stmt: si };
                match &st.kind {
                    StmtKind::Assign(
                        _,
                        RValue::Call { func: Callee::Runtime("ts_iface_value"), args },
                    ) if args.len() == 1 => {
                        if let Some((rv, involved)) = resolve_erasure(&args[0], use_pos) {
                            stmt_rewrites.push((bb_idx, si, Some(rv)));
                            prune_candidates.extend(involved);
                        } else if let Some((w_l, w_pos, raw_name, bare_name, chain_locals)) =
                            resolve_unbox_erasure(&args[0], use_pos, &claimed_unbox)
                        {
                            claimed_unbox.insert(w_l);
                            pending_unbox_elisions.push((
                                UnboxUseSite::Assign(bb_idx, si),
                                w_pos,
                                raw_name,
                                bare_name,
                                chain_locals,
                            ));
                        }
                    }
                    StmtKind::Eval(RValue::Call {
                        func: Callee::Runtime("ts_iface_value"),
                        args,
                    }) if args.len() == 1 => {
                        if let Some((_, involved)) = resolve_erasure(&args[0], use_pos) {
                            stmt_rewrites.push((bb_idx, si, None));
                            prune_candidates.extend(involved);
                        } else if let Some((w_l, w_pos, raw_name, bare_name, chain_locals)) =
                            resolve_unbox_erasure(&args[0], use_pos, &claimed_unbox)
                        {
                            claimed_unbox.insert(w_l);
                            pending_unbox_elisions.push((
                                UnboxUseSite::Eval(bb_idx, si),
                                w_pos,
                                raw_name,
                                bare_name,
                                chain_locals,
                            ));
                        }
                    }
                    _ => {}
                }
            }
            if let Term::Call {
                func: Callee::Runtime("ts_iface_value"),
                args,
                ..
            } = &blk.term
                && args.len() == 1
            {
                let use_pos = MirPos { bb, stmt: usize::MAX };
                if let Some((rv, involved)) = resolve_erasure(&args[0], use_pos) {
                    term_rewrites.push((bb_idx, rv));
                    prune_candidates.extend(involved);
                } else if let Some((w_l, w_pos, raw_name, bare_name, chain_locals)) =
                    resolve_unbox_erasure(&args[0], use_pos, &claimed_unbox)
                {
                    claimed_unbox.insert(w_l);
                    pending_unbox_elisions.push((
                        UnboxUseSite::Term(bb_idx),
                        w_pos,
                        raw_name,
                        bare_name,
                        chain_locals,
                    ));
                }
            }
        }
    }

    if !unbox_defs.is_empty() && has_bound_call {
        let preds = body.predecessors();
        let resolve_unbox_bound = |witness: &Operand,
                                   slot: u32,
                                   args: &[Operand],
                                   dest: Option<&Place>,
                                   use_site: UnboxUseSite,
                                   use_pos: MirPos,
                                   claimed: &HashSet<LocalId>|
         -> Option<(LocalId, PendingSlotElision)> {
            if slot == WitnessTable::ALWAYS_NULL_SLOT || args.is_empty() {
                return None;
            }
            let arg_l = match witness {
                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
                _ => return None,
            };
            let mut chain: Vec<(LocalId, MirPos)> = Vec::new();
            let mut cur = arg_l;
            let mut seen: HashSet<LocalId> = HashSet::default();
            for _ in 0..16 {
                if !seen.insert(cur) {
                    return None;
                }
                if unbox_defs.contains_key(&cur) {
                    break;
                }
                let &(c_pos, src) = copy_defs.get(&cur)?;
                chain.push((cur, c_pos));
                cur = src;
            }
            let udef = unbox_defs.get(&cur)?;
            if claimed.contains(&cur) {
                return None;
            }
            let skeleton = unbox_views.get(&udef.bare_name)?.slot_skeleton.as_ref()?;
            for &(cl, _) in &chain {
                if body
                    .locals
                    .get(cl as usize)
                    .is_none_or(|d| d.cell || d.boxed || d.borrows.is_some())
                {
                    return None;
                }
            }
            let mut chain_set: HashSet<LocalId> = HashSet::default();
            chain_set.insert(cur);
            for &(cl, _) in &chain {
                chain_set.insert(cl);
            }
            if args.iter().any(|a| operand_reads_any(a, &chain_set)) {
                return None;
            }
            let input_local = match &udef.input {
                Operand::Const(_) => None,
                Operand::Copy(Place::Local(ul)) | Operand::Move(Place::Local(ul)) => {
                    if chain_set.contains(ul)
                        || body.locals.get(*ul as usize).is_none_or(|d| d.cell || d.boxed)
                    {
                        return None;
                    }
                    Some(*ul)
                }
                _ => return None,
            };

            let (extra_params, bound_args, ret_ty, ret_repr) =
                extract_bound_call_sig(body, args, dest)?;
            if !can_elide_slot(
                skeleton,
                slot,
                &extra_params,
                &ret_ty,
                ret_repr,
                witnesses,
                entry_sigs,
            ) {
                return None;
            }
            let slot_raw_name =
                slot_body_name(&udef.raw_name, slot, &extra_params, &ret_ty, ret_repr);
            let slot_bare_name = slot_raw_name.trim_start_matches('@').to_string();
            if existing_names.contains(&slot_bare_name) {
                return None;
            }

            let w_pos = udef.pos;
            let mut prev = w_pos;
            for &(_, c_pos) in chain.iter().rev() {
                if !cfg_dominates(body, prev, c_pos)
                    || clobbers_between(body, c_pos, use_pos, c_pos, w_pos)
                {
                    return None;
                }
                prev = c_pos;
            }
            if !cfg_dominates(body, prev, use_pos) {
                return None;
            }

            let path = verify_unbox_to_bound_path(
                body,
                &preds,
                w_pos,
                use_pos,
                &chain_set,
                input_local,
            )?;
            for &l in &chain_set {
                let expected = 1 + path.req_reads.get(&l).copied().unwrap_or(0);
                if reads.get(l as usize).copied() != Some(expected) {
                    return None;
                }
            }

            let chain_locals: Vec<LocalId> = chain.into_iter().map(|(cl, _)| cl).collect();
            Some((
                cur,
                PendingSlotElision {
                    use_site,
                    w_pos,
                    slot_raw_name,
                    slot_bare_name,
                    spec: SlotSpecKey {
                        bare_name: udef.bare_name.clone(),
                        slot,
                        extra_params,
                        ret_ty,
                        ret_repr,
                    },
                    input: udef.input.clone(),
                    bound_args,
                    chain_locals,
                    req_recv_stmts: path.req_recv_stmts,
                    req_recv_terms: path.req_recv_terms,
                },
            ))
        };

        for (bb_idx, blk) in body.blocks.iter().enumerate() {
            let bb = bb_idx as BlockId;
            for (si, st) in blk.stmts.iter().enumerate() {
                let use_pos = MirPos { bb, stmt: si };
                let found = match &st.kind {
                    StmtKind::Assign(
                        dest,
                        RValue::Call { func: Callee::Bound { witness, slot, .. }, args },
                    ) => resolve_unbox_bound(
                        witness,
                        *slot,
                        args,
                        Some(dest),
                        UnboxUseSite::Assign(bb_idx, si),
                        use_pos,
                        &claimed_unbox,
                    ),
                    StmtKind::Eval(RValue::Call {
                        func: Callee::Bound { witness, slot, .. },
                        args,
                    }) => resolve_unbox_bound(
                        witness,
                        *slot,
                        args,
                        None,
                        UnboxUseSite::Eval(bb_idx, si),
                        use_pos,
                        &claimed_unbox,
                    ),
                    _ => None,
                };
                if let Some((w_l, pending)) = found {
                    claimed_unbox.insert(w_l);
                    pending_slot_elisions.push(pending);
                }
            }
            if let Term::Call { func: Callee::Bound { witness, slot, .. }, args, dest, .. } = &blk.term
                && let Some((w_l, pending)) = resolve_unbox_bound(
                    witness,
                    *slot,
                    args,
                    dest.as_ref(),
                    UnboxUseSite::Term(bb_idx),
                    MirPos { bb, stmt: usize::MAX },
                    &claimed_unbox,
                )
            {
                claimed_unbox.insert(w_l);
                pending_slot_elisions.push(pending);
            }
        }
    }

    for (use_site, w_pos, raw_name, bare_name, chain_locals) in pending_unbox_elisions {
        let erased = body.new_local(Ty::Unknown, Repr::F64, None);
        let unwrap_callee = format!("{raw_name}.unwrap");
        needed_unwraps.insert(bare_name);
        if w_pos.stmt == usize::MAX {
            if let Term::Call { func, dest, .. } = &mut body.blocks[w_pos.bb as usize].term {
                *func = Callee::Static(unwrap_callee);
                *dest = Some(Place::Local(erased));
            }
        } else if let StmtKind::Assign(place, RValue::Call { func, .. }) =
            &mut body.blocks[w_pos.bb as usize].stmts[w_pos.stmt].kind
        {
            *place = Place::Local(erased);
            *func = Callee::Static(unwrap_callee);
        }
        match use_site {
            UnboxUseSite::Assign(bb_idx, si) => {
                stmt_rewrites.push((
                    bb_idx,
                    si,
                    Some(RValue::Use(Operand::Copy(Place::Local(erased)))),
                ));
            }
            UnboxUseSite::Eval(bb_idx, si) => {
                stmt_rewrites.push((bb_idx, si, None));
            }
            UnboxUseSite::Term(bb_idx) => {
                term_rewrites.push((bb_idx, RValue::Use(Operand::Copy(Place::Local(erased)))));
            }
        }
        prune_candidates.extend(chain_locals);
    }

    let mut any_slot_elided = false;
    for pending in pending_slot_elisions {
        any_slot_elided = true;
        needed_slots.entry(pending.slot_bare_name).or_insert(pending.spec);
        if pending.w_pos.stmt == usize::MAX {
            let blk = &mut body.blocks[pending.w_pos.bb as usize];
            if let Term::Call { ret, .. } = blk.term {
                blk.term = Term::Goto(ret);
            }
        } else {
            drop_evals.insert((pending.w_pos.bb as usize, pending.w_pos.stmt));
        }
        drop_evals.extend(pending.req_recv_stmts);
        for req_bb in pending.req_recv_terms {
            let blk = &mut body.blocks[req_bb];
            if let Term::Call { ret, .. } = blk.term {
                blk.term = Term::Goto(ret);
            }
        }
        let mut new_args = Vec::with_capacity(1 + pending.bound_args.len());
        new_args.push(pending.input);
        new_args.extend(pending.bound_args);
        match pending.use_site {
            UnboxUseSite::Assign(bb_idx, si) | UnboxUseSite::Eval(bb_idx, si) => {
                stmt_rewrites.push((
                    bb_idx,
                    si,
                    Some(RValue::Call {
                        func: Callee::Static(pending.slot_raw_name),
                        args: new_args,
                    }),
                ));
            }
            UnboxUseSite::Term(bb_idx) => {
                if let Term::Call { func, args, .. } = &mut body.blocks[bb_idx].term {
                    *func = Callee::Static(pending.slot_raw_name);
                    *args = new_args;
                }
            }
        }
        prune_candidates.extend(pending.chain_locals);
    }

    let had_single_changes = any_collapsed
        || any_slot_elided
        || !stmt_rewrites.is_empty()
        || !term_rewrites.is_empty()
        || !drop_evals.is_empty();

    for (bb_idx, si, rv_opt) in stmt_rewrites {
        match rv_opt {
            Some(new_rv) => match &mut body.blocks[bb_idx].stmts[si].kind {
                StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => *rv = new_rv,
                _ => {}
            },
            None => {
                drop_evals.insert((bb_idx, si));
            }
        }
    }
    if !drop_evals.is_empty() {
        for (bb_idx, blk) in body.blocks.iter_mut().enumerate() {
            let mut idx = 0usize;
            blk.stmts.retain(|_| {
                let keep = !drop_evals.contains(&(bb_idx, idx));
                idx += 1;
                keep
            });
        }
    }
    for (bb_idx, new_rv) in term_rewrites {
        let blk = &mut body.blocks[bb_idx];
        if let RValue::Call { func: Callee::Runtime("ts_iface_value"), args: new_args } = &new_rv
            && let Term::Call { func: Callee::Runtime("ts_iface_value"), args, .. } = &mut blk.term
        {
            *args = new_args.clone();
            continue;
        }
        let old = std::mem::replace(&mut blk.term, Term::Unreachable);
        if let Term::Call { dest, ret, .. } = old {
            if let Some(place) = dest {
                blk.stmts.push(Stmt::new(StmtKind::Assign(place, new_rv), blk.span));
            }
            blk.term = Term::Goto(ret);
        }
    }

    let any_guarded_recast = if has_unbox_call && has_iface_value && !body.small {
        guard_cross_view_unbox_calls(body, ctx, &mut prune_candidates, &mut recast_pairs)
    } else {
        false
    };

    let any_multi_arm = if has_iface_value {
        elide_multi_arm_iface_value(body, ctx, &mut prune_candidates)
    } else {
        false
    };

    if !had_single_changes && !any_guarded_recast && !any_multi_arm {
        return ElideBodyOut { unwraps: needed_unwraps, slots: needed_slots, missed_directs, recast_pairs };
    }

    // Fixed-point dead-code cleanup of any now-unused copy chain,
    // `RValue::IfaceNew`, `RValue::SumNew`, and pure `ts_iface_value` definitions.
    loop {
        let reads = count_local_reads(body);
        let mut removed = false;
        for blk in &mut body.blocks {
            blk.stmts.retain(|st| {
                if let StmtKind::Assign(
                    Place::Local(l),
                    RValue::IfaceNew { .. }
                    | RValue::Use(_)
                    | RValue::SumNew { .. }
                    | RValue::Call { func: Callee::Runtime("ts_iface_value"), .. },
                ) = &st.kind
                    && prune_candidates.contains(l)
                    && reads.get(*l as usize).copied() == Some(0)
                {
                    removed = true;
                    return false;
                }
                true
            });
            if let Term::Call {
                func: Callee::Runtime("ts_iface_value"),
                dest: Some(Place::Local(l)),
                ret,
                ..
            } = &blk.term
                && prune_candidates.contains(l)
                && reads.get(*l as usize).copied() == Some(0)
            {
                blk.term = Term::Goto(*ret);
                removed = true;
            }
        }
        if !removed {
            break;
        }
    }

    ElideBodyOut { unwraps: needed_unwraps, slots: needed_slots, missed_directs, recast_pairs }
}

/// Guarded fast-path specialization for remaining cross-view
/// `u = ts_iface_value(iface: Ty::Iface(src_view)) -> dst = ts.unbox.view.K(u)`
/// downcasts whose `src_view` is not completely covered by `dst_view` (or is
/// aliased), e.g. `self as ContextImpl<Services>` where `Context` also admits
/// `Proto` / `OverlayProto` / `unknown` while `ContextImpl` has 2 unwrapped
/// plain shapes (`flat` and `overlay`).
///
/// Guards `iface` directly with `RValue::DescIs { ask: DescAsk::Exact(T), tag: 0 }`
/// against up to 4 inline-only unwrapped concrete receivers of `dst_view`,
/// recasting with 0 instructions on hit and sinking `ts_iface_value` +
/// `ts.unbox.view.K` into an `unlikely` fallback block on miss.
fn guard_cross_view_unbox_calls(
    body: &mut Body,
    ctx: &ElideCtx<'_>,
    prune_candidates: &mut HashSet<LocalId>,
    recast_pairs: &mut HashSet<(u32, u32)>,
) -> bool {
    use crate::ty::{Repr, Ty};

    const MAX_GUARDED_RECEIVERS: usize = 4;

    let (def_count, is_param, def_pos) = compute_effective_defs(body);
    let reads = count_local_reads(body);

    type IfaceValueDef = (MirPos, Operand, Option<(BlockId, Option<BlockId>)>);
    let mut copy_defs: HashMap<LocalId, (MirPos, LocalId)> = HashMap::default();
    let mut iface_value_defs: HashMap<LocalId, IfaceValueDef> = HashMap::default();

    for (bb_idx, blk) in body.blocks.iter().enumerate() {
        let bb = bb_idx as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            if is_param[*l as usize]
                || def_count[*l as usize] != 1
                || body.locals[*l as usize].cell
                || body.locals[*l as usize].boxed
            {
                continue;
            }
            let pos = MirPos { bb, stmt: si };
            match rv {
                RValue::Use(
                    Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                ) => {
                    copy_defs.insert(*l, (pos, *src));
                }
                RValue::Call { func: Callee::Runtime("ts_iface_value"), args }
                    if args.len() == 1 =>
                {
                    iface_value_defs.insert(*l, (pos, args[0].clone(), None));
                }
                _ => {}
            }
        }
        if let Term::Call {
            func: Callee::Runtime("ts_iface_value"),
            args,
            dest: Some(Place::Local(l)),
            ret,
            unwind,
        } = &blk.term
            && args.len() == 1
            && !is_param[*l as usize]
            && def_count[*l as usize] == 1
            && !body.locals[*l as usize].cell
            && !body.locals[*l as usize].boxed
        {
            iface_value_defs.insert(
                *l,
                (MirPos { bb, stmt: usize::MAX }, args[0].clone(), Some((*ret, *unwind))),
            );
        }
    }

    if iface_value_defs.is_empty() {
        return false;
    }

    struct PendingGuard {
        bb_idx: usize,
        stmt_idx: Option<usize>,
        dst: LocalId,
        iface_l: LocalId,
        src_view: u32,
        dst_view: u32,
        unbox_raw_name: String,
        u_unwind: Option<BlockId>,
        receivers: Vec<Ty>,
        involved: Vec<LocalId>,
    }

    let is_inline_exact_unwrapped = |recv: &Ty, vt_sym: &str, dst_view: u32| -> bool {
        let Some(t) = ctx.witnesses.get(vt_sym) else {
            return false;
        };
        if t.view != Some(dst_view) || t.receiver != *recv || !t.unwrapped {
            return false;
        }
        match recv {
            Ty::Shape(s) => {
                // `emit.rs::init_inline_desc_tables` maps `layout_to_desc[lid(s)] = did(s)`
                // for every unwrapped witness shape (even widened keys/targets, via
                // `ensure_iface_descs`), and every shape has a distinct `layout_id`.
                // When `!boxed_shape_witnesses.contains(s)`, no `Ty::Iface` value can
                // ever carry a `TS_OBJ_DESC` with `did(s)`, so `DescIs(..., Exact(Shape(s)), 0)`
                // is both fast (inline `TS_OBJ_PLAIN | lid<<8` check) and 100% sound.
                // For shapes in `layout_twins`, also require every twin to be an unwrapped
                // receiver of `dst_view`.
                if ctx.boxed_shape_witnesses.contains(s) {
                    return false;
                }
                ctx.shape_twins.get(s).is_none_or(|twins| {
                    twins.iter().all(|&twin| {
                        ctx.direct_witness_index
                            .get(&(dst_view, Ty::Shape(twin)))
                            .and_then(|vt| ctx.witnesses.get(vt))
                            .is_some_and(|wt| wt.view == Some(dst_view) && wt.unwrapped)
                    })
                })
            }
            Ty::Class(c) => ctx.inline_exact_classes.contains(c),
            _ => false,
        }
    };

    let check_site = |bb_idx: usize,
                      stmt_idx: Option<usize>,
                      dst: LocalId,
                      name: &str,
                      arg: &Operand,
                      use_unwind: Option<BlockId>|
     -> Option<PendingGuard> {
        if body.blocks[bb_idx].unlikely {
            return None;
        }
        let view_info = ctx.unbox_views.get(name.trim_start_matches('@'))?;
        if !view_info.param_is_unknown || view_info.direct_arms.is_empty() {
            return None;
        }
        let dst_view = view_info.view;
        let d_dst = body.locals.get(dst as usize)?;
        if d_dst.cell || d_dst.boxed || d_dst.borrows.is_some() || d_dst.ty != Ty::Iface(dst_view) {
            return None;
        }
        let arg_l = match arg {
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
            _ => return None,
        };
        let mut chain: Vec<(LocalId, MirPos)> = Vec::new();
        let mut cur = arg_l;
        let mut seen: HashSet<LocalId> = HashSet::default();
        for _ in 0..16 {
            if !seen.insert(cur) {
                return None;
            }
            if iface_value_defs.contains_key(&cur) {
                break;
            }
            let &(c_pos, src) = copy_defs.get(&cur)?;
            if reads.get(cur as usize).copied() != Some(1) {
                return None;
            }
            chain.push((cur, c_pos));
            cur = src;
        }
        let (u_pos, iface_op, u_term_info) = iface_value_defs.get(&cur)?;
        let u_pos = *u_pos;
        if reads.get(cur as usize).copied() != Some(1) {
            return None;
        }
        let use_bb = bb_idx as BlockId;
        let use_pos = MirPos { bb: use_bb, stmt: stmt_idx.unwrap_or(usize::MAX) };
        let mut prev = u_pos;
        for &(_, c_pos) in chain.iter().rev() {
            if !cfg_dominates(body, prev, c_pos)
                || clobbers_between(body, c_pos, use_pos, c_pos, u_pos)
            {
                return None;
            }
            prev = c_pos;
        }
        if !cfg_dominates(body, prev, use_pos) {
            return None;
        }
        let iface_l = match iface_op {
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
            _ => return None,
        };
        if iface_l == dst
            || cur == dst
            || cur == iface_l
            || chain.iter().any(|&(l, _)| l == dst || l == iface_l)
        {
            return None;
        }
        let d_iface = body.locals.get(iface_l as usize)?;
        if d_iface.cell || d_iface.boxed || d_iface.ty.is_opt() {
            return None;
        }
        let Ty::Iface(src_view) = d_iface.ty else {
            return None;
        };
        if src_view == dst_view {
            return None;
        }
        if def_count.get(iface_l as usize).copied() == Some(1) {
            if let Some(iface_pos) = def_pos[iface_l as usize]
                && (!cfg_dominates(body, iface_pos, u_pos)
                    || clobbers_between(body, u_pos, use_pos, u_pos, iface_pos))
            {
                return None;
            }
        } else {
            // Allow a multi-def `iface_l` when `ts_iface_value` and `ts.unbox.view.K`
            // live in the same block with no intervening write to `iface_l`.
            if u_pos.bb != use_pos.bb || u_pos.stmt >= use_pos.stmt {
                return None;
            }
            let hi = stmt_idx.unwrap_or(body.blocks[bb_idx].stmts.len());
            if body.blocks[bb_idx].stmts[u_pos.stmt + 1..hi]
                .iter()
                .any(|st| statement_effects(&st.kind).1 == Some(iface_l))
            {
                return None;
            }
        }
        let u_unwind = if let Some((u_ret, Some(u_pad))) = *u_term_info {
            if use_bb != u_ret || use_unwind != Some(u_pad) {
                return None;
            }
            let limit = stmt_idx.unwrap_or(body.blocks[bb_idx].stmts.len());
            let pure_prefix = body.blocks[bb_idx].stmts[..limit].iter().all(|st| {
                matches!(
                    st.kind,
                    StmtKind::StorageLive(_)
                        | StmtKind::StorageDead(_)
                        | StmtKind::Assign(Place::Local(_), RValue::Use(_))
                )
            });
            if !pure_prefix {
                return None;
            }
            Some(u_pad)
        } else {
            None
        };

        let cmp_recv = |a: &Ty, b: &Ty| match (a, b) {
            (Ty::Shape(x), Ty::Shape(y)) => x.cmp(y),
            (Ty::Class(x), Ty::Class(y)) => x.cmp(y),
            (Ty::Shape(_), Ty::Class(_)) => std::cmp::Ordering::Less,
            (Ty::Class(_), Ty::Shape(_)) => std::cmp::Ordering::Greater,
            _ => std::cmp::Ordering::Equal,
        };
        let mut shared_receivers: Vec<Ty> = Vec::new();
        let mut other_receivers: Vec<Ty> = Vec::new();
        for (recv, vt_sym) in &view_info.direct_arms {
            if !is_inline_exact_unwrapped(recv, vt_sym, dst_view) {
                continue;
            }
            if ctx.direct_witness_index.contains_key(&(src_view, recv.clone())) {
                shared_receivers.push(recv.clone());
            } else {
                other_receivers.push(recv.clone());
            }
        }
        shared_receivers.sort_by(cmp_recv);
        other_receivers.sort_by(cmp_recv);
        let total = shared_receivers.len() + other_receivers.len();
        let receivers = if total > 0 && total <= MAX_GUARDED_RECEIVERS {
            shared_receivers.extend(other_receivers);
            shared_receivers
        } else if !shared_receivers.is_empty() && shared_receivers.len() <= MAX_GUARDED_RECEIVERS {
            shared_receivers
        } else {
            return None;
        };

        let mut involved = Vec::with_capacity(chain.len() + 1);
        involved.push(cur);
        for (cl, _) in chain {
            involved.push(cl);
        }
        Some(PendingGuard {
            bb_idx,
            stmt_idx,
            dst,
            iface_l,
            src_view,
            dst_view,
            unbox_raw_name: name.to_string(),
            u_unwind,
            receivers,
            involved,
        })
    };

    let mut term_guards: Vec<PendingGuard> = Vec::new();
    let mut stmt_guards: Vec<PendingGuard> = Vec::new();
    for (bb_idx, blk) in body.blocks.iter().enumerate() {
        for (si, st) in blk.stmts.iter().enumerate() {
            if let StmtKind::Assign(
                Place::Local(dst),
                RValue::Call { func: Callee::Static(name), args },
            ) = &st.kind
                && args.len() == 1
                && let Some(pg) = check_site(bb_idx, Some(si), *dst, name, &args[0], None)
            {
                stmt_guards.push(pg);
            }
        }
        if let Term::Call {
            func: Callee::Static(name),
            args,
            dest: Some(Place::Local(dst)),
            unwind,
            ..
        } = &blk.term
            && args.len() == 1
            && let Some(pg) = check_site(bb_idx, None, *dst, name, &args[0], *unwind)
        {
            term_guards.push(pg);
        }
    }

    if term_guards.is_empty() && stmt_guards.is_empty() {
        return false;
    }

    let build_guard_chain = |body: &mut Body,
                             start_bb: BlockId,
                             iface_l: LocalId,
                             receivers: &[Ty],
                             hit_bb: BlockId,
                             slow_bb: BlockId,
                             span: oxc_span::Span| {
        let mut at = start_bb;
        for (i, recv) in receivers.iter().enumerate() {
            let cond = body.new_temp(Ty::Bool, Repr::Int);
            body.blocks[at as usize].stmts.push(Stmt::new(
                StmtKind::Assign(
                    Place::Local(cond),
                    RValue::DescIs {
                        value: Operand::Copy(Place::Local(iface_l)),
                        ask: DescAsk::Exact(recv.clone()),
                        tag: 0,
                    },
                ),
                span,
            ));
            let next_miss = if i + 1 < receivers.len() {
                let nb = body.new_block();
                body.blocks[nb as usize].span = span;
                nb
            } else {
                slow_bb
            };
            body.blocks[at as usize].term = Term::If {
                cond: Operand::Copy(Place::Local(cond)),
                then: hit_bb,
                else_: next_miss,
            };
            at = next_miss;
        }
    };

    for pg in term_guards {
        let orig = std::mem::replace(&mut body.blocks[pg.bb_idx].term, Term::Unreachable);
        let Term::Call { ret, unwind, .. } = orig else {
            body.blocks[pg.bb_idx].term = orig;
            continue;
        };
        let span = body.blocks[pg.bb_idx].span;
        let hit_bb = body.new_block();
        body.blocks[hit_bb as usize].span = span;
        recast_pairs.insert((pg.src_view, pg.dst_view));
        body.blocks[hit_bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(pg.dst),
                RValue::Recast {
                    value: Operand::Copy(Place::Local(pg.iface_l)),
                    from: pg.src_view,
                    to: pg.dst_view,
                },
            ),
            span,
        ));
        body.blocks[hit_bb as usize].term = Term::Goto(ret);

        let u_fresh = body.new_temp(Ty::Unknown, Repr::F64);
        let slow_bb = body.new_block();
        body.blocks[slow_bb as usize].span = span;
        body.blocks[slow_bb as usize].unlikely = true;
        if let Some(u_pad) = pg.u_unwind {
            let slow_unbox_bb = body.new_block();
            body.blocks[slow_unbox_bb as usize].span = span;
            body.blocks[slow_unbox_bb as usize].unlikely = true;
            body.blocks[slow_bb as usize].term = Term::Call {
                func: Callee::Runtime("ts_iface_value"),
                args: vec![Operand::Copy(Place::Local(pg.iface_l))],
                dest: Some(Place::Local(u_fresh)),
                ret: slow_unbox_bb,
                unwind: Some(u_pad),
            };
            body.blocks[slow_unbox_bb as usize].term = Term::Call {
                func: Callee::Static(pg.unbox_raw_name),
                args: vec![Operand::Copy(Place::Local(u_fresh))],
                dest: Some(Place::Local(pg.dst)),
                ret,
                unwind,
            };
        } else {
            body.blocks[slow_bb as usize].stmts.push(Stmt::new(
                StmtKind::Assign(
                    Place::Local(u_fresh),
                    RValue::Call {
                        func: Callee::Runtime("ts_iface_value"),
                        args: vec![Operand::Copy(Place::Local(pg.iface_l))],
                    },
                ),
                span,
            ));
            body.blocks[slow_bb as usize].term = Term::Call {
                func: Callee::Static(pg.unbox_raw_name),
                args: vec![Operand::Copy(Place::Local(u_fresh))],
                dest: Some(Place::Local(pg.dst)),
                ret,
                unwind,
            };
        }

        build_guard_chain(
            body,
            pg.bb_idx as BlockId,
            pg.iface_l,
            &pg.receivers,
            hit_bb,
            slow_bb,
            span,
        );
        prune_candidates.extend(pg.involved);
    }

    stmt_guards.sort_by(|a, b| a.bb_idx.cmp(&b.bb_idx).then_with(|| b.stmt_idx.cmp(&a.stmt_idx)));
    for pg in stmt_guards {
        let Some(si) = pg.stmt_idx else { continue };
        let span = body.blocks[pg.bb_idx].stmts[si].span;
        let join_bb = body.new_block();
        body.blocks[join_bb as usize].span = body.blocks[pg.bb_idx].span;
        body.blocks[join_bb as usize].stmts = body.blocks[pg.bb_idx].stmts.split_off(si + 1);
        body.blocks[join_bb as usize].term =
            std::mem::replace(&mut body.blocks[pg.bb_idx].term, Term::Unreachable);
        body.blocks[pg.bb_idx].stmts.pop();

        let hit_bb = body.new_block();
        body.blocks[hit_bb as usize].span = span;
        recast_pairs.insert((pg.src_view, pg.dst_view));
        body.blocks[hit_bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(pg.dst),
                RValue::Recast {
                    value: Operand::Copy(Place::Local(pg.iface_l)),
                    from: pg.src_view,
                    to: pg.dst_view,
                },
            ),
            span,
        ));
        body.blocks[hit_bb as usize].term = Term::Goto(join_bb);

        let u_fresh = body.new_temp(Ty::Unknown, Repr::F64);
        let slow_bb = body.new_block();
        body.blocks[slow_bb as usize].span = span;
        body.blocks[slow_bb as usize].unlikely = true;
        body.blocks[slow_bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(u_fresh),
                RValue::Call {
                    func: Callee::Runtime("ts_iface_value"),
                    args: vec![Operand::Copy(Place::Local(pg.iface_l))],
                },
            ),
            span,
        ));
        body.blocks[slow_bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(pg.dst),
                RValue::Call {
                    func: Callee::Static(pg.unbox_raw_name),
                    args: vec![Operand::Copy(Place::Local(u_fresh))],
                },
            ),
            span,
        ));
        body.blocks[slow_bb as usize].term = Term::Goto(join_bb);

        build_guard_chain(
            body,
            pg.bb_idx as BlockId,
            pg.iface_l,
            &pg.receivers,
            hit_bb,
            slow_bb,
            span,
        );
        prune_candidates.extend(pg.involved);
    }

    true
}

fn unknown_view_compatible(shapes: &[crate::infer::Shape], src_view: u32, dst_view: u32) -> bool {
    use crate::ty::Ty;

    let (Some(src), Some(dst)) = (shapes.get(src_view as usize), shapes.get(dst_view as usize))
    else {
        return false;
    };
    if src.index_value.is_some() || dst.index_value.is_some() {
        return false;
    }
    dst.fields.iter().all(|df| {
        if df.optional || df.ty.is_opt() {
            return true;
        }
        let Some(sf) = src.fields.iter().find(|f| f.name == df.name) else {
            return false;
        };
        if sf.optional || sf.ty.is_opt() {
            return false;
        }
        sf.ty == df.ty
            || (matches!(sf.ty.inner(), Ty::Fn(_)) && matches!(df.ty.inner(), Ty::Fn(_)))
            || (matches!(
                sf.ty.inner(),
                Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Dict(_)
            ) && matches!(df.ty.inner(), Ty::Shape(_) | Ty::Iface(_)))
    })
}

fn recast_tables_cover(
    witnesses: &std::collections::BTreeMap<String, WitnessTable>,
    direct_witness_index: &HashMap<(u32, crate::ty::Ty), String>,
    shapes: &[crate::infer::Shape],
    src_view: u32,
    dst_view: u32,
) -> bool {
    use crate::ty::Ty;

    let mut concrete_count = 0usize;
    for table in witnesses.values() {
        if table.view != Some(src_view) {
            continue;
        }
        if matches!(table.receiver.inner(), Ty::Iface(_)) {
            continue;
        }
        if matches!(table.receiver, Ty::Any | Ty::Described) {
            return false;
        }
        if table.receiver == Ty::Unknown {
            if !direct_witness_index.contains_key(&(dst_view, Ty::Unknown))
                || !unknown_view_compatible(shapes, src_view, dst_view)
            {
                return false;
            }
            continue;
        }
        if !direct_witness_index.contains_key(&(dst_view, table.receiver.clone())) {
            return false;
        }
        if table.receiver != Ty::Undef {
            concrete_count += 1;
        }
    }
    concrete_count > 0
}

#[expect(clippy::too_many_arguments)]
fn resolve_reverse_unbox_arg(
    body: &Body,
    arg: &Operand,
    view_info: &UnboxViewInfo,
    use_pos: MirPos,
    def_count: &[u32],
    def_pos: &[Option<MirPos>],
    copy_defs: &HashMap<LocalId, (MirPos, LocalId)>,
    iface_value_defs: &HashMap<LocalId, (MirPos, Operand)>,
    sum_desc_defs: &HashMap<LocalId, SumDescDef>,
    new_defs: &HashMap<LocalId, (MirPos, String)>,
    obj_defs: &HashMap<LocalId, (MirPos, u32)>,
    ctx: &ElideCtx<'_>,
) -> Option<(RValue, Vec<LocalId>)> {
    use crate::ty::{SumSlot, Ty};

    if !view_info.param_is_unknown {
        return None;
    }

    let arg_l = match arg {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
        _ => return None,
    };
    let mut chain: Vec<(LocalId, MirPos)> = Vec::new();
    let mut cur = arg_l;
    let mut seen: HashSet<LocalId> = HashSet::default();
    for _ in 0..16 {
        if !seen.insert(cur) {
            return None;
        }
        if iface_value_defs.contains_key(&cur) || sum_desc_defs.contains_key(&cur) {
            break;
        }
        let Some(&(c_pos, src)) = copy_defs.get(&cur) else {
            break;
        };
        chain.push((cur, c_pos));
        cur = src;
    }

    let check_chain = |u_pos: MirPos| -> bool {
        let mut prev = u_pos;
        for &(_, c_pos) in chain.iter().rev() {
            if !cfg_dominates(body, prev, c_pos)
                || clobbers_between(body, c_pos, use_pos, c_pos, u_pos)
            {
                return false;
            }
            prev = c_pos;
        }
        cfg_dominates(body, prev, use_pos)
    };

    // Case 1: `u = ts_iface_value(iface)` -> `ts.unbox.view.K(u)` => `Use(iface)`
    // (same view) or zero-instruction `RValue::Recast` (cross-view when `src_view`
    // is non-aliased and every live witness table of `src_view` is covered by
    // `view_info.view`).
    if let Some((u_pos, iface_op)) = iface_value_defs.get(&cur) {
        let u_pos = *u_pos;
        if !check_chain(u_pos) {
            return None;
        }
        let iface_l = match iface_op {
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
            _ => return None,
        };
        let d = body.locals.get(iface_l as usize)?;
        if d.cell || d.boxed || d.ty.is_opt() {
            return None;
        }
        let Ty::Iface(src_view) = d.ty else {
            return None;
        };
        let replacement = if src_view == view_info.view {
            RValue::Use(Operand::Copy(Place::Local(iface_l)))
        } else {
            if ctx.aliased_views.contains(&src_view)
                || !recast_tables_cover(
                    ctx.witnesses,
                    ctx.direct_witness_index,
                    ctx.shapes,
                    src_view,
                    view_info.view,
                )
            {
                return None;
            }
            RValue::Recast {
                value: Operand::Copy(Place::Local(iface_l)),
                from: src_view,
                to: view_info.view,
            }
        };
        if def_count.get(iface_l as usize).copied() != Some(1) {
            return None;
        }
        if let Some(iface_pos) = def_pos[iface_l as usize]
            && (!cfg_dominates(body, iface_pos, u_pos)
                || clobbers_between(body, u_pos, use_pos, u_pos, iface_pos))
        {
            return None;
        }
        let mut involved = Vec::with_capacity(chain.len() + 1);
        involved.push(cur);
        for (cl, _) in chain {
            involved.push(cl);
        }
        return Some((replacement, involved));
    }

    // Case 2: `u = SumNew(Desc, raw, Some(T))` -> `ts.unbox.view.K(u)` =>
    // direct `IfaceNew(raw, vt)` (or `Use(raw)` when `T == Ty::Iface(K)`).
    if let Some(sdef) = sum_desc_defs.get(&cur) {
        let u_pos = sdef.pos;
        if !check_chain(u_pos) {
            return None;
        }
        if ctx.desc_slot != Some((SumSlot::Desc, sdef.tag))
            || body.locals.get(cur as usize).is_none_or(|d| d.ty != Ty::Unknown)
        {
            return None;
        }
        let raw_l = match &sdef.value {
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
            _ => return None,
        };
        let d = body.locals.get(raw_l as usize)?;
        if d.cell || d.boxed || d.ty.is_opt() || d.ty != sdef.ty {
            return None;
        }
        if def_count.get(raw_l as usize).copied() != Some(1) {
            return None;
        }
        if let Some(raw_pos) = def_pos[raw_l as usize]
            && (!cfg_dominates(body, raw_pos, u_pos)
                || clobbers_between(body, u_pos, use_pos, u_pos, raw_pos))
        {
            return None;
        }

        let replacement = if sdef.ty == Ty::Iface(view_info.view) && view_info.has_self_iface_arm {
            RValue::Use(Operand::Copy(Place::Local(raw_l)))
        } else {
            let vt = view_info.direct_arms.get(&sdef.ty)?;
            let exact_concrete = match &sdef.ty {
                Ty::Class(c) => {
                    ctx.classes.get(c).is_some_and(|ci| !ci.polymorphic)
                        || new_defs.get(&raw_l).is_some_and(|(n_pos, nc)| {
                            nc == c
                                && cfg_dominates(body, *n_pos, u_pos)
                                && !clobbers_between(body, u_pos, use_pos, u_pos, *n_pos)
                        })
                }
                Ty::Shape(s) => {
                    !ctx.widened_or_twin.contains(s)
                        || obj_defs.get(&raw_l).is_some_and(|(o_pos, os)| {
                            os == s
                                && cfg_dominates(body, *o_pos, u_pos)
                                && !clobbers_between(body, u_pos, use_pos, u_pos, *o_pos)
                        })
                }
                Ty::Dict(_) => true,
                _ => false,
            };
            if !exact_concrete {
                return None;
            }
            let unwrapped = ctx.witnesses.get(vt).is_some_and(|t| t.unwrapped);
            RValue::IfaceNew {
                value: Operand::Copy(Place::Local(raw_l)),
                vtable: vt.clone(),
                on_stack: false,
                unwrapped,
            }
        };

        let mut involved = Vec::with_capacity(chain.len() + 1);
        involved.push(cur);
        for (cl, _) in chain {
            involved.push(cl);
        }
        return Some((replacement, involved));
    }

    None
}

/// Remove side-effect-free `Place::Global` loads (and pure local copies of
/// them) whose destination local is never read anywhere in the body.
///
/// Global reads carry no TDZ check (TDZ checks are explicit `ts_check_initialized`
/// calls), so removing dead global loads eliminates dead dup + drop + cycle-check
/// traffic before `count::run`.
fn sweep_dead_global_loads(bodies: &mut [Body]) {
    let is_global_load = |rv: &RValue| {
        matches!(
            rv,
            RValue::Load(Place::Global(_))
                | RValue::Use(Operand::Copy(Place::Global(_)) | Operand::Move(Place::Global(_)))
        )
    };

    for body in bodies.iter_mut() {
        let mut global_load_locals: HashSet<LocalId> = HashSet::default();
        for blk in &body.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(Place::Local(l), rv) = &st.kind
                    && is_global_load(rv)
                {
                    global_load_locals.insert(*l);
                }
            }
        }
        if global_load_locals.is_empty() {
            continue;
        }

        let n = body.locals.len();
        let mut protected = vec![false; n];
        for &p in &body.params {
            if let Some(slot) = protected.get_mut(p as usize) {
                *slot = true;
            }
        }
        if let Some(a) = body.argc
            && let Some(slot) = protected.get_mut(a as usize)
        {
            *slot = true;
        }
        if let Some(f) = body.fallback_pad
            && let Some(slot) = protected.get_mut(f as usize)
        {
            *slot = true;
        }
        for (i, d) in body.locals.iter().enumerate() {
            if d.cell || d.boxed || d.drop_flag.is_some() || d.pinned || d.borrows.is_some() {
                protected[i] = true;
            }
            for target in [d.borrows, d.region, d.drop_flag].into_iter().flatten() {
                if let Some(slot) = protected.get_mut(target as usize) {
                    *slot = true;
                }
            }
        }

        loop {
            let reads = count_local_reads(body);
            let mut removed = false;
            for blk in &mut body.blocks {
                blk.stmts.retain(|st| {
                    let StmtKind::Assign(Place::Local(l), rv) = &st.kind else {
                        return true;
                    };
                    if protected.get(*l as usize).copied().unwrap_or(true)
                        || reads.get(*l as usize).copied() != Some(0)
                    {
                        return true;
                    }
                    let removable = is_global_load(rv)
                        || matches!(
                            rv,
                            RValue::Use(
                                Operand::Copy(Place::Local(src))
                                    | Operand::Move(Place::Local(src))
                            ) if global_load_locals.contains(src)
                        );
                    if removable {
                        global_load_locals.insert(*l);
                        removed = true;
                        return false;
                    }
                    true
                });
            }
            if !removed {
                break;
            }
        }
    }
}

struct VtGetRawPlan {
    unbox_spec: (usize, bool, bool),
    unbox_sites: Vec<(LocalId, MirPos, Operand)>,
    ret_map: Vec<(usize, LocalId)>,
    dead_locals: HashSet<LocalId>,
}

fn plan_vt_get_raw(
    body: &Body,
    fn_unboxers: &HashMap<String, (usize, bool, bool)>,
) -> Option<VtGetRawPlan> {
    use crate::ty::{Repr, Ty};

    let bare = body.name.trim_start_matches('@');
    if !bare.starts_with("vt.get.") || bare.ends_with(".raw") {
        return None;
    }
    if body.params.is_empty()
        || body.env_shape.is_some()
        || body.is_async
        || body.is_generator
        || body.is_entry
        || body.is_worker
        || body.is_teardown
        || body.returns_bits
        || body.coroutine.is_some()
        || body.blocks.iter().any(|b| b.catches)
    {
        return None;
    }
    if body.ret.1 != Repr::F64 || !matches!(body.ret.0, Ty::Fn(_)) {
        return None;
    }

    let (def_count, is_param, _) = compute_effective_defs(body);
    let reads = count_local_reads(body);
    let is_unk_arg = |op: &Operand| -> bool {
        match op {
            Operand::Const(Const::Undef) => true,
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                body.locals.get(*l as usize).is_some_and(|d| {
                    d.ty == Ty::Unknown && body.repr_of(*l) == Repr::F64 && !d.cell && !d.boxed
                })
            }
            _ => false,
        }
    };

    type UnboxDef = (MirPos, (usize, bool, bool), Operand);
    let mut copy_defs: HashMap<LocalId, (MirPos, LocalId)> = HashMap::default();
    let mut unbox_defs: HashMap<LocalId, UnboxDef> = HashMap::default();
    for (bb_idx, blk) in body.blocks.iter().enumerate() {
        let bb = bb_idx as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else {
                continue;
            };
            if is_param[*l as usize]
                || def_count[*l as usize] != 1
                || body.locals[*l as usize].cell
                || body.locals[*l as usize].boxed
                || body.locals[*l as usize].borrows.is_some()
            {
                continue;
            }
            let pos = MirPos { bb, stmt: si };
            match rv {
                RValue::Use(
                    Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                )
                | RValue::Load(Place::Local(src)) => {
                    copy_defs.insert(*l, (pos, *src));
                }
                RValue::Call { func: Callee::Static(name), args } if args.len() == 1 => {
                    if let Some(&spec) = fn_unboxers.get(name.trim_start_matches('@'))
                        && is_unk_arg(&args[0])
                    {
                        unbox_defs.insert(*l, (pos, spec, args[0].clone()));
                    }
                }
                _ => {}
            }
        }
        if let Term::Call {
            func: Callee::Static(name),
            args,
            dest: Some(Place::Local(l)),
            ..
        } = &blk.term
            && args.len() == 1
            && !is_param[*l as usize]
            && def_count[*l as usize] == 1
            && !body.locals[*l as usize].cell
            && !body.locals[*l as usize].boxed
            && body.locals[*l as usize].borrows.is_none()
            && let Some(&spec) = fn_unboxers.get(name.trim_start_matches('@'))
            && is_unk_arg(&args[0])
        {
            unbox_defs.insert(*l, (MirPos { bb, stmt: usize::MAX }, spec, args[0].clone()));
        }
    }
    if unbox_defs.is_empty() {
        return None;
    }

    let mut expected_spec: Option<(usize, bool, bool)> = None;
    let mut unbox_sites_map: HashMap<LocalId, (MirPos, Operand)> = HashMap::default();
    let mut ret_map: Vec<(usize, LocalId)> = Vec::new();
    let mut dead_locals: HashSet<LocalId> = HashSet::default();

    for bb in body.rpo() {
        let bb_idx = bb as usize;
        let Term::Return(ret_op) = &body.blocks[bb_idx].term else {
            continue;
        };
        let Some(Operand::Copy(Place::Local(ret_l)) | Operand::Move(Place::Local(ret_l))) = ret_op
        else {
            return None;
        };
        let ret_pos = MirPos { bb, stmt: usize::MAX };
        let mut chain: Vec<(LocalId, MirPos)> = Vec::new();
        let mut cur = *ret_l;
        let mut seen: HashSet<LocalId> = HashSet::default();
        for _ in 0..16 {
            if !seen.insert(cur) {
                return None;
            }
            if unbox_defs.contains_key(&cur) {
                break;
            }
            let &(c_pos, src) = copy_defs.get(&cur)?;
            chain.push((cur, c_pos));
            cur = src;
        }
        let (w_pos, spec, input) = unbox_defs.get(&cur)?;
        match expected_spec {
            None => expected_spec = Some(*spec),
            Some(prev) if prev != *spec => return None,
            Some(_) => {}
        }
        let w_pos = *w_pos;
        let mut prev = w_pos;
        for &(cl, c_pos) in chain.iter().rev() {
            if reads.get(cl as usize).copied() != Some(1)
                || !cfg_dominates(body, prev, c_pos)
                || clobbers_between(body, c_pos, ret_pos, c_pos, w_pos)
            {
                return None;
            }
            prev = c_pos;
        }
        if reads.get(cur as usize).copied() != Some(1) || !cfg_dominates(body, prev, ret_pos) {
            return None;
        }
        dead_locals.insert(cur);
        for (cl, _) in chain {
            dead_locals.insert(cl);
        }
        unbox_sites_map.entry(cur).or_insert_with(|| (w_pos, input.clone()));
        ret_map.push((bb_idx, cur));
    }

    let unbox_spec = expected_spec?;
    if ret_map.is_empty() {
        return None;
    }
    for d in &body.locals {
        if d.borrows.is_some_and(|b| dead_locals.contains(&b))
            || d.region.is_some_and(|r| dead_locals.contains(&r))
            || d.drop_flag.is_some_and(|f| dead_locals.contains(&f))
        {
            return None;
        }
    }

    let mut unbox_sites: Vec<(LocalId, MirPos, Operand)> = unbox_sites_map
        .into_iter()
        .map(|(l, (pos, input))| (l, pos, input))
        .collect();
    unbox_sites.sort_by_key(|(l, _, _)| *l);
    Some(VtGetRawPlan { unbox_spec, unbox_sites, ret_map, dead_locals })
}

fn apply_vt_get_raw(src: &Body, plan: VtGetRawPlan, raw_name: String) -> Body {
    use crate::ty::{Repr, Ty};

    let mut out = src.clone();
    out.name = raw_name;
    out.ret = (Ty::Unknown, Repr::F64);

    let mut fn_to_raw: HashMap<LocalId, LocalId> = HashMap::default();
    for (fn_l, w_pos, input) in plan.unbox_sites {
        let raw_tmp = out.new_temp(Ty::Unknown, Repr::F64);
        fn_to_raw.insert(fn_l, raw_tmp);
        let copied = match input {
            Operand::Move(Place::Local(l)) => Operand::Copy(Place::Local(l)),
            other => other,
        };
        if w_pos.stmt == usize::MAX {
            let blk = &mut out.blocks[w_pos.bb as usize];
            let span = blk.span;
            if let Term::Call { ret, .. } = blk.term {
                blk.stmts.push(Stmt::new(
                    StmtKind::Assign(Place::Local(raw_tmp), RValue::Use(copied)),
                    span,
                ));
                blk.term = Term::Goto(ret);
            }
        } else {
            out.blocks[w_pos.bb as usize].stmts[w_pos.stmt].kind =
                StmtKind::Assign(Place::Local(raw_tmp), RValue::Use(copied));
        }
    }
    for (ret_bb, fn_l) in plan.ret_map {
        if let Some(&raw_tmp) = fn_to_raw.get(&fn_l) {
            out.blocks[ret_bb].term = Term::Return(Some(Operand::Copy(Place::Local(raw_tmp))));
        }
    }
    loop {
        let reads = count_local_reads(&out);
        let mut removed = false;
        for blk in &mut out.blocks {
            blk.stmts.retain(|st| {
                if let StmtKind::Assign(
                    Place::Local(l),
                    RValue::Use(_) | RValue::Load(Place::Local(_)),
                ) = &st.kind
                    && plan.dead_locals.contains(l)
                    && reads.get(*l as usize).copied() == Some(0)
                {
                    removed = true;
                    return false;
                }
                true
            });
        }
        if !removed {
            break;
        }
    }
    out
}

struct UnknownSumNoFnPlan {
    fn_tag: u8,
    fn_ty: crate::ty::Ty,
    unbox_spec: (usize, bool, bool),
    unbox_sites: Vec<(MirPos, LocalId)>,
    sum_new_sites: Vec<(usize, usize)>,
    dead_locals: HashSet<LocalId>,
}

fn plan_unknown_sum_nofn(
    src: &Body,
    a: &Analysis,
    fn_unboxers: &HashMap<String, (usize, bool, bool)>,
) -> Option<UnknownSumNoFnPlan> {
    use crate::ty::{Repr, SumSlot, Ty};

    let bare = src.name.trim_start_matches('@');
    if !bare.starts_with("ts.unknown.sum.") || bare.ends_with(".tag") || bare.contains(".nofn.") {
        return None;
    }
    if src.params.len() != 1
        || src.self_class.is_some()
        || src.env_shape.is_some()
        || src.is_async
        || src.is_generator
        || src.is_entry
        || src.is_worker
        || src.is_teardown
        || src.returns_bits
        || src.coroutine.is_some()
        || src.blocks.iter().any(|b| b.catches)
    {
        return None;
    }
    let p0 = src.params[0];
    if !src.locals.get(p0 as usize).is_some_and(|d| {
        d.ty == Ty::Unknown && src.repr_of(p0) == Repr::F64 && !d.cell && !d.boxed
    }) {
        return None;
    }
    if !matches!(src.ret.0.inner(), Ty::Sum(_)) || src.ret.0.ll_ret_repr(src.ret.1) != "ptr" {
        return None;
    }

    let (def_count, is_param, _) = compute_effective_defs(src);
    let reads = count_local_reads(src);

    type UnboxMapEntry = (MirPos, (usize, bool, bool), Operand);
    let mut copy_defs: HashMap<LocalId, LocalId> = HashMap::default();
    let mut unbox_map: HashMap<LocalId, UnboxMapEntry> = HashMap::default();
    for (bb_idx, blk) in src.blocks.iter().enumerate() {
        let bb = bb_idx as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            match &st.kind {
                StmtKind::Assign(
                    Place::Local(l),
                    RValue::Use(
                        Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)),
                    )
                    | RValue::Load(Place::Local(s)),
                ) if !is_param[*l as usize]
                    && def_count[*l as usize] == 1
                    && !src.locals[*l as usize].cell
                    && !src.locals[*l as usize].boxed
                    && src.locals[*l as usize].borrows.is_none() =>
                {
                    copy_defs.insert(*l, *s);
                }
                StmtKind::Assign(
                    Place::Local(l),
                    RValue::Call { func: Callee::Static(name), args },
                ) if name.trim_start_matches('@').starts_with("ts.unbox.fn.") => {
                    if args.len() != 1
                        || is_param[*l as usize]
                        || def_count[*l as usize] != 1
                        || src.locals[*l as usize].cell
                        || src.locals[*l as usize].boxed
                        || src.locals[*l as usize].borrows.is_some()
                        || reads.get(*l as usize).copied() != Some(1)
                    {
                        return None;
                    }
                    let &spec = fn_unboxers.get(name.trim_start_matches('@'))?;
                    unbox_map.insert(*l, (MirPos { bb, stmt: si }, spec, args[0].clone()));
                }
                StmtKind::Eval(RValue::Call { func: Callee::Static(name), .. })
                | StmtKind::Assign(_, RValue::Call { func: Callee::Static(name), .. })
                    if name.trim_start_matches('@').starts_with("ts.unbox.fn.") =>
                {
                    return None;
                }
                _ => {}
            }
        }
        if let Term::Call { func: Callee::Static(name), args, dest, .. } = &blk.term
            && name.trim_start_matches('@').starts_with("ts.unbox.fn.")
        {
            let Some(Place::Local(l)) = dest else {
                return None;
            };
            if args.len() != 1
                || is_param[*l as usize]
                || def_count[*l as usize] != 1
                || src.locals[*l as usize].cell
                || src.locals[*l as usize].boxed
                || src.locals[*l as usize].borrows.is_some()
                || reads.get(*l as usize).copied() != Some(1)
            {
                return None;
            }
            let &spec = fn_unboxers.get(name.trim_start_matches('@'))?;
            unbox_map.insert(*l, (MirPos { bb, stmt: usize::MAX }, spec, args[0].clone()));
        }
    }
    if unbox_map.is_empty() {
        return None;
    }

    let traces_to_p0 = |op: &Operand| -> bool {
        let (Operand::Copy(Place::Local(start)) | Operand::Move(Place::Local(start))) = op else {
            return false;
        };
        let mut cur = *start;
        let mut seen: HashSet<LocalId> = HashSet::default();
        for _ in 0..16 {
            if cur == p0 {
                return true;
            }
            if !seen.insert(cur) {
                return false;
            }
            let Some(&next) = copy_defs.get(&cur) else {
                return false;
            };
            cur = next;
        }
        cur == p0
    };
    if !unbox_map.values().all(|(_, _, arg)| traces_to_p0(arg)) {
        return None;
    }

    let mut fn_tag_opt: Option<u8> = None;
    let mut fn_ty_opt: Option<Ty> = None;
    let mut unbox_spec_opt: Option<(usize, bool, bool)> = None;
    let mut consumed_unboxes: HashSet<LocalId> = HashSet::default();
    let mut sum_new_sites: Vec<(usize, usize)> = Vec::new();
    let mut other_tags: HashSet<u8> = HashSet::default();
    let mut dead_locals: HashSet<LocalId> = HashSet::default();

    for (bb_idx, blk) in src.blocks.iter().enumerate() {
        for (si, st) in blk.stmts.iter().enumerate() {
            let StmtKind::Assign(
                _,
                RValue::SumNew { tag, slot, value, desc, .. },
            ) = &st.kind
            else {
                continue;
            };
            let mut matched_unbox: Option<(LocalId, Vec<LocalId>)> = None;
            if let Operand::Copy(Place::Local(start)) | Operand::Move(Place::Local(start)) = value {
                let mut cur = *start;
                let mut chain = Vec::new();
                let mut seen: HashSet<LocalId> = HashSet::default();
                for _ in 0..16 {
                    if !seen.insert(cur) {
                        break;
                    }
                    if unbox_map.contains_key(&cur) {
                        matched_unbox = Some((cur, chain));
                        break;
                    }
                    let Some(&next) = copy_defs.get(&cur) else {
                        break;
                    };
                    if reads.get(cur as usize).copied() != Some(1) {
                        break;
                    }
                    chain.push(cur);
                    cur = next;
                }
            }
            if let Some((fn_l, chain)) = matched_unbox {
                if *slot != SumSlot::Ptr || desc.is_some() {
                    return None;
                }
                let (_, spec, _) = unbox_map.get(&fn_l)?;
                let fn_ty = src.locals.get(fn_l as usize)?.ty.clone();
                if !matches!(fn_ty, Ty::Fn(_)) {
                    return None;
                }
                match fn_tag_opt {
                    None => fn_tag_opt = Some(*tag),
                    Some(prev) if prev != *tag => return None,
                    Some(_) => {}
                }
                match &fn_ty_opt {
                    None => fn_ty_opt = Some(fn_ty),
                    Some(prev) if *prev != fn_ty => return None,
                    Some(_) => {}
                }
                match unbox_spec_opt {
                    None => unbox_spec_opt = Some(*spec),
                    Some(prev) if prev != *spec => return None,
                    Some(_) => {}
                }
                consumed_unboxes.insert(fn_l);
                dead_locals.insert(fn_l);
                dead_locals.extend(chain);
                sum_new_sites.push((bb_idx, si));
            } else {
                other_tags.insert(*tag);
            }
        }
    }

    let fn_tag = fn_tag_opt?;
    let fn_ty = fn_ty_opt?;
    let unbox_spec = unbox_spec_opt?;
    if sum_new_sites.is_empty()
        || consumed_unboxes.len() != unbox_map.len()
        || other_tags.contains(&fn_tag)
        || (src.ret.0.is_opt() && fn_tag == 0)
        || a.slot_of(src.ret.0.inner(), &fn_ty) != Some((SumSlot::Ptr, fn_tag))
    {
        return None;
    }
    for d in &src.locals {
        if d.borrows.is_some_and(|b| dead_locals.contains(&b))
            || d.region.is_some_and(|r| dead_locals.contains(&r))
            || d.drop_flag.is_some_and(|f| dead_locals.contains(&f))
        {
            return None;
        }
    }

    let mut unbox_sites: Vec<(MirPos, LocalId)> =
        unbox_map.into_iter().map(|(l, (pos, _, _))| (pos, l)).collect();
    unbox_sites.sort_by_key(|(_, l)| *l);
    Some(UnknownSumNoFnPlan { fn_tag, fn_ty, unbox_spec, unbox_sites, sum_new_sites, dead_locals })
}

fn apply_unknown_sum_nofn(src: &Body, plan: UnknownSumNoFnPlan, nofn_name: String) -> Body {
    let mut out = src.clone();
    out.name = nofn_name;
    for (bb_idx, si) in plan.sum_new_sites {
        if let StmtKind::Assign(_, RValue::SumNew { value, .. }) =
            &mut out.blocks[bb_idx].stmts[si].kind
        {
            *value = Operand::Const(Const::Undef);
        }
    }
    for (w_pos, fn_l) in plan.unbox_sites {
        if w_pos.stmt == usize::MAX {
            let blk = &mut out.blocks[w_pos.bb as usize];
            if let Term::Call { ret, .. } = blk.term {
                blk.term = Term::Goto(ret);
            }
        } else {
            out.blocks[w_pos.bb as usize].stmts[w_pos.stmt].kind =
                StmtKind::Assign(Place::Local(fn_l), RValue::Use(Operand::Const(Const::Undef)));
        }
    }
    loop {
        let reads = count_local_reads(&out);
        let mut removed = false;
        for blk in &mut out.blocks {
            blk.stmts.retain(|st| {
                if let StmtKind::Assign(
                    Place::Local(l),
                    RValue::Use(_) | RValue::Load(Place::Local(_)),
                ) = &st.kind
                    && plan.dead_locals.contains(l)
                    && reads.get(*l as usize).copied() == Some(0)
                {
                    removed = true;
                    return false;
                }
                true
            });
        }
        if !removed {
            break;
        }
    }
    out
}

/// Rewrite single-use `f = ts.unbox.fn.X(u); Callee::Closure(f)(args..., argc)`
/// pairs (directly, through `SumNew -> SumGet`, through `vt.get.*` forwarding
/// helpers, or through `ts.unknown.sum.*` helpers) into direct
/// `ts.unknown.fn_call.<n_pos>.<js>(u, this_val, args...)` calls when a
/// matching `ts.unknown.fn_call.<n_pos>.<js>` helper already exists, every
/// argument can be widened cleanly to `Ty::Unknown`, and the return type is
/// `Ty::Unknown` or `Ty::Void`, avoiding the heap adapter allocation inside
/// `ts.unbox.fn.X`.
fn elide_unbox_fn_calls(
    bodies: &mut Vec<Body>,
    a: &Analysis,
    witnesses: &std::collections::BTreeMap<String, WitnessTable>,
) {
    use crate::ty::{Repr, SumSlot, Ty};

    let existing_names: HashSet<String> =
        bodies.iter().map(|b| b.name.trim_start_matches('@').to_string()).collect();
    let mut fn_call_helpers: HashMap<usize, (String, bool)> = HashMap::default();
    for body in bodies.iter() {
        let bare = body.name.trim_start_matches('@');
        let Some(rest) = bare.strip_prefix("ts.unknown.fn_call.") else {
            continue;
        };
        let Some((n_str, js_str)) = rest.rsplit_once('.') else {
            continue;
        };
        let is_js0 = match js_str {
            "0" => true,
            "1" => false,
            _ => continue,
        };
        let Ok(n_pos) = n_str.parse::<usize>() else {
            continue;
        };
        if body.params.len() != 2 + n_pos
            || body.ret != (Ty::Unknown, Repr::F64)
            || body.argc.is_some()
            || body.env_shape.is_some()
        {
            continue;
        }
        if !body.params.iter().all(|&p| {
            body.locals.get(p as usize).is_some_and(|d| {
                d.ty == Ty::Unknown && body.repr_of(p) == Repr::F64 && !d.cell && !d.boxed
            })
        }) {
            continue;
        }
        let replace = match fn_call_helpers.get(&n_pos) {
            None => true,
            Some((_, prev_is_js0)) => is_js0 && !*prev_is_js0,
        };
        if replace {
            fn_call_helpers.insert(n_pos, (body.name.clone(), is_js0));
        }
    }
    if fn_call_helpers.is_empty() {
        return;
    }

    let mut view_table_seen: HashSet<u32> = HashSet::default();
    let mut view_missing_value: HashSet<u32> = HashSet::default();
    for table in witnesses.values() {
        if let Some(v) = table.view {
            view_table_seen.insert(v);
            if table.value.is_none() {
                view_missing_value.insert(v);
            }
        }
    }
    let erased_views: HashSet<u32> = view_table_seen
        .into_iter()
        .filter(|v| !view_missing_value.contains(v))
        .collect();

    let null_slot = a.slot_of(&Ty::Unknown, &Ty::Null);
    let bool_slot = a.slot_of(&Ty::Unknown, &Ty::Bool);
    let num_slot = a.slot_of(&Ty::Unknown, &Ty::Num);
    let str_slot = a.slot_of(&Ty::Unknown, &Ty::Str);
    let desc_slot = a.slot_of(&Ty::Unknown, &Ty::Described);

    let can_widen_ty = |ty: &Ty| -> bool {
        match ty {
            Ty::Unknown | Ty::Any | Ty::Undef => true,
            Ty::Null => null_slot.is_some(),
            Ty::Num | Ty::NumSet(_) => num_slot.is_some(),
            Ty::Bool | Ty::BoolLit(_) => bool_slot.is_some(),
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => str_slot.is_some(),
            Ty::Array(e) if **e == Ty::Unknown => a.slot_of(&Ty::Unknown, ty).is_some(),
            Ty::Dict(e) if **e == Ty::Unknown => a.slot_of(&Ty::Unknown, ty).is_some(),
            Ty::Class(_) | Ty::Shape(_) | Ty::Fn(_) | Ty::Tuple(_) => {
                desc_slot.is_some() && a.described.contains(ty)
            }
            Ty::Iface(v) => erased_views.contains(v),
            _ => false,
        }
    };

    let mut fn_unboxers: HashMap<String, (usize, bool, bool)> = HashMap::default();
    for body in bodies.iter() {
        let bare = body.name.trim_start_matches('@');
        if !bare.starts_with("ts.unbox.fn.") || body.params.len() != 1 {
            continue;
        }
        let p0 = body.params[0];
        if !body.locals.get(p0 as usize).is_some_and(|d| {
            d.ty == Ty::Unknown && body.repr_of(p0) == Repr::F64 && !d.cell && !d.boxed
        }) {
            continue;
        }
        if body.ret.1 != Repr::F64 {
            continue;
        }
        let Ty::Fn(sig) = &body.ret.0 else {
            continue;
        };
        if sig.construct
            || sig.rest
            || sig.any
            || !matches!(sig.ret, Ty::Unknown | Ty::Void)
            || !sig.params.iter().all(can_widen_ty)
            || !sig.this_param.as_deref().is_none_or(can_widen_ty)
        {
            continue;
        }
        let n_pos = sig.params.len();
        if fn_call_helpers.contains_key(&n_pos) {
            fn_unboxers.insert(
                bare.to_string(),
                (n_pos, sig.this_param.is_some(), sig.ret == Ty::Void),
            );
        }
    }
    if fn_unboxers.is_empty() {
        return;
    }

    // Plan `.raw` companions for `vt.get.*` helpers whose return value comes
    // solely from a `ts.unbox.fn.K` call, and index monomorphic plain-only
    // `(view, slot)` bound dispatch entries pointing at them.
    let mut vt_get_plans: HashMap<String, (usize, VtGetRawPlan)> = HashMap::default();
    let mut vt_get_sigs: HashMap<String, BoundEntrySig> = HashMap::default();
    for (idx, body) in bodies.iter().enumerate() {
        let bare = body.name.trim_start_matches('@');
        if !bare.starts_with("vt.get.") || bare.ends_with(".raw") {
            continue;
        }
        let raw_name = format!("{bare}.raw");
        if existing_names.contains(&raw_name) {
            continue;
        }
        if let Some(plan) = plan_vt_get_raw(body, &fn_unboxers)
            && let Some(sig) = bound_entry_sig_of_body(body)
        {
            vt_get_sigs.insert(bare.to_string(), sig);
            vt_get_plans.insert(bare.to_string(), (idx, plan));
        }
    }

    let mut mono_bound_fn_getters: HashMap<(u32, u32), String> = HashMap::default();
    if !vt_get_plans.is_empty() && !witnesses.is_empty() {
        let aliased_views = a.aliased_views.read().unwrap().clone();
        let mut by_view: HashMap<u32, Vec<&WitnessTable>> = HashMap::default();
        for table in witnesses.values() {
            if let Some(view) = table.view
                && !aliased_views.contains(&view)
            {
                by_view.entry(view).or_default().push(table);
            }
        }
        for (view, tables) in by_view {
            if tables.is_empty()
                || !tables.iter().all(|t| matches!(t.receiver, Ty::Class(_) | Ty::Shape(_)))
            {
                continue;
            }
            let max_slots = tables
                .iter()
                .map(|t| t.entries.len() + t.properties.len())
                .max()
                .unwrap_or(0);
            for slot in 0..max_slots as u32 {
                let mut unique: Option<&str> = None;
                let mut ok = true;
                for t in &tables {
                    match lookup_witness_slot(t, slot) {
                        SlotLookup::Entry(sym) => {
                            let bare = sym.trim_start_matches('@');
                            match unique {
                                None => unique = Some(bare),
                                Some(prev) if prev != bare => {
                                    ok = false;
                                    break;
                                }
                                Some(_) => {}
                            }
                        }
                        SlotLookup::Null | SlotLookup::OutOfBounds => {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok
                    && let Some(bare) = unique
                    && vt_get_plans.contains_key(bare)
                {
                    mono_bound_fn_getters.insert((view, slot), bare.to_string());
                }
            }
        }
    }

    // Plan `.nofn.<tag>` companions for `ts.unknown.sum.*` helpers whose `Fn`
    // arm calls `ts.unbox.fn.K(p0)` and wraps the result in `SumNew(Ptr)`.
    let mut sum_nofn_plans: HashMap<String, (usize, UnknownSumNoFnPlan)> = HashMap::default();
    for (idx, body) in bodies.iter().enumerate() {
        let bare = body.name.trim_start_matches('@');
        if !bare.starts_with("ts.unknown.sum.") || bare.ends_with(".tag") || bare.contains(".nofn.")
        {
            continue;
        }
        if let Some(plan) = plan_unknown_sum_nofn(body, a, &fn_unboxers) {
            let nofn_name = format!("{bare}.nofn.{}", plan.fn_tag);
            if !existing_names.contains(&nofn_name) {
                sum_nofn_plans.insert(bare.to_string(), (idx, plan));
            }
        }
    }

    enum WidenPlan {
        Direct(Operand),
        IntNumToSum { src: LocalId, tag: u8, slot: SumSlot },
        ViaRValue(RValue),
    }

    let is_unknown_arg = |body: &Body, op: &Operand| -> bool {
        match op {
            Operand::Const(Const::Undef) => true,
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                body.locals.get(*l as usize).is_some_and(|d| {
                    d.ty == Ty::Unknown && body.repr_of(*l) == Repr::F64 && !d.cell && !d.boxed
                })
            }
            _ => false,
        }
    };
    let as_copy = |op: &Operand| -> Operand {
        match op {
            Operand::Move(Place::Local(l)) => Operand::Copy(Place::Local(*l)),
            other => other.clone(),
        }
    };
    let widen_operand_to_unknown = |body: &Body, op: &Operand| -> Option<WidenPlan> {
        match op {
            Operand::Const(c) => match c {
                Const::Undef => Some(WidenPlan::Direct(Operand::Const(Const::Undef))),
                Const::Null => {
                    let (slot, tag) = null_slot?;
                    Some(WidenPlan::ViaRValue(RValue::SumNew {
                        tag,
                        slot,
                        value: Operand::Const(Const::Null),
                        desc: None,
                        on_stack: false,
                    }))
                }
                Const::Bool(b) => {
                    let (slot, tag) = bool_slot?;
                    Some(WidenPlan::ViaRValue(RValue::SumNew {
                        tag,
                        slot,
                        value: Operand::Const(Const::Bool(*b)),
                        desc: None,
                        on_stack: false,
                    }))
                }
                Const::F64(bits) => {
                    let (slot, tag) = num_slot?;
                    Some(WidenPlan::ViaRValue(RValue::SumNew {
                        tag,
                        slot,
                        value: Operand::Const(Const::F64(*bits)),
                        desc: None,
                        on_stack: false,
                    }))
                }
                Const::Int(n) => {
                    let (slot, tag) = num_slot?;
                    Some(WidenPlan::ViaRValue(RValue::SumNew {
                        tag,
                        slot,
                        value: Operand::Const(Const::F64((*n as f64).to_bits())),
                        desc: None,
                        on_stack: false,
                    }))
                }
                Const::Str(s) => {
                    let (slot, tag) = str_slot?;
                    Some(WidenPlan::ViaRValue(RValue::SumNew {
                        tag,
                        slot,
                        value: Operand::Const(Const::Str(*s)),
                        desc: None,
                        on_stack: false,
                    }))
                }
                _ => None,
            },
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                let d = body.locals.get(*l as usize)?;
                if d.cell || d.boxed {
                    return None;
                }
                let repr = body.repr_of(*l);
                let copied = Operand::Copy(Place::Local(*l));
                match &d.ty {
                    Ty::Unknown if repr == Repr::F64 => Some(WidenPlan::Direct(copied)),
                    Ty::Undef => Some(WidenPlan::Direct(Operand::Const(Const::Undef))),
                    Ty::Null => {
                        let (slot, tag) = null_slot?;
                        Some(WidenPlan::ViaRValue(RValue::SumNew {
                            tag,
                            slot,
                            value: Operand::Const(Const::Null),
                            desc: None,
                            on_stack: false,
                        }))
                    }
                    Ty::Num | Ty::NumSet(_) => {
                        let (slot, tag) = num_slot?;
                        match repr {
                            Repr::F64 => Some(WidenPlan::ViaRValue(RValue::SumNew {
                                tag,
                                slot,
                                value: copied,
                                desc: None,
                                on_stack: false,
                            })),
                            Repr::Int => Some(WidenPlan::IntNumToSum { src: *l, tag, slot }),
                        }
                    }
                    Ty::Bool | Ty::BoolLit(_) if repr == Repr::Int => {
                        let (slot, tag) = bool_slot?;
                        Some(WidenPlan::ViaRValue(RValue::SumNew {
                            tag,
                            slot,
                            value: copied,
                            desc: None,
                            on_stack: false,
                        }))
                    }
                    Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                        let (slot, tag) = str_slot?;
                        Some(WidenPlan::ViaRValue(RValue::SumNew {
                            tag,
                            slot,
                            value: copied,
                            desc: None,
                            on_stack: false,
                        }))
                    }
                    Ty::Array(e) if **e == Ty::Unknown => {
                        let (slot, tag) = a.slot_of(&Ty::Unknown, &d.ty)?;
                        Some(WidenPlan::ViaRValue(RValue::SumNew {
                            tag,
                            slot,
                            value: copied,
                            desc: None,
                            on_stack: false,
                        }))
                    }
                    Ty::Dict(e) if **e == Ty::Unknown => {
                        let (slot, tag) = a.slot_of(&Ty::Unknown, &d.ty)?;
                        Some(WidenPlan::ViaRValue(RValue::SumNew {
                            tag,
                            slot,
                            value: copied,
                            desc: None,
                            on_stack: false,
                        }))
                    }
                    Ty::Class(_) | Ty::Shape(_) | Ty::Fn(_) | Ty::Tuple(_)
                        if a.described.contains(&d.ty) =>
                    {
                        let (SumSlot::Desc, tag) = desc_slot? else { return None };
                        Some(WidenPlan::ViaRValue(RValue::SumNew {
                            tag,
                            slot: SumSlot::Desc,
                            value: copied,
                            desc: Some(d.ty.clone()),
                            on_stack: false,
                        }))
                    }
                    Ty::Iface(v) if erased_views.contains(v) => Some(WidenPlan::ViaRValue(
                        RValue::Call {
                            func: Callee::Runtime("ts_iface_value"),
                            args: vec![copied],
                        },
                    )),
                    _ => None,
                }
            }
            _ => None,
        }
    };

    enum UnboxFnSource {
        Direct {
            spec: (usize, bool, bool),
            input: Operand,
        },
        VtGetStatic {
            vt_bare: String,
            raw_name: String,
            spec: (usize, bool, bool),
            call_args: Vec<Operand>,
        },
        VtGetBound {
            vt_bare: String,
            raw_name: String,
            spec: (usize, bool, bool),
            witness: Operand,
            call_args: Vec<Operand>,
        },
    }

    enum PendingDefRewrite {
        NeutralizeDirect { input: Operand },
        ReplaceWithRawGetter { vt_bare: String, raw_name: String, getter_args: Vec<Operand> },
    }

    struct PendingFnElision {
        w_l: LocalId,
        use_site: UnboxUseSite,
        w_pos: MirPos,
        helper_name: String,
        def_rewrite: PendingDefRewrite,
        arg_plans: Vec<WidenPlan>,
        needs_discard_dest: bool,
        chain_locals: Vec<LocalId>,
    }

    let mut needed_vt_get_raws: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();

    for body in bodies.iter_mut() {
        let self_bare = body.name.trim_start_matches('@');
        if self_bare.starts_with("ts.unknown.fn_call.")
            || self_bare.starts_with("ts.unbox.fn.")
            || self_bare.starts_with("vt.get.")
        {
            continue;
        }

        let mut has_unbox = false;
        let mut has_closure = false;
        for blk in &body.blocks {
            for st in &blk.stmts {
                match &st.kind {
                    StmtKind::Assign(Place::Local(_), RValue::Call { func: Callee::Static(n), args }) => {
                        let bare = n.trim_start_matches('@');
                        if (args.len() == 1 && fn_unboxers.contains_key(bare))
                            || vt_get_plans.contains_key(bare)
                        {
                            has_unbox = true;
                        }
                    }
                    StmtKind::Assign(
                        Place::Local(_),
                        RValue::Call { func: Callee::Bound { view, slot, .. }, .. },
                    ) if mono_bound_fn_getters.contains_key(&(*view, *slot)) => {
                        has_unbox = true;
                    }
                    StmtKind::Assign(_, RValue::Call { func: Callee::Closure(_), .. })
                    | StmtKind::Eval(RValue::Call { func: Callee::Closure(_), .. }) => {
                        has_closure = true;
                    }
                    _ => {}
                }
            }
            match &blk.term {
                Term::Call { func: Callee::Static(n), args, dest: Some(Place::Local(_)), .. } => {
                    let bare = n.trim_start_matches('@');
                    if (args.len() == 1 && fn_unboxers.contains_key(bare))
                        || vt_get_plans.contains_key(bare)
                    {
                        has_unbox = true;
                    }
                }
                Term::Call {
                    func: Callee::Bound { view, slot, .. },
                    dest: Some(Place::Local(_)),
                    ..
                } if mono_bound_fn_getters.contains_key(&(*view, *slot)) => {
                    has_unbox = true;
                }
                Term::Call { func: Callee::Closure(_), .. } => {
                    has_closure = true;
                }
                _ => {}
            }
        }
        if !has_unbox || !has_closure {
            continue;
        }

        let (def_count, is_param, _) = compute_effective_defs(body);

        let mut copy_defs: HashMap<LocalId, (MirPos, LocalId)> = HashMap::default();
        let mut sum_new_defs: HashMap<LocalId, (MirPos, LocalId)> = HashMap::default();
        let mut sum_get_defs: HashMap<LocalId, (MirPos, LocalId)> = HashMap::default();
        let mut unbox_fn_defs: HashMap<LocalId, (MirPos, UnboxFnSource)> = HashMap::default();
        for (bb_idx, blk) in body.blocks.iter().enumerate() {
            let bb = bb_idx as BlockId;
            for (si, st) in blk.stmts.iter().enumerate() {
                let StmtKind::Assign(Place::Local(l), rv) = &st.kind else {
                    continue;
                };
                if is_param[*l as usize]
                    || def_count[*l as usize] != 1
                    || body.locals[*l as usize].cell
                    || body.locals[*l as usize].boxed
                    || body.locals[*l as usize].borrows.is_some()
                {
                    continue;
                }
                let pos = MirPos { bb, stmt: si };
                match rv {
                    RValue::Use(
                        Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                    )
                    | RValue::Load(Place::Local(src)) => {
                        copy_defs.insert(*l, (pos, *src));
                    }
                    RValue::SumNew {
                        value: Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                        ..
                    } => {
                        sum_new_defs.insert(*l, (pos, *src));
                    }
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                        ..
                    } => {
                        sum_get_defs.insert(*l, (pos, *src));
                    }
                    RValue::Call { func: Callee::Static(name), args } => {
                        let bare = name.trim_start_matches('@');
                        if args.len() == 1
                            && let Some(&spec) = fn_unboxers.get(bare)
                        {
                            unbox_fn_defs.insert(
                                *l,
                                (pos, UnboxFnSource::Direct { spec, input: args[0].clone() }),
                            );
                        } else if let Some((_, plan)) = vt_get_plans.get(bare) {
                            let raw_name = format!("{name}.raw");
                            unbox_fn_defs.insert(
                                *l,
                                (
                                    pos,
                                    UnboxFnSource::VtGetStatic {
                                        vt_bare: bare.to_string(),
                                        raw_name,
                                        spec: plan.unbox_spec,
                                        call_args: args.clone(),
                                    },
                                ),
                            );
                        }
                    }
                    RValue::Call { func: Callee::Bound { witness, view, slot }, args } => {
                        if let Some(vt_bare) = mono_bound_fn_getters.get(&(*view, *slot))
                            && let Some((_, plan)) = vt_get_plans.get(vt_bare)
                            && let Some(sig) = vt_get_sigs.get(vt_bare)
                            && sig.params.len() == 1 + args.len()
                            && sig.params[0] == "ptr"
                            && simple_operand_ll(body, witness) == Some("ptr")
                            && args
                                .iter()
                                .zip(&sig.params[1..])
                                .all(|(arg, &want)| simple_operand_ll(body, arg) == Some(want))
                        {
                            unbox_fn_defs.insert(
                                *l,
                                (
                                    pos,
                                    UnboxFnSource::VtGetBound {
                                        vt_bare: vt_bare.clone(),
                                        raw_name: format!("{vt_bare}.raw"),
                                        spec: plan.unbox_spec,
                                        witness: witness.clone(),
                                        call_args: args.clone(),
                                    },
                                ),
                            );
                        }
                    }
                    _ => {}
                }
            }
            if let Term::Call { func, args, dest: Some(Place::Local(l)), .. } = &blk.term
                && !is_param[*l as usize]
                && def_count[*l as usize] == 1
                && !body.locals[*l as usize].cell
                && !body.locals[*l as usize].boxed
                && body.locals[*l as usize].borrows.is_none()
            {
                let pos = MirPos { bb, stmt: usize::MAX };
                match func {
                    Callee::Static(name) => {
                        let bare = name.trim_start_matches('@');
                        if args.len() == 1
                            && let Some(&spec) = fn_unboxers.get(bare)
                        {
                            unbox_fn_defs.insert(
                                *l,
                                (pos, UnboxFnSource::Direct { spec, input: args[0].clone() }),
                            );
                        } else if let Some((_, plan)) = vt_get_plans.get(bare) {
                            let raw_name = format!("{name}.raw");
                            unbox_fn_defs.insert(
                                *l,
                                (
                                    pos,
                                    UnboxFnSource::VtGetStatic {
                                        vt_bare: bare.to_string(),
                                        raw_name,
                                        spec: plan.unbox_spec,
                                        call_args: args.clone(),
                                    },
                                ),
                            );
                        }
                    }
                    Callee::Bound { witness, view, slot } => {
                        if let Some(vt_bare) = mono_bound_fn_getters.get(&(*view, *slot))
                            && let Some((_, plan)) = vt_get_plans.get(vt_bare)
                            && let Some(sig) = vt_get_sigs.get(vt_bare)
                            && sig.params.len() == 1 + args.len()
                            && sig.params[0] == "ptr"
                            && simple_operand_ll(body, witness) == Some("ptr")
                            && args
                                .iter()
                                .zip(&sig.params[1..])
                                .all(|(arg, &want)| simple_operand_ll(body, arg) == Some(want))
                        {
                            unbox_fn_defs.insert(
                                *l,
                                (
                                    pos,
                                    UnboxFnSource::VtGetBound {
                                        vt_bare: vt_bare.clone(),
                                        raw_name: format!("{vt_bare}.raw"),
                                        spec: plan.unbox_spec,
                                        witness: witness.clone(),
                                        call_args: args.clone(),
                                    },
                                ),
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
        if unbox_fn_defs.is_empty() {
            continue;
        }

        let reads = count_local_reads(body);
        let preds = body.predecessors();
        let mut claimed: HashSet<LocalId> = HashSet::default();
        let mut pending: Vec<PendingFnElision> = Vec::new();

        let try_resolve = |callee: &Operand,
                           args: &[Operand],
                           dest: Option<&Place>,
                           use_site: UnboxUseSite,
                           use_pos: MirPos,
                           claimed: &HashSet<LocalId>|
         -> Option<(LocalId, PendingFnElision)> {
            let arg_l = match callee {
                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
                _ => return None,
            };
            let mut chain: Vec<(LocalId, MirPos)> = Vec::new();
            let mut cur = arg_l;
            let mut seen: HashSet<LocalId> = HashSet::default();
            for _ in 0..16 {
                if !seen.insert(cur) {
                    return None;
                }
                if unbox_fn_defs.contains_key(&cur) {
                    break;
                }
                if let Some(&(c_pos, src)) = copy_defs.get(&cur) {
                    chain.push((cur, c_pos));
                    cur = src;
                } else if let Some(&(sg_pos, sum_l)) = sum_get_defs.get(&cur)
                    && let Some(&(sn_pos, src)) = sum_new_defs.get(&sum_l)
                {
                    if !seen.insert(sum_l) {
                        return None;
                    }
                    chain.push((cur, sg_pos));
                    chain.push((sum_l, sn_pos));
                    cur = src;
                } else {
                    return None;
                }
            }
            let (w_pos, src_info) = unbox_fn_defs.get(&cur)?;
            if claimed.contains(&cur) {
                return None;
            }
            let (n_pos, has_this, ret_is_void) = match src_info {
                UnboxFnSource::Direct { spec, .. }
                | UnboxFnSource::VtGetStatic { spec, .. }
                | UnboxFnSource::VtGetBound { spec, .. } => *spec,
            };
            let (helper_name, _) = fn_call_helpers.get(&n_pos)?;

            let expected_args = usize::from(has_this) + n_pos + 1;
            if args.len() != expected_args {
                return None;
            }
            let Some(Operand::Const(Const::Int(argc))) = args.last() else {
                return None;
            };
            if *argc != n_pos as i64 {
                return None;
            }
            let needs_discard_dest = match dest {
                None => true,
                Some(Place::Local(dl)) if !ret_is_void => {
                    if !body.locals.get(*dl as usize).is_some_and(|decl| {
                        decl.ty == Ty::Unknown
                            && body.repr_of(*dl) == Repr::F64
                            && !decl.cell
                            && !decl.boxed
                    }) {
                        return None;
                    }
                    false
                }
                Some(_) => return None,
            };

            let mut chain_set: HashSet<LocalId> = HashSet::default();
            chain_set.insert(cur);
            for &(cl, _) in &chain {
                chain_set.insert(cl);
            }
            if args.iter().any(|a| operand_reads_any(a, &chain_set)) {
                return None;
            }

            let (input_local, def_rewrite) = match src_info {
                UnboxFnSource::Direct { input, .. } => {
                    if !is_unknown_arg(body, input) {
                        return None;
                    }
                    let il = match input {
                        Operand::Const(_) => None,
                        Operand::Copy(Place::Local(ul)) | Operand::Move(Place::Local(ul)) => {
                            if chain_set.contains(ul) {
                                return None;
                            }
                            Some(*ul)
                        }
                        _ => return None,
                    };
                    (il, PendingDefRewrite::NeutralizeDirect { input: as_copy(input) })
                }
                UnboxFnSource::VtGetStatic { vt_bare, raw_name, call_args, .. } => (
                    None,
                    PendingDefRewrite::ReplaceWithRawGetter {
                        vt_bare: vt_bare.clone(),
                        raw_name: raw_name.clone(),
                        getter_args: call_args.clone(),
                    },
                ),
                UnboxFnSource::VtGetBound { vt_bare, raw_name, witness, call_args, .. } => {
                    let mut getter_args = Vec::with_capacity(1 + call_args.len());
                    getter_args.push(witness.clone());
                    getter_args.extend(call_args.iter().cloned());
                    (
                        None,
                        PendingDefRewrite::ReplaceWithRawGetter {
                            vt_bare: vt_bare.clone(),
                            raw_name: raw_name.clone(),
                            getter_args,
                        },
                    )
                }
            };

            let undef = Operand::Const(Const::Undef);
            let (this_arg, pos_args) = if has_this {
                (&args[0], &args[1..1 + n_pos])
            } else {
                (&undef, &args[..n_pos])
            };
            let mut arg_plans = Vec::with_capacity(1 + n_pos);
            arg_plans.push(widen_operand_to_unknown(body, this_arg)?);
            for a_op in pos_args {
                arg_plans.push(widen_operand_to_unknown(body, a_op)?);
            }

            let w_pos = *w_pos;
            let mut prev = w_pos;
            for &(_, c_pos) in chain.iter().rev() {
                if !cfg_dominates(body, prev, c_pos)
                    || clobbers_between(body, c_pos, use_pos, c_pos, w_pos)
                {
                    return None;
                }
                prev = c_pos;
            }
            if !cfg_dominates(body, prev, use_pos) {
                return None;
            }

            let path = verify_unbox_to_bound_path(
                body,
                &preds,
                w_pos,
                use_pos,
                &chain_set,
                input_local,
            )?;
            if !path.req_recv_stmts.is_empty() || !path.req_recv_terms.is_empty() {
                return None;
            }
            for &l in &chain_set {
                if reads.get(l as usize).copied() != Some(1) {
                    return None;
                }
            }

            let chain_locals: Vec<LocalId> = chain.into_iter().map(|(cl, _)| cl).collect();
            Some((
                cur,
                PendingFnElision {
                    w_l: cur,
                    use_site,
                    w_pos,
                    helper_name: helper_name.clone(),
                    def_rewrite,
                    arg_plans,
                    needs_discard_dest,
                    chain_locals,
                },
            ))
        };

        for (bb_idx, blk) in body.blocks.iter().enumerate() {
            let bb = bb_idx as BlockId;
            for (si, st) in blk.stmts.iter().enumerate() {
                let use_pos = MirPos { bb, stmt: si };
                let found = match &st.kind {
                    StmtKind::Assign(
                        dest,
                        RValue::Call { func: Callee::Closure(callee), args },
                    ) => try_resolve(
                        callee,
                        args,
                        Some(dest),
                        UnboxUseSite::Assign(bb_idx, si),
                        use_pos,
                        &claimed,
                    ),
                    StmtKind::Eval(RValue::Call { func: Callee::Closure(callee), args }) => {
                        try_resolve(
                            callee,
                            args,
                            None,
                            UnboxUseSite::Eval(bb_idx, si),
                            use_pos,
                            &claimed,
                        )
                    }
                    _ => None,
                };
                if let Some((w_l, item)) = found {
                    claimed.insert(w_l);
                    pending.push(item);
                }
            }
            if let Term::Call { func: Callee::Closure(callee), args, dest, .. } = &blk.term
                && let Some((w_l, item)) = try_resolve(
                    callee,
                    args,
                    dest.as_ref(),
                    UnboxUseSite::Term(bb_idx),
                    MirPos { bb, stmt: usize::MAX },
                    &claimed,
                )
            {
                claimed.insert(w_l);
                pending.push(item);
            }
        }

        if pending.is_empty() {
            continue;
        }

        // Rewrite or neutralize every producer site in place first (zero index
        // shifts) so subsequent descending `(use_bb, use_si)` widening splices
        // never invalidate any earlier statement index.
        let mut prune_candidates: HashSet<LocalId> = HashSet::default();
        let mut resolved_inputs: Vec<Operand> = Vec::with_capacity(pending.len());
        for item in &pending {
            match &item.def_rewrite {
                PendingDefRewrite::NeutralizeDirect { input } => {
                    if item.w_pos.stmt == usize::MAX {
                        let blk = &mut body.blocks[item.w_pos.bb as usize];
                        if let Term::Call { ret, .. } = blk.term {
                            blk.term = Term::Goto(ret);
                        }
                    } else {
                        body.blocks[item.w_pos.bb as usize].stmts[item.w_pos.stmt].kind =
                            StmtKind::Assign(
                                Place::Local(item.w_l),
                                RValue::Use(Operand::Const(Const::Undef)),
                            );
                        prune_candidates.insert(item.w_l);
                    }
                    resolved_inputs.push(input.clone());
                }
                PendingDefRewrite::ReplaceWithRawGetter { vt_bare, raw_name, getter_args } => {
                    let u_raw = body.new_temp(Ty::Unknown, Repr::F64);
                    if item.w_pos.stmt == usize::MAX {
                        if let Term::Call { func, args, dest, .. } =
                            &mut body.blocks[item.w_pos.bb as usize].term
                        {
                            *func = Callee::Static(raw_name.clone());
                            *args = getter_args.clone();
                            *dest = Some(Place::Local(u_raw));
                        }
                    } else {
                        body.blocks[item.w_pos.bb as usize].stmts[item.w_pos.stmt].kind =
                            StmtKind::Assign(
                                Place::Local(u_raw),
                                RValue::Call {
                                    func: Callee::Static(raw_name.clone()),
                                    args: getter_args.clone(),
                                },
                            );
                    }
                    needed_vt_get_raws.insert(vt_bare.clone());
                    prune_candidates.insert(item.w_l);
                    resolved_inputs.push(Operand::Copy(Place::Local(u_raw)));
                }
            }
            prune_candidates.extend(item.chain_locals.iter().copied());
        }

        let mut paired: Vec<(PendingFnElision, Operand)> =
            pending.into_iter().zip(resolved_inputs).collect();
        let use_key = |u: &UnboxUseSite| match *u {
            UnboxUseSite::Assign(bb, si) | UnboxUseSite::Eval(bb, si) => (bb, si),
            UnboxUseSite::Term(bb) => (bb, usize::MAX),
        };
        paired.sort_by_key(|(a, _)| std::cmp::Reverse(use_key(&a.use_site)));

        for (item, input_op) in paired {
            let span = match item.use_site {
                UnboxUseSite::Assign(bb_idx, si) | UnboxUseSite::Eval(bb_idx, si) => {
                    body.blocks[bb_idx].stmts[si].span
                }
                UnboxUseSite::Term(bb_idx) => body.blocks[bb_idx].span,
            };
            let mut widen_stmts: Vec<Stmt> = Vec::new();
            let mut new_args: Vec<Operand> = Vec::with_capacity(1 + item.arg_plans.len());
            new_args.push(input_op);
            for plan in item.arg_plans {
                match plan {
                    WidenPlan::Direct(op) => new_args.push(op),
                    WidenPlan::IntNumToSum { src, tag, slot } => {
                        let f_tmp = body.new_temp(Ty::Num, Repr::F64);
                        let u_tmp = body.new_temp(Ty::Unknown, Repr::F64);
                        widen_stmts.push(Stmt::new(
                            StmtKind::Assign(
                                Place::Local(f_tmp),
                                RValue::Cast {
                                    op: CastOp::IntToF64,
                                    val: Operand::Copy(Place::Local(src)),
                                },
                            ),
                            span,
                        ));
                        widen_stmts.push(Stmt::new(
                            StmtKind::Assign(
                                Place::Local(u_tmp),
                                RValue::SumNew {
                                    tag,
                                    slot,
                                    value: Operand::Copy(Place::Local(f_tmp)),
                                    desc: None,
                                    on_stack: false,
                                },
                            ),
                            span,
                        ));
                        new_args.push(Operand::Copy(Place::Local(u_tmp)));
                    }
                    WidenPlan::ViaRValue(rv) => {
                        let u_tmp = body.new_temp(Ty::Unknown, Repr::F64);
                        widen_stmts.push(Stmt::new(
                            StmtKind::Assign(Place::Local(u_tmp), rv),
                            span,
                        ));
                        new_args.push(Operand::Copy(Place::Local(u_tmp)));
                    }
                }
            }
            let discard_dest = item
                .needs_discard_dest
                .then(|| Place::Local(body.new_temp(Ty::Unknown, Repr::F64)));

            match item.use_site {
                UnboxUseSite::Assign(bb_idx, si) => {
                    let inserted = widen_stmts.len();
                    if inserted > 0 {
                        body.blocks[bb_idx].stmts.splice(si..si, widen_stmts);
                    }
                    if let StmtKind::Assign(_, rv) =
                        &mut body.blocks[bb_idx].stmts[si + inserted].kind
                    {
                        *rv = RValue::Call {
                            func: Callee::Static(item.helper_name),
                            args: new_args,
                        };
                    }
                }
                UnboxUseSite::Eval(bb_idx, si) => {
                    let inserted = widen_stmts.len();
                    if inserted > 0 {
                        body.blocks[bb_idx].stmts.splice(si..si, widen_stmts);
                    }
                    let call = RValue::Call {
                        func: Callee::Static(item.helper_name),
                        args: new_args,
                    };
                    body.blocks[bb_idx].stmts[si + inserted].kind = match discard_dest {
                        Some(d) => StmtKind::Assign(d, call),
                        None => StmtKind::Eval(call),
                    };
                }
                UnboxUseSite::Term(bb_idx) => {
                    if !widen_stmts.is_empty() {
                        body.blocks[bb_idx].stmts.extend(widen_stmts);
                    }
                    if let Term::Call { func, args, dest, .. } = &mut body.blocks[bb_idx].term {
                        *func = Callee::Static(item.helper_name);
                        *args = new_args;
                        if let Some(d) = discard_dest {
                            *dest = Some(d);
                        }
                    }
                }
            }
        }

        if !prune_candidates.is_empty() {
            loop {
                let reads = count_local_reads(body);
                let mut removed = false;
                for blk in &mut body.blocks {
                    blk.stmts.retain(|st| {
                        if let StmtKind::Assign(
                            Place::Local(l),
                            RValue::Use(_)
                            | RValue::Load(Place::Local(_))
                            | RValue::SumNew { .. }
                            | RValue::SumGet { .. },
                        ) = &st.kind
                            && prune_candidates.contains(l)
                            && reads.get(*l as usize).copied() == Some(0)
                        {
                            removed = true;
                            return false;
                        }
                        true
                    });
                }
                if !removed {
                    break;
                }
            }
        }
    }

    for vt_bare in needed_vt_get_raws {
        if let Some((body_idx, plan)) = vt_get_plans.remove(&vt_bare) {
            let synthesized = apply_vt_get_raw(&bodies[body_idx], plan, format!("{vt_bare}.raw"));
            bodies.push(synthesized);
        }
    }

    // Phase 2: Look through `ts.unknown.sum.*` helpers whose `Fn` arm calls
    // `ts.unbox.fn.K(u)` and whose caller only inspects `SumTag` / extracts
    // `SumGet(_, fn_ty)` to immediately invoke `Callee::Closure`.
    if !sum_nofn_plans.is_empty() {
        struct PendingSumFnCall {
            sg_pos: MirPos,
            f_l: LocalId,
            use_site: UnboxUseSite,
            helper_name: String,
            input: Operand,
            arg_plans: Vec<WidenPlan>,
            needs_discard_dest: bool,
            chain_locals: Vec<LocalId>,
        }

        let mut needed_sum_nofns: std::collections::BTreeSet<String> =
            std::collections::BTreeSet::new();

        for body in bodies.iter_mut() {
            let self_bare = body.name.trim_start_matches('@');
            if self_bare.starts_with("ts.unknown.fn_call.")
                || self_bare.starts_with("ts.unbox.fn.")
                || self_bare.starts_with("ts.unknown.sum.")
            {
                continue;
            }

            let mut has_sum_call = false;
            let mut has_sum_get = false;
            let mut has_closure = false;
            for blk in &body.blocks {
                for st in &blk.stmts {
                    match &st.kind {
                        StmtKind::Assign(
                            Place::Local(_),
                            RValue::Call { func: Callee::Static(name), args },
                        ) if args.len() == 1
                            && sum_nofn_plans.contains_key(name.trim_start_matches('@')) =>
                        {
                            has_sum_call = true;
                        }
                        StmtKind::Assign(Place::Local(_), RValue::SumGet { .. }) => {
                            has_sum_get = true;
                        }
                        StmtKind::Assign(_, RValue::Call { func: Callee::Closure(_), .. })
                        | StmtKind::Eval(RValue::Call { func: Callee::Closure(_), .. }) => {
                            has_closure = true;
                        }
                        _ => {}
                    }
                }
                match &blk.term {
                    Term::Call {
                        func: Callee::Static(name),
                        args,
                        dest: Some(Place::Local(_)),
                        ..
                    } if args.len() == 1
                        && sum_nofn_plans.contains_key(name.trim_start_matches('@')) =>
                    {
                        has_sum_call = true;
                    }
                    Term::Call { func: Callee::Closure(_), .. } => {
                        has_closure = true;
                    }
                    _ => {}
                }
            }
            if !has_sum_call || !has_sum_get || !has_closure {
                continue;
            }

            let (def_count, is_param, def_pos) = compute_effective_defs(body);
            let reads = count_local_reads(body);
            let mut meta_refs: HashSet<LocalId> = HashSet::default();
            for d in &body.locals {
                if let Some(b) = d.borrows {
                    meta_refs.insert(b);
                }
                if let Some(r) = d.region {
                    meta_refs.insert(r);
                }
                if let Some(f) = d.drop_flag {
                    meta_refs.insert(f);
                }
            }

            let mut sum_candidates: Vec<(LocalId, MirPos, String, Operand)> = Vec::new();
            let mut copy_targets: HashMap<LocalId, Vec<LocalId>> = HashMap::default();
            let mut fn_copy_defs: HashMap<LocalId, (MirPos, LocalId)> = HashMap::default();
            for (bb_idx, blk) in body.blocks.iter().enumerate() {
                let bb = bb_idx as BlockId;
                for (si, st) in blk.stmts.iter().enumerate() {
                    let StmtKind::Assign(Place::Local(l), rv) = &st.kind else {
                        continue;
                    };
                    let idx = *l as usize;
                    if is_param[idx]
                        || def_count[idx] != 1
                        || meta_refs.contains(l)
                        || body.locals[idx].cell
                        || body.locals[idx].boxed
                        || body.locals[idx].borrows.is_some()
                        || body.locals[idx].region.is_some()
                        || body.locals[idx].drop_flag.is_some()
                    {
                        continue;
                    }
                    match rv {
                        RValue::Call { func: Callee::Static(name), args } if args.len() == 1 => {
                            let bare = name.trim_start_matches('@');
                            if sum_nofn_plans.contains_key(bare) && is_unknown_arg(body, &args[0]) {
                                sum_candidates.push((
                                    *l,
                                    MirPos { bb, stmt: si },
                                    bare.to_string(),
                                    args[0].clone(),
                                ));
                            }
                        }
                        RValue::Use(
                            Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                        )
                        | RValue::Load(Place::Local(src)) => {
                            fn_copy_defs.insert(*l, (MirPos { bb, stmt: si }, *src));
                            if body.locals[idx].ty == body.locals[*src as usize].ty {
                                copy_targets.entry(*src).or_default().push(*l);
                            }
                        }
                        _ => {}
                    }
                }
                if let Term::Call {
                    func: Callee::Static(name),
                    args,
                    dest: Some(Place::Local(l)),
                    ..
                } = &blk.term
                    && args.len() == 1
                {
                    let idx = *l as usize;
                    let bare = name.trim_start_matches('@');
                    if !is_param[idx]
                        && def_count[idx] == 1
                        && !meta_refs.contains(l)
                        && !body.locals[idx].cell
                        && !body.locals[idx].boxed
                        && body.locals[idx].borrows.is_none()
                        && body.locals[idx].region.is_none()
                        && body.locals[idx].drop_flag.is_none()
                        && sum_nofn_plans.contains_key(bare)
                        && is_unknown_arg(body, &args[0])
                    {
                        sum_candidates.push((
                            *l,
                            MirPos { bb, stmt: usize::MAX },
                            bare.to_string(),
                            args[0].clone(),
                        ));
                    }
                }
            }
            if sum_candidates.is_empty() {
                continue;
            }

            // Index all `Callee::Closure` calls in `body` so we can match each
            // `SumGet(_, fn_ty)` to its unique consumer.
            type ClosureSite = (UnboxUseSite, MirPos, Operand, Vec<Operand>, Option<Place>);
            let mut closure_sites: Vec<ClosureSite> = Vec::new();
            for (bb_idx, blk) in body.blocks.iter().enumerate() {
                let bb = bb_idx as BlockId;
                for (si, st) in blk.stmts.iter().enumerate() {
                    match &st.kind {
                        StmtKind::Assign(
                            dest,
                            RValue::Call { func: Callee::Closure(callee), args },
                        ) => {
                            closure_sites.push((
                                UnboxUseSite::Assign(bb_idx, si),
                                MirPos { bb, stmt: si },
                                callee.clone(),
                                args.clone(),
                                Some(dest.clone()),
                            ));
                        }
                        StmtKind::Eval(RValue::Call { func: Callee::Closure(callee), args }) => {
                            closure_sites.push((
                                UnboxUseSite::Eval(bb_idx, si),
                                MirPos { bb, stmt: si },
                                callee.clone(),
                                args.clone(),
                                None,
                            ));
                        }
                        _ => {}
                    }
                }
                if let Term::Call { func: Callee::Closure(callee), args, dest, .. } = &blk.term {
                    closure_sites.push((
                        UnboxUseSite::Term(bb_idx),
                        MirPos { bb, stmt: usize::MAX },
                        callee.clone(),
                        args.clone(),
                        dest.clone(),
                    ));
                }
            }

            let mut sum_call_rewrites: Vec<(MirPos, u8)> = Vec::new();
            let mut pending_calls: Vec<PendingSumFnCall> = Vec::new();
            let mut claimed_closure_sites: HashSet<usize> = HashSet::default();
            let mut prune_candidates: HashSet<LocalId> = HashSet::default();

            for (s, sum_pos, bare, input_op) in sum_candidates {
                let Some((_, plan)) = sum_nofn_plans.get(&bare) else {
                    continue;
                };
                let (n_pos, has_this, ret_is_void) = plan.unbox_spec;
                let Some((helper_name, _)) = fn_call_helpers.get(&n_pos) else {
                    continue;
                };

                let mut group: HashSet<LocalId> = HashSet::default();
                let mut work = vec![s];
                group.insert(s);
                while let Some(cur) = work.pop() {
                    if let Some(nexts) = copy_targets.get(&cur) {
                        for &n in nexts {
                            if group.insert(n) {
                                work.push(n);
                            }
                        }
                    }
                }

                let input_local = match &input_op {
                    Operand::Const(Const::Undef) => None,
                    Operand::Copy(Place::Local(ul)) | Operand::Move(Place::Local(ul)) => {
                        if group.contains(ul) || def_count[*ul as usize] != 1 {
                            continue;
                        }
                        Some(*ul)
                    }
                    _ => continue,
                };

                // Verify every use of any local in `group` is a copy in `group`,
                // `SumTag`, or `SumGet` (recording all `fn_ty` `SumGet`s).
                let mut fn_sum_gets: Vec<(LocalId, MirPos)> = Vec::new();
                let mut group_valid = true;
                'check_group: for (bb_idx, blk) in body.blocks.iter().enumerate() {
                    let bb = bb_idx as BlockId;
                    for (si, st) in blk.stmts.iter().enumerate() {
                        match &st.kind {
                            StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                            StmtKind::Assign(Place::Local(dst), rv)
                                if *dst == s
                                    && sum_pos == MirPos { bb, stmt: si } =>
                            {
                                let (r, _) = statement_effects(&st.kind);
                                if r.iter().any(|x| group.contains(x)) {
                                    group_valid = false;
                                    break 'check_group;
                                }
                                let _ = rv;
                            }
                            StmtKind::Assign(
                                Place::Local(dst),
                                RValue::Use(
                                    Operand::Copy(Place::Local(src))
                                    | Operand::Move(Place::Local(src)),
                                )
                                | RValue::Load(Place::Local(src)),
                            ) if group.contains(dst) && group.contains(src) => {}
                            StmtKind::Assign(
                                Place::Local(dst),
                                RValue::Use(Operand::Const(Const::Undef)),
                            ) if bb == ENTRY && group.contains(dst) => {}
                            StmtKind::Assign(
                                Place::Local(dst),
                                RValue::SumTag(
                                    Operand::Copy(Place::Local(src))
                                    | Operand::Move(Place::Local(src)),
                                ),
                            ) if group.contains(src) && !group.contains(dst) => {}
                            StmtKind::Assign(
                                Place::Local(dst),
                                RValue::SumGet {
                                    value:
                                        Operand::Copy(Place::Local(src))
                                        | Operand::Move(Place::Local(src)),
                                    ty,
                                    slot,
                                },
                            ) if group.contains(src) && !group.contains(dst) => {
                                if *ty == plan.fn_ty {
                                    if *slot != SumSlot::Ptr
                                        || is_param[*dst as usize]
                                        || def_count[*dst as usize] != 1
                                        || body.locals[*dst as usize].cell
                                        || body.locals[*dst as usize].boxed
                                        || body.locals[*dst as usize].borrows.is_some()
                                    {
                                        group_valid = false;
                                        break 'check_group;
                                    }
                                    fn_sum_gets.push((*dst, MirPos { bb, stmt: si }));
                                }
                            }
                            _ => {
                                if let StmtKind::Assign(p, _) = &st.kind
                                    && place_touches_any(p, &group)
                                {
                                    group_valid = false;
                                    break 'check_group;
                                }
                                let (r, w) = statement_effects(&st.kind);
                                if w.is_some_and(|x| group.contains(&x))
                                    || r.iter().any(|x| group.contains(x))
                                {
                                    group_valid = false;
                                    break 'check_group;
                                }
                            }
                        }
                    }
                    if sum_pos == (MirPos { bb, stmt: usize::MAX }) {
                        if terminator_reads(&blk.term).iter().any(|x| group.contains(x)) {
                            group_valid = false;
                            break 'check_group;
                        }
                    } else if terminator_writes(&blk.term).is_some_and(|x| group.contains(&x))
                        || terminator_reads(&blk.term).iter().any(|x| group.contains(x))
                    {
                        group_valid = false;
                        break 'check_group;
                    }
                    if sum_pos != (MirPos { bb, stmt: usize::MAX })
                        && let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } =
                            &blk.term
                        && place_touches_any(p, &group)
                    {
                        group_valid = false;
                        break 'check_group;
                    }
                }
                if !group_valid || fn_sum_gets.is_empty() {
                    continue;
                }

                let mut matched_calls: Vec<(usize, PendingSumFnCall)> =
                    Vec::with_capacity(fn_sum_gets.len());
                let mut local_claimed: HashSet<usize> = HashSet::default();
                let mut all_matched = true;

                for (f_l, sg_pos) in fn_sum_gets {
                    if !cfg_dominates(body, sum_pos, sg_pos)
                        || reads.get(f_l as usize).copied() != Some(1)
                    {
                        all_matched = false;
                        break;
                    }
                    let mut found_call: Option<(usize, PendingSumFnCall)> = None;
                    for (ci, (use_site, use_pos, callee, args, dest)) in
                        closure_sites.iter().enumerate()
                    {
                        if claimed_closure_sites.contains(&ci) || local_claimed.contains(&ci) {
                            continue;
                        }
                        let (Operand::Copy(Place::Local(arg_l))
                        | Operand::Move(Place::Local(arg_l))) = callee
                        else {
                            continue;
                        };
                        let mut chain: Vec<(LocalId, MirPos)> = Vec::new();
                        let mut cur = *arg_l;
                        let mut seen: HashSet<LocalId> = HashSet::default();
                        let mut reached = false;
                        for _ in 0..16 {
                            if !seen.insert(cur) {
                                break;
                            }
                            if cur == f_l {
                                reached = true;
                                break;
                            }
                            let Some(&(c_pos, src)) = fn_copy_defs.get(&cur) else {
                                break;
                            };
                            chain.push((cur, c_pos));
                            cur = src;
                        }
                        if !reached {
                            continue;
                        }
                        let expected_args = usize::from(has_this) + n_pos + 1;
                        if args.len() != expected_args {
                            continue;
                        }
                        let Some(Operand::Const(Const::Int(argc))) = args.last() else {
                            continue;
                        };
                        if *argc != n_pos as i64 {
                            continue;
                        }
                        let needs_discard_dest = match dest.as_ref() {
                            None => true,
                            Some(Place::Local(dl)) if !ret_is_void => {
                                if !body.locals.get(*dl as usize).is_some_and(|decl| {
                                    decl.ty == Ty::Unknown
                                        && body.repr_of(*dl) == Repr::F64
                                        && !decl.cell
                                        && !decl.boxed
                                }) {
                                    continue;
                                }
                                false
                            }
                            Some(_) => continue,
                        };

                        let mut fn_chain_set: HashSet<LocalId> = HashSet::default();
                        fn_chain_set.insert(f_l);
                        for &(cl, _) in &chain {
                            fn_chain_set.insert(cl);
                        }
                        if args.iter().any(|a| operand_reads_any(a, &fn_chain_set))
                            || input_local.is_some_and(|ul| fn_chain_set.contains(&ul))
                        {
                            continue;
                        }
                        if !fn_chain_set.iter().all(|&l| reads.get(l as usize).copied() == Some(1))
                        {
                            continue;
                        }

                        if let Some(ul) = input_local
                            && let Some(u_def_pos) = def_pos[ul as usize]
                            && (!cfg_dominates(body, u_def_pos, sum_pos)
                                || clobbers_between(body, sum_pos, *use_pos, sum_pos, u_def_pos))
                        {
                            continue;
                        }

                        let mut prev = sg_pos;
                        let mut chain_ok = true;
                        for &(_, c_pos) in chain.iter().rev() {
                            if !cfg_dominates(body, prev, c_pos)
                                || clobbers_between(body, c_pos, *use_pos, c_pos, sg_pos)
                            {
                                chain_ok = false;
                                break;
                            }
                            prev = c_pos;
                        }
                        if !chain_ok || !cfg_dominates(body, prev, *use_pos) {
                            continue;
                        }

                        let undef = Operand::Const(Const::Undef);
                        let (this_arg, pos_args) = if has_this {
                            (&args[0], &args[1..1 + n_pos])
                        } else {
                            (&undef, &args[..n_pos])
                        };
                        let mut arg_plans = Vec::with_capacity(1 + n_pos);
                        let Some(tp) = widen_operand_to_unknown(body, this_arg) else {
                            continue;
                        };
                        arg_plans.push(tp);
                        let mut args_ok = true;
                        for a_op in pos_args {
                            let Some(ap) = widen_operand_to_unknown(body, a_op) else {
                                args_ok = false;
                                break;
                            };
                            arg_plans.push(ap);
                        }
                        if !args_ok {
                            continue;
                        }

                        let chain_locals: Vec<LocalId> =
                            chain.into_iter().map(|(cl, _)| cl).collect();
                        found_call = Some((
                            ci,
                            PendingSumFnCall {
                                sg_pos,
                                f_l,
                                use_site: *use_site,
                                helper_name: helper_name.clone(),
                                input: as_copy(&input_op),
                                arg_plans,
                                needs_discard_dest,
                                chain_locals,
                            },
                        ));
                        break;
                    }
                    if let Some((ci, call_item)) = found_call {
                        local_claimed.insert(ci);
                        matched_calls.push((ci, call_item));
                    } else {
                        all_matched = false;
                        break;
                    }
                }
                if !all_matched {
                    continue;
                }

                sum_call_rewrites.push((sum_pos, plan.fn_tag));
                needed_sum_nofns.insert(bare);
                for (ci, item) in matched_calls {
                    claimed_closure_sites.insert(ci);
                    pending_calls.push(item);
                }
            }

            if sum_call_rewrites.is_empty() {
                continue;
            }

            // 1. Rewrite `ts.unknown.sum.X` -> `ts.unknown.sum.X.nofn.<tag>` in place.
            for (sum_pos, fn_tag) in sum_call_rewrites {
                if sum_pos.stmt == usize::MAX {
                    if let Term::Call { func: Callee::Static(name), .. } =
                        &mut body.blocks[sum_pos.bb as usize].term
                    {
                        *name = format!("{name}.nofn.{fn_tag}");
                    }
                } else if let StmtKind::Assign(_, RValue::Call { func: Callee::Static(name), .. }) =
                    &mut body.blocks[sum_pos.bb as usize].stmts[sum_pos.stmt].kind
                {
                    *name = format!("{name}.nofn.{fn_tag}");
                }
            }

            // 2. Neutralize every matched `SumGet(_, fn_ty)` in place.
            for item in &pending_calls {
                body.blocks[item.sg_pos.bb as usize].stmts[item.sg_pos.stmt].kind =
                    StmtKind::Assign(
                        Place::Local(item.f_l),
                        RValue::Use(Operand::Const(Const::Undef)),
                    );
                prune_candidates.insert(item.f_l);
                prune_candidates.extend(item.chain_locals.iter().copied());
            }

            // 3. Rewrite every matched `Callee::Closure` call in descending `(bb, si)` order.
            let use_key = |u: &UnboxUseSite| match *u {
                UnboxUseSite::Assign(bb, si) | UnboxUseSite::Eval(bb, si) => (bb, si),
                UnboxUseSite::Term(bb) => (bb, usize::MAX),
            };
            pending_calls.sort_by_key(|a| std::cmp::Reverse(use_key(&a.use_site)));

            for item in pending_calls {
                let span = match item.use_site {
                    UnboxUseSite::Assign(bb_idx, si) | UnboxUseSite::Eval(bb_idx, si) => {
                        body.blocks[bb_idx].stmts[si].span
                    }
                    UnboxUseSite::Term(bb_idx) => body.blocks[bb_idx].span,
                };
                let mut widen_stmts: Vec<Stmt> = Vec::new();
                let mut new_args: Vec<Operand> = Vec::with_capacity(1 + item.arg_plans.len());
                new_args.push(item.input);
                for plan in item.arg_plans {
                    match plan {
                        WidenPlan::Direct(op) => new_args.push(op),
                        WidenPlan::IntNumToSum { src, tag, slot } => {
                            let f_tmp = body.new_temp(Ty::Num, Repr::F64);
                            let u_tmp = body.new_temp(Ty::Unknown, Repr::F64);
                            widen_stmts.push(Stmt::new(
                                StmtKind::Assign(
                                    Place::Local(f_tmp),
                                    RValue::Cast {
                                        op: CastOp::IntToF64,
                                        val: Operand::Copy(Place::Local(src)),
                                    },
                                ),
                                span,
                            ));
                            widen_stmts.push(Stmt::new(
                                StmtKind::Assign(
                                    Place::Local(u_tmp),
                                    RValue::SumNew {
                                        tag,
                                        slot,
                                        value: Operand::Copy(Place::Local(f_tmp)),
                                        desc: None,
                                        on_stack: false,
                                    },
                                ),
                                span,
                            ));
                            new_args.push(Operand::Copy(Place::Local(u_tmp)));
                        }
                        WidenPlan::ViaRValue(rv) => {
                            let u_tmp = body.new_temp(Ty::Unknown, Repr::F64);
                            widen_stmts.push(Stmt::new(
                                StmtKind::Assign(Place::Local(u_tmp), rv),
                                span,
                            ));
                            new_args.push(Operand::Copy(Place::Local(u_tmp)));
                        }
                    }
                }
                let discard_dest = item
                    .needs_discard_dest
                    .then(|| Place::Local(body.new_temp(Ty::Unknown, Repr::F64)));

                match item.use_site {
                    UnboxUseSite::Assign(bb_idx, si) => {
                        let inserted = widen_stmts.len();
                        if inserted > 0 {
                            body.blocks[bb_idx].stmts.splice(si..si, widen_stmts);
                        }
                        if let StmtKind::Assign(_, rv) =
                            &mut body.blocks[bb_idx].stmts[si + inserted].kind
                        {
                            *rv = RValue::Call {
                                func: Callee::Static(item.helper_name),
                                args: new_args,
                            };
                        }
                    }
                    UnboxUseSite::Eval(bb_idx, si) => {
                        let inserted = widen_stmts.len();
                        if inserted > 0 {
                            body.blocks[bb_idx].stmts.splice(si..si, widen_stmts);
                        }
                        let call = RValue::Call {
                            func: Callee::Static(item.helper_name),
                            args: new_args,
                        };
                        body.blocks[bb_idx].stmts[si + inserted].kind = match discard_dest {
                            Some(d) => StmtKind::Assign(d, call),
                            None => StmtKind::Eval(call),
                        };
                    }
                    UnboxUseSite::Term(bb_idx) => {
                        if !widen_stmts.is_empty() {
                            body.blocks[bb_idx].stmts.extend(widen_stmts);
                        }
                        if let Term::Call { func, args, dest, .. } = &mut body.blocks[bb_idx].term {
                            *func = Callee::Static(item.helper_name);
                            *args = new_args;
                            if let Some(d) = discard_dest {
                                *dest = Some(d);
                            }
                        }
                    }
                }
            }

            if !prune_candidates.is_empty() {
                loop {
                    let reads = count_local_reads(body);
                    let mut removed = false;
                    for blk in &mut body.blocks {
                        blk.stmts.retain(|st| {
                            if let StmtKind::Assign(
                                Place::Local(l),
                                RValue::Use(_) | RValue::Load(Place::Local(_)),
                            ) = &st.kind
                                && prune_candidates.contains(l)
                                && reads.get(*l as usize).copied() == Some(0)
                            {
                                removed = true;
                                return false;
                            }
                            true
                        });
                    }
                    if !removed {
                        break;
                    }
                }
            }
        }

        for bare in needed_sum_nofns {
            if let Some((body_idx, plan)) = sum_nofn_plans.remove(&bare) {
                let nofn_name = format!("{bare}.nofn.{}", plan.fn_tag);
                let synthesized = apply_unknown_sum_nofn(&bodies[body_idx], plan, nofn_name);
                bodies.push(synthesized);
            }
        }
    }
}

fn is_fn_to_erased_name(bare: &str) -> bool {
    bare == "ts.fn.to_erased" || (bare.starts_with("ts.fn.to_erased.") && !bare.contains(".call."))
}

fn is_fn_unbox_name(bare: &str) -> bool {
    bare.starts_with("ts.unbox.fn.") && !bare.contains(".call.")
}

fn fn_unbox_call_name(
    bare: &str,
    extra_params: &[(crate::ty::Ty, crate::ty::Repr)],
    ret_ty: &crate::ty::Ty,
    ret_repr: crate::ty::Repr,
) -> String {
    let sig = format!("{extra_params:?}|{ret_ty:?}|{ret_repr:?}");
    let hash = fnv1a_64(&sig);
    format!("{bare}.call.{hash:016x}")
}

fn outer_erased_adapter_name(outer_bare: &str, erased_call_name: &str) -> String {
    let hash = fnv1a_64(&format!("{outer_bare}|{erased_call_name}"));
    format!("{outer_bare}.erased.{hash:016x}")
}

#[derive(Clone)]
struct DirectAdapterPlan {
    body_idx: usize,
    env_shape: u32,
    inner_fn_ty: crate::ty::Ty,
    param_lls: Vec<&'static str>,
    ret_ll: &'static str,
    ret_ty: crate::ty::Ty,
    ret_repr: crate::ty::Repr,
}

struct OuterErasedAdapterPlan {
    direct: DirectAdapterPlan,
    callee_chain: HashSet<LocalId>,
    use_site: UnboxUseSite,
    erased_extra_params: Vec<(crate::ty::Ty, crate::ty::Repr)>,
    erased_mapped_args: Vec<Operand>,
    erased_ret_ty: crate::ty::Ty,
    erased_ret_repr: crate::ty::Repr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FnCallSpecKey {
    bare_name: String,
    extra_params: Vec<(crate::ty::Ty, crate::ty::Repr)>,
    ret_ty: crate::ty::Ty,
    ret_repr: crate::ty::Repr,
}

enum FnCallArmKind {
    KeepCopy,
    InitUndef,
    DirectClosure(LocalId),
    DirectAdapter {
        adapt_bare: String,
        inner_op: Operand,
        dead_clo: Option<LocalId>,
    },
    ErasedAdapted {
        outer_adapt_bare: String,
        erased_bare: String,
        unk_op: Operand,
        erased_local: LocalId,
        erased_copy_local: Option<LocalId>,
        fallback_inner_op: Operand,
        dead_clo: Option<LocalId>,
    },
    ErasedDirect {
        erased_bare: String,
        unk_op: Operand,
        erased_local: Option<LocalId>,
    },
    FallbackClosure,
}

struct FnUnboxCallSkeleton {
    body_idx: usize,
    param0_ty: crate::ty::Ty,
    fn_ty: crate::ty::Ty,
    fn_ret_ty: crate::ty::Ty,
    ret_locals: HashSet<LocalId>,
    arms: Vec<(usize, usize, FnCallArmKind)>,
    direct_fn_rets: Vec<(BlockId, LocalId)>,
}

fn plan_direct_adapter(
    body: &Body,
    body_idx: usize,
) -> Option<(DirectAdapterPlan, Option<OuterErasedAdapterPlan>)> {
    use crate::ty::{Repr, Ty};

    let env_shape = body.env_shape?;
    if body.coroutine.is_some()
        || body.is_entry
        || body.is_worker
        || body.is_teardown
        || body.returns_bits
        || body.params.len() < 2
    {
        return None;
    }
    if !body.params.iter().enumerate().all(|(i, &p)| p == i as LocalId) {
        return None;
    }
    let last_param = *body.params.last()?;
    if body.argc != Some(last_param) {
        return None;
    }
    let d0 = body.locals.first()?;
    if d0.cell || d0.boxed {
        return None;
    }
    let d_last = body.locals.get(last_param as usize)?;
    if d_last.cell
        || d_last.boxed
        || !d_last.ty.is_num()
        || body.repr_of(last_param) != Repr::Int
    {
        return None;
    }
    if body.ret.0.is_num() && body.ret.1 != Repr::F64 {
        return None;
    }

    let mut param_lls: Vec<&'static str> = Vec::with_capacity(body.params.len());
    param_lls.push("ptr");
    for &p in &body.params[1..body.params.len() - 1] {
        let d = body.locals.get(p as usize)?;
        if d.ty.is_num() && !d.boxed && body.repr_of(p) != Repr::F64 {
            return None;
        }
        let ll = if d.boxed || d.cell || d.ty == Ty::Void {
            "ptr"
        } else {
            d.ty.ll_repr(body.repr_of(p))
        };
        param_lls.push(ll);
    }
    param_lls.push("i64");

    if body
        .locals
        .iter()
        .any(|d| d.borrows == Some(0) || d.region == Some(0) || d.drop_flag == Some(0))
    {
        return None;
    }

    let mut zero_set: HashSet<LocalId> = HashSet::default();
    zero_set.insert(0);
    let mut load_dsts: Vec<LocalId> = Vec::new();
    for blk in &body.blocks {
        for st in &blk.stmts {
            if matches!(st.kind, StmtKind::StorageLive(_) | StmtKind::StorageDead(_)) {
                continue;
            }
            if let StmtKind::Assign(
                Place::Local(dst),
                RValue::Load(Place::Field { base: 0, index: 0, owner: FieldOwner::Env(e) }),
            ) = &st.kind
                && *e == env_shape
            {
                if *dst == 0 {
                    return None;
                }
                load_dsts.push(*dst);
                continue;
            }
            if let StmtKind::Assign(p, _) = &st.kind
                && place_touches_any(p, &zero_set)
            {
                return None;
            }
            let (reads, write) = statement_effects(&st.kind);
            if write == Some(0) || reads.contains(&0) {
                return None;
            }
        }
        if terminator_writes(&blk.term) == Some(0) || terminator_reads(&blk.term).contains(&0) {
            return None;
        }
        if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } = &blk.term
            && place_touches_any(p, &zero_set)
        {
            return None;
        }
    }

    for &dst in &load_dsts {
        let d = body.locals.get(dst as usize)?;
        if d.cell || d.boxed || d.ty.is_opt() || !matches!(d.ty.inner(), Ty::Fn(_)) {
            return None;
        }
    }
    let inner_fn_ty = load_dsts
        .first()
        .map(|&l| body.locals[l as usize].ty.clone())
        .unwrap_or_else(|| Ty::Fn(std::sync::Arc::new(crate::ty::FnTy::any_fn())));

    let direct = DirectAdapterPlan {
        body_idx,
        env_shape,
        inner_fn_ty,
        param_lls,
        ret_ll: body.ret.0.ll_ret_repr(body.ret.1),
        ret_ty: body.ret.0.clone(),
        ret_repr: body.ret.1,
    };

    // Check if this adapter also qualifies for 2-hop erased fusion: param 0 is
    // loaded once into a single-use callee invoked solely by one `Callee::Closure`.
    let outer_erased = if load_dsts.len() == 1 {
        let callee_l = load_dsts[0];
        let (def_count, is_param, _) = compute_effective_defs(body);
        let reads = count_local_reads(body);
        if !is_param[callee_l as usize] && def_count[callee_l as usize] == 1 {
            let mut copy_fwd: HashMap<LocalId, Vec<LocalId>> = HashMap::default();
            for blk in &body.blocks {
                for st in &blk.stmts {
                    if let StmtKind::Assign(
                        Place::Local(dst),
                        RValue::Use(
                            Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                        )
                        | RValue::Load(Place::Local(src)),
                    ) = &st.kind
                        && !is_param[*dst as usize]
                        && def_count[*dst as usize] == 1
                        && body
                            .locals
                            .get(*dst as usize)
                            .is_some_and(|d| !d.cell && !d.boxed && d.borrows.is_none())
                    {
                        copy_fwd.entry(*src).or_default().push(*dst);
                    }
                }
            }
            let mut callee_chain: HashSet<LocalId> = HashSet::default();
            callee_chain.insert(callee_l);
            let mut cur = callee_l;
            let mut chain_ok = true;
            for _ in 0..16 {
                if reads.get(cur as usize).copied() != Some(1)
                    || body.locals.iter().any(|d| {
                        d.borrows == Some(cur) || d.drop_flag == Some(cur) || d.region == Some(cur)
                    })
                {
                    chain_ok = false;
                    break;
                }
                if let Some(nexts) = copy_fwd.get(&cur)
                    && nexts.len() == 1
                    && callee_chain.insert(nexts[0])
                {
                    cur = nexts[0];
                    continue;
                }
                break;
            }
            if chain_ok {
                let mut found: Option<OuterErasedAdapterPlan> = None;
                'search: for (bb_idx, blk) in body.blocks.iter().enumerate() {
                    for (si, st) in blk.stmts.iter().enumerate() {
                        let (use_site, op, args, dest) = match &st.kind {
                            StmtKind::Assign(
                                dest,
                                RValue::Call { func: Callee::Closure(op), args },
                            ) => (UnboxUseSite::Assign(bb_idx, si), op, args.as_slice(), Some(dest)),
                            StmtKind::Eval(RValue::Call { func: Callee::Closure(op), args }) => {
                                (UnboxUseSite::Eval(bb_idx, si), op, args.as_slice(), None)
                            }
                            _ => continue,
                        };
                        if op.local() == Some(cur) {
                            if !args.iter().any(|a| operand_reads_any(a, &callee_chain))
                                && dest.is_none_or(|p| !place_touches_any(p, &callee_chain))
                                && let Some((
                                    erased_extra_params,
                                    erased_mapped_args,
                                    erased_ret_ty,
                                    erased_ret_repr,
                                )) = extract_bound_call_sig(body, args, dest)
                            {
                                found = Some(OuterErasedAdapterPlan {
                                    direct: direct.clone(),
                                    callee_chain,
                                    use_site,
                                    erased_extra_params,
                                    erased_mapped_args,
                                    erased_ret_ty,
                                    erased_ret_repr,
                                });
                            }
                            break 'search;
                        }
                    }
                    if let Term::Call { func: Callee::Closure(op), args, dest, .. } = &blk.term
                        && op.local() == Some(cur)
                    {
                        if !args.iter().any(|a| operand_reads_any(a, &callee_chain))
                            && dest.as_ref().is_none_or(|p| !place_touches_any(p, &callee_chain))
                            && let Some((
                                erased_extra_params,
                                erased_mapped_args,
                                erased_ret_ty,
                                erased_ret_repr,
                            )) = extract_bound_call_sig(body, args, dest.as_ref())
                        {
                            found = Some(OuterErasedAdapterPlan {
                                direct: direct.clone(),
                                callee_chain,
                                use_site: UnboxUseSite::Term(bb_idx),
                                erased_extra_params,
                                erased_mapped_args,
                                erased_ret_ty,
                                erased_ret_repr,
                            });
                        }
                        break 'search;
                    }
                }
                found
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    Some((direct, outer_erased))
}

fn synthesize_direct_adapter(src: &Body, plan: &DirectAdapterPlan, name: String) -> Body {
    let mut body = src.clone();
    body.name = name;
    body.env_shape = None;
    body.argc = None;
    body.small = false;
    body.cold = false;
    body.noinline = false;
    body.locals[0].ty = plan.inner_fn_ty.clone();
    body.locals[0].repr = crate::ty::Repr::F64;
    for blk in &mut body.blocks {
        for st in &mut blk.stmts {
            if let StmtKind::Assign(_, rv) = &mut st.kind
                && matches!(
                    rv,
                    RValue::Load(Place::Field { base: 0, index: 0, owner: FieldOwner::Env(e) })
                        if *e == plan.env_shape
                )
            {
                *rv = RValue::Use(Operand::Copy(Place::Local(0)));
            }
        }
    }
    body
}

fn synthesize_outer_erased_adapter(
    src: &Body,
    plan: &OuterErasedAdapterPlan,
    name: String,
    to_erased_call_name: String,
) -> Body {
    use crate::ty::{Repr, Ty};

    let mut body = src.clone();
    body.name = name;
    body.env_shape = None;
    body.argc = None;
    body.small = false;
    body.cold = false;
    body.noinline = false;
    body.locals[0].ty = Ty::Unknown;
    body.locals[0].repr = Repr::F64;

    let mut new_args: Vec<Operand> = Vec::with_capacity(1 + plan.erased_mapped_args.len());
    new_args.push(Operand::Copy(Place::Local(0)));
    for a in &plan.erased_mapped_args {
        new_args.push(match a {
            Operand::Move(Place::Local(l)) => Operand::Copy(Place::Local(*l)),
            other => other.clone(),
        });
    }

    match plan.use_site {
        UnboxUseSite::Assign(bb_idx, si) => {
            if let StmtKind::Assign(_, rv) = &mut body.blocks[bb_idx].stmts[si].kind {
                *rv = RValue::Call { func: Callee::Static(to_erased_call_name), args: new_args };
            }
        }
        UnboxUseSite::Eval(bb_idx, si) => {
            body.blocks[bb_idx].stmts[si].kind = StmtKind::Eval(RValue::Call {
                func: Callee::Static(to_erased_call_name),
                args: new_args,
            });
        }
        UnboxUseSite::Term(bb_idx) => {
            if let Term::Call { func, args, .. } = &mut body.blocks[bb_idx].term {
                *func = Callee::Static(to_erased_call_name);
                *args = new_args;
            }
        }
    }

    for blk in &mut body.blocks {
        blk.stmts.retain(|st| {
            !matches!(
                &st.kind,
                StmtKind::Assign(Place::Local(l), _) if plan.callee_chain.contains(l)
            )
        });
    }
    body
}

fn plan_fn_unbox_call_skeleton(
    src: &Body,
    body_idx: usize,
    erased_names: &HashSet<String>,
    is_to_erased: bool,
) -> Option<FnUnboxCallSkeleton> {
    use crate::ty::{Repr, Ty};

    if src.params.len() != 1
        || src.params[0] != 0
        || src.argc.is_some()
        || src.env_shape.is_some()
        || src.coroutine.is_some()
        || src.is_entry
        || src.is_worker
        || src.is_teardown
        || src.returns_bits
        || src.blocks.iter().any(|b| b.catches)
    {
        return None;
    }
    let d0 = src.locals.first()?;
    if d0.cell || d0.boxed || !(d0.ty == Ty::Unknown || matches!(d0.ty, Ty::Sum(_))) {
        return None;
    }
    let Ty::Fn(fn_sig) = &src.ret.0 else {
        return None;
    };
    if src.ret.1 != Repr::F64 || fn_sig.construct || fn_sig.abstract_construct {
        return None;
    }

    let reachable_order = src.rpo();
    let reachable: HashSet<BlockId> = reachable_order.iter().copied().collect();
    let (def_count, is_param, _) = compute_effective_defs(src);
    if def_count.first().copied() != Some(1) {
        return None;
    }
    let reads = count_local_reads(src);

    let mut copy_defs: HashMap<LocalId, LocalId> = HashMap::default();
    let mut sum_get_defs: HashSet<LocalId> = HashSet::default();
    let mut closure_defs: HashMap<LocalId, (MirPos, String, Operand)> = HashMap::default();
    let mut erased_call_defs: HashMap<LocalId, (MirPos, String, Operand)> = HashMap::default();
    for (bb_idx, blk) in src.blocks.iter().enumerate() {
        let bb = bb_idx as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else {
                continue;
            };
            if is_param[*l as usize]
                || def_count[*l as usize] != 1
                || src.locals[*l as usize].cell
                || src.locals[*l as usize].boxed
            {
                continue;
            }
            let pos = MirPos { bb, stmt: si };
            match rv {
                RValue::Use(
                    Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)),
                ) => {
                    copy_defs.insert(*l, *s);
                }
                RValue::SumGet {
                    value: Operand::Copy(Place::Local(_)) | Operand::Move(Place::Local(_)),
                    ..
                } => {
                    sum_get_defs.insert(*l);
                }
                RValue::Closure {
                    func,
                    env,
                    kind: ClosureKind::Adapter | ClosureKind::Fresh,
                    ..
                } if env.len() == 1 => {
                    closure_defs.insert(*l, (pos, func.clone(), env[0].clone()));
                }
                RValue::Call { func: Callee::Static(name), args }
                    if args.len() == 1 && erased_names.contains(name.trim_start_matches('@')) =>
                {
                    erased_call_defs.insert(*l, (pos, name.clone(), args[0].clone()));
                }
                _ => {}
            }
        }
    }

    let mut ret_block_count = 0usize;
    let mut ret_locals: HashSet<LocalId> = HashSet::default();
    let mut direct_fn_rets: Vec<(BlockId, LocalId)> = Vec::new();
    for &bb in &reachable_order {
        match &src.blocks[bb as usize].term {
            Term::Return(None) => return None,
            Term::Return(Some(op)) => {
                ret_block_count += 1;
                match op {
                    Operand::Const(Const::Undef | Const::Null) => {}
                    Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                        if *l == 0 {
                            return None;
                        }
                        let decl = src.locals.get(*l as usize)?;
                        if decl.cell || decl.boxed || decl.borrows.is_some() {
                            return None;
                        }
                        if sum_get_defs.contains(l) {
                            direct_fn_rets.push((bb, *l));
                        } else {
                            ret_locals.insert(*l);
                        }
                    }
                    _ => return None,
                }
            }
            _ => {}
        }
    }
    if ret_block_count == 0 {
        return None;
    }

    loop {
        let mut added = Vec::new();
        for &r in &ret_locals {
            if let Some(&src_l) = copy_defs.get(&r)
                && src_l != 0
                && !ret_locals.contains(&src_l)
                && !sum_get_defs.contains(&src_l)
                && !closure_defs.contains_key(&src_l)
                && !erased_call_defs.contains_key(&src_l)
                && src
                    .locals
                    .get(src_l as usize)
                    .is_some_and(|d| !d.cell && !d.boxed && d.borrows.is_none())
            {
                added.push(src_l);
            }
        }
        if added.is_empty() {
            break;
        }
        ret_locals.extend(added);
    }

    for d in &src.locals {
        if d.borrows.is_some_and(|b| ret_locals.contains(&b)) {
            return None;
        }
    }
    for (bb_idx, blk) in src.blocks.iter().enumerate() {
        let bb = bb_idx as BlockId;
        let is_reach = reachable.contains(&bb);
        for st in &blk.stmts {
            let (st_reads, st_write) = statement_effects(&st.kind);
            if !is_reach {
                if st_write.is_some_and(|w| ret_locals.contains(&w))
                    || st_reads.iter().any(|l| ret_locals.contains(l))
                {
                    return None;
                }
                continue;
            }
            if let StmtKind::Assign(
                Place::Local(dst),
                RValue::Use(Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s))),
            ) = &st.kind
                && ret_locals.contains(dst)
                && ret_locals.contains(s)
            {
                continue;
            }
            if st_reads.iter().any(|l| ret_locals.contains(l)) {
                return None;
            }
        }
        if terminator_writes(&blk.term).is_some_and(|w| ret_locals.contains(&w)) {
            return None;
        }
        if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } = &blk.term
            && place_touches_any(p, &ret_locals)
        {
            return None;
        }
        if !is_reach {
            if terminator_reads(&blk.term).iter().any(|l| ret_locals.contains(l)) {
                return None;
            }
            continue;
        }
        if !matches!(
            &blk.term,
            Term::Return(Some(Operand::Copy(Place::Local(_)) | Operand::Move(Place::Local(_))))
        ) && terminator_reads(&blk.term).iter().any(|l| ret_locals.contains(l))
        {
            return None;
        }
    }

    let op_clobbered_in_range = |bb_idx: usize, lo: usize, hi: usize, op: &Operand| -> bool {
        let Some(ol) = op.local() else {
            return false;
        };
        src.blocks[bb_idx].stmts[lo..hi]
            .iter()
            .any(|st| statement_effects(&st.kind).1 == Some(ol))
    };

    let classify_closure = |func: &str,
                            inner_op: &Operand,
                            bb: BlockId,
                            si: usize,
                            dead_clo: Option<LocalId>|
     -> FnCallArmKind {
        let adapt_bare = func.trim_start_matches('@').to_string();
        if !is_to_erased && let Some(raw_l) = inner_op.local() {
            let (erased_l, erased_copy_local) = if erased_call_defs.contains_key(&raw_l) {
                (Some(raw_l), None)
            } else if reads.get(raw_l as usize).copied() == Some(1)
                && !src.locals.iter().any(|d| d.borrows == Some(raw_l))
                && let Some(&orig_l) = copy_defs.get(&raw_l)
                && erased_call_defs.contains_key(&orig_l)
            {
                (Some(orig_l), Some(raw_l))
            } else {
                (None, None)
            };
            if let Some(el) = erased_l
                && let Some((e_pos, e_name, unk_op)) = erased_call_defs.get(&el)
                && reads.get(el as usize).copied() == Some(1)
                && e_pos.bb == bb
                && e_pos.stmt < si
                && !src.locals.iter().any(|d| d.borrows == Some(el))
                && !op_clobbered_in_range(bb as usize, e_pos.stmt + 1, si, unk_op)
                && simple_operand_ll(src, unk_op) == Some("ptr")
            {
                return FnCallArmKind::ErasedAdapted {
                    outer_adapt_bare: adapt_bare,
                    erased_bare: e_name.trim_start_matches('@').to_string(),
                    unk_op: unk_op.clone(),
                    erased_local: el,
                    erased_copy_local,
                    fallback_inner_op: inner_op.clone(),
                    dead_clo,
                };
            }
        }
        if simple_operand_ll(src, inner_op) == Some("ptr") {
            FnCallArmKind::DirectAdapter { adapt_bare, inner_op: inner_op.clone(), dead_clo }
        } else {
            FnCallArmKind::FallbackClosure
        }
    };

    let mut arms: Vec<(usize, usize, FnCallArmKind)> = Vec::new();
    let mut has_optimizable = false;
    for &bb in &reachable_order {
        let bb_idx = bb as usize;
        for (si, st) in src.blocks[bb_idx].stmts.iter().enumerate() {
            let StmtKind::Assign(Place::Local(r), rv) = &st.kind else {
                continue;
            };
            if !ret_locals.contains(r) {
                continue;
            }
            let arm = match rv {
                RValue::Use(Operand::Const(Const::Undef))
                    if bb == ENTRY
                        && !matches!(src.blocks[ENTRY as usize].term, Term::Return(_)) =>
                {
                    FnCallArmKind::InitUndef
                }
                RValue::Use(
                    Operand::Copy(Place::Local(src_l)) | Operand::Move(Place::Local(src_l)),
                ) => {
                    if ret_locals.contains(src_l) {
                        FnCallArmKind::KeepCopy
                    } else if let Some((c_pos, func, inner_op)) = closure_defs.get(src_l)
                        && reads.get(*src_l as usize).copied() == Some(1)
                        && c_pos.bb == bb
                        && c_pos.stmt < si
                        && !src.locals.iter().any(|d| d.borrows == Some(*src_l))
                        && !op_clobbered_in_range(bb_idx, c_pos.stmt + 1, si, inner_op)
                    {
                        let kind = classify_closure(func, inner_op, bb, si, Some(*src_l));
                        if matches!(
                            kind,
                            FnCallArmKind::DirectAdapter { .. }
                                | FnCallArmKind::ErasedAdapted { .. }
                        ) {
                            has_optimizable = true;
                        }
                        kind
                    } else if !is_to_erased
                        && let Some((e_pos, e_name, unk_op)) = erased_call_defs.get(src_l)
                        && reads.get(*src_l as usize).copied() == Some(1)
                        && e_pos.bb == bb
                        && e_pos.stmt < si
                        && !src.locals.iter().any(|d| d.borrows == Some(*src_l))
                        && !op_clobbered_in_range(bb_idx, e_pos.stmt + 1, si, unk_op)
                        && simple_operand_ll(src, unk_op) == Some("ptr")
                    {
                        has_optimizable = true;
                        FnCallArmKind::ErasedDirect {
                            erased_bare: e_name.trim_start_matches('@').to_string(),
                            unk_op: unk_op.clone(),
                            erased_local: Some(*src_l),
                        }
                    } else if src.locals.get(*src_l as usize).is_some_and(|d| {
                        !d.cell && !d.boxed && !d.ty.is_opt() && matches!(d.ty.inner(), Ty::Fn(_))
                    }) {
                        FnCallArmKind::DirectClosure(*src_l)
                    } else {
                        return None;
                    }
                }
                RValue::Closure {
                    func,
                    env,
                    kind: ClosureKind::Adapter | ClosureKind::Fresh,
                    ..
                } if env.len() == 1 => {
                    let kind = classify_closure(func, &env[0], bb, si, None);
                    if matches!(
                        kind,
                        FnCallArmKind::DirectAdapter { .. } | FnCallArmKind::ErasedAdapted { .. }
                    ) {
                        has_optimizable = true;
                    }
                    kind
                }
                RValue::Call { func: Callee::Static(name), args }
                    if !is_to_erased
                        && args.len() == 1
                        && erased_names.contains(name.trim_start_matches('@'))
                        && simple_operand_ll(src, &args[0]) == Some("ptr") =>
                {
                    has_optimizable = true;
                    FnCallArmKind::ErasedDirect {
                        erased_bare: name.trim_start_matches('@').to_string(),
                        unk_op: args[0].clone(),
                        erased_local: None,
                    }
                }
                RValue::SumGet { .. } | RValue::Call { .. } | RValue::Closure { .. } => {
                    FnCallArmKind::FallbackClosure
                }
                _ => return None,
            };
            arms.push((bb_idx, si, arm));
        }
    }

    if !is_to_erased && !has_optimizable {
        return None;
    }
    if arms.is_empty() && direct_fn_rets.is_empty() {
        return None;
    }

    Some(FnUnboxCallSkeleton {
        body_idx,
        param0_ty: d0.ty.clone(),
        fn_ty: src.ret.0.clone(),
        fn_ret_ty: fn_sig.ret.clone(),
        ret_locals,
        arms,
        direct_fn_rets,
    })
}

fn direct_plan_matches_call(
    plan: &DirectAdapterPlan,
    call_extra_lls: &[&'static str],
    ret_ll: &'static str,
    is_void: bool,
) -> bool {
    plan.param_lls.len() == 1 + call_extra_lls.len()
        && plan.param_lls[0] == "ptr"
        && plan.param_lls[1..].iter().zip(call_extra_lls).all(|(a, b)| a == b)
        && (is_void || plan.ret_ll == ret_ll)
}

fn erased_skeleton_matches_call(
    erased_skel: &FnUnboxCallSkeleton,
    extra_params: &[(crate::ty::Ty, crate::ty::Repr)],
    ret_ty: &crate::ty::Ty,
    ret_repr: crate::ty::Repr,
) -> bool {
    use crate::ty::{Repr, Ty};

    if erased_skel.param0_ty != Ty::Unknown {
        return false;
    }
    let ret_ll = ret_ty.ll_ret_repr(ret_repr);
    let is_void = ret_ll == "void";
    if !is_void && erased_skel.fn_ret_ty.ll_ret_repr(Repr::F64) != ret_ll {
        return false;
    }
    let Ty::Fn(erased_sig) = &erased_skel.fn_ty else {
        return false;
    };
    let expected_args = usize::from(erased_sig.this_param.is_some()) + erased_sig.params.len() + 1;
    extra_params.len() == expected_args
}

fn can_fuse_fn_unbox_call(
    skeleton: &FnUnboxCallSkeleton,
    extra_params: &[(crate::ty::Ty, crate::ty::Repr)],
    ret_ty: &crate::ty::Ty,
    ret_repr: crate::ty::Repr,
    direct_adapters: &HashMap<String, DirectAdapterPlan>,
    outer_erased_adapters: &HashMap<String, OuterErasedAdapterPlan>,
    fn_skeletons: &HashMap<String, FnUnboxCallSkeleton>,
) -> bool {
    use crate::ty::{Repr, Ty};

    let ret_ll = ret_ty.ll_ret_repr(ret_repr);
    let is_void = ret_ll == "void";
    if !is_void && skeleton.fn_ret_ty.ll_ret_repr(Repr::F64) != ret_ll {
        return false;
    }
    let Ty::Fn(fn_sig) = &skeleton.fn_ty else {
        return false;
    };
    let call_extra_lls = extra_param_call_lls(extra_params);
    let expected_args = usize::from(fn_sig.this_param.is_some()) + fn_sig.params.len() + 1;
    if call_extra_lls.len() != expected_args {
        return false;
    }
    skeleton.arms.iter().any(|(_, _, arm)| match arm {
        FnCallArmKind::DirectAdapter { adapt_bare, .. } => direct_adapters
            .get(adapt_bare)
            .is_some_and(|p| direct_plan_matches_call(p, &call_extra_lls, ret_ll, is_void)),
        FnCallArmKind::ErasedAdapted { outer_adapt_bare, erased_bare, .. } => {
            outer_erased_adapters.get(outer_adapt_bare).is_some_and(|op| {
                fn_skeletons.get(erased_bare).is_some_and(|es| {
                    erased_skeleton_matches_call(
                        es,
                        &op.erased_extra_params,
                        &op.erased_ret_ty,
                        op.erased_ret_repr,
                    )
                }) && direct_plan_matches_call(&op.direct, &call_extra_lls, ret_ll, is_void)
            }) || direct_adapters
                .get(outer_adapt_bare)
                .is_some_and(|p| direct_plan_matches_call(p, &call_extra_lls, ret_ll, is_void))
        }
        FnCallArmKind::ErasedDirect { erased_bare, .. } => fn_skeletons
            .get(erased_bare)
            .is_some_and(|es| erased_skeleton_matches_call(es, extra_params, ret_ty, ret_repr)),
        _ => false,
    })
}

#[expect(clippy::too_many_arguments)]
fn apply_fn_unbox_call(
    src: &Body,
    skeleton: &FnUnboxCallSkeleton,
    call_bare_name: &str,
    spec: &FnCallSpecKey,
    direct_adapters: &HashMap<String, DirectAdapterPlan>,
    outer_erased_adapters: &HashMap<String, OuterErasedAdapterPlan>,
    fn_skeletons: &HashMap<String, FnUnboxCallSkeleton>,
    existing_names: &HashSet<String>,
    pending_fn_calls: &mut std::collections::BTreeMap<String, FnCallSpecKey>,
    needed_direct_adapters: &mut std::collections::BTreeSet<String>,
    needed_outer_erased: &mut std::collections::BTreeMap<String, (String, String)>,
) -> Body {
    use crate::ty::{Repr, Ty};

    let mut body = src.clone();
    body.name = call_bare_name.to_string();
    body.ret = (spec.ret_ty.clone(), spec.ret_repr);
    body.small = false;
    body.cold = false;
    body.noinline = false;

    let shift = spec.extra_params.len() as LocalId;
    shift_body_locals_and_insert_params(&mut body, &spec.extra_params);
    let shift_id = |l: LocalId| if l == 0 { 0 } else { l + shift };

    let ret_ll = spec.ret_ty.ll_ret_repr(spec.ret_repr);
    let is_void = ret_ll == "void";
    let last_extra = spec.extra_params.len().saturating_sub(1);
    let call_extra_lls = extra_param_call_lls(&spec.extra_params);
    let mut call_extra_args: Vec<Operand> = Vec::with_capacity(spec.extra_params.len());
    let mut raw_param_args: Vec<Operand> = Vec::with_capacity(spec.extra_params.len());
    let mut prep_entry_stmts: Vec<Stmt> = Vec::new();
    let entry_span = body.blocks[ENTRY as usize].span;
    for (i, (ty, repr)) in spec.extra_params.iter().enumerate() {
        let param_id = 1 + i as LocalId;
        raw_param_args.push(Operand::Copy(Place::Local(param_id)));
        if i < last_extra && ty.ll_repr(*repr) == "i64" {
            let f64_tmp = body.new_temp(Ty::Num, Repr::F64);
            prep_entry_stmts.push(Stmt::new(
                StmtKind::Assign(
                    Place::Local(f64_tmp),
                    RValue::Cast {
                        op: CastOp::IntToF64,
                        val: Operand::Copy(Place::Local(param_id)),
                    },
                ),
                entry_span,
            ));
            call_extra_args.push(Operand::Copy(Place::Local(f64_tmp)));
        } else {
            call_extra_args.push(Operand::Copy(Place::Local(param_id)));
        }
    }

    let mut dead_candidates: HashSet<LocalId> = HashSet::default();
    let mut dead_erased_locals: HashSet<LocalId> = HashSet::default();
    let mut tail_bb: Vec<BlockId> = (0..body.blocks.len() as BlockId).collect();

    let split_block_with_call = |body: &mut Body,
                                 tail_bb: &mut [BlockId],
                                 bb_idx: usize,
                                 split_at: usize,
                                 func: Callee,
                                 args: Vec<Operand>,
                                 dest: Option<Place>| {
        let unwind = body.fallback_pad;
        let tail_stmts = body.blocks[bb_idx].stmts.split_off(split_at);
        let old_term = std::mem::replace(&mut body.blocks[bb_idx].term, Term::Unreachable);
        let blk_span = body.blocks[bb_idx].span;
        let cont_bb = body.new_block();
        body.blocks[cont_bb as usize].stmts = tail_stmts;
        body.blocks[cont_bb as usize].term = old_term;
        body.blocks[cont_bb as usize].span = blk_span;
        body.blocks[bb_idx].term = Term::Call { func, args, dest, ret: cont_bb, unwind };
        if tail_bb[bb_idx] == bb_idx as BlockId {
            tail_bb[bb_idx] = cont_bb;
        }
    };

    let emit_call_at = |body: &mut Body,
                        tail_bb: &mut [BlockId],
                        bb_idx: usize,
                        si: usize,
                        func: Callee,
                        args: Vec<Operand>,
                        callee_ret: (&Ty, Repr)| {
        let call_dest = if is_void {
            if callee_ret.0.ll_ret_repr(callee_ret.1) == "void" {
                None
            } else {
                Some(Place::Local(body.new_temp(callee_ret.0.clone(), callee_ret.1)))
            }
        } else if let StmtKind::Assign(p, _) = &body.blocks[bb_idx].stmts[si].kind {
            Some(p.clone())
        } else {
            None
        };
        if body.fallback_pad.is_some() {
            body.blocks[bb_idx].stmts.remove(si);
            split_block_with_call(body, tail_bb, bb_idx, si, func, args, call_dest);
        } else {
            let rv = RValue::Call { func, args };
            body.blocks[bb_idx].stmts[si].kind = match call_dest {
                Some(p) => StmtKind::Assign(p, rv),
                None => StmtKind::Eval(rv),
            };
        }
    };

    let mut order: Vec<usize> = (0..skeleton.arms.len()).collect();
    order.sort_by(|&a, &b| {
        skeleton.arms[b]
            .0
            .cmp(&skeleton.arms[a].0)
            .then_with(|| skeleton.arms[b].1.cmp(&skeleton.arms[a].1))
    });

    for arm_idx in order {
        let (bb_idx, si, ref kind) = skeleton.arms[arm_idx];
        let rewrite_fallback = |body: &mut Body, tail_bb: &mut [BlockId], bb_idx: usize, si: usize| {
            let tmp_fn = body.new_local(skeleton.fn_ty.clone(), Repr::F64, None);
            let span = body.blocks[bb_idx].stmts[si].span;
            let orig_stmt = std::mem::replace(
                &mut body.blocks[bb_idx].stmts[si],
                Stmt::new(StmtKind::StorageLive(tmp_fn), span),
            );
            let StmtKind::Assign(dest_place, orig_rv) = orig_stmt.kind else {
                body.blocks[bb_idx].stmts[si] = orig_stmt;
                return;
            };
            body.blocks[bb_idx].stmts[si] =
                Stmt::new(StmtKind::Assign(Place::Local(tmp_fn), orig_rv), span);
            let func = Callee::Closure(Operand::Copy(Place::Local(tmp_fn)));
            let args = call_extra_args.clone();
            let call_dest = if is_void {
                if skeleton.fn_ret_ty.ll_ret_repr(Repr::F64) == "void" {
                    None
                } else {
                    Some(Place::Local(body.new_temp(skeleton.fn_ret_ty.clone(), Repr::F64)))
                }
            } else {
                Some(dest_place)
            };
            if body.fallback_pad.is_some() {
                split_block_with_call(body, tail_bb, bb_idx, si + 1, func, args, call_dest);
            } else {
                let rv = RValue::Call { func, args };
                let call_stmt = match call_dest {
                    Some(p) => Stmt::new(StmtKind::Assign(p, rv), span),
                    None => Stmt::new(StmtKind::Eval(rv), span),
                };
                body.blocks[bb_idx].stmts.insert(si + 1, call_stmt);
            }
        };

        match kind {
            FnCallArmKind::KeepCopy => {
                if is_void {
                    body.blocks[bb_idx].stmts.remove(si);
                }
            }
            FnCallArmKind::InitUndef => {
                if is_void {
                    body.blocks[bb_idx].stmts.remove(si);
                } else if let Some(default_op) = default_const_for_ret(&spec.ret_ty, spec.ret_repr)
                {
                    if let StmtKind::Assign(_, rv) = &mut body.blocks[bb_idx].stmts[si].kind {
                        *rv = RValue::Use(default_op);
                    }
                } else {
                    body.blocks[bb_idx].stmts.remove(si);
                }
            }
            FnCallArmKind::DirectClosure(raw_l) => {
                let raw_ret_ty = match &src.locals[*raw_l as usize].ty {
                    Ty::Fn(s) => s.ret.clone(),
                    _ => skeleton.fn_ret_ty.clone(),
                };
                let raw_args_ok = match &src.locals[*raw_l as usize].ty {
                    Ty::Fn(s) => {
                        usize::from(s.this_param.is_some()) + s.params.len() + 1
                            == call_extra_lls.len()
                    }
                    _ => false,
                };
                if raw_args_ok && (is_void || raw_ret_ty.ll_ret_repr(Repr::F64) == ret_ll) {
                    let func = Callee::Closure(Operand::Copy(Place::Local(shift_id(*raw_l))));
                    emit_call_at(
                        &mut body,
                        &mut tail_bb,
                        bb_idx,
                        si,
                        func,
                        call_extra_args.clone(),
                        (&raw_ret_ty, Repr::F64),
                    );
                } else {
                    rewrite_fallback(&mut body, &mut tail_bb, bb_idx, si);
                }
            }
            FnCallArmKind::DirectAdapter { adapt_bare, inner_op, dead_clo } => {
                if let Some(plan) = direct_adapters.get(adapt_bare)
                    && direct_plan_matches_call(plan, &call_extra_lls, ret_ll, is_void)
                {
                    let direct_name = format!("{adapt_bare}.direct");
                    needed_direct_adapters.insert(adapt_bare.clone());
                    let mut args = Vec::with_capacity(1 + call_extra_args.len());
                    args.push(shift_operand_as_copy(inner_op, shift));
                    args.extend(call_extra_args.iter().cloned());
                    emit_call_at(
                        &mut body,
                        &mut tail_bb,
                        bb_idx,
                        si,
                        Callee::Static(direct_name),
                        args,
                        (&plan.ret_ty, plan.ret_repr),
                    );
                    if let Some(clo_l) = dead_clo {
                        dead_candidates.insert(shift_id(*clo_l));
                    }
                } else {
                    rewrite_fallback(&mut body, &mut tail_bb, bb_idx, si);
                }
            }
            FnCallArmKind::ErasedAdapted {
                outer_adapt_bare,
                erased_bare,
                unk_op,
                erased_local,
                erased_copy_local,
                fallback_inner_op,
                dead_clo,
            } => {
                if let Some(outer_plan) = outer_erased_adapters.get(outer_adapt_bare)
                    && let Some(erased_skel) = fn_skeletons.get(erased_bare)
                    && erased_skeleton_matches_call(
                        erased_skel,
                        &outer_plan.erased_extra_params,
                        &outer_plan.erased_ret_ty,
                        outer_plan.erased_ret_repr,
                    )
                    && direct_plan_matches_call(&outer_plan.direct, &call_extra_lls, ret_ll, is_void)
                {
                    let to_erased_call_name = fn_unbox_call_name(
                        erased_bare,
                        &outer_plan.erased_extra_params,
                        &outer_plan.erased_ret_ty,
                        outer_plan.erased_ret_repr,
                    );
                    let outer_erased_name =
                        outer_erased_adapter_name(outer_adapt_bare, &to_erased_call_name);
                    if !existing_names.contains(&to_erased_call_name) {
                        pending_fn_calls.entry(to_erased_call_name.clone()).or_insert_with(|| {
                            FnCallSpecKey {
                                bare_name: erased_bare.clone(),
                                extra_params: outer_plan.erased_extra_params.clone(),
                                ret_ty: outer_plan.erased_ret_ty.clone(),
                                ret_repr: outer_plan.erased_ret_repr,
                            }
                        });
                    }
                    needed_outer_erased
                        .entry(outer_erased_name.clone())
                        .or_insert_with(|| (outer_adapt_bare.clone(), to_erased_call_name));
                    let mut args = Vec::with_capacity(1 + call_extra_args.len());
                    args.push(shift_operand_as_copy(unk_op, shift));
                    args.extend(call_extra_args.iter().cloned());
                    emit_call_at(
                        &mut body,
                        &mut tail_bb,
                        bb_idx,
                        si,
                        Callee::Static(outer_erased_name),
                        args,
                        (&outer_plan.direct.ret_ty, outer_plan.direct.ret_repr),
                    );
                    dead_erased_locals.insert(shift_id(*erased_local));
                    if let Some(ec_l) = erased_copy_local {
                        dead_candidates.insert(shift_id(*ec_l));
                    }
                    if let Some(clo_l) = dead_clo {
                        dead_candidates.insert(shift_id(*clo_l));
                    }
                } else if let Some(plan) = direct_adapters.get(outer_adapt_bare)
                    && direct_plan_matches_call(plan, &call_extra_lls, ret_ll, is_void)
                {
                    let direct_name = format!("{outer_adapt_bare}.direct");
                    needed_direct_adapters.insert(outer_adapt_bare.clone());
                    let mut args = Vec::with_capacity(1 + call_extra_args.len());
                    args.push(shift_operand_as_copy(fallback_inner_op, shift));
                    args.extend(call_extra_args.iter().cloned());
                    emit_call_at(
                        &mut body,
                        &mut tail_bb,
                        bb_idx,
                        si,
                        Callee::Static(direct_name),
                        args,
                        (&plan.ret_ty, plan.ret_repr),
                    );
                    if let Some(clo_l) = dead_clo {
                        dead_candidates.insert(shift_id(*clo_l));
                    }
                } else {
                    rewrite_fallback(&mut body, &mut tail_bb, bb_idx, si);
                }
            }
            FnCallArmKind::ErasedDirect { erased_bare, unk_op, erased_local } => {
                if let Some(erased_skel) = fn_skeletons.get(erased_bare)
                    && erased_skeleton_matches_call(
                        erased_skel,
                        &spec.extra_params,
                        &spec.ret_ty,
                        spec.ret_repr,
                    )
                {
                    let to_erased_call_name = fn_unbox_call_name(
                        erased_bare,
                        &spec.extra_params,
                        &spec.ret_ty,
                        spec.ret_repr,
                    );
                    if !existing_names.contains(&to_erased_call_name) {
                        pending_fn_calls.entry(to_erased_call_name.clone()).or_insert_with(|| {
                            FnCallSpecKey {
                                bare_name: erased_bare.clone(),
                                extra_params: spec.extra_params.clone(),
                                ret_ty: spec.ret_ty.clone(),
                                ret_repr: spec.ret_repr,
                            }
                        });
                    }
                    let mut args = Vec::with_capacity(1 + raw_param_args.len());
                    args.push(shift_operand_as_copy(unk_op, shift));
                    args.extend(raw_param_args.iter().cloned());
                    emit_call_at(
                        &mut body,
                        &mut tail_bb,
                        bb_idx,
                        si,
                        Callee::Static(to_erased_call_name),
                        args,
                        (&spec.ret_ty, spec.ret_repr),
                    );
                    if let Some(el) = erased_local {
                        dead_erased_locals.insert(shift_id(*el));
                    }
                } else {
                    rewrite_fallback(&mut body, &mut tail_bb, bb_idx, si);
                }
            }
            FnCallArmKind::FallbackClosure => {
                rewrite_fallback(&mut body, &mut tail_bb, bb_idx, si);
            }
        }
    }

    if !prep_entry_stmts.is_empty() {
        body.blocks[ENTRY as usize].stmts.splice(0..0, prep_entry_stmts);
    }

    if !is_void {
        for &r in &skeleton.ret_locals {
            let sr = shift_id(r);
            if let Some(d) = body.locals.get_mut(sr as usize) {
                d.ty = spec.ret_ty.clone();
                d.repr = spec.ret_repr;
            }
        }
    }

    let mut direct_ret_bbs: HashSet<BlockId> = HashSet::default();
    for &(bb, got_l) in &skeleton.direct_fn_rets {
        let target_bb = tail_bb[bb as usize];
        direct_ret_bbs.insert(target_bb);
        let raw_ret_ty = match &src.locals[got_l as usize].ty {
            Ty::Fn(s) => s.ret.clone(),
            _ => skeleton.fn_ret_ty.clone(),
        };
        let func = Callee::Closure(Operand::Copy(Place::Local(shift_id(got_l))));
        let args = call_extra_args.clone();
        if body.fallback_pad.is_some() {
            let unwind = body.fallback_pad;
            let span = body.blocks[target_bb as usize].span;
            let ret_bb = body.new_block();
            body.blocks[ret_bb as usize].span = span;
            direct_ret_bbs.insert(ret_bb);
            if is_void {
                let dest = if raw_ret_ty.ll_ret_repr(Repr::F64) == "void" {
                    None
                } else {
                    Some(Place::Local(body.new_temp(raw_ret_ty, Repr::F64)))
                };
                body.blocks[ret_bb as usize].term = Term::Return(None);
                body.blocks[target_bb as usize].term =
                    Term::Call { func, args, dest, ret: ret_bb, unwind };
            } else {
                let ret_tmp = body.new_local(spec.ret_ty.clone(), spec.ret_repr, None);
                body.blocks[ret_bb as usize].term =
                    Term::Return(Some(Operand::Copy(Place::Local(ret_tmp))));
                body.blocks[target_bb as usize].term = Term::Call {
                    func,
                    args,
                    dest: Some(Place::Local(ret_tmp)),
                    ret: ret_bb,
                    unwind,
                };
            }
        } else {
            let call_rv = RValue::Call { func, args };
            if is_void {
                let st = if raw_ret_ty.ll_ret_repr(Repr::F64) == "void" {
                    StmtKind::Eval(call_rv)
                } else {
                    let discard = body.new_temp(raw_ret_ty, Repr::F64);
                    StmtKind::Assign(Place::Local(discard), call_rv)
                };
                let blk = &mut body.blocks[target_bb as usize];
                blk.stmts.push(Stmt::new(st, blk.span));
                blk.term = Term::Return(None);
            } else {
                let ret_tmp = body.new_local(spec.ret_ty.clone(), spec.ret_repr, None);
                let blk = &mut body.blocks[target_bb as usize];
                blk.stmts
                    .push(Stmt::new(StmtKind::Assign(Place::Local(ret_tmp), call_rv), blk.span));
                blk.term = Term::Return(Some(Operand::Copy(Place::Local(ret_tmp))));
            }
        }
    }
    if is_void {
        for (bb_idx, blk) in body.blocks.iter_mut().enumerate() {
            if !direct_ret_bbs.contains(&(bb_idx as BlockId))
                && matches!(blk.term, Term::Return(Some(_)))
            {
                blk.term = Term::Return(None);
            }
        }
    }

    if !dead_candidates.is_empty() || !dead_erased_locals.is_empty() {
        loop {
            let reads = count_local_reads(&body);
            let mut removed = false;
            for blk in &mut body.blocks {
                blk.stmts.retain(|st| {
                    if let StmtKind::Assign(Place::Local(l), rv) = &st.kind
                        && reads.get(*l as usize).copied() == Some(0)
                    {
                        if dead_candidates.contains(l)
                            && matches!(
                                rv,
                                RValue::Closure { .. } | RValue::SumGet { .. } | RValue::Use(_)
                            )
                        {
                            removed = true;
                            return false;
                        }
                        if dead_erased_locals.contains(l)
                            && matches!(
                                rv,
                                RValue::Call { func: Callee::Static(name), .. }
                                    if is_fn_to_erased_name(name.trim_start_matches('@'))
                            )
                        {
                            removed = true;
                            return false;
                        }
                    }
                    true
                });
            }
            if !removed {
                break;
            }
        }
    }

    body
}

/// Fuse single-use `f = ts.unbox.fn.N(u) -> Callee::Closure(f, args)` (and
/// direct `ts.fn.to_erased.*(u) -> Callee::Closure(f, args)`) call sites into
/// zero-allocation `ts.unbox.fn.N.call.<h>(u, args)` dispatch helpers.
///
/// Inside each synthesized `.call` helper, adapter arms bypass `RValue::Closure`
/// heap allocation by calling plain static `ts.fnadapt.*.direct` helpers (and
/// two-hop `ts.fn.to_erased.*` + outer adapter arms fuse into
/// `ts.fnadapt.*.erased.<h>` -> `ts.fn.to_erased.*.call.<h2)>`), eliminating
/// both Hop-1 and Hop-2 48-byte `TsClosure` allocations and `ts_closure_drop`s.
fn fuse_unbox_fn_calls(bodies: &mut Vec<Body>) {
    use crate::ty::{Repr, Ty};

    let existing_names: HashSet<String> =
        bodies.iter().map(|b| b.name.trim_start_matches('@').to_string()).collect();

    let mut erased_names: HashSet<String> = HashSet::default();
    for body in bodies.iter() {
        let bare = body.name.trim_start_matches('@');
        if is_fn_to_erased_name(bare) {
            erased_names.insert(bare.to_string());
        }
    }

    let mut direct_adapters: HashMap<String, DirectAdapterPlan> = HashMap::default();
    let mut outer_erased_adapters: HashMap<String, OuterErasedAdapterPlan> = HashMap::default();
    for (idx, body) in bodies.iter().enumerate() {
        let bare = body.name.trim_start_matches('@');
        if !bare.starts_with("ts.fnadapt.") || bare.ends_with(".direct") || bare.contains(".erased.")
        {
            continue;
        }
        if let Some((direct, outer_erased)) = plan_direct_adapter(body, idx) {
            direct_adapters.insert(bare.to_string(), direct);
            if let Some(outer) = outer_erased {
                outer_erased_adapters.insert(bare.to_string(), outer);
            }
        }
    }

    let mut fn_skeletons: HashMap<String, FnUnboxCallSkeleton> = HashMap::default();
    for (idx, body) in bodies.iter().enumerate() {
        let bare = body.name.trim_start_matches('@');
        let is_to_erased = is_fn_to_erased_name(bare);
        if !is_to_erased && !is_fn_unbox_name(bare) {
            continue;
        }
        if let Some(skel) = plan_fn_unbox_call_skeleton(body, idx, &erased_names, is_to_erased) {
            fn_skeletons.insert(bare.to_string(), skel);
        }
    }
    if fn_skeletons.is_empty() {
        return;
    }

    let as_copy = |op: &Operand| -> Operand {
        match op {
            Operand::Move(Place::Local(l)) => Operand::Copy(Place::Local(*l)),
            other => other.clone(),
        }
    };

    struct PendingFuse {
        w_l: LocalId,
        w_pos: MirPos,
        use_site: UnboxUseSite,
        call_name: String,
        spec: FnCallSpecKey,
        input: Operand,
        mapped_args: Vec<Operand>,
        chain_locals: Vec<LocalId>,
    }

    let mut needed_fn_calls: std::collections::BTreeMap<String, FnCallSpecKey> =
        std::collections::BTreeMap::new();

    for body in bodies.iter_mut() {
        let self_bare = body.name.trim_start_matches('@');
        if self_bare.starts_with("ts.unknown.fn_call.")
            || is_fn_unbox_name(self_bare)
            || is_fn_to_erased_name(self_bare)
        {
            continue;
        }

        let mut has_unbox = false;
        let mut has_closure = false;
        for blk in &body.blocks {
            for st in &blk.stmts {
                match &st.kind {
                    StmtKind::Assign(
                        Place::Local(_),
                        RValue::Call { func: Callee::Static(n), args },
                    ) if args.len() == 1
                        && fn_skeletons.contains_key(n.trim_start_matches('@')) =>
                    {
                        has_unbox = true;
                    }
                    StmtKind::Assign(_, RValue::Call { func: Callee::Closure(_), .. })
                    | StmtKind::Eval(RValue::Call { func: Callee::Closure(_), .. }) => {
                        has_closure = true;
                    }
                    _ => {}
                }
            }
            match &blk.term {
                Term::Call {
                    func: Callee::Static(n),
                    args,
                    dest: Some(Place::Local(_)),
                    ..
                } if args.len() == 1
                    && fn_skeletons.contains_key(n.trim_start_matches('@')) =>
                {
                    has_unbox = true;
                }
                Term::Call { func: Callee::Closure(_), .. } => {
                    has_closure = true;
                }
                _ => {}
            }
        }
        if !has_unbox || !has_closure {
            continue;
        }

        let (def_count, is_param, _) = compute_effective_defs(body);
        let mut copy_defs: HashMap<LocalId, (MirPos, LocalId)> = HashMap::default();
        let mut unbox_defs: HashMap<LocalId, (MirPos, String, Operand)> = HashMap::default();
        for (bb_idx, blk) in body.blocks.iter().enumerate() {
            let bb = bb_idx as BlockId;
            for (si, st) in blk.stmts.iter().enumerate() {
                let StmtKind::Assign(Place::Local(l), rv) = &st.kind else {
                    continue;
                };
                if is_param[*l as usize]
                    || def_count[*l as usize] != 1
                    || body.locals[*l as usize].cell
                    || body.locals[*l as usize].boxed
                    || body.locals[*l as usize].borrows.is_some()
                {
                    continue;
                }
                let pos = MirPos { bb, stmt: si };
                match rv {
                    RValue::Use(
                        Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                    )
                    | RValue::Load(Place::Local(src)) => {
                        copy_defs.insert(*l, (pos, *src));
                    }
                    RValue::Call { func: Callee::Static(name), args } if args.len() == 1 => {
                        let bare = name.trim_start_matches('@');
                        if fn_skeletons.contains_key(bare) {
                            unbox_defs.insert(*l, (pos, bare.to_string(), args[0].clone()));
                        }
                    }
                    _ => {}
                }
            }
            if let Term::Call {
                func: Callee::Static(name),
                args,
                dest: Some(Place::Local(l)),
                ..
            } = &blk.term
                && args.len() == 1
                && !is_param[*l as usize]
                && def_count[*l as usize] == 1
                && !body.locals[*l as usize].cell
                && !body.locals[*l as usize].boxed
                && body.locals[*l as usize].borrows.is_none()
            {
                let bare = name.trim_start_matches('@');
                if fn_skeletons.contains_key(bare) {
                    unbox_defs.insert(
                        *l,
                        (MirPos { bb, stmt: usize::MAX }, bare.to_string(), args[0].clone()),
                    );
                }
            }
        }
        if unbox_defs.is_empty() {
            continue;
        }

        let reads = count_local_reads(body);
        let preds = body.predecessors();
        let mut claimed: HashSet<LocalId> = HashSet::default();
        let mut pending: Vec<PendingFuse> = Vec::new();

        let try_resolve = |callee: &Operand,
                           args: &[Operand],
                           dest: Option<&Place>,
                           use_site: UnboxUseSite,
                           use_pos: MirPos,
                           claimed: &HashSet<LocalId>|
         -> Option<(LocalId, PendingFuse)> {
            let arg_l = match callee {
                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
                _ => return None,
            };
            let mut chain: Vec<(LocalId, MirPos)> = Vec::new();
            let mut cur = arg_l;
            let mut seen: HashSet<LocalId> = HashSet::default();
            for _ in 0..16 {
                if !seen.insert(cur) {
                    return None;
                }
                if unbox_defs.contains_key(&cur) {
                    break;
                }
                let &(c_pos, src) = copy_defs.get(&cur)?;
                chain.push((cur, c_pos));
                cur = src;
            }
            let (w_pos, bare, input) = unbox_defs.get(&cur)?;
            if claimed.contains(&cur) {
                return None;
            }
            let skeleton = fn_skeletons.get(bare)?;
            let input_ok = match input {
                Operand::Const(Const::Undef) => skeleton.param0_ty == Ty::Unknown,
                Operand::Copy(Place::Local(ul)) | Operand::Move(Place::Local(ul)) => {
                    body.locals.get(*ul as usize).is_some_and(|d| {
                        let same_ty = d.ty == skeleton.param0_ty;
                        !d.cell && !d.boxed && same_ty && body.repr_of(*ul) == Repr::F64
                    })
                }
                _ => false,
            };
            if !input_ok {
                return None;
            }

            let (extra_params, mapped_args, ret_ty, ret_repr) =
                extract_bound_call_sig(body, args, dest)?;
            if !can_fuse_fn_unbox_call(
                skeleton,
                &extra_params,
                &ret_ty,
                ret_repr,
                &direct_adapters,
                &outer_erased_adapters,
                &fn_skeletons,
            ) {
                return None;
            }

            let mut chain_set: HashSet<LocalId> = HashSet::default();
            chain_set.insert(cur);
            for &(cl, _) in &chain {
                chain_set.insert(cl);
            }
            if args.iter().any(|a| operand_reads_any(a, &chain_set))
                || dest.is_some_and(|p| place_touches_any(p, &chain_set))
            {
                return None;
            }
            let input_local = match input {
                Operand::Const(_) => None,
                Operand::Copy(Place::Local(ul)) | Operand::Move(Place::Local(ul)) => {
                    if chain_set.contains(ul) {
                        return None;
                    }
                    Some(*ul)
                }
                _ => return None,
            };

            let w_pos = *w_pos;
            let mut prev = w_pos;
            for &(_, c_pos) in chain.iter().rev() {
                if !cfg_dominates(body, prev, c_pos)
                    || clobbers_between(body, c_pos, use_pos, c_pos, w_pos)
                {
                    return None;
                }
                prev = c_pos;
            }
            if !cfg_dominates(body, prev, use_pos) {
                return None;
            }

            let path = verify_unbox_to_bound_path(
                body,
                &preds,
                w_pos,
                use_pos,
                &chain_set,
                input_local,
            )?;
            if !path.req_recv_stmts.is_empty() || !path.req_recv_terms.is_empty() {
                return None;
            }
            for &l in &chain_set {
                if reads.get(l as usize).copied() != Some(1) {
                    return None;
                }
            }

            let call_name = fn_unbox_call_name(bare, &extra_params, &ret_ty, ret_repr);
            let spec = FnCallSpecKey {
                bare_name: bare.clone(),
                extra_params,
                ret_ty,
                ret_repr,
            };
            let chain_locals: Vec<LocalId> = chain.into_iter().map(|(cl, _)| cl).collect();
            Some((
                cur,
                PendingFuse {
                    w_l: cur,
                    w_pos,
                    use_site,
                    call_name,
                    spec,
                    input: as_copy(input),
                    mapped_args: mapped_args.iter().map(as_copy).collect(),
                    chain_locals,
                },
            ))
        };

        for (bb_idx, blk) in body.blocks.iter().enumerate() {
            let bb = bb_idx as BlockId;
            for (si, st) in blk.stmts.iter().enumerate() {
                let use_pos = MirPos { bb, stmt: si };
                let found = match &st.kind {
                    StmtKind::Assign(dest, RValue::Call { func: Callee::Closure(op), args }) => {
                        try_resolve(
                            op,
                            args,
                            Some(dest),
                            UnboxUseSite::Assign(bb_idx, si),
                            use_pos,
                            &claimed,
                        )
                    }
                    StmtKind::Eval(RValue::Call { func: Callee::Closure(op), args }) => {
                        try_resolve(
                            op,
                            args,
                            None,
                            UnboxUseSite::Eval(bb_idx, si),
                            use_pos,
                            &claimed,
                        )
                    }
                    _ => None,
                };
                if let Some((w_l, item)) = found {
                    claimed.insert(w_l);
                    pending.push(item);
                }
            }
            if let Term::Call { func: Callee::Closure(op), args, dest, .. } = &blk.term {
                let use_pos = MirPos { bb, stmt: usize::MAX };
                if let Some((w_l, item)) = try_resolve(
                    op,
                    args,
                    dest.as_ref(),
                    UnboxUseSite::Term(bb_idx),
                    use_pos,
                    &claimed,
                ) {
                    claimed.insert(w_l);
                    pending.push(item);
                }
            }
        }

        if pending.is_empty() {
            continue;
        }

        let mut prune_candidates: HashSet<LocalId> = HashSet::default();
        for item in &pending {
            if item.w_pos.stmt == usize::MAX {
                if let Term::Call { ret, .. } = body.blocks[item.w_pos.bb as usize].term {
                    body.blocks[item.w_pos.bb as usize].term = Term::Goto(ret);
                }
            } else {
                body.blocks[item.w_pos.bb as usize].stmts[item.w_pos.stmt].kind = StmtKind::Assign(
                    Place::Local(item.w_l),
                    RValue::Use(Operand::Const(Const::Undef)),
                );
                prune_candidates.insert(item.w_l);
            }
            prune_candidates.extend(item.chain_locals.iter().copied());
        }

        for item in pending {
            let mut new_args = Vec::with_capacity(1 + item.mapped_args.len());
            new_args.push(item.input);
            new_args.extend(item.mapped_args);
            match item.use_site {
                UnboxUseSite::Assign(bb_idx, si) => {
                    if let StmtKind::Assign(_, rv) = &mut body.blocks[bb_idx].stmts[si].kind {
                        *rv = RValue::Call {
                            func: Callee::Static(item.call_name.clone()),
                            args: new_args,
                        };
                    }
                }
                UnboxUseSite::Eval(bb_idx, si) => {
                    body.blocks[bb_idx].stmts[si].kind = StmtKind::Eval(RValue::Call {
                        func: Callee::Static(item.call_name.clone()),
                        args: new_args,
                    });
                }
                UnboxUseSite::Term(bb_idx) => {
                    if let Term::Call { func, args, .. } = &mut body.blocks[bb_idx].term {
                        *func = Callee::Static(item.call_name.clone());
                        *args = new_args;
                    }
                }
            }
            if !existing_names.contains(&item.call_name) {
                needed_fn_calls.entry(item.call_name).or_insert(item.spec);
            }
        }

        if !prune_candidates.is_empty() {
            loop {
                let reads = count_local_reads(body);
                let mut removed = false;
                for blk in &mut body.blocks {
                    blk.stmts.retain(|st| {
                        if let StmtKind::Assign(
                            Place::Local(l),
                            RValue::Use(_) | RValue::Load(Place::Local(_)),
                        ) = &st.kind
                            && prune_candidates.contains(l)
                            && reads.get(*l as usize).copied() == Some(0)
                        {
                            removed = true;
                            return false;
                        }
                        true
                    });
                }
                if !removed {
                    break;
                }
            }
        }
    }

    if needed_fn_calls.is_empty() {
        return;
    }

    let mut pending_fn_calls = needed_fn_calls;
    let mut done_fn_calls: HashSet<String> = HashSet::default();
    let mut needed_direct_adapters: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();
    let mut needed_outer_erased: std::collections::BTreeMap<String, (String, String)> =
        std::collections::BTreeMap::new();
    let mut synthesized: Vec<Body> = Vec::new();

    while !pending_fn_calls.is_empty() {
        let batch = std::mem::take(&mut pending_fn_calls);
        for (call_name, spec) in batch {
            if !done_fn_calls.insert(call_name.clone()) || existing_names.contains(&call_name) {
                continue;
            }
            if let Some(skeleton) = fn_skeletons.get(&spec.bare_name) {
                let synth = apply_fn_unbox_call(
                    &bodies[skeleton.body_idx],
                    skeleton,
                    &call_name,
                    &spec,
                    &direct_adapters,
                    &outer_erased_adapters,
                    &fn_skeletons,
                    &existing_names,
                    &mut pending_fn_calls,
                    &mut needed_direct_adapters,
                    &mut needed_outer_erased,
                );
                synthesized.push(synth);
            }
        }
    }

    for adapt_bare in needed_direct_adapters {
        let direct_name = format!("{adapt_bare}.direct");
        if !existing_names.contains(&direct_name)
            && let Some(plan) = direct_adapters.get(&adapt_bare)
        {
            synthesized.push(synthesize_direct_adapter(&bodies[plan.body_idx], plan, direct_name));
        }
    }

    for (outer_erased_name, (outer_adapt_bare, to_erased_call_name)) in needed_outer_erased {
        if !existing_names.contains(&outer_erased_name)
            && let Some(plan) = outer_erased_adapters.get(&outer_adapt_bare)
        {
            synthesized.push(synthesize_outer_erased_adapter(
                &bodies[plan.direct.body_idx],
                plan,
                outer_erased_name,
                to_erased_call_name,
            ));
        }
    }

    bodies.extend(synthesized);
}

struct UnknownSumTagPlan {
    ret_locals: HashSet<LocalId>,
    tag_rewrites: Vec<(usize, usize, i64)>,
    ret_const_rewrites: Vec<usize>,
    dead_seeds: HashSet<LocalId>,
}

fn is_pure_dead_rvalue(rv: &RValue) -> bool {
    matches!(
        rv,
        RValue::Use(_)
            | RValue::Cast { .. }
            | RValue::Box(_, _)
            | RValue::Unbox(_, _)
            | RValue::ToBits(_)
            | RValue::FromBits(_, _)
            | RValue::IfaceNew { .. }
            | RValue::Recast { .. }
            | RValue::SumNew { .. }
            | RValue::SumRetag { .. }
            | RValue::SumGet { .. }
            | RValue::Object { .. }
            | RValue::Call {
                func: Callee::Runtime(
                    "ts_obj_dup"
                        | "ts_str_dup"
                        | "ts_iface_dup"
                        | "ts_unknown_dup"
                        | "ts_iface_value"
                ),
                ..
            }
    )
}

fn plan_unknown_sum_tag(src: &Body) -> Option<UnknownSumTagPlan> {
    use crate::ty::{SumSlot, Ty};

    let bare = src.name.trim_start_matches('@');
    if !bare.starts_with("ts.unknown.sum.") || bare.ends_with(".tag") {
        return None;
    }
    if src.params.len() != 1
        || src.self_class.is_some()
        || src.env_shape.is_some()
        || src.is_async
        || src.is_generator
        || src.is_entry
        || src.is_worker
        || src.is_teardown
        || src.returns_bits
        || src.coroutine.is_some()
        || src.blocks.iter().any(|b| b.catches)
    {
        return None;
    }
    let p0 = src.params[0];
    if !src
        .locals
        .get(p0 as usize)
        .is_some_and(|d| d.ty == Ty::Unknown && !d.cell && !d.boxed)
    {
        return None;
    }
    if !matches!(src.ret.0.inner(), Ty::Sum(_)) || src.ret.0.ll_ret_repr(src.ret.1) != "ptr" {
        return None;
    }

    let valid_ret_local = |l: LocalId| {
        l != p0
            && src.locals.get(l as usize).is_some_and(|d| {
                !d.cell
                    && !d.boxed
                    && d.borrows.is_none()
                    && d.region.is_none()
                    && d.drop_flag.is_none()
                    && d.ty == src.ret.0
            })
    };

    let mut ret_locals: HashSet<LocalId> = HashSet::default();
    let mut ret_const_rewrites: Vec<usize> = Vec::new();
    for (bb_idx, blk) in src.blocks.iter().enumerate() {
        if let Term::Return(ret_op) = &blk.term {
            match ret_op {
                Some(Operand::Const(Const::Undef | Const::Null)) => {
                    ret_const_rewrites.push(bb_idx);
                }
                Some(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)))
                    if valid_ret_local(*l) =>
                {
                    ret_locals.insert(*l);
                }
                _ => return None,
            }
        }
    }

    loop {
        let mut added: Vec<LocalId> = Vec::new();
        for blk in &src.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(
                    Place::Local(d),
                    RValue::Use(Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s))),
                ) = &st.kind
                    && ret_locals.contains(d)
                    && !ret_locals.contains(s)
                {
                    if !valid_ret_local(*s) {
                        return None;
                    }
                    added.push(*s);
                }
            }
        }
        if added.is_empty() {
            break;
        }
        ret_locals.extend(added);
    }

    for d in &src.locals {
        if d.borrows.is_some_and(|b| ret_locals.contains(&b))
            || d.region.is_some_and(|r| ret_locals.contains(&r))
            || d.drop_flag.is_some_and(|f| ret_locals.contains(&f))
        {
            return None;
        }
    }

    let mut tag_rewrites: Vec<(usize, usize, i64)> = Vec::new();
    let mut dead_seeds: HashSet<LocalId> = HashSet::default();
    for (bb_idx, blk) in src.blocks.iter().enumerate() {
        for (si, st) in blk.stmts.iter().enumerate() {
            match &st.kind {
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                StmtKind::Assign(Place::Local(d), rv) if ret_locals.contains(d) => match rv {
                    RValue::SumNew { tag, slot, .. } => {
                        let (reads, _) = statement_effects(&st.kind);
                        if reads.iter().any(|r| ret_locals.contains(r)) {
                            return None;
                        }
                        dead_seeds.extend(reads);
                        let tag_val = if matches!(slot, SumSlot::Null) { 0 } else { i64::from(*tag) };
                        tag_rewrites.push((bb_idx, si, tag_val));
                    }
                    RValue::Use(Operand::Const(Const::Undef | Const::Null)) => {
                        tag_rewrites.push((bb_idx, si, 0));
                    }
                    RValue::Use(Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)))
                        if ret_locals.contains(s) => {}
                    _ => return None,
                },
                _ => {
                    if let StmtKind::Assign(p, _) = &st.kind
                        && place_touches_any(p, &ret_locals)
                    {
                        return None;
                    }
                    let (reads, write) = statement_effects(&st.kind);
                    if write.is_some_and(|w| ret_locals.contains(&w))
                        || reads.iter().any(|r| ret_locals.contains(r))
                    {
                        return None;
                    }
                }
            }
        }
        if !matches!(blk.term, Term::Return(_)) {
            if terminator_writes(&blk.term).is_some_and(|w| ret_locals.contains(&w))
                || terminator_reads(&blk.term).iter().any(|r| ret_locals.contains(r))
            {
                return None;
            }
            if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } = &blk.term
                && place_touches_any(p, &ret_locals)
            {
                return None;
            }
        }
    }

    if tag_rewrites.is_empty() && ret_const_rewrites.is_empty() {
        return None;
    }

    Some(UnknownSumTagPlan { ret_locals, tag_rewrites, ret_const_rewrites, dead_seeds })
}

fn apply_unknown_sum_tag(src: &Body, plan: UnknownSumTagPlan, tag_name: String) -> Body {
    use crate::ty::{Repr, Ty};

    let mut out = src.clone();
    out.name = tag_name;
    out.ret = (Ty::Num, Repr::Int);
    for l in &plan.ret_locals {
        if let Some(d) = out.locals.get_mut(*l as usize) {
            d.ty = Ty::Num;
            d.repr = Repr::Int;
        }
    }
    for (bb, si, tag_val) in plan.tag_rewrites {
        if let StmtKind::Assign(_, rv) = &mut out.blocks[bb].stmts[si].kind {
            *rv = RValue::Use(Operand::Const(Const::Int(tag_val)));
        }
    }
    for bb in plan.ret_const_rewrites {
        out.blocks[bb].term = Term::Return(Some(Operand::Const(Const::Int(0))));
    }

    let params: HashSet<LocalId> = out.params.iter().copied().collect();
    let mut meta_refs: HashSet<LocalId> = HashSet::default();
    for d in &out.locals {
        if let Some(b) = d.borrows {
            meta_refs.insert(b);
        }
        if let Some(r) = d.region {
            meta_refs.insert(r);
        }
        if let Some(f) = d.drop_flag {
            meta_refs.insert(f);
        }
    }
    let mut dead_candidates = plan.dead_seeds;
    for _ in 0..16 {
        if dead_candidates.is_empty() {
            break;
        }
        let reads = count_local_reads(&out);
        let mut removed = false;
        let mut next_candidates: HashSet<LocalId> = HashSet::default();
        for bb_idx in 0..out.blocks.len() {
            let term_drop_target = match &out.blocks[bb_idx].term {
                Term::Call {
                    func:
                        Callee::Runtime(
                            "ts_obj_dup"
                            | "ts_str_dup"
                            | "ts_iface_dup"
                            | "ts_unknown_dup"
                            | "ts_iface_value",
                        ),
                    dest: Some(Place::Local(l)),
                    ret,
                    unwind,
                    ..
                } if dead_candidates.contains(l)
                    && !params.contains(l)
                    && !meta_refs.contains(l)
                    && out.locals.get(*l as usize).is_some_and(|d| !d.cell && !d.boxed)
                    && reads.get(*l as usize).copied() == Some(0)
                    && unwind.is_none_or(|pad| {
                        out.blocks
                            .get(pad as usize)
                            .is_some_and(|b| b.stmts.is_empty() && matches!(b.term, Term::Resume))
                    }) =>
                {
                    Some(*ret)
                }
                _ => None,
            };
            if let Some(ret) = term_drop_target {
                next_candidates.extend(terminator_reads(&out.blocks[bb_idx].term));
                out.blocks[bb_idx].term = Term::Goto(ret);
                removed = true;
            }
            let locals = &out.locals;
            out.blocks[bb_idx].stmts.retain(|st| {
                if let StmtKind::Assign(Place::Local(l), rv) = &st.kind
                    && dead_candidates.contains(l)
                    && !params.contains(l)
                    && !meta_refs.contains(l)
                    && locals.get(*l as usize).is_some_and(|d| !d.cell && !d.boxed)
                    && reads.get(*l as usize).copied() == Some(0)
                    && is_pure_dead_rvalue(rv)
                {
                    let (r, _) = statement_effects(&st.kind);
                    next_candidates.extend(r);
                    removed = true;
                    return false;
                }
                true
            });
        }
        dead_candidates.extend(next_candidates);
        if !removed {
            break;
        }
    }

    out
}

/// Specialize tag-only `ts.unknown.sum.*` calls to `ts.unknown.sum.*.tag(u) -> i64`.
///
/// Avoids heap allocations (`IfaceNew`, `SumNew`) on matching arms when a
/// caller only inspects `RValue::SumTag`, while preserving cast failure paths.
fn elide_tag_only_unknown_sum(bodies: &mut Vec<Body>) {
    use crate::ty::{Repr, Ty};

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum SumCallDef {
        Stmt(usize, usize),
        Term(usize),
    }

    let mut existing_tag_helpers: HashSet<String> = HashSet::default();
    for body in bodies.iter() {
        let bare = body.name.trim_start_matches('@');
        if let Some(base) = bare.strip_suffix(".tag")
            && base.starts_with("ts.unknown.sum.")
            && body.params.len() == 1
            && body
                .locals
                .get(body.params[0] as usize)
                .is_some_and(|d| d.ty == Ty::Unknown && !d.cell && !d.boxed)
            && body.ret == (Ty::Num, Repr::Int)
        {
            existing_tag_helpers.insert(base.to_string());
        }
    }

    let mut tag_plans: HashMap<String, (usize, UnknownSumTagPlan)> = HashMap::default();
    for (idx, body) in bodies.iter().enumerate() {
        let bare = body.name.trim_start_matches('@');
        if existing_tag_helpers.contains(bare) {
            continue;
        }
        if let Some(plan) = plan_unknown_sum_tag(body) {
            tag_plans.insert(bare.to_string(), (idx, plan));
        }
    }
    if tag_plans.is_empty() && existing_tag_helpers.is_empty() {
        return;
    }

    let can_specialize =
        |bare: &str| tag_plans.contains_key(bare) || existing_tag_helpers.contains(bare);
    let mut needed_tags: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

    for body in bodies.iter_mut() {
        let body_bare = body.name.trim_start_matches('@');
        if body_bare.starts_with("ts.unknown.sum.") {
            continue;
        }

        let mut has_sum_call = false;
        let mut has_sum_tag = false;
        for blk in &body.blocks {
            for st in &blk.stmts {
                match &st.kind {
                    StmtKind::Assign(_, RValue::SumTag(_)) => has_sum_tag = true,
                    StmtKind::Assign(
                        Place::Local(_),
                        RValue::Call { func: Callee::Static(name), args },
                    ) if args.len() == 1 && can_specialize(name.trim_start_matches('@')) => {
                        has_sum_call = true;
                    }
                    _ => {}
                }
            }
            if let Term::Call {
                func: Callee::Static(name),
                args,
                dest: Some(Place::Local(_)),
                ..
            } = &blk.term
                && args.len() == 1
                && can_specialize(name.trim_start_matches('@'))
            {
                has_sum_call = true;
            }
        }
        if !has_sum_call || !has_sum_tag {
            continue;
        }

        let (def_count, is_param, _) = compute_effective_defs(body);
        let mut meta_refs: HashSet<LocalId> = HashSet::default();
        for d in &body.locals {
            if let Some(b) = d.borrows {
                meta_refs.insert(b);
            }
            if let Some(r) = d.region {
                meta_refs.insert(r);
            }
            if let Some(f) = d.drop_flag {
                meta_refs.insert(f);
            }
        }

        let mut candidates: Vec<(LocalId, SumCallDef, String)> = Vec::new();
        let mut copy_targets: HashMap<LocalId, Vec<LocalId>> = HashMap::default();
        {
            let eligible_local = |l: LocalId| -> bool {
                let idx = l as usize;
                !is_param.get(idx).copied().unwrap_or(true)
                    && def_count.get(idx).copied() == Some(1)
                    && !meta_refs.contains(&l)
                    && body.locals.get(idx).is_some_and(|d| {
                        !d.cell
                            && !d.boxed
                            && d.borrows.is_none()
                            && d.region.is_none()
                            && d.drop_flag.is_none()
                    })
            };

            for (bb_idx, blk) in body.blocks.iter().enumerate() {
                for (si, st) in blk.stmts.iter().enumerate() {
                    match &st.kind {
                        StmtKind::Assign(
                            Place::Local(s),
                            RValue::Call { func: Callee::Static(name), args },
                        ) if args.len() == 1 && eligible_local(*s) => {
                            let bare = name.trim_start_matches('@');
                            if can_specialize(bare) {
                                candidates.push((
                                    *s,
                                    SumCallDef::Stmt(bb_idx, si),
                                    bare.to_string(),
                                ));
                            }
                        }
                        StmtKind::Assign(
                            Place::Local(d),
                            RValue::Use(
                                Operand::Copy(Place::Local(src))
                                | Operand::Move(Place::Local(src)),
                            ),
                        ) if eligible_local(*d)
                            && body.locals[*d as usize].ty == body.locals[*src as usize].ty =>
                        {
                            copy_targets.entry(*src).or_default().push(*d);
                        }
                        _ => {}
                    }
                }
                if let Term::Call {
                    func: Callee::Static(name),
                    args,
                    dest: Some(Place::Local(s)),
                    ..
                } = &blk.term
                    && args.len() == 1
                    && eligible_local(*s)
                {
                    let bare = name.trim_start_matches('@');
                    if can_specialize(bare) {
                        candidates.push((*s, SumCallDef::Term(bb_idx), bare.to_string()));
                    }
                }
            }
        }

        for (s, def_site, bare) in candidates {
            let mut group: HashSet<LocalId> = HashSet::default();
            let mut work: Vec<LocalId> = vec![s];
            group.insert(s);
            while let Some(cur) = work.pop() {
                if let Some(nexts) = copy_targets.get(&cur) {
                    for &n in nexts {
                        if group.insert(n) {
                            work.push(n);
                        }
                    }
                }
            }

            let mut sum_tag_sites: Vec<(usize, usize, LocalId)> = Vec::new();
            let mut undef_init_sites: Vec<(usize, usize)> = Vec::new();
            let mut ok = true;

            for (bb_idx, blk) in body.blocks.iter().enumerate() {
                for (si, st) in blk.stmts.iter().enumerate() {
                    if matches!(st.kind, StmtKind::StorageLive(_) | StmtKind::StorageDead(_)) {
                        continue;
                    }
                    if def_site == SumCallDef::Stmt(bb_idx, si) {
                        let (reads, _) = statement_effects(&st.kind);
                        if reads.iter().any(|r| group.contains(r)) {
                            ok = false;
                            break;
                        }
                        continue;
                    }
                    match &st.kind {
                        StmtKind::Assign(
                            Place::Local(d),
                            RValue::Use(Operand::Const(Const::Undef)),
                        ) if bb_idx == ENTRY as usize && group.contains(d) => {
                            undef_init_sites.push((bb_idx, si));
                        }
                        StmtKind::Assign(
                            Place::Local(d),
                            RValue::Use(
                                Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                            ),
                        ) if group.contains(d) && group.contains(src) => {}
                        StmtKind::Assign(
                            Place::Local(dst),
                            RValue::SumTag(
                                Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m)),
                            ),
                        ) if group.contains(m) && !group.contains(dst) => {
                            if body
                                .locals
                                .get(*dst as usize)
                                .is_some_and(|dd| dd.ty.is_num() && body.repr_of(*dst) == Repr::Int)
                            {
                                sum_tag_sites.push((bb_idx, si, *m));
                            } else {
                                ok = false;
                                break;
                            }
                        }
                        _ => {
                            if let StmtKind::Assign(p, _) = &st.kind
                                && place_touches_any(p, &group)
                            {
                                ok = false;
                                break;
                            }
                            let (reads, write) = statement_effects(&st.kind);
                            if write.is_some_and(|w| group.contains(&w))
                                || reads.iter().any(|r| group.contains(r))
                            {
                                ok = false;
                                break;
                            }
                        }
                    }
                }
                if !ok {
                    break;
                }
                if def_site == SumCallDef::Term(bb_idx) {
                    if terminator_reads(&blk.term).iter().any(|r| group.contains(r)) {
                        ok = false;
                        break;
                    }
                } else {
                    if terminator_writes(&blk.term).is_some_and(|w| group.contains(&w))
                        || terminator_reads(&blk.term).iter().any(|r| group.contains(r))
                    {
                        ok = false;
                        break;
                    }
                    if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } =
                        &blk.term
                        && place_touches_any(p, &group)
                    {
                        ok = false;
                        break;
                    }
                }
            }

            if !ok || sum_tag_sites.is_empty() {
                continue;
            }

            for m in &group {
                if let Some(d) = body.locals.get_mut(*m as usize) {
                    d.ty = Ty::Num;
                    d.repr = Repr::Int;
                }
            }
            match def_site {
                SumCallDef::Stmt(bb, si) => {
                    if let StmtKind::Assign(
                        _,
                        RValue::Call { func: Callee::Static(name), .. },
                    ) = &mut body.blocks[bb].stmts[si].kind
                    {
                        *name = format!("{name}.tag");
                    }
                }
                SumCallDef::Term(bb) => {
                    if let Term::Call { func: Callee::Static(name), .. } =
                        &mut body.blocks[bb].term
                    {
                        *name = format!("{name}.tag");
                    }
                }
            }
            for (bb, si) in undef_init_sites {
                if let StmtKind::Assign(_, rv) = &mut body.blocks[bb].stmts[si].kind {
                    *rv = RValue::Use(Operand::Const(Const::Int(0)));
                }
            }
            for (bb, si, m) in sum_tag_sites {
                if let StmtKind::Assign(_, rv) = &mut body.blocks[bb].stmts[si].kind {
                    *rv = RValue::Use(Operand::Copy(Place::Local(m)));
                }
            }
            needed_tags.insert(bare);
        }
    }

    for bare in needed_tags {
        if !existing_tag_helpers.contains(&bare)
            && let Some((body_idx, plan)) = tag_plans.remove(&bare)
        {
            let synthesized = apply_unknown_sum_tag(&bodies[body_idx], plan, format!("{bare}.tag"));
            bodies.push(synthesized);
        }
    }
}

/// Unfold trivial `ts.convert.*` forwarding trampolines across all bodies so
/// downstream passes (`elide_iface_value`, `guard_cross_view_unbox_calls`,
/// `fuse_unbox_fn_calls`) see direct `ts.unbox.view.*` / `ts.unbox.fn.*`
/// targets even when the converter wrapper is marked `body.small = true`.
fn unfold_trivial_convert_trampolines(bodies: &mut [Body]) {
    let name_to_idx: HashMap<&str, usize> = bodies
        .iter()
        .enumerate()
        .map(|(i, b)| (b.name.trim_start_matches('@'), i))
        .collect();

    let pad_is_pure_resume = |body: &Body, pad: BlockId| -> bool {
        let Some(blk) = body.blocks.get(pad as usize) else {
            return false;
        };
        !blk.catches
            && matches!(blk.term, Term::Resume)
            && blk
                .stmts
                .iter()
                .all(|st| matches!(st.kind, StmtKind::StorageLive(_) | StmtKind::StorageDead(_)))
    };

    let mut direct: HashMap<String, String> = HashMap::default();

    for body in bodies.iter() {
        let bare = body.name.trim_start_matches('@');
        if !bare.starts_with("ts.convert.")
            || body.is_async
            || body.is_generator
            || body.coroutine.is_some()
            || body.is_entry
            || body.is_worker
            || body.is_teardown
            || body.returns_bits
            || body.env_shape.is_some()
            || body.argc.is_some()
            || body.blocks.is_empty()
        {
            continue;
        }
        if body.params.iter().any(|&p| {
            body.locals
                .get(p as usize)
                .is_none_or(|d| d.cell || d.boxed)
        }) {
            continue;
        }

        let Some(entry_blk) = body.blocks.get(ENTRY as usize) else {
            continue;
        };
        if entry_blk.catches {
            continue;
        }

        let mut copies: HashMap<LocalId, LocalId> = HashMap::default();
        let mut call_info: Option<(String, Option<LocalId>)> = None;
        let mut valid = true;

        let args_match_params = |args: &[Operand], copies: &HashMap<LocalId, LocalId>| -> bool {
            if args.len() != body.params.len() {
                return false;
            }
            args.iter().zip(&body.params).all(|(arg, &param)| {
                matches!(
                    arg,
                    Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))
                        if copies.get(l).copied().unwrap_or(*l) == param
                )
            })
        };

        for st in &entry_blk.stmts {
            match &st.kind {
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                StmtKind::Assign(
                    Place::Local(dst),
                    RValue::Use(
                        Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                    )
                    | RValue::Load(Place::Local(src)),
                ) => {
                    let (Some(dd), Some(sd)) = (
                        body.locals.get(*dst as usize),
                        body.locals.get(*src as usize),
                    ) else {
                        valid = false;
                        break;
                    };
                    if dd.cell
                        || dd.boxed
                        || sd.cell
                        || sd.boxed
                        || dd.ty != sd.ty
                        || dd.repr != sd.repr
                        || body.params.contains(dst)
                        || call_info.as_ref().is_some_and(|(_, cd)| *cd == Some(*dst))
                    {
                        valid = false;
                        break;
                    }
                    let root = copies.get(src).copied().unwrap_or(*src);
                    copies.insert(*dst, root);
                }
                StmtKind::Assign(
                    Place::Local(dst),
                    RValue::Call { func: Callee::Static(target), args },
                ) if call_info.is_none() => {
                    let Some(dd) = body.locals.get(*dst as usize) else {
                        valid = false;
                        break;
                    };
                    if dd.cell
                        || dd.boxed
                        || dd.ty != body.ret.0
                        || dd.repr != body.ret.1
                        || body.params.contains(dst)
                        || !args_match_params(args, &copies)
                    {
                        valid = false;
                        break;
                    }
                    copies.remove(dst);
                    copies.retain(|_, v| *v != *dst);
                    call_info = Some((target.trim_start_matches('@').to_string(), Some(*dst)));
                }
                StmtKind::Eval(RValue::Call { func: Callee::Static(target), args })
                    if call_info.is_none() && body.ret.0 == crate::ty::Ty::Void =>
                {
                    if !args_match_params(args, &copies) {
                        valid = false;
                        break;
                    }
                    call_info = Some((target.trim_start_matches('@').to_string(), None));
                }
                _ => {
                    valid = false;
                    break;
                }
            }
        }
        if !valid {
            continue;
        }

        let check_return_op =
            |ret_op: &Option<Operand>,
             call_dest: Option<LocalId>,
             copies: &HashMap<LocalId, LocalId>|
             -> bool {
                match (call_dest, ret_op) {
                    (
                        Some(cd),
                        Some(Operand::Copy(Place::Local(rl)) | Operand::Move(Place::Local(rl))),
                    ) => copies.get(rl).copied().unwrap_or(*rl) == cd,
                    (None, None) => body.ret.0 == crate::ty::Ty::Void,
                    _ => false,
                }
            };

        let check_ret_block =
            |ret_bb: BlockId,
             call_dest: Option<LocalId>,
             mut copies: HashMap<LocalId, LocalId>|
             -> bool {
                if ret_bb == ENTRY {
                    return false;
                }
                let Some(blk) = body.blocks.get(ret_bb as usize) else {
                    return false;
                };
                if blk.catches {
                    return false;
                }
                for st in &blk.stmts {
                    match &st.kind {
                        StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                        StmtKind::Assign(
                            Place::Local(dst),
                            RValue::Use(
                                Operand::Copy(Place::Local(src))
                                | Operand::Move(Place::Local(src)),
                            )
                            | RValue::Load(Place::Local(src)),
                        ) => {
                            let (Some(dd), Some(sd)) = (
                                body.locals.get(*dst as usize),
                                body.locals.get(*src as usize),
                            ) else {
                                return false;
                            };
                            if dd.cell
                                || dd.boxed
                                || sd.cell
                                || sd.boxed
                                || dd.ty != sd.ty
                                || dd.repr != sd.repr
                                || call_dest == Some(*dst)
                            {
                                return false;
                            }
                            let root = copies.get(src).copied().unwrap_or(*src);
                            copies.insert(*dst, root);
                        }
                        _ => return false,
                    }
                }
                matches!(&blk.term, Term::Return(ret_op) if check_return_op(ret_op, call_dest, &copies))
            };

        let target_bare: Option<String> = match (&entry_blk.term, call_info) {
            (Term::Return(ret_op), Some((target, call_dest)))
                if check_return_op(ret_op, call_dest, &copies) =>
            {
                Some(target)
            }
            (Term::Goto(ret_bb), Some((target, call_dest)))
                if check_ret_block(*ret_bb, call_dest, copies.clone()) =>
            {
                Some(target)
            }
            (Term::Call { func: Callee::Static(target), args, dest, ret, unwind }, None) => {
                let unwind_ok = unwind.is_none_or(|pad| {
                    pad != ENTRY && pad != *ret && pad_is_pure_resume(body, pad)
                });
                let dest_local = match dest {
                    Some(Place::Local(cd))
                        if body.locals.get(*cd as usize).is_some_and(|d| {
                            !d.cell && !d.boxed && d.ty == body.ret.0 && d.repr == body.ret.1
                        }) && !body.params.contains(cd) =>
                    {
                        Some(Some(*cd))
                    }
                    None if body.ret.0 == crate::ty::Ty::Void => Some(None),
                    _ => None,
                };
                if unwind_ok
                    && let Some(cd) = dest_local
                    && args_match_params(args, &copies)
                {
                    if let Some(d) = cd {
                        copies.remove(&d);
                        copies.retain(|_, v| *v != d);
                    }
                    check_ret_block(*ret, cd, copies)
                        .then(|| target.trim_start_matches('@').to_string())
                } else {
                    None
                }
            }
            _ => None,
        };

        let Some(target_bare) = target_bare else {
            continue;
        };
        if target_bare == bare {
            continue;
        }
        let Some(&target_idx) = name_to_idx.get(target_bare.as_str()) else {
            continue;
        };
        let tb = &bodies[target_idx];
        if tb.is_async
            || tb.is_generator
            || tb.coroutine.is_some()
            || tb.is_entry
            || tb.is_worker
            || tb.is_teardown
            || tb.returns_bits != body.returns_bits
            || tb.env_shape.is_some()
            || tb.argc.is_some()
            || tb.ret != body.ret
            || tb.params.len() != body.params.len()
        {
            continue;
        }
        let params_match = body.params.iter().zip(&tb.params).all(|(&bp, &tp)| {
            let (Some(bd), Some(td)) =
                (body.locals.get(bp as usize), tb.locals.get(tp as usize))
            else {
                return false;
            };
            !td.cell && !td.boxed && bd.ty == td.ty && bd.repr == td.repr
        });
        if !params_match {
            continue;
        }
        direct.insert(bare.to_string(), target_bare);
    }

    if direct.is_empty() {
        return;
    }

    // Resolve transitively up to depth 4, avoiding cycles.
    let mut resolved: HashMap<String, String> = HashMap::default();
    for (src, first) in &direct {
        let mut cur = src.as_str();
        let mut visited: Vec<&str> = Vec::with_capacity(5);
        visited.push(cur);
        let mut next_target = first.as_str();
        let mut cycle = false;
        for _ in 0..4 {
            if visited.contains(&next_target) {
                cycle = true;
                break;
            }
            visited.push(next_target);
            cur = next_target;
            match direct.get(cur) {
                Some(next) => next_target = next.as_str(),
                None => break,
            }
        }
        if !cycle && cur != src.as_str() {
            resolved.insert(src.clone(), cur.to_string());
        }
    }

    if resolved.is_empty() {
        return;
    }

    let rewrite_callee = |func: &mut Callee| {
        if let Callee::Static(sym) = func {
            let bare = sym.trim_start_matches('@');
            if let Some(target) = resolved.get(bare) {
                if sym.starts_with('@') {
                    *sym = format!("@{target}");
                } else {
                    *sym = target.clone();
                }
            }
        }
    };

    for body in bodies.iter_mut() {
        for blk in &mut body.blocks {
            for st in &mut blk.stmts {
                match &mut st.kind {
                    StmtKind::Assign(_, RValue::Call { func, .. })
                    | StmtKind::Eval(RValue::Call { func, .. }) => rewrite_callee(func),
                    _ => {}
                }
            }
            if let Term::Call { func, .. } = &mut blk.term {
                rewrite_callee(func);
            }
        }
    }
}

/// Storage and escape analysis over lowered MIR bodies.
///
/// The answers a callee can build in storage its caller hands it, the rest
/// arrays a body only reads, and the groups of frame objects, numbered so
/// that no two bodies share one, inlining having already put callees' locals
/// into their callers.
pub fn run(
    bodies: &mut Vec<Body>,
    a: &Analysis,
    witnesses: &mut std::collections::BTreeMap<String, WitnessTable>,
    recasts: &mut crate::mir::Recasts,
) {
    let phase = std::env::var_os("FERRITS_PHASES").is_some();
    let t0 = std::time::Instant::now();
    unfold_trivial_convert_trampolines(bodies);
    elide_iface_value_with_recasts(bodies, a, witnesses, Some(recasts));
    elide_unbox_fn_calls(bodies, a, witnesses);
    fuse_unbox_fn_calls(bodies);
    elide_tag_only_unknown_sum(bodies);
    sweep_dead_global_loads(bodies);
    let view = LayoutView::new(a, bodies, witnesses);
    let rests = read_rests(bodies);
    let mut by_name: HashMap<String, Summary> = HashMap::default();
    for body in bodies.iter() {
        by_name.insert(body.name.clone(), Summary::empty(body.params.len()));
    }
    let bound: HashMap<(u32, u32), BoundSummary> = view
        .bound
        .iter()
        .filter_map(|(&key, targets)| {
            BoundSummary::from_targets(targets, &by_name).map(|bs| (key, bs))
        })
        .collect();
    let virtuals: HashMap<String, HashMap<u32, BoundSummary>> = view
        .virtuals
        .iter()
        .filter_map(|(class, slots)| {
            let map: HashMap<u32, BoundSummary> = slots
                .iter()
                .filter_map(|(&slot, targets)| {
                    BoundSummary::from_targets(targets, &by_name).map(|bs| (slot, bs))
                })
                .collect();
            (!map.is_empty()).then(|| (class.clone(), map))
        })
        .collect();
    let mut sums = Summaries { by_name, bound, virtuals };
    // Call graph in both directions so we process SCCs bottom-up (callees
    // before callers): non-recursive functions settle on their first visit.
    let name_to_idx: HashMap<&str, usize> =
        bodies.iter().enumerate().map(|(i, b)| (b.name.as_str(), i)).collect();
    let n_bodies = bodies.len();
    let mut body_bound_keys: Vec<Vec<(u32, u32)>> = vec![Vec::new(); n_bodies];
    for (&key, targets) in &view.bound {
        for name in targets {
            if let Some(&ti) = name_to_idx.get(name.as_str()) {
                body_bound_keys[ti].push(key);
            }
        }
    }
    let mut body_virtual_keys: Vec<Vec<(String, u32)>> = vec![Vec::new(); n_bodies];
    for (class, slots) in &view.virtuals {
        for (&slot, targets) in slots {
            for name in targets {
                if let Some(&ti) = name_to_idx.get(name.as_str()) {
                    body_virtual_keys[ti].push((class.clone(), slot));
                }
            }
        }
    }
    let mut callees: Vec<Vec<usize>> = vec![Vec::new(); n_bodies];
    let mut callers: Vec<Vec<usize>> = vec![Vec::new(); n_bodies];
    for (bi, body) in bodies.iter().enumerate() {
        let mut seen: HashSet<usize> = HashSet::default();
        let mut dep = |name: &str| {
            let bare = name.trim_start_matches('@');
            if let Some(&ti) = name_to_idx.get(bare)
                && seen.insert(ti)
            {
                callees[bi].push(ti);
                callers[ti].push(bi);
            }
        };
        for blk in &body.blocks {
            for st in &blk.stmts {
                let rv = match &st.kind {
                    StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
                    _ => continue,
                };
                match rv {
                    RValue::Call { func: Callee::Static(n) | Callee::Lambda { func: n, .. }, .. }
                    | RValue::Closure { func: n, .. }
                    | RValue::Member { func: n, .. } => dep(n),
                    RValue::Call { func: Callee::Virtual { class, slot, .. }, .. } => {
                        if let Some(targets) = view.virtual_targets(class, *slot) {
                            for name in targets {
                                dep(name);
                            }
                        }
                    }
                    RValue::Call { func: Callee::Bound { witness, slot, .. }, .. }
                        if *slot != WitnessTable::ALWAYS_NULL_SLOT =>
                    {
                        if let Some(v) = bound_view(body, witness, &view)
                            && let Some(targets) = view.bound.get(&(v, *slot))
                        {
                            for name in targets {
                                dep(name);
                            }
                        }
                    }
                    _ => {}
                }
            }
            match &blk.term {
                Term::Call { func: Callee::Static(n) | Callee::Lambda { func: n, .. }, .. } => {
                    dep(n)
                }
                Term::Call { func: Callee::Virtual { class, slot, .. }, .. } => {
                    if let Some(targets) = view.virtual_targets(class, *slot) {
                        for name in targets {
                            dep(name);
                        }
                    }
                }
                Term::Call { func: Callee::Bound { witness, slot, .. }, .. }
                    if *slot != WitnessTable::ALWAYS_NULL_SLOT =>
                {
                    if let Some(v) = bound_view(body, witness, &view)
                        && let Some(targets) = view.bound.get(&(v, *slot))
                    {
                        for name in targets {
                            dep(name);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    // Iterative Tarjan SCC on `callees`: emits components in reverse
    // topological order (callees before callers).
    let mut scc_id = vec![usize::MAX; n_bodies];
    let mut sccs: Vec<Vec<usize>> = Vec::new();
    {
        let mut index = vec![usize::MAX; n_bodies];
        let mut low = vec![0usize; n_bodies];
        let mut on_stack = vec![false; n_bodies];
        let mut stack: Vec<usize> = Vec::new();
        let mut frames: Vec<(usize, usize)> = Vec::new();
        let mut next_idx = 0usize;
        for start in 0..n_bodies {
            if index[start] != usize::MAX {
                continue;
            }
            index[start] = next_idx;
            low[start] = next_idx;
            next_idx += 1;
            stack.push(start);
            on_stack[start] = true;
            frames.push((start, 0));
            while let Some((v, ei)) = frames.last_mut() {
                let v = *v;
                if *ei < callees[v].len() {
                    let w = callees[v][*ei];
                    *ei += 1;
                    if index[w] == usize::MAX {
                        index[w] = next_idx;
                        low[w] = next_idx;
                        next_idx += 1;
                        stack.push(w);
                        on_stack[w] = true;
                        frames.push((w, 0));
                    } else if on_stack[w] {
                        low[v] = low[v].min(index[w]);
                    }
                } else {
                    if low[v] == index[v] {
                        let cid = sccs.len();
                        let mut comp = Vec::new();
                        while let Some(w) = stack.pop() {
                            on_stack[w] = false;
                            scc_id[w] = cid;
                            comp.push(w);
                            if w == v {
                                break;
                            }
                        }
                        sccs.push(comp);
                    }
                    frames.pop();
                    if let Some((parent, _)) = frames.last() {
                        low[*parent] = low[*parent].min(low[v]);
                    }
                }
            }
        }
    }
    let mut queued = vec![false; n_bodies];
    let mut visits = vec![0u32; n_bodies];
    let mut settled = true;
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let max_threads = cores.clamp(1, 16);

    // Group SCCs into topological DAG waves (callees strictly below callers) so
    // independent SCCs at the same depth can be summarised in parallel.
    let mut level = vec![0usize; sccs.len()];
    let mut max_level = 0usize;
    for (cid, comp) in sccs.iter().enumerate() {
        let mut lv = 0usize;
        for &bi in comp {
            for &ci in &callees[bi] {
                let ccid = scc_id[ci];
                if ccid != cid {
                    lv = lv.max(level[ccid] + 1);
                }
            }
        }
        level[cid] = lv;
        max_level = max_level.max(lv);
    }
    let mut waves: Vec<Vec<usize>> = vec![Vec::new(); max_level + 1];
    for (cid, &lv) in level.iter().enumerate() {
        waves[lv].push(cid);
    }

    let mut work: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
    for wave in &waves {
        let mut par_singles: Vec<usize> = Vec::new();
        let mut other_sccs: Vec<usize> = Vec::new();
        for &cid in wave {
            let comp = &sccs[cid];
            if comp.len() == 1 && !callees[comp[0]].contains(&comp[0]) {
                par_singles.push(comp[0]);
            } else {
                other_sccs.push(cid);
            }
        }
        if par_singles.len() >= 16 && max_threads > 1 {
            let threads = (par_singles.len() / 8).min(max_threads).max(1);
            let chunk_len = par_singles.len().div_ceil(threads);
            let bodies_ref = &*bodies;
            let sums_ref = &sums;
            let view_ref = &view;
            let native_classes = crate::own::table::native_classes_handle();
            let results: Vec<(usize, Summary)> = std::thread::scope(|s| {
                let handles: Vec<_> = par_singles
                    .chunks(chunk_len)
                    .map(|slice| {
                        let nc = std::sync::Arc::clone(&native_classes);
                        s.spawn(move || {
                            crate::own::table::with_native_classes(nc, || {
                                let mut out = Vec::with_capacity(slice.len());
                                for &bi in slice {
                                    out.push((bi, summarise(&bodies_ref[bi], sums_ref, view_ref)));
                                }
                                out
                            })
                        })
                    })
                    .collect();
                let mut merged = Vec::with_capacity(par_singles.len());
                for h in handles {
                    merged.extend(h.join().expect("storage fixpt worker panicked"));
                }
                merged
            });
            for (bi, s) in results {
                visits[bi] += 1;
                sums.join_body(&bodies[bi].name, &s, &body_bound_keys[bi], &body_virtual_keys[bi], &view);
            }
        } else {
            for bi in par_singles {
                visits[bi] += 1;
                let s = summarise(&bodies[bi], &sums, &view);
                sums.join_body(&bodies[bi].name, &s, &body_bound_keys[bi], &body_virtual_keys[bi], &view);
            }
        }

        for cid in other_sccs {
            let comp = &sccs[cid];
            if comp.len() >= 32 && max_threads > 1 {
                let mut frontier: Vec<usize> = comp.clone();
                while !frontier.is_empty() {
                    if frontier.iter().any(|&bi| visits[bi] >= 64) {
                        settled = false;
                        break;
                    }
                    let results: Vec<(usize, Summary)> = if frontier.len() >= 16 {
                        let threads = (frontier.len() / 8).min(max_threads).max(1);
                        let chunk_len = frontier.len().div_ceil(threads);
                        let bodies_ref = &*bodies;
                        let sums_ref = &sums;
                        let view_ref = &view;
                        let native_classes = crate::own::table::native_classes_handle();
                        std::thread::scope(|s| {
                            let handles: Vec<_> = frontier
                                .chunks(chunk_len)
                                .map(|slice| {
                                    let nc = std::sync::Arc::clone(&native_classes);
                                    s.spawn(move || {
                                        crate::own::table::with_native_classes(nc, || {
                                            let mut out = Vec::with_capacity(slice.len());
                                            for &bi in slice {
                                                out.push((bi, summarise(&bodies_ref[bi], sums_ref, view_ref)));
                                            }
                                            out
                                        })
                                    })
                                })
                                .collect();
                            let mut merged = Vec::with_capacity(frontier.len());
                            for h in handles {
                                merged.extend(h.join().expect("storage scc worker panicked"));
                            }
                            merged
                        })
                    } else {
                        frontier.iter().map(|&bi| (bi, summarise(&bodies[bi], &sums, &view))).collect()
                    };
                    let mut next_frontier = Vec::new();
                    for (bi, s) in results {
                        visits[bi] += 1;
                        if sums.join_body(&bodies[bi].name, &s, &body_bound_keys[bi], &body_virtual_keys[bi], &view) {
                            for &ci in &callers[bi] {
                                if scc_id[ci] == cid && !queued[ci] {
                                    queued[ci] = true;
                                    next_frontier.push(ci);
                                }
                            }
                        }
                    }
                    for &ci in &next_frontier {
                        queued[ci] = false;
                    }
                    frontier = next_frontier;
                }
            } else {
                for &bi in comp {
                    queued[bi] = true;
                    work.push_back(bi);
                }
                while let Some(bi) = work.pop_front() {
                    queued[bi] = false;
                    if visits[bi] >= 64 {
                        settled = false;
                        break;
                    }
                    visits[bi] += 1;
                    let body = &bodies[bi];
                    let s = summarise(body, &sums, &view);
                    if sums.join_body(&body.name, &s, &body_bound_keys[bi], &body_virtual_keys[bi], &view) {
                        for &ci in &callers[bi] {
                            if scc_id[ci] == cid && !queued[ci] {
                                queued[ci] = true;
                                work.push_back(ci);
                            }
                        }
                    }
                }
            }
            if !settled {
                break;
            }
        }
        if !settled {
            break;
        }
    }
    if !settled {
        for (bi, b, i, call, _) in rests {
            if let StmtKind::Assign(_, rv) = &mut bodies[bi].blocks[b as usize].stmts[i].kind {
                *rv = call;
            }
        }
        return;
    }
    // A rest the body keeps or changes is its own, taken over on entry.
    for (bi, b, i, call, k) in rests {
        let s = &sums.by_name[&bodies[bi].name];
        let owns = Summary::flag(&s.keeps, k as usize) || Summary::flag(&s.grows, k as usize) || k as usize >= s.keeps.len();
        if owns && let StmtKind::Assign(_, rv) = &mut bodies[bi].blocks[b as usize].stmts[i].kind {
            *rv = call;
        }
    }
    elide_local_rests(bodies, &sums, &view);
    if phase {
        let total_visits: u32 = visits.iter().sum();
        let max_visits: u32 = visits.iter().copied().max().unwrap_or(0);
        eprintln!("    storage.fixpt: {} ms (visits={total_visits}, max={max_visits}, settled={settled})", t0.elapsed().as_millis());
    }
    let t1 = std::time::Instant::now();
    // The bodies whose answer can be built in their caller's frame, each
    // with its variant taking the storage.
    let mut outs: HashMap<String, Out> = HashMap::default();
    // Each body read once; one handing on another's answer qualifies once
    // that one does, which runs over the names until nothing more does.
    let mut pending: Vec<(String, Out)> = if bodies.len() >= 128 && max_threads > 1 {
        let chunk_len = bodies.len().div_ceil(max_threads);
        let bodies_ref = &*bodies;
        let sums_ref = &sums;
        let view_ref = &view;
        let native_classes = crate::own::table::native_classes_handle();
        std::thread::scope(|s| {
            let handles: Vec<_> = bodies_ref
                .chunks(chunk_len)
                .map(|slice| {
                    let nc = std::sync::Arc::clone(&native_classes);
                    s.spawn(move || {
                        crate::own::table::with_native_classes(nc, || {
                            slice
                                .iter()
                                .filter_map(|b| answers_fresh(b, sums_ref, view_ref).map(|o| (b.name.clone(), o)))
                                .collect::<Vec<_>>()
                        })
                    })
                })
                .collect();
            let mut merged = Vec::new();
            for h in handles {
                merged.extend(h.join().expect("storage outs worker panicked"));
            }
            merged
        })
    } else {
        bodies.iter().filter_map(|b| answers_fresh(b, &sums, &view).map(|o| (b.name.clone(), o))).collect()
    };
    loop {
        let before = pending.len();
        let (ready, rest): (Vec<_>, Vec<_>) = pending
            .into_iter()
            .partition(|(_, o)| o.needs.iter().all(|n| outs.get(n).is_some_and(|q| q.ty == o.ty)));
        pending = rest;
        for (name, out) in ready {
            outs.insert(name, out);
        }
        if pending.len() != before {
            continue;
        }
        // What is left waits on bodies that never qualify, or on each other.
        // A hand-off to one with no variant is an answer this body did not
        // build, answered as it is; a ring of hand-offs proves nothing, so
        // each of its calls is too. A body left building nothing goes.
        if pending.is_empty() {
            break;
        }
        let waiting: HashSet<String> = pending.iter().map(|(n, _)| n.clone()).collect();
        let stuck_on_each_other = pending.iter().all(|(_, o)| {
            o.needs.iter().all(|n| outs.get(n).is_some_and(|q| q.ty == o.ty) || waiting.contains(n))
        });
        for (_, o) in &mut pending {
            let keep: Vec<bool> = o
                .needs
                .iter()
                .map(|n| outs.get(n).is_some_and(|q| q.ty == o.ty) || (!stuck_on_each_other && waiting.contains(n)))
                .collect();
            if keep.iter().all(|k| *k) {
                continue;
            }
            o.answers = true;
            let mut k = keep.iter();
            o.handed.retain(|_| *k.next().expect("one need per hand-off"));
            let mut k = keep.iter();
            o.needs.retain(|_| *k.next().expect("one need per hand-off"));
        }
        pending.retain(|(_, o)| !o.sites.is_empty() || !o.handed.is_empty());
    }
    // A body handing on another's answer answers whatever that one does.
    loop {
        let more: Vec<String> = outs
            .iter()
            .filter(|(_, o)| !o.answers && o.needs.iter().any(|n| outs[n].answers))
            .map(|(n, _)| n.clone())
            .collect();
        if more.is_empty() {
            break;
        }
        for n in more {
            outs.get_mut(&n).expect("named above").answers = true;
        }
    }
    let mut names: Vec<&String> = outs.keys().collect();
    names.sort();
    let variants: Vec<Body> = {
        let by_name: HashMap<&str, usize> =
            bodies.iter().enumerate().map(|(i, b)| (b.name.as_str(), i)).collect();
        names
            .iter()
            .filter_map(|n| by_name.get(n.as_str()).map(|&bi| out_variant(&bodies[bi], &outs[*n], &outs, a)))
            .collect()
    };
    for v in &variants {
        let s = summarise(v, &sums, &view);
        sums.by_name.insert(v.name.clone(), s);
    }
    bodies.extend(variants);
    if phase {
        eprintln!("    storage.outs: {} ms", t1.elapsed().as_millis());
    }
    let t2 = std::time::Instant::now();
    let placed_all: Vec<Placed> = if bodies.len() >= 128 && max_threads > 1 {
        let chunk_len = bodies.len().div_ceil(max_threads);
        let bodies_ref = &*bodies;
        let sums_ref = &sums;
        let outs_ref = &outs;
        let view_ref = &view;
        let native_classes = crate::own::table::native_classes_handle();
        std::thread::scope(|s| {
            let handles: Vec<_> = bodies_ref
                .chunks(chunk_len)
                .map(|slice| {
                    let nc = std::sync::Arc::clone(&native_classes);
                    s.spawn(move || {
                        crate::own::table::with_native_classes(nc, || {
                            slice.iter().map(|b| place(b, sums_ref, outs_ref, view_ref)).collect::<Vec<_>>()
                        })
                    })
                })
                .collect();
            let mut merged = Vec::with_capacity(bodies_ref.len());
            for h in handles {
                merged.extend(h.join().expect("storage place worker panicked"));
            }
            merged
        })
    } else {
        bodies.iter().map(|b| place(b, &sums, &outs, &view)).collect()
    };
    let mut group: u32 = 0;
    for (body, placed) in bodies.iter_mut().zip(placed_all) {
        let calls = placed.calls.clone();
        for &(b, i) in &placed.alone {
            frame(&mut body.blocks[b as usize].stmts[i].kind);
        }
        // Later statements first, so a splice leaves earlier ones in place.
        let mut calls = calls;
        calls.sort_by_key(|c| std::cmp::Reverse((c.0, c.1.unwrap_or(usize::MAX))));
        if !placed.grouped.is_empty() {
            calls.retain(|c| !placed.grouped.iter().any(|g| g.0 == c.0));
        }
        let framed_block: HashSet<BlockId> = placed.alone.iter().map(|x| x.0).collect();
        for c in calls {
            // A block whose statements also moved into the frame keeps its
            // positions; the call goes to its variant only where it is alone.
            if c.1.is_some() && framed_block.contains(&c.0) {
                continue;
            }
            let callee = match c.1 {
                Some(i) => match &body.blocks[c.0 as usize].stmts[i].kind {
                    StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. }) => Some(n.clone()),
                    _ => None,
                },
                None => match &body.blocks[c.0 as usize].term {
                    Term::Call { func: Callee::Static(n), .. } => Some(n.clone()),
                    _ => None,
                },
            };
            let answers = callee.is_some_and(|n| outs.get(n.trim_start_matches('@')).is_some_and(|o| o.answers));
            call_into_slot(body, a, c, answers);
        }
        if placed.grouped.is_empty() {
            continue;
        }
        let mut members: Vec<LocalId> = Vec::new();
        for (b, i, l) in placed.grouped {
            frame(&mut body.blocks[b as usize].stmts[i].kind);
            body.locals[l as usize].group = Some(group);
            members.push(l);
        }
        // A closure in one member's table may reach another long after the
        // last line naming it, so every member is read once more where the
        // body returns and they die together there. Inlining carries the
        // reads to the end of the inlined copy, which is where a call made in
        // a loop ends each turn. A member a path never built is null there,
        // which its release tests for.
        for blk in &mut body.blocks {
            if !matches!(blk.term, Term::Return(_)) {
                continue;
            }
            let span = blk.span;
            for &m in &members {
                blk.stmts.push(Stmt::new(StmtKind::Eval(RValue::Use(Operand::Copy(Place::Local(m)))), span));
            }
        }
        group += 1;
    }
    if phase {
        eprintln!("    storage.place: {} ms", t2.elapsed().as_millis());
    }
    let t3 = std::time::Instant::now();
    regions(bodies, &sums, &view);
    if phase {
        eprintln!("    storage.regions: {} ms", t3.elapsed().as_millis());
    }
}

/// The suffix of a body's region variant: the same body taking, as its last
/// parameter, the region the graph it answers is built in.
const REGION: &str = ".region";

/// A body that can have a region variant: called by name, its frame one a
/// summary describes, and no count of arguments to keep last.
fn regionable(body: &Body) -> bool {
    // An answer-slot variant builds into storage its caller holds, which a
    // region the call made would leave holding the region's members. Cold
    // size-minimised helpers (`body.small`) stay single copies rather than
    // duplicating into `.region` / `.out` variants.
    !body.name.ends_with(OUT)
        && !body.small
        && !opaque(body)
        && body.argc.is_none()
        && body.env_shape.is_none()
        && !body.is_entry
        && !body.is_worker
        && !body.is_teardown
        && !body.returns_bits
}

/// A call by name: where it is, its callee, and the node the walk gives
/// what it made.
struct CallSite {
    block: BlockId,
    stmt: Option<usize>,
    callee: String,
    at: Node,
}

fn call_sites(body: &Body) -> Vec<CallSite> {
    let mut out = Vec::new();
    for (b, blk) in body.blocks.iter().enumerate() {
        let b = b as BlockId;
        for (i, st) in blk.stmts.iter().enumerate() {
            if let StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
            | StmtKind::Eval(RValue::Call { func: Callee::Static(n), .. }) = &st.kind
            {
                out.push(CallSite { block: b, stmt: Some(i), callee: n.clone(), at: Node::Site(b, i) });
            }
        }
        if let Term::Call { func: Callee::Static(n), .. } = &blk.term {
            out.push(CallSite { block: b, stmt: None, callee: n.clone(), at: Node::Site(b, usize::MAX) });
        }
    }
    out
}

/// The arguments of a call site, to read and to extend.
fn site_args<'b>(body: &'b mut Body, site: &CallSite) -> Option<(&'b mut String, &'b mut Vec<Operand>)> {
    let blk = &mut body.blocks[site.block as usize];
    let (func, args) = match site.stmt {
        Some(i) => match &mut blk.stmts[i].kind {
            StmtKind::Assign(_, RValue::Call { func, args }) | StmtKind::Eval(RValue::Call { func, args }) => (func, args),
            _ => return None,
        },
        None => match &mut blk.term {
            Term::Call { func, args, .. } => (func, args),
            _ => return None,
        },
    };
    let Callee::Static(name) = func else { return None };
    Some((name, args))
}

/// The locals live where a call site starts.
fn live_at(body: &Body, live_out: &HashMap<BlockId, HashSet<LocalId>>, site: &CallSite) -> HashSet<LocalId> {
    let blk = &body.blocks[site.block as usize];
    let mut live = live_out.get(&site.block).cloned().unwrap_or_default();
    let read = |live: &mut HashSet<LocalId>, ls: Vec<LocalId>| {
        for l in crate::mir::through_borrows(body, ls) {
            live.insert(l);
        }
    };
    if let Some(w) = crate::mir::terminator_writes(&blk.term) {
        live.remove(&w);
    }
    read(&mut live, crate::mir::terminator_reads(&blk.term));
    let Some(at) = site.stmt else { return live };
    for st in blk.stmts[at..].iter().rev() {
        let (reads, writes) = crate::mir::statement_effects(&st.kind);
        if let Some(w) = writes {
            live.remove(&w);
        }
        read(&mut live, reads);
    }
    live
}

/// What a call made and everything it holds, as the walk saw them.
fn graph_of(w: &Walk<'_, '_>, at: Node) -> HashSet<Node> {
    let mut out: HashSet<Node> = [at, at.inside()].into_iter().collect();
    let mut work: Vec<Node> = vec![at, at.inside()];
    while let Some(holder) = work.pop() {
        if let Some(helds) = w.by_holder.get(&holder.pack()) {
            for &held in helds {
                if held != Node::Out && out.insert(held) {
                    work.push(held);
                }
            }
        }
    }
    out
}

/// A call whose answer is a graph the callee built and nothing outside the
/// caller's own locals holds is given a region: the caller makes it just
/// before the call, every local that can name the graph keeps it alive, and
/// counting frees it whole where the last of them dies. The callee and what
/// it calls to build the graph get variants that allocate into it.
fn regions(bodies: &mut Vec<Body>, sums: &Summaries, a: &LayoutView<'_>) {
    let mut index: HashMap<String, usize> =
        bodies.iter().enumerate().map(|(i, b)| (b.name.clone(), i)).collect();
    let mut variants: HashMap<String, String> = HashMap::default();
    let mut pending: Vec<String> = Vec::new();
    let want_variant = |name: &str, variants: &mut HashMap<String, String>, pending: &mut Vec<String>| -> String {
        let bare = name.trim_start_matches('@');
        let v = format!("{bare}{REGION}");
        if variants.insert(bare.to_string(), v.clone()).is_none() {
            pending.push(bare.to_string());
        }
        if name.starts_with('@') { format!("@{v}") } else { v }
    };
    let count = bodies.len();
    for ci in 0..count {
        if opaque(&bodies[ci]) || bodies[ci].name.ends_with(REGION) {
            continue;
        }
        let chosen: Vec<(CallSite, Vec<LocalId>)> = {
            let body = &bodies[ci];
            let sites = call_sites(body);
            let has_region_call = sites.iter().any(|site| {
                let bare = site.callee.trim_start_matches('@');
                index.get(bare).is_some_and(|&fi| {
                    regionable(&bodies[fi])
                        && sums.get(bare).is_some_and(|s| s.fresh || s.fills.iter().any(|f| *f))
                })
            });
            if !has_region_call {
                continue;
            }
            let mut w = Walk::new(body, sums, a, false);
            w.settle();
            if w.overflowed {
                continue;
            }
            let answered = w.answers.clone();
            w.leave(&answered);
            let gone = w.gone();
            let live_out = crate::mir::live_out_sets(body);
            let framed: HashSet<Node> = body
                .blocks
                .iter()
                .enumerate()
                .flat_map(|(b, blk)| {
                    blk.stmts.iter().enumerate().filter_map(move |(i, st)| match &st.kind {
                        StmtKind::Assign(_, RValue::New { on_stack: true, .. } | RValue::Object { on_stack: true, .. }) => {
                            Some(Node::Site(b as BlockId, i))
                        }
                        _ => None,
                    })
                })
                .collect();
            let mut claimed: HashSet<Node> = HashSet::default();
            let mut chosen = Vec::new();
            for site in sites {
                let bare = site.callee.trim_start_matches('@');
                let Some(&fi) = index.get(bare) else { continue };
                let Some(s) = sums.get(bare) else { continue };
                let fills_any = s.fills.iter().any(|f| *f);
                if !regionable(&bodies[fi]) || !(s.fresh || fills_any) {
                    continue;
                }
                let at = site.at;
                if gone.contains(&at) {
                    continue;
                }
                let site_args: Vec<Operand> = match site.stmt {
                    Some(i) => match &body.blocks[site.block as usize].stmts[i].kind {
                        StmtKind::Assign(_, RValue::Call { args, .. }) | StmtKind::Eval(RValue::Call { args, .. }) => args.clone(),
                        _ => continue,
                    },
                    None => match &body.blocks[site.block as usize].term {
                        Term::Call { args, .. } => args.clone(),
                        _ => continue,
                    },
                };
                // What it fills has to be this frame's own objects, which die
                // with the locals naming them and so join the graph.
                let mut frames_filled: HashSet<Node> = HashSet::default();
                let mut fills_ok = true;
                for (j, a) in site_args.iter().enumerate() {
                    if !Summary::flag(&s.fills, j) {
                        continue;
                    }
                    let ns = w.of(a);
                    if ns.is_empty() || !ns.iter().all(|n| framed.contains(n) && !gone.contains(n)) {
                        fills_ok = false;
                    }
                    frames_filled.extend(ns);
                }
                // A frame object keeps one region alive, so one region call
                // fills it.
                if !fills_ok || frames_filled.iter().any(|f| claimed.contains(f)) {
                    continue;
                }
                if w.edges.iter().any(|&(held, holder)| {
                    held == at && holder != at.inside() && holder != at && !frames_filled.contains(&holder)
                }) {
                    continue;
                }
                let mut graph = graph_of(&w, at);
                for &f in &frames_filled {
                    graph.extend(graph_of(&w, f));
                }
                // Nothing from outside is ever stored into the graph: what the
                // callee builds is all it holds, so what the variants prove
                // about their own stores is all there is to know.
                if stores_into(body, &w, sums, a, &graph, &site) {
                    continue;
                }
                let tainted: Vec<LocalId> = (0..body.locals.len() as LocalId)
                    .filter(|l| w.pts_of(*l).iter().any(|n| graph.contains(n)))
                    .collect();
                // A local still holding an earlier turn's graph where the call
                // starts would outlive the region this turn replaces it with.
                let live = live_at(body, &live_out, &site);
                let names_filled = |l: &LocalId| {
                    !w.pts_of(*l).is_empty() && w.pts_of(*l).iter().all(|n| frames_filled.contains(n))
                };
                if tainted.iter().any(|l| live.contains(l) && !names_filled(l)) {
                    continue;
                }
                // A frame object it fills is made afresh before the call, with
                // nothing from an earlier turn still live where it is made.
                let fresh_frames = frames_filled.iter().all(|f| {
                    let Node::Site(fb, fi) = *f else { return false };
                    let at_frame = CallSite { block: fb, stmt: Some(fi), callee: String::new(), at: *f };
                    let before = live_at(body, &live_out, &at_frame);
                    !tainted.iter().any(|l| before.contains(l))
                });
                if !fresh_frames {
                    continue;
                }
                let args: Vec<Operand> = match site.stmt {
                    Some(i) => match &body.blocks[site.block as usize].stmts[i].kind {
                        StmtKind::Assign(_, RValue::Call { args, .. }) | StmtKind::Eval(RValue::Call { args, .. }) => args.clone(),
                        _ => continue,
                    },
                    None => match &body.blocks[site.block as usize].term {
                        Term::Call { args, .. } => args.clone(),
                        _ => continue,
                    },
                };
                if args.iter().enumerate().any(|(j, a)| {
                    !Summary::flag(&s.fills, j) && w.of(a).iter().any(|n| claimed.contains(n) || graph.contains(n))
                }) {
                    continue;
                }
                claimed.extend(graph);
                chosen.push((site, tainted));
            }
            chosen
        };
        if chosen.is_empty() {
            continue;
        }
        let mut chosen = chosen;
        // Later statements first, so an insertion leaves earlier indices alone.
        chosen.sort_by_key(|c| std::cmp::Reverse((c.0.block, c.0.stmt.unwrap_or(usize::MAX))));
        for (site, tainted) in chosen {
            let body = &mut bodies[ci];
            let r = body.new_temp(crate::ty::Ty::Region, crate::ty::Repr::F64);
            let span = body.blocks[site.block as usize].span;
            let make = Stmt::new(
                StmtKind::Assign(Place::Local(r), RValue::Call { func: Callee::Runtime("ts_region_new"), args: Vec::new() }),
                span,
            );
            let Some((name, args)) = site_args(body, &site) else { continue };
            *name = want_variant(name, &mut variants, &mut pending);
            args.push(Operand::Copy(Place::Local(r)));
            match site.stmt {
                Some(i) => body.blocks[site.block as usize].stmts.insert(i, make),
                None => body.blocks[site.block as usize].stmts.push(make),
            }
            for l in tainted {
                let d = &mut body.locals[l as usize];
                if d.borrows.is_none() {
                    d.borrows = Some(r);
                }
            }
        }
    }
    body_regions(bodies, sums, a, &index, &mut variants, &mut pending);
    reset_regions(bodies, sums, a);
    while let Some(bare) = pending.pop() {
        let Some(&fi) = index.get(&bare) else { continue };
        let mut v = bodies[fi].clone();
        v.name = format!("{bare}{REGION}");
        let r = crate::mir::push_param(&mut v, crate::ty::Ty::Region, crate::ty::Repr::F64, "region");
        let (members, calls) = {
            let mut w = Walk::new(&v, sums, a, true);
            w.settle();
            if w.overflowed {
                (Vec::new(), Vec::new())
            } else {
                let gone = w.gone();
                let roots: Vec<Node> = w
                    .answers
                    .iter()
                    .copied()
                    .chain((0..v.params.len() as u32).map(Node::Param))
                    .collect();
                let member = |n: Node| {
                    matches!(n, Node::Site(..) | Node::Made(..))
                        && !gone.contains(&n)
                        && roots.iter().any(|&r| r == n || w.reaches(n, r))
                };
                // The allocations this body makes in the region: a member
                // assigned to a local nothing else is assigned to, or one a split
                // can give a local of its own.
                let counts = def_counts(&v);
                let mut placed: HashSet<Node> = HashSet::default();
                for (b, blk) in v.blocks.iter().enumerate() {
                    for (i, st) in blk.stmts.iter().enumerate() {
                        let StmtKind::Assign(place, rv) = &st.kind else { continue };
                        let n = Node::Site(b as BlockId, i);
                        let single = matches!(place, Place::Local(l) if counts[*l as usize] == 1);
                        let splits = stored_ty(a, &v, place, rv).is_some();
                        let makes = allocates(rv);
                        if makes && member(n) && (single || splits) {
                            placed.insert(n);
                        }
                    }
                }
                let mut members: Vec<(BlockId, usize, Option<LocalId>)> = Vec::new();
                for (b, blk) in v.blocks.iter().enumerate() {
                    for (i, st) in blk.stmts.iter().enumerate() {
                        let StmtKind::Assign(place, _) = &st.kind else { continue };
                        let l = match place {
                            Place::Local(l) => Some(*l),
                            _ => None,
                        };
                        if placed.contains(&Node::Site(b as BlockId, i)) {
                            members.push((b as BlockId, i, l));
                        }
                    }
                }
                let mut calls: Vec<CallSite> = Vec::new();
                for site in call_sites(&v) {
                    let bare = site.callee.trim_start_matches('@');
                    let (Some(&gi), Some(s)) = (index.get(bare), sums.get(bare)) else { continue };
                    // What the callee makes is its answer and whatever else it
                    // leaves in an argument, and the region holds both or neither.
                    let made = match site.at {
                        Node::Site(b, i) => Node::Made(b, i),
                        other => other,
                    };
                    let answered = s.fresh && member(site.at);
                    let left = s.fills.iter().any(|f| *f) && member(made);
                    if !regionable(&bodies[gi]) || !(answered || left) || (s.fresh && !member(site.at)) {
                        continue;
                    }
                    let args: Vec<Operand> = match site.stmt {
                        Some(i) => match &v.blocks[site.block as usize].stmts[i].kind {
                            StmtKind::Assign(_, RValue::Call { args, .. }) | StmtKind::Eval(RValue::Call { args, .. }) => args.clone(),
                            _ => continue,
                        },
                        None => match &v.blocks[site.block as usize].term {
                            Term::Call { args, .. } => args.clone(),
                            _ => continue,
                        },
                    };
                    // What the callee leaves inside an argument has to be the
                    // region's too: a member, or one of this variant's own
                    // parameters, which every region call site fills only with
                    // members and frame objects.
                    let fills_members = args.iter().enumerate().all(|(j, a)| {
                        !Summary::flag(&s.fills, j)
                            || w.of(a).iter().all(|&n| member(n) || matches!(n, Node::Param(_) | Node::ParamInside(_)))
                    });
                    if fills_members {
                        calls.push(site);
                    }
                }
                // A local that can only ever name members holds no count of its
                // own: the region keeps what it names.
                (members, calls)
            }
        };
        for site in calls {
            let Some((name, args)) = site_args(&mut v, &site) else { continue };
            *name = want_variant(name, &mut variants, &mut pending);
            args.push(Operand::Copy(Place::Local(r)));
        }
        // Later statements first, so a split leaves earlier indices alone.
        let mut members = members;
        members.sort_by_key(|m| std::cmp::Reverse((m.0, m.1)));
        let defs = def_counts(&v);
        for (b, i, l) in members {
            let l = match l {
                Some(l) if defs[l as usize] == 1 => l,
                // Built straight into a field, or into a local something
                // else is also assigned to: through a local of its own, which
                // is what names the region the allocation goes into.
                _ => {
                    let StmtKind::Assign(place, rv) = v.blocks[b as usize].stmts[i].kind.clone() else { continue };
                    let Some(ty) = stored_ty(a, &v, &place, &rv) else { continue };
                    let tmp = v.new_temp(ty, crate::ty::Repr::F64);
                    let span = v.blocks[b as usize].stmts[i].span;
                    v.blocks[b as usize].stmts[i] = Stmt::new(StmtKind::Assign(Place::Local(tmp), rv), span);
                    v.blocks[b as usize].stmts.insert(
                        i + 1,
                        Stmt::new(StmtKind::Assign(place, RValue::Use(Operand::Copy(Place::Local(tmp)))), span),
                    );
                    tmp
                }
            };
            v.locals[l as usize].region = Some(r);
        }
        mark_holders(&mut v, r);
        index.insert(v.name.clone(), bodies.len());
        bodies.push(v);
    }
    seal(bodies, sums, a);
}

/// Whether an rvalue makes something a region can hold: an object, a literal
/// written out a field at a time, an array, a closure and its environment, or
/// a container a helper makes and has a twin for.
fn allocates(rv: &RValue) -> bool {
    match rv {
        RValue::New { on_stack: false, .. } | RValue::Array { on_stack: false, .. } => true,
        RValue::Object { on_stack: false, spread, .. } => spread.is_empty(),
        RValue::Closure { kind, .. } => matches!(kind, ClosureKind::Fresh | ClosureKind::Adapter),
        RValue::Call { func: Callee::Runtime(name), .. } => {
            crate::rt::find(name).is_some_and(|r| r.own.region.is_some())
        }
        _ => false,
    }
}

/// A body whose objects all die with it, built together and holding each
/// other, makes one region where it starts and puts them there: an emitter
/// and its listener tables and closures, built and dropped by one call.
/// Only blocks no loop runs again qualify, since a region holds everything
/// in it until the last local naming any of it dies.
fn body_regions(
    bodies: &mut [Body],
    sums: &Summaries,
    a: &LayoutView<'_>,
    index: &HashMap<String, usize>,
    variants: &mut HashMap<String, String>,
    pending: &mut Vec<String>,
) {
    type RegionPlan = (Vec<(BlockId, usize, Option<LocalId>)>, Vec<CallSite>, Vec<LocalId>);
    let plan_one = |bi: usize, bodies: &[Body]| -> Option<RegionPlan> {
        let body = &bodies[bi];
        if opaque(body) || body.small || body.is_entry || body.is_worker || body.is_teardown || body.name.ends_with(REGION) {
            return None;
        }
        // Fast pre-check: `body_regions` requires at least 2 candidate
        // non-loop allocations or regionable calls.
        let mut potential = 0usize;
        for blk in &body.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(place, rv) = &st.kind
                    && allocates(rv)
                    && stored_ty(a, body, place, rv).is_some()
                {
                    potential += 1;
                } else if let StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                    | StmtKind::Eval(RValue::Call { func: Callee::Static(n), .. }) = &st.kind
                {
                    let bare = n.trim_start_matches('@');
                    if index.get(bare).is_some_and(|&gi| {
                        regionable(&bodies[gi])
                            && sums.get(bare).is_some_and(|s| s.fresh || s.fills.iter().any(|f| *f))
                    }) {
                        potential += 1;
                    }
                }
                if potential >= 2 {
                    break;
                }
            }
            if potential < 2
                && let Term::Call { func: Callee::Static(n), .. } = &blk.term
            {
                let bare = n.trim_start_matches('@');
                if index.get(bare).is_some_and(|&gi| {
                    regionable(&bodies[gi])
                        && sums.get(bare).is_some_and(|s| s.fresh || s.fills.iter().any(|f| *f))
                }) {
                    potential += 1;
                }
            }
            if potential >= 2 {
                break;
            }
        }
        if potential < 2 {
            return None;
        }
        let mut w = Walk::new(body, sums, a, false);
        w.settle();
        if w.overflowed {
            return None;
        }
        let answered = w.answers.clone();
        w.leave(&answered);
        let gone = w.gone();
        let loops = looping(body);
        let framed: HashSet<Node> = body
            .blocks
            .iter()
            .enumerate()
            .flat_map(|(b, blk)| {
                blk.stmts.iter().enumerate().filter_map(move |(i, st)| match &st.kind {
                    StmtKind::Assign(_, RValue::New { on_stack: true, .. } | RValue::Object { on_stack: true, .. }) => {
                        Some(Node::Site(b as BlockId, i))
                    }
                    _ => None,
                })
            })
            .collect();
        let mut members: Vec<(BlockId, usize, Option<LocalId>)> = Vec::new();
        for (b, blk) in body.blocks.iter().enumerate() {
            if loops.contains(&(b as BlockId)) {
                continue;
            }
            for (i, st) in blk.stmts.iter().enumerate() {
                let StmtKind::Assign(place, rv) = &st.kind else { continue };
                let n = Node::Site(b as BlockId, i);
                let kept = matches!(place, Place::Local(l) if body.locals[*l as usize].borrows.is_some());
                if allocates(rv) && !gone.contains(&n) && !kept && stored_ty(a, body, place, rv).is_some() {
                    members.push((b as BlockId, i, match place {
                        Place::Local(l) => Some(*l),
                        _ => None,
                    }));
                }
            }
        }
        let member_nodes: HashSet<Node> = members.iter().map(|&(b, i, _)| Node::Site(b, i)).collect();
        let mut calls: Vec<CallSite> = Vec::new();
        for site in call_sites(body) {
            if loops.contains(&site.block) || gone.contains(&site.at) {
                continue;
            }
            let bare = site.callee.trim_start_matches('@');
            let (Some(&gi), Some(s)) = (index.get(bare), sums.get(bare)) else { continue };
            if !regionable(&bodies[gi]) || !(s.fresh || s.fills.iter().any(|f| *f)) {
                continue;
            }
            let args: Vec<Operand> = match site.stmt {
                Some(i) => match &body.blocks[site.block as usize].stmts[i].kind {
                    StmtKind::Assign(_, RValue::Call { args, .. }) | StmtKind::Eval(RValue::Call { args, .. }) => args.clone(),
                    _ => continue,
                },
                None => match &body.blocks[site.block as usize].term {
                    Term::Call { args, .. } => args.clone(),
                    _ => continue,
                },
            };
            let fills_ours = args.iter().enumerate().all(|(j, a)| {
                !Summary::flag(&s.fills, j)
                    || {
                        let ns = w.of(a);
                        !ns.is_empty() && ns.iter().all(|n| framed.contains(n) || member_nodes.contains(n))
                    }
            });
            if fills_ours {
                calls.push(site);
            }
        }
        if members.len() + calls.len() < 2 {
            return None;
        }
        let mut graph: HashSet<Node> = HashSet::default();
        for &n in member_nodes.iter().chain(calls.iter().map(|c| &c.at)).chain(framed.iter()) {
            graph.extend(graph_of(&w, n));
        }
        let made: HashSet<Node> = member_nodes.iter().copied().chain(calls.iter().map(|c| c.at)).collect();
        // Nothing outside this frame may hold a member.
        if w.edges.iter().any(|&(held, holder)| made.contains(&held) && holder != held.inside() && !graph.contains(&holder) && holder != held) {
            return None;
        }
        let tainted: Vec<LocalId> = (0..body.locals.len() as LocalId)
            .filter(|l| w.pts_of(*l).iter().any(|n| graph.contains(n)))
            .collect();
        Some((members, calls, tainted))
    };

    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let max_threads = cores.clamp(1, 16);
    let plans: Vec<(usize, RegionPlan)> = if bodies.len() >= 128 && max_threads > 1 {
        let chunk_len = bodies.len().div_ceil(max_threads);
        let bodies_ref = &*bodies;
        let plan_ref = &plan_one;
        let native_classes = crate::own::table::native_classes_handle();
        std::thread::scope(|s| {
            let handles: Vec<_> = (0..max_threads)
                .filter_map(|t| {
                    let lo = t * chunk_len;
                    let hi = (lo + chunk_len).min(bodies_ref.len());
                    if lo >= hi {
                        return None;
                    }
                    let nc = std::sync::Arc::clone(&native_classes);
                    Some(s.spawn(move || {
                        crate::own::table::with_native_classes(nc, || {
                            let mut out = Vec::new();
                            for bi in lo..hi {
                                if let Some(p) = plan_ref(bi, bodies_ref) {
                                    out.push((bi, p));
                                }
                            }
                            out
                        })
                    }))
                })
                .collect();
            let mut merged = Vec::new();
            for h in handles {
                merged.extend(h.join().expect("storage regions worker panicked"));
            }
            merged
        })
    } else {
        (0..bodies.len())
            .filter_map(|bi| plan_one(bi, bodies).map(|p| (bi, p)))
            .collect()
    };

    for (bi, plan) in plans {
        let (members, calls, tainted) = plan;
        let body = &mut bodies[bi];
        let r = body.new_temp(crate::ty::Ty::Region, crate::ty::Repr::F64);
        for site in &calls {
            let Some((name, args)) = site_args(body, site) else { continue };
            let bare = name.trim_start_matches('@').to_string();
            let v = format!("{bare}{REGION}");
            if variants.insert(bare.clone(), v.clone()).is_none() {
                pending.push(bare);
            }
            *name = if name.starts_with('@') { format!("@{v}") } else { v };
            args.push(Operand::Copy(Place::Local(r)));
        }
        let defs = def_counts(body);
        let mut members = members;
        members.sort_by_key(|m| std::cmp::Reverse((m.0, m.1)));
        for (b, i, l) in members {
            let l = if let Some(l) = l.filter(|l| defs[*l as usize] == 1) {
                l
            } else {
                let StmtKind::Assign(place, rv) = body.blocks[b as usize].stmts[i].kind.clone() else { continue };
                let Some(ty) = stored_ty(a, body, &place, &rv) else { continue };
                let tmp = body.new_temp(ty, crate::ty::Repr::F64);
                let span = body.blocks[b as usize].stmts[i].span;
                body.blocks[b as usize].stmts[i] = Stmt::new(StmtKind::Assign(Place::Local(tmp), rv), span);
                body.blocks[b as usize].stmts.insert(
                    i + 1,
                    Stmt::new(StmtKind::Assign(place, RValue::Use(Operand::Copy(Place::Local(tmp)))), span),
                );
                tmp
            };
            body.locals[l as usize].region = Some(r);
        }
        for l in tainted {
            let d = &mut body.locals[l as usize];
            if d.borrows.is_none() {
                d.borrows = Some(r);
            }
        }
        mark_holders(body, r);
        let span = body.blocks[ENTRY as usize].span;
        body.blocks[ENTRY as usize].stmts.insert(
            0,
            Stmt::new(
                StmtKind::Assign(Place::Local(r), RValue::Call { func: Callee::Runtime("ts_region_new"), args: Vec::new() }),
                span,
            ),
        );
    }
}

/// MLKit-style resettable loop regions: a non-escaping cluster of allocations
/// (such as a batch container and the objects pushed into it) whose owning
/// locals all become dead at an in-loop re-initialisation point (`values = []`)
/// lives in one region reset in O(1) via `ts_region_reset` at every reset site.
fn reset_regions(bodies: &mut [Body], sums: &Summaries, a: &LayoutView<'_>) {
    for body in bodies.iter_mut() {
        if opaque(body)
            || body.small
            || body.is_worker
            || body.is_teardown
            || body.coroutine.is_some()
            || body.name.ends_with(REGION)
        {
            continue;
        }
        let loops = looping(body);
        if loops.is_empty() || loops.contains(&ENTRY) {
            continue;
        }
        struct ResetPlan {
            members: Vec<(BlockId, usize, Option<LocalId>)>,
            tainted: Vec<LocalId>,
            holders: Vec<LocalId>,
            resets: Vec<(BlockId, usize)>,
        }
        let plans: Vec<ResetPlan> = {
            let has_alloc = body.blocks.iter().any(|blk| {
                blk.stmts.iter().any(|st| {
                    let StmtKind::Assign(place, rv) = &st.kind else { return false };
                    !matches!(
                        rv,
                        RValue::New { on_stack: true, .. }
                            | RValue::Object { on_stack: true, .. }
                            | RValue::Array { on_stack: true, .. }
                            | RValue::Tuple { on_stack: true, .. }
                            | RValue::IfaceNew { on_stack: true, .. }
                    ) && allocates(rv)
                        && stored_ty(a, body, place, rv).is_some()
                })
            });
            if !has_alloc {
                continue;
            }
            let mut w = Walk::new(body, sums, a, false);
            w.settle();
            if w.overflowed {
                continue;
            }
            let answered = w.answers.clone();
            w.leave(&answered);
            let gone = w.gone();
            let mut sites: Vec<(BlockId, usize, Option<LocalId>)> = Vec::new();
            for (b, blk) in body.blocks.iter().enumerate() {
                for (i, st) in blk.stmts.iter().enumerate() {
                    let StmtKind::Assign(place, rv) = &st.kind else { continue };
                    if matches!(
                        rv,
                        RValue::New { on_stack: true, .. }
                            | RValue::Object { on_stack: true, .. }
                            | RValue::Array { on_stack: true, .. }
                            | RValue::Tuple { on_stack: true, .. }
                            | RValue::IfaceNew { on_stack: true, .. }
                    ) {
                        continue;
                    }
                    let n = Node::Site(b as BlockId, i);
                    let placed_local = matches!(
                        place,
                        Place::Local(l)
                            if body.locals[*l as usize].borrows.is_some()
                                || body.locals[*l as usize].region.is_some()
                                || body.locals[*l as usize].on_stack
                    );
                    if allocates(rv)
                        && !gone.contains(&n)
                        && !placed_local
                        && stored_ty(a, body, place, rv).is_some()
                    {
                        sites.push((
                            b as BlockId,
                            i,
                            match place {
                                Place::Local(l) => Some(*l),
                                _ => None,
                            },
                        ));
                    }
                }
            }
            if !sites.iter().any(|(b, _, _)| loops.contains(b)) {
                continue;
            }
            let site_idx: HashMap<Node, usize> = sites
                .iter()
                .enumerate()
                .map(|(k, &(b, i, _))| (Node::Site(b, i), k))
                .collect();
            let mut parent: Vec<usize> = (0..sites.len()).collect();
            fn find(parent: &mut [usize], mut x: usize) -> usize {
                while parent[x] != x {
                    parent[x] = parent[parent[x]];
                    x = parent[x];
                }
                x
            }
            let unite = |parent: &mut [usize], x: usize, y: usize| {
                let rx = find(parent, x);
                let ry = find(parent, y);
                if rx != ry {
                    parent[rx] = ry;
                }
            };
            let base_site = |n: Node| -> Option<usize> {
                match n {
                    Node::Site(b, i) | Node::SiteInside(b, i) => site_idx.get(&Node::Site(b, i)).copied(),
                    _ => None,
                }
            };
            for &(held, holder) in &w.edges {
                if let (Some(u), Some(v)) = (base_site(held), base_site(holder)) {
                    unite(&mut parent, u, v);
                }
            }
            for pts in &w.pts {
                let mut first = None;
                for &n in pts {
                    if let Some(u) = base_site(n) {
                        if let Some(f) = first {
                            unite(&mut parent, f, u);
                        } else {
                            first = Some(u);
                        }
                    }
                }
            }
            let mut comps: HashMap<usize, Vec<(BlockId, usize, Option<LocalId>)>> = HashMap::default();
            for (k, &s) in sites.iter().enumerate() {
                let root = find(&mut parent, k);
                comps.entry(root).or_default().push(s);
            }
            let live_out = crate::mir::live_out_sets(body);
            let mut out = Vec::new();
            let mut claimed_locals: HashSet<LocalId> = HashSet::default();
            let mut comp_list: Vec<_> = comps.into_values().collect();
            comp_list.sort_by_key(|c| c.first().map(|&(b, i, _)| (b, i)).unwrap_or((0, 0)));
            for comp in comp_list {
                if comp.len() < 2 || !comp.iter().any(|(b, _, _)| loops.contains(b)) {
                    continue;
                }
                let comp_nodes: HashSet<Node> = comp.iter().map(|&(b, i, _)| Node::Site(b, i)).collect();
                let mut graph: HashSet<Node> = HashSet::default();
                for &n in &comp_nodes {
                    graph.extend(graph_of(&w, n));
                }
                // No foreign site may be pulled into the graph, and nothing outside may hold a member.
                if graph.iter().any(|n| matches!(n, Node::Site(..)) && !comp_nodes.contains(n)) {
                    continue;
                }
                if w.edges.iter().any(|&(held, holder)| {
                    comp_nodes.contains(&held)
                        && holder != held
                        && holder != held.inside()
                        && !graph.contains(&holder)
                }) {
                    continue;
                }
                let tainted: Vec<LocalId> = (0..body.locals.len() as LocalId)
                    .filter(|l| w.pts_of(*l).iter().any(|n| graph.contains(n)))
                    .collect();
                let tainted_set: HashSet<LocalId> = tainted.iter().copied().collect();
                if tainted.iter().any(|&l| {
                    let d = &body.locals[l as usize];
                    body.params.contains(&l)
                        || d.borrows.is_some_and(|b| !tainted_set.contains(&b))
                        || d.region.is_some()
                        || d.on_stack
                        || claimed_locals.contains(&l)
                }) {
                    continue;
                }
                // Check whether the component is internally closed: every RC-managed
                // value ever stored inside any member of `comp` is itself a member of
                // `comp` (or `null`/`undefined`). When true, loads out of fields or
                // elements of `holder_seed` locals can only yield members of the
                // resettable region (or `null`/`undefined`), so multi-def locals like
                // bounds-checked `arr[i]` + `undefined` are region-member holders too.
                let comp_closed = {
                    let only_comp_nodes = graph.iter().all(|n| match n {
                        Node::Site(b, i) | Node::SiteInside(b, i) => comp_nodes.contains(&Node::Site(*b, *i)),
                        _ => false,
                    });
                    let no_external_edge = !w
                        .edges
                        .iter()
                        .any(|&(held, holder)| graph.contains(&holder) && !graph.contains(&held));
                    if only_comp_nodes && no_external_edge {
                        let bits: HashSet<LocalId> = body
                            .blocks
                            .iter()
                            .flat_map(|blk| blk.stmts.iter())
                            .filter_map(|st| match &st.kind {
                                StmtKind::Assign(Place::Local(l), RValue::ToBits(_)) => Some(*l),
                                _ => None,
                            })
                            .collect();
                        let null_only = null_only_locals(body);
                        let known_in_graph = |o: &Operand| match o {
                            Operand::Const(c) => !matches!(c, Const::Str(_)),
                            _ => match o.local() {
                                Some(l) => {
                                    let d = &body.locals[l as usize];
                                    (!crate::mir::rc_managed(&d.ty) && !d.boxed && !d.cell && !bits.contains(&l))
                                        || null_only[l as usize]
                                        || (objectish(&d.ty)
                                            && !d.boxed
                                            && !d.cell
                                            && !bits.contains(&l)
                                            && !w.pts_of(l).is_empty()
                                            && w.pts_of(l).iter().all(|n| graph.contains(n)))
                                }
                                None => false,
                            },
                        };
                        let sites_ok = comp.iter().all(|&(b, i, _)| {
                            let StmtKind::Assign(place, rv) = &body.blocks[b as usize].stmts[i].kind else {
                                return false;
                            };
                            let Some(ty) = stored_ty(a, body, place, rv) else { return false };
                            if matches!(ty.inner(), crate::ty::Ty::Map(k, _) if k.is_str()) {
                                return false;
                            }
                            let fields = match rv {
                                RValue::Closure { env, .. } => env
                                    .iter()
                                    .map(|o| match o.local() {
                                        Some(x) if body.locals[x as usize].boxed => None,
                                        Some(x) => Some(body.locals[x as usize].ty.clone()),
                                        None => Some(crate::ty::Ty::Void),
                                    })
                                    .collect(),
                                _ => site_field_types(a, &ty),
                            };
                            let Some(fields) = fields else { return false };
                            if !fields.iter().all(|t| !crate::mir::rc_managed(t) || objectish(t)) {
                                return false;
                            }
                            if matches!(rv, RValue::Object { spread, .. } if !spread.is_empty()) {
                                return false;
                            }
                            let parts: Vec<&Operand> = match rv {
                                RValue::New { args, .. } => args.iter().collect(),
                                RValue::Object { fields, .. } => fields.iter().collect(),
                                RValue::Array { items, .. } => items.iter().collect(),
                                RValue::Closure { env, .. } => env.iter().collect(),
                                _ => Vec::new(),
                            };
                            parts.iter().all(|o| known_in_graph(o))
                        });
                        let touches_graph = |o: &Operand| w.of(o).iter().any(|n| graph.contains(n));
                        let call_clean = |func: &Callee, args: &[Operand]| -> bool {
                            match func {
                                Callee::Runtime(name) => {
                                    let own = crate::rt::find(name).map_or(crate::rt::Own::DEFAULT, |r| r.own);
                                    match own.keeps {
                                        Keeps::Nothing => true,
                                        Keeps::Into(which) => {
                                            !args.first().is_some_and(touches_graph)
                                                || which.iter().all(|&j| {
                                                    args.get(j as usize).is_none_or(&known_in_graph)
                                                })
                                        }
                                        Keeps::Any => {
                                            matches!(own.contents, crate::rt::Contents::Untouched)
                                                || !args.iter().any(touches_graph)
                                        }
                                    }
                                }
                                Callee::Intrinsic(..) => true,
                                Callee::Static(name) => match sums.get(name.trim_start_matches('@')) {
                                    Some(s) => args.iter().enumerate().all(|(j, arg)| {
                                        !touches_graph(arg)
                                            || (!Summary::flag(&s.dirties, j)
                                                && !Summary::flag(&s.fills, j)
                                                && (0..args.len()).all(|i| {
                                                    !s.held_by
                                                        .get(i)
                                                        .is_some_and(|row| Summary::flag(row, j))
                                                        || known_in_graph(&args[i])
                                                }))
                                    }),
                                    None => !args.iter().any(touches_graph),
                                },
                                Callee::Native(sig) => {
                                    if !sig.flags.has(crate::ty::NativeFlags::NO_CALLBACKS) {
                                        !args.iter().any(touches_graph)
                                    } else {
                                        args.iter().enumerate().all(|(j, arg)| {
                                            !touches_graph(arg)
                                                || sig.params.get(j).is_some_and(|p| p.nocapture || p.readonly)
                                        })
                                    }
                                }
                                _ => !args.iter().any(touches_graph),
                            }
                        };
                        let mut stores_clean = sites_ok;
                        if stores_clean {
                            'check_body: for (bi, blk) in body.blocks.iter().enumerate() {
                                for (si, st) in blk.stmts.iter().enumerate() {
                                    if comp_nodes.contains(&Node::Site(bi as BlockId, si)) {
                                        continue;
                                    }
                                    match &st.kind {
                                        StmtKind::Assign(Place::Field { owner, index, .. }, rv)
                                            if !rc_managed_field(a, owner, *index) =>
                                        {
                                            if let RValue::Call { func, args } = rv
                                                && !call_clean(func, args)
                                            {
                                                stores_clean = false;
                                                break 'check_body;
                                            }
                                        }
                                        StmtKind::Assign(
                                            Place::Field { base, .. }
                                            | Place::Index { base, .. }
                                            | Place::Cell(base),
                                            rv,
                                        ) => {
                                            if w.pts_of(*base).iter().any(|n| graph.contains(n)) {
                                                let ok_store = match rv {
                                                    RValue::Use(o) => known_in_graph(o),
                                                    _ => false,
                                                };
                                                if !ok_store {
                                                    stores_clean = false;
                                                    break 'check_body;
                                                }
                                            }
                                            if let RValue::Call { func, args } = rv
                                                && !call_clean(func, args)
                                            {
                                                stores_clean = false;
                                                break 'check_body;
                                            }
                                        }
                                        StmtKind::Assign(_, RValue::Call { func, args })
                                        | StmtKind::Eval(RValue::Call { func, args })
                                            if !call_clean(func, args) =>
                                        {
                                            stores_clean = false;
                                            break 'check_body;
                                        }
                                        _ => {}
                                    }
                                }
                                match &blk.term {
                                    Term::Call { func, args, dest, .. } => {
                                        if let Some(
                                            Place::Field { base, .. }
                                            | Place::Index { base, .. }
                                            | Place::Cell(base),
                                        ) = dest
                                            && w.pts_of(*base).iter().any(|n| graph.contains(n))
                                        {
                                            stores_clean = false;
                                            break 'check_body;
                                        }
                                        if !call_clean(func, args) {
                                            stores_clean = false;
                                            break 'check_body;
                                        }
                                    }
                                    Term::Await {
                                        dest:
                                            Some(
                                                Place::Field { base, .. }
                                                | Place::Index { base, .. }
                                                | Place::Cell(base),
                                            ),
                                        ..
                                    } if w.pts_of(*base).iter().any(|n| graph.contains(n)) => {
                                        stores_clean = false;
                                        break 'check_body;
                                    }
                                    _ => {}
                                }
                            }
                        }
                        stores_clean
                    } else {
                        false
                    }
                };
                // Check which tainted locals will be region holders vs pure borrowed reads so
                // `own::count` never emits a `drop` on a stale pointer after `ts_region_reset`.
                #[derive(Clone, Copy)]
                enum HolderDef {
                    Local(LocalId),
                    LoadBase(LocalId),
                    Other,
                }
                let defs = def_counts(body);
                let mut holder_seed: HashSet<LocalId> = comp
                    .iter()
                    .filter_map(|&(_, _, l)| l.filter(|&l| defs[l as usize] == 1))
                    .collect();
                let mut local_defs: HashMap<LocalId, Vec<HolderDef>> = HashMap::default();
                let mut term_written: HashSet<LocalId> = HashSet::default();
                let mut moved_set: HashSet<LocalId> = HashSet::default();
                for (bi, blk) in body.blocks.iter().enumerate() {
                    for (si, st) in blk.stmts.iter().enumerate() {
                        if let StmtKind::Assign(Place::Local(l), rv) = &st.kind {
                            if comp_nodes.contains(&Node::Site(bi as BlockId, si)) {
                                // Site in `comp` becomes a region-allocated temp copied into `l`.
                                local_defs.entry(*l).or_default().push(HolderDef::Local(*l));
                            } else {
                                match rv {
                                    RValue::Use(Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m))) => {
                                        local_defs.entry(*l).or_default().push(HolderDef::Local(*m));
                                    }
                                    RValue::Use(Operand::Const(Const::Undef | Const::Null)) => {}
                                    RValue::Load(Place::Field { base, .. } | Place::Index { base, .. })
                                        if comp_closed =>
                                    {
                                        local_defs.entry(*l).or_default().push(HolderDef::LoadBase(*base));
                                    }
                                    _ => local_defs.entry(*l).or_default().push(HolderDef::Other),
                                }
                            }
                        }
                        if let StmtKind::Assign(_, rv) | StmtKind::Eval(rv) = &st.kind {
                            crate::mir::rvalue_reads(rv, &mut |o| {
                                if let Operand::Move(Place::Local(l)) = o {
                                    moved_set.insert(*l);
                                }
                            });
                        }
                    }
                    if let Some(l) = crate::mir::terminator_writes(&blk.term) {
                        term_written.insert(l);
                    }
                }
                let mut changed = true;
                while changed {
                    changed = false;
                    for &l in &tainted {
                        if holder_seed.contains(&l) || term_written.contains(&l) {
                            continue;
                        }
                        let d = &body.locals[l as usize];
                        if d.boxed || d.cell || !objectish(&d.ty) {
                            continue;
                        }
                        let pts = w.pts_of(l);
                        if pts.is_empty() || !pts.iter().all(|n| graph.contains(n)) {
                            continue;
                        }
                        if let Some(ds) = local_defs.get(&l)
                            && !ds.is_empty()
                            && ds.iter().all(|d| match *d {
                                HolderDef::Local(m) => m == l || holder_seed.contains(&m),
                                HolderDef::LoadBase(base) => holder_seed.contains(&base),
                                HolderDef::Other => false,
                            })
                        {
                            holder_seed.insert(l);
                            changed = true;
                        }
                    }
                }
                let safe_tainted = tainted.iter().all(|&l| {
                    let d = &body.locals[l as usize];
                    if holder_seed.contains(&l)
                        || !(crate::mir::rc_managed(&d.ty) && crate::own::table::runtime_counts(&d.ty))
                    {
                        return true;
                    }
                    // Otherwise must be a single non-moved borrowed read out of a tainted container.
                    defs[l as usize] == 1 && !moved_set.contains(&l) && !term_written.contains(&l)
                });
                if !safe_tainted {
                    continue;
                }
                let mut resets: Vec<(BlockId, usize)> = Vec::new();
                for &(b, i, _) in &comp {
                    if !loops.contains(&b) {
                        continue;
                    }
                    let fake = CallSite { block: b, stmt: Some(i), callee: String::new(), at: Node::Site(b, i) };
                    let live = live_at(body, &live_out, &fake);
                    if !live.iter().any(|l| tainted_set.contains(l)) {
                        resets.push((b, i));
                    }
                }
                if resets.is_empty() {
                    continue;
                }
                let holders: Vec<LocalId> = tainted
                    .iter()
                    .copied()
                    .filter(|&l| {
                        let d = &body.locals[l as usize];
                        holder_seed.contains(&l)
                            && !d.boxed
                            && !d.cell
                            && crate::mir::rc_managed(&d.ty)
                    })
                    .collect();
                claimed_locals.extend(&tainted);
                out.push(ResetPlan { members: comp, tainted, holders, resets });
            }
            out
        };
        if plans.is_empty() {
            continue;
        }
        // Apply plans in reverse statement order per block so insertion indices stay valid.
        let mut r_locals: Vec<(LocalId, Vec<(BlockId, usize)>)> = Vec::new();
        for ResetPlan { members, tainted, holders, resets } in plans {
            let r = body.new_temp(crate::ty::Ty::Region, crate::ty::Repr::F64);
            let defs = def_counts(body);
            let mut members = members;
            members.sort_by_key(|m| std::cmp::Reverse((m.0, m.1)));
            // Track resets adjusted if any split inserts a statement before a reset in the same block.
            let mut adj_resets = resets;
            for (b, i, l) in members {
                let l = if let Some(l) = l.filter(|l| defs[*l as usize] == 1) {
                    l
                } else {
                    let StmtKind::Assign(place, rv) = body.blocks[b as usize].stmts[i].kind.clone() else { continue };
                    let Some(ty) = stored_ty(a, body, &place, &rv) else { continue };
                    let tmp = body.new_temp(ty, crate::ty::Repr::F64);
                    let span = body.blocks[b as usize].stmts[i].span;
                    body.blocks[b as usize].stmts[i] = Stmt::new(StmtKind::Assign(Place::Local(tmp), rv), span);
                    body.blocks[b as usize].stmts.insert(
                        i + 1,
                        Stmt::new(StmtKind::Assign(place, RValue::Use(Operand::Copy(Place::Local(tmp)))), span),
                    );
                    for (rb, ri) in &mut adj_resets {
                        if *rb == b && *ri > i {
                            *ri += 1;
                        }
                    }
                    tmp
                };
                body.locals[l as usize].region = Some(r);
            }
            for &l in &tainted {
                let d = &mut body.locals[l as usize];
                if d.borrows.is_none() {
                    d.borrows = Some(r);
                }
            }
            mark_holders(body, r);
            for &l in &holders {
                body.locals[l as usize].region = Some(r);
            }
            r_locals.push((r, adj_resets));
        }
        // Insert `ts_region_reset(r)` before each reset point (sorted descending per block).
        let mut all_resets: Vec<(BlockId, usize, LocalId)> = Vec::new();
        for (r, resets) in &r_locals {
            for &(b, i) in resets {
                all_resets.push((b, i, *r));
            }
        }
        all_resets.sort_by_key(|&(b, i, _)| std::cmp::Reverse((b, i)));
        for (b, i, r) in all_resets {
            let span = body.blocks[b as usize].stmts[i].span;
            body.blocks[b as usize].stmts.insert(
                i,
                Stmt::new(
                    StmtKind::Eval(RValue::Call {
                        func: Callee::Runtime("ts_region_reset"),
                        args: vec![Operand::Copy(Place::Local(r))],
                    }),
                    span,
                ),
            );
        }
        let span = body.blocks[ENTRY as usize].span;
        for (r, _) in r_locals {
            body.blocks[ENTRY as usize].stmts.insert(
                0,
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(r),
                        RValue::Call { func: Callee::Runtime("ts_region_new"), args: Vec::new() },
                    ),
                    span,
                ),
            );
        }
    }
}

/// How many times each local is assigned.
fn def_counts(body: &Body) -> Vec<u32> {
    let mut n = vec![0u32; body.locals.len()];
    // A parameter arrives holding the caller's value.
    for &p in &body.params {
        n[p as usize] += 1;
    }
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(l), _) = &st.kind {
                n[*l as usize] += 1;
            }
        }
        if let Some(l) = crate::mir::terminator_writes(&blk.term) {
            n[l as usize] += 1;
        }
    }
    n
}

/// A local whose every assignment is an allocation into the region, or a
/// copy of a local that is, names a member wherever it is read, and the
/// region rather than a count keeps what it names.
fn mark_holders(body: &mut Body, r: LocalId) {
    let n = body.locals.len();
    let mut defs: Vec<Vec<Option<LocalId>>> = vec![Vec::new(); n];
    let mut other = vec![false; n];
    for blk in &body.blocks {
        for st in &blk.stmts {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            match rv {
                RValue::Use(Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m))) => {
                    defs[*l as usize].push(Some(*m));
                }
                RValue::Use(Operand::Const(Const::Undef)) => {}
                _ => defs[*l as usize].push(None),
            }
        }
        if let Some(l) = crate::mir::terminator_writes(&blk.term) {
            other[l as usize] = true;
        }
    }
    let mut holder: Vec<bool> = (0..n).map(|l| body.locals[l].region == Some(r) && defs[l].len() == 1 && !other[l]).collect();
    let mut changed = true;
    while changed {
        changed = false;
        for l in 0..n {
            if holder[l] || other[l] || defs[l].is_empty() || body.params.contains(&(l as LocalId)) {
                continue;
            }
            if defs[l].iter().all(|d| d.is_some_and(|m| holder[m as usize])) {
                holder[l] = true;
                changed = true;
            }
        }
    }
    for (local, held) in body.locals.iter_mut().zip(&holder) {
        if *held {
            local.region = Some(r);
        }
    }
}

/// What one body holding a region says about its members, for `seal`.
struct Sealing {
    name: String,
    placed: HashSet<Node>,
    /// Objects in the body's frame, whose count is the persistent no-op as a
    /// member's is.
    frames: HashSet<Node>,
    frame_locals: Vec<LocalId>,
    calls: Vec<(Node, String)>,
    /// Each call to a variant, with what it was handed: `None` for an
    /// argument the walk cannot see, otherwise the values it may be, a
    /// constant being none at all.
    handed: Vec<Handed>,
    /// Each string a helper keeps inside an object, by the objects it may
    /// keep it in: a table's key is let go of by the table's release, which a
    /// constant's is not.
    kept_strings: Vec<(Vec<Node>, Constant)>,
    answers: Vec<Node>,
    edges: Vec<(Node, Node)>,
    /// Objects something was stored into whose source the walk cannot see.
    unknown: HashSet<Node>,
    /// Each member that may need nothing released, with the types of what
    /// it holds and whether it is a table keyed by strings.
    sites: Vec<(Node, LocalId, Vec<crate::ty::Ty>, bool)>,
    params: Vec<Node>,
    /// The sole region local held by this body (if exactly one), along with
    /// each local's points-to set, used after sealing to mark pure reads out
    /// of sealed region containers as region members too.
    single_region: Option<LocalId>,
    pts: Vec<Vec<Node>>,
}

/// A call to a variant: its name, what it was handed, and which of its
/// arguments are constants.
type Handed = (String, Vec<Option<Vec<Node>>>, Vec<Constant>);

/// Whether a string handed on is a constant: written in the program, or a
/// parameter every caller hands one.
#[derive(Clone, Copy, PartialEq)]
enum Constant {
    Yes,
    Param(u32),
    No,
}

/// Locals whose every definition in `body` is `Const::Null` or `Const::Undef`
/// (directly or through local copies). Storing such a local into a field or
/// passing it to a region variant never stores an untracked heap object.
fn null_only_locals(body: &Body) -> Vec<bool> {
    let n = body.locals.len();
    let mut bad = vec![false; n];
    let mut has_null_const = vec![false; n];
    let mut copy_srcs: Vec<Vec<LocalId>> = vec![Vec::new(); n];
    for &p in &body.params {
        bad[p as usize] = true;
    }
    for (i, d) in body.locals.iter().enumerate() {
        if d.boxed || d.cell {
            bad[i] = true;
        }
    }
    for blk in &body.blocks {
        for st in &blk.stmts {
            match &st.kind {
                StmtKind::Assign(Place::Local(l), rv) => {
                    let idx = *l as usize;
                    match rv {
                        RValue::Use(Operand::Const(Const::Null | Const::Undef)) => {
                            has_null_const[idx] = true;
                        }
                        RValue::Use(Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m)))
                        | RValue::Load(Place::Local(m)) => {
                            if *m != *l {
                                copy_srcs[idx].push(*m);
                            }
                        }
                        _ => bad[idx] = true,
                    }
                }
                StmtKind::Assign(Place::Cell(l), _) => {
                    bad[*l as usize] = true;
                }
                _ => {}
            }
        }
        if let Some(l) = crate::mir::terminator_writes(&blk.term) {
            bad[l as usize] = true;
        }
        match &blk.term {
            Term::Call { dest: Some(Place::Cell(l)), .. }
            | Term::Await { dest: Some(Place::Cell(l)), .. } => {
                bad[*l as usize] = true;
            }
            _ => {}
        }
    }
    let mut null_only = vec![false; n];
    let mut changed = true;
    while changed {
        changed = false;
        for l in 0..n {
            if null_only[l] || bad[l] {
                continue;
            }
            if !has_null_const[l] && copy_srcs[l].is_empty() {
                continue;
            }
            if copy_srcs[l].iter().all(|&m| null_only[m as usize]) {
                null_only[l] = true;
                changed = true;
            }
        }
    }
    null_only
}

/// Locals whose every non-`undefined` definition in `body` is `Const::Str(_)`
/// (directly or through local copies). Using such a local as a map key stores
/// only a persistent string literal that needs no release.
fn const_str_locals(body: &Body) -> Vec<bool> {
    let n = body.locals.len();
    let mut bad = vec![false; n];
    let mut has_str_const = vec![false; n];
    let mut copy_srcs: Vec<Vec<LocalId>> = vec![Vec::new(); n];
    for &p in &body.params {
        bad[p as usize] = true;
    }
    for (i, d) in body.locals.iter().enumerate() {
        if d.boxed || d.cell {
            bad[i] = true;
        }
    }
    for blk in &body.blocks {
        for st in &blk.stmts {
            match &st.kind {
                StmtKind::Assign(Place::Local(l), rv) => {
                    let idx = *l as usize;
                    match rv {
                        RValue::Use(Operand::Const(Const::Str(_))) => {
                            has_str_const[idx] = true;
                        }
                        RValue::Use(Operand::Const(Const::Undef)) => {}
                        RValue::Use(Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m)))
                        | RValue::Load(Place::Local(m)) => {
                            if *m != *l {
                                copy_srcs[idx].push(*m);
                            }
                        }
                        _ => bad[idx] = true,
                    }
                }
                StmtKind::Assign(Place::Cell(l), _) => {
                    bad[*l as usize] = true;
                }
                _ => {}
            }
        }
        if let Some(l) = crate::mir::terminator_writes(&blk.term) {
            bad[l as usize] = true;
        }
        match &blk.term {
            Term::Call { dest: Some(Place::Cell(l)), .. }
            | Term::Await { dest: Some(Place::Cell(l)), .. } => {
                bad[*l as usize] = true;
            }
            _ => {}
        }
    }
    let mut const_str = vec![false; n];
    let mut changed = true;
    while changed {
        changed = false;
        for l in 0..n {
            if const_str[l] || bad[l] {
                continue;
            }
            if !has_str_const[l] && copy_srcs[l].is_empty() {
                continue;
            }
            if copy_srcs[l].iter().all(|&m| const_str[m as usize]) {
                const_str[l] = true;
                changed = true;
            }
        }
    }
    const_str
}

fn sealing(body: &Body, sums: &Summaries, a: &LayoutView<'_>) -> Sealing {
    let mut w = Walk::new(body, sums, a, true);
    w.settle();
    if w.overflowed {
        let params: Vec<Node> = (0..body.params.len() as u32)
            .flat_map(|i| [Node::Param(i), Node::ParamInside(i)])
            .collect();
        let unknown: HashSet<Node> = params.iter().copied().collect();
        return Sealing {
            name: body.name.clone(),
            placed: HashSet::default(),
            frames: HashSet::default(),
            frame_locals: Vec::new(),
            calls: Vec::new(),
            handed: Vec::new(),
            kept_strings: Vec::new(),
            answers: vec![Node::Out],
            edges: Vec::new(),
            unknown,
            sites: Vec::new(),
            params,
            single_region: None,
            pts: Vec::new(),
        };
    }
    // The regions this body holds: the one a variant is handed last, and any
    // it makes itself.
    let mut regions: HashSet<LocalId> = HashSet::default();
    if body.name.ends_with(REGION)
        && let Some(r) = body.params.last()
    {
        regions.insert(*r);
    }
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(l), RValue::Call { func: Callee::Runtime("ts_region_new"), .. }) = &st.kind {
                regions.insert(*l);
            }
        }
    }
    // A pointer carried as bits is a number to its type and an object to
    // whoever stores it, so a value defined that way is never known.
    let bits: HashSet<LocalId> = body
        .blocks
        .iter()
        .flat_map(|blk| blk.stmts.iter())
        .filter_map(|st| match &st.kind {
            StmtKind::Assign(Place::Local(l), RValue::ToBits(_)) => Some(*l),
            _ => None,
        })
        .collect();
    let objectish_local =
        |l: LocalId| objectish(&body.locals[l as usize].ty) || body.locals[l as usize].boxed || bits.contains(&l);
    let null_only = null_only_locals(body);
    let const_str = const_str_locals(body);
    let known = |o: &Operand| match o {
        Operand::Const(_) => true,
        _ => match o.local() {
            Some(l) => !objectish_local(l) || null_only[l as usize] || !w.pts_of(l).is_empty(),
            None => false,
        },
    };
    let single_region = if regions.len() == 1 { regions.iter().next().copied() } else { None };
    let mut s = Sealing {
        name: body.name.clone(),
        placed: HashSet::default(),
        frames: HashSet::default(),
        frame_locals: Vec::new(),
        calls: Vec::new(),
        handed: Vec::new(),
        kept_strings: Vec::new(),
        answers: w.answers.clone(),
        edges: w.edges.clone(),
        unknown: HashSet::default(),
        sites: Vec::new(),
        params: (0..body.params.len() as u32).flat_map(|j| [Node::Param(j), Node::ParamInside(j)]).collect(),
        single_region,
        pts: if single_region.is_some() { w.pts.clone() } else { Vec::new() },
    };
    let field_types = |ty: &crate::ty::Ty| site_field_types(a, ty);
    let string_keyed = |ty: &crate::ty::Ty| matches!(ty.inner(), crate::ty::Ty::Map(k, _) if k.is_str());
    let constant = |o: &Operand| match o {
        Operand::Const(_) => Constant::Yes,
        _ => match o.local() {
            Some(l) if const_str[l as usize] => Constant::Yes,
            Some(l) => match body.params.iter().position(|p| *p == l) {
                Some(j) => Constant::Param(j as u32),
                None => Constant::No,
            },
            None => Constant::No,
        },
    };
    for (b, blk) in body.blocks.iter().enumerate() {
        for (i, st) in blk.stmts.iter().enumerate() {
            let n = Node::Site(b as BlockId, i);
            let StmtKind::Assign(place, rv) = &st.kind else { continue };
            match place {
                Place::Local(l) => {
                    if matches!(
                        rv,
                        RValue::New { on_stack: true, .. }
                            | RValue::Object { on_stack: true, .. }
                            | RValue::Array { on_stack: true, .. }
                            | RValue::Tuple { on_stack: true, .. }
                            | RValue::IfaceNew { on_stack: true, .. }
                    ) {
                        s.frames.insert(n);
                        s.frame_locals.push(*l);
                        // A frame object's fields are let go of where its
                        // local dies, and need not be when they hold only
                        // what needs no release.
                        if let Some(fields) = field_types(&body.locals[*l as usize].ty) {
                            s.sites.push((n, *l, fields, string_keyed(&body.locals[*l as usize].ty)));
                        }
                        let parts: Vec<&Operand> = match rv {
                            RValue::New { args, .. } => args.iter().collect(),
                            RValue::Object { fields, spread, .. } => fields.iter().chain(spread.iter().map(|(o, _)| o)).collect(),
                            RValue::Array { items, .. } | RValue::Tuple { items, .. } => items.iter().collect(),
                            _ => Vec::new(),
                        };
                        // A spread copies what its source holds, which no
                        // edge names.
                        let spreads = matches!(rv, RValue::Object { spread, .. } if !spread.is_empty());
                        if spreads || !parts.iter().all(|o| known(o)) {
                            s.unknown.insert(n);
                        }
                    }
                    let in_region = body.locals[*l as usize].region.is_some_and(|r| regions.contains(&r));
                    if in_region && allocates(rv) {
                        s.placed.insert(n);
                        // A closure holds what its environment captured,
                        // and a captured cell is a block of its own that its
                        // release frees.
                        let fields = match rv {
                            RValue::Closure { env, .. } => env
                                .iter()
                                .map(|o| match o.local() {
                                    Some(x) if body.locals[x as usize].boxed => None,
                                    Some(x) => Some(body.locals[x as usize].ty.clone()),
                                    None => Some(crate::ty::Ty::Void),
                                })
                                .collect(),
                            _ => field_types(&body.locals[*l as usize].ty),
                        };
                        if let Some(fields) = fields {
                            s.sites.push((n, *l, fields, string_keyed(&body.locals[*l as usize].ty)));
                        }
                        let parts: Vec<&Operand> = match rv {
                            RValue::New { args, .. } => args.iter().collect(),
                            RValue::Object { fields, .. } => fields.iter().collect(),
                            RValue::Array { items, .. } => items.iter().collect(),
                            RValue::Closure { env, .. } => env.iter().collect(),
                            _ => Vec::new(),
                        };
                        let spreads = matches!(rv, RValue::Object { spread, .. } if !spread.is_empty());
                        if spreads || !parts.iter().all(|o| known(o)) {
                            s.unknown.insert(n);
                        }
                    }
                }
                Place::Field { owner, index, .. } if !objectish_field(a, owner, *index) => {}
                Place::Field { base, .. } | Place::Index { base, .. } | Place::Cell(base) => {
                    let stored_known = match rv {
                        RValue::Use(o) => known(o),
                        RValue::Call { func, args } => answer_named(func, args, sums, &known),
                        _ => false,
                    };
                    if !stored_known {
                        let holders = w.pts_of(*base).to_vec();
                        s.unknown.extend(holders.iter().flat_map(|h| [*h, h.inside()]));
                    }
                }
                Place::Global(_) => {}
            }
        }
        // A call's answer stored straight into an object is a value this
        // body never names.
        let stored = match &blk.term {
            Term::Call { func, args, dest: Some(Place::Field { base, .. } | Place::Index { base, .. } | Place::Cell(base)), .. } => {
                (!answer_named(func, args, sums, &known)).then_some(*base)
            }
            Term::Await { dest: Some(Place::Field { base, .. } | Place::Index { base, .. } | Place::Cell(base)), .. } => Some(*base),
            _ => None,
        };
        if let Some(base) = stored {
            let holders = w.pts_of(base).to_vec();
            s.unknown.extend(holders.iter().flat_map(|h| [*h, h.inside()]));
        }
    }
    let handed = |args: &[Operand]| -> Vec<Option<Vec<Node>>> {
        args.iter()
            .map(|o| match o {
                Operand::Const(_) => Some(Vec::new()),
                _ => {
                    let v = w.of(o);
                    let opaque = o.local().is_some_and(|l| objectish_local(l) && !null_only[l as usize]) && v.is_empty();
                    (!opaque).then_some(v)
                }
            })
            .collect()
    };
    for blk in &body.blocks {
        let mut visit = |func: &Callee, args: &[Operand]| match func {
            Callee::Runtime(name) => {
                let own = crate::rt::find(name).map_or(crate::rt::Own::DEFAULT, |r| r.own);
                if let crate::rt::Keeps::Into(which) = own.keeps
                    && which.iter().any(|&j| args.get(j as usize).is_some_and(|a| !known(a)))
                    && let Some(first) = args.first()
                {
                    s.unknown.extend(w.of(first).iter().flat_map(|h| [*h, h.inside()]));
                }
                let keeps = |j: usize| match own.keeps {
                    crate::rt::Keeps::Any => true,
                    crate::rt::Keeps::Nothing => false,
                    crate::rt::Keeps::Into(which) => which.iter().any(|&k| k as usize == j),
                };
                if let Some(first) = args.first() {
                    let holders = w.of(first);
                    for (j, arg) in args.iter().enumerate().skip(1) {
                        let is_str = match arg {
                            Operand::Const(Const::Str(_)) => true,
                            _ => arg.local().is_some_and(|l| body.locals[l as usize].ty.is_str()),
                        };
                        if is_str && keeps(j) {
                            s.kept_strings.push((holders.clone(), constant(arg)));
                        }
                    }
                }
            }
            Callee::Static(name) if name.trim_start_matches('@').ends_with(REGION) => {
                s.handed.push((name.trim_start_matches('@').to_string(), handed(args), args.iter().map(constant).collect()));
            }
            _ => {}
        };
        for st in &blk.stmts {
            if let StmtKind::Assign(_, RValue::Call { func, args }) | StmtKind::Eval(RValue::Call { func, args }) = &st.kind {
                visit(func, args);
            }
        }
        if let Term::Call { func, args, .. } = &blk.term {
            visit(func, args);
        }
    }
    for site in call_sites(body) {
        if site.callee.trim_start_matches('@').ends_with(REGION) {
            s.calls.push((site.at, site.callee.trim_start_matches('@').to_string()));
        }
    }
    // A frame or region object something may fill with what this body cannot
    // name keeps its release; a variant's own stores are read through its purity.
    let dirty = dirtied(body, &w, sums, a);
    for f in s.frames.iter().chain(s.placed.iter()) {
        if dirty.contains(f) || dirty.contains(&f.inside()) {
            s.unknown.insert(*f);
        }
    }
    s
}

/// Which region members hold only values whose release is nothing, so that
/// freeing the region has nothing of theirs to release and registers no
/// finaliser for them. Those values are members, objects in a frame,
/// constants, what a call to a variant answers or leaves in an argument
/// where every value that variant makes so is one, and a variant's parameter
/// where every call of it hands one. The last two are a fixed point over the
/// variants and their callers, started from all of it holding: a variant
/// that calls itself keeps what it has unless something else it does breaks
/// it.
fn seal(bodies: &mut [Body], sums: &Summaries, a: &LayoutView<'_>) {
    let holders: Vec<usize> = (0..bodies.len())
        .filter(|&i| {
            bodies[i].name.ends_with(REGION)
                || bodies[i].blocks.iter().flat_map(|b| b.stmts.iter()).any(|st| {
                    matches!(&st.kind, StmtKind::Assign(_, RValue::Call { func: Callee::Runtime("ts_region_new"), .. }))
                })
        })
        .collect();
    if holders.is_empty() {
        return;
    }
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let max_threads = cores.clamp(1, 16);
    let facts: Vec<Sealing> = if holders.len() >= 16 && max_threads > 1 {
        let threads = (holders.len() / 8).min(max_threads).max(1);
        let chunk_len = holders.len().div_ceil(threads);
        let bodies_ref = &*bodies;
        let native_classes = crate::own::table::native_classes_handle();
        std::thread::scope(|s| {
            let handles: Vec<_> = holders
                .chunks(chunk_len)
                .map(|slice| {
                    let nc = std::sync::Arc::clone(&native_classes);
                    s.spawn(move || {
                        crate::own::table::with_native_classes(nc, || {
                            slice.iter().map(|&i| sealing(&bodies_ref[i], sums, a)).collect::<Vec<_>>()
                        })
                    })
                })
                .collect();
            let mut merged = Vec::with_capacity(holders.len());
            for h in handles {
                merged.extend(h.join().expect("storage seal worker panicked"));
            }
            merged
        })
    } else {
        holders.iter().map(|&i| sealing(&bodies[i], sums, a)).collect()
    };
    let variants: Vec<usize> = (0..facts.len()).filter(|&k| facts[k].name.ends_with(REGION)).collect();
    let mut pure: HashMap<String, bool> = variants.iter().map(|&k| (facts[k].name.clone(), true)).collect();
    // Which parameters of each variant every caller hands a member.
    let mut member: HashMap<String, Vec<bool>> =
        variants.iter().map(|&k| (facts[k].name.clone(), vec![true; facts[k].params.len() / 2])).collect();
    // Only a variant some caller here calls has callers to ask.
    let called: HashSet<&str> = facts.iter().flat_map(|f| f.handed.iter().map(|(c, _, _)| c.as_str())).collect();
    for (name, flags) in member.iter_mut() {
        if !called.contains(name.as_str()) {
            flags.fill(false);
        }
    }
    // Which string parameters every caller hands a constant.
    let mut constant: HashMap<String, Vec<bool>> = member.clone();
    let ok = |f: &Sealing, pure: &HashMap<String, bool>, member: &HashMap<String, Vec<bool>>, n: Node| {
        f.placed.contains(&n)
            || f.frames.contains(&n)
            || f.calls.iter().any(|(at, c)| *at == n && pure.get(c).copied().unwrap_or(false))
            || matches!(n, Node::Param(j) if member.get(&f.name).and_then(|m| m.get(j as usize)).copied().unwrap_or(false))
    };
    loop {
        let mut changed = false;
        for &k in &variants {
            let f = &facts[k];
            if !pure[&f.name] {
                continue;
            }
            let answers = f.answers.iter().all(|&n| ok(f, &pure, &member, n));
            let fills = f.edges.iter().all(|&(held, holder)| {
                !f.params.contains(&holder) || f.params.contains(&held) || ok(f, &pure, &member, held)
            }) && !f.params.iter().any(|p| f.unknown.contains(p));
            if !(answers && fills) {
                pure.insert(f.name.clone(), false);
                changed = true;
            }
        }
        for f in &facts {
            for (callee, _, consts) in &f.handed {
                let Some(flags) = constant.get(callee).cloned() else { continue };
                for (j, c) in consts.iter().enumerate() {
                    if !flags.get(j).copied().unwrap_or(false) {
                        continue;
                    }
                    let held = match c {
                        Constant::Yes => true,
                        Constant::Param(p) => constant.get(&f.name).and_then(|m| m.get(*p as usize)).copied().unwrap_or(false),
                        Constant::No => false,
                    };
                    if !held {
                        constant.get_mut(callee).expect("a variant's flags")[j] = false;
                        changed = true;
                    }
                }
            }
            for (callee, args, _) in &f.handed {
                let Some(flags) = member.get(callee).cloned() else { continue };
                for (j, arg) in args.iter().enumerate() {
                    if !flags.get(j).copied().unwrap_or(false) {
                        continue;
                    }
                    let held = arg.as_ref().is_some_and(|v| v.iter().all(|&n| ok(f, &pure, &member, n)));
                    if !held {
                        member.get_mut(callee).expect("a variant's flags")[j] = false;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    for (k, &bi) in holders.iter().enumerate() {
        let f = &facts[k];
        // Every frame object here may be what a seal below or in a variant
        // relied on.
        for &l in &f.frame_locals {
            bodies[bi].locals[l as usize].trusted = true;
        }
        let constant_key = |c: &Constant| match c {
            Constant::Yes => true,
            Constant::Param(p) => constant.get(&f.name).and_then(|m| m.get(*p as usize)).copied().unwrap_or(false),
            Constant::No => false,
        };
        let mut candidate: HashSet<Node> = HashSet::default();
        let mut candidate_sites: Vec<(Node, LocalId)> = Vec::new();
        for (n, l, fields, string_keyed) in &f.sites {
            // A frame or region object handed to a variant that is not pure may
            // come back holding what that variant made outside the region (for
            // example a heap-allocated handle or array stored by a `.region`
            // constructor), so it must keep its finaliser.
            let handed_away = f.handed.iter().any(|(callee, args, _)| {
                !pure.get(callee).copied().unwrap_or(false)
                    && args.iter().flatten().any(|v| v.iter().any(|h| h == n || *h == n.inside()))
            });
            if handed_away {
                continue;
            }
            let tracked = fields.iter().all(|t| !crate::mir::rc_managed(t) || objectish(t));
            if !tracked {
                continue;
            }
            // Every string kept in it is a constant, which a table's key has
            // to be for its release to have nothing to let go of.
            let strings = f
                .kept_strings
                .iter()
                .all(|(holders, c)| !holders.iter().any(|h| h == n || *h == n.inside()) || constant_key(c));
            if *string_keyed && !strings {
                continue;
            }
            let inner = n.inside();
            if f.unknown.contains(n) || f.unknown.contains(&inner) {
                continue;
            }
            candidate.insert(*n);
            candidate_sites.push((*n, *l));
        }
        // Greatest fixed point: a value read out of a sealed site (`SiteInside`)
        // and stored into another candidate site can only be a value that needs
        // no release, so cyclic mutual references between sealed region sites
        // seal together.
        loop {
            let mut to_remove: Vec<Node> = Vec::new();
            for &n in &candidate {
                let inner = n.inside();
                let holds_members = f.edges.iter().all(|&(held, holder)| {
                    (holder != n && holder != inner)
                        || held == n
                        || held == inner
                        || ok(f, &pure, &member, held)
                        || matches!(held, Node::SiteInside(b, i) if candidate.contains(&Node::Site(b, i)))
                });
                if !holds_members {
                    to_remove.push(n);
                }
            }
            if to_remove.is_empty() {
                break;
            }
            for n in to_remove {
                candidate.remove(&n);
            }
        }
        for &(n, l) in &candidate_sites {
            if candidate.contains(&n) {
                bodies[bi].locals[l as usize].closed = true;
            }
        }
        // When every sealed site in a single-region body holds only members of
        // that region (no frame objects, no `.region` calls, no member params),
        // locals loaded exclusively from those sealed sites (plus region copies
        // and null/undefined) can only ever hold region members or null/undef,
        // so marking them `region = Some(r)` lets `own::count` skip inert
        // dup/drop traffic on them.
        if let Some(r) = f.single_region
            && f.frames.is_empty()
            && f.calls.is_empty()
            && !candidate.is_empty()
            && member.get(&f.name).is_none_or(|m| m.iter().all(|&b| !b))
            && !f.pts.is_empty()
        {
            let sealed_placed: HashSet<Node> =
                candidate.iter().copied().filter(|n| f.placed.contains(n)).collect();
            if !sealed_placed.is_empty() {
                let body = &mut bodies[bi];
                let nlocals = body.locals.len();
                let mut reg_locals: Vec<bool> = (0..nlocals)
                    .map(|l| body.locals[l].region == Some(r))
                    .collect();
                let mut term_written = vec![false; nlocals];
                #[derive(Clone, Copy)]
                enum SealDef {
                    Local(LocalId),
                    SealedLoad,
                    Other,
                }
                let base_all_sealed = |base: LocalId| -> bool {
                    let pts = f.pts.get(base as usize).map(Vec::as_slice).unwrap_or_default();
                    !pts.is_empty()
                        && pts.iter().all(|n| match *n {
                            Node::Site(b, i) | Node::SiteInside(b, i) => {
                                sealed_placed.contains(&Node::Site(b, i))
                            }
                            _ => false,
                        })
                };
                let mut defs: Vec<Vec<SealDef>> = vec![Vec::new(); nlocals];
                for blk in &body.blocks {
                    for st in &blk.stmts {
                        if let StmtKind::Assign(Place::Local(l), rv) = &st.kind {
                            let idx = *l as usize;
                            match rv {
                                RValue::Use(
                                    Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m)),
                                ) => defs[idx].push(SealDef::Local(*m)),
                                RValue::Use(Operand::Const(Const::Undef | Const::Null)) => {}
                                RValue::Load(
                                    Place::Field { base, .. }
                                    | Place::Index { base, .. }
                                    | Place::Cell(base),
                                ) if base_all_sealed(*base) => defs[idx].push(SealDef::SealedLoad),
                                _ => defs[idx].push(SealDef::Other),
                            }
                        }
                    }
                    if let Some(l) = crate::mir::terminator_writes(&blk.term) {
                        term_written[l as usize] = true;
                    }
                }
                let mut changed = true;
                while changed {
                    changed = false;
                    for l in 0..nlocals {
                        if reg_locals[l]
                            || term_written[l]
                            || defs[l].is_empty()
                            || body.params.contains(&(l as LocalId))
                        {
                            continue;
                        }
                        let d = &body.locals[l];
                        if d.boxed
                            || d.cell
                            || d.region.is_some()
                            || !objectish(&d.ty)
                            || !crate::mir::rc_managed(&d.ty)
                        {
                            continue;
                        }
                        if defs[l].iter().all(|def| match *def {
                            SealDef::Local(m) => m as usize == l || reg_locals[m as usize],
                            SealDef::SealedLoad => true,
                            SealDef::Other => false,
                        }) {
                            reg_locals[l] = true;
                            changed = true;
                        }
                    }
                }
                for (l, &is_reg) in reg_locals.iter().enumerate() {
                    if is_reg && body.locals[l].region.is_none() {
                        body.locals[l].region = Some(r);
                        if body.locals[l].borrows.is_none() {
                            body.locals[l].borrows = Some(r);
                        }
                    }
                }
            }
        }
    }
}

/// Whether anything in the body but the call that builds the graph stores
/// into it: a field, element or slot store whose base may name a member, or
/// another call that stores into an argument that may.
fn stores_into(
    body: &Body,
    w: &Walk<'_, '_>,
    sums: &Summaries,
    a: &LayoutView<'_>,
    graph: &HashSet<Node>,
    site: &CallSite,
) -> bool {
    let touches = |o: &Operand| w.of(o).iter().any(|n| graph.contains(n));
    let names = |l: LocalId| w.pts_of(l).iter().any(|n| graph.contains(n));
    let call_stores = |func: &Callee, args: &[Operand]| -> bool {
        match func {
            Callee::Static(name) => match sums.get(name.trim_start_matches('@')) {
                Some(s) => args.iter().enumerate().any(|(i, a)| {
                    touches(a)
                        && (Summary::flag(&s.fills, i)
                            || s.held_by.iter().any(|row| Summary::flag(row, i)))
                }),
                None => args.iter().any(touches),
            },
            Callee::Runtime(name) => match crate::rt::find(name).map(|r| r.own) {
                Some(own) => match own.keeps {
                    crate::rt::Keeps::Into(_) => args.first().is_some_and(touches),
                    crate::rt::Keeps::Nothing => false,
                    crate::rt::Keeps::Any => args.iter().any(touches),
                },
                None => args.iter().any(touches),
            },
            Callee::Intrinsic(..) => false,
            Callee::Native(sig) => {
                if !sig.flags.has(crate::ty::NativeFlags::NO_CALLBACKS) {
                    args.iter().any(touches)
                } else {
                    args.iter().enumerate().any(|(i, a)| {
                        touches(a) && sig.params.get(i).is_some_and(|p| !p.nocapture && !p.readonly)
                    })
                }
            }
            Callee::Lambda { func, .. } => {
                let bare = func.trim_start_matches('@');
                if let Some(s) = sums.get(bare)
                    && let Some(&has_argc) = a.lambda_has_argc.get(bare)
                {
                    let user_len = if has_argc { args.len() } else { args.len().saturating_sub(1) };
                    args.iter().take(user_len).enumerate().any(|(i, arg)| {
                        let p = i + 1;
                        touches(arg)
                            && (p >= s.fills.len()
                                || Summary::flag(&s.fills, p)
                                || s.held_by.iter().any(|row| Summary::flag(row, p)))
                    })
                } else {
                    args.iter().any(touches)
                }
            }
            Callee::Virtual { recv, class, slot } => {
                if let Some(vs) = sums.virtual_get(class, *slot) {
                    let s = &vs.summary;
                    let recv_touched = touches(recv)
                        && (vs.min_arity == 0
                            || Summary::flag(&s.fills, 0)
                            || s.held_by.iter().any(|row| Summary::flag(row, 0)));
                    recv_touched
                        || args.iter().enumerate().any(|(i, arg)| {
                            touches(arg)
                                && (i >= vs.min_arity
                                    || Summary::flag(&s.fills, i)
                                    || s.held_by.iter().any(|row| Summary::flag(row, i)))
                        })
                } else {
                    touches(recv) || args.iter().any(touches)
                }
            }
            Callee::Bound { witness, slot, .. } => {
                if *slot == WitnessTable::ALWAYS_NULL_SLOT {
                    false
                } else if let Some(view) = bound_view(body, witness, a)
                    && let Some(bs) = sums.bound_get(&(view, *slot))
                {
                    let s = &bs.summary;
                    let recv_touched = touches(witness)
                        && (Summary::flag(&s.fills, 0)
                            || s.held_by.iter().any(|row| Summary::flag(row, 0)));
                    recv_touched
                        || args.iter().enumerate().any(|(i, arg)| {
                            let p = i + 1;
                            touches(arg)
                                && (p >= bs.min_arity
                                    || Summary::flag(&s.fills, p)
                                    || s.held_by.iter().any(|row| Summary::flag(row, p)))
                        })
                } else {
                    args.iter().any(touches)
                }
            }
            _ => args.iter().any(touches),
        }
    };
    for (b, blk) in body.blocks.iter().enumerate() {
        for (i, st) in blk.stmts.iter().enumerate() {
            if b as BlockId == site.block && site.stmt == Some(i) {
                continue;
            }
            match &st.kind {
                StmtKind::Assign(Place::Field { base, .. } | Place::Index { base, .. } | Place::Cell(base), _)
                    if names(*base) =>
                {
                    return true;
                }
                StmtKind::Assign(_, RValue::Call { func, args }) | StmtKind::Eval(RValue::Call { func, args })
                    if call_stores(func, args) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        if b as BlockId == site.block && site.stmt.is_none() {
            continue;
        }
        if let Term::Call { func, args, .. } = &blk.term
            && call_stores(func, args)
        {
            return true;
        }
    }
    false
}

/// The type of what an allocation statement makes, from the rvalue where it
/// says, else from the place it is stored into.
fn stored_ty(a: &LayoutView<'_>, body: &Body, place: &Place, rv: &RValue) -> Option<crate::ty::Ty> {
    use crate::ty::Ty;
    match rv {
        RValue::New { class, .. } => return Some(Ty::Class(class.clone())),
        RValue::Object { shape, .. } => return Some(Ty::Shape(*shape)),
        RValue::Array { elem, .. } => return Some(Ty::Array(std::sync::Arc::new(elem.clone()))),
        _ => {}
    }
    match place {
        Place::Local(l) => Some(body.locals[*l as usize].ty.clone()),
        Place::Field { owner: FieldOwner::Class(c), index, .. } => {
            a.classes.get(c).and_then(|i| i.fields.get(*index as usize)).map(|f| f.ty.clone())
        }
        Place::Field { owner: FieldOwner::Shape(s), index, .. } => {
            a.shapes.get(*s as usize).and_then(|i| i.fields.get(*index as usize)).map(|f| f.ty.clone())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ty::{Repr, Ty};
    use oxc_span::Span;
    use std::collections::BTreeMap;

    #[test]
    fn nested_iface_new_collapses_and_prunes_intermediate() {
        let cls = Ty::Class("Boxed".into());
        let mut witnesses = BTreeMap::new();
        witnesses.insert(
            "vt.1.Boxed".into(),
            WitnessTable {
                receiver: cls.clone(),
                value: None,
                entries: vec![None],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: false,
            },
        );
        witnesses.insert(
            "vt.2.interface_1".into(),
            WitnessTable {
                receiver: Ty::Iface(1),
                value: None,
                entries: vec![None],
                properties: Vec::new(),
                view: Some(2),
                unwrapped: false,
            },
        );
        witnesses.insert(
            "vt.2.Boxed".into(),
            WitnessTable {
                receiver: cls.clone(),
                value: None,
                entries: vec![None],
                properties: Vec::new(),
                view: Some(2),
                unwrapped: false,
            },
        );

        let mut body = Body::new("f".into(), (Ty::Iface(2), Repr::F64));
        let x = body.new_local(cls, Repr::F64, None);
        let w1 = body.new_local(Ty::Iface(1), Repr::F64, None);
        let c1 = body.new_local(Ty::Iface(1), Repr::F64, None);
        let w2 = body.new_local(Ty::Iface(2), Repr::F64, None);
        body.params.push(x);
        let bb = body.new_block();
        body.blocks[bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w1),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(x)),
                        vtable: "vt.1.Boxed".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(c1),
                    RValue::Use(Operand::Copy(Place::Local(w1))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w2),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(c1)),
                        vtable: "vt.2.interface_1".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
        ]);
        body.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(w2))));

        let analysis = Analysis::default();
        let mut bodies = vec![body];
        elide_iface_value(&mut bodies, &analysis, &mut witnesses);

        // `w1` and `c1` are pruned; only the collapsed direct `w2 = IfaceNew(x, vt.2.Boxed)` remains.
        let stmts = &bodies[0].blocks[0].stmts;
        assert_eq!(stmts.len(), 1);
        assert!(matches!(
            &stmts[0].kind,
            StmtKind::Assign(
                Place::Local(dst),
                RValue::IfaceNew {
                    value: Operand::Copy(Place::Local(src)),
                    vtable,
                    on_stack: false,
                    ..
                }
            ) if *dst == w2 && *src == x && vtable == "vt.2.Boxed"
        ));
    }

    #[test]
    fn bound_summary_normalises_differing_arities_and_fills() {
        let mut s_short = Summary::empty(2);
        s_short.fills[0] = true;
        s_short.fills_answer[0] = false;

        let mut s_long = Summary::empty(3);
        s_long.fills[0] = true;
        s_long.fills_answer[0] = true;
        s_long.keeps[1] = true;

        let mut by_name = HashMap::default();
        by_name.insert("a".into(), s_short);
        by_name.insert("b".into(), s_long);
        let targets = vec!["a".into(), "b".into()];
        let bs = BoundSummary::from_targets(&targets, &by_name).expect("bound summary");

        assert_eq!(bs.min_arity, 2);
        assert!(!bs.summary.keeps[0]);
        assert!(bs.summary.keeps[1]);
        // Index 2 is out-of-bounds for `a` (len 2), so keeps/grows/dirties default to true.
        assert!(bs.summary.keeps[2]);
        assert!(bs.summary.grows[2]);
        assert!(bs.summary.dirties[2]);
        // Both `fills_answer[0]` (from `b`) and `fills_non_answer[0]` (from `a`) are preserved.
        assert!(bs.summary.fills_answer[0]);
        assert!(bs.fills_non_answer[0]);
    }

    #[test]
    fn view_of_and_recast_fold_directly() {
        let shape0 = Ty::Shape(0);
        let mut witnesses = BTreeMap::new();
        witnesses.insert(
            "vt.1.shape_0".into(),
            WitnessTable {
                receiver: shape0.clone(),
                value: None,
                entries: vec![None],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: false,
            },
        );
        witnesses.insert(
            "vt.2.shape_0".into(),
            WitnessTable {
                receiver: shape0.clone(),
                value: None,
                entries: vec![None],
                properties: Vec::new(),
                view: Some(2),
                unwrapped: false,
            },
        );

        // 1) `ViewOf(shape0, 1)` -> `IfaceNew(shape0, vt.1.shape_0)`
        // 2) `ViewOf(w1, 1)` -> `Use(w1)` (same view!)
        // 3) `Recast(w1, 1, 2)` -> `IfaceNew(shape0, vt.2.shape_0)`
        let mut body = Body::new("f".into(), (Ty::Iface(2), Repr::F64));
        let x = body.new_local(shape0, Repr::F64, None);
        let raw = body.new_local(Ty::Undef, Repr::F64, None);
        let w1 = body.new_local(Ty::Iface(1), Repr::F64, None);
        let w1_same = body.new_local(Ty::Iface(1), Repr::F64, None);
        let w2 = body.new_local(Ty::Iface(2), Repr::F64, None);
        body.params.push(x);
        let bb = body.new_block();
        body.blocks[bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(Place::Local(raw), RValue::Use(Operand::Copy(Place::Local(x)))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w1),
                    RValue::ViewOf { value: Operand::Copy(Place::Local(raw)), view: 1 },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w1_same),
                    RValue::ViewOf { value: Operand::Copy(Place::Local(w1)), view: 1 },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w2),
                    RValue::Recast { value: Operand::Copy(Place::Local(w1_same)), from: 1, to: 2 },
                ),
                Span::default(),
            ),
        ]);
        body.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(w2))));

        let analysis = Analysis::default();
        let mut bodies = vec![body];
        elide_iface_value(&mut bodies, &analysis, &mut witnesses);

        // `raw`, `w1`, `w1_same` are all pruned; only `w2 = IfaceNew(x, vt.2.shape_0)` remains.
        let stmts = &bodies[0].blocks[0].stmts;
        assert_eq!(stmts.len(), 1);
        assert!(matches!(
            &stmts[0].kind,
            StmtKind::Assign(
                Place::Local(dst),
                RValue::IfaceNew {
                    value: Operand::Copy(Place::Local(src)),
                    vtable,
                    on_stack: false,
                    ..
                }
            ) if *dst == w2 && *src == x && vtable == "vt.2.shape_0"
        ));
    }

    #[test]
    fn lambda_and_view_of_keep_iface_new_on_stack() {
        let shape0 = Ty::Shape(0);
        let mut witnesses = BTreeMap::new();
        witnesses.insert(
            "vt.1.shape_0".into(),
            WitnessTable {
                receiver: shape0.clone(),
                value: None,
                entries: vec![None],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: false,
            },
        );

        // Lambda `lam(env, w)` views `w` into view 2 locally without escaping it.
        let mut lam = Body::new("lam".into(), (Ty::Void, Repr::Int));
        lam.env_shape = Some(0);
        let env = lam.new_local(Ty::Undef, Repr::F64, None);
        let p_w = lam.new_local(Ty::Iface(1), Repr::F64, None);
        let v_local = lam.new_local(Ty::Iface(2), Repr::F64, None);
        lam.params = vec![env, p_w];
        let lbb = lam.new_block();
        lam.blocks[lbb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(v_local),
                RValue::ViewOf { value: Operand::Copy(Place::Local(p_w)), view: 2 },
            ),
            Span::default(),
        ));
        lam.blocks[lbb as usize].term = Term::Return(None);

        // Caller allocates `w = IfaceNew(x, vt.1.shape_0)` and passes it to `Callee::Lambda(lam)`.
        let mut caller = Body::new("caller".into(), (Ty::Void, Repr::Int));
        let x = caller.new_local(shape0, Repr::F64, None);
        let clo = caller.new_local(Ty::Undef, Repr::F64, None);
        let w = caller.new_local(Ty::Iface(1), Repr::F64, None);
        caller.params = vec![x, clo];
        let cbb = caller.new_block();
        caller.blocks[cbb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(x)),
                        vtable: "vt.1.shape_0".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Eval(RValue::Call {
                    func: Callee::Lambda {
                        func: "@lam".into(),
                        closure: Operand::Copy(Place::Local(clo)),
                    },
                    args: vec![
                        Operand::Copy(Place::Local(w)),
                        Operand::Const(Const::Int(1)),
                    ],
                }),
                Span::default(),
            ),
        ]);
        caller.blocks[cbb as usize].term = Term::Return(None);

        let analysis = Analysis::default();
        let mut bodies = vec![lam, caller];
        let mut recasts = crate::mir::Recasts::new();
        run(&mut bodies, &analysis, &mut witnesses, &mut recasts);

        // In Phase 2, `IfaceNew { unwrapped: false }` is a 16-byte `TS_OBJ_DESC`
        // fallback and is never promoted to `on_stack: true`.
        assert!(matches!(
            &bodies[1].blocks[0].stmts[0].kind,
            StmtKind::Assign(
                Place::Local(dst),
                RValue::IfaceNew { on_stack: false, .. }
            ) if *dst == w
        ));
    }

    #[test]
    fn unbox_view_then_iface_value_synthesizes_zero_alloc_unwrap() {
        use crate::ty::SumSlot;

        let cls = Ty::Class("ExitSuccess".into());
        let mut analysis = Analysis::default();
        analysis.described.push(cls.clone());
        let (SumSlot::Desc, desc_tag) =
            analysis.slot_of(&Ty::Unknown, &Ty::Described).expect("unknown desc slot")
        else {
            panic!("expected Desc slot for Ty::Described");
        };
        let mut witnesses = BTreeMap::new();
        witnesses.insert(
            "vt.1.ExitSuccess".into(),
            WitnessTable {
                receiver: cls.clone(),
                value: Some("vt.value.0".into()),
                entries: vec![None],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: false,
            },
        );
        witnesses.insert(
            "vt.1.unknown".into(),
            WitnessTable {
                receiver: Ty::Unknown,
                value: Some("vt.value.1".into()),
                entries: vec![None],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: false,
            },
        );

        // Build `ts.unbox.view.0(p0: unknown) -> Iface(1)` with:
        // - `Iface(1)` arm (SumGet -> Use)
        // - `Class("ExitSuccess")` arm (SumGet -> IfaceNew)
        // - `boxed` arm (`cell = Use(p0); IfaceNew(cell, vt.1.unknown)`)
        // - `ts_unknown_cast` trap arm
        let mut unbox = Body::new("ts.unbox.view.0".into(), (Ty::Iface(1), Repr::F64));
        unbox.small = true;
        let p0 = unbox.new_local(Ty::Unknown, Repr::F64, None);
        unbox.params.push(p0);
        let out = unbox.new_local(Ty::Iface(1), Repr::F64, None);
        let is_iface = unbox.new_local(Ty::Bool, Repr::Int, None);
        let got_iface = unbox.new_local(Ty::Iface(1), Repr::F64, None);
        let is_cls = unbox.new_local(Ty::Bool, Repr::Int, None);
        let got_cls = unbox.new_local(cls.clone(), Repr::F64, None);
        let is_sym = unbox.new_local(Ty::Bool, Repr::Int, None);
        let cell = unbox.new_local(Ty::Unknown, Repr::F64, None);

        let bb_entry = unbox.new_block();
        let bb_iface = unbox.new_block();
        let bb_cls_chk = unbox.new_block();
        let bb_cls = unbox.new_block();
        let bb_sym_chk = unbox.new_block();
        let bb_boxed = unbox.new_block();
        let bb_trap = unbox.new_block();
        let bb_join = unbox.new_block();

        unbox.blocks[bb_entry as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(is_iface),
                RValue::DescIs {
                    value: Operand::Copy(Place::Local(p0)),
                    ask: DescAsk::Exact(Ty::Iface(1)),
                    tag: desc_tag,
                },
            ),
            Span::default(),
        ));
        unbox.blocks[bb_entry as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(is_iface)),
            then: bb_iface,
            else_: bb_cls_chk,
        };

        unbox.blocks[bb_iface as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(got_iface),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(p0)),
                        ty: Ty::Iface(1),
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Copy(Place::Local(got_iface))),
                ),
                Span::default(),
            ),
        ]);
        unbox.blocks[bb_iface as usize].term = Term::Goto(bb_join);

        unbox.blocks[bb_cls_chk as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(is_cls),
                RValue::DescIs {
                    value: Operand::Copy(Place::Local(p0)),
                    ask: DescAsk::Exact(cls.clone()),
                    tag: desc_tag,
                },
            ),
            Span::default(),
        ));
        unbox.blocks[bb_cls_chk as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(is_cls)),
            then: bb_cls,
            else_: bb_sym_chk,
        };

        unbox.blocks[bb_cls as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(got_cls),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(p0)),
                        ty: cls,
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(out),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(got_cls)),
                        vtable: "vt.1.ExitSuccess".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox.blocks[bb_cls as usize].term = Term::Goto(bb_join);

        unbox.blocks[bb_sym_chk as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(is_sym),
                RValue::DescIs {
                    value: Operand::Copy(Place::Local(p0)),
                    ask: DescAsk::Word("symbol"),
                    tag: desc_tag,
                },
            ),
            Span::default(),
        ));
        unbox.blocks[bb_sym_chk as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(is_sym)),
            then: bb_boxed,
            else_: bb_trap,
        };

        unbox.blocks[bb_boxed as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(Place::Local(cell), RValue::Use(Operand::Copy(Place::Local(p0)))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(out),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(cell)),
                        vtable: "vt.1.unknown".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox.blocks[bb_boxed as usize].term = Term::Goto(bb_join);

        unbox.blocks[bb_trap as usize].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call {
                func: Callee::Runtime("ts_unknown_cast"),
                args: Vec::new(),
            }),
            Span::default(),
        ));
        unbox.blocks[bb_trap as usize].term = Term::Unreachable;

        unbox.blocks[bb_join as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out))));

        // Caller: `w = ts.unbox.view.0(u); c = w; erased = ts_iface_value(c); return erased`
        let mut caller = Body::new("caller".into(), (Ty::Unknown, Repr::F64));
        let u = caller.new_local(Ty::Unknown, Repr::F64, None);
        let w = caller.new_local(Ty::Iface(1), Repr::F64, None);
        let c = caller.new_local(Ty::Iface(1), Repr::F64, None);
        let erased = caller.new_local(Ty::Unknown, Repr::F64, None);
        caller.params.push(u);
        let cbb = caller.new_block();
        caller.blocks[cbb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w),
                    RValue::Call {
                        func: Callee::Static("ts.unbox.view.0".into()),
                        args: vec![Operand::Copy(Place::Local(u))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(Place::Local(c), RValue::Use(Operand::Copy(Place::Local(w)))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(erased),
                    RValue::Call {
                        func: Callee::Runtime("ts_iface_value"),
                        args: vec![Operand::Copy(Place::Local(c))],
                    },
                ),
                Span::default(),
            ),
        ]);
        caller.blocks[cbb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(erased))));

        let mut bodies = vec![unbox, caller];
        elide_iface_value(&mut bodies, &analysis, &mut witnesses);

        // Synthesized `ts.unbox.view.0.unwrap` exists and is valid MIR.
        assert_eq!(bodies.len(), 3);
        let unwrap_body = &bodies[2];
        assert_eq!(unwrap_body.name, "ts.unbox.view.0.unwrap");
        assert_eq!(unwrap_body.ret, (Ty::Unknown, Repr::F64));
        assert!(!unwrap_body.small);
        assert_eq!(unwrap_body.locals[out as usize].ty, Ty::Unknown);
        assert!(crate::verify::verify(unwrap_body).is_ok());

        // Zero `IfaceNew` anywhere in `.unwrap`.
        for blk in &unwrap_body.blocks {
            for st in &blk.stmts {
                assert!(!matches!(st.kind, StmtKind::Assign(_, RValue::IfaceNew { .. })));
            }
        }
        // `bb_iface` still unwraps an already-boxed `Iface(1)` via `ts_iface_value(got_iface)`.
        assert!(matches!(
            &unwrap_body.blocks[bb_iface as usize].stmts[1].kind,
            StmtKind::Assign(
                Place::Local(dst),
                RValue::Call { func: Callee::Runtime("ts_iface_value"), args }
            ) if *dst == out && matches!(args.as_slice(), [Operand::Copy(Place::Local(g))] if *g == got_iface)
        ));
        // `bb_cls` returns `p0` directly and pruned its dead `SumGet`.
        assert_eq!(unwrap_body.blocks[bb_cls as usize].stmts.len(), 1);
        assert!(matches!(
            &unwrap_body.blocks[bb_cls as usize].stmts[0].kind,
            StmtKind::Assign(
                Place::Local(dst),
                RValue::Use(Operand::Copy(Place::Local(src)))
            ) if *dst == out && *src == p0
        ));
        // `bb_boxed` returns `p0` directly and pruned its dead `cell` copy.
        assert_eq!(unwrap_body.blocks[bb_boxed as usize].stmts.len(), 1);
        assert!(matches!(
            &unwrap_body.blocks[bb_boxed as usize].stmts[0].kind,
            StmtKind::Assign(
                Place::Local(dst),
                RValue::Use(Operand::Copy(Place::Local(src)))
            ) if *dst == out && *src == p0
        ));
        // `bb_trap` still traps via `ts_unknown_cast`.
        assert!(matches!(
            &unwrap_body.blocks[bb_trap as usize].stmts[0].kind,
            StmtKind::Eval(RValue::Call { func: Callee::Runtime("ts_unknown_cast"), .. })
        ));

        // Caller calls `ts.unbox.view.0.unwrap`, has no `ts_iface_value`, and pruned `c`.
        let caller_after = &bodies[1];
        assert!(crate::verify::verify(caller_after).is_ok());
        assert_eq!(caller_after.blocks[0].stmts.len(), 2);
        assert!(matches!(
            &caller_after.blocks[0].stmts[0].kind,
            StmtKind::Assign(
                Place::Local(tmp),
                RValue::Call { func: Callee::Static(name), args }
            ) if *tmp != w
                && name == "ts.unbox.view.0.unwrap"
                && matches!(args.as_slice(), [Operand::Copy(Place::Local(arg))] if *arg == u)
        ));
        assert!(matches!(
            &caller_after.blocks[0].stmts[1].kind,
            StmtKind::Assign(Place::Local(dst), RValue::Use(Operand::Copy(Place::Local(_))))
                if *dst == erased
        ));
    }

    #[test]
    fn reverse_round_trips_fold_iface_value_and_sum_new_into_unbox_view() {
        use crate::ty::SumSlot;

        let shape0 = Ty::Shape(0);
        let mut analysis = Analysis::default();
        analysis.described.push(shape0.clone());
        let (SumSlot::Desc, desc_tag) =
            analysis.slot_of(&Ty::Unknown, &Ty::Described).expect("unknown desc slot")
        else {
            panic!("expected Desc slot for Ty::Described");
        };
        let mut witnesses = BTreeMap::new();
        witnesses.insert(
            "vt.1.shape_0".into(),
            WitnessTable {
                receiver: shape0.clone(),
                value: Some("vt.value.0".into()),
                entries: vec![None],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: false,
            },
        );

        // `ts.unbox.view.0` with a direct `Shape(0)` -> `vt.1.shape_0` arm.
        let mut unbox = Body::new("ts.unbox.view.0".into(), (Ty::Iface(1), Repr::F64));
        unbox.small = true;
        let p0 = unbox.new_local(Ty::Unknown, Repr::F64, None);
        unbox.params.push(p0);
        let out = unbox.new_local(Ty::Iface(1), Repr::F64, None);
        let is_sh = unbox.new_local(Ty::Bool, Repr::Int, None);
        let got_sh = unbox.new_local(shape0.clone(), Repr::F64, None);
        let bb0 = unbox.new_block();
        let bb_sh = unbox.new_block();
        let bb_trap = unbox.new_block();
        let bb_join = unbox.new_block();

        unbox.blocks[bb0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(is_sh),
                RValue::DescIs {
                    value: Operand::Copy(Place::Local(p0)),
                    ask: DescAsk::Exact(shape0.clone()),
                    tag: desc_tag,
                },
            ),
            Span::default(),
        ));
        unbox.blocks[bb0 as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(is_sh)),
            then: bb_sh,
            else_: bb_trap,
        };
        unbox.blocks[bb_sh as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(got_sh),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(p0)),
                        ty: shape0.clone(),
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(out),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(got_sh)),
                        vtable: "vt.1.shape_0".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox.blocks[bb_sh as usize].term = Term::Goto(bb_join);
        unbox.blocks[bb_trap as usize].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call {
                func: Callee::Runtime("ts_unknown_cast"),
                args: Vec::new(),
            }),
            Span::default(),
        ));
        unbox.blocks[bb_trap as usize].term = Term::Unreachable;
        unbox.blocks[bb_join as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out))));

        // Caller A: `u = ts_iface_value(iface); w = ts.unbox.view.0(u); return w`
        let mut caller_iface = Body::new("caller_iface".into(), (Ty::Iface(1), Repr::F64));
        let iface = caller_iface.new_local(Ty::Iface(1), Repr::F64, None);
        let u_a = caller_iface.new_local(Ty::Unknown, Repr::F64, None);
        let w_a = caller_iface.new_local(Ty::Iface(1), Repr::F64, None);
        caller_iface.params.push(iface);
        let bb_a = caller_iface.new_block();
        caller_iface.blocks[bb_a as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(u_a),
                    RValue::Call {
                        func: Callee::Runtime("ts_iface_value"),
                        args: vec![Operand::Copy(Place::Local(iface))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w_a),
                    RValue::Call {
                        func: Callee::Static("ts.unbox.view.0".into()),
                        args: vec![Operand::Copy(Place::Local(u_a))],
                    },
                ),
                Span::default(),
            ),
        ]);
        caller_iface.blocks[bb_a as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(w_a))));

        // Caller B: `u = SumNew(Desc, raw, Some(Shape(0))); w = ts.unbox.view.0(u); return w`
        let mut caller_sum = Body::new("caller_sum".into(), (Ty::Iface(1), Repr::F64));
        let raw = caller_sum.new_local(shape0.clone(), Repr::F64, None);
        let u_b = caller_sum.new_local(Ty::Unknown, Repr::F64, None);
        let w_b = caller_sum.new_local(Ty::Iface(1), Repr::F64, None);
        caller_sum.params.push(raw);
        let bb_b = caller_sum.new_block();
        caller_sum.blocks[bb_b as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(u_b),
                    RValue::SumNew {
                        tag: desc_tag,
                        slot: SumSlot::Desc,
                        value: Operand::Copy(Place::Local(raw)),
                        desc: Some(shape0),
                        on_stack: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w_b),
                    RValue::Call {
                        func: Callee::Static("ts.unbox.view.0".into()),
                        args: vec![Operand::Copy(Place::Local(u_b))],
                    },
                ),
                Span::default(),
            ),
        ]);
        caller_sum.blocks[bb_b as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(w_b))));

        let mut bodies = vec![unbox, caller_iface, caller_sum];
        elide_iface_value(&mut bodies, &analysis, &mut witnesses);

        // No `.unwrap` synthesized when no `unbox -> ts_iface_value` exists.
        assert_eq!(bodies.len(), 3);

        // Caller A folded to `w_a = Use(iface)` and pruned `ts_iface_value`.
        assert!(crate::verify::verify(&bodies[1]).is_ok());
        assert_eq!(bodies[1].blocks[0].stmts.len(), 1);
        assert!(matches!(
            &bodies[1].blocks[0].stmts[0].kind,
            StmtKind::Assign(
                Place::Local(dst),
                RValue::Use(Operand::Copy(Place::Local(src)))
            ) if *dst == w_a && *src == iface
        ));

        // Caller B folded to `w_b = IfaceNew(raw, vt.1.shape_0)` and pruned `SumNew`.
        assert!(crate::verify::verify(&bodies[2]).is_ok());
        assert_eq!(bodies[2].blocks[0].stmts.len(), 1);
        assert!(matches!(
            &bodies[2].blocks[0].stmts[0].kind,
            StmtKind::Assign(
                Place::Local(dst),
                RValue::IfaceNew {
                    value: Operand::Copy(Place::Local(src)),
                    vtable,
                    on_stack: false,
                    ..
                }
            ) if *dst == w_b && *src == raw && vtable == "vt.1.shape_0"
        ));
    }

    #[test]
    fn unbox_view_bound_slot_elides_wrapper_and_require_receiver() {
        use crate::ty::SumSlot;

        let shape0 = Ty::Shape(0);
        let shape1 = Ty::Shape(1);
        let mut analysis = Analysis::default();
        analysis.described.push(shape0.clone());
        analysis.described.push(shape1.clone());
        let (SumSlot::Desc, desc_tag) =
            analysis.slot_of(&Ty::Unknown, &Ty::Described).expect("unknown desc slot")
        else {
            panic!("expected Desc slot for Ty::Described");
        };

        // Witness tables for view 1:
        // - slot 0 is a concrete getter entry (`vt.get.0` / `vt.get.unk`)
        // - slot 1 is an absent optional slot (`None`)
        let mut witnesses = BTreeMap::new();
        witnesses.insert(
            "vt.1.shape_0".into(),
            WitnessTable {
                receiver: shape0.clone(),
                value: Some("vt.value.0".into()),
                entries: vec![Some("vt.get.0".into())],
                properties: vec![None],
                view: Some(1),
                unwrapped: false,
            },
        );
        witnesses.insert(
            "vt.1.unknown".into(),
            WitnessTable {
                receiver: Ty::Unknown,
                value: Some("vt.value.unk".into()),
                entries: vec![Some("vt.get.unk".into())],
                properties: vec![None],
                view: Some(1),
                unwrapped: false,
            },
        );

        let mut vt_get_0 = Body::new("vt.get.0".into(), (Ty::Unknown, Repr::F64));
        let vg0_recv = vt_get_0.new_local(shape0.clone(), Repr::F64, None);
        let vg0_argc = vt_get_0.new_local(Ty::Num, Repr::Int, None);
        vt_get_0.params.extend([vg0_recv, vg0_argc]);
        let vg0_bb = vt_get_0.new_block();
        vt_get_0.blocks[vg0_bb as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));

        let mut vt_get_unk = Body::new("vt.get.unk".into(), (Ty::Unknown, Repr::F64));
        let vgu_recv = vt_get_unk.new_local(Ty::Unknown, Repr::F64, None);
        let vgu_argc = vt_get_unk.new_local(Ty::Num, Repr::Int, None);
        vt_get_unk.params.extend([vgu_recv, vgu_argc]);
        let vgu_bb = vt_get_unk.new_block();
        vt_get_unk.blocks[vgu_bb as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));

        // `ts.unbox.view.0(p0: unknown) -> Iface(1)` with self-iface, direct
        // `Shape(0)` -> `vt.1.shape_0`, boxed `Shape(1)` -> `vt.1.unknown`, and trap.
        let mut unbox = Body::new("ts.unbox.view.0".into(), (Ty::Iface(1), Repr::F64));
        unbox.small = true;
        let p0 = unbox.new_local(Ty::Unknown, Repr::F64, None);
        unbox.params.push(p0);
        let out = unbox.new_local(Ty::Iface(1), Repr::F64, None);
        let is_self = unbox.new_local(Ty::Bool, Repr::Int, None);
        let is_sh = unbox.new_local(Ty::Bool, Repr::Int, None);
        let is_box = unbox.new_local(Ty::Bool, Repr::Int, None);
        let got_iface = unbox.new_local(Ty::Iface(1), Repr::F64, None);
        let got_sh = unbox.new_local(shape0.clone(), Repr::F64, None);

        let bb0 = unbox.new_block();
        let bb_self = unbox.new_block();
        let bb_chk_sh = unbox.new_block();
        let bb_sh = unbox.new_block();
        let bb_chk_box = unbox.new_block();
        let bb_box = unbox.new_block();
        let bb_trap = unbox.new_block();
        let bb_join = unbox.new_block();

        unbox.blocks[bb0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(is_self),
                RValue::DescIs {
                    value: Operand::Copy(Place::Local(p0)),
                    ask: DescAsk::Exact(Ty::Iface(1)),
                    tag: desc_tag,
                },
            ),
            Span::default(),
        ));
        unbox.blocks[bb0 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(is_self)), then: bb_self, else_: bb_chk_sh };

        unbox.blocks[bb_self as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(got_iface),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(p0)),
                        ty: Ty::Iface(1),
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Copy(Place::Local(got_iface))),
                ),
                Span::default(),
            ),
        ]);
        unbox.blocks[bb_self as usize].term = Term::Goto(bb_join);

        unbox.blocks[bb_chk_sh as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(is_sh),
                RValue::DescIs {
                    value: Operand::Copy(Place::Local(p0)),
                    ask: DescAsk::Exact(shape0.clone()),
                    tag: desc_tag,
                },
            ),
            Span::default(),
        ));
        unbox.blocks[bb_chk_sh as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(is_sh)), then: bb_sh, else_: bb_chk_box };

        unbox.blocks[bb_sh as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(got_sh),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(p0)),
                        ty: shape0,
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(out),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(got_sh)),
                        vtable: "vt.1.shape_0".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox.blocks[bb_sh as usize].term = Term::Goto(bb_join);

        unbox.blocks[bb_chk_box as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(is_box),
                RValue::DescIs {
                    value: Operand::Copy(Place::Local(p0)),
                    ask: DescAsk::Exact(shape1),
                    tag: desc_tag,
                },
            ),
            Span::default(),
        ));
        unbox.blocks[bb_chk_box as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(is_box)), then: bb_box, else_: bb_trap };

        unbox.blocks[bb_box as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(out),
                RValue::IfaceNew {
                    value: Operand::Copy(Place::Local(p0)),
                    vtable: "vt.1.unknown".into(),
                    on_stack: false,
                    unwrapped: false,
                },
            ),
            Span::default(),
        ));
        unbox.blocks[bb_box as usize].term = Term::Goto(bb_join);

        unbox.blocks[bb_trap as usize].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call {
                func: Callee::Runtime("ts_unknown_cast"),
                args: Vec::new(),
            }),
            Span::default(),
        ));
        unbox.blocks[bb_trap as usize].term = Term::Unreachable;
        unbox.blocks[bb_join as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out))));

        // Caller A (same block): `w = ts.unbox.view.0(u); ts_require_property_receiver(w); res = Bound(w, slot 0, [0])`
        let mut caller_a = Body::new("caller_a".into(), (Ty::Unknown, Repr::F64));
        let u_a = caller_a.new_local(Ty::Unknown, Repr::F64, None);
        let w_a = caller_a.new_local(Ty::Iface(1), Repr::F64, None);
        let res_a = caller_a.new_local(Ty::Unknown, Repr::F64, None);
        caller_a.params.push(u_a);
        let ca_bb = caller_a.new_block();
        caller_a.blocks[ca_bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w_a),
                    RValue::Call {
                        func: Callee::Static("ts.unbox.view.0".into()),
                        args: vec![Operand::Copy(Place::Local(u_a))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Eval(RValue::Call {
                    func: Callee::Runtime("ts_require_property_receiver"),
                    args: vec![Operand::Copy(Place::Local(w_a))],
                }),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(res_a),
                    RValue::Call {
                        func: Callee::Bound {
                            witness: Operand::Copy(Place::Local(w_a)),
                            view: 1,
                            slot: 0,
                        },
                        args: vec![Operand::Const(Const::Int(0))],
                    },
                ),
                Span::default(),
            ),
        ]);
        caller_a.blocks[ca_bb as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(res_a))));

        // Caller B (`try` block Term::Call chain + copy + absent optional slot 1):
        let mut caller_b = Body::new("caller_b".into(), (Ty::Unknown, Repr::F64));
        let u_b = caller_b.new_local(Ty::Unknown, Repr::F64, None);
        let w_b = caller_b.new_local(Ty::Iface(1), Repr::F64, None);
        let c_b = caller_b.new_local(Ty::Iface(1), Repr::F64, None);
        let res_b = caller_b.new_local(Ty::Unknown, Repr::F64, None);
        caller_b.params.push(u_b);
        let cb0 = caller_b.new_block();
        let cb1 = caller_b.new_block();
        let cb2 = caller_b.new_block();
        let cb3 = caller_b.new_block();
        let cb_pad = caller_b.new_block();
        caller_b.blocks[cb0 as usize].term = Term::Call {
            func: Callee::Static("ts.unbox.view.0".into()),
            args: vec![Operand::Copy(Place::Local(u_b))],
            dest: Some(Place::Local(w_b)),
            ret: cb1,
            unwind: Some(cb_pad),
        };
        caller_b.blocks[cb1 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(c_b), RValue::Use(Operand::Copy(Place::Local(w_b)))),
            Span::default(),
        ));
        caller_b.blocks[cb1 as usize].term = Term::Call {
            func: Callee::Runtime("ts_require_property_receiver"),
            args: vec![Operand::Copy(Place::Local(c_b))],
            dest: None,
            ret: cb2,
            unwind: Some(cb_pad),
        };
        caller_b.blocks[cb2 as usize].term = Term::Call {
            func: Callee::Bound { witness: Operand::Copy(Place::Local(c_b)), view: 1, slot: 1 },
            args: vec![Operand::Const(Const::Int(0))],
            dest: Some(Place::Local(res_b)),
            ret: cb3,
            unwind: Some(cb_pad),
        };
        caller_b.blocks[cb3 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(res_b))));
        caller_b.blocks[cb_pad as usize].term = Term::Resume;

        let mut bodies = vec![vt_get_0, vt_get_unk, unbox, caller_a, caller_b];
        elide_iface_value(&mut bodies, &analysis, &mut witnesses);

        assert_eq!(bodies.len(), 7);
        let slot0_body =
            bodies.iter().find(|b| b.name == "ts.unbox.view.0.slot.0").expect("slot.0 synthesized");
        assert!(crate::verify::verify(slot0_body).is_ok());
        assert_eq!(slot0_body.params, vec![0, 1]);
        assert_eq!(slot0_body.ret, (Ty::Unknown, Repr::F64));
        assert!(!slot0_body.small && !slot0_body.cold && !slot0_body.noinline);
        assert!(
            !slot0_body.blocks.iter().any(|b| b
                .stmts
                .iter()
                .any(|s| matches!(s.kind, StmtKind::Assign(_, RValue::IfaceNew { .. }))))
        );
        // Shape arm directly calls `vt.get.0(got_sh, argc)`.
        assert!(slot0_body.blocks[bb_sh as usize].stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(
                _,
                RValue::Call { func: Callee::Static(name), args }
            ) if name == "vt.get.0" && args.len() == 2
        )));
        // Boxed arm directly calls `vt.get.unk(p0, argc)`.
        assert!(slot0_body.blocks[bb_box as usize].stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(
                _,
                RValue::Call { func: Callee::Static(name), args }
            ) if name == "vt.get.unk" && args.len() == 2
        )));
        // Self-iface arm dispatches `Callee::Bound { slot: 0 }` directly.
        assert!(slot0_body.blocks[bb_self as usize].stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Bound { slot: 0, .. }, args })
                if args.len() == 1
        )));

        let slot1_body =
            bodies.iter().find(|b| b.name == "ts.unbox.view.0.slot.1").expect("slot.1 synthesized");
        assert!(crate::verify::verify(slot1_body).is_ok());
        // Null optional slot folds directly to `Const::Undef` and prunes dead `SumGet`.
        assert_eq!(slot1_body.blocks[bb_sh as usize].stmts.len(), 1);
        assert!(matches!(
            &slot1_body.blocks[bb_sh as usize].stmts[0].kind,
            StmtKind::Assign(_, RValue::Use(Operand::Const(Const::Undef)))
        ));

        // Caller A calls `ts.unbox.view.0.slot.0(u_a, 0)` with `ts_require_property_receiver` removed.
        let caller_a_after = &bodies[3];
        assert!(crate::verify::verify(caller_a_after).is_ok());
        assert_eq!(caller_a_after.blocks[0].stmts.len(), 1);
        assert!(matches!(
            &caller_a_after.blocks[0].stmts[0].kind,
            StmtKind::Assign(
                Place::Local(dst),
                RValue::Call { func: Callee::Static(name), args }
            ) if *dst == res_a
                && name == "ts.unbox.view.0.slot.0"
                && matches!(
                    args.as_slice(),
                    [Operand::Copy(Place::Local(arg)), Operand::Const(Const::Int(0))] if *arg == u_a
                )
        ));

        // Caller B collapsed `ts.unbox.view.0` + `ts_require_property_receiver` and kept `unwind`.
        let caller_b_after = &bodies[4];
        assert!(crate::verify::verify(caller_b_after).is_ok());
        assert!(matches!(caller_b_after.blocks[cb0 as usize].term, Term::Goto(next) if next == cb1));
        assert!(caller_b_after.blocks[cb1 as usize].stmts.is_empty());
        assert!(matches!(caller_b_after.blocks[cb1 as usize].term, Term::Goto(next) if next == cb2));
        assert!(matches!(
            &caller_b_after.blocks[cb2 as usize].term,
            Term::Call {
                func: Callee::Static(name),
                args,
                dest: Some(Place::Local(dst)),
                ret,
                unwind,
            } if name == "ts.unbox.view.0.slot.1"
                && *dst == res_b
                && *ret == cb3
                && *unwind == Some(cb_pad)
                && matches!(
                    args.as_slice(),
                    [Operand::Copy(Place::Local(arg)), Operand::Const(Const::Int(0))] if *arg == u_b
                )
        ));
    }

    #[test]
    fn unbox_view_slot_handles_entry_init_undef_and_intervening_global_load() {
        use crate::ty::SumSlot;

        let shape0 = Ty::Shape(0);
        let mut analysis = Analysis::default();
        analysis.described.push(shape0.clone());
        let (SumSlot::Desc, desc_tag) =
            analysis.slot_of(&Ty::Unknown, &Ty::Described).expect("unknown desc slot")
        else {
            panic!("expected Desc slot for Ty::Described");
        };

        let mut witnesses = BTreeMap::new();
        witnesses.insert(
            "vt.1.shape_0".into(),
            WitnessTable {
                receiver: shape0.clone(),
                value: Some("vt.value.0".into()),
                entries: vec![Some("vt.get.0".into())],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: false,
            },
        );

        let mut vt_get_0 = Body::new("vt.get.0".into(), (Ty::Unknown, Repr::F64));
        let vg_recv = vt_get_0.new_local(shape0.clone(), Repr::F64, None);
        let vg_arg = vt_get_0.new_local(Ty::Unknown, Repr::F64, None);
        let vg_argc = vt_get_0.new_local(Ty::Num, Repr::Int, None);
        vt_get_0.params.extend([vg_recv, vg_arg, vg_argc]);
        let vg_bb = vt_get_0.new_block();
        vt_get_0.blocks[vg_bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(vg_arg))));

        // Real compiler-generated `ts.unbox.view.0` starts with `out = undefined` in `ENTRY`.
        let mut unbox = Body::new("ts.unbox.view.0".into(), (Ty::Iface(1), Repr::F64));
        let p0 = unbox.new_local(Ty::Unknown, Repr::F64, None);
        unbox.params.push(p0);
        let out = unbox.new_local(Ty::Iface(1), Repr::F64, None);
        let is_sh = unbox.new_local(Ty::Bool, Repr::Int, None);
        let got_sh = unbox.new_local(shape0.clone(), Repr::F64, None);

        let bb0 = unbox.new_block();
        let bb_sh = unbox.new_block();
        let bb_trap = unbox.new_block();
        let bb_join = unbox.new_block();

        unbox.blocks[bb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(is_sh),
                    RValue::DescIs {
                        value: Operand::Copy(Place::Local(p0)),
                        ask: DescAsk::Exact(shape0.clone()),
                        tag: desc_tag,
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox.blocks[bb0 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(is_sh)), then: bb_sh, else_: bb_trap };

        unbox.blocks[bb_sh as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(got_sh),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(p0)),
                        ty: shape0,
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(out),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(got_sh)),
                        vtable: "vt.1.shape_0".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox.blocks[bb_sh as usize].term = Term::Goto(bb_join);

        unbox.blocks[bb_trap as usize].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call {
                func: Callee::Runtime("ts_unknown_cast"),
                args: Vec::new(),
            }),
            Span::default(),
        ));
        unbox.blocks[bb_trap as usize].term = Term::Unreachable;
        unbox.blocks[bb_join as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out))));

        // Caller loads a global (`@g.ExitTypeId`) between `ts.unbox.view.0` and `Callee::Bound`.
        let mut caller = Body::new("caller_global_between".into(), (Ty::Unknown, Repr::F64));
        let u = caller.new_local(Ty::Unknown, Repr::F64, None);
        let w = caller.new_local(Ty::Iface(1), Repr::F64, None);
        let g_val = caller.new_local(Ty::Unknown, Repr::F64, None);
        let res = caller.new_local(Ty::Unknown, Repr::F64, None);
        caller.params.push(u);
        let cbb = caller.new_block();
        caller.blocks[cbb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w),
                    RValue::Call {
                        func: Callee::Static("ts.unbox.view.0".into()),
                        args: vec![Operand::Copy(Place::Local(u))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(g_val),
                    RValue::Load(Place::Global("@g.ExitTypeId".into())),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(res),
                    RValue::Call {
                        func: Callee::Bound { witness: Operand::Copy(Place::Local(w)), view: 1, slot: 0 },
                        args: vec![Operand::Copy(Place::Local(g_val)), Operand::Const(Const::Int(1))],
                    },
                ),
                Span::default(),
            ),
        ]);
        caller.blocks[cbb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(res))));

        let mut bodies = vec![vt_get_0, unbox, caller];
        elide_iface_value(&mut bodies, &analysis, &mut witnesses);

        assert_eq!(bodies.len(), 4);
        let synth = bodies
            .iter()
            .find(|b| b.name.starts_with("ts.unbox.view.0.slot.0"))
            .expect("slot.0 helper synthesized despite ENTRY InitUndef");
        assert!(crate::verify::verify(synth).is_ok());
        assert!(
            !synth.blocks.iter().any(|b| b
                .stmts
                .iter()
                .any(|s| matches!(s.kind, StmtKind::Assign(_, RValue::IfaceNew { .. }))))
        );

        let caller_after = &bodies[2];
        assert!(crate::verify::verify(caller_after).is_ok());
        assert_eq!(caller_after.blocks[0].stmts.len(), 2);
        assert!(matches!(
            &caller_after.blocks[0].stmts[0].kind,
            StmtKind::Assign(Place::Local(l), RValue::Load(Place::Global(g)))
                if *l == g_val && g == "@g.ExitTypeId"
        ));
        assert!(matches!(
            &caller_after.blocks[0].stmts[1].kind,
            StmtKind::Assign(Place::Local(l), RValue::Call { func: Callee::Static(name), args })
                if *l == res
                    && name.starts_with("ts.unbox.view.0.slot.0")
                    && args.len() == 3
        ));
    }

    #[test]
    fn ts_iface_value_peels_nested_iface_new_over_iface() {
        use crate::ty::SumSlot;

        let shape0 = Ty::Shape(0);
        let mut analysis = Analysis::default();
        analysis.described.push(shape0.clone());
        let (SumSlot::Desc, desc_tag) =
            analysis.slot_of(&Ty::Unknown, &Ty::Described).expect("unknown desc slot")
        else {
            panic!("expected Desc slot");
        };

        let mut witnesses = BTreeMap::new();
        witnesses.insert(
            "vt.1.shape_0".into(),
            WitnessTable {
                receiver: shape0.clone(),
                value: Some("vt.value.0".into()),
                entries: vec![None],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: false,
            },
        );
        witnesses.insert(
            "vt.2.iface_1".into(),
            WitnessTable {
                receiver: Ty::Iface(1),
                value: Some("vt.value.1".into()),
                entries: vec![None],
                properties: Vec::new(),
                view: Some(2),
                unwrapped: false,
            },
        );

        // Case A: `w1 = IfaceNew(s, vt.1.shape_0); w2 = IfaceNew(w1, vt.2.iface_1); u = ts_iface_value(w2)`
        // Peels both `IfaceNew`s directly to `SumNew(Desc, s)` (zero `IfaceNew`, zero `ts_iface_value`).
        let mut body_a = Body::new("nested_two_ifaces".into(), (Ty::Unknown, Repr::F64));
        let s = body_a.new_local(shape0.clone(), Repr::F64, None);
        let w1 = body_a.new_local(Ty::Iface(1), Repr::F64, None);
        let w2 = body_a.new_local(Ty::Iface(2), Repr::F64, None);
        let u = body_a.new_local(Ty::Unknown, Repr::F64, None);
        body_a.params.push(s);
        let ba = body_a.new_block();
        body_a.blocks[ba as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w1),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(s)),
                        vtable: "vt.1.shape_0".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w2),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(w1)),
                        vtable: "vt.2.iface_1".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(u),
                    RValue::Call {
                        func: Callee::Runtime("ts_iface_value"),
                        args: vec![Operand::Copy(Place::Local(w2))],
                    },
                ),
                Span::default(),
            ),
        ]);
        body_a.blocks[ba as usize].term = Term::Return(Some(Operand::Copy(Place::Local(u))));

        // Case B: `w = IfaceNew(inner_iface_param, vt.2.iface_1); u = ts_iface_value(w)`
        // Folds to `u = ts_iface_value(inner_iface_param)` and prunes `w`.
        let mut body_b = Body::new("outer_iface_only".into(), (Ty::Unknown, Repr::F64));
        let inner = body_b.new_local(Ty::Iface(1), Repr::F64, None);
        let w = body_b.new_local(Ty::Iface(2), Repr::F64, None);
        let ub = body_b.new_local(Ty::Unknown, Repr::F64, None);
        body_b.params.push(inner);
        let bb = body_b.new_block();
        body_b.blocks[bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(inner)),
                        vtable: "vt.2.iface_1".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ub),
                    RValue::Call {
                        func: Callee::Runtime("ts_iface_value"),
                        args: vec![Operand::Copy(Place::Local(w))],
                    },
                ),
                Span::default(),
            ),
        ]);
        body_b.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(ub))));

        let mut bodies = vec![body_a, body_b];
        elide_iface_value(&mut bodies, &analysis, &mut witnesses);

        assert!(crate::verify::verify(&bodies[0]).is_ok());
        assert_eq!(bodies[0].blocks[0].stmts.len(), 1);
        assert!(matches!(
            &bodies[0].blocks[0].stmts[0].kind,
            StmtKind::Assign(
                Place::Local(dst),
                RValue::SumNew {
                    tag,
                    slot: SumSlot::Desc,
                    value: Operand::Copy(Place::Local(src)),
                    desc: Some(d),
                    on_stack: false,
                }
            ) if *dst == u && *tag == desc_tag && *src == s && *d == shape0
        ));

        assert!(crate::verify::verify(&bodies[1]).is_ok());
        assert_eq!(bodies[1].blocks[0].stmts.len(), 1);
        assert!(matches!(
            &bodies[1].blocks[0].stmts[0].kind,
            StmtKind::Assign(
                Place::Local(dst),
                RValue::Call { func: Callee::Runtime("ts_iface_value"), args }
            ) if *dst == ub
                && matches!(args.as_slice(), [Operand::Copy(Place::Local(src))] if *src == inner)
        ));
    }

    #[test]
    fn unbox_unwrap_handles_sum_input_and_delegate_unboxer() {
        use crate::ty::SumSlot;

        let mut analysis = Analysis::default();
        analysis.sums.push(crate::infer::SumInfo { members: vec![Ty::Iface(1), Ty::Iface(2)] });
        let sum_ty = Ty::Sum(0);

        let mut witnesses = BTreeMap::new();
        witnesses.insert(
            "vt.1.unknown".into(),
            WitnessTable {
                receiver: Ty::Unknown,
                value: Some("vt.value.unk".into()),
                entries: vec![None],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: false,
            },
        );

        // `ts.unbox.view.0(u: unknown) -> Iface(1)`
        let mut unbox_unk = Body::new("ts.unbox.view.0".into(), (Ty::Iface(1), Repr::F64));
        let p0 = unbox_unk.new_local(Ty::Unknown, Repr::F64, None);
        unbox_unk.params.push(p0);
        let out0 = unbox_unk.new_local(Ty::Iface(1), Repr::F64, None);
        let b0 = unbox_unk.new_block();
        unbox_unk.blocks[b0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(out0),
                RValue::IfaceNew {
                    value: Operand::Copy(Place::Local(p0)),
                    vtable: "vt.1.unknown".into(),
                    on_stack: false,
                    unwrapped: false,
                },
            ),
            Span::default(),
        ));
        unbox_unk.blocks[b0 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out0))));

        // `ts.unbox.view.16(s: Sum([Iface(1), Iface(2)])) -> Iface(1)`:
        // - arm 0: SumGet(Iface(1)) -> out
        // - arm 1: SumGet(Iface(2)) -> ts_iface_value -> ts.unbox.view.0 -> out
        let mut unbox_sum = Body::new("ts.unbox.view.16".into(), (Ty::Iface(1), Repr::F64));
        let sp0 = unbox_sum.new_local(sum_ty.clone(), Repr::F64, None);
        unbox_sum.params.push(sp0);
        let out_s = unbox_sum.new_local(Ty::Iface(1), Repr::F64, None);
        let tag_l = unbox_sum.new_local(Ty::Num, Repr::Int, None);
        let is_0 = unbox_sum.new_local(Ty::Bool, Repr::Int, None);
        let got_1 = unbox_sum.new_local(Ty::Iface(1), Repr::F64, None);
        let got_2 = unbox_sum.new_local(Ty::Iface(2), Repr::F64, None);
        let unk_2 = unbox_sum.new_local(Ty::Unknown, Repr::F64, None);

        let sb0 = unbox_sum.new_block();
        let sb_arm0 = unbox_sum.new_block();
        let sb_arm1 = unbox_sum.new_block();
        let sb_join = unbox_sum.new_block();

        unbox_sum.blocks[sb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(Place::Local(out_s), RValue::Use(Operand::Const(Const::Undef))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(Place::Local(tag_l), RValue::SumTag(Operand::Copy(Place::Local(sp0)))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(is_0),
                    RValue::Binary(
                        BinOp::Eq,
                        Operand::Copy(Place::Local(tag_l)),
                        Operand::Const(Const::Int(0)),
                    ),
                ),
                Span::default(),
            ),
        ]);
        unbox_sum.blocks[sb0 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(is_0)), then: sb_arm0, else_: sb_arm1 };

        unbox_sum.blocks[sb_arm0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(got_1),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(sp0)),
                        ty: Ty::Iface(1),
                        slot: SumSlot::Ptr,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(Place::Local(out_s), RValue::Use(Operand::Copy(Place::Local(got_1)))),
                Span::default(),
            ),
        ]);
        unbox_sum.blocks[sb_arm0 as usize].term = Term::Goto(sb_join);

        unbox_sum.blocks[sb_arm1 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(got_2),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(sp0)),
                        ty: Ty::Iface(2),
                        slot: SumSlot::Ptr,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(unk_2),
                    RValue::Call {
                        func: Callee::Runtime("ts_iface_value"),
                        args: vec![Operand::Copy(Place::Local(got_2))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(out_s),
                    RValue::Call {
                        func: Callee::Static("ts.unbox.view.0".into()),
                        args: vec![Operand::Copy(Place::Local(unk_2))],
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox_sum.blocks[sb_arm1 as usize].term = Term::Goto(sb_join);
        unbox_sum.blocks[sb_join as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out_s))));

        let mut caller = Body::new("caller_sum_unwrap".into(), (Ty::Unknown, Repr::F64));
        let cs = caller.new_local(sum_ty, Repr::F64, None);
        let cw = caller.new_local(Ty::Iface(1), Repr::F64, None);
        let cu = caller.new_local(Ty::Unknown, Repr::F64, None);
        caller.params.push(cs);
        let cb = caller.new_block();
        caller.blocks[cb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cw),
                    RValue::Call {
                        func: Callee::Static("ts.unbox.view.16".into()),
                        args: vec![Operand::Copy(Place::Local(cs))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cu),
                    RValue::Call {
                        func: Callee::Runtime("ts_iface_value"),
                        args: vec![Operand::Copy(Place::Local(cw))],
                    },
                ),
                Span::default(),
            ),
        ]);
        caller.blocks[cb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(cu))));

        let mut bodies = vec![unbox_unk, unbox_sum, caller];
        elide_iface_value(&mut bodies, &analysis, &mut witnesses);

        // Both `ts.unbox.view.16.unwrap` and its transitive delegate `ts.unbox.view.0.unwrap` synthesized!
        let sum_unwrap = bodies
            .iter()
            .find(|b| b.name == "ts.unbox.view.16.unwrap")
            .expect("sum unboxer unwrap synthesized");
        let unk_unwrap = bodies
            .iter()
            .find(|b| b.name == "ts.unbox.view.0.unwrap")
            .expect("delegate unboxer unwrap synthesized");
        assert!(crate::verify::verify(sum_unwrap).is_ok());
        assert!(crate::verify::verify(unk_unwrap).is_ok());
        assert!(crate::verify::verify(&bodies[2]).is_ok());
        assert!(sum_unwrap.blocks[sb_arm1 as usize].stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                if n == "ts.unbox.view.0.unwrap"
        )));
    }

    #[test]
    fn sweep_dead_global_loads_removes_unused_and_keeps_live() {
        let mut body = Body::new("dead_globals".into(), (Ty::Unknown, Repr::F64));
        let dead1 = body.new_local(Ty::Unknown, Repr::F64, None);
        let dead2 = body.new_local(Ty::Unknown, Repr::F64, None);
        let dead_copy = body.new_local(Ty::Unknown, Repr::F64, None);
        let live = body.new_local(Ty::Unknown, Repr::F64, None);
        let bb = body.new_block();
        body.blocks[bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(Place::Local(dead1), RValue::Load(Place::Global("@g.unused1".into()))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(dead2),
                    RValue::Use(Operand::Copy(Place::Global("@g.unused2".into()))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(dead_copy),
                    RValue::Use(Operand::Copy(Place::Local(dead2))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(Place::Local(live), RValue::Load(Place::Global("@g.live".into()))),
                Span::default(),
            ),
        ]);
        body.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(live))));

        let mut bodies = vec![body];
        sweep_dead_global_loads(&mut bodies);

        assert!(crate::verify::verify(&bodies[0]).is_ok());
        assert_eq!(bodies[0].blocks[0].stmts.len(), 1);
        assert!(matches!(
            &bodies[0].blocks[0].stmts[0].kind,
            StmtKind::Assign(Place::Local(l), RValue::Load(Place::Global(g)))
                if *l == live && g == "@g.live"
        ));
    }

    #[test]
    fn elide_unbox_fn_calls_rewrites_single_use_to_unknown_fn_call() {
        let mut helper = Body::new("ts.unknown.fn_call.1.0".into(), (Ty::Unknown, Repr::F64));
        let h_fn = helper.new_local(Ty::Unknown, Repr::F64, None);
        let h_this = helper.new_local(Ty::Unknown, Repr::F64, None);
        let h_a0 = helper.new_local(Ty::Unknown, Repr::F64, None);
        helper.params.extend([h_fn, h_this, h_a0]);
        let hbb = helper.new_block();
        helper.blocks[hbb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(h_a0))));

        let fn_ty = Ty::Fn(std::sync::Arc::new(crate::ty::FnTy::new(vec![Ty::Unknown], Ty::Unknown)));
        let mut unbox_fn = Body::new("ts.unbox.fn.0".into(), (fn_ty.clone(), Repr::F64));
        let up0 = unbox_fn.new_local(Ty::Unknown, Repr::F64, None);
        unbox_fn.params.push(up0);
        let ubb = unbox_fn.new_block();
        unbox_fn.blocks[ubb as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));

        let mut caller = Body::new("caller_fn".into(), (Ty::Unknown, Repr::F64));
        let u = caller.new_local(Ty::Unknown, Repr::F64, None);
        let a0 = caller.new_local(Ty::Unknown, Repr::F64, None);
        let f = caller.new_local(fn_ty, Repr::F64, None);
        let res = caller.new_local(Ty::Unknown, Repr::F64, None);
        caller.params.extend([u, a0]);
        let cbb = caller.new_block();
        caller.blocks[cbb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(f),
                    RValue::Call {
                        func: Callee::Static("ts.unbox.fn.0".into()),
                        args: vec![Operand::Copy(Place::Local(u))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(res),
                    RValue::Call {
                        func: Callee::Closure(Operand::Copy(Place::Local(f))),
                        args: vec![Operand::Copy(Place::Local(a0)), Operand::Const(Const::Int(1))],
                    },
                ),
                Span::default(),
            ),
        ]);
        caller.blocks[cbb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(res))));

        let mut bodies = vec![helper, unbox_fn, caller];
        elide_unbox_fn_calls(&mut bodies, &Analysis::default(), &BTreeMap::new());

        assert!(crate::verify::verify(&bodies[2]).is_ok());
        assert_eq!(bodies[2].blocks[0].stmts.len(), 1);
        assert!(matches!(
            &bodies[2].blocks[0].stmts[0].kind,
            StmtKind::Assign(
                Place::Local(dst),
                RValue::Call { func: Callee::Static(name), args }
            ) if *dst == res
                && name == "ts.unknown.fn_call.1.0"
                && matches!(
                    args.as_slice(),
                    [
                        Operand::Copy(Place::Local(fn_arg)),
                        Operand::Const(Const::Undef),
                        Operand::Copy(Place::Local(arg0)),
                    ] if *fn_arg == u && *arg0 == a0
                )
        ));
    }

    #[test]
    fn unbox_view_slot_handles_fallback_pad_with_term_call_unwinds() {
        use crate::ty::SumSlot;

        let shape0 = Ty::Shape(0);
        let mut analysis = Analysis::default();
        analysis.described.push(shape0.clone());
        let (SumSlot::Desc, desc_tag) =
            analysis.slot_of(&Ty::Unknown, &Ty::Described).expect("unknown desc slot")
        else {
            panic!("expected Desc slot");
        };

        let mut witnesses = BTreeMap::new();
        witnesses.insert(
            "vt.1.shape_0".into(),
            WitnessTable {
                receiver: shape0.clone(),
                value: Some("vt.value.0".into()),
                entries: vec![Some("vt.get.0".into())],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: false,
            },
        );
        witnesses.insert(
            "vt.1.unknown".into(),
            WitnessTable {
                receiver: Ty::Unknown,
                value: Some("vt.value.unk".into()),
                entries: vec![Some("vt.get.unk".into())],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: false,
            },
        );

        let mut vt_get_0 = Body::new("vt.get.0".into(), (Ty::Unknown, Repr::F64));
        let vg_recv = vt_get_0.new_local(shape0.clone(), Repr::F64, None);
        let vg_arg = vt_get_0.new_local(Ty::Unknown, Repr::F64, None);
        let vg_argc = vt_get_0.new_local(Ty::Num, Repr::Int, None);
        vt_get_0.params.extend([vg_recv, vg_arg, vg_argc]);
        let vg_bb = vt_get_0.new_block();
        vt_get_0.blocks[vg_bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(vg_arg))));

        // Compiler-generated `ts.unbox.view.0` with `fallback_pad: Some(bb_pad)`.
        let mut unbox = Body::new("ts.unbox.view.0".into(), (Ty::Iface(1), Repr::F64));
        let p0 = unbox.new_local(Ty::Unknown, Repr::F64, None);
        unbox.params.push(p0);
        let out = unbox.new_local(Ty::Iface(1), Repr::F64, None);
        let is_sh = unbox.new_local(Ty::Bool, Repr::Int, None);
        let is_self = unbox.new_local(Ty::Bool, Repr::Int, None);
        let got_sh = unbox.new_local(shape0.clone(), Repr::F64, None);
        let got_self = unbox.new_local(Ty::Iface(1), Repr::F64, None);

        let bb0 = unbox.new_block();
        let bb_sh = unbox.new_block();
        let bb_chk_self = unbox.new_block();
        let bb_self = unbox.new_block();
        let bb_fb = unbox.new_block();
        let bb_trap = unbox.new_block();
        let bb_unreach = unbox.new_block();
        let bb_join = unbox.new_block();
        let bb_pad = unbox.new_block();
        unbox.fallback_pad = Some(bb_pad);

        unbox.blocks[bb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(is_sh),
                    RValue::DescIs {
                        value: Operand::Copy(Place::Local(p0)),
                        ask: DescAsk::Exact(shape0.clone()),
                        tag: desc_tag,
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox.blocks[bb0 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(is_sh)), then: bb_sh, else_: bb_chk_self };

        unbox.blocks[bb_sh as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(got_sh),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(p0)),
                        ty: shape0,
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(out),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(got_sh)),
                        vtable: "vt.1.shape_0".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox.blocks[bb_sh as usize].term = Term::Goto(bb_join);

        unbox.blocks[bb_chk_self as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(is_self),
                RValue::DescIs {
                    value: Operand::Copy(Place::Local(p0)),
                    ask: DescAsk::Exact(Ty::Iface(1)),
                    tag: desc_tag,
                },
            ),
            Span::default(),
        ));
        unbox.blocks[bb_chk_self as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(is_self)), then: bb_self, else_: bb_fb };

        unbox.blocks[bb_self as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(got_self),
                RValue::SumGet {
                    value: Operand::Copy(Place::Local(p0)),
                    ty: Ty::Iface(1),
                    slot: SumSlot::Desc,
                },
            ),
            Span::default(),
        ));
        unbox.blocks[bb_self as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(got_self))));

        // Fallback arm (`vt.get.unk` not in `entry_sigs`, so triggers `FallbackBound`).
        unbox.blocks[bb_fb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(out),
                RValue::IfaceNew {
                    value: Operand::Copy(Place::Local(p0)),
                    vtable: "vt.1.unknown".into(),
                    on_stack: false,
                    unwrapped: false,
                },
            ),
            Span::default(),
        ));
        unbox.blocks[bb_fb as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(is_sh)),
            then: bb_join,
            else_: bb_trap,
        };

        unbox.blocks[bb_trap as usize].term = Term::Call {
            func: Callee::Runtime("ts_unknown_cast"),
            args: Vec::new(),
            dest: None,
            ret: bb_unreach,
            unwind: Some(bb_pad),
        };
        unbox.blocks[bb_unreach as usize].term = Term::Unreachable;
        unbox.blocks[bb_join as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out))));
        unbox.blocks[bb_pad as usize].term = Term::Resume;

        let skeleton =
            plan_unbox_slot_skeleton(&unbox).expect("body with fallback_pad must plan skeleton");
        let entry_sigs = build_bound_entry_sigs(&[vt_get_0]);
        let spec = SlotSpecKey {
            bare_name: "ts.unbox.view.0".into(),
            slot: 0,
            extra_params: vec![(Ty::Unknown, Repr::F64), (Ty::Num, Repr::Int)],
            ret_ty: Ty::Unknown,
            ret_repr: Repr::F64,
        };
        let synth = apply_unbox_slot(
            &unbox,
            &skeleton,
            "ts.unbox.view.0.slot.0",
            &spec,
            &witnesses,
            &entry_sigs,
        );

        assert!(crate::verify::verify(&synth).is_ok());
        assert_eq!(synth.fallback_pad, Some(bb_pad));
        // Shape arm split into `Term::Call(Static("vt.get.0"), unwind: Some(bb_pad))`.
        assert!(matches!(
            &synth.blocks[bb_sh as usize].term,
            Term::Call { func: Callee::Static(n), unwind, .. }
                if n == "vt.get.0" && *unwind == Some(bb_pad)
        ));
        // FallbackBound arm kept `tmp_w = IfaceNew` and split into `Term::Call(Bound, unwind: Some(bb_pad))`.
        assert!(matches!(
            &synth.blocks[bb_fb as usize].term,
            Term::Call { func: Callee::Bound { slot: 0, .. }, unwind, .. }
                if *unwind == Some(bb_pad)
        ));
        // Direct-return self-iface arm uses `Term::Call(Bound, unwind: Some(bb_pad))`.
        assert!(matches!(
            &synth.blocks[bb_self as usize].term,
            Term::Call { func: Callee::Bound { slot: 0, .. }, unwind, .. }
                if *unwind == Some(bb_pad)
        ));
    }

    #[test]
    fn collapse_nested_iface_new_handles_identity_round_trip() {
        let mut witnesses = BTreeMap::new();
        witnesses.insert(
            "vt.2.iface_1".into(),
            WitnessTable {
                receiver: Ty::Iface(1),
                value: Some("vt.value.2".into()),
                entries: vec![Some("vt.m.2".into())],
                properties: Vec::new(),
                view: Some(2),
                unwrapped: false,
            },
        );
        witnesses.insert(
            "vt.1.iface_2".into(),
            WitnessTable {
                receiver: Ty::Iface(2),
                value: Some("vt.value.1".into()),
                entries: vec![Some("vt.m.1".into())],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: false,
            },
        );

        let mut body = Body::new("roundtrip".into(), (Ty::Iface(1), Repr::F64));
        let orig = body.new_local(Ty::Iface(1), Repr::F64, None);
        let mid = body.new_local(Ty::Iface(2), Repr::F64, None);
        let back = body.new_local(Ty::Iface(1), Repr::F64, None);
        body.params.push(orig);
        let bb0 = body.new_block();
        body.blocks[bb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(mid),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(orig)),
                        vtable: "vt.2.iface_1".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(back),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(mid)),
                        vtable: "vt.1.iface_2".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
        ]);
        body.blocks[bb0 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(back))));

        let mut bodies = vec![body];
        elide_iface_value(&mut bodies, &Analysis::default(), &mut witnesses);

        let out = &bodies[0];
        assert!(crate::verify::verify(out).is_ok());
        assert_eq!(out.blocks[0].stmts.len(), 1);
        assert!(matches!(
            &out.blocks[0].stmts[0].kind,
            StmtKind::Assign(Place::Local(dst), RValue::Use(Operand::Copy(Place::Local(src))))
                if *dst == back && *src == orig
        ));
    }

    #[test]
    fn elide_iface_value_handles_multi_arm_join_local() {
        use crate::ty::SumSlot;

        let shape0 = Ty::Shape(0);
        let mut analysis = Analysis::default();
        analysis.described.push(shape0.clone());

        let mut witnesses = BTreeMap::new();
        witnesses.insert(
            "vt.1.shape_0".into(),
            WitnessTable {
                receiver: shape0.clone(),
                value: Some("vt.value.0".into()),
                entries: vec![None],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: false,
            },
        );

        let mut body = Body::new("multi_arm_join".into(), (Ty::Unknown, Repr::F64));
        let cond = body.new_local(Ty::Bool, Repr::Int, None);
        let obj = body.new_local(shape0, Repr::F64, None);
        let other_iface = body.new_local(Ty::Iface(1), Repr::F64, None);
        let join_l = body.new_local(Ty::Iface(1), Repr::F64, None);
        let out = body.new_local(Ty::Unknown, Repr::F64, None);
        body.params.extend([cond, obj, other_iface]);

        let bb0 = body.new_block();
        let bb1 = body.new_block();
        let bb2 = body.new_block();
        let bb_join = body.new_block();

        body.blocks[bb0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(join_l), RValue::Use(Operand::Const(Const::Undef))),
            Span::default(),
        ));
        body.blocks[bb0 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(cond)), then: bb1, else_: bb2 };

        body.blocks[bb1 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(join_l),
                RValue::IfaceNew {
                    value: Operand::Copy(Place::Local(obj)),
                    vtable: "vt.1.shape_0".into(),
                    on_stack: false,
                    unwrapped: false,
                },
            ),
            Span::default(),
        ));
        body.blocks[bb1 as usize].term = Term::Goto(bb_join);

        body.blocks[bb2 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(join_l),
                RValue::Use(Operand::Copy(Place::Local(other_iface))),
            ),
            Span::default(),
        ));
        body.blocks[bb2 as usize].term = Term::Goto(bb_join);

        body.blocks[bb_join as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(out),
                RValue::Call {
                    func: Callee::Runtime("ts_iface_value"),
                    args: vec![Operand::Copy(Place::Local(join_l))],
                },
            ),
            Span::default(),
        ));
        body.blocks[bb_join as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out))));

        let mut bodies = vec![body];
        elide_iface_value(&mut bodies, &analysis, &mut witnesses);

        let res = &bodies[0];
        assert!(crate::verify::verify(res).is_ok());
        // No `IfaceNew` remains anywhere.
        assert!(!res.blocks.iter().any(|b| {
            b.stmts
                .iter()
                .any(|s| matches!(s.kind, StmtKind::Assign(_, RValue::IfaceNew { .. })))
        }));
        // Arm 1 erased directly to `SumNew(Desc, obj)`.
        assert!(matches!(
            &res.blocks[bb1 as usize].stmts[0].kind,
            StmtKind::Assign(
                Place::Local(_),
                RValue::SumNew {
                    slot: SumSlot::Desc,
                    value: Operand::Copy(Place::Local(s)),
                    ..
                }
            ) if *s == obj
        ));
        // Arm 2 calls `ts_iface_value(other_iface)`.
        assert!(matches!(
            &res.blocks[bb2 as usize].stmts[0].kind,
            StmtKind::Assign(
                Place::Local(_),
                RValue::Call { func: Callee::Runtime("ts_iface_value"), args }
            ) if matches!(args.as_slice(), [Operand::Copy(Place::Local(s))] if *s == other_iface)
        ));
        // Join block reads the fresh `Ty::Unknown` local via `RValue::Use` (no `ts_iface_value`).
        assert!(matches!(
            &res.blocks[bb_join as usize].stmts[0].kind,
            StmtKind::Assign(Place::Local(d), RValue::Use(Operand::Copy(Place::Local(_))))
                if *d == out
        ));
    }

    #[test]
    fn elide_unbox_fn_calls_generalizes_typed_params_and_void_return() {
        use crate::ty::SumSlot;

        let shape0 = Ty::Shape(0);
        let mut analysis = Analysis::default();
        analysis.described.push(shape0.clone());

        let mut witnesses = BTreeMap::new();
        witnesses.insert(
            "vt.1.shape_0".into(),
            WitnessTable {
                receiver: shape0,
                value: Some("vt.value.0".into()),
                entries: vec![None],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: false,
            },
        );

        let mut helper = Body::new("ts.unknown.fn_call.2.0".into(), (Ty::Unknown, Repr::F64));
        let h_fn = helper.new_local(Ty::Unknown, Repr::F64, None);
        let h_this = helper.new_local(Ty::Unknown, Repr::F64, None);
        let h_a0 = helper.new_local(Ty::Unknown, Repr::F64, None);
        let h_a1 = helper.new_local(Ty::Unknown, Repr::F64, None);
        helper.params.extend([h_fn, h_this, h_a0, h_a1]);
        let hbb = helper.new_block();
        helper.blocks[hbb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(h_a0))));

        let fn_ty = Ty::Fn(std::sync::Arc::new(crate::ty::FnTy::new(
            vec![Ty::Num, Ty::Iface(1)],
            Ty::Void,
        )));
        let mut unbox_fn = Body::new("ts.unbox.fn.14".into(), (fn_ty.clone(), Repr::F64));
        let up0 = unbox_fn.new_local(Ty::Unknown, Repr::F64, None);
        unbox_fn.params.push(up0);
        let ubb = unbox_fn.new_block();
        unbox_fn.blocks[ubb as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));

        let mut caller = Body::new("caller_typed_void".into(), (Ty::Void, Repr::Int));
        let u = caller.new_local(Ty::Unknown, Repr::F64, None);
        let n = caller.new_local(Ty::Num, Repr::Int, None);
        let w = caller.new_local(Ty::Iface(1), Repr::F64, None);
        let f = caller.new_local(fn_ty, Repr::F64, None);
        caller.params.extend([u, n, w]);
        let cbb = caller.new_block();
        caller.blocks[cbb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(f),
                    RValue::Call {
                        func: Callee::Static("ts.unbox.fn.14".into()),
                        args: vec![Operand::Copy(Place::Local(u))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Eval(RValue::Call {
                    func: Callee::Closure(Operand::Copy(Place::Local(f))),
                    args: vec![
                        Operand::Copy(Place::Local(n)),
                        Operand::Copy(Place::Local(w)),
                        Operand::Const(Const::Int(2)),
                    ],
                }),
                Span::default(),
            ),
        ]);
        caller.blocks[cbb as usize].term = Term::Return(None);

        let mut bodies = vec![helper, unbox_fn, caller];
        elide_unbox_fn_calls(&mut bodies, &analysis, &witnesses);

        let out = &bodies[2];
        assert!(crate::verify::verify(out).is_ok());
        // Expect: Cast(IntToF64), SumNew(Box), ts_iface_value(w), and Assign(discard, ts.unknown.fn_call.2.0).
        assert!(out.blocks[0].stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::SumNew { slot: SumSlot::Box, .. })
        )));
        assert!(out.blocks[0].stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Runtime("ts_iface_value"), .. })
        )));
        // Void return assigns to a fresh `Ty::Unknown` discard temp so RC drops it cleanly.
        assert!(matches!(
            &out.blocks[0].stmts.last().unwrap().kind,
            StmtKind::Assign(
                Place::Local(discard),
                RValue::Call { func: Callee::Static(name), args }
            ) if name == "ts.unknown.fn_call.2.0"
                && args.len() == 4
                && out.locals[*discard as usize].ty == Ty::Unknown
        ));
    }

    #[test]
    fn elide_iface_value_synthesizes_direct_witness_on_demand() {
        let shape0 = Ty::Shape(0);
        let mut analysis = Analysis::default();
        analysis.described.push(shape0.clone());

        let mut witnesses = BTreeMap::new();
        witnesses.insert(
            "vt.1.shape_0".into(),
            WitnessTable {
                receiver: shape0.clone(),
                value: Some("vt.value.shape0".into()),
                entries: vec![Some("vt.m0.shape0".into()), Some("vt.m1.shape0".into())],
                properties: vec![Some("vt.p0.shape0".into())],
                view: Some(1),
                unwrapped: false,
            },
        );
        witnesses.insert(
            "vt.2.iface_1".into(),
            WitnessTable {
                receiver: Ty::Iface(1),
                value: Some("vt.value.iface1".into()),
                entries: vec![
                    Some("vt.outer.m0".into()),
                    Some("vt.outer.const".into()),
                    Some("vt.outer.bound_and_val".into()),
                ],
                properties: vec![Some("vt.outer.p0".into())],
                view: Some(2),
                unwrapped: false,
            },
        );

        let make_mid_fn = |name: &str, ret_val: f64| -> Body {
            let mut b = Body::new(name.into(), (Ty::Num, Repr::F64));
            let p0 = b.new_local(shape0.clone(), Repr::F64, None);
            let argc = b.new_local(Ty::Num, Repr::Int, None);
            b.params.extend([p0, argc]);
            let bb = b.new_block();
            b.blocks[bb as usize].term =
                Term::Return(Some(Operand::Const(Const::F64(ret_val.to_bits()))));
            b
        };
        let mut vt_val_shape0 = Body::new("vt.value.shape0".into(), (Ty::Unknown, Repr::F64));
        let vp0 = vt_val_shape0.new_local(shape0.clone(), Repr::F64, None);
        let vargc = vt_val_shape0.new_local(Ty::Num, Repr::Int, None);
        vt_val_shape0.params.extend([vp0, vargc]);
        let vbb = vt_val_shape0.new_block();
        vt_val_shape0.blocks[vbb as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));

        // Fast-forwarding entry: `Callee::Bound(w, 0)(argc)`.
        let mut outer_m0 = Body::new("vt.outer.m0".into(), (Ty::Num, Repr::F64));
        let m0_w = outer_m0.new_local(Ty::Iface(1), Repr::F64, None);
        let m0_argc = outer_m0.new_local(Ty::Num, Repr::Int, None);
        let m0_res = outer_m0.new_local(Ty::Num, Repr::F64, None);
        outer_m0.params.extend([m0_w, m0_argc]);
        let bb = outer_m0.new_block();
        outer_m0.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(m0_res),
                RValue::Call {
                    func: Callee::Bound { witness: Operand::Copy(Place::Local(m0_w)), view: 1, slot: 0 },
                    args: vec![Operand::Copy(Place::Local(m0_argc))],
                },
            ),
            Span::default(),
        ));
        outer_m0.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(m0_res))));

        // Unread-receiver constant entry.
        let mut outer_const = Body::new("vt.outer.const".into(), (Ty::Num, Repr::F64));
        let oc_w = outer_const.new_local(Ty::Iface(1), Repr::F64, None);
        let oc_argc = outer_const.new_local(Ty::Num, Repr::Int, None);
        outer_const.params.extend([oc_w, oc_argc]);
        let bb = outer_const.new_block();
        outer_const.blocks[bb as usize].term =
            Term::Return(Some(Operand::Const(Const::F64(42.0_f64.to_bits()))));

        // Bound-substitution entry calling both `ts_iface_value(w)` and `Callee::Bound(w, 1)`.
        let mut outer_bound = Body::new("vt.outer.bound_and_val".into(), (Ty::Num, Repr::F64));
        let ob_w = outer_bound.new_local(Ty::Iface(1), Repr::F64, None);
        let ob_argc = outer_bound.new_local(Ty::Num, Repr::Int, None);
        let ob_u = outer_bound.new_local(Ty::Unknown, Repr::F64, None);
        let ob_res = outer_bound.new_local(Ty::Num, Repr::F64, None);
        outer_bound.params.extend([ob_w, ob_argc]);
        let bb = outer_bound.new_block();
        outer_bound.blocks[bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ob_u),
                    RValue::Call {
                        func: Callee::Runtime("ts_iface_value"),
                        args: vec![Operand::Copy(Place::Local(ob_w))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ob_res),
                    RValue::Call {
                        func: Callee::Bound {
                            witness: Operand::Copy(Place::Local(ob_w)),
                            view: 1,
                            slot: 1,
                        },
                        args: vec![Operand::Copy(Place::Local(ob_argc))],
                    },
                ),
                Span::default(),
            ),
        ]);
        outer_bound.blocks[bb as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(ob_res))));

        // Property forwarding entry with `ts_require_property_receiver(w)` -> slot 2 (`properties[0]`).
        let mut outer_p0 = Body::new("vt.outer.p0".into(), (Ty::Num, Repr::F64));
        let op_w = outer_p0.new_local(Ty::Iface(1), Repr::F64, None);
        let op_argc = outer_p0.new_local(Ty::Num, Repr::Int, None);
        let op_res = outer_p0.new_local(Ty::Num, Repr::F64, None);
        outer_p0.params.extend([op_w, op_argc]);
        let bb = outer_p0.new_block();
        outer_p0.blocks[bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Eval(RValue::Call {
                    func: Callee::Runtime("ts_require_property_receiver"),
                    args: vec![Operand::Copy(Place::Local(op_w))],
                }),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(op_res),
                    RValue::Call {
                        func: Callee::Bound {
                            witness: Operand::Copy(Place::Local(op_w)),
                            view: 1,
                            slot: 2,
                        },
                        args: vec![Operand::Copy(Place::Local(op_argc))],
                    },
                ),
                Span::default(),
            ),
        ]);
        outer_p0.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(op_res))));

        // Caller: `w1 = IfaceNew(x, vt.1.shape_0); w2 = IfaceNew(w1, vt.2.iface_1); return w2;`
        let mut caller = Body::new("nested_caller".into(), (Ty::Iface(2), Repr::F64));
        let c_x = caller.new_local(shape0.clone(), Repr::F64, None);
        let c_w1 = caller.new_local(Ty::Iface(1), Repr::F64, None);
        let c_w2 = caller.new_local(Ty::Iface(2), Repr::F64, None);
        caller.params.push(c_x);
        let bb = caller.new_block();
        caller.blocks[bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(c_w1),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(c_x)),
                        vtable: "vt.1.shape_0".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(c_w2),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(c_w1)),
                        vtable: "vt.2.iface_1".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
        ]);
        caller.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(c_w2))));

        let mut bodies = vec![
            make_mid_fn("vt.m0.shape0", 1.0),
            make_mid_fn("vt.m1.shape0", 2.0),
            make_mid_fn("vt.p0.shape0", 3.0),
            vt_val_shape0,
            outer_m0,
            outer_const,
            outer_bound,
            outer_p0,
            caller,
        ];
        elide_iface_value(&mut bodies, &analysis, &mut witnesses);

        let (direct_sym, direct_table) = witnesses
            .iter()
            .find(|(k, _)| k.starts_with("vt.2.direct."))
            .expect("expected synthesized direct witness table");
        assert_eq!(direct_table.view, Some(2));
        assert_eq!(direct_table.receiver, shape0);
        assert_eq!(direct_table.value.as_deref(), Some("vt.value.shape0"));
        assert_eq!(direct_table.entries[0].as_deref(), Some("vt.m0.shape0"));
        assert_eq!(direct_table.entries[1].as_deref(), Some("vt.outer.const"));
        let synth_bound_name =
            direct_table.entries[2].as_deref().expect("expected synthesized bound adapter");
        assert!(synth_bound_name.starts_with("vt.outer.bound_and_val.direct."));
        assert_eq!(direct_table.properties[0].as_deref(), Some("vt.p0.shape0"));

        let caller_out = bodies.iter().find(|b| b.name == "nested_caller").unwrap();
        let iface_news: Vec<_> = caller_out.blocks[0]
            .stmts
            .iter()
            .filter_map(|s| match &s.kind {
                StmtKind::Assign(_, RValue::IfaceNew { value, vtable, .. }) => {
                    Some((value, vtable.as_str()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(iface_news.len(), 1);
        assert_eq!(iface_news[0].1, direct_sym.as_str());
        assert_eq!(iface_news[0].0.local(), Some(c_x));

        let synth_body = bodies.iter().find(|b| b.name == synth_bound_name).unwrap();
        assert_eq!(synth_body.locals[0].ty, shape0);
        assert!(synth_body.blocks[0].stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), args })
                if n == "vt.value.shape0" && args.len() == 2
        )));
        assert!(synth_body.blocks[0].stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), args })
                if n == "vt.m1.shape0" && args.len() == 2
        )));
        assert!(!synth_body.blocks[0].stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Bound { .. }, .. })
                | StmtKind::Assign(_, RValue::Call { func: Callee::Runtime("ts_iface_value"), .. })
        )));
        for b in &bodies {
            assert!(crate::verify::verify(b).is_ok(), "verify failed on {}", b.name);
        }
    }

    #[test]
    fn elide_tag_only_unknown_sum_specializes_tag_callers_and_keeps_cast_traps() {
        use crate::mir::BinOp;
        use crate::ty::SumSlot;

        let sum_ty = Ty::Sum(0);
        let mut sum_helper = Body::new("ts.unknown.sum.0.0.0.0".into(), (sum_ty.clone(), Repr::F64));
        let u = sum_helper.new_local(Ty::Unknown, Repr::F64, None);
        let out = sum_helper.new_local(sum_ty.clone(), Repr::F64, None);
        let tag = sum_helper.new_local(Ty::Num, Repr::Int, None);
        let cond = sum_helper.new_local(Ty::Bool, Repr::Int, None);
        let obj = sum_helper.new_local(Ty::Class("Exit".into()), Repr::F64, None);
        let w = sum_helper.new_local(Ty::Iface(1), Repr::F64, None);
        sum_helper.params.push(u);

        let bb0 = sum_helper.new_block();
        let bb_hit = sum_helper.new_block();
        let bb_miss = sum_helper.new_block();
        let bb_join = sum_helper.new_block();

        sum_helper.blocks[bb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(tag),
                    RValue::SumTag(Operand::Copy(Place::Local(u))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cond),
                    RValue::Binary(
                        BinOp::Eq,
                        Operand::Copy(Place::Local(tag)),
                        Operand::Const(Const::Int(6)),
                    ),
                ),
                Span::default(),
            ),
        ]);
        sum_helper.blocks[bb0 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(cond)), then: bb_hit, else_: bb_miss };

        sum_helper.blocks[bb_hit as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(obj),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(u)),
                        ty: Ty::Class("Exit".into()),
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(obj)),
                        vtable: "vt.1.Exit".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(out),
                    RValue::SumNew {
                        tag: 1,
                        slot: SumSlot::Ptr,
                        value: Operand::Copy(Place::Local(w)),
                        desc: None,
                        on_stack: false,
                    },
                ),
                Span::default(),
            ),
        ]);
        sum_helper.blocks[bb_hit as usize].term = Term::Goto(bb_join);

        sum_helper.blocks[bb_miss as usize].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call {
                func: Callee::Runtime("ts_unknown_cast"),
                args: Vec::new(),
            }),
            Span::default(),
        ));
        sum_helper.blocks[bb_miss as usize].term = Term::Unreachable;

        sum_helper.blocks[bb_join as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(out))));

        // Caller 1: only reads `SumTag` through a local copy -> specializes to `.tag`.
        let mut caller_tag = Body::new("caller_tag_only".into(), (Ty::Num, Repr::Int));
        let cu = caller_tag.new_local(Ty::Unknown, Repr::F64, None);
        let cs = caller_tag.new_local(sum_ty.clone(), Repr::F64, None);
        let cs2 = caller_tag.new_local(sum_ty.clone(), Repr::F64, None);
        let ctag = caller_tag.new_local(Ty::Num, Repr::Int, None);
        caller_tag.params.push(cu);
        let bb = caller_tag.new_block();
        caller_tag.blocks[bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cs),
                    RValue::Call {
                        func: Callee::Static("ts.unknown.sum.0.0.0.0".into()),
                        args: vec![Operand::Copy(Place::Local(cu))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cs2),
                    RValue::Use(Operand::Copy(Place::Local(cs))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ctag),
                    RValue::SumTag(Operand::Copy(Place::Local(cs2))),
                ),
                Span::default(),
            ),
        ]);
        caller_tag.blocks[bb as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(ctag))));

        // Caller 2: reads payload via `SumGet` -> must keep calling `ts.unknown.sum.0.0.0.0`.
        let mut caller_payload = Body::new("caller_reads_payload".into(), (Ty::Iface(1), Repr::F64));
        let pu = caller_payload.new_local(Ty::Unknown, Repr::F64, None);
        let ps = caller_payload.new_local(sum_ty, Repr::F64, None);
        let pv = caller_payload.new_local(Ty::Iface(1), Repr::F64, None);
        caller_payload.params.push(pu);
        let bb = caller_payload.new_block();
        caller_payload.blocks[bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ps),
                    RValue::Call {
                        func: Callee::Static("ts.unknown.sum.0.0.0.0".into()),
                        args: vec![Operand::Copy(Place::Local(pu))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(pv),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(ps)),
                        ty: Ty::Iface(1),
                        slot: SumSlot::Ptr,
                    },
                ),
                Span::default(),
            ),
        ]);
        caller_payload.blocks[bb as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(pv))));

        let mut bodies = vec![sum_helper, caller_tag, caller_payload];
        elide_tag_only_unknown_sum(&mut bodies);

        let tag_body = bodies
            .iter()
            .find(|b| b.name == "ts.unknown.sum.0.0.0.0.tag")
            .expect("expected ts.unknown.sum.0.0.0.0.tag helper");
        assert_eq!(tag_body.ret, (Ty::Num, Repr::Int));
        assert!(!tag_body.blocks.iter().any(|b| b.stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::IfaceNew { .. } | RValue::SumNew { .. } | RValue::SumGet { .. })
        ))));
        assert!(tag_body.blocks.iter().any(|b| b.stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Use(Operand::Const(Const::Int(1))))
        ))));
        assert!(tag_body.blocks.iter().any(|b| b.stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Eval(RValue::Call { func: Callee::Runtime("ts_unknown_cast"), .. })
        ))));

        let caller_tag_out = bodies.iter().find(|b| b.name == "caller_tag_only").unwrap();
        assert!(caller_tag_out.blocks[0].stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                if n == "ts.unknown.sum.0.0.0.0.tag"
        )));
        assert!(!caller_tag_out.blocks[0].stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::SumTag(_))
        )));

        let caller_payload_out = bodies.iter().find(|b| b.name == "caller_reads_payload").unwrap();
        assert!(caller_payload_out.blocks[0].stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                if n == "ts.unknown.sum.0.0.0.0"
        )));

        for b in &bodies {
            assert!(crate::verify::verify(b).is_ok(), "verify failed on {}", b.name);
        }
    }

    #[test]
    fn reverse_unbox_cross_view_folds_to_recast_when_tables_cover_and_rejects_uncovered() {
        let ctx_cls = Ty::Class("ContextImpl".into());
        let extra_cls = Ty::Class("ExtraImpl".into());

        let mut witnesses = BTreeMap::new();
        // View 1 (`Context<unknown>`) and View 2 (`Context<never>`) both hold only `ContextImpl`.
        witnesses.insert(
            "vt.1.ContextImpl".into(),
            WitnessTable {
                receiver: ctx_cls.clone(),
                value: Some("vt.value.ctx".into()),
                entries: vec![Some("vt.m.0".into())],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: true,
            },
        );
        witnesses.insert(
            "vt.2.ContextImpl".into(),
            WitnessTable {
                receiver: ctx_cls.clone(),
                value: Some("vt.value.ctx".into()),
                entries: vec![Some("vt.m.0".into())],
                properties: Vec::new(),
                view: Some(2),
                unwrapped: true,
            },
        );
        // View 3 has an extra receiver `ExtraImpl` not covered by View 2.
        witnesses.insert(
            "vt.3.ContextImpl".into(),
            WitnessTable {
                receiver: ctx_cls,
                value: Some("vt.value.ctx".into()),
                entries: vec![Some("vt.m.0".into())],
                properties: Vec::new(),
                view: Some(3),
                unwrapped: true,
            },
        );
        witnesses.insert(
            "vt.3.ExtraImpl".into(),
            WitnessTable {
                receiver: extra_cls,
                value: Some("vt.value.extra".into()),
                entries: vec![Some("vt.m.1".into())],
                properties: Vec::new(),
                view: Some(3),
                unwrapped: true,
            },
        );

        let make_unbox = || {
            let mut unbox = Body::new("ts.unbox.view.10".into(), (Ty::Iface(2), Repr::F64));
            let p0 = unbox.new_local(Ty::Unknown, Repr::F64, None);
            unbox.params.push(p0);
            let bb = unbox.new_block();
            unbox.blocks[bb as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));
            unbox
        };

        let make_caller = |name: &str, src_view: u32| {
            let mut body = Body::new(name.into(), (Ty::Iface(2), Repr::F64));
            let self_iface = body.new_local(Ty::Iface(src_view), Repr::F64, None);
            let erased = body.new_local(Ty::Unknown, Repr::F64, None);
            let out = body.new_local(Ty::Iface(2), Repr::F64, None);
            body.params.push(self_iface);
            let bb = body.new_block();
            body.blocks[bb as usize].stmts.extend([
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(erased),
                        RValue::Call {
                            func: Callee::Runtime("ts_iface_value"),
                            args: vec![Operand::Copy(Place::Local(self_iface))],
                        },
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(out),
                        RValue::Call {
                            func: Callee::Static("ts.unbox.view.10".into()),
                            args: vec![Operand::Copy(Place::Local(erased))],
                        },
                    ),
                    Span::default(),
                ),
            ]);
            body.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out))));
            body
        };

        let analysis = Analysis::default();
        let mut bodies = vec![
            make_unbox(),
            make_caller("covered_cross_view", 1),
            make_caller("uncovered_cross_view", 3),
        ];
        elide_iface_value(&mut bodies, &analysis, &mut witnesses);

        // Covered cross-view folds to zero-instruction `RValue::Recast` and prunes `ts_iface_value`.
        let covered = &bodies[1];
        assert!(crate::verify::verify(covered).is_ok());
        assert_eq!(covered.blocks[0].stmts.len(), 1);
        assert!(matches!(
            &covered.blocks[0].stmts[0].kind,
            StmtKind::Assign(
                Place::Local(_),
                RValue::Recast {
                    value: Operand::Copy(Place::Local(src)),
                    from: 1,
                    to: 2,
                }
            ) if *src == 0
        ));

        // Uncovered cross-view (`View 3` has `ExtraImpl` absent from `View 2`) must NOT fold.
        let uncovered = &bodies[2];
        assert!(crate::verify::verify(uncovered).is_ok());
        assert!(uncovered.blocks[0].stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                if n == "ts.unbox.view.10"
        )));

        // Aliased `src_view` must also decline cross-view folding.
        let aliased_analysis = Analysis::default();
        aliased_analysis.aliased_views.write().unwrap().insert(1);
        let mut aliased_bodies = vec![make_unbox(), make_caller("aliased_cross_view", 1)];
        elide_iface_value(&mut aliased_bodies, &aliased_analysis, &mut witnesses);
        assert!(crate::verify::verify(&aliased_bodies[1]).is_ok());
        assert!(aliased_bodies[1].blocks[0].stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                if n == "ts.unbox.view.10"
        )));
    }

    #[test]
    fn elide_cross_view_reverse_unbox_emits_guarded_recast_for_uncovered_downcast() {
        use crate::ty::{SumSlot, Ty};

        let flat_shape = Ty::Shape(10);
        let overlay_shape = Ty::Shape(11);
        let proto_shape = Ty::Shape(12);
        let widened_shape = Ty::Shape(13);

        let mut witnesses = std::collections::BTreeMap::new();
        // View 1 (super-view, e.g. `Context<never>`): includes flat, overlay, AND proto (not in View 2).
        for (sym, recv) in [
            ("vt.1.flat", flat_shape.clone()),
            ("vt.1.overlay", overlay_shape.clone()),
            ("vt.1.proto", proto_shape),
            ("vt.1.widened", widened_shape.clone()),
        ] {
            witnesses.insert(
                sym.into(),
                WitnessTable {
                    receiver: recv,
                    value: Some("vt.value.shape".into()),
                    entries: vec![Some("vt.m.0".into())],
                    properties: Vec::new(),
                    view: Some(1),
                    unwrapped: true,
                },
            );
        }
        // View 2 (sub-view, e.g. `ContextImpl<never>`): only flat, overlay, and a widened shape.
        for (sym, recv) in [
            ("vt.2.flat", flat_shape.clone()),
            ("vt.2.overlay", overlay_shape.clone()),
            ("vt.2.widened", widened_shape.clone()),
        ] {
            witnesses.insert(
                sym.into(),
                WitnessTable {
                    receiver: recv,
                    value: Some("vt.value.shape".into()),
                    entries: vec![Some("vt.m.0".into())],
                    properties: Vec::new(),
                    view: Some(2),
                    unwrapped: true,
                },
            );
        }

        // `ts.unbox.view.10(u: unknown) -> Ty::Iface(2)` with direct arms for flat, overlay, and widened.
        let mut unbox = Body::new("ts.unbox.view.10".into(), (Ty::Iface(2), Repr::F64));
        let up0 = unbox.new_local(Ty::Unknown, Repr::F64, None);
        let u_flat = unbox.new_local(flat_shape.clone(), Repr::F64, None);
        let u_over = unbox.new_local(overlay_shape.clone(), Repr::F64, None);
        let u_wide = unbox.new_local(widened_shape.clone(), Repr::F64, None);
        let u_out = unbox.new_local(Ty::Iface(2), Repr::F64, None);
        unbox.params.push(up0);
        let ub0 = unbox.new_block();
        let ub1 = unbox.new_block();
        let ub2 = unbox.new_block();
        let ub_join = unbox.new_block();
        unbox.blocks[ub0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(u_flat),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(up0)),
                        ty: flat_shape,
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(u_out),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(u_flat)),
                        vtable: "vt.2.flat".into(),
                        on_stack: false,
                        unwrapped: true,
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox.blocks[ub0 as usize].term = Term::If {
            cond: Operand::Const(Const::Bool(true)),
            then: ub_join,
            else_: ub1,
        };
        unbox.blocks[ub1 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(u_over),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(up0)),
                        ty: overlay_shape,
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(u_out),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(u_over)),
                        vtable: "vt.2.overlay".into(),
                        on_stack: false,
                        unwrapped: true,
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox.blocks[ub1 as usize].term = Term::If {
            cond: Operand::Const(Const::Bool(true)),
            then: ub_join,
            else_: ub2,
        };
        unbox.blocks[ub2 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(u_wide),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(up0)),
                        ty: widened_shape,
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(u_out),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(u_wide)),
                        vtable: "vt.2.widened".into(),
                        on_stack: false,
                        unwrapped: true,
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox.blocks[ub2 as usize].term = Term::Goto(ub_join);
        unbox.blocks[ub_join as usize].term = Term::Return(Some(Operand::Copy(Place::Local(u_out))));

        // Caller with `Stmt` `ts_iface_value` -> `Stmt` `ts.unbox.view.10`.
        let mut caller_stmt = Body::new("downcast_stmt".into(), (Ty::Iface(2), Repr::F64));
        let p_self = caller_stmt.new_local(Ty::Iface(1), Repr::F64, None);
        let erased = caller_stmt.new_local(Ty::Unknown, Repr::F64, None);
        let out = caller_stmt.new_local(Ty::Iface(2), Repr::F64, None);
        caller_stmt.params.push(p_self);
        let cb0 = caller_stmt.new_block();
        caller_stmt.blocks[cb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(erased),
                    RValue::Call {
                        func: Callee::Runtime("ts_iface_value"),
                        args: vec![Operand::Copy(Place::Local(p_self))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(out),
                    RValue::Call {
                        func: Callee::Static("ts.unbox.view.10".into()),
                        args: vec![Operand::Copy(Place::Local(erased))],
                    },
                ),
                Span::default(),
            ),
        ]);
        caller_stmt.blocks[cb0 as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(out))));

        // Caller with `Term::Call` `ts_iface_value` -> `Term::Call` `ts.unbox.view.10` sharing an unwind pad.
        let mut caller_term = Body::new("downcast_term".into(), (Ty::Iface(2), Repr::F64));
        let tp_self = caller_term.new_local(Ty::Iface(1), Repr::F64, None);
        let t_erased = caller_term.new_local(Ty::Unknown, Repr::F64, None);
        let t_out = caller_term.new_local(Ty::Iface(2), Repr::F64, None);
        caller_term.params.push(tp_self);
        let tb0 = caller_term.new_block();
        let tb1 = caller_term.new_block();
        let tb_ret = caller_term.new_block();
        let tb_pad = caller_term.new_block();
        caller_term.blocks[tb0 as usize].term = Term::Call {
            func: Callee::Runtime("ts_iface_value"),
            args: vec![Operand::Copy(Place::Local(tp_self))],
            dest: Some(Place::Local(t_erased)),
            ret: tb1,
            unwind: Some(tb_pad),
        };
        caller_term.blocks[tb1 as usize].term = Term::Call {
            func: Callee::Static("ts.unbox.view.10".into()),
            args: vec![Operand::Copy(Place::Local(t_erased))],
            dest: Some(Place::Local(t_out)),
            ret: tb_ret,
            unwind: Some(tb_pad),
        };
        caller_term.blocks[tb_ret as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(t_out))));
        caller_term.blocks[tb_pad as usize].term = Term::Resume;

        let mut analysis = Analysis::default();
        // Mark `flat` (10) as a wider target of `12`, `widened_shape` (13) as a narrow
        // widened shape (`13 -> 14`), AND add a twin pair `(15, 16)` where `16` is NOT
        // in View 2 plus a twin pair `(10, 11)` both unwrapped in View 2.
        // Widened shapes without a boxed witness are sound and fast (`TS_OBJ_PLAIN | lid<<8`),
        // so flat (10), overlay (11), and widened (13) are ALL guarded.
        analysis.widened.insert(12, vec![10].into());
        analysis.widened.insert(13, vec![14].into());
        analysis.layout_twins = (0..=16)
            .map(|i| match i {
                10 | 11 => std::sync::Arc::from([10u32, 11u32].as_slice()),
                15 | 16 => std::sync::Arc::from([15u32, 16u32].as_slice()),
                x => std::sync::Arc::from([x].as_slice()),
            })
            .collect();

        let mut bodies = vec![unbox, caller_stmt, caller_term];
        elide_iface_value(&mut bodies, &analysis, &mut witnesses);

        for (label, b) in [("stmt", &bodies[1]), ("term", &bodies[2])] {
            assert!(crate::verify::verify(b).is_ok(), "{label} failed verify");
            // Entry block must NOT call `ts_iface_value` (sunk into `unlikely` slow block).
            assert!(
                !b.blocks[0].stmts.iter().any(|s| matches!(
                    &s.kind,
                    StmtKind::Assign(_, RValue::Call { func: Callee::Runtime("ts_iface_value"), .. })
                )) && !matches!(
                    &b.blocks[0].term,
                    Term::Call { func: Callee::Runtime("ts_iface_value"), .. }
                ),
                "{label} still called ts_iface_value on fast path"
            );
            // Collect all `DescIs(..., tag: 0)` guards: flat (10, widened target + twin in view 2),
            // overlay (11, twin in view 2), and widened (13, narrow widened without boxed witness).
            let mut guarded_shapes: Vec<u32> = Vec::new();
            for blk in &b.blocks {
                for st in &blk.stmts {
                    if let StmtKind::Assign(
                        _,
                        RValue::DescIs { ask: DescAsk::Exact(Ty::Shape(s)), tag: 0, .. },
                    ) = &st.kind
                    {
                        guarded_shapes.push(*s);
                    }
                }
            }
            assert_eq!(guarded_shapes, vec![10, 11, 13], "{label} guarded shapes mismatch");
            // Hit block has zero-instruction `RValue::Recast { from: 1, to: 2 }`.
            assert!(
                b.blocks.iter().any(|blk| {
                    !blk.unlikely
                        && blk.stmts.iter().any(|s| {
                            matches!(
                                &s.kind,
                                StmtKind::Assign(_, RValue::Recast { from: 1, to: 2, .. })
                            )
                        })
                }),
                "{label} missing fast-path Recast"
            );
            // Slow fallback block is `unlikely` and preserves `ts.unbox.view.10`.
            assert!(
                b.blocks.iter().any(|blk| {
                    blk.unlikely
                        && (blk.stmts.iter().any(|s| {
                            matches!(
                                &s.kind,
                                StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                                    if n == "ts.unbox.view.10"
                            )
                        }) || matches!(
                            &blk.term,
                            Term::Call { func: Callee::Static(n), .. } if n == "ts.unbox.view.10"
                        ))
                }),
                "{label} missing unlikely slow-path unbox"
            );
        }
    }

    #[test]
    fn elide_unbox_fn_calls_looks_through_vt_get_bound_helper() {
        let mut helper = Body::new("ts.unknown.fn_call.1.0".into(), (Ty::Unknown, Repr::F64));
        let h_fn = helper.new_local(Ty::Unknown, Repr::F64, None);
        let h_this = helper.new_local(Ty::Unknown, Repr::F64, None);
        let h_a0 = helper.new_local(Ty::Unknown, Repr::F64, None);
        helper.params.extend([h_fn, h_this, h_a0]);
        let hbb = helper.new_block();
        helper.blocks[hbb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(h_a0))));

        let fn_ty =
            Ty::Fn(std::sync::Arc::new(crate::ty::FnTy::new(vec![Ty::Unknown], Ty::Unknown)));
        let mut unbox_fn = Body::new("ts.unbox.fn.6".into(), (fn_ty.clone(), Repr::F64));
        let up0 = unbox_fn.new_local(Ty::Unknown, Repr::F64, None);
        unbox_fn.params.push(up0);
        let ubb = unbox_fn.new_block();
        unbox_fn.blocks[ubb as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));

        // `vt.get.7(self: ContImpl, argc: i64) -> Ty::Fn`: reads `self.field[0]` and calls `ts.unbox.fn.6`.
        let mut vt_get = Body::new("vt.get.7".into(), (fn_ty.clone(), Repr::F64));
        let vg_self = vt_get.new_local(Ty::Class("ContImpl".into()), Repr::F64, None);
        let vg_argc = vt_get.new_local(Ty::Num, Repr::Int, None);
        let vg_raw = vt_get.new_local(Ty::Unknown, Repr::F64, None);
        let vg_fn = vt_get.new_local(fn_ty.clone(), Repr::F64, None);
        vt_get.params.extend([vg_self, vg_argc]);
        let vg_bb = vt_get.new_block();
        vt_get.blocks[vg_bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(vg_raw),
                    RValue::Load(Place::Field {
                        base: vg_self,
                        index: 0,
                        owner: FieldOwner::Class("ContImpl".into()),
                    }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(vg_fn),
                    RValue::Call {
                        func: Callee::Static("ts.unbox.fn.6".into()),
                        args: vec![Operand::Copy(Place::Local(vg_raw))],
                    },
                ),
                Span::default(),
            ),
        ]);
        vt_get.blocks[vg_bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(vg_fn))));

        let mut witnesses = BTreeMap::new();
        witnesses.insert(
            "vt.1.ContImpl".into(),
            WitnessTable {
                receiver: Ty::Class("ContImpl".into()),
                value: Some("vt.value.cont".into()),
                entries: vec![Some("vt.get.7".into())],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: true,
            },
        );

        let mut caller = Body::new("evaluate_cont".into(), (Ty::Unknown, Repr::F64));
        let w = caller.new_local(Ty::Iface(1), Repr::F64, None);
        let a0 = caller.new_local(Ty::Unknown, Repr::F64, None);
        let f = caller.new_local(fn_ty, Repr::F64, None);
        let res = caller.new_local(Ty::Unknown, Repr::F64, None);
        caller.params.extend([w, a0]);
        let cbb = caller.new_block();
        caller.blocks[cbb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(f),
                    RValue::Call {
                        func: Callee::Bound {
                            witness: Operand::Copy(Place::Local(w)),
                            view: 1,
                            slot: 0,
                        },
                        args: vec![Operand::Const(Const::Int(0))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(res),
                    RValue::Call {
                        func: Callee::Closure(Operand::Copy(Place::Local(f))),
                        args: vec![Operand::Copy(Place::Local(a0)), Operand::Const(Const::Int(1))],
                    },
                ),
                Span::default(),
            ),
        ]);
        caller.blocks[cbb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(res))));

        let mut bodies = vec![helper, unbox_fn, vt_get, caller];
        elide_unbox_fn_calls(&mut bodies, &Analysis::default(), &witnesses);

        let raw_getter = bodies
            .iter()
            .find(|b| b.name == "vt.get.7.raw")
            .expect("expected synthesized vt.get.7.raw");
        assert_eq!(raw_getter.ret, (Ty::Unknown, Repr::F64));
        assert!(!raw_getter.blocks.iter().any(|b| b.stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                if n == "ts.unbox.fn.6"
        ))));

        let out = bodies.iter().find(|b| b.name == "evaluate_cont").unwrap();
        assert_eq!(out.blocks[0].stmts.len(), 2);
        assert!(matches!(
            &out.blocks[0].stmts[0].kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), args })
                if n == "vt.get.7.raw" && args.len() == 2
        ));
        assert!(matches!(
            &out.blocks[0].stmts[1].kind,
            StmtKind::Assign(Place::Local(dst), RValue::Call { func: Callee::Static(n), args })
                if *dst == res && n == "ts.unknown.fn_call.1.0" && args.len() == 3
        ));
        for b in &bodies {
            assert!(crate::verify::verify(b).is_ok(), "verify failed on {}", b.name);
        }
    }

    #[test]
    fn elide_unbox_fn_calls_looks_through_unknown_sum_fn_arm() {
        use crate::ty::SumSlot;

        let fn_ty =
            Ty::Fn(std::sync::Arc::new(crate::ty::FnTy::new(vec![Ty::Unknown], Ty::Unknown)));
        let other_ty = Ty::Class("Other".into());
        let mut analysis = Analysis::default();
        analysis.sums.push(crate::infer::SumInfo {
            members: vec![fn_ty.clone(), other_ty.clone()],
        });
        let sum_ty = Ty::Sum(0);
        let (SumSlot::Ptr, fn_tag) = analysis.slot_of(&sum_ty, &fn_ty).expect("fn sum slot")
        else {
            panic!("expected Ptr slot for fn");
        };
        let (SumSlot::Ptr, other_tag) = analysis.slot_of(&sum_ty, &other_ty).expect("other slot")
        else {
            panic!("expected Ptr slot for other");
        };

        let mut helper = Body::new("ts.unknown.fn_call.1.0".into(), (Ty::Unknown, Repr::F64));
        let h_fn = helper.new_local(Ty::Unknown, Repr::F64, None);
        let h_this = helper.new_local(Ty::Unknown, Repr::F64, None);
        let h_a0 = helper.new_local(Ty::Unknown, Repr::F64, None);
        helper.params.extend([h_fn, h_this, h_a0]);
        let hbb = helper.new_block();
        helper.blocks[hbb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(h_a0))));

        let mut unbox_fn = Body::new("ts.unbox.fn.14".into(), (fn_ty.clone(), Repr::F64));
        let up0 = unbox_fn.new_local(Ty::Unknown, Repr::F64, None);
        unbox_fn.params.push(up0);
        let ubb = unbox_fn.new_block();
        unbox_fn.blocks[ubb as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));

        let mut sum_helper = Body::new("ts.unknown.sum.448.0.0.0".into(), (sum_ty.clone(), Repr::F64));
        let su = sum_helper.new_local(Ty::Unknown, Repr::F64, None);
        let sout = sum_helper.new_local(sum_ty.clone(), Repr::F64, None);
        let stag = sum_helper.new_local(Ty::Num, Repr::Int, None);
        let scond = sum_helper.new_local(Ty::Bool, Repr::Int, None);
        let sf = sum_helper.new_local(fn_ty.clone(), Repr::F64, None);
        let so = sum_helper.new_local(other_ty.clone(), Repr::F64, None);
        sum_helper.params.push(su);
        let sb0 = sum_helper.new_block();
        let sb_fn = sum_helper.new_block();
        let sb_other = sum_helper.new_block();
        let sb_join = sum_helper.new_block();
        sum_helper.blocks[sb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(Place::Local(sout), RValue::Use(Operand::Const(Const::Undef))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(stag),
                    RValue::SumTag(Operand::Copy(Place::Local(su))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(scond),
                    RValue::Binary(
                        BinOp::Eq,
                        Operand::Copy(Place::Local(stag)),
                        Operand::Const(Const::Int(6)),
                    ),
                ),
                Span::default(),
            ),
        ]);
        sum_helper.blocks[sb0 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(scond)), then: sb_fn, else_: sb_other };
        sum_helper.blocks[sb_fn as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(sf),
                    RValue::Call {
                        func: Callee::Static("ts.unbox.fn.14".into()),
                        args: vec![Operand::Copy(Place::Local(su))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(sout),
                    RValue::SumNew {
                        tag: fn_tag,
                        slot: SumSlot::Ptr,
                        value: Operand::Copy(Place::Local(sf)),
                        desc: None,
                        on_stack: false,
                    },
                ),
                Span::default(),
            ),
        ]);
        sum_helper.blocks[sb_fn as usize].term = Term::Goto(sb_join);
        sum_helper.blocks[sb_other as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(so),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(su)),
                        ty: other_ty.clone(),
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(sout),
                    RValue::SumNew {
                        tag: other_tag,
                        slot: SumSlot::Ptr,
                        value: Operand::Copy(Place::Local(so)),
                        desc: None,
                        on_stack: false,
                    },
                ),
                Span::default(),
            ),
        ]);
        sum_helper.blocks[sb_other as usize].term = Term::Goto(sb_join);
        sum_helper.blocks[sb_join as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(sout))));

        let mut caller = Body::new("caller_sum_fn".into(), (Ty::Unknown, Repr::F64));
        let cu = caller.new_local(Ty::Unknown, Repr::F64, None);
        let ca0 = caller.new_local(Ty::Unknown, Repr::F64, None);
        let cs = caller.new_local(sum_ty, Repr::F64, None);
        let ctag = caller.new_local(Ty::Num, Repr::Int, None);
        let ccond = caller.new_local(Ty::Bool, Repr::Int, None);
        let cf = caller.new_local(fn_ty.clone(), Repr::F64, None);
        let cres = caller.new_local(Ty::Unknown, Repr::F64, None);
        let cother = caller.new_local(other_ty.clone(), Repr::F64, None);
        caller.params.extend([cu, ca0]);
        let cb0 = caller.new_block();
        let cb_fn = caller.new_block();
        let cb_after = caller.new_block();
        let cb_other = caller.new_block();
        caller.blocks[cb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cs),
                    RValue::Call {
                        func: Callee::Static("ts.unknown.sum.448.0.0.0".into()),
                        args: vec![Operand::Copy(Place::Local(cu))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ctag),
                    RValue::SumTag(Operand::Copy(Place::Local(cs))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ccond),
                    RValue::Binary(
                        BinOp::Eq,
                        Operand::Copy(Place::Local(ctag)),
                        Operand::Const(Const::Int(i64::from(fn_tag))),
                    ),
                ),
                Span::default(),
            ),
        ]);
        caller.blocks[cb0 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(ccond)), then: cb_fn, else_: cb_other };
        caller.blocks[cb_fn as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(cf),
                RValue::SumGet {
                    value: Operand::Copy(Place::Local(cs)),
                    ty: fn_ty,
                    slot: SumSlot::Ptr,
                },
            ),
            Span::default(),
        ));
        caller.blocks[cb_fn as usize].term = Term::Call {
            func: Callee::Closure(Operand::Copy(Place::Local(cf))),
            args: vec![Operand::Copy(Place::Local(ca0)), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(cres)),
            ret: cb_after,
            unwind: None,
        };
        caller.blocks[cb_after as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(cres))));
        caller.blocks[cb_other as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(cother),
                RValue::SumGet {
                    value: Operand::Copy(Place::Local(cs)),
                    ty: other_ty,
                    slot: SumSlot::Ptr,
                },
            ),
            Span::default(),
        ));
        caller.blocks[cb_other as usize].term =
            Term::Return(Some(Operand::Const(Const::Undef)));

        let mut bodies = vec![helper, unbox_fn, sum_helper, caller];
        elide_unbox_fn_calls(&mut bodies, &analysis, &BTreeMap::new());

        let expected_nofn = format!("ts.unknown.sum.448.0.0.0.nofn.{fn_tag}");
        let nofn_body = bodies
            .iter()
            .find(|b| b.name == expected_nofn)
            .expect("expected synthesized .nofn helper");
        assert!(!nofn_body.blocks.iter().any(|b| b.stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                if n == "ts.unbox.fn.14"
        ))));
        assert!(nofn_body.blocks[sb_fn as usize].stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(
                _,
                RValue::SumNew { tag, slot: SumSlot::Ptr, value: Operand::Const(Const::Undef), .. }
            ) if *tag == fn_tag
        )));

        let caller_out = bodies.iter().find(|b| b.name == "caller_sum_fn").unwrap();
        assert!(caller_out.blocks[cb0 as usize].stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                if n == &expected_nofn
        )));
        assert!(matches!(
            &caller_out.blocks[cb_fn as usize].term,
            Term::Call { func: Callee::Static(n), args, .. }
                if n == "ts.unknown.fn_call.1.0"
                    && matches!(
                        args.as_slice(),
                        [
                            Operand::Copy(Place::Local(u_arg)),
                            Operand::Const(Const::Undef),
                            Operand::Copy(Place::Local(a0_arg)),
                        ] if *u_arg == cu && *a0_arg == ca0
                    )
        ));
        for b in &bodies {
            assert!(crate::verify::verify(b).is_ok(), "verify failed on {}", b.name);
        }
    }

    #[test]
    fn guard_cross_view_rejects_unmatched_twin_and_boxed_shape_witness() {
        use crate::ty::{SumSlot, Ty};

        let ok_widened = Ty::Shape(20);
        let bad_twin = Ty::Shape(21);
        let bad_boxed = Ty::Shape(22);
        let proto = Ty::Shape(23);

        let mut witnesses = BTreeMap::new();
        for (sym, recv, unwrapped) in [
            ("vt.1.ok", ok_widened.clone(), true),
            ("vt.1.twin", bad_twin.clone(), true),
            ("vt.1.boxed", bad_boxed.clone(), false),
            ("vt.1.proto", proto, true),
        ] {
            witnesses.insert(
                sym.into(),
                WitnessTable {
                    receiver: recv,
                    value: Some("vt.value.s".into()),
                    entries: vec![Some("vt.m.0".into())],
                    properties: Vec::new(),
                    view: Some(1),
                    unwrapped,
                },
            );
        }
        for (sym, recv) in [
            ("vt.2.ok", ok_widened.clone()),
            ("vt.2.twin", bad_twin.clone()),
            ("vt.2.boxed", bad_boxed.clone()),
        ] {
            witnesses.insert(
                sym.into(),
                WitnessTable {
                    receiver: recv,
                    value: Some("vt.value.s".into()),
                    entries: vec![Some("vt.m.0".into())],
                    properties: Vec::new(),
                    view: Some(2),
                    unwrapped: true,
                },
            );
        }

        let mut unbox = Body::new("ts.unbox.view.21".into(), (Ty::Iface(2), Repr::F64));
        let up0 = unbox.new_local(Ty::Unknown, Repr::F64, None);
        let l_ok = unbox.new_local(ok_widened.clone(), Repr::F64, None);
        let l_tw = unbox.new_local(bad_twin.clone(), Repr::F64, None);
        let l_bx = unbox.new_local(bad_boxed.clone(), Repr::F64, None);
        let u_out = unbox.new_local(Ty::Iface(2), Repr::F64, None);
        unbox.params.push(up0);
        let b0 = unbox.new_block();
        let b1 = unbox.new_block();
        let b2 = unbox.new_block();
        let bj = unbox.new_block();
        unbox.blocks[b0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(l_ok),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(up0)),
                        ty: ok_widened,
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(u_out),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(l_ok)),
                        vtable: "vt.2.ok".into(),
                        on_stack: false,
                        unwrapped: true,
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox.blocks[b0 as usize].term =
            Term::If { cond: Operand::Const(Const::Bool(true)), then: bj, else_: b1 };
        unbox.blocks[b1 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(l_tw),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(up0)),
                        ty: bad_twin,
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(u_out),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(l_tw)),
                        vtable: "vt.2.twin".into(),
                        on_stack: false,
                        unwrapped: true,
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox.blocks[b1 as usize].term =
            Term::If { cond: Operand::Const(Const::Bool(true)), then: bj, else_: b2 };
        unbox.blocks[b2 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(l_bx),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(up0)),
                        ty: bad_boxed,
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(u_out),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(l_bx)),
                        vtable: "vt.2.boxed".into(),
                        on_stack: false,
                        unwrapped: true,
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox.blocks[b2 as usize].term = Term::Goto(bj);
        unbox.blocks[bj as usize].term = Term::Return(Some(Operand::Copy(Place::Local(u_out))));

        let mut caller = Body::new("downcast_soundness".into(), (Ty::Iface(2), Repr::F64));
        let p_self = caller.new_local(Ty::Iface(1), Repr::F64, None);
        let erased = caller.new_local(Ty::Unknown, Repr::F64, None);
        let out = caller.new_local(Ty::Iface(2), Repr::F64, None);
        caller.params.push(p_self);
        let cbb = caller.new_block();
        caller.blocks[cbb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(erased),
                    RValue::Call {
                        func: Callee::Runtime("ts_iface_value"),
                        args: vec![Operand::Copy(Place::Local(p_self))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(out),
                    RValue::Call {
                        func: Callee::Static("ts.unbox.view.21".into()),
                        args: vec![Operand::Copy(Place::Local(erased))],
                    },
                ),
                Span::default(),
            ),
        ]);
        caller.blocks[cbb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out))));

        let mut analysis = Analysis::default();
        // Shape 20 is a widened target (`19 -> 20`): sound.
        analysis.widened.insert(19, vec![20].into());
        // Shape 21 has twin 24 which is NOT in View 2: MUST be rejected.
        // Shape 22 has a boxed `!unwrapped` witness (`vt.1.boxed`): MUST be rejected.
        analysis.layout_twins = (0..=24)
            .map(|i| match i {
                21 | 24 => std::sync::Arc::from([21u32, 24u32].as_slice()),
                x => std::sync::Arc::from([x].as_slice()),
            })
            .collect();

        let mut bodies = vec![unbox, caller];
        elide_iface_value(&mut bodies, &analysis, &mut witnesses);

        let res = &bodies[1];
        assert!(crate::verify::verify(res).is_ok());
        let mut guarded_shapes: Vec<u32> = Vec::new();
        for blk in &res.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(
                    _,
                    RValue::DescIs { ask: DescAsk::Exact(Ty::Shape(s)), tag: 0, .. },
                ) = &st.kind
                {
                    guarded_shapes.push(*s);
                }
            }
        }
        assert_eq!(guarded_shapes, vec![20]);
    }

    #[test]
    fn fuse_unbox_fn_calls_eliminates_two_hop_erased_and_direct_adapter_allocations() {
        use crate::ty::{FnTy, FunctionKind, SumSlot, Ty};

        let target_sig = FnTy::new(vec![Ty::Iface(5)], Ty::Iface(7));
        let target_fn_ty = Ty::Fn(std::sync::Arc::new(target_sig));
        let erased_sig = FnTy::new(vec![Ty::Unknown], Ty::Unknown);
        let erased_fn_ty = Ty::Fn(std::sync::Arc::new(erased_sig));
        let inner_sig = FnTy::new(vec![Ty::Num], Ty::Num);
        let inner_fn_ty = Ty::Fn(std::sync::Arc::new(inner_sig));

        // Inner adapter `ts.fnadapt.inner(env: Env(10), a0: unknown, argc: i64) -> unknown`.
        let mut adapt_inner = Body::new("ts.fnadapt.inner".into(), (Ty::Unknown, Repr::F64));
        adapt_inner.env_shape = Some(10);
        let ai_env = adapt_inner.new_local(Ty::Undef, Repr::F64, None);
        let ai_a0 = adapt_inner.new_local(Ty::Unknown, Repr::F64, None);
        let ai_argc = adapt_inner.new_local(Ty::Num, Repr::Int, None);
        let ai_callee = adapt_inner.new_local(inner_fn_ty.clone(), Repr::F64, None);
        let ai_res = adapt_inner.new_local(Ty::Num, Repr::F64, None);
        let ai_out = adapt_inner.new_local(Ty::Unknown, Repr::F64, None);
        adapt_inner.params.extend([ai_env, ai_a0, ai_argc]);
        adapt_inner.argc = Some(ai_argc);
        let ai_bb = adapt_inner.new_block();
        adapt_inner.blocks[ai_bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ai_callee),
                    RValue::Load(Place::Field {
                        base: ai_env,
                        index: 0,
                        owner: FieldOwner::Env(10),
                    }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ai_res),
                    RValue::Call {
                        func: Callee::Closure(Operand::Copy(Place::Local(ai_callee))),
                        args: vec![
                            Operand::Const(Const::F64(1.0_f64.to_bits())),
                            Operand::Copy(Place::Local(ai_argc)),
                        ],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ai_out),
                    RValue::Use(Operand::Copy(Place::Local(ai_a0))),
                ),
                Span::default(),
            ),
        ]);
        adapt_inner.blocks[ai_bb as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(ai_out))));

        // Outer adapter `ts.fnadapt.outer(env: Env(11), a0: Iface(5), argc: i64) -> Iface(7)`.
        let mut adapt_outer = Body::new("ts.fnadapt.outer".into(), (Ty::Iface(7), Repr::F64));
        adapt_outer.env_shape = Some(11);
        let ao_env = adapt_outer.new_local(Ty::Undef, Repr::F64, None);
        let ao_a0 = adapt_outer.new_local(Ty::Iface(5), Repr::F64, None);
        let ao_argc = adapt_outer.new_local(Ty::Num, Repr::Int, None);
        let ao_callee = adapt_outer.new_local(erased_fn_ty.clone(), Repr::F64, None);
        let ao_u0 = adapt_outer.new_local(Ty::Unknown, Repr::F64, None);
        let ao_ures = adapt_outer.new_local(Ty::Unknown, Repr::F64, None);
        let ao_out = adapt_outer.new_local(Ty::Iface(7), Repr::F64, None);
        adapt_outer.params.extend([ao_env, ao_a0, ao_argc]);
        adapt_outer.argc = Some(ao_argc);
        let ao_bb = adapt_outer.new_block();
        adapt_outer.blocks[ao_bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ao_callee),
                    RValue::Load(Place::Field {
                        base: ao_env,
                        index: 0,
                        owner: FieldOwner::Env(11),
                    }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ao_u0),
                    RValue::Call {
                        func: Callee::Runtime("ts_iface_value"),
                        args: vec![Operand::Copy(Place::Local(ao_a0))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ao_ures),
                    RValue::Call {
                        func: Callee::Closure(Operand::Copy(Place::Local(ao_callee))),
                        args: vec![
                            Operand::Copy(Place::Local(ao_u0)),
                            Operand::Copy(Place::Local(ao_argc)),
                        ],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ao_out),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(ao_ures)),
                        ty: Ty::Iface(7),
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
        ]);
        adapt_outer.blocks[ao_bb as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(ao_out))));

        // Direct 1-hop adapter `ts.fnadapt.direct1(env: Env(12), a0: Iface(5), argc: i64) -> Iface(7)`.
        let mut adapt_direct = Body::new("ts.fnadapt.direct1".into(), (Ty::Iface(7), Repr::F64));
        adapt_direct.env_shape = Some(12);
        let ad_env = adapt_direct.new_local(Ty::Undef, Repr::F64, None);
        let ad_a0 = adapt_direct.new_local(Ty::Iface(5), Repr::F64, None);
        let ad_argc = adapt_direct.new_local(Ty::Num, Repr::Int, None);
        let ad_callee = adapt_direct.new_local(target_fn_ty.clone(), Repr::F64, None);
        let ad_out = adapt_direct.new_local(Ty::Iface(7), Repr::F64, None);
        adapt_direct.params.extend([ad_env, ad_a0, ad_argc]);
        adapt_direct.argc = Some(ad_argc);
        let ad_bb = adapt_direct.new_block();
        adapt_direct.blocks[ad_bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ad_callee),
                    RValue::Load(Place::Field {
                        base: ad_env,
                        index: 0,
                        owner: FieldOwner::Env(12),
                    }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ad_out),
                    RValue::Call {
                        func: Callee::Closure(Operand::Copy(Place::Local(ad_callee))),
                        args: vec![
                            Operand::Copy(Place::Local(ad_a0)),
                            Operand::Copy(Place::Local(ad_argc)),
                        ],
                    },
                ),
                Span::default(),
            ),
        ]);
        adapt_direct.blocks[ad_bb as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(ad_out))));

        // `ts.fn.to_erased.1(u: unknown) -> erased_fn_ty`: identity arm + `ts.fnadapt.inner` arm.
        let mut to_erased = Body::new("ts.fn.to_erased.1".into(), (erased_fn_ty.clone(), Repr::F64));
        let te_u = to_erased.new_local(Ty::Unknown, Repr::F64, None);
        let te_raw_id = to_erased.new_local(erased_fn_ty.clone(), Repr::F64, None);
        let te_raw_ad = to_erased.new_local(inner_fn_ty.clone(), Repr::F64, None);
        let te_out = to_erased.new_local(erased_fn_ty.clone(), Repr::F64, None);
        to_erased.params.push(te_u);
        let te_b0 = to_erased.new_block();
        let te_bid = to_erased.new_block();
        let te_bad = to_erased.new_block();
        let te_bj = to_erased.new_block();
        to_erased.blocks[te_b0 as usize].term =
            Term::If { cond: Operand::Const(Const::Bool(true)), then: te_bid, else_: te_bad };
        to_erased.blocks[te_bid as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(te_raw_id),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(te_u)),
                        ty: erased_fn_ty.clone(),
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(te_out),
                    RValue::Use(Operand::Copy(Place::Local(te_raw_id))),
                ),
                Span::default(),
            ),
        ]);
        to_erased.blocks[te_bid as usize].term = Term::Goto(te_bj);
        to_erased.blocks[te_bad as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(te_raw_ad),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(te_u)),
                        ty: inner_fn_ty,
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(te_out),
                    RValue::Closure {
                        func: "ts.fnadapt.inner".into(),
                        env: vec![Operand::Copy(Place::Local(te_raw_ad))],
                        env_shape: 10,
                        kind: ClosureKind::Adapter,
                        function_kind: FunctionKind::Arrow,
                    },
                ),
                Span::default(),
            ),
        ]);
        to_erased.blocks[te_bad as usize].term = Term::Goto(te_bj);
        to_erased.blocks[te_bj as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(te_out))));

        // `ts.unbox.fn.14(u: unknown) -> target_fn_ty` with:
        //  - direct hit arm,
        //  - 1-hop `ts.fnadapt.direct1` arm,
        //  - 2-hop `ts.fn.to_erased.1` + `ts.fnadapt.outer` arm.
        let mut unbox_fn = Body::new("ts.unbox.fn.14".into(), (target_fn_ty.clone(), Repr::F64));
        let uf_u = unbox_fn.new_local(Ty::Unknown, Repr::F64, None);
        let uf_raw = unbox_fn.new_local(target_fn_ty.clone(), Repr::F64, None);
        let uf_raw_d1 = unbox_fn.new_local(target_fn_ty.clone(), Repr::F64, None);
        let uf_erased = unbox_fn.new_local(erased_fn_ty, Repr::F64, None);
        let uf_out = unbox_fn.new_local(target_fn_ty.clone(), Repr::F64, None);
        unbox_fn.params.push(uf_u);
        let uf_b0 = unbox_fn.new_block();
        let uf_bdir = unbox_fn.new_block();
        let uf_bd1 = unbox_fn.new_block();
        let uf_b2hop = unbox_fn.new_block();
        let uf_bj = unbox_fn.new_block();
        unbox_fn.blocks[uf_b0 as usize].term = Term::Switch {
            scrutinee: Operand::Const(Const::Int(0)),
            arms: vec![(Const::Int(1), uf_bdir), (Const::Int(2), uf_bd1)],
            default: uf_b2hop,
        };
        unbox_fn.blocks[uf_bdir as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(uf_raw),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(uf_u)),
                        ty: target_fn_ty.clone(),
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(uf_out),
                    RValue::Use(Operand::Copy(Place::Local(uf_raw))),
                ),
                Span::default(),
            ),
        ]);
        unbox_fn.blocks[uf_bdir as usize].term = Term::Goto(uf_bj);
        unbox_fn.blocks[uf_bd1 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(uf_raw_d1),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(uf_u)),
                        ty: target_fn_ty.clone(),
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(uf_out),
                    RValue::Closure {
                        func: "ts.fnadapt.direct1".into(),
                        env: vec![Operand::Copy(Place::Local(uf_raw_d1))],
                        env_shape: 12,
                        kind: ClosureKind::Adapter,
                        function_kind: FunctionKind::Arrow,
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox_fn.blocks[uf_bd1 as usize].term = Term::Goto(uf_bj);
        unbox_fn.blocks[uf_b2hop as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(uf_erased),
                    RValue::Call {
                        func: Callee::Static("ts.fn.to_erased.1".into()),
                        args: vec![Operand::Copy(Place::Local(uf_u))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(uf_out),
                    RValue::Closure {
                        func: "ts.fnadapt.outer".into(),
                        env: vec![Operand::Copy(Place::Local(uf_erased))],
                        env_shape: 11,
                        kind: ClosureKind::Adapter,
                        function_kind: FunctionKind::Arrow,
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox_fn.blocks[uf_b2hop as usize].term = Term::Goto(uf_bj);
        unbox_fn.blocks[uf_bj as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(uf_out))));

        // Caller 1 (Term::Call with shared unwind pad): single-use -> MUST fuse!
        let mut caller_fuse = Body::new("caller_fuse_term".into(), (Ty::Iface(7), Repr::F64));
        let cf_u = caller_fuse.new_local(Ty::Unknown, Repr::F64, None);
        let cf_a0 = caller_fuse.new_local(Ty::Iface(5), Repr::F64, None);
        let cf_f = caller_fuse.new_local(target_fn_ty.clone(), Repr::F64, None);
        let cf_res = caller_fuse.new_local(Ty::Iface(7), Repr::F64, None);
        caller_fuse.params.extend([cf_u, cf_a0]);
        let cb0 = caller_fuse.new_block();
        let cb1 = caller_fuse.new_block();
        let cb_ret = caller_fuse.new_block();
        let cb_pad = caller_fuse.new_block();
        caller_fuse.blocks[cb0 as usize].term = Term::Call {
            func: Callee::Static("ts.unbox.fn.14".into()),
            args: vec![Operand::Copy(Place::Local(cf_u))],
            dest: Some(Place::Local(cf_f)),
            ret: cb1,
            unwind: Some(cb_pad),
        };
        caller_fuse.blocks[cb1 as usize].term = Term::Call {
            func: Callee::Closure(Operand::Copy(Place::Local(cf_f))),
            args: vec![Operand::Copy(Place::Local(cf_a0)), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(cf_res)),
            ret: cb_ret,
            unwind: Some(cb_pad),
        };
        caller_fuse.blocks[cb_ret as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(cf_res))));
        caller_fuse.blocks[cb_pad as usize].term = Term::Resume;

        // Caller 2 (negative case): calls `f` twice -> MUST NOT fuse!
        let mut caller_multi = Body::new("caller_multi_use".into(), (Ty::Iface(7), Repr::F64));
        let cm_u = caller_multi.new_local(Ty::Unknown, Repr::F64, None);
        let cm_a0 = caller_multi.new_local(Ty::Iface(5), Repr::F64, None);
        let cm_f = caller_multi.new_local(target_fn_ty, Repr::F64, None);
        let cm_r1 = caller_multi.new_local(Ty::Iface(7), Repr::F64, None);
        let cm_r2 = caller_multi.new_local(Ty::Iface(7), Repr::F64, None);
        caller_multi.params.extend([cm_u, cm_a0]);
        let mb0 = caller_multi.new_block();
        caller_multi.blocks[mb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cm_f),
                    RValue::Call {
                        func: Callee::Static("ts.unbox.fn.14".into()),
                        args: vec![Operand::Copy(Place::Local(cm_u))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cm_r1),
                    RValue::Call {
                        func: Callee::Closure(Operand::Copy(Place::Local(cm_f))),
                        args: vec![
                            Operand::Copy(Place::Local(cm_a0)),
                            Operand::Const(Const::Int(1)),
                        ],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cm_r2),
                    RValue::Call {
                        func: Callee::Closure(Operand::Copy(Place::Local(cm_f))),
                        args: vec![
                            Operand::Copy(Place::Local(cm_a0)),
                            Operand::Const(Const::Int(1)),
                        ],
                    },
                ),
                Span::default(),
            ),
        ]);
        caller_multi.blocks[mb0 as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(cm_r2))));

        let mut bodies = vec![
            adapt_inner,
            adapt_outer,
            adapt_direct,
            to_erased,
            unbox_fn,
            caller_fuse,
            caller_multi,
        ];
        fuse_unbox_fn_calls(&mut bodies);

        // Verify ALL bodies (original + synthesized) pass MIR verification.
        for b in &bodies {
            assert!(crate::verify::verify(b).is_ok(), "verify failed on {}", b.name);
        }

        // Caller 1 was rewritten to `ts.unbox.fn.14.call.*` and neutralized `ts.unbox.fn.14`.
        let c1 = bodies.iter().find(|b| b.name == "caller_fuse_term").unwrap();
        assert!(matches!(c1.blocks[cb0 as usize].term, Term::Goto(next) if next == cb1));
        let call_name = match &c1.blocks[cb1 as usize].term {
            Term::Call { func: Callee::Static(n), args, unwind, .. } => {
                assert_eq!(args.len(), 3);
                assert_eq!(*unwind, Some(cb_pad));
                n.clone()
            }
            other => panic!("expected fused Term::Call, got {other:?}"),
        };
        assert!(call_name.starts_with("ts.unbox.fn.14.call."));

        // Caller 2 (multi-use) was NOT fused.
        let c2 = bodies.iter().find(|b| b.name == "caller_multi_use").unwrap();
        assert!(c2.blocks[0].stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                if n == "ts.unbox.fn.14"
        )));

        // Synthesized `ts.unbox.fn.14.call.*` has ZERO `RValue::Closure` and ZERO calls to `ts.fn.to_erased.1`.
        let uf_call = bodies.iter().find(|b| b.name == call_name).expect("missing .call body");
        assert!(!uf_call.blocks.iter().any(|blk| blk.stmts.iter().any(|s| {
            matches!(&s.kind, StmtKind::Assign(_, RValue::Closure { .. }))
                || matches!(
                    &s.kind,
                    StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                        if n == "ts.fn.to_erased.1"
                )
        })));
        // Direct 1-hop arm calls `ts.fnadapt.direct1.direct`.
        assert!(uf_call.blocks.iter().any(|blk| blk.stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                if n == "ts.fnadapt.direct1.direct"
        ))));
        // Two-hop arm calls `ts.fnadapt.outer.erased.*`.
        let outer_erased_name = uf_call
            .blocks
            .iter()
            .flat_map(|blk| blk.stmts.iter())
            .find_map(|s| match &s.kind {
                StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                    if n.starts_with("ts.fnadapt.outer.erased.") =>
                {
                    Some(n.clone())
                }
                _ => None,
            })
            .expect("expected ts.fnadapt.outer.erased.* call");

        // Synthesized `ts.fnadapt.outer.erased.*` has `env_shape == None`, `argc == None`,
        // zero `Env` loads, and calls `ts.fn.to_erased.1.call.*`.
        let outer_erased =
            bodies.iter().find(|b| b.name == outer_erased_name).expect("missing outer.erased");
        assert!(outer_erased.env_shape.is_none());
        assert!(outer_erased.argc.is_none());
        assert_eq!(outer_erased.locals[0].ty, Ty::Unknown);
        let erased_call_name = outer_erased
            .blocks
            .iter()
            .flat_map(|blk| blk.stmts.iter())
            .find_map(|s| match &s.kind {
                StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                    if n.starts_with("ts.fn.to_erased.1.call.") =>
                {
                    Some(n.clone())
                }
                _ => None,
            })
            .expect("expected ts.fn.to_erased.1.call.* call");

        // Synthesized `ts.fn.to_erased.1.call.*` has ZERO `RValue::Closure` and calls `ts.fnadapt.inner.direct`.
        let te_call =
            bodies.iter().find(|b| b.name == erased_call_name).expect("missing to_erased.call");
        assert!(!te_call.blocks.iter().any(|blk| blk.stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Closure { .. })
        ))));
        assert!(te_call.blocks.iter().any(|blk| blk.stmts.iter().any(|s| matches!(
            &s.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                if n == "ts.fnadapt.inner.direct"
        ))));

        // Both `.direct` helpers exist with `env_shape == None`, `argc == None`, and zero `Env` loads.
        for direct_name in ["ts.fnadapt.direct1.direct", "ts.fnadapt.inner.direct"] {
            let db = bodies.iter().find(|b| b.name == direct_name).expect("missing .direct");
            assert!(db.env_shape.is_none());
            assert!(db.argc.is_none());
            assert!(!db.blocks.iter().any(|blk| blk.stmts.iter().any(|s| matches!(
                &s.kind,
                StmtKind::Assign(_, RValue::Load(Place::Field { owner: FieldOwner::Env(_), .. }))
            ))));
        }
    }

    #[test]
    fn unfold_trivial_convert_trampoline_enables_cross_view_unbox_guard() {
        use crate::ty::SumSlot;

        let shape_ty = Ty::Shape(20);
        let mut witnesses = BTreeMap::new();
        witnesses.insert(
            "vt.1.ok".into(),
            WitnessTable {
                receiver: shape_ty.clone(),
                value: Some("vt.value.s".into()),
                entries: vec![Some("vt.m.0".into())],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: true,
            },
        );
        witnesses.insert(
            "vt.1.other".into(),
            WitnessTable {
                receiver: Ty::Shape(23),
                value: Some("vt.value.s".into()),
                entries: vec![Some("vt.m.0".into())],
                properties: Vec::new(),
                view: Some(1),
                unwrapped: true,
            },
        );
        witnesses.insert(
            "vt.2.ok".into(),
            WitnessTable {
                receiver: shape_ty.clone(),
                value: Some("vt.value.s".into()),
                entries: vec![Some("vt.m.0".into())],
                properties: Vec::new(),
                view: Some(2),
                unwrapped: true,
            },
        );

        // `ts.unbox.view.10(u: unknown) -> Iface(2)` with one unwrapped concrete arm `Shape(20)`.
        let mut unbox = Body::new("ts.unbox.view.10".into(), (Ty::Iface(2), Repr::F64));
        let up0 = unbox.new_local(Ty::Unknown, Repr::F64, None);
        let l_ok = unbox.new_local(shape_ty.clone(), Repr::F64, None);
        let u_out = unbox.new_local(Ty::Iface(2), Repr::F64, None);
        unbox.params.push(up0);
        let ub0 = unbox.new_block();
        unbox.blocks[ub0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(l_ok),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(up0)),
                        ty: shape_ty,
                        slot: SumSlot::Desc,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(u_out),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(l_ok)),
                        vtable: "vt.2.ok".into(),
                        on_stack: false,
                        unwrapped: true,
                    },
                ),
                Span::default(),
            ),
        ]);
        unbox.blocks[ub0 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(u_out))));

        // Trivial `body.small = true` trampoline `ts.convert.270(u) -> ts.unbox.view.10(u)` via `Term::Call` + `Resume` pad.
        let mut conv = Body::new("ts.convert.270".into(), (Ty::Iface(2), Repr::F64));
        conv.small = true;
        let cp0 = conv.new_local(Ty::Unknown, Repr::F64, None);
        let c_tmp = conv.new_local(Ty::Iface(2), Repr::F64, None);
        conv.params.push(cp0);
        let cb0 = conv.new_block();
        let cb1 = conv.new_block();
        let cpad = conv.new_block();
        conv.blocks[cb0 as usize].term = Term::Call {
            func: Callee::Static("ts.unbox.view.10".into()),
            args: vec![Operand::Copy(Place::Local(cp0))],
            dest: Some(Place::Local(c_tmp)),
            ret: cb1,
            unwind: Some(cpad),
        };
        conv.blocks[cb1 as usize].term = Term::Return(Some(Operand::Move(Place::Local(c_tmp))));
        conv.blocks[cpad as usize].term = Term::Resume;

        // Caller doing `u = ts_iface_value(p0); out = ts.convert.270(u); return out`.
        let mut caller = Body::new("flatmap_caller".into(), (Ty::Iface(2), Repr::F64));
        let p0 = caller.new_local(Ty::Iface(1), Repr::F64, None);
        let erased = caller.new_local(Ty::Unknown, Repr::F64, None);
        let out = caller.new_local(Ty::Iface(2), Repr::F64, None);
        caller.params.push(p0);
        let mb0 = caller.new_block();
        caller.blocks[mb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(erased),
                    RValue::Call {
                        func: Callee::Runtime("ts_iface_value"),
                        args: vec![Operand::Copy(Place::Local(p0))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(out),
                    RValue::Call {
                        func: Callee::Static("ts.convert.270".into()),
                        args: vec![Operand::Copy(Place::Local(erased))],
                    },
                ),
                Span::default(),
            ),
        ]);
        caller.blocks[mb0 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out))));

        let analysis = Analysis::default();
        let mut bodies = vec![unbox, conv, caller];
        unfold_trivial_convert_trampolines(&mut bodies);
        elide_iface_value(&mut bodies, &analysis, &mut witnesses);

        for b in &bodies {
            assert!(crate::verify::verify(b).is_ok(), "verify failed on {}", b.name);
        }

        let res = &bodies[2];
        // `ts.convert.270` was unfolded completely out of `caller`.
        let calls_convert = res.blocks.iter().any(|blk| {
            blk.stmts.iter().any(|s| matches!(
                &s.kind,
                StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                | StmtKind::Eval(RValue::Call { func: Callee::Static(n), .. })
                    if n == "ts.convert.270"
            )) || matches!(
                &blk.term,
                Term::Call { func: Callee::Static(n), .. } if n == "ts.convert.270"
            )
        });
        assert!(!calls_convert, "caller must no longer call ts.convert.270");

        // `guard_cross_view_unbox_calls` immediately guarded `Shape(20)` inline.
        let mut guarded_shapes: Vec<u32> = Vec::new();
        for blk in &res.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(
                    _,
                    RValue::DescIs { ask: DescAsk::Exact(Ty::Shape(s)), tag: 0, .. },
                ) = &st.kind
                {
                    guarded_shapes.push(*s);
                }
            }
        }
        assert_eq!(guarded_shapes, vec![20]);
    }

    #[test]
    fn inlined_local_rest_elided_and_stack_placed_unless_mutated_or_escaped() {
        use std::sync::Arc;
        let num_arr = Ty::Array(Arc::new(Ty::Num));

        let has_own_rest = |b: &Body| {
            b.blocks.iter().any(|blk| {
                blk.stmts.iter().any(|s| {
                    matches!(
                        &s.kind,
                        StmtKind::Assign(_, RValue::Call { func: Callee::Runtime("ts_array_own_rest"), .. })
                    )
                })
            })
        };
        let array_on_stack = |b: &Body| {
            b.blocks
                .iter()
                .flat_map(|blk| blk.stmts.iter())
                .find_map(|s| match &s.kind {
                    StmtKind::Assign(_, RValue::Array { on_stack, .. }) => Some(*on_stack),
                    _ => None,
                })
                .expect("expected RValue::Array")
        };

        // 1. Positive case: inlined read-only rest inside a loop (`core/rest_arguments`).
        let mut safe_body = Body::new("safe_inlined_rest".into(), (Ty::Num, Repr::F64));
        let i = safe_body.new_local(Ty::Num, Repr::Int, None);
        let sum = safe_body.new_local(Ty::Num, Repr::F64, None);
        let cond = safe_body.new_local(Ty::Bool, Repr::Int, None);
        let arr = safe_body.new_local(num_arr.clone(), Repr::F64, None);
        let param_copy = safe_body.new_local(num_arr.clone(), Repr::F64, None);
        let rest = safe_body.new_local(num_arr.clone(), Repr::F64, None);
        let elem = safe_body.new_local(Ty::Num, Repr::F64, None);
        let b_entry = safe_body.new_block();
        let b_hdr = safe_body.new_block();
        let b_loop = safe_body.new_block();
        let b_exit = safe_body.new_block();
        safe_body.blocks[b_entry as usize].stmts.extend([
            Stmt::new(StmtKind::Assign(Place::Local(i), RValue::Use(Operand::Const(Const::Int(0)))), Span::default()),
            Stmt::new(StmtKind::Assign(Place::Local(sum), RValue::Use(Operand::Const(Const::F64(0)))), Span::default()),
        ]);
        safe_body.blocks[b_entry as usize].term = Term::Goto(b_hdr);
        safe_body.blocks[b_hdr as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(cond),
                RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(10))),
            ),
            Span::default(),
        ));
        safe_body.blocks[b_hdr as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(cond)),
            then: b_loop,
            else_: b_exit,
        };
        safe_body.blocks[b_loop as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(arr),
                    RValue::Array {
                        elem: Ty::Num,
                        elem_repr: Repr::F64,
                        items: vec![
                            Operand::Const(Const::F64(1.25f64.to_bits())),
                            Operand::Const(Const::F64(2.5f64.to_bits())),
                        ],
                        on_stack: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(Place::Local(param_copy), RValue::Use(Operand::Copy(Place::Local(arr)))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(rest),
                    RValue::Call {
                        func: Callee::Runtime("ts_array_own_rest"),
                        args: vec![Operand::Copy(Place::Local(param_copy))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(elem),
                    RValue::Load(Place::Index { base: rest, index: Box::new(Operand::Const(Const::Int(0))) }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(sum),
                    RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(sum)), Operand::Copy(Place::Local(elem))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(i),
                    RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(1))),
                ),
                Span::default(),
            ),
        ]);
        safe_body.blocks[b_loop as usize].term = Term::Goto(b_hdr);
        safe_body.blocks[b_exit as usize].term = Term::Return(Some(Operand::Copy(Place::Local(sum))));

        // 2. Negative case A: rest is mutated (`xs.push(1)`).
        let mut mutated_rest = Body::new("mutated_rest".into(), (Ty::Num, Repr::Int));
        let ma = mutated_rest.new_local(num_arr.clone(), Repr::F64, None);
        let mr = mutated_rest.new_local(num_arr.clone(), Repr::F64, None);
        let ml = mutated_rest.new_local(Ty::Num, Repr::Int, None);
        let mb0 = mutated_rest.new_block();
        mutated_rest.blocks[mb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ma),
                    RValue::Array {
                        elem: Ty::Num,
                        elem_repr: Repr::F64,
                        items: vec![Operand::Const(Const::F64(1.0f64.to_bits()))],
                        on_stack: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(mr),
                    RValue::Call {
                        func: Callee::Runtime("ts_array_own_rest"),
                        args: vec![Operand::Copy(Place::Local(ma))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Index { base: mr, index: Box::new(Operand::Const(Const::Int(0))) },
                    RValue::Use(Operand::Const(Const::F64(2.0f64.to_bits()))),
                ),
                Span::default(),
            ),
            Stmt::new(StmtKind::Assign(Place::Local(ml), RValue::Len(Operand::Copy(Place::Local(mr)))), Span::default()),
        ]);
        mutated_rest.blocks[mb0 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(ml))));

        // 3. Negative case B: source array `a` mutated after `rest = ts_array_own_rest(a)`.
        let mut src_mutated = Body::new("src_mutated_after_rest".into(), (Ty::Num, Repr::Int));
        let sa = src_mutated.new_local(num_arr.clone(), Repr::F64, None);
        let sr = src_mutated.new_local(num_arr.clone(), Repr::F64, None);
        let sl = src_mutated.new_local(Ty::Num, Repr::Int, None);
        let sb0 = src_mutated.new_block();
        src_mutated.blocks[sb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(sa),
                    RValue::Array {
                        elem: Ty::Num,
                        elem_repr: Repr::F64,
                        items: vec![Operand::Const(Const::F64(1.0f64.to_bits()))],
                        on_stack: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(sr),
                    RValue::Call {
                        func: Callee::Runtime("ts_array_own_rest"),
                        args: vec![Operand::Copy(Place::Local(sa))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Index { base: sa, index: Box::new(Operand::Const(Const::Int(0))) },
                    RValue::Use(Operand::Const(Const::F64(9.0f64.to_bits()))),
                ),
                Span::default(),
            ),
            Stmt::new(StmtKind::Assign(Place::Local(sl), RValue::Len(Operand::Copy(Place::Local(sr)))), Span::default()),
        ]);
        src_mutated.blocks[sb0 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(sl))));

        // 4. Negative case C: `rest` escapes via return.
        let mut escaped_rest = Body::new("escaped_rest".into(), (num_arr.clone(), Repr::F64));
        let ea = escaped_rest.new_local(num_arr.clone(), Repr::F64, None);
        let er = escaped_rest.new_local(num_arr.clone(), Repr::F64, None);
        let eb0 = escaped_rest.new_block();
        escaped_rest.blocks[eb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ea),
                    RValue::Array {
                        elem: Ty::Num,
                        elem_repr: Repr::F64,
                        items: vec![Operand::Const(Const::F64(1.0f64.to_bits()))],
                        on_stack: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(er),
                    RValue::Call {
                        func: Callee::Runtime("ts_array_own_rest"),
                        args: vec![Operand::Copy(Place::Local(ea))],
                    },
                ),
                Span::default(),
            ),
        ]);
        escaped_rest.blocks[eb0 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(er))));

        // 5. Negative case D: pointer identity observed (`rest === a`).
        let mut identity_rest = Body::new("identity_rest".into(), (Ty::Bool, Repr::Int));
        let ia = identity_rest.new_local(num_arr.clone(), Repr::F64, None);
        let ir = identity_rest.new_local(num_arr, Repr::F64, None);
        let ieq = identity_rest.new_local(Ty::Bool, Repr::Int, None);
        let ib0 = identity_rest.new_block();
        identity_rest.blocks[ib0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ia),
                    RValue::Array {
                        elem: Ty::Num,
                        elem_repr: Repr::F64,
                        items: vec![Operand::Const(Const::F64(1.0f64.to_bits()))],
                        on_stack: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ir),
                    RValue::Call {
                        func: Callee::Runtime("ts_array_own_rest"),
                        args: vec![Operand::Copy(Place::Local(ia))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ieq),
                    RValue::Binary(BinOp::Eq, Operand::Copy(Place::Local(ir)), Operand::Copy(Place::Local(ia))),
                ),
                Span::default(),
            ),
        ]);
        identity_rest.blocks[ib0 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(ieq))));

        let mut bodies = vec![safe_body, mutated_rest, src_mutated, escaped_rest, identity_rest];
        let analysis = Analysis::default();
        let mut witnesses = BTreeMap::new();
        let mut recasts = crate::mir::Recasts::default();
        run(&mut bodies, &analysis, &mut witnesses, &mut recasts);

        for b in &bodies {
            assert!(crate::verify::verify(b).is_ok(), "verify failed on {}", b.name);
        }

        let b_safe = bodies.iter().find(|b| b.name == "safe_inlined_rest").unwrap();
        assert!(!has_own_rest(b_safe), "read-only inlined rest must elide ts_array_own_rest");
        assert!(array_on_stack(b_safe), "read-only inlined rest array must be stack-placed");

        for neg in ["mutated_rest", "src_mutated_after_rest", "escaped_rest", "identity_rest"] {
            let b = bodies.iter().find(|b| b.name == neg).unwrap();
            assert!(has_own_rest(b), "{neg} must keep ts_array_own_rest");
            assert!(!array_on_stack(b), "{neg} must keep array off stack");
        }
    }

    #[test]
    fn sealing_marks_null_only_leaf_closed_but_keeps_param_unsealed() {
        use crate::infer::{ClassInfo, Field};
        use crate::ty::Nullish;
        use std::sync::Arc;

        let node_ty = Ty::Class("Node".into());
        let opt_node = Ty::Opt(Arc::new(node_ty.clone()), Nullish::NULL);

        let mut analysis = Analysis::default();
        analysis.classes.insert(
            "Node".into(),
            ClassInfo {
                presence_words: 0,
                open: false,
                index_value: None,
                name: "Node".into(),
                base: None,
                fields: vec![
                    Field { optional: false, name: "left".into(), ty: opt_node.clone(), repr: Repr::F64 },
                    Field { optional: false, name: "right".into(), ty: opt_node.clone(), repr: Repr::F64 },
                ],
                field_origins: HashMap::default(),
                methods: HashMap::default(),
                vslots: Vec::new(),
                abstract_members: Vec::new(),
                is_abstract: false,
                polymorphic: false,
                getters: HashMap::default(),
                setters: HashMap::default(),
                statics: Vec::new(),
                proto: Vec::new(),
                instance_proto: None,
                hidden: HashSet::default(),
                static_methods: HashMap::default(),
                static_getters: HashMap::default(),
                static_setters: HashMap::default(),
                ctor: None,
                constructor_surface: None,
                ctor_repr: Vec::new(),
                ctor_min: 0,
                ctor_rest: false,
                ctor_length: 0,
                has_ctor: false,
                size: 16,
                native: None,
            },
        );
        analysis.class_order.push("Node".into());

        // `make(d: number) -> Node`: leaf stores `null` through locals `_n1` and copy `_n2`.
        let mut make = Body::new("make".into(), (node_ty.clone(), Repr::F64));
        let p_d = make.new_local(Ty::Num, Repr::Int, None);
        let cond = make.new_local(Ty::Bool, Repr::Int, None);
        let n1 = make.new_local(opt_node.clone(), Repr::F64, None);
        let n2 = make.new_local(opt_node.clone(), Repr::F64, None);
        let leaf = make.new_local(node_ty.clone(), Repr::F64, None);
        let d_sub = make.new_local(Ty::Num, Repr::Int, None);
        let left_ch = make.new_local(node_ty.clone(), Repr::F64, None);
        let right_ch = make.new_local(node_ty.clone(), Repr::F64, None);
        let internal = make.new_local(node_ty.clone(), Repr::F64, None);
        make.params.push(p_d);
        let mb0 = make.new_block();
        let mb_leaf = make.new_block();
        let mb_rec = make.new_block();
        make.blocks[mb0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(cond),
                RValue::Binary(BinOp::Eq, Operand::Copy(Place::Local(p_d)), Operand::Const(Const::Int(0))),
            ),
            Span::default(),
        ));
        make.blocks[mb0 as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(cond)),
            then: mb_leaf,
            else_: mb_rec,
        };
        make.blocks[mb_leaf as usize].stmts.extend([
            Stmt::new(StmtKind::Assign(Place::Local(n1), RValue::Use(Operand::Const(Const::Null))), Span::default()),
            Stmt::new(StmtKind::Assign(Place::Local(n2), RValue::Use(Operand::Copy(Place::Local(n1)))), Span::default()),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(leaf),
                    RValue::New { class: "Node".into(), args: Vec::new(), on_stack: false, ctor: false },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: leaf, index: 0, owner: FieldOwner::Class("Node".into()) },
                    RValue::Use(Operand::Copy(Place::Local(n1))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: leaf, index: 1, owner: FieldOwner::Class("Node".into()) },
                    RValue::Use(Operand::Copy(Place::Local(n2))),
                ),
                Span::default(),
            ),
        ]);
        make.blocks[mb_leaf as usize].term = Term::Return(Some(Operand::Copy(Place::Local(leaf))));
        make.blocks[mb_rec as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(d_sub),
                    RValue::Binary(BinOp::Sub, Operand::Copy(Place::Local(p_d)), Operand::Const(Const::Int(1))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(left_ch),
                    RValue::Call { func: Callee::Static("make".into()), args: vec![Operand::Copy(Place::Local(d_sub))] },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(right_ch),
                    RValue::Call { func: Callee::Static("make".into()), args: vec![Operand::Copy(Place::Local(d_sub))] },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(internal),
                    RValue::New { class: "Node".into(), args: Vec::new(), on_stack: false, ctor: false },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: internal, index: 0, owner: FieldOwner::Class("Node".into()) },
                    RValue::Use(Operand::Copy(Place::Local(left_ch))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: internal, index: 1, owner: FieldOwner::Class("Node".into()) },
                    RValue::Use(Operand::Copy(Place::Local(right_ch))),
                ),
                Span::default(),
            ),
        ]);
        make.blocks[mb_rec as usize].term = Term::Return(Some(Operand::Copy(Place::Local(internal))));

        // Negative case: `make_param(ext: Node | null) -> Node` stores an external parameter.
        let mut make_param = Body::new("make_param".into(), (node_ty.clone(), Repr::F64));
        let p_ext = make_param.new_local(opt_node.clone(), Repr::F64, None);
        let p_null = make_param.new_local(opt_node.clone(), Repr::F64, None);
        let p_node = make_param.new_local(node_ty.clone(), Repr::F64, None);
        make_param.params.push(p_ext);
        let pb0 = make_param.new_block();
        make_param.blocks[pb0 as usize].stmts.extend([
            Stmt::new(StmtKind::Assign(Place::Local(p_null), RValue::Use(Operand::Const(Const::Null))), Span::default()),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(p_node),
                    RValue::New { class: "Node".into(), args: Vec::new(), on_stack: false, ctor: false },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: p_node, index: 0, owner: FieldOwner::Class("Node".into()) },
                    RValue::Use(Operand::Copy(Place::Local(p_ext))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: p_node, index: 1, owner: FieldOwner::Class("Node".into()) },
                    RValue::Use(Operand::Copy(Place::Local(p_null))),
                ),
                Span::default(),
            ),
        ]);
        make_param.blocks[pb0 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(p_node))));

        // Caller driving `regions()` to synthesize `make.region` and `make_param.region`.
        let mut caller = Body::new("driver".into(), (Ty::Void, Repr::Int));
        let t1 = caller.new_local(node_ty.clone(), Repr::F64, None);
        let t2 = caller.new_local(node_ty, Repr::F64, None);
        let g = caller.new_local(opt_node, Repr::F64, None);
        let cb0 = caller.new_block();
        caller.blocks[cb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(t1),
                    RValue::Call { func: Callee::Static("make".into()), args: vec![Operand::Const(Const::Int(4))] },
                ),
                Span::default(),
            ),
            Stmt::new(StmtKind::Eval(RValue::Use(Operand::Copy(Place::Local(t1)))), Span::default()),
            Stmt::new(
                StmtKind::Assign(Place::Local(g), RValue::Load(Place::Global("ext_node".into()))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(t2),
                    RValue::Call {
                        func: Callee::Static("make_param".into()),
                        args: vec![Operand::Copy(Place::Local(g))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(StmtKind::Eval(RValue::Use(Operand::Copy(Place::Local(t2)))), Span::default()),
        ]);
        caller.blocks[cb0 as usize].term = Term::Return(None);

        let mut bodies = vec![make, make_param, caller];
        let mut witnesses = BTreeMap::new();
        let mut recasts = crate::mir::Recasts::default();
        run(&mut bodies, &analysis, &mut witnesses, &mut recasts);

        let find_new_local = |b: &Body, blk_idx: usize| -> LocalId {
            b.blocks[blk_idx]
                .stmts
                .iter()
                .find_map(|s| match &s.kind {
                    StmtKind::Assign(Place::Local(l), RValue::New { .. }) => Some(*l),
                    _ => None,
                })
                .expect("expected RValue::New local")
        };

        let make_reg = bodies.iter().find(|b| b.name == "make.region").expect("expected make.region");
        let reg_leaf = find_new_local(make_reg, mb_leaf as usize);
        let reg_internal = find_new_local(make_reg, mb_rec as usize);
        assert!(make_reg.locals[reg_leaf as usize].region.is_some(), "leaf node must be placed in region");
        assert!(make_reg.locals[reg_leaf as usize].closed, "null-only leaf node must seal as closed = true");
        assert!(make_reg.locals[reg_internal as usize].closed, "internal tree node must seal as closed = true");

        let param_reg = bodies.iter().find(|b| b.name == "make_param.region").expect("expected make_param.region");
        let reg_p_node = find_new_local(param_reg, pb0 as usize);
        assert!(param_reg.locals[reg_p_node as usize].region.is_some(), "param node must be placed in region");
        assert!(!param_reg.locals[reg_p_node as usize].closed, "node holding external parameter must stay unsealed");
    }

    #[test]
    fn reset_regions_runs_on_entry_loop_and_skips_global_escape() {
        use crate::infer::{ClassInfo, Field};
        use crate::ty::Nullish;
        use std::sync::Arc;

        let el_ty = Ty::Class("El".into());
        let opt_el = Ty::Opt(Arc::new(el_ty.clone()), Nullish::NULL);
        let el_arr = Ty::Array(Arc::new(el_ty.clone()));

        let mut analysis = Analysis::default();
        analysis.classes.insert(
            "El".into(),
            ClassInfo {
                presence_words: 0,
                open: false,
                index_value: None,
                name: "El".into(),
                base: None,
                fields: vec![
                    Field { optional: false, name: "parent".into(), ty: opt_el, repr: Repr::F64 },
                    Field { optional: false, name: "children".into(), ty: el_arr.clone(), repr: Repr::F64 },
                ],
                field_origins: HashMap::default(),
                methods: HashMap::default(),
                vslots: Vec::new(),
                abstract_members: Vec::new(),
                is_abstract: false,
                polymorphic: false,
                getters: HashMap::default(),
                setters: HashMap::default(),
                statics: Vec::new(),
                proto: Vec::new(),
                instance_proto: None,
                hidden: HashSet::default(),
                static_methods: HashMap::default(),
                static_getters: HashMap::default(),
                static_setters: HashMap::default(),
                ctor: None,
                constructor_surface: None,
                ctor_repr: Vec::new(),
                ctor_min: 0,
                ctor_rest: false,
                ctor_length: 0,
                has_ctor: false,
                size: 16,
                native: None,
            },
        );
        analysis.class_order.push("El".into());

        let build_entry = |name: &str, escape_global: bool| -> Body {
            let mut main = Body::new(name.into(), (Ty::Void, Repr::Int));
            main.is_entry = true;
            let i = main.new_local(Ty::Num, Repr::Int, None);
            let sum = main.new_local(Ty::Num, Repr::Int, None);
            let cond = main.new_local(Ty::Bool, Repr::Int, None);
            let root = main.new_local(el_ty.clone(), Repr::F64, None);
            let arr = main.new_local(el_arr.clone(), Repr::F64, None);
            let child = main.new_local(el_ty.clone(), Repr::F64, None);
            let slot = main.new_local(el_ty.clone(), Repr::F64, None);
            main.locals[slot as usize].cell = true;
            let len = main.new_local(Ty::Num, Repr::Int, None);
            let b_entry = main.new_block();
            let b_hdr = main.new_block();
            let b_loop = main.new_block();
            let b_exit = main.new_block();
            main.blocks[b_entry as usize].stmts.extend([
                Stmt::new(StmtKind::Assign(Place::Local(i), RValue::Use(Operand::Const(Const::Int(0)))), Span::default()),
                Stmt::new(StmtKind::Assign(Place::Local(sum), RValue::Use(Operand::Const(Const::Int(0)))), Span::default()),
            ]);
            main.blocks[b_entry as usize].term = Term::Goto(b_hdr);
            main.blocks[b_hdr as usize].stmts.push(Stmt::new(
                StmtKind::Assign(
                    Place::Local(cond),
                    RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(100))),
                ),
                Span::default(),
            ));
            main.blocks[b_hdr as usize].term = Term::If {
                cond: Operand::Copy(Place::Local(cond)),
                then: b_loop,
                else_: b_exit,
            };
            let stmts = &mut main.blocks[b_loop as usize].stmts;
            stmts.extend([
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(root),
                        RValue::New { class: "El".into(), args: Vec::new(), on_stack: false, ctor: false },
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(arr),
                        RValue::Array { elem: el_ty.clone(), elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Field { base: root, index: 1, owner: FieldOwner::Class("El".into()) },
                        RValue::Use(Operand::Copy(Place::Local(arr))),
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(child),
                        RValue::New { class: "El".into(), args: Vec::new(), on_stack: false, ctor: false },
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Field { base: child, index: 0, owner: FieldOwner::Class("El".into()) },
                        RValue::Use(Operand::Copy(Place::Local(root))),
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(slot),
                        RValue::Call {
                            func: Callee::Runtime("ts_array_push_slot"),
                            args: vec![Operand::Copy(Place::Local(arr))],
                        },
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(Place::Cell(slot), RValue::Use(Operand::Copy(Place::Local(child)))),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(Place::Local(len), RValue::Len(Operand::Copy(Place::Local(arr)))),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(sum),
                        RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(sum)), Operand::Copy(Place::Local(len))),
                    ),
                    Span::default(),
                ),
            ]);
            if escape_global {
                stmts.push(Stmt::new(
                    StmtKind::Assign(Place::Global("leaked_root".into()), RValue::Use(Operand::Copy(Place::Local(root)))),
                    Span::default(),
                ));
            }
            stmts.push(Stmt::new(
                StmtKind::Assign(
                    Place::Local(i),
                    RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(1))),
                ),
                Span::default(),
            ));
            main.blocks[b_loop as usize].term = Term::Goto(b_hdr);
            main.blocks[b_exit as usize].term = Term::Return(None);
            main
        };

        let has_rt = |b: &Body, name: &str| {
            b.blocks.iter().any(|blk| {
                blk.stmts.iter().any(|s| {
                    matches!(
                        &s.kind,
                        StmtKind::Assign(_, RValue::Call { func: Callee::Runtime(n), .. })
                            | StmtKind::Eval(RValue::Call { func: Callee::Runtime(n), .. })
                            if *n == name
                    )
                })
            })
        };

        let mut bodies = vec![build_entry("main_ok", false), build_entry("main_escape", true)];
        let mut witnesses = BTreeMap::new();
        let mut recasts = crate::mir::Recasts::default();
        run(&mut bodies, &analysis, &mut witnesses, &mut recasts);

        for b in &bodies {
            assert!(crate::verify::verify(b).is_ok(), "verify failed on {}", b.name);
        }

        let ok = &bodies[0];
        assert!(has_rt(ok, "ts_region_new"), "entry loop must create a resettable region");
        assert!(has_rt(ok, "ts_region_reset"), "entry loop must emit ts_region_reset");

        let esc = &bodies[1];
        assert!(!has_rt(esc, "ts_region_reset"), "entry loop escaping to global must NOT use a reset region");
        assert!(!has_rt(esc, "ts_region_new"), "entry loop escaping to global must NOT create a region");

        // Verify `own::count` frees the resettable region on exit in `is_entry` and passes MIR verification.
        let program = crate::own::count::Program::new(
            &analysis,
            &[],
            &[],
            &[],
            &bodies,
            &witnesses,
            HashSet::default(),
        );
        let mut counted_ok = bodies[0].clone();
        crate::own::count::count(&mut counted_ok, &program);
        assert!(crate::verify::verify(&counted_ok).is_ok(), "verify failed after own::count on main_ok");
        let drops_region = counted_ok.blocks.iter().any(|blk| {
            blk.stmts.iter().any(|s| {
                matches!(
                    &s.kind,
                    StmtKind::Drop(o) if o.local().is_some_and(|l| matches!(counted_ok.locals[l as usize].ty, Ty::Region))
                )
            })
        });
        assert!(drops_region, "own::count must emit Drop (ts_region_free) for entry resettable region");
    }

    #[test]
    fn reset_regions_handles_bounds_checked_reads_and_seals_parents_tree() {
        use crate::infer::{ClassInfo, Field};
        use crate::ty::Nullish;
        use std::sync::Arc;

        let el_ty = Ty::Class("El".into());
        let opt_el_null = Ty::Opt(Arc::new(el_ty.clone()), Nullish::NULL);
        let opt_el_undef = Ty::Opt(Arc::new(el_ty.clone()), Nullish::UNDEF);
        let el_arr = Ty::Array(Arc::new(el_ty.clone()));

        let mut analysis = Analysis::default();
        analysis.classes.insert(
            "El".into(),
            ClassInfo {
                presence_words: 0,
                open: false,
                index_value: None,
                name: "El".into(),
                base: None,
                fields: vec![
                    Field { optional: false, name: "parent".into(), ty: opt_el_null.clone(), repr: Repr::F64 },
                    Field { optional: false, name: "children".into(), ty: el_arr.clone(), repr: Repr::F64 },
                    Field { optional: false, name: "tag".into(), ty: Ty::Num, repr: Repr::Int },
                ],
                field_origins: HashMap::default(),
                methods: HashMap::default(),
                vslots: Vec::new(),
                abstract_members: Vec::new(),
                is_abstract: false,
                polymorphic: false,
                getters: HashMap::default(),
                setters: HashMap::default(),
                statics: Vec::new(),
                proto: Vec::new(),
                instance_proto: None,
                hidden: HashSet::default(),
                static_methods: HashMap::default(),
                static_getters: HashMap::default(),
                static_setters: HashMap::default(),
                ctor: None,
                constructor_surface: None,
                ctor_repr: Vec::new(),
                ctor_min: 0,
                ctor_rest: false,
                ctor_length: 0,
                has_ctor: false,
                size: 24,
                native: None,
            },
        );
        analysis.class_order.push("El".into());

        // Mirrors `benchmarks/heap/parents.ts`: a cyclic `El`/`El[]` tree allocated
        // inside a loop with bounds-checked `arr[0]` + `undefined` merge locals.
        let mut main = Body::new("parents_main".into(), (Ty::Void, Repr::Int));
        main.is_entry = true;
        let i = main.new_local(Ty::Num, Repr::Int, None);
        let sum = main.new_local(Ty::Num, Repr::Int, None);
        let cond = main.new_local(Ty::Bool, Repr::Int, None);
        let root = main.new_local(el_ty.clone(), Repr::F64, None);
        let child = main.new_local(el_ty.clone(), Repr::F64, None);
        let arr_read = main.new_local(el_arr, Repr::F64, None);
        let slot = main.new_local(el_ty.clone(), Repr::F64, None);
        main.locals[slot as usize].cell = true;
        let elem = main.new_local(opt_el_undef, Repr::F64, None);
        let parent_read = main.new_local(opt_el_null, Repr::F64, None);
        let in_bounds = main.new_local(Ty::Bool, Repr::Int, None);
        let len = main.new_local(Ty::Num, Repr::Int, None);
        let tag = main.new_local(Ty::Num, Repr::Int, None);

        let b_entry = main.new_block();
        let b_hdr = main.new_block();
        let b_build = main.new_block();
        let b_in = main.new_block();
        let b_oob = main.new_block();
        let b_join = main.new_block();
        let b_exit = main.new_block();

        main.blocks[b_entry as usize].stmts.extend([
            Stmt::new(StmtKind::Assign(Place::Local(root), RValue::Use(Operand::Const(Const::Undef))), Span::default()),
            Stmt::new(StmtKind::Assign(Place::Local(child), RValue::Use(Operand::Const(Const::Undef))), Span::default()),
            Stmt::new(StmtKind::Assign(Place::Local(i), RValue::Use(Operand::Const(Const::Int(0)))), Span::default()),
            Stmt::new(StmtKind::Assign(Place::Local(sum), RValue::Use(Operand::Const(Const::Int(0)))), Span::default()),
        ]);
        main.blocks[b_entry as usize].term = Term::Goto(b_hdr);

        main.blocks[b_hdr as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(cond),
                RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(100))),
            ),
            Span::default(),
        ));
        main.blocks[b_hdr as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(cond)),
            then: b_build,
            else_: b_exit,
        };

        main.blocks[b_build as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(root),
                    RValue::New { class: "El".into(), args: Vec::new(), on_stack: false, ctor: false },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: root, index: 0, owner: FieldOwner::Class("El".into()) },
                    RValue::Use(Operand::Const(Const::Null)),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: root, index: 1, owner: FieldOwner::Class("El".into()) },
                    RValue::Array { elem: el_ty.clone(), elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: root, index: 2, owner: FieldOwner::Class("El".into()) },
                    RValue::Use(Operand::Copy(Place::Local(i))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(child),
                    RValue::New { class: "El".into(), args: Vec::new(), on_stack: false, ctor: false },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: child, index: 0, owner: FieldOwner::Class("El".into()) },
                    RValue::Use(Operand::Copy(Place::Local(root))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: child, index: 1, owner: FieldOwner::Class("El".into()) },
                    RValue::Array { elem: el_ty, elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(arr_read),
                    RValue::Load(Place::Field { base: root, index: 1, owner: FieldOwner::Class("El".into()) }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(slot),
                    RValue::Call {
                        func: Callee::Runtime("ts_array_push_slot"),
                        args: vec![Operand::Copy(Place::Local(arr_read))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(Place::Cell(slot), RValue::Use(Operand::Copy(Place::Local(child)))),
                Span::default(),
            ),
            Stmt::new(StmtKind::Assign(Place::Local(len), RValue::Len(Operand::Copy(Place::Local(arr_read)))), Span::default()),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(in_bounds),
                    RValue::Binary(BinOp::Lt, Operand::Const(Const::Int(0)), Operand::Copy(Place::Local(len))),
                ),
                Span::default(),
            ),
        ]);
        main.blocks[b_build as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(in_bounds)),
            then: b_in,
            else_: b_oob,
        };

        main.blocks[b_in as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(elem),
                RValue::Load(Place::Index { base: arr_read, index: Box::new(Operand::Const(Const::Int(0))) }),
            ),
            Span::default(),
        ));
        main.blocks[b_in as usize].term = Term::Goto(b_join);

        main.blocks[b_oob as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(elem), RValue::Use(Operand::Const(Const::Undef))),
            Span::default(),
        ));
        main.blocks[b_oob as usize].term = Term::Goto(b_join);

        main.blocks[b_join as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(parent_read),
                    RValue::Load(Place::Field { base: elem, index: 0, owner: FieldOwner::Class("El".into()) }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(tag),
                    RValue::Load(Place::Field { base: parent_read, index: 2, owner: FieldOwner::Class("El".into()) }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(sum),
                    RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(sum)), Operand::Copy(Place::Local(tag))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(i),
                    RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(1))),
                ),
                Span::default(),
            ),
        ]);
        main.blocks[b_join as usize].term = Term::Goto(b_hdr);
        main.blocks[b_exit as usize].term = Term::Return(None);

        let mut bodies = vec![main];
        let mut witnesses = BTreeMap::new();
        let mut recasts = crate::mir::Recasts::default();
        run(&mut bodies, &analysis, &mut witnesses, &mut recasts);

        let b = &bodies[0];
        assert!(crate::verify::verify(b).is_ok(), "verify failed after storage::run");
        let has_rt = |body: &Body, name: &str| {
            body.blocks.iter().any(|blk| {
                blk.stmts.iter().any(|s| {
                    matches!(
                        &s.kind,
                        StmtKind::Assign(_, RValue::Call { func: Callee::Runtime(n), .. })
                            | StmtKind::Eval(RValue::Call { func: Callee::Runtime(n), .. })
                            if *n == name
                    )
                })
            })
        };
        assert!(has_rt(b, "ts_region_new"), "must allocate resettable region");
        assert!(has_rt(b, "ts_region_reset"), "must emit ts_region_reset");
        assert!(b.locals[elem as usize].region.is_some(), "bounds-checked load local must be region member");
        assert!(b.locals[parent_read as usize].region.is_some(), "parent load local must be region member");
        // Every allocation site in the resettable region must be sealed (`closed = true`).
        for blk in &b.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(Place::Local(l), rv) = &st.kind
                    && matches!(rv, RValue::New { on_stack: false, .. } | RValue::Array { on_stack: false, .. })
                {
                    assert!(b.locals[*l as usize].region.is_some(), "site _{l} must be in region");
                    assert!(b.locals[*l as usize].closed, "site _{l} must be sealed (closed = true)");
                }
            }
        }

        let program = crate::own::count::Program::new(
            &analysis,
            &[],
            &[],
            &[],
            &bodies,
            &witnesses,
            HashSet::default(),
        );
        let mut counted = b.clone();
        crate::own::count::count(&mut counted, &program);
        assert!(crate::verify::verify(&counted).is_ok(), "verify failed after own::count");
        let any_dup = counted
            .blocks
            .iter()
            .any(|blk| blk.stmts.iter().any(|s| matches!(s.kind, StmtKind::Dup(_))));
        assert!(!any_dup, "closed resettable tree must emit zero Dups");
    }

    #[test]
    fn seal_handles_const_str_locals_prim_params_and_cyclic_maps() {
        use crate::infer::{ClassInfo, Field};
        use crate::ty::Nullish;
        use std::sync::Arc;

        let req_ty = Ty::Class("Req".into());
        let arr_ty = Ty::Array(Arc::new(req_ty.clone()));
        let opt_arr_ty = Ty::Opt(Arc::new(arr_ty.clone()), Nullish::UNDEF);
        let map_ty = Ty::Map(Arc::new(Ty::Str), Arc::new(arr_ty.clone()));

        let mut analysis = Analysis::default();
        analysis.classes.insert(
            "Req".into(),
            ClassInfo {
                presence_words: 0,
                open: false,
                index_value: None,
                name: "Req".into(),
                base: None,
                fields: vec![
                    Field { optional: false, name: "listeners".into(), ty: map_ty.clone(), repr: Repr::F64 },
                    Field { optional: false, name: "id".into(), ty: Ty::Num, repr: Repr::Int },
                ],
                field_origins: HashMap::default(),
                methods: HashMap::default(),
                vslots: Vec::new(),
                abstract_members: Vec::new(),
                is_abstract: false,
                polymorphic: false,
                getters: HashMap::default(),
                setters: HashMap::default(),
                statics: Vec::new(),
                proto: Vec::new(),
                instance_proto: None,
                hidden: HashSet::default(),
                static_methods: HashMap::default(),
                static_getters: HashMap::default(),
                static_setters: HashMap::default(),
                ctor: None,
                constructor_surface: None,
                ctor_repr: Vec::new(),
                ctor_min: 0,
                ctor_rest: false,
                ctor_length: 0,
                has_ctor: false,
                size: 16,
                native: None,
            },
        );
        analysis.class_order.push("Req".into());

        let build_handle = |name: &str, dynamic_key: bool| -> (Body, LocalId, LocalId, LocalId, LocalId) {
            let mut body = Body::new(name.into(), (Ty::Void, Repr::Int));
            let id_param = body.new_local(Ty::Num, Repr::Int, None);
            let dyn_key_param = body.new_local(Ty::Str, Repr::F64, None);
            body.params.push(id_param);
            if dynamic_key {
                body.params.push(dyn_key_param);
            }
            let req = body.new_local(req_ty.clone(), Repr::F64, None);
            let map = body.new_local(map_ty.clone(), Repr::F64, None);
            let key_local = body.new_local(Ty::Str, Repr::F64, None);
            let map_read = body.new_local(map_ty.clone(), Repr::F64, None);
            let slot = body.new_local(arr_ty.clone(), Repr::F64, None);
            body.locals[slot as usize].cell = true;
            let loaded = body.new_local(arr_ty.clone(), Repr::F64, None);
            let arr_l = body.new_local(opt_arr_ty.clone(), Repr::F64, None);
            let new_arr = body.new_local(arr_ty.clone(), Repr::F64, None);
            let arr_bits = body.new_local(Ty::Num, Repr::Int, None);
            let push_slot = body.new_local(req_ty.clone(), Repr::F64, None);
            body.locals[push_slot as usize].cell = true;
            let has_slot = body.new_local(Ty::Bool, Repr::Int, None);

            let bb0 = body.new_block();
            let bb1 = body.new_block();
            let bb2 = body.new_block();
            let bb3 = body.new_block();

            body.blocks[bb0 as usize].stmts.extend([
                Stmt::new(
                    StmtKind::Assign(Place::Local(req), RValue::Use(Operand::Const(Const::Undef))),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(req),
                        RValue::New { class: "Req".into(), args: Vec::new(), on_stack: false, ctor: false },
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(map),
                        RValue::Call {
                            func: Callee::Runtime("ts_map_new"),
                            args: vec![
                                Operand::Const(Const::Int(1)),
                                Operand::Const(Const::Undef),
                                Operand::Const(Const::Undef),
                            ],
                        },
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Field { base: req, index: 0, owner: FieldOwner::Class("Req".into()) },
                        RValue::Use(Operand::Copy(Place::Local(map))),
                    ),
                    Span::default(),
                ),
                // Primitive number parameter stored into field must NOT block sealing.
                Stmt::new(
                    StmtKind::Assign(
                        Place::Field { base: req, index: 1, owner: FieldOwner::Class("Req".into()) },
                        RValue::Use(Operand::Copy(Place::Local(id_param))),
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(key_local),
                        if dynamic_key {
                            RValue::Use(Operand::Copy(Place::Local(dyn_key_param)))
                        } else {
                            RValue::Use(Operand::Const(Const::Str(0)))
                        },
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(map_read),
                        RValue::Load(Place::Field { base: req, index: 0, owner: FieldOwner::Class("Req".into()) }),
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(slot),
                        RValue::Call {
                            func: Callee::Runtime("ts_map_slot_str"),
                            args: vec![
                                Operand::Copy(Place::Local(map_read)),
                                Operand::Copy(Place::Local(key_local)),
                            ],
                        },
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(has_slot),
                        RValue::Binary(BinOp::Ne, Operand::Copy(Place::Local(slot)), Operand::Const(Const::Undef)),
                    ),
                    Span::default(),
                ),
            ]);
            body.blocks[bb0 as usize].term = Term::If {
                cond: Operand::Copy(Place::Local(has_slot)),
                then: bb1,
                else_: bb2,
            };

            body.blocks[bb1 as usize].stmts.extend([
                Stmt::new(StmtKind::Assign(Place::Local(loaded), RValue::Load(Place::Cell(slot))), Span::default()),
                Stmt::new(
                    StmtKind::Assign(Place::Local(arr_l), RValue::Use(Operand::Copy(Place::Local(loaded)))),
                    Span::default(),
                ),
            ]);
            body.blocks[bb1 as usize].term = Term::Goto(bb3);

            body.blocks[bb2 as usize].stmts.extend([
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(new_arr),
                        RValue::Array { elem: req_ty.clone(), elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(Place::Local(arr_l), RValue::Use(Operand::Copy(Place::Local(new_arr)))),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(Place::Local(arr_bits), RValue::ToBits(Operand::Copy(Place::Local(arr_l)))),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Eval(RValue::Call {
                        func: Callee::Runtime("ts_map_set_str"),
                        args: vec![
                            Operand::Copy(Place::Local(map_read)),
                            Operand::Copy(Place::Local(key_local)),
                            Operand::Copy(Place::Local(arr_bits)),
                        ],
                    }),
                    Span::default(),
                ),
            ]);
            body.blocks[bb2 as usize].term = Term::Goto(bb3);

            body.blocks[bb3 as usize].stmts.extend([
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(push_slot),
                        RValue::Call {
                            func: Callee::Runtime("ts_array_push_slot"),
                            args: vec![Operand::Copy(Place::Local(arr_l))],
                        },
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(Place::Cell(push_slot), RValue::Use(Operand::Copy(Place::Local(req)))),
                    Span::default(),
                ),
            ]);
            body.blocks[bb3 as usize].term = Term::Return(None);

            (body, req, map, new_arr, arr_l)
        };

        let (const_body, _c_req, c_map, c_arr, _c_arr_l) = build_handle("handle_const", false);
        let (dyn_body, _d_req, d_map, _d_arr, _d_arr_l) = build_handle("handle_dyn", true);
        let mut bodies = vec![const_body, dyn_body];
        let mut witnesses = BTreeMap::new();
        let mut recasts = crate::mir::Recasts::default();
        run(&mut bodies, &analysis, &mut witnesses, &mut recasts);

        let cb = &bodies[0];
        assert!(crate::verify::verify(cb).is_ok(), "verify failed on handle_const");
        let req_alloc_local = cb.blocks[0]
            .stmts
            .iter()
            .find_map(|s| match &s.kind {
                StmtKind::Assign(Place::Local(l), RValue::New { .. }) => Some(*l),
                _ => None,
            })
            .expect("expected Req allocation site");
        assert!(cb.locals[req_alloc_local as usize].closed, "Req with primitive number param field must seal");
        assert!(cb.locals[c_map as usize].closed, "Map with const-str local key must seal");
        assert!(cb.locals[c_arr as usize].closed, "Array inside sealed cyclic Map must seal");

        let db = &bodies[1];
        assert!(crate::verify::verify(db).is_ok(), "verify failed on handle_dyn");
        assert!(!db.locals[d_map as usize].closed, "Map with dynamic string param key MUST NOT seal");

        // Subcase with no frame objects (Map + Array only): read local loaded from
        // the sealed region Map must also be marked `region = Some(r)` so `own::count`
        // emits zero `dup`/`drop` on it.
        let mut map_only = Body::new("handle_map_only".into(), (Ty::Void, Repr::Int));
        let m_map = map_only.new_local(map_ty.clone(), Repr::F64, None);
        let m_key = map_only.new_local(Ty::Str, Repr::F64, None);
        let m_slot = map_only.new_local(arr_ty.clone(), Repr::F64, None);
        map_only.locals[m_slot as usize].cell = true;
        let m_loaded = map_only.new_local(arr_ty.clone(), Repr::F64, None);
        let m_arr_l = map_only.new_local(opt_arr_ty, Repr::F64, None);
        let m_new_arr = map_only.new_local(arr_ty, Repr::F64, None);
        let m_bits = map_only.new_local(Ty::Num, Repr::Int, None);
        let m_has = map_only.new_local(Ty::Bool, Repr::Int, None);
        let mb0 = map_only.new_block();
        let mb1 = map_only.new_block();
        let mb2 = map_only.new_block();
        let mb3 = map_only.new_block();
        map_only.blocks[mb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(m_map),
                    RValue::Call {
                        func: Callee::Runtime("ts_map_new"),
                        args: vec![
                            Operand::Const(Const::Int(1)),
                            Operand::Const(Const::Undef),
                            Operand::Const(Const::Undef),
                        ],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(StmtKind::Assign(Place::Local(m_key), RValue::Use(Operand::Const(Const::Str(0)))), Span::default()),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(m_slot),
                    RValue::Call {
                        func: Callee::Runtime("ts_map_slot_str"),
                        args: vec![Operand::Copy(Place::Local(m_map)), Operand::Copy(Place::Local(m_key))],
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(m_has),
                    RValue::Binary(BinOp::Ne, Operand::Copy(Place::Local(m_slot)), Operand::Const(Const::Undef)),
                ),
                Span::default(),
            ),
        ]);
        map_only.blocks[mb0 as usize].term = Term::If { cond: Operand::Copy(Place::Local(m_has)), then: mb1, else_: mb2 };
        map_only.blocks[mb1 as usize].stmts.extend([
            Stmt::new(StmtKind::Assign(Place::Local(m_loaded), RValue::Load(Place::Cell(m_slot))), Span::default()),
            Stmt::new(StmtKind::Assign(Place::Local(m_arr_l), RValue::Use(Operand::Copy(Place::Local(m_loaded)))), Span::default()),
        ]);
        map_only.blocks[mb1 as usize].term = Term::Goto(mb3);
        map_only.blocks[mb2 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(m_new_arr),
                    RValue::Array { elem: req_ty, elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
                ),
                Span::default(),
            ),
            Stmt::new(StmtKind::Assign(Place::Local(m_arr_l), RValue::Use(Operand::Copy(Place::Local(m_new_arr)))), Span::default()),
            Stmt::new(StmtKind::Assign(Place::Local(m_bits), RValue::ToBits(Operand::Copy(Place::Local(m_arr_l)))), Span::default()),
            Stmt::new(
                StmtKind::Eval(RValue::Call {
                    func: Callee::Runtime("ts_map_set_str"),
                    args: vec![
                        Operand::Copy(Place::Local(m_map)),
                        Operand::Copy(Place::Local(m_key)),
                        Operand::Copy(Place::Local(m_bits)),
                    ],
                }),
                Span::default(),
            ),
        ]);
        map_only.blocks[mb2 as usize].term = Term::Goto(mb3);
        map_only.blocks[mb3 as usize].term = Term::Return(None);

        let mut map_bodies = vec![map_only];
        run(&mut map_bodies, &analysis, &mut witnesses, &mut recasts);
        let mb = &map_bodies[0];
        assert!(crate::verify::verify(mb).is_ok(), "verify failed on handle_map_only");
        assert!(mb.locals[m_map as usize].closed, "Map with const-str local key must seal");
        assert!(mb.locals[m_new_arr as usize].closed, "Array in sealed Map must seal");
        assert!(
            mb.locals[m_arr_l as usize].region.is_some(),
            "Local loaded only from sealed region Map must become a region member"
        );
    }
}
