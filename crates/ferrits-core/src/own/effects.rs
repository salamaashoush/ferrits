//! What a call may do to a value another one borrows: the interprocedural
//! half of `rc.rs`'s borrows.
//!
//! A borrow is a local that names what a container holds without a count of
//! its own, and it stays sound while the container keeps holding it. Within one
//! body the release pass can see every store; a call it could not see into,
//! so any call ended a borrow, and a loop over a list calling something per
//! element paid an increment and a release per element. A compiled checker
//! spent a third of its instructions on counting, much of it that pair around
//! a recursive call over `typesOf(t)`.
//!
//! This is Swift's side-effect analysis over this compiler's MIR: a summary per
//! body of what it, and everything it calls, may remove from an array or write
//! into a field, solved to a fixed point over the call graph. A call whose
//! summary cannot take the borrowed value out of its container leaves the
//! borrow standing. What the analysis cannot see into is everything: a closure
//! called through a value, a witness, a foreign function, an `await`, a runtime
//! helper handed a closure or an object.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::infer::Analysis;
use crate::mir::{Body, Callee, Const, FieldOwner, LocalId, Operand, Place, RValue, StmtKind, Term, WitnessTable};
use crate::rt::Contents;
use crate::ty::Ty;

/// One way a call may take a value out of a container.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Effect {
    /// An element removed from, or overwritten in, an array of this kind.
    Elements(ElemKey),
    /// A field written: an old value released, a new one in its place.
    Field(FieldKey),
    /// A value replaced in, or removed from, a `Map` holding values of this
    /// kind, keyed the way an array's elements are.
    MapValues(ElemKey),
    /// A `TypedArray` header's `len` or `data` pointer may be mutated (buffer
    /// detach, transfer, resize, grow, truncate, or an unverified call).
    ViewHeaders,
}

/// An array's element as the summaries tell arrays apart: a class by the
/// root of its hierarchy, since an array of a subclass crosses as an array of
/// its base, and everything else as one kind.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum ElemKey {
    Class(String),
    /// An array of functions of one type. An array held at another function
    /// type is a copy, each element adapted, so no store through one is a
    /// store through the other: an iterator shifting its waiting resolvers
    /// takes nothing out of an emitter's listener list.
    Function(Ty),
    Other,
}

/// A field as the summaries tell fields apart.
///
/// A class's is the root of its hierarchy and the index, which a subclass
/// inherits unchanged, and any other layout's is the index alone, a
/// structural value being readable through layouts that are not its own.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum FieldKey {
    Class(String, u32),
    Layout(u32),
    /// A closure environment's slot. No structural type widens one, so it is
    /// never the same memory as a record's field of the same index.
    Env(u32),
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Summary {
    /// Anything at all: the body reaches something the analysis cannot see.
    pub all: bool,
    pub effects: HashSet<Effect>,
}

impl Summary {
    fn everything() -> Summary {
        Summary { all: true, effects: HashSet::default() }
    }

    fn join(&mut self, other: &Summary) -> bool {
        if self.all {
            return false;
        }
        if other.all {
            self.all = true;
            self.effects.clear();
            return true;
        }
        let before = self.effects.len();
        self.effects.extend(other.effects.iter().cloned());
        self.effects.len() != before
    }

    /// Whether this may take a value out of a container in the way `e` names.
    pub fn may(&self, e: &Effect) -> bool {
        self.all || self.effects.contains(e)
    }
}

/// Every body's summary, by its symbol.
#[derive(Default)]
pub struct Effects {
    by_name: HashMap<String, Summary>,
    /// The bodies behind each virtual slot, every class's that has the slot.
    slots: HashMap<(String, u32), Vec<String>>,
    /// The surviving witness targets behind each resolved `(view, slot)`.
    bound_slots: HashMap<(u32, u32), Vec<String>>,
    /// Precomputed union of target summaries for each resolved `(view, slot)`.
    bound_summaries: HashMap<(u32, u32), Summary>,
    /// Bodies proven to perform no writes (fields, arrays, maps, view headers,
    /// globals, cells), no throws, and no non-pure/non-readonly calls.
    pure_readonly: HashSet<String>,
    /// Each class's hierarchy root, which is what a key names it by.
    roots: HashMap<String, String>,
    // The class that declares each field a class holds, by its index there.
    declared: HashMap<(String, u32), String>,
    // The bodies every one of whose answers is an object they made.
    fresh: HashSet<String>,
    /// What any code in the program does, which is what a call through a
    /// function value or another task running across an `await` can do: the
    /// program is closed, so whichever body runs is one of these.
    universe: Summary,
}

