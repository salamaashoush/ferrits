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
use crate::mir::{Body, Callee, Const, FieldOwner, LocalId, Operand, Place, RValue, StmtKind, Term};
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

/// Runtime helpers that may be handed an array and never take an element out
/// of it: they read it, copy it or add to it.
const KEEPS_ELEMENTS: &[&str] = &[
    "ts_array_push_slot",
    "ts_array_insert_slot",
    "ts_array_ensure",
    "ts_array_reserve",
    "ts_array_join",
    "ts_array_slice",
    "ts_array_concat",
    "ts_array_index_of",
    "ts_array_includes",
    "ts_array_dup",
    "ts_array_lend",
    "ts_array_own_rest",
    "ts_iter_new",
];

/// Runtime helpers that write nothing a program's container or field holds
/// and run none of its code before they return: they compare, read, print,
/// make something new, or schedule work for later.
const TOUCHES_NOTHING: &[&str] = &[
    "ts_closure_identity",
    "ts_sum_eq_str",
    "ts_symbol_to_string",
    "ts_fn_name",
    "ts_signal_reason",
    "ts_signal_aborted",
    "ts_signal_add_abort",
    "ts_argv",
    "ts_log_begin",
    "ts_log_str",
    "ts_log_end",
    "ts_emit_warning",
    "ts_queue_microtask",
    "ts_promise_closure",
    "ts_promise_resolved_obj",
    "ts_promise_rejected",
    "ts_spawn_reaction",
    "ts_event_new",
    // An `unknown` read back as the array it holds, counted once more. Only
    // an array made for `unknown` slots comes back; any other refuses.
    "ts_unknown_array",
];

/// Runtime helpers whose only effect on what a program holds is the program's
/// own code they run before returning: an executor, a getter, another task.
const RUNS_PROGRAM_CODE: &[&str] = &[
    "ts_promise_new_of",
    "ts_map_property_get",
    "ts_task_park",
    "ts_await_value",
    "ts_await_ready",
];

/// Runtime helpers that may be handed a `Map` and never replace or remove a
/// value in it: they walk it, list it, or refuse a read the table cannot answer.
const KEEPS_MAP_VALUES: &[&str] = &[
    "ts_map_walk_open",
    "ts_map_walk_close",
    "ts_map_keys",
    "ts_map_values",
    "ts_map_own_names",
    "ts_map_iter_values",
    "ts_map_iter_keys",
    "ts_map_missed_str",
    "ts_map_whole",
    "ts_map_dup",
];

/// And the ones that do, which is every write: a new value in a slot gives up
/// the old one.
const WRITES_MAP_VALUES: &[&str] = &[
    "ts_map_set_value",
    "ts_map_set_int",
    "ts_map_set_f64",
    "ts_map_set_str",
    "ts_map_set_str_unknown",
    "ts_map_insert",
    "ts_map_delete",
    "ts_map_clear",
    "ts_map_extend",
    "ts_map_poison_str",
    "ts_map_narrow_values",
];

