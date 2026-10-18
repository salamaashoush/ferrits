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
use crate::mir::{Body, Callee, Const, FieldOwner, Operand, Place, RValue, StmtKind, Term};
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
    "ts_iter_new",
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

/// What a body does itself, and the bodies it calls.
struct Direct {
    own: Summary,
    calls: Vec<String>,
}

impl Effects {
    pub fn elem_key(&self, elem: &Ty) -> ElemKey {
        match elem.inner() {
            Ty::Class(c) => ElemKey::Class(self.root_of(c)),
            _ => ElemKey::Other,
        }
    }

    pub fn field_key(&self, owner: &FieldOwner, index: u32) -> FieldKey {
        match owner {
            FieldOwner::Class(c) => FieldKey::Class(self.root_of(c), index),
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
        let direct: Vec<Direct> = bodies.iter().map(|body| fx.direct(body)).collect();
        let index: HashMap<&str, usize> = bodies.iter().enumerate().map(|(i, b)| (b.name.as_str(), i)).collect();
        let mut sums: Vec<Summary> = direct.iter().map(|d| d.own.clone()).collect();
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
            Callee::Runtime(name) => self.runtime(body, name, args),
            Callee::Intrinsic(..) => Summary::default(),
            Callee::Closure(_) | Callee::Bound { .. } | Callee::Foreign { .. } => Summary::everything(),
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
        let mut own = Summary::default();
        let mut calls = Vec::new();
        let mut call = |own: &mut Summary, callee: &Callee, args: &[Operand]| match callee {
            Callee::Static(name) => calls.push(name.trim_start_matches('@').to_string()),
            Callee::Lambda { func, .. } => calls.push(func.trim_start_matches('@').to_string()),
            Callee::Virtual { class, slot, .. } => match self.slots.get(&(class.clone(), *slot)) {
                Some(impls) => calls.extend(impls.iter().cloned()),
                None => *own = Summary::everything(),
            },
            Callee::Runtime(name) => {
                own.join(&self.runtime(body, name, args));
            }
            Callee::Intrinsic(..) => {}
            Callee::Closure(_) | Callee::Bound { .. } | Callee::Foreign { .. } => *own = Summary::everything(),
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
                Term::Await { .. } | Term::Yield { .. } | Term::Park => own = Summary::everything(),
                _ => {}
            }
        }
        Direct { own, calls }
    }

    /// A runtime helper: nothing for a lookup or a pure one, and otherwise
    /// what it may do to what it is handed. An array and a `Map` are the
    /// containers a borrow here is read out of that a helper is handed; a
    /// closure means the program's own code runs, and an object is something a
    /// helper may write through.
    fn runtime(&self, body: &Body, name: &str, args: &[Operand]) -> Summary {
        let Some(r) = crate::rt::find(name) else { return Summary::everything() };
        if r.flags.has(crate::rt::Flag::PURE) || r.flags.has(crate::rt::Flag::READONLY) {
            return Summary::default();
        }
        if !crate::rt::holds_no_program_code(name) {
            return Summary::everything();
        }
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
                _ => return Summary::everything(),
            }
        }
        s
    }
}