/// The functions the emitter writes with no body here that take nothing out of
/// any container: a constructor it writes, which only fills in the object
/// being built, a regular expression's matcher and the string index helper,
/// which read a string. A thunk is the function it wraps, found by name.
fn emitted_alone(name: &str) -> bool {
    name.ends_with(".ctor") || emitted_pure(name)
}

fn emitted_pure(name: &str) -> bool {
    name.starts_with("ts.re.") || name.starts_with("ts.str.index.")
}

/// Strict allowlist of runtime helpers proven never to mutate any `TypedArray`
/// header (`len` or `data` pointer). Everything not listed here defaults to
/// carrying `Effect::ViewHeaders`.
fn runtime_preserves_view_headers(name: &str, r: &crate::rt::Rt) -> bool {
    if r.flags.has(crate::rt::Flag::PURE)
        || r.flags.has(crate::rt::Flag::READONLY)
        || r.flags.has(crate::rt::Flag::NORETURN)
    {
        return true;
    }
    matches!(
        name,
        "ts_array_new"
            | "ts_bytes_new"
            | "ts_obj_new"
            | "ts_array_push_slot"
            | "ts_array_dup"
            | "ts_array_drop"
            | "ts_str_dup"
            | "ts_str_drop"
            | "ts_obj_dup"
            | "ts_obj_drop"
            | "ts_f64_wrap_i64"
            | "ts_str_from_num"
            | "ts_str_from_int"
            | "ts_num_to_str"
            | "ts_int_to_str"
            | "ts_str_concat"
            | "ts_str_concat_n"
            | "ts_str_append_n"
            | "ts_perf_now"
            | "ts_date_now"
    )
}

/// Where a local's value came from, as far as whether this call made it.
#[derive(Clone, Copy)]
enum Made {
    New,
    Copy(LocalId),
    Absent,
    Other,
}

fn made_defs(body: &Body, fresh: &HashSet<String>) -> Vec<Vec<Made>> {
    let mut defs: Vec<Vec<Made>> = vec![Vec::new(); body.locals.len()];
    // A constructor runs on the object its `new` has just made, or on that
    // same object through `super(...)`, so its `this` is one this call made.
    let ctor = body.name.ends_with(".ctor");
    for (i, &p) in body.params.iter().enumerate() {
        defs[p as usize].push(if ctor && i == 0 { Made::New } else { Made::Other });
    }
    for blk in &body.blocks {
        for st in &blk.stmts {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            defs[*l as usize].push(match rv {
                RValue::New { .. } => Made::New,
                RValue::Use(Operand::Const(Const::Undef | Const::Null)) => Made::Absent,
                RValue::Load(Place::Local(m)) => Made::Copy(*m),
                RValue::Use(o) | RValue::Cast { val: o, .. } => match o.place() {
                    Some(Place::Local(m)) => Made::Copy(*m),
                    _ => Made::Other,
                },
                _ => Made::Other,
            });
        }
        match &blk.term {
            Term::Call { dest: Some(Place::Local(l)), func: Callee::Static(name), .. }
                if fresh.contains(name.trim_start_matches('@')) =>
            {
                defs[*l as usize].push(Made::New);
            }
            Term::Call { dest: Some(Place::Local(l)), .. } | Term::Await { dest: Some(Place::Local(l)), .. } => {
                defs[*l as usize].push(Made::Other);
            }
            _ => {}
        }
    }
    defs
}