/// The functions the emitter writes with no body here that take nothing out of
/// any container: a constructor it writes, which only fills in the object
/// being built, a regular expression's matcher and the string index helper,
/// which read a string. A thunk is the function it wraps, found by name.
fn emitted_alone(name: &str) -> bool {
    name.ends_with(".ctor") || name.starts_with("ts.re.") || name.starts_with("ts.str.index.")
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
            _ => FieldKey::Layout(index),
        }
    }

    fn root_of(&self, class: &str) -> String {
        self.roots.get(class).cloned().unwrap_or_else(|| class.to_string())
    }

    pub fn compute(a: &Analysis, bodies: &[Body]) -> Effects {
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
                    if let Some(sig) = a.slot_sig(k, vslot) {
                        impls.push(sig.ll_name.trim_start_matches('@').to_string());
                    }
                }
                // By the index a vtable is read at, which a call carries: the
                // release and the finaliser are slots zero and one.
                fx.slots.insert((class.clone(), slot as u32 + 2), impls);
            }
        }
        fx.fresh = fresh_makers(bodies);
        let direct: Vec<Direct> = bodies.iter().map(|body| fx.direct(body)).collect();
        // Everything every body does itself; what each calls is one of them.
        // A runtime helper that runs program code has its program code in
        // here already, and its own work on what it was handed in the body
        // that called it.
        let names: HashSet<&str> = bodies.iter().map(|b| b.name.as_str()).collect();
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
        for (i, body) in bodies.iter().enumerate() {
            fx.by_name.insert(body.name.clone(), std::mem::take(&mut sums[i]));
        }
        fx
    }

    /// What a call does, as far as a borrow across it is concerned.
    pub fn of_call(&self, body: &Body, callee: &Callee, args: &[Operand]) -> Summary {
        match callee {
            Callee::Static(name) => self.of_name(name),
            Callee::Lambda { func, .. } => self.of_name(func),
            Callee::Virtual { class, slot, .. } => match self.slots.get(&(class.clone(), *slot)) {
                Some(impls) => {
                    let mut s = Summary::default();
                    for f in impls {
                        s.join(&self.of_name(f));
                    }
                    s
                }
                None => Summary::everything(),
            },
            Callee::Runtime(name) => {
                let (mut r, runs) = self.runtime(body, name, args);
                if runs {
                    r.join(&self.universe);
                }
                r
            }
            Callee::Intrinsic(..) => Summary::default(),
            Callee::Closure(_) | Callee::Bound { .. } => self.universe.clone(),
            Callee::Foreign { .. } => Summary::everything(),
        }
    }

    fn of_name(&self, name: &str) -> Summary {
        let name = name.trim_start_matches('@');
        if let Some(s) = self
            .by_name
            .get(name)
            .or_else(|| name.strip_suffix(".thunk").and_then(|f| self.by_name.get(f)))
            .or_else(|| name.strip_suffix(crate::rc::returns::SUFFIX).and_then(|f| self.by_name.get(f)))
        {
            return s.clone();
        }
        if emitted_alone(name) { Summary::default() } else { Summary::everything() }
    }

    fn direct(&self, body: &Body) -> Direct {
        let made = made_here(body, &self.fresh);
        let mut own = Summary::default();
        let mut calls = Vec::new();
        let mut reaches_any = false;
        let mut suspends = false;
        let mut call = |own: &mut Summary, callee: &Callee, args: &[Operand]| match callee {
            Callee::Static(name) => calls.push(name.trim_start_matches('@').to_string()),
            Callee::Lambda { func, .. } => calls.push(func.trim_start_matches('@').to_string()),
            Callee::Virtual { class, slot, .. } => match self.slots.get(&(class.clone(), *slot)) {
                Some(impls) => calls.extend(impls.iter().cloned()),
                None => *own = Summary::everything(),
            },
            Callee::Runtime(name) => {
                let (r, runs) = self.runtime(body, name, args);
                own.join(&r);
                reaches_any |= runs;
            }
            Callee::Intrinsic(..) => {}
            Callee::Closure(_) | Callee::Bound { .. } => reaches_any = true,
            Callee::Foreign { .. } => *own = Summary::everything(),
        };
        for blk in &body.blocks {
            for st in &blk.stmts {
                match &st.kind {
                    StmtKind::Assign(place, rv) => {
                        match place {
                            Place::Index { base, .. } => {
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
                                if let Some(map) = body.locals[*slot as usize].borrows
                                    && let Ty::Map(_, v) = body.ty_of(map).inner()
                                {
                                    own.effects.insert(Effect::MapValues(self.elem_key(v)));
                                }
                            }
                            _ => {}
                        }
                        if let RValue::Call { func, args } = rv {
                            call(&mut own, func, args);
                        }
                    }
                    StmtKind::Eval(RValue::Call { func, args }) => call(&mut own, func, args),
                    StmtKind::Eval(_) | StmtKind::Dup(_) | StmtKind::Drop(_) | StmtKind::StorageLive(_)
                    | StmtKind::StorageDead(_) => {}
                }
            }
            match &blk.term {
                Term::Call { func, args, .. } => call(&mut own, func, args),
                // Other code runs while this one waits.
                Term::Await { .. } | Term::Yield { .. } | Term::Park => suspends = true,
                _ => {}
            }
        }
        Direct { own, calls, reaches_any: reaches_any || suspends }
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
        if r.flags.has(crate::rt::Flag::PURE) || r.flags.has(crate::rt::Flag::READONLY) {
            return (Summary::default(), false);
        }
        if TOUCHES_NOTHING.contains(&name) {
            return (Summary::default(), false);
        }
        if RUNS_PROGRAM_CODE.contains(&name) {
            return (Summary::default(), true);
        }
        if name == "ts_array_sort_by" {
            let mut s = Summary::default();
            for arg in args {
                if let Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) = arg
                    && let Ty::Array(e) = body.ty_of(*l).inner()
                {
                    s.effects.insert(Effect::Elements(self.elem_key(e)));
                }
            }
            return (s, true);
        }
        if !crate::rt::holds_no_program_code(name) {
            return (Summary::everything(), false);
        }
        (self.runtime_args(body, name, args), false)
    }

    fn runtime_args(&self, body: &Body, name: &str, args: &[Operand]) -> Summary {
        let mut s = Summary::default();
        let writes_map = WRITES_MAP_VALUES.contains(&name);
        for arg in args {
            let ty = match arg {
                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => body.ty_of(*l),
                // A function named as a value is one the helper may call.
                Operand::Const(Const::FnRef(_) | Const::Global(_)) => return Summary::everything(),
                _ => continue,
            };
            match ty.inner() {
                Ty::Array(e) => {
                    if !KEEPS_ELEMENTS.contains(&name) {
                        s.effects.insert(Effect::Elements(self.elem_key(e)));
                    }
                }
                Ty::Map(_, v) | Ty::Dict(v) => {
                    if writes_map {
                        s.effects.insert(Effect::MapValues(self.elem_key(v)));
                    } else if !KEEPS_MAP_VALUES.contains(&name) {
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
                Ty::TypedArray(_) | Ty::ArrayBuffer | Ty::SharedArrayBuffer => {}
                // A closure handed to a helper that runs no program code is
                // a value it compares, counts or stores, never one it calls.
                Ty::Fn(_) => {}
                _ => return Summary::everything(),
            }
        }
        s
    }
}