/// The locals that only ever hold an object this call made, or nothing.
///
/// Assumed of every local at first and taken back from any with another
/// source, so a copy of a copy of a `new` stays one however the copies cycle.
fn made_here(body: &Body, fresh: &HashSet<String>) -> Vec<bool> {
    let defs = made_defs(body, fresh);
    let mut made: Vec<bool> = defs.iter().map(|ds| ds.iter().any(|d| matches!(d, Made::New | Made::Copy(_)))).collect();
    let mut changed = true;
    while changed {
        changed = false;
        for (l, ds) in defs.iter().enumerate() {
            if !made[l] {
                continue;
            }
            let ok = ds.iter().all(|d| match *d {
                Made::New | Made::Absent => true,
                Made::Copy(m) => made[m as usize],
                Made::Other => false,
            });
            if !ok {
                made[l] = false;
                changed = true;
            }
        }
    }
    made
}

/// The bodies whose every answer is an object the call made, which is a
/// factory: `newLiteralType` answers the `new LiteralType()` it built. The
/// greatest such set, so two factories answering each other's results are
/// both factories.
fn fresh_makers(bodies: &[Body]) -> HashSet<String> {
    let mut fresh: HashSet<String> = bodies
        .iter()
        .filter(|b| !b.is_async && !b.is_generator && b.coroutine.is_none())
        .filter(|b| b.blocks.iter().any(|blk| matches!(blk.term, Term::Return(Some(_)))))
        .map(|b| b.name.clone())
        .collect();
    let mut changed = true;
    while changed {
        changed = false;
        for b in bodies {
            if !fresh.contains(&b.name) {
                continue;
            }
            let made = made_here(b, &fresh);
            let ok = b.blocks.iter().all(|blk| match &blk.term {
                Term::Return(Some(o)) => o.local().is_some_and(|l| made[l as usize]),
                Term::Return(None) => false,
                _ => true,
            });
            if !ok {
                fresh.remove(&b.name);
                changed = true;
            }
        }
    }
    fresh
}

/// What a body does itself, and the bodies it calls.
struct Direct {
    own: Summary,
    calls: Vec<String>,
    /// Calls through a function value or suspends, either of which runs
    /// whatever code the program has.
    reaches_any: bool,
    /// Directly writes a global/cell, throws, calls a non-PURE/READONLY runtime
    /// or native helper, touches NAPI/FFI/unknown, or suspends.
    impure: bool,
}

impl Effects {
    pub fn elem_key(&self, elem: &Ty) -> ElemKey {
        match elem.inner() {
            Ty::Class(c) => ElemKey::Class(self.root_of(c)),
            Ty::Fn(_) => ElemKey::Function(elem.inner().clone()),
            _ => ElemKey::Other,
        }
    }

    /// A class field by the class that declares it. A field keeps its index
    /// in every class below the one declaring it, and two classes beside each
    /// other in a hierarchy hold different fields at the same index, so this
    /// names one slot where the hierarchy's root and the index named every
    /// field at that index of every subclass: a store into a `TypeExtra`
    /// ended a borrow of a `LiteralType`'s `regularType`.
    pub fn field_key(&self, owner: &FieldOwner, index: u32) -> FieldKey {
        match owner {
            FieldOwner::Class(c) => match self.declared.get(&(c.clone(), index)) {
                Some(d) => FieldKey::Class(d.clone(), index),
                None => FieldKey::Class(self.root_of(c), index),
            },
            FieldOwner::Env(_) => FieldKey::Env(index),
            _ => FieldKey::Layout(index),
        }
    }

    fn root_of(&self, class: &str) -> String {
        self.roots.get(class).cloned().unwrap_or_else(|| class.to_string())
    }

    pub fn compute(
        a: &Analysis,
        bodies: &[Body],
        witnesses: &std::collections::BTreeMap<String, WitnessTable>,
    ) -> Effects {
        let mut fx = Effects::default();
        for name in a.classes.keys() {
            let mut root = name.clone();
            for _ in 0..=a.classes.len() {
                match a.classes.get(&root).and_then(|c| c.base.clone()) {
                    Some(b) => root = b,
                    None => break,
                }
            }
            fx.roots.insert(name.clone(), root);
        }
        // Up the hierarchy while the class above holds the same field at the
        // same index, which is the class that put it there: read off the
        // layouts rather than the origins, so a field three classes up names
        // one class from every one below it.
        for (name, info) in &a.classes {
            for (i, f) in info.fields.iter().enumerate() {
                let mut by = name.clone();
                for _ in 0..=a.classes.len() {
                    let Some(base) = a.classes.get(&by).and_then(|c| c.base.clone()) else { break };
                    let holds = a.classes.get(&base).and_then(|b| b.fields.get(i)).is_some_and(|g| g.name == f.name);
                    if !holds {
                        break;
                    }
                    by = base;
                }
                fx.declared.insert((name.clone(), i as u32), by);
            }
        }
        for (class, info) in &a.classes {
            for (slot, vslot) in info.vslots.iter().enumerate() {
                let mut impls = Vec::new();
                for k in &a.class_order {
                    if !crate::infer::Infer::derives_from(a, k, class) {
                        continue;
                    }
                    let Some(sub) = a.classes.get(k) else { continue };
                    if sub.abstract_members.contains(vslot) {
                        continue;
                    }
                    if let Some(symbol) = a.slot_impl(k, vslot) {
                        impls.push(symbol.trim_start_matches('@').to_string());
                    }
                }
                // By the index a vtable is read at, which a call carries: the
                // release and the finaliser are slots zero and one.
                fx.slots.insert((class.clone(), slot as u32 + 2), impls);
            }
        }
        let names: HashSet<&str> = bodies.iter().map(|b| b.name.as_str()).collect();
        if !witnesses.is_empty() {
            let mut by_view: HashMap<u32, Vec<&WitnessTable>> = HashMap::default();
            let mut opaque_all_views: HashSet<u32> = HashSet::default();
            for table in witnesses.values() {
                match table.view {
                    Some(view) => by_view.entry(view).or_default().push(table),
                    None => {
                        for (slot, entry) in table.entries.iter().chain(&table.properties).enumerate() {
                            if entry.is_some() {
                                opaque_all_views.insert(slot as u32);
                            }
                        }
                    }
                }
            }
            for (view, tables) in by_view {
                if tables.iter().any(|t| matches!(t.receiver.inner(), Ty::Unknown | Ty::Any)) {
                    continue;
                }
                let max_slots = tables
                    .iter()
                    .map(|t| t.entries.len() + t.properties.len())
                    .max()
                    .unwrap_or(0);
                for slot in 0..max_slots {
                    let slot_u32 = slot as u32;
                    if opaque_all_views.contains(&slot_u32) {
                        continue;
                    }
                    let mut list: Vec<String> = Vec::new();
                    let mut opaque = false;
                    for table in &tables {
                        let total_len = table.entries.len() + table.properties.len();
                        if slot >= total_len {
                            opaque = true;
                            break;
                        }
                        let entry = if slot < table.entries.len() {
                            table.entries[slot].as_deref()
                        } else {
                            table.properties[slot - table.entries.len()].as_deref()
                        };
                        if let Some(fn_name) = entry {
                            let bare = fn_name.trim_start_matches('@');
                            if !names.contains(bare)
                                && !bare.strip_suffix(".thunk").is_some_and(|f| names.contains(f))
                                && !emitted_alone(bare)
                            {
                                opaque = true;
                                break;
                            }
                            list.push(bare.to_string());
                        }
                    }
                    if !opaque && !list.is_empty() {
                        list.sort_unstable();
                        list.dedup();
                        fx.bound_slots.insert((view, slot_u32), list);
                    }
                }
            }
        }
        fx.fresh = fresh_makers(bodies);
        let direct: Vec<Direct> = bodies.iter().map(|body| fx.direct(body)).collect();
        // Everything every body does itself; what each calls is one of them.
        // A runtime helper that runs program code has its program code in
        // here already, and its own work on what it was handed in the body
        // that called it.
        let mut universe = Summary::default();
        for d in &direct {
            universe.join(&d.own);
            // A symbol with no body here does what nothing here can see.
            let unseen = d.calls.iter().any(|c| {
                !names.contains(c.as_str())
                    && !c.strip_suffix(".thunk").is_some_and(|f| names.contains(f))
                    && !emitted_alone(c)
            });
            if unseen {
                universe = Summary::everything();
            }
        }
        fx.universe = universe.clone();

        let index: HashMap<&str, usize> = bodies.iter().enumerate().map(|(i, b)| (b.name.as_str(), i)).collect();
        let mut sums: Vec<Summary> = direct
            .iter()
            .map(|d| {
                let mut s = d.own.clone();
                if d.reaches_any {
                    s.join(&universe);
                }
                s
            })
            .collect();
        // Who calls each body, so a summary that grew reaches its callers.
        let mut callers: Vec<Vec<usize>> = vec![Vec::new(); bodies.len()];
        for (i, d) in direct.iter().enumerate() {
            for callee in &d.calls {
                match index.get(callee.as_str()).or_else(|| callee.strip_suffix(".thunk").and_then(|f| index.get(f))) {
                    Some(&j) => callers[j].push(i),
                    None if emitted_alone(callee) => {}
                    // A symbol with no body here is nothing the analysis can see.
                    None => sums[i] = Summary::everything(),
                }
            }
        }
        let mut work: Vec<usize> = (0..bodies.len()).collect();
        let mut queued = vec![true; bodies.len()];
        while let Some(j) = work.pop() {
            queued[j] = false;
            let grown = sums[j].clone();
            for &i in &callers[j] {
                if sums[i].join(&grown) && !queued[i] {
                    queued[i] = true;
                    work.push(i);
                }
            }
        }
        let mut impure: Vec<bool> = direct
            .iter()
            .enumerate()
            .map(|(i, d)| d.impure || sums[i].all || !sums[i].effects.is_empty())
            .collect();
        for (i, d) in direct.iter().enumerate() {
            if impure[i] {
                continue;
            }
            for callee in &d.calls {
                let found = index
                    .get(callee.as_str())
                    .or_else(|| callee.strip_suffix(".thunk").and_then(|f| index.get(f)));
                if found.is_none() && !emitted_pure(callee) {
                    impure[i] = true;
                    break;
                }
            }
        }
        let mut impure_work: Vec<usize> = (0..bodies.len()).filter(|&i| impure[i]).collect();
        while let Some(j) = impure_work.pop() {
            for &i in &callers[j] {
                if !impure[i] {
                    impure[i] = true;
                    impure_work.push(i);
                }
            }
        }
        for (i, body) in bodies.iter().enumerate() {
            let s = std::mem::take(&mut sums[i]);
            if !impure[i] && !s.all && s.effects.is_empty() {
                fx.pure_readonly.insert(body.name.clone());
            }
            fx.by_name.insert(body.name.clone(), s);
        }
        let mut bound_summaries: HashMap<(u32, u32), Summary> = HashMap::default();
        for (&(view, slot), impls) in &fx.bound_slots {
            let mut s = Summary::default();
            for f in impls {
                s.join(&fx.of_name(f));
            }
            bound_summaries.insert((view, slot), s);
        }
        fx.bound_summaries = bound_summaries;
        fx
    }

    /// Whether calling `name` is provably read-only with no writes to fields,
    /// arrays, maps, view headers, globals, or cells, no throws, and no
    /// non-pure/non-readonly runtime or external side effects.
    pub fn is_pure_readonly(&self, name: &str) -> bool {
        let name = name.trim_start_matches('@');
        if self.pure_readonly.contains(name)
            || name.strip_suffix(".thunk").is_some_and(|f| self.pure_readonly.contains(f))
        {
            return true;
        }
        emitted_pure(name)
    }

    /// Whether every surviving witness target for `Callee::Bound { view, slot }`
    /// is provably pure/read-only.
    pub fn bound_is_pure_readonly(&self, view: u32, slot: u32) -> bool {
        if slot == WitnessTable::ALWAYS_NULL_SLOT {
            return true;
        }
        self.bound_slots
            .get(&(view, slot))
            .is_some_and(|impls| impls.iter().all(|f| self.is_pure_readonly(f)))
    }

    /// What a call does, as far as a borrow across it is concerned.
    pub fn of_call(&self, body: &Body, callee: &Callee, args: &[Operand]) -> std::borrow::Cow<'_, Summary> {
        use std::borrow::Cow;
        match callee {
            Callee::Static(name) => self.of_name(name),
            Callee::Lambda { func, .. } => self.of_name(func),
            Callee::Virtual { class, slot, .. } => match self.slots.get(&(class.clone(), *slot)) {
                Some(impls) if impls.len() == 1 => self.of_name(&impls[0]),
                Some(impls) => {
                    let mut s = Summary::default();
                    for f in impls {
                        s.join(&self.of_name(f));
                    }
                    Cow::Owned(s)
                }
                None => Cow::Owned(Summary::everything()),
            },
            Callee::Runtime(name) => {
                let (mut r, runs) = self.runtime(body, name, args);
                if runs {
                    r.join(&self.universe);
                }
                Cow::Owned(r)
            }
            Callee::Native(sig) => {
                if sig.flags.has(crate::ty::NativeFlags::PURE)
                    || sig.flags.has(crate::ty::NativeFlags::READONLY)
                {
                    Cow::Owned(Summary::default())
                } else if sig.flags.has(crate::ty::NativeFlags::NO_CALLBACKS) {
                    Cow::Owned(self.runtime_args(body, Contents::ByType, args))
                } else {
                    let mut s = self.universe.clone();
                    if !s.all {
                        s.effects.insert(Effect::ViewHeaders);
                    }
                    Cow::Owned(s)
                }
            }
            Callee::Intrinsic(..) => Cow::Owned(Summary::default()),
            Callee::Bound { view, slot, .. } => {
                if *slot == WitnessTable::ALWAYS_NULL_SLOT {
                    Cow::Owned(Summary::default())
                } else if let Some(s) = self.bound_summaries.get(&(*view, *slot)) {
                    Cow::Borrowed(s)
                } else {
                    Cow::Borrowed(&self.universe)
                }
            }
            Callee::Closure(_) => Cow::Borrowed(&self.universe),
            Callee::Foreign { .. } => Cow::Owned(Summary::everything()),
        }
    }

    fn of_name(&self, name: &str) -> std::borrow::Cow<'_, Summary> {
        use std::borrow::Cow;
        let name = name.trim_start_matches('@');
        if let Some(s) = self
            .by_name
            .get(name)
            .or_else(|| name.strip_suffix(".thunk").and_then(|f| self.by_name.get(f)))
        {
            return Cow::Borrowed(s);
        }
        Cow::Owned(if emitted_alone(name) { Summary::default() } else { Summary::everything() })
    }

    fn direct(&self, body: &Body) -> Direct {
        let made = made_here(body, &self.fresh);
        let mut own = Summary::default();
        let mut calls = Vec::new();
        let mut reaches_any = false;
        let mut suspends = false;
        let mut impure = false;
        let mut call = |own: &mut Summary, impure: &mut bool, callee: &Callee, args: &[Operand]| match callee {
            Callee::Static(name) => calls.push(name.trim_start_matches('@').to_string()),
            Callee::Lambda { func, .. } => calls.push(func.trim_start_matches('@').to_string()),
            Callee::Virtual { class, slot, .. } => match self.slots.get(&(class.clone(), *slot)) {
                Some(impls) => calls.extend(impls.iter().cloned()),
                None => {
                    *own = Summary::everything();
                    *impure = true;
                }
            },
            Callee::Bound { view, slot, .. } => {
                if *slot == WitnessTable::ALWAYS_NULL_SLOT {
                    return;
                }
                match self.bound_slots.get(&(*view, *slot)) {
                    Some(impls) => calls.extend(impls.iter().cloned()),
                    None => {
                        reaches_any = true;
                        *impure = true;
                    }
                }
            }
            Callee::Runtime(name) => {
                let (r, runs) = self.runtime(body, name, args);
                own.join(&r);
                reaches_any |= runs;
                if !crate::rt::find(name)
                    .is_some_and(|rt| rt.flags.has(crate::rt::Flag::PURE) || rt.flags.has(crate::rt::Flag::READONLY))
                {
                    *impure = true;
                }
            }
            Callee::Native(sig) => {
                if sig.flags.has(crate::ty::NativeFlags::PURE)
                    || sig.flags.has(crate::ty::NativeFlags::READONLY)
                {
                } else if sig.flags.has(crate::ty::NativeFlags::NO_CALLBACKS) {
                    own.join(&self.runtime_args(body, Contents::ByType, args));
                    *impure = true;
                } else {
                    reaches_any = true;
                    *impure = true;
                    if !own.all {
                        own.effects.insert(Effect::ViewHeaders);
                    }
                }
            }
            Callee::Intrinsic(..) => {}
            Callee::Closure(_) => {
                reaches_any = true;
                *impure = true;
            }
            Callee::Foreign { .. } => {
                *own = Summary::everything();
                *impure = true;
            }
        };
        for blk in &body.blocks {
            for st in &blk.stmts {
                match &st.kind {
                    StmtKind::Assign(place, rv) => {
                        match place {
                            Place::Index { base, .. } => {
                                impure = true;
                                if let Ty::Array(e) = body.ty_of(*base).inner() {
                                    own.effects.insert(Effect::Elements(self.elem_key(e)));
                                }
                            }
                            // A store into an object this call made takes
                            // nothing out of one a caller holds: whatever a
                            // caller borrows was read off an object that
                            // existed before the call began.
                            Place::Field { base, .. } if made[*base as usize] => {}
                            Place::Field { owner, index, .. } => {
                                own.effects.insert(Effect::Field(self.field_key(owner, *index)));
                            }
                            // A store through the slot a `Map` lookup handed back
                            // replaces the value in it.
                            Place::Cell(slot) => {
                                impure = true;
                                if let Some(map) = body.locals[*slot as usize].borrows
                                    && let Ty::Map(_, v) = body.ty_of(map).inner()
                                {
                                    own.effects.insert(Effect::MapValues(self.elem_key(v)));
                                }
                            }
                            Place::Global(_) => {
                                impure = true;
                            }
                            Place::Local(_) => {}
                        }
                        match rv {
                            RValue::Call { func, args } => call(&mut own, &mut impure, func, args),
                            RValue::NapiCall(_)
                            | RValue::NapiNew(_)
                            | RValue::NapiFrom(_)
                            | RValue::NapiInto(_) => {
                                impure = true;
                                if !own.all {
                                    own.effects.insert(Effect::ViewHeaders);
                                }
                            }
                            RValue::NapiExports(_) | RValue::NativeNew { .. } | RValue::FfiPool(_) => {
                                impure = true;
                            }
                            _ => {}
                        }
                    }
                    StmtKind::Eval(rv) => match rv {
                        RValue::Call { func, args } => call(&mut own, &mut impure, func, args),
                        RValue::NapiCall(_)
                        | RValue::NapiNew(_)
                        | RValue::NapiFrom(_)
                        | RValue::NapiInto(_) => {
                            impure = true;
                            if !own.all {
                                own.effects.insert(Effect::ViewHeaders);
                            }
                        }
                        RValue::NapiExports(_) | RValue::NativeNew { .. } | RValue::FfiPool(_) => {
                            impure = true;
                        }
                        _ => {}
                    },
                    StmtKind::Dup(_) | StmtKind::Drop(_) | StmtKind::StorageLive(_)
                    | StmtKind::StorageDead(_) => {}
                }
            }
            match &blk.term {
                Term::Call { dest, func, args, .. } => {
                    if dest.as_ref().is_some_and(|p| !matches!(p, Place::Local(_))) {
                        impure = true;
                    }
                    call(&mut own, &mut impure, func, args);
                }
                // Other code runs while this one waits.
                Term::Await { .. } | Term::Yield { .. } | Term::Park => {
                    suspends = true;
                    impure = true;
                }
                Term::Throw { .. } => {
                    impure = true;
                }
                _ => {}
            }
        }
        let reaches_any = reaches_any || suspends;
        let impure = impure || own.all || !own.effects.is_empty() || reaches_any;
        Direct { own, calls, reaches_any, impure }
    }

    /// A runtime helper: nothing for a lookup or a pure one, and otherwise
    /// what it may do to what it is handed. An array and a `Map` are the
    /// containers a borrow here is read out of that a helper is handed; a
    /// closure means the program's own code runs, and an object is something a
    /// helper may write through.
    ///
    /// The flag beside it says whether the helper may run the program's own
    /// code before it returns, whose effects are the program's and not the
    /// helper's: a caller joins `universe` for it.
    fn runtime(&self, body: &Body, name: &str, args: &[Operand]) -> (Summary, bool) {
        let Some(r) = crate::rt::find(name) else { return (Summary::everything(), false) };
        let (mut s, runs) = if r.flags.has(crate::rt::Flag::PURE) || r.flags.has(crate::rt::Flag::READONLY) {
            (Summary::default(), false)
        } else {
            match r.own.contents {
                Contents::Untouched => (Summary::default(), false),
                Contents::Runs => (Summary::default(), true),
                Contents::SortsBy => {
                    let mut s = Summary::default();
                    for arg in args {
                        if let Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) = arg
                            && let Ty::Array(e) = body.ty_of(*l).inner()
                        {
                            s.effects.insert(Effect::Elements(self.elem_key(e)));
                        }
                    }
                    (s, true)
                }
                Contents::ByType | Contents::AddsElements | Contents::AddsValues | Contents::WritesValues => {
                    if !crate::rt::holds_no_program_code(name) {
                        (Summary::everything(), false)
                    } else {
                        (self.runtime_args(body, r.own.contents, args), false)
                    }
                }
            }
        };
        if !s.all && !runtime_preserves_view_headers(name, r) {
            s.effects.insert(Effect::ViewHeaders);
        }
        (s, runs)
    }

    fn runtime_args(&self, body: &Body, contents: Contents, args: &[Operand]) -> Summary {
        let mut s = Summary::default();
        let writes_map = contents == Contents::WritesValues;
        for arg in args {
            let ty = match arg {
                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => body.ty_of(*l),
                // A function named as a value is one the helper may call.
                Operand::Const(Const::FnRef(_) | Const::Global(_)) => return Summary::everything(),
                _ => continue,
            };
            match ty.inner() {
                Ty::Array(e) => {
                    if contents != Contents::AddsElements {
                        s.effects.insert(Effect::Elements(self.elem_key(e)));
                    }
                }
                Ty::Map(_, v) | Ty::Dict(v) => {
                    if writes_map {
                        s.effects.insert(Effect::MapValues(self.elem_key(v)));
                    } else if contents != Contents::AddsValues {
                        return Summary::everything();
                    }
                }
                // What a table writer stores it holds a reference to and
                // writes nothing through.
                _ if writes_map => {}
                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Num | Ty::NumSet(_) | Ty::Bool | Ty::BoolLit(_)
                | Ty::BigInt | Ty::Undef | Ty::Null | Ty::Void => {}
                // Bytes hold no reference to anything counted, so writing,
                // viewing or detaching them takes nothing out of a container.
                Ty::TypedArray(_) | Ty::ArrayBuffer | Ty::SharedArrayBuffer | Ty::NativeHandle => {}
                // A closure handed to a helper that runs no program code is
                // a value it compares, counts or stores, never one it calls.
                Ty::Fn(_) => {}
                _ => return Summary::everything(),
            }
        }
        s
    }
}
