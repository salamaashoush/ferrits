//! Type checking and representation selection.
//!
//! Two things happen here. First a source-order walk assigns every expression a
//! `Ty` (what `tsc` would say) and reports type errors. Then a demotion
//! fixpoint decides, for every `number`-typed variable, parameter, return value
//! and field, whether it is held as `i64` or `double`.
//!
//! The fixpoint starts optimistic: everything is `Int`. Any construct that can
//! produce a non-integral value (`/`, a float literal, `Math.sqrt`) demotes its
//! destination to `F64`, and demotion propagates through assignments, calls and
//! returns until nothing changes. Demotion is monotone, so it terminates.
//!
//! A third walk marks array accesses whose bounds check is provably redundant
//! and records the loop shape that proves it.

use std::sync::Arc;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use oxc_ast::ast::*;
use oxc_semantic::Semantic;
use oxc_span::{GetSpan, Span};
use oxc_syntax::node::NodeId;
use oxc_syntax::operator::{
    AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator,
};
use oxc_syntax::symbol::SymbolId;

use crate::loader::{Dep, FileId, Graph};
use crate::mir::FieldOwner;
use crate::ty::{Nullish, Repr, Ty};

mod util;
pub mod decl;
mod generic;
mod regex;
pub mod check;
mod call;
pub(crate) use call::{asserted_keyed, asserted_member, same_receiver};
mod expr;
mod element;
pub use expr::class_constructed;
pub use expr::well_known_iteration;
mod repr;
mod bce;
mod closure;
mod pgbind;
mod ports;
mod pgsql;
mod sql;
pub mod extend;
mod fill;
use fill::Empty;
mod expando;
pub(crate) mod proto;
mod keylog;
pub mod probe;
mod lower;

// The pass files are where these live now; the crate has always named them
// `infer::x`, so the module tree is not what callers see.
pub use call::compression_format;
pub use ports::{copyable, crossable, crossable_pointer, port_property};
pub(crate) use util::max_errors;
pub use closure::{LamBody, lambda_reads_receiver, static_element_reads_this};
pub use call::{settled, written_name, written_object, written_prop};
pub use sql::{Cell, SqlColumn};
pub use decl::{ASYNC_ITERATOR, DISPOSE, ITERATOR, TO_PRIMITIVE, field_name, iteration_receiver, symbol_spelling, well_known_symbol, well_known_symbol_of, symbol_for_key, is_symbol_new, cast_to_any, define_property_call, is_integral, is_param_property, prop_name, symbolic};
pub use call::shown_key;
pub use expr::MATH_INTEGRAL;

/// Hidden field name storing the per-instance prototype object for multi-call
/// factory constructors (`F.prototype = Proto` inside a factory function).
pub const INSTANCE_PROTO_FIELD: &str = "@@instance_proto";

pub(crate) fn tag_literal_matching(ty: &Ty, numeric: bool) -> Option<String> {
    match (numeric, ty) {
        (true, Ty::NumSet(ns)) if ns.len() == 1 => Some(ns[0].to_string()),
        (false, Ty::StrLit(s)) => Some(s.clone()),
        _ => None,
    }
}

pub struct Error {
    pub file: FileId,
    pub span: Span,
    pub msg: String,
    /// The line of this compiler that raised it.
    ///
    /// A message names what the program wrote and two programs never write
    /// the same thing, so messages do not count: `expected A, found B` is one
    /// rule however many types it is said about. The line that said it is
    /// the rule, and `cargo gate refusals` counts by it across programs.
    pub origin: &'static std::panic::Location<'static>,
}

impl Error {
    #[track_caller]
    pub fn new(file: FileId, span: Span, msg: impl Into<String>) -> Self {
        Self { file, span, msg: msg.into(), origin: std::panic::Location::caller() }
    }
}

/// Report a compiler diagnostic with source location (and compiler origin
/// under `FERRITS_TRACK_DIAGNOSTICS`).
pub fn report(graph: &crate::loader::Graph<'_>, e: &Error) {
    let Some(u) = graph.units.get(e.file as usize) else {
        eprintln!("ferrits: {}", e.msg);
        return;
    };
    let (line, col) = line_col(u.source, e.span.start as usize);
    eprintln!("{}:{line}:{col}: error: {}", u.display(), e.msg);
    eprintln!("  {}", u.source.lines().nth(line - 1).unwrap_or("").trim_end());
    // The line of this compiler that raised it, which is `rustc`'s
    // `-Z track-diagnostics`: for whoever is working on the compiler, and
    // for `cargo gate refusals`, which counts programs by it.
    if std::env::var_os("FERRITS_TRACK_DIAGNOSTICS").is_some() {
        eprintln!("  raised at {}:{}", e.origin.file(), e.origin.line());
    }
}

pub fn line_col(src: &str, offset: usize) -> (usize, usize) {
    let mut line = 1;
    let mut col = 1;
    for (i, ch) in src.char_indices() {
        if i >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

/// A user-written type guard: `function isStr(v: unknown): v is string`.
///
/// The call answers a `boolean` and the annotation says what a `true` proves,
/// which is what `typeof` says for the six words it knows and nothing could
/// say for anything else. `asserts` is the other half of the same annotation:
/// there the call answers nothing and what it proves holds from the statement
/// on rather than on a branch.
#[derive(Clone, PartialEq, Debug)]
pub struct Predicate {
    /// Which parameter it is about, by position: the name in the annotation is
    /// resolved against the parameter list where the signature is built, so
    /// nothing downstream has to match names.
    pub param: usize,
    pub ty: Ty,
    pub asserts: bool,
    /// `asserts v` with no type at all, which asserts only that the value is
    /// there. `ty` says nothing for one of these.
    pub bare: bool,
    /// `this is T` rather than `v is T`: what it proves is about the receiver
    /// of the call and not about an argument, so `param` names nothing.
    pub on_this: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ArgumentsUse {
    #[default]
    None,
    LengthOnly,
    Full,
}

#[derive(Clone)]
pub struct FnSig {
    pub function_kind: crate::ty::FunctionKind,
    pub ll_name: String,
    pub reads_arguments: bool,
    pub arguments_length_only: bool,
    /// Parameters before the first one with a default.
    pub min_args: usize,
    /// The last parameter is `...rest: T[]`, so every argument past the fixed
    /// ones is packed into an array at the call site. That array is what
    /// JavaScript builds too, so it is the cost of writing a rest parameter
    /// rather than a cost this compiler adds.
    pub rest: bool,
    /// The body runs as a coroutine and the callable returns a promise.
    pub is_async: bool,
    /// The body is a state machine driven by `next()` and the callable returns
    /// a generator. What `yield` hands over is `yields`, what its `return`
    /// hands back is `ret`, and what a `yield` reads of `next(v)` is `sent`.
    pub is_generator: bool,
    pub yields: Ty,
    pub sent: Ty,
    pub params: Vec<Ty>,
    pub ret: Ty,
    pub param_repr: Vec<Repr>,
    pub ret_repr: Repr,
    /// What a `true` from this call proves, where the return type says so.
    pub predicate: Option<Predicate>,
    /// The members the program assigns to the function where it is declared,
    /// which its value carries: `g.label = "x"` beside `function g`.
    pub properties: Option<u32>,
    /// What a `this` parameter declares the receiver as. The entry takes it
    /// ahead of the parameters, and the function is reached as a value
    /// only: `tsc` refuses a call that hands it no object.
    pub receiver: Option<Ty>,
}

impl FnSig {
    pub fn arguments_use(&self) -> ArgumentsUse {
        if !self.reads_arguments {
            ArgumentsUse::None
        } else if self.arguments_length_only {
            ArgumentsUse::LengthOnly
        } else {
            ArgumentsUse::Full
        }
    }

    pub fn with_argument_tail(mut self) -> Self {
        let args_use = self.arguments_use();
        self.rest = argument_tail(&mut self.params, self.rest, args_use);
        self.param_repr.resize(self.params.len(), Repr::Int);
        self
    }

    pub fn takes_argc(&self) -> bool {
        self.reads_arguments || self.min_args < self.params.len() - usize::from(self.rest)
    }

    pub fn call_result(&self) -> Ty {
        if self.is_generator {
            return if self.is_async {
                Ty::AsyncGen(Arc::new(self.yields.clone()))
            } else {
                Ty::Gen(Arc::new(self.yields.clone()), Arc::new(self.ret.clone()), Arc::new(self.sent.clone()))
            };
        }
        if self.is_async {
            return Ty::Promise(Arc::new(self.ret.clone()));
        }
        self.ret.clone()
    }

    /// The type a value of this function has.
    ///
    /// `rest` travels with it, or a function read as a value loses that its
    /// last parameter packs what is left: `const f = g` on a
    /// `g(...parts: string[])` answered a type taking one `string[]`, and
    /// `f("a", "b")` was two arguments too many. It is inside `FnTy`'s
    /// comparisons, so the two spellings stay one type and one ABI.
    ///
    /// `min_args` travels with it too. Every closure entry takes the count the
    /// caller wrote as its last parameter, so a call through one may leave a
    /// defaulted parameter off and the body still applies the default:
    /// `const d = f; d("x")` on an `f(a, b = "D")` was refused for taking too
    /// few, because there was no count and the zero the call site padded with
    /// would have been read as a string.
    pub fn as_value(&self) -> crate::ty::FnTy {
        let mut value = crate::ty::FnTy::with_rest(
            self.params.clone(),
            self.call_result(),
            self.min_args,
            self.rest,
        );
        value.properties = self.properties;
        value.this_param = self.receiver.clone().map(Arc::new);
        value
    }
}

#[derive(Clone)]
pub enum IndexKey {
    Named(String),
    Set(Vec<String>),
    /// A `string` reading an object literal's type, which `tsc` answers with
    /// every field's value or `undefined`: the names are the layout's own.
    Fields(Vec<String>),
}

pub(super) fn argument_tail(params: &mut Vec<Ty>, rest: bool, args_use: ArgumentsUse) -> bool {
    let needs_tail = args_use == ArgumentsUse::Full;
    if needs_tail && !rest {
        params.push(Ty::Array(Arc::new(Ty::Any)));
    }
    rest || needs_tail
}

/// One signature of an overload set: what a call site may write.
/// One instantiation of an extension, in the order it was made.
#[derive(Clone)]
pub struct ExtInstance {
    pub key: String,
    pub surface: String,
    pub name: String,
    pub recv: Ty,
    /// The member's own type arguments, empty for the ordinary case.
    pub margs: Vec<Ty>,
    /// Where the assignment that gives it a body was written. The builder and
    /// the representation pass each walk back to that syntax, which is what a
    /// generic function's instantiations already do.
    pub body_file: FileId,
    pub body_node: NodeId,
    /// The scope its body's node types live under.
    ///
    /// Never zero. The ordinary walks reach a body through a `function`
    /// declaration and an extension's is an assignment, so no pass finds one
    /// by accident and there is no first instantiation that could have the
    /// program's own maps: two receivers are two answers for the same nodes,
    /// which is exactly what a generic function's instantiations are.
    pub scope: u32,
}

/// A binding a program added to the global object.
#[derive(Clone)]
pub struct ExtGlobal {
    /// The module global its value lives in.
    pub slot: String,
    pub ty: Ty,
    pub repr: Repr,
}

#[derive(Clone)]
pub struct Overload {
    pub params: Vec<Ty>,
    /// Parameters before the first optional one, which is the fewest arguments
    /// this signature accepts.
    pub min_args: usize,
    /// Whether the last parameter is a rest, which takes every argument past
    /// the fixed ones.
    pub rest: bool,
    pub ret: Ty,
    pub predicate: Option<Predicate>,
}

impl Overload {
    fn arguments(&self) -> crate::ty::ArgumentTypes<'_> {
        crate::ty::ArgumentTypes { params: &self.params, min_args: self.min_args, rest: self.rest }
    }

    pub fn takes(&self, n: usize) -> bool { self.arguments().takes(n) }

    pub fn argument_type(&self, i: usize) -> Option<Ty> {
        self.arguments().argument_type(i).cloned()
    }
}

#[derive(Clone)]
pub struct Field {
    // Omission is distinct from a required field whose value admits undefined.
    pub optional: bool,
    pub name: String,
    pub ty: Ty,
    pub repr: Repr,
}

impl Field {
    /// Whether a value of the layout may be without this property: one whose
    /// type admits `undefined`, and one an asserted literal left out, which
    /// is marked optional under a type that does not.
    pub fn may_be_absent(&self) -> bool {
        self.optional
            || matches!(self.ty, Ty::Unknown | Ty::Any)
            || self.ty.nullish().is_some_and(|n| n.undef)
    }
}

/// Whether a method named `toJSON` is the one `JSON.stringify` calls: it takes
/// nothing, or the name the value is held under.
pub fn json_to_json(sig: &FnSig) -> bool {
    !sig.rest
        && sig.min_args <= 1
        && sig.params.first().is_none_or(|p| matches!(p.inner(), Ty::Str | Ty::Unknown | Ty::Any))
}

/// Whether a layout has to record which of its properties were written.
///
/// A property whose type admits `undefined` may be left out of the literal
/// that builds the object, and JavaScript lists only the ones that were put
/// there: `Object.keys({ y: 2 } as { x?: number; y: number })` is `["y"]` and
/// not `["x", "y"]`. The slot exists either way, so the slot cannot answer it.
///
/// A layout with one of those carries presence bits after its fields, one
/// bit per field in words of thirty-two, and the walks that enumerate read
/// them. A layout
/// with no such property has nothing that can be absent and pays nothing,
/// which is most of them.
///
/// Classes use family-wide presence storage so inherited fields keep their
/// offsets across the hierarchy.
pub fn tracks_presence(fields: &[Field]) -> bool {
    fields.iter().any(Field::may_be_absent)
}

/// How many words of presence bits a layout carries: one for every thirty-two
/// fields where it tracks presence at all, and none where it does not.
pub fn presence_words(fields: &[Field]) -> u32 {
    if tracks_presence(fields) { fields.len().div_ceil(32) as u32 } else { 0 }
}

/// Where a value of a layout keeps which of its `key_orders` it was made in:
/// the word after its presence words, on a layout that has more than one.
pub fn shape_order_slot(a: &Analysis, i: u32) -> Option<u32> {
    let sh = a.shapes.get(i as usize)?;
    (sh.key_orders.len() > 1).then(|| sh.fields.len() as u32 + shape_presence_words(a, i))
}

/// Where an `ordered` layout's value keeps its order, and in how many words.
///
/// One byte a property, the field's index plus one, in words of four after
/// the order slot, nought ending it.
pub fn shape_log(a: &Analysis, i: u32) -> Option<(u32, u32)> {
    let sh = a.shapes.get(i as usize).filter(|sh| sh.ordered)?;
    let slot = sh.fields.len() as u32 + shape_presence_words(a, i) + u32::from(sh.key_orders.len() > 1);
    Some((slot, log_words(sh.fields.len())))
}

/// One word at least: a layout of no fields that keeps a list is one read
/// out of a document, every key of it past its type, and the walks over the
/// list read its first word before they ask the record.
pub fn log_words(fields: usize) -> u32 {
    fields.div_ceil(4).max(1) as u32
}

/// Where an `open` layout's value keeps the properties its type does not
/// declare: one pointer after the list, to a record or to nothing.
pub fn shape_rest_slot(a: &Analysis, i: u32) -> Option<u32> {
    let sh = a.shapes.get(i as usize).filter(|sh| sh.open)?;
    let (log, words) = shape_log(a, i)?;
    debug_assert!(sh.ordered);
    Some(log + words)
}

/// Logical slot for an `open` class's overflow property record.
///
/// Physically laid out in the shared prefix right after `vtable` and
/// `presence_words` so base and derived classes read it at the same offset.
pub fn class_rest_slot(a: &Analysis, c: &str) -> Option<u32> {
    let info = a.classes.get(c).filter(|info| info.open)?;
    Some(info.fields.len() as u32 + info.presence_words)
}

/// What the slot `shape_rest_slot` names holds.
pub fn rest_ty() -> Ty {
    Ty::Dict(Arc::new(Ty::Unknown)).opt()
}

/// The same for a layout this analysis holds, with `shape_tracks_presence`'s
/// exception for a tuple.
pub fn shape_presence_words(a: &Analysis, i: u32) -> u32 {
    if !shape_tracks_presence(a, i) {
        return 0;
    }
    a.shapes.get(i as usize).map_or(0, |sh| presence_words(&sh.fields))
}

/// The same question about a layout this analysis holds, which is the one to
/// ask where the index is to hand.
///
/// A tuple is interned in the same table as a structural layout and emitted as
/// its own type, without the word: a tuple has positions rather than
/// properties and none of them can be absent. Asking the fields alone said yes
/// for `[string, number | undefined]`, so `%T.n` was two words and its release
/// handed back three.
pub fn shape_tracks_presence(a: &Analysis, i: u32) -> bool {
    if a.tuple_shape_ids.contains(&i) {
        return false;
    }
    a.shapes.get(i as usize).is_some_and(|sh| tracks_presence(&sh.fields))
}

/// One entry of a class's vtable, which is a member that a subclass can
/// replace.
///
/// A getter and a setter are as replaceable as a method and were
/// neither in the table nor asked about: `const a: A = new B()` read `a.v`
/// through `A`'s getter whatever `B` declared. The three live in three maps
/// under one name, so the kind is what tells them apart rather than a prefix
/// on the name, which a string-literal key could have collided with.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum VSlot {
    Method(String),
    Get(String),
    Set(String),
}

impl VSlot {
    pub fn name(&self) -> &str {
        match self {
            VSlot::Method(n) | VSlot::Get(n) | VSlot::Set(n) => n,
        }
    }
}

/// Target class for an ES2022 `#x in obj` private brand check.
#[derive(Clone, Debug)]
pub enum PrivateInTarget {
    Class { name: String, is_static: bool },
    Generic { file: crate::loader::FileId, decl: NodeId, is_static: bool },
}

#[derive(Clone)]
pub struct ClassInfo {
    pub presence_words: u32,
    /// Opt-in overflow record for undeclared / dynamic properties (`this[k] = v`,
    /// JS expando writes, or `[key: string]: T` index signatures). Zero bytes on
    /// closed classes.
    pub open: bool,
    /// Value type of `[key: string]: T` declared on this class (or inherited).
    pub index_value: Option<Ty>,
    pub name: String,
    pub base: Option<String>,
    pub fields: Vec<Field>,
    /// Defining class for inherited data fields; absent entries are owned here.
    pub field_origins: HashMap<String, String>,
    pub methods: HashMap<String, FnSig>,
    /// Virtual dispatch slot for each method reachable on this class,
    /// inherited slots keeping their base-class index.
    pub vslots: Vec<VSlot>,
    /// Declared with no body, so there is a signature to call through and no
    /// symbol to call. The vtable holds `null` for one and a class that still
    /// has any cannot be instantiated.
    pub abstract_members: Vec<VSlot>,
    /// Written `abstract`, which is what makes leaving one unimplemented legal.
    pub is_abstract: bool,
    /// True when the class takes part in a hierarchy, in which case objects
    /// carry a vtable pointer. A standalone class pays nothing.
    pub polymorphic: bool,
    pub getters: HashMap<String, FnSig>,
    pub setters: HashMap<String, FnSig>,
    /// Static fields, in declaration order. A static is one variable the class
    /// owns rather than a slot in an instance: a module global where the
    /// class is evaluated once, a slot of its constructor value where it is
    /// evaluated each time its function runs (`Analysis::statics_on_value`).
    /// A subclass reads the same one by walking up to whoever declared it.
    pub statics: Vec<Field>,
    /// What the program wrote onto the class's prototype after declaring
    /// it, `Object.assign(C.prototype, proto)` and `C.prototype.m = f`: a
    /// slot per name, held once per class the way a static is, read by an
    /// instance that has no member of the name itself. A closure in one
    /// takes the instance as its receiver.
    pub proto: Vec<Field>,
    /// Per-instance prototype slot `(field_index, proto_ty)` for multi-call
    /// factory constructors whose local `Proto` object is allocated per factory
    /// invocation (`F.prototype = Proto`).
    pub instance_proto: Option<(u32, Ty)>,
    /// Fields that are not enumerable: what `Object.defineProperty(this, k,
    /// { value, enumerable: false })` in the constructor put there, and
    /// `Error`'s own `message`, `name` and `cause`, which node keeps off
    /// `JSON.stringify`, `Object.keys` and a spread.
    pub hidden: HashSet<String>,
    /// Method name to the key `fns` holds its signature under, so the
    /// representation fixpoint sees a static call like any other call.
    pub static_methods: HashMap<String, String>,
    /// A static accessor's name to the key its function is held under in
    /// `fns`, the getter taking nothing and the setter the value.
    pub static_getters: HashMap<String, String>,
    pub static_setters: HashMap<String, String>,
    pub ctor: Option<Vec<Ty>>,
    pub constructor_surface: Option<crate::ty::FnTy>,
    pub ctor_repr: Vec<Repr>,
    pub ctor_min: usize,
    pub ctor_rest: bool,
    /// The constructor's `length` as JavaScript counts it: the parameters
    /// before the first with a default, a TypeScript `?` counting, and zero
    /// for a class that wrote no constructor, derived or not.
    pub ctor_length: usize,
    /// Whether `new` has a constructor function to call at all.
    ///
    /// Not the same question as `ctor.is_some()`, which is only about a
    /// declared one. A class with field initialisers and no `constructor` has
    /// a body to run and no parameters, and reading the wrong question left
    /// those initialisers uncalled: every field stayed at the zero the
    /// allocation gave it, so a string field was a null pointer.
    pub has_ctor: bool,
    pub size: u64,
    /// The runtime value the class extends where its `extends` names one,
    /// `Event` or `EventTarget`: set on that class only, and read through
    /// `Infer::native_of` by every class under it. Its instances are that
    /// value, and the fields and methods the class adds live in a block of
    /// this layout which the value owns.
    pub native: Option<Ty>,
}

/// The runtime values a program's class may extend, by the global naming each.
///
/// Each keeps a slot for what the class adds beside it and a constructor that
/// can run after the value exists (`runtime/event.c`).
pub fn native_class_base(name: &str) -> Option<Ty> {
    match name {
        "Event" => Some(Ty::Event),
        "EventTarget" => Some(Ty::EventTarget),
        _ => None,
    }
}

impl ClassInfo {
    pub fn ctor_takes_argc(&self) -> bool {
        let fixed = self.ctor.as_ref().map_or(0, Vec::len).saturating_sub(usize::from(self.ctor_rest));
        self.ctor_min < fixed
    }

    pub fn constructor_type(&self) -> crate::ty::FnTy {
        if let Some(surface) = &self.constructor_surface {
            let mut sig = surface.clone();
            sig.ret = Ty::Class(self.name.clone());
            sig.abstract_construct = self.is_abstract;
            return sig;
        }
        let mut sig = crate::ty::FnTy::with_rest(
            self.ctor.clone().unwrap_or_default(),
            Ty::Class(self.name.clone()),
            self.ctor_min,
            self.ctor_rest,
        );
        sig.construct = true;
        sig.abstract_construct = self.is_abstract;
        sig
    }

    pub fn field(&self, name: &str) -> Option<(usize, &Field)> {
        self.fields.iter().position(|f| f.name == name).map(|i| (i, &self.fields[i]))
    }

    /// Where an instance holds the function written over its method `name`.
    pub fn own_slot(&self, name: &str) -> Option<(usize, &Field)> {
        self.field(&own_slot_field(name))
    }

    /// Whether a field is an own enumerable property: what a spread and
    /// `Object.keys` list. A `#private` field is not a property at all.
    pub fn enumerable(&self, name: &str) -> bool {
        !name.starts_with('#') && !self.hidden.contains(name)
    }

    /// The same, for what `JSON.stringify` writes, which also leaves a
    /// symbol-keyed property out.
    pub fn json_field(&self, name: &str) -> bool {
        self.enumerable(name) && !name.starts_with("@@")
    }

    pub fn r#static(&self, name: &str) -> Option<&Field> {
        self.statics.iter().find(|f| f.name == name)
    }
}

/// How a static resolves for some of the classes a class value may be.
#[derive(Clone)]
pub struct StaticArm {
    /// The classes it resolves this way for, in declaration order.
    pub classes: Vec<String>,
    pub target: StaticTarget,
}

/// What a static names once the class is known.
#[derive(Clone)]
pub enum StaticTarget {
    /// A field of a class evaluated once, which is a module global.
    Global { owner: String, field: Field },
    /// A field of a class evaluated where its function runs, held in that
    /// evaluation's constructor: `hops` base constructors up from the
    /// receiver, in environment slot `slot`.
    Slot { owner: String, field: Field, hops: u32, slot: u32 },
    Getter(FnSig),
    Setter(FnSig),
    /// The key its function is under in `fns`.
    Method(String),
}

impl StaticTarget {
    fn same(&self, other: &StaticTarget) -> bool {
        match (self, other) {
            (StaticTarget::Global { owner: a, .. }, StaticTarget::Global { owner: b, .. }) => a == b,
            (
                StaticTarget::Slot { owner: a, hops: x, .. },
                StaticTarget::Slot { owner: b, hops: y, .. },
            ) => a == b && x == y,
            (StaticTarget::Getter(a), StaticTarget::Getter(b))
            | (StaticTarget::Setter(a), StaticTarget::Setter(b)) => a.ll_name == b.ll_name,
            (StaticTarget::Method(a), StaticTarget::Method(b)) => a == b,
            _ => false,
        }
    }
}

/// What `Analysis::static_member` found.
pub enum StaticMember {
    /// The class that declares it, and the field.
    Field(String, Field),
    Getter(FnSig),
    /// The key its function is under in `fns`.
    Method(String),
}

impl Analysis {
    /// The arrow field taking its instance as the receiver that `class`'s
    /// `name` is, where it is one, declared on the class or a base.
    pub fn receiver_field(&self, class: &str, name: &str) -> Option<(u32, NodeId)> {
        let ci = self.classes.get(class)?;
        let owner = ci.field_origins.get(name).map_or(class, String::as_str);
        self.receiver_fields.get(&(owner.to_string(), name.to_string())).copied()
    }

    pub(crate) fn index_union_shapes(&mut self, id: u32) {
        let Some(u) = self.unions.get(id as usize) else { return };
        for (_, o) in &u.members {
            if let FieldOwner::Shape(s) = o {
                self.union_shapes.insert(*s);
                let list = self.shape_unions.entry(*s).or_default();
                if !list.contains(&id) {
                    list.push(id);
                }
            }
        }
    }

    pub(crate) fn push_union(&mut self, u: UnionInfo) -> u32 {
        let id = self.unions.len() as u32;
        self.unions.push(u);
        self.index_union_shapes(id);
        id
    }

    pub(crate) fn index_sum_unions(&mut self, id: u32) {
        self.union_sums_indexed = true;
        let Some(s) = self.sums.get(id as usize) else { return };
        for m in &s.members {
            if let Ty::Union(v) = m {
                let list = self.union_sums.entry(*v).or_default();
                if !list.contains(&id) {
                    list.push(id);
                }
            }
        }
    }

    pub(crate) fn rebuild_union_sums(&mut self) {
        self.union_sums.clear();
        self.union_sums_indexed = true;
        for id in 0..self.sums.len() as u32 {
            self.index_sum_unions(id);
        }
    }

    /// The types a described box may carry the id of, in id order: the
    /// checker's own, then every class deriving from one of them, which is
    /// what a box made of a base-typed value resolves to as the program runs.
    pub fn described_ids(&self) -> Vec<Ty> {
        let mut ids = self.described.clone();
        let mut seen: HashSet<Ty> = ids.iter().cloned().collect();
        for ty in with_descendants(self, self.described.clone()) {
            if seen.insert(ty.clone()) {
                ids.push(ty);
            }
        }
        ids
    }

    pub fn global_name<'a>(
        &self,
        expression: &Expression<'a>,
        symbol: impl Fn(&IdentifierReference<'a>) -> Option<SymbolId>,
    ) -> Option<String> {
        if let Some(surface) = Self::global_surface(expression, |root| symbol(root).is_none()) {
            return Some(surface.to_string());
        }
        let Expression::Identifier(id) = expression.without_parentheses() else { return None };
        match symbol(id) {
            Some(symbol) => self.ns_imports.get(&symbol).cloned(),
            None if self.ext_globals.contains_key(id.name.as_str()) => None,
            None => Some(id.name.to_string()),
        }
    }

    pub fn global_surface<'a>(
        expression: &Expression<'a>,
        unbound: impl Fn(&IdentifierReference<'a>) -> bool,
    ) -> Option<&'static str> {
        let Expression::StaticMemberExpression(member) = expression.without_parentheses() else { return None };
        let Expression::Identifier(root) = member.object.without_parentheses() else { return None };
        if !matches!(root.name.as_str(), "globalThis" | "global") || !unbound(root) { return None; }
        let name = member.property.name.as_str();
        crate::api::surface_name(name).or_else(|| crate::api::namespace_root(name))
    }

    pub fn accessor_layout(&self, scope: u32, node: NodeId) -> Option<u32> {
        self.scoped_accessor_layouts.get(&(scope, node))
            .filter(|_| scope != 0)
            .or_else(|| self.accessor_layouts.get(&node))
            .copied()
    }

    pub fn index_plan(&self, scope: u32, node: NodeId) -> Option<&IndexKey> {
        self.scoped_index_key.get(&(scope, node))
            .filter(|_| scope != 0)
            .or_else(|| self.index_key.get(&node))
    }

    pub fn key_name(&self, scope: u32, node: NodeId) -> Option<&str> {
        self.scoped_key_names
            .get(&(scope, node))
            .filter(|_| scope != 0)
            .or_else(|| self.key_names.get(&node))
            .map(String::as_str)
    }

    pub fn is_conditional_spread(&self, scope: u32, node: NodeId) -> bool {
        if scope != 0 {
            self.scoped_conditional_spreads.contains(&(scope, node))
        } else {
            self.conditional_spreads.contains(&node)
        }
    }

    pub fn is_dynamic_spread(&self, scope: u32, node: NodeId) -> bool {
        if scope != 0 {
            self.scoped_dynamic_spreads.contains(&(scope, node))
        } else {
            self.dynamic_spreads.contains(&node)
        }
    }

    /// A directly named class value, shared by checking and lowering.
    /// Module exports can still be under construction during declaration
    /// inference, so the caller supplies that lookup from its current table.
    pub fn class_value<'a>(
        &self,
        expression: &'a Expression<'a>,
        file: FileId,
        symbol: impl Fn(&IdentifierReference<'a>) -> Option<SymbolId>,
        exported_class: impl Fn(&'a Expression<'a>, &str) -> Option<String>,
    ) -> Option<String> {
        match expression.without_parentheses() {
            Expression::StaticMemberExpression(member) => {
                // `globalThis.Error`, which is how a module that declares an
                // `Error` of its own still names node's: the synthesised
                // class, under the one namespace that is not a file. Only
                // the classes node keeps on the global object answer here;
                // a class of the program's own is not one of them.
                if let Expression::Identifier(namespace) = &member.object
                    && matches!(namespace.name.as_str(), "globalThis" | "global")
                    && symbol(namespace).is_none()
                {
                    let name = member.property.name.as_str();
                    let global = self.builtin_error
                        && (name == "Error"
                            || name == "AggregateError"
                            || self.synth_errors.iter().any(|s| s == name && s != decl::ERRNO_ERROR));
                    return global.then(|| name.to_string()).filter(|n| self.classes.contains_key(n));
                }
                exported_class(&member.object, member.property.name.as_str())
            }
            Expression::CallExpression(c) => self.class_inits.get(&c.node_id()).cloned(),
            Expression::Identifier(id) => {
                if let Some(class) = symbol(id).and_then(|s| self.ctor_values.get(&s)) {
                    return Some(class.clone());
                }
                // A lexical variable shadows a class or builtin of the same
                // spelling. Runtime constructor values use callable origins.
                if symbol(id).is_some_and(|symbol| self.var_ty.contains_key(&symbol)) {
                    return None;
                }
                if let Some(class) = self.class_scope.get(file as usize)?.get(id.name.as_str()) {
                    return Some(class.clone());
                }
                // A generic class named as a value is the instantiation that
                // holds its statics, which is all such a name can be asked.
                let decl = self.generic_class_decls.get(file as usize)?.get(id.name.as_str())?;
                self.static_home.get(decl).cloned()
            }
            _ => None,
        }
    }

    /// The class whose statics a class reads at its own level: itself, or
    /// for an instantiation of a generic declaration, that declaration's
    /// home.
    pub fn static_level<'k>(&'k self, class: &'k str) -> &'k str {
        self.static_level.get(class).map(String::as_str).unwrap_or(class)
    }

    /// Class methods reachable through every member of an object union.
    pub fn union_methods(&self, ty: &Ty, name: &str) -> Option<Vec<(Ty, FnSig)>> {
        let members = match ty.inner() {
            Ty::Sum(i) => self.sums.get(*i as usize)?.members.clone(),
            Ty::Union(i) => self.unions.get(*i as usize)?.members.iter().map(|(_, o)| self.member_ty(o)).collect(),
            _ => return None,
        };
        if members.is_empty() { return None; }
        members.into_iter().map(|member| {
            let Ty::Class(class) = &member else { return None };
            if !self.class_member_visible(class, name) { return None; }
            let sig = self.classes.get(class)?.methods.get(name)?.clone();
            Some((member, sig))
        }).collect()
    }

    pub fn class_member_visible(&self, class: &str, member: &str) -> bool {
        if self.class_own_members.get(class).is_some_and(|own| own.contains(member)) {
            return true;
        }
        let Some(info) = self.classes.get(class) else { return false };
        if let Some(surface) = self.class_base_signatures.get(class) {
            return match surface.ret.inner() {
                Ty::Class(base) => self.class_declares_member(base, member)
                    && self.class_member_visible(base, member),
                Ty::Shape(shape) | Ty::Iface(shape) => self.shapes[*shape as usize].field(member).is_some(),
                _ => true,
            };
        }
        if let Some(base) = &info.base
            && self.class_declares_member(base, member)
        {
            return self.class_member_visible(base, member);
        }
        true
    }

    fn class_declares_member(&self, class: &str, member: &str) -> bool {
        self.class_own_members.get(class).is_some_and(|own| own.contains(member))
            || self.classes.get(class).is_some_and(|info| {
                info.field(member).is_some() || info.methods.contains_key(member)
                    || info.getters.contains_key(member) || info.setters.contains_key(member)
            })
    }

    /// The class that declared a static, walking up the chain, because a
    /// subclass reads the one variable its base owns.
    /// A prototype slot of this class or of a base, and the class it is on.
    pub fn proto_slot(&self, class: &str, name: &str) -> Option<(String, Field)> {
        let mut queue = std::collections::VecDeque::new();
        let mut seen: HashSet<String> = HashSet::default();
        queue.push_back(class.to_string());
        while let Some(k) = queue.pop_front() {
            if !seen.insert(k.clone()) {
                continue;
            }
            let Some(ci) = self.classes.get(&k) else { continue };
            if let Some(f) = ci.proto.iter().find(|f| f.name == name) {
                return Some((k, f.clone()));
            }
            let shadowed = (ci.methods.contains_key(name)
                && !ci
                    .abstract_members
                    .iter()
                    .any(|s| matches!(s, VSlot::Method(n) if n == name)))
                || ci.getters.contains_key(name)
                || ci.setters.contains_key(name);
            if shadowed {
                continue;
            }
            if let Some(base) = &ci.base {
                queue.push_back(base.clone());
            }
            if let Some(parent) = self.proto_parents.get(&k) {
                queue.push_back(parent.clone());
            }
        }
        None
    }

    /// Every prototype-slot property name reachable from `class` via `ci.proto`,
    /// `ci.base`, and `proto_parents` (walking the same graph as `proto_slot`).
    pub fn proto_slot_names(&self, class: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut queue = std::collections::VecDeque::new();
        let mut seen: HashSet<String> = HashSet::default();
        queue.push_back(class.to_string());
        while let Some(k) = queue.pop_front() {
            if !seen.insert(k.clone()) {
                continue;
            }
            let Some(ci) = self.classes.get(&k) else { continue };
            for f in &ci.proto {
                if !f.name.starts_with('#') && !f.name.starts_with("@@") && !out.contains(&f.name) {
                    out.push(f.name.clone());
                }
            }
            if let Some(base) = &ci.base {
                queue.push_back(base.clone());
            }
            if let Some(parent) = self.proto_parents.get(&k) {
                queue.push_back(parent.clone());
            }
        }
        out
    }

    /// The global a prototype slot is held in.
    pub fn proto_global(owner: &str, name: &str) -> String {
        format!("g.{}.proto.{}", sanitise_name(owner), sanitise_name(name))
    }

    pub fn static_field(&self, class: &str, name: &str) -> Option<(String, Field)> {
        let mut cur = Some(class.to_string());
        while let Some(k) = cur {
            let ci = self.classes.get(&k)?;
            let level = self.static_level(&k);
            if let Some(f) = self.classes.get(level)?.r#static(name) {
                return Some((level.to_string(), f.clone()));
            }
            cur = ci.base.clone();
        }
        None
    }

    /// The signature a class holds for one vtable slot, from whichever of the
    /// three namespaces the slot names.
    pub fn slot_sig(&self, class: &str, slot: &VSlot) -> Option<&FnSig> {
        let ci = self.classes.get(class)?;
        match slot {
            VSlot::Method(n) => ci.methods.get(n),
            VSlot::Get(n) => ci.getters.get(n),
            VSlot::Set(n) => ci.setters.get(n),
        }
    }

    /// The symbol a call of `slot` on an instance of exactly `class` runs:
    /// the entry that asks the instance first where the class keeps a slot
    /// for a function an instance was given under the name, the body
    /// otherwise.
    pub fn slot_impl(&self, class: &str, slot: &VSlot) -> Option<String> {
        if self.needs_slot_thunk(class, slot) {
            return Some(slot_thunk_symbol(class, slot));
        }
        self.slot_impl_raw(class, slot)
    }

    /// `slot_impl` before any thunk: the class's own entry or body.
    pub fn slot_impl_raw(&self, class: &str, slot: &VSlot) -> Option<String> {
        if let VSlot::Method(m) = slot
            && self.classes.get(class).is_some_and(|ci| ci.own_slot(m).is_some())
        {
            return Some(own_entry_symbol(class, m));
        }
        self.slot_sig(class, slot).map(|s| s.ll_name.clone())
    }

    /// The highest class above `class` that has `slot` in its table, whose
    /// signature is what a call through the table is made at.
    pub fn slot_root(&self, class: &str, slot: &VSlot) -> String {
        let mut root = class.to_string();
        while let Some(base) = self.classes.get(&root).and_then(|ci| ci.base.clone()) {
            if !self.classes.get(&base).is_some_and(|ci| ci.vslots.contains(slot)) {
                break;
            }
            root = base;
        }
        root
    }

    /// What a call to `sig` answers and in which representation.
    pub fn sig_answer(sig: &FnSig) -> (Ty, Repr) {
        if sig.is_async || sig.is_generator { (sig.call_result(), Repr::F64) } else { (sig.ret.clone(), sig.ret_repr) }
    }

    /// Whether `class` answers `slot` in a type the table's own signature
    /// does not: `get flag(): boolean` over a base's `boolean | undefined`.
    /// Its entry is then a thunk that converts, so every call through the
    /// table reads one representation.
    pub fn needs_slot_thunk(&self, class: &str, slot: &VSlot) -> bool {
        if !self.classes.get(class).is_some_and(|ci| ci.polymorphic) {
            return false;
        }
        let root = self.slot_root(class, slot);
        if root == class {
            return false;
        }
        match (self.slot_sig(class, slot), self.slot_sig(&root, slot)) {
            (Some(own), Some(base)) => {
                Self::sig_answer(own) != Self::sig_answer(base)
                    || own.params != base.params
                    || own.param_repr != base.param_repr
                    || own.takes_argc() != base.takes_argc()
            }
            _ => false,
        }
    }

    pub fn static_method(&self, class: &str, name: &str) -> Option<FnSig> {
        Some(self.fns.get(&self.static_key(class, name)?)?.clone())
    }

    pub fn iterator_method(&self, class: &str, asynchronous: bool) -> Option<(&FnSig, Ty)> {
        let name = if asynchronous { ASYNC_ITERATOR } else { ITERATOR };
        let sig = self.classes.get(class)?.methods.get(name)?;
        if sig.min_args != 0 { return None; }
        let result = sig.call_result();
        let elem = match &result {
            Ty::Gen(elem, ..) | Ty::Iter(elem) if !asynchronous => (**elem).clone(),
            Ty::AsyncGen(elem) if asynchronous => (**elem).clone(),
            Ty::Class(it) => self.protocol_element(it, asynchronous)?,
            _ => return None,
        };
        Some((sig, elem))
    }

    /// What an iterator a program wrote by hand hands over: the `value` of
    /// the `IteratorResult` its `next()` answers where it is not done, and
    /// for an asynchronous one, of the promise of one.
    pub fn protocol_element(&self, class: &str, asynchronous: bool) -> Option<Ty> {
        let sig = self.classes.get(class)?.methods.get("next")?;
        if sig.min_args != 0 {
            return None;
        }
        let result = sig.call_result();
        let result = match result.inner() {
            Ty::Promise(r) if asynchronous => (**r).clone(),
            _ if asynchronous => return None,
            _ => result,
        };
        self.iterator_result_value(&result)
    }

    /// The `value` an `IteratorResult` holds in the arm that is not done:
    /// `IteratorYieldResult<T>`'s, which is the union's arm whose `done` is
    /// not the literal `true`.
    pub fn iterator_result_value(&self, result: &Ty) -> Option<Ty> {
        let members: Vec<Ty> = match result.inner() {
            Ty::Union(u) => self.unions.get(*u as usize)?.members.iter().map(|(_, o)| self.member_ty(o)).collect(),
            Ty::Sum(_) => self.tagged_members(result.inner())?,
            other => vec![other.clone()],
        };
        members.iter().find_map(|m| {
            let (Ty::Shape(i) | Ty::Iface(i)) = m else { return None };
            let shape = self.shapes.get(*i as usize)?;
            if shape.field("done").is_some_and(|(_, f)| f.ty == Ty::BoolLit(true)) {
                return None;
            }
            shape.field("value").map(|(_, f)| f.ty.clone())
        })
    }

    /// Whether a store into a value of this type may be a store into a
    /// published one, which `publish` made immutable: every layout, array,
    /// table and set a published value's type reaches, a class's subclasses
    /// included.
    /// Whether `sub` is `base` or a class below it.
    pub fn descends(&self, sub: &str, base: &str) -> bool {
        let mut cur = Some(sub.to_string());
        while let Some(k) = cur {
            if k == base {
                return true;
            }
            cur = self.classes.get(&k).and_then(|c| c.base.clone());
        }
        false
    }

    /// The subclasses whose arrays may be held as an array of `base`, which
    /// is where a store through that view has something to check.
    pub fn covariant_sources(&self, base: &str) -> Vec<String> {
        let crossed = self.covariant.read().unwrap();
        let mut out: Vec<String> = crossed
            .iter()
            .map(|(_, sub)| sub.clone())
            .filter(|sub| sub != base && self.descends(sub, base))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    pub fn publish_guarded(&self, t: &Ty) -> bool {
        if self.published.read().unwrap().is_empty() {
            return false;
        }
        let reach = self.published_reach.get_or_init(|| {
            let mut seen: HashSet<String> = HashSet::default();
            let mut queue: Vec<Ty> = self.published.read().unwrap().iter().cloned().collect();
            while let Some(t) = queue.pop() {
                let t = t.inner().clone();
                let Some(key) = publish_key(&t) else {
                    match &t {
                        Ty::Union(u) => queue.extend(self.union_arms(*u).into_iter().map(|(_, l, _)| self.member_ty(&l))),
                        Ty::Sum(_) => queue.extend(self.tagged_members(&t).unwrap_or_default()),
                        _ => {}
                    }
                    continue;
                };
                if !seen.insert(key) {
                    continue;
                }
                match &t {
                    Ty::Array(e) | Ty::Set(e) | Ty::Dict(e) => queue.push((**e).clone()),
                    Ty::Map(k, v) => {
                        queue.push((**k).clone());
                        queue.push((**v).clone());
                    }
                    Ty::Tuple(items) => queue.extend(items.iter().cloned()),
                    Ty::Shape(i) => {
                        if let Some(sh) = self.shapes.get(*i as usize) {
                            queue.extend(sh.fields.iter().map(|f| f.ty.clone()));
                        }
                    }
                    Ty::Class(c) => {
                        for d in self.class_order.iter().filter(|d| Infer::derives_from(self, d, c)) {
                            queue.push(Ty::Class(d.clone()));
                            if let Some(info) = self.classes.get(d) {
                                queue.extend(info.fields.iter().map(|f| f.ty.clone()));
                            }
                        }
                    }
                    _ => {}
                }
            }
            seen
        });
        publish_key(t.inner()).is_some_and(|k| reach.contains(&k))
    }

    /// A property attached to a callable's `properties` shape, or inherited
    /// along its constructed class's `class_base_signatures` chain.
    pub(crate) fn fn_property_member(&self, sig: &crate::ty::FnTy, name: &str) -> Option<Ty> {
        if let Some(s) = sig.properties
            && let Some(sh) = self.shapes.get(s as usize)
            && let Some(t) = sh.field(name).map(|(_, f)| f.ty.clone()).or_else(|| sh.accessed(name))
        {
            return Some(t);
        }
        if let Some(class) = class_constructed(sig) {
            let mut cur = Some(class);
            while let Some(k) = cur {
                if let Some(base_sig) = self.class_base_signatures.get(&k)
                    && let Some(s) = base_sig.properties
                    && let Some(sh) = self.shapes.get(s as usize)
                    && let Some(t) = sh.field(name).map(|(_, f)| f.ty.clone()).or_else(|| sh.accessed(name))
                {
                    return Some(t);
                }
                cur = self.classes.get(&k).and_then(|ci| ci.base.clone());
            }
        }
        None
    }

    /// What `[Symbol.iterator]()` answers on a value of the program's own: a
    /// class's method, a layout's member, or a callable object's static or
    /// attached property, callable without arguments.
    pub fn iterator_of(&self, subject: &Ty) -> Option<Ty> {
        self.iterator_of_kind(subject, false)
    }

    /// What `[Symbol.asyncIterator]()` answers on a value of the program's own:
    /// a class's method, a layout's member, or a callable object's static or
    /// attached property, callable without arguments.
    pub fn async_iterator_of(&self, subject: &Ty) -> Option<Ty> {
        self.iterator_of_kind(subject, true)
    }

    fn iterator_of_kind(&self, subject: &Ty, asynchronous: bool) -> Option<Ty> {
        let key = if asynchronous { ASYNC_ITERATOR } else { ITERATOR };
        match subject.inner() {
            Ty::Class(c) => {
                let sig = self.classes.get(c)?.methods.get(key)?;
                (sig.min_args == 0).then(|| sig.call_result())
            }
            Ty::Iface(i) | Ty::Shape(i) => match self.shapes.get(*i as usize)?.field(key)?.1.ty.inner() {
                Ty::Fn(f) if f.min_args == 0 => Some(f.ret.clone()),
                _ => None,
            },
            Ty::Fn(sig) => {
                if let Some(member) = class_constructed(sig).and_then(|c| self.static_member(&c, key)) {
                    return match member {
                        StaticMember::Method(mkey) => {
                            let s = self.fns.get(&mkey)?;
                            (s.min_args == 0).then(|| s.call_result())
                        }
                        StaticMember::Field(_, f) => match f.ty.inner() {
                            Ty::Fn(f) if f.min_args == 0 => Some(f.ret.clone()),
                            _ => None,
                        },
                        StaticMember::Getter(g) => match g.ret.inner() {
                            Ty::Fn(f) if f.min_args == 0 => Some(f.ret.clone()),
                            _ => None,
                        },
                    };
                }
                match self.fn_property_member(sig, key)?.inner() {
                    Ty::Fn(f) if f.min_args == 0 => Some(f.ret.clone()),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// How `yield*` walks a value of the program's own whose iterator is an
    /// object rather than a generator: `[Symbol.iterator]()` makes one, and
    /// `next` steps it until a step says it is done. A class's members are
    /// its methods; a layout's are its fields. `None` where either member is
    /// missing or takes an argument it cannot be called without.
    pub fn iteration_protocol(&self, subject: &Ty) -> Option<IterationProtocol> {
        let iterator = self.iterator_of(subject)?;
        let (next_params, next_rest, step) = match iterator.inner() {
            Ty::Class(c) => {
                let sig = self.classes.get(c)?.methods.get("next")?;
                (sig.params.clone(), sig.rest, sig.call_result())
            }
            Ty::Iface(i) | Ty::Shape(i) => match self.shapes.get(*i as usize)?.field("next")?.1.ty.inner() {
                Ty::Fn(f) => (f.params.clone(), f.rest, f.ret.clone()),
                _ => return None,
            },
            _ => return None,
        };
        let variants = self
            .layout_members(step.inner())
            .or_else(|| self.tagged_members(step.inner()))
            .unwrap_or_else(|| vec![step.inner().clone()]);
        let (mut yielded, mut returned) = (Vec::new(), Vec::new());
        for v in &variants {
            let fields = self.member_fields(&match v.inner() {
                Ty::Shape(i) | Ty::Iface(i) => FieldOwner::Shape(*i),
                Ty::Class(c) => FieldOwner::Class(c.clone()),
                _ => return None,
            });
            let value = fields.iter().find(|f| f.name == "value").map(|f| f.ty.clone()).unwrap_or(Ty::Undef);
            let done = fields.iter().find(|f| f.name == "done").map(|f| f.ty.clone()).unwrap_or(Ty::Undef);
            match done.inner() {
                Ty::BoolLit(true) => returned.push(value),
                Ty::BoolLit(false) | Ty::Undef => yielded.push(value),
                _ => {
                    yielded.push(value.clone());
                    returned.push(value);
                }
            }
        }
        Some(IterationProtocol { iterator, next_params, next_rest, step, yielded, returned })
    }

    /// Whether `ity` is statically proven in this closed world to only ever be
    /// backed by a `SingleShotGen`-style `[Symbol.iterator]()` returning
    /// `new SingleShotGen(this)`, so `yield* subject` can yield `subject` once
    /// and receive the resumed value directly without allocating an iterator or
    /// step records.
    pub fn is_single_shot_iterable(&self, ity: &Ty) -> bool {
        if ity.is_opt()
            || self.single_shot_classes.is_empty()
            || self.has_unknown_iter_write
            || self.iteration_protocol(ity).is_none()
        {
            return false;
        }
        match ity {
            Ty::Class(c) => self.class_is_single_shot_iterable(c),
            Ty::Iface(view) | Ty::Shape(view) => self.view_is_single_shot_iterable(*view),
            Ty::Fn(sig) => self.fn_is_single_shot_iterable(sig),
            _ => false,
        }
    }

    fn class_is_single_shot_iterable(&self, c: &str) -> bool {
        let mut targets: Vec<&str> = self
            .class_order
            .iter()
            .map(String::as_str)
            .filter(|k| Infer::derives_from(self, k, c) && self.instantiated.contains(*k))
            .collect();
        if targets.is_empty() {
            targets.push(c);
        }
        targets.into_iter().all(|k| {
            if self.non_single_shot_iter_classes.contains(k) {
                return false;
            }
            let Some(ci) = self.classes.get(k) else {
                return false;
            };
            if ci.field(ITERATOR).is_some() || ci.getters.contains_key(ITERATOR) {
                return false;
            }
            if let Some(sig) = ci.methods.get(ITERATOR) {
                return self.single_shot_protos.contains(&sig.ll_name);
            }
            if let Some((owner, _)) = self.proto_slot(k, ITERATOR) {
                return !self.non_single_shot_iter_protos.contains(&owner)
                    && self.single_shot_protos.contains(&owner);
            }
            if ci.instance_proto.is_some() {
                return self.single_shot_protos.contains(k) || self.single_shot_classes.contains(k);
            }
            false
        })
    }

    fn view_is_single_shot_iterable(&self, view: u32) -> bool {
        let Some(sh) = self.shapes.get(view as usize) else {
            return false;
        };
        if sh.field(ITERATOR).is_none() {
            return false;
        }
        // An interface whose only required member is `[Symbol.iterator]`
        // (e.g. `Iterable<T>`) is satisfied by arrays, sets, maps, strings,
        // generators, and arbitrary user iterables.
        if sh.fields.iter().all(|f| f.name == ITERATOR || f.optional || f.ty.is_opt()) {
            return false;
        }
        if self.has_unbranded_non_single_shot_obj
            && !sh.fields.iter().any(|f| !f.optional && !f.ty.is_opt() && f.name.starts_with("~effect/"))
        {
            return false;
        }
        let boxed = std::cell::RefCell::default();
        let assuming = std::cell::RefCell::default();
        let widened = std::cell::RefCell::default();
        let viewed = std::cell::RefCell::default();
        let rel = crate::relation::TypeRelation {
            a: self,
            boxed: &boxed,
            assuming: &assuming,
            widened: &widened,
            viewed: &viewed,
            no_views: true,
            type_level: false,
            js_erased: false,
        };
        let view_ty = Ty::Iface(view);
        let any_ty = Arc::new(Ty::Any);
        let builtins = [
            Ty::Str,
            Ty::Array(Arc::clone(&any_ty)),
            Ty::Set(Arc::clone(&any_ty)),
            Ty::Map(Arc::clone(&any_ty), Arc::clone(&any_ty)),
            Ty::Iter(Arc::clone(&any_ty)),
            Ty::Gen(Arc::clone(&any_ty), Arc::clone(&any_ty), Arc::clone(&any_ty)),
        ];
        if builtins.iter().any(|b| rel.satisfies_view(b, view)) {
            return false;
        }
        for cls in &self.non_single_shot_iter_classes {
            if !self.instantiated.contains(cls) {
                continue;
            }
            let cand = Ty::Class(cls.clone());
            if crate::relation::discriminants_agree(self, &cand, &view_ty)
                && rel.satisfies_view(&cand, view)
            {
                return false;
            }
        }
        for &sid in &self.non_single_shot_iter_shapes {
            if sid == view {
                return false;
            }
            let cand = Ty::Shape(sid);
            if crate::relation::discriminants_agree(self, &cand, &view_ty)
                && rel.satisfies_view(&cand, view)
            {
                return false;
            }
        }
        for proto in &self.non_single_shot_iter_protos {
            let cand = Ty::Class(proto.clone());
            if crate::relation::discriminants_agree(self, &cand, &view_ty)
                && rel.satisfies_view(&cand, view)
            {
                return false;
            }
        }
        for name in &self.single_shot_protos {
            if let Some(sid_str) = name.strip_prefix("shape:")
                && let Ok(sid) = sid_str.parse::<u32>()
            {
                let cand = Ty::Shape(sid);
                if crate::relation::discriminants_agree(self, &cand, &view_ty)
                    && rel.satisfies_view(&cand, view)
                {
                    return true;
                }
                continue;
            }
            if self.classes.contains_key(name) {
                let cand = Ty::Class(name.clone());
                if crate::relation::discriminants_agree(self, &cand, &view_ty)
                    && rel.satisfies_view(&cand, view)
                {
                    return true;
                }
            }
        }
        let view_brands: Vec<(&str, Option<&str>)> = sh
            .fields
            .iter()
            .filter(|f| {
                !f.optional
                    && !f.ty.is_opt()
                    && (f.name.starts_with("~effect/")
                        || matches!(f.ty.inner(), Ty::StrLit(_) | Ty::UniqueSym(_))
                        || self.shape_tags.contains_key(&(view, f.name.clone())))
            })
            .map(|f| {
                let tag = match f.ty.inner() {
                    Ty::StrLit(s) => Some(s.as_str()),
                    _ => self.shape_tags.get(&(view, f.name.clone())).map(String::as_str),
                };
                (f.name.as_str(), tag)
            })
            .collect();
        for (brand_name, brand_tag) in view_brands {
            let shared = self.single_shot_protos.iter().any(|name| {
                if let Some(sid_str) = name.strip_prefix("shape:")
                    && let Ok(sid) = sid_str.parse::<u32>()
                {
                    let Some(s) = self.shapes.get(sid as usize) else { return false };
                    let Some((_, f)) = s.field(brand_name) else { return false };
                    if brand_name.starts_with("~effect/") {
                        return true;
                    }
                    return match brand_tag {
                        Some(want_tag) => {
                            let got_tag = match f.ty.inner() {
                                Ty::StrLit(l) => Some(l.as_str()),
                                _ => self.shape_tags.get(&(sid, brand_name.to_string())).map(String::as_str),
                            };
                            got_tag == Some(want_tag)
                        }
                        None => true,
                    };
                }
                if !self.classes.contains_key(name) {
                    return false;
                }
                let Some(got) = self.data_member(&Ty::Class(name.clone()), brand_name) else {
                    return false;
                };
                if brand_name.starts_with("~effect/") {
                    return true;
                }
                match brand_tag {
                    Some(want_tag) => {
                        let got_tag = match got.inner() {
                            Ty::StrLit(l) => Some(l.as_str()),
                            _ => self.class_tags.get(&(name.clone(), brand_name.to_string())).map(String::as_str),
                        };
                        got_tag == Some(want_tag)
                    }
                    None => true,
                }
            });
            if shared {
                return true;
            }
        }
        false
    }

    fn fn_is_single_shot_iterable(&self, sig: &crate::ty::FnTy) -> bool {
        if let Some(class) = class_constructed(sig) {
            let declared_static_iter = |k: &str| -> Option<StaticMember> {
                match self.static_member(k, ITERATOR) {
                    Some(StaticMember::Field(owner, _)) if self.shape_classes.contains(&owner) => None,
                    other => other,
                }
            };
            if declared_static_iter(&class).is_some() {
                let mut targets: Vec<&str> = self
                    .class_order
                    .iter()
                    .map(String::as_str)
                    .filter(|k| Infer::derives_from(self, k, &class) && self.instantiated.contains(*k))
                    .collect();
                if targets.is_empty() {
                    targets.push(class.as_str());
                }
                return targets.into_iter().all(|k| match declared_static_iter(k) {
                    Some(StaticMember::Method(mkey)) => self.single_shot_protos.contains(&mkey),
                    Some(StaticMember::Field(owner, _)) => {
                        self.single_shot_protos.contains(&format!("static_field:{owner}"))
                    }
                    _ => false,
                });
            }
            for k in self.class_order.iter().filter(|k| Infer::derives_from(self, k, &class)) {
                if let Some(member) = declared_static_iter(k) {
                    let ok = match member {
                        StaticMember::Method(mkey) => self.single_shot_protos.contains(&mkey),
                        StaticMember::Field(owner, _) => {
                            self.single_shot_protos.contains(&format!("static_field:{owner}"))
                        }
                        StaticMember::Getter(_) => false,
                    };
                    if !ok {
                        return false;
                    }
                }
            }
            if let Some(props) = sig.properties
                && self.shapes.get(props as usize).is_some_and(|sh| sh.field(ITERATOR).is_some())
            {
                return self.view_is_single_shot_iterable(props);
            }
            let mut cur = Some(class);
            while let Some(k) = cur {
                if let Some(base_sig) = self.class_base_signatures.get(&k)
                    && let Some(props) = base_sig.properties
                    && self.shapes.get(props as usize).is_some_and(|sh| sh.field(ITERATOR).is_some())
                {
                    return self.view_is_single_shot_iterable(props);
                }
                cur = self.classes.get(&k).and_then(|ci| ci.base.clone());
            }
            return false;
        }
        sig.properties.is_some_and(|props| self.view_is_single_shot_iterable(props))
    }

    /// The key a static member's body is typed under, for the member as
    /// written: a method's, or an accessor's, which is the declaring class's
    /// own and not a base's.
    pub fn static_body_key(&self, class: &str, name: &str, kind: oxc_ast::ast::MethodDefinitionKind) -> Option<String> {
        use oxc_ast::ast::MethodDefinitionKind as K;
        let ci = self.classes.get(class)?;
        match kind {
            K::Get => ci.static_getters.get(name).cloned(),
            K::Set => ci.static_setters.get(name).cloned(),
            _ => self.static_key(class, name),
        }
    }

    /// What a static read resolves to, nearest class first: at each level a
    /// field, a getter or a method, which is the order JavaScript's own
    /// lookup finds them in since each is an own property of that level.
    pub fn static_member(&self, class: &str, name: &str) -> Option<StaticMember> {
        let mut cur = Some(class.to_string());
        while let Some(k) = cur {
            let ci = self.classes.get(&k)?;
            let level = self.static_level(&k);
            let at = self.classes.get(level)?;
            if let Some(f) = at.r#static(name) {
                return Some(StaticMember::Field(level.to_string(), f.clone()));
            }
            if let Some(sig) = at.static_getters.get(name).and_then(|key| self.fns.get(key)) {
                return Some(StaticMember::Getter(sig.clone()));
            }
            if let Some(key) = at.static_methods.get(name) {
                return Some(StaticMember::Method(key.clone()));
            }
            cur = ci.base.clone();
        }
        None
    }

    /// Whether a field whose type its initialiser was left to say has one.
    pub fn field_settled(&self, class: &str, field: &str, is_static: bool) -> bool {
        self.classes
            .get(class)
            .and_then(|c| if is_static { c.r#static(field) } else { c.field(field).map(|(_, f)| f) })
            .is_some_and(|f| !matches!(f.ty, Ty::Error))
    }

    /// Whether a class keeps its static fields in its constructor value.
    ///
    /// A class written in a function is evaluated each time the function
    /// runs, and each evaluation is a class of its own with statics of its
    /// own, so they live in that evaluation's constructor. A module's class
    /// is evaluated once and keeps them in module globals.
    pub fn statics_on_value(&self, class: &str) -> bool {
        self.class_closures.get(class).is_some_and(|c| !c.global)
    }

    /// Where a class's constructor keeps what it captured: after the slot
    /// naming itself and the one holding the constructor it extends, which
    /// `ts_class_base` reads at a fixed place for a class it cannot name.
    pub fn class_capture_slot(&self, class: &str) -> usize {
        1 + usize::from(self.classes.get(class).is_some_and(|info| info.base.is_some()))
    }

    /// The environment slot a class's constructor keeps one of its own
    /// static fields in, after its captures.
    pub fn static_slot(&self, class: &str, name: &str) -> Option<u32> {
        let closure = self.class_closures.get(class).filter(|c| !c.global)?;
        let at = self.classes.get(class)?.statics.iter().position(|f| f.name == name)?;
        Some((self.class_capture_slot(class) + closure.captures.len() + at) as u32)
    }

    /// How many base constructors lie between `class`'s and `owner`'s, each
    /// of them a constructor value holding the next.
    pub fn base_hops(&self, class: &str, owner: &str) -> Option<u32> {
        let mut hops = 0;
        let mut cur = class.to_string();
        while cur != owner {
            self.class_closures.get(&cur)?;
            cur = self.classes.get(&cur)?.base.clone()?;
            hops += 1;
        }
        Some(hops)
    }

    /// What a static names on one class, nearest declaration first, for a
    /// read or for a write: at each level a field, then an accessor, then a
    /// method, each being an own property of that level's constructor.
    pub fn static_target(&self, class: &str, name: &str, write: bool) -> Option<StaticTarget> {
        let mut cur = Some(class.to_string());
        while let Some(k) = cur {
            let base = self.classes.get(&k)?.base.clone();
            let k = self.static_level(&k).to_string();
            let ci = self.classes.get(&k)?;
            if self.shape_classes.contains(&k) || self.unbuilt_classes.contains(&k) {
                return None;
            }
            if let Some(f) = ci.r#static(name) {
                return Some(match self.static_slot(&k, name) {
                    Some(slot) => StaticTarget::Slot {
                        hops: self.base_hops(class, &k)?,
                        owner: k,
                        field: f.clone(),
                        slot,
                    },
                    None => StaticTarget::Global { owner: k, field: f.clone() },
                });
            }
            let accessor = if write { &ci.static_setters } else { &ci.static_getters };
            if let Some(sig) = accessor.get(name).and_then(|key| self.fns.get(key)) {
                return Some(if write {
                    StaticTarget::Setter(sig.clone())
                } else {
                    StaticTarget::Getter(sig.clone())
                });
            }
            if !write && let Some(key) = ci.static_methods.get(name) {
                return Some(StaticTarget::Method(key.clone()));
            }
            cur = base;
        }
        None
    }

    /// Every class a value typed as `class`'s constructor may be: the class
    /// and whatever derives from it, in declaration order.
    pub fn class_values(&self, class: &str) -> Vec<String> {
        self.class_order
            .iter()
            .filter(|k| k.as_str() == class || Infer::derives_from(self, k, class))
            .cloned()
            .collect()
    }

    /// How a static resolves over the classes a value may be, grouped by
    /// what it resolves to. One arm is a static no class below declares
    /// again, which is read as the class's own with nothing asked of the
    /// value; more than one is a question about which class the value is.
    ///
    /// `exact` is a class written by name, which is that class and no other.
    pub fn static_arms(&self, class: &str, name: &str, write: bool, exact: bool) -> Vec<StaticArm> {
        let classes = if exact { vec![class.to_string()] } else { self.class_values(class) };
        let mut arms: Vec<StaticArm> = Vec::new();
        for k in classes {
            let Some(target) = self.static_target(&k, name, write) else { continue };
            match arms.iter_mut().find(|arm| arm.target.same(&target)) {
                Some(arm) => arm.classes.push(k),
                None => arms.push(StaticArm { classes: vec![k], target }),
            }
        }
        arms
    }

    /// How far `owner`'s constructor is from each class a value typed as
    /// `class`'s constructor may be, grouped the way `static_arms` groups a
    /// field's.
    pub fn home_arms(&self, class: &str, owner: &str) -> Vec<(Vec<String>, u32)> {
        let mut arms: Vec<(Vec<String>, u32)> = Vec::new();
        for k in self.class_values(class) {
            let Some(hops) = self.base_hops(&k, owner) else { continue };
            match arms.iter_mut().find(|(_, h)| *h == hops) {
                Some((classes, _)) => classes.push(k),
                None => arms.push((vec![k], hops)),
            }
        }
        arms
    }

    /// A static accessor, the getter or the setter, on this class or a base.
    pub fn static_accessor(&self, class: &str, name: &str, set: bool) -> Option<FnSig> {
        let mut cur = Some(class.to_string());
        while let Some(k) = cur {
            let ci = self.classes.get(&k)?;
            let at = self.classes.get(self.static_level(&k))?;
            let table = if set { &at.static_setters } else { &at.static_getters };
            if let Some(key) = table.get(name) {
                return self.fns.get(key).cloned();
            }
            cur = ci.base.clone();
        }
        None
    }

    pub fn static_key(&self, class: &str, name: &str) -> Option<String> {
        let mut cur = Some(class.to_string());
        while let Some(k) = cur {
            let ci = self.classes.get(&k)?;
            if let Some(key) = self.classes.get(self.static_level(&k))?.static_methods.get(name) {
                return Some(key.clone());
            }
            cur = ci.base.clone();
        }
        None
    }

    /// Each member of a tagged type with the slot and tag it is held under.
    pub fn tagged_slots(&self, ty: &Ty) -> Option<Vec<(Ty, crate::ty::SumSlot, u8)>> {
        crate::ty::sum_slots(&self.tagged_members(ty)?)
    }

    pub fn is_array_buffer_like(&self, ty: &Ty) -> bool {
        match ty {
            Ty::ArrayBuffer | Ty::SharedArrayBuffer => true,
            Ty::Sum(id) => {
                let members = &self.sums[*id as usize].members;
                !members.is_empty() && members.iter().all(|member| matches!(member, Ty::ArrayBuffer | Ty::SharedArrayBuffer))
            }
            _ => false,
        }
    }

    /// Whether a value of this type can fill a header list, which is what the
    /// standard's `HeadersInit` is: a `Headers`, a record of strings, an array
    /// of pairs, a layout every property of which is a string, or a union of
    /// those, with `undefined` beside any of them for an init that gave none.
    pub fn fills_headers(&self, ty: &Ty) -> bool {
        if ty.nullish().is_some_and(|n| n.null) {
            return false;
        }
        match ty.inner() {
            Ty::Undef | Ty::Void | Ty::Headers => true,
            Ty::Dict(value) => value.is_str(),
            Ty::Array(pair) => Self::header_pair(pair) || matches!(pair.inner(), Ty::Array(e) if e.is_str()),
            Ty::Shape(i) => self.shapes.get(*i as usize).is_some_and(|sh| sh.fields.iter().all(|f| !f.optional && f.ty.is_str())),
            sum @ Ty::Sum(_) => self.tagged_members(sum).is_some_and(|members| members.iter().all(|m| self.fills_headers(m))),
            _ => false,
        }
    }

    pub fn header_pair(ty: &Ty) -> bool {
        matches!(ty, Ty::Tuple(items) if items.required_count() == 2 && items.len() == 2 && items.iter().all(Ty::is_str))
    }

    /// Whether a value is what a request is made from: a string, a `URL`,
    /// another `Request`, or a union of those.
    pub fn request_input(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Url | Ty::Request => true,
            sum @ Ty::Sum(_) => self.tagged_members(sum).is_some_and(|members| !members.is_empty() && members.iter().all(|m| self.request_input(m))),
            _ => false,
        }
    }

    /// The first member of a type the standard's body extraction has no arm
    /// for here, or nothing where every member is one a message can hold: a
    /// string, bytes under either of their objects, a `Blob`, a stream, a
    /// `URLSearchParams`, a `FormData`, and `null` or `undefined` for none.
    pub fn body_misfit(&self, ty: &Ty) -> Option<Ty> {
        match ty.inner() {
            Ty::Undef | Ty::Void | Ty::Null | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::TypedArray(_)
            | Ty::ReadableStream(_) | Ty::Blob | Ty::ArrayBuffer | Ty::SearchParams | Ty::FormData(_) => None,
            Ty::Shape(i) | Ty::Iface(i) if self.is_buffer_view(*i) => None,
            sum @ Ty::Sum(_) => self.tagged_members(sum).unwrap_or_default().iter().find_map(|m| self.body_misfit(m)),
            other => Some(other.clone()),
        }
    }

    /// Among a union's members, the record of either: the one record whose
    /// values hold what every other record's do. A table made where the union
    /// is wanted is that one, since nothing yet says which kind it will hold,
    /// and it is the one a store of any of them goes into.
    pub fn record_of_either(&self, members: &[Ty]) -> Option<Ty> {
        let records: Vec<&Arc<Ty>> = members.iter().filter_map(|m| match m {
            Ty::Dict(v) if !matches!(**v, Ty::Unknown | Ty::Any) => Some(v),
            _ => None,
        }).collect();
        if records.len() < 2 {
            return None;
        }
        let parts = |v: &Ty| self.tagged_members(v.inner()).unwrap_or_else(|| vec![v.inner().clone()]);
        records.iter().find(|cand| {
            let held = parts(cand);
            records.iter().all(|r| r == *cand || parts(r).iter().all(|p| held.contains(p)))
        }).map(|v| Ty::Dict(Arc::clone(v)))
    }

    /// Whether a layout is `ArrayBufferView` as the platform declares it: the
    /// buffer, and where in it the view starts and how far it runs.
    pub fn is_buffer_view(&self, shape: u32) -> bool {
        self.shapes.get(shape as usize).is_some_and(|sh| {
            sh.fields.len() == 3
                && sh.field("buffer").is_some_and(|(_, f)| self.is_array_buffer_like(f.ty.inner()))
                && ["byteLength", "byteOffset"].iter().all(|n| sh.field(n).is_some_and(|(_, f)| f.ty.is_num()))
        })
    }

    /// The slot and tag one member of a tagged type is held under.
    pub fn slot_of(&self, of: &Ty, member: &Ty) -> Option<(crate::ty::SumSlot, u8)> {
        self.tagged_slots(of)?.into_iter().find(|(t, _, _)| t == member).map(|(_, s, g)| (s, g))
    }

    pub fn public_class_member(&self, class: &str, member: &str) -> bool {
        let mut current = Some(class);
        // Invalid inheritance cycles are diagnosed separately.
        for _ in 0..=self.classes.len() {
            let Some(name) = current else { return true };
            if let Some(visible) = self.class_member_visibility.get(name).and_then(|m| m.get(member)) {
                return *visible;
            }
            current = self.classes.get(name).and_then(|c| c.base.as_deref());
        }
        false
    }

    /// A declared data field, shared by flow analysis and representation inference.
    pub fn declared_field(&self, ty: &Ty, name: &str) -> Option<&Field> {
        match ty.inner() {
            Ty::Shape(i) | Ty::Iface(i) => self.shapes.get(*i as usize)?.field(name).map(|(_, f)| f),
            Ty::Class(c) => self.classes.get(c)?.field(name).map(|(_, f)| f),
            _ => None,
        }
    }

    /// What a class's own literal discriminants say of a view: `None` where
    /// the view declares no literal member the class answers with a literal,
    /// `Some(true)` where every one it declares the class holds as the same
    /// literal, and `Some(false)` where one of them differs.
    ///
    /// The view's literals are erased to `string` once analysis ends, so the
    /// one it declared is read back from `shape_tags`. A prototype class's
    /// discriminant is a prototype slot (`SomeImpl`'s `_tag` is `SomeProto`'s),
    /// which `data_member` reads through.
    pub fn class_discriminants(&self, class: &Ty, view: &Ty) -> Option<bool> {
        let (Ty::Class(c), Ty::Shape(i) | Ty::Iface(i)) = (class.inner(), view.inner()) else {
            return None;
        };
        let literal = |t: &Ty| match t.inner() {
            Ty::StrLit(v) => Some(v.clone()),
            Ty::NumSet(v) if v.len() == 1 => Some(v[0].to_string()),
            Ty::BoolLit(b) => Some(if *b { "bool:true" } else { "bool:false" }.into()),
            _ => None,
        };
        let mut said = None;
        for f in &self.shapes.get(*i as usize)?.fields {
            let Some(want) = literal(&f.ty).or_else(|| self.shape_tags.get(&(*i, f.name.clone())).cloned()) else {
                continue;
            };
            let Some(got) = self
                .data_member(class, &f.name)
                .and_then(|t| literal(&t))
                .or_else(|| self.class_tags.get(&(c.clone(), f.name.clone())).cloned())
            else {
                continue;
            };
            if got != want {
                return Some(false);
            }
            said = Some(true);
        }
        said
    }

    /// The type of a data member a value holds under this name: a field of
    /// a layout, a class or a callable's properties, or a class getter.
    pub fn data_member(&self, got: &Ty, name: &str) -> Option<Ty> {
        match got.inner() {
            Ty::Class(c) => {
                let ci = self.classes.get(c)?;
                if !self.class_member_visible(c, name) {
                    return None;
                }
                ci.field(name)
                    .map(|(_, f)| f.ty.clone())
                    .or_else(|| ci.getters.get(name).map(|g| g.ret.clone()))
                    .or_else(|| self.proto_slot(c, name).map(|(_, f)| f.ty))
            }
            Ty::Shape(s) | Ty::Iface(s) => {
                let shape = self.shapes.get(*s as usize)?;
                shape.field(name).map(|(_, f)| f.ty.clone()).or_else(|| shape.accessed(name))
            }
            // A class's constructor holds its statics ahead of anything
            // assigned onto it, a method among them being a member to call
            // rather than data.
            Ty::Fn(sig) => match class_constructed(sig).and_then(|class| self.static_member(&class, name)) {
                Some(StaticMember::Field(_, f)) => Some(f.ty),
                Some(StaticMember::Getter(getter)) => Some(getter.ret),
                Some(StaticMember::Method(_)) => None,
                None => sig
                    .properties
                    .and_then(|s| self.shapes.get(s as usize))
                    .and_then(|sh| sh.field(name).map(|(_, f)| f.ty.clone())),
            },
            other if name == "length" && crate::ty::has_own_length(other) => Some(Ty::Num),
            _ => crate::api::property_on(got.inner(), name).map(|member| (member.ret)(got.inner())),
        }
    }

    /// The classes at or under `cls` whose own `member` reads its receiver:
    /// any of them may be what a lookup on a `cls` finds.
    pub fn receiver_readers(&self, cls: &str, member: &str) -> Vec<String> {
        let mut out: Vec<String> = self
            .classes
            .iter()
            .filter(|(name, info)| {
                let mut at = Some(name.as_str());
                let mut under = false;
                while let Some(c) = at {
                    if c == cls {
                        under = true;
                        break;
                    }
                    at = self.classes.get(c).and_then(|i| i.base.as_deref());
                }
                under
                    && info.methods.get(member).is_some_and(|sig| {
                        self.methods_reading_this.contains(&sig.ll_name)
                            || self.methods_reading_this.contains(&format!("@ts.{name}.{}", symbolic(member)))
                    })
            })
            .map(|(name, _)| name.clone())
            .collect();
        out.sort();
        out
    }

    /// A class strictly under `cls` that has a member named `prop` of its own,
    /// as a field, an accessor or a method.
    pub fn member_under(&self, cls: &str, prop: &str) -> Option<String> {
        let mut found: Vec<&String> = self
            .classes
            .iter()
            .filter(|(name, info)| {
                let mut at = info.base.as_deref();
                let mut under = false;
                while let Some(c) = at {
                    if c == cls {
                        under = true;
                        break;
                    }
                    at = self.classes.get(c).and_then(|i| i.base.as_deref());
                }
                under
                    && name.as_str() != cls
                    && (info.field(prop).is_some()
                        || info.getters.contains_key(prop)
                        || info.methods.contains_key(prop))
            })
            .map(|(name, _)| name)
            .collect();
        found.sort();
        found.first().map(|n| (*n).clone())
    }

    pub fn bound_method(&self, got: &Ty, name: &str) -> Option<crate::ty::FnTy> {
        // Callable data is read through the same member lookup for layouts,
        // views, classes, getters, and function properties.
        if let Some(held) = self.data_member(got, name) {
            return match held.inner() {
                Ty::Fn(sig) => Some((**sig).clone()),
                _ => None,
            };
        }
        // A class keeps its methods in a table of its own rather than as
        // fields, so a witness over one carries a call to the member the class
        // declared. Without this a `class Sq implements Shape` was not a
        // `Shape`, which is the ordinary way a program writes one.
        if let Ty::Class(c) = got.inner() {
            if !self.class_member_visible(c, name) {
                return None;
            }
            let member = self.bound_methods.get(&(c.clone(), name.to_string())).map_or(name, String::as_str);
            if let Some(sig) = self.classes.get(c)?.methods.get(member) {
                let mut value = sig.as_value();
                if self.methods_returning_this.contains(&sig.ll_name) {
                    value.ret = Ty::Class(c.clone());
                }
                return Some(value);
            }
            return None;
        }
        // A class's constructor carries its static methods the same way,
        // and what calls one through a view hands it the class.
        if let Ty::Fn(sig) = got.inner()
            && let Some(class) = class_constructed(sig)
            && let Some(method) = self.static_method(&class, name)
        {
            let mut value = method.as_value();
            value.this_param = None;
            return Some(value);
        }
        let m = crate::api::method(got.inner(), name)?;
        if !crate::api::thunkable(m) {
            return None;
        }
        // The table's own count of required arguments, so a member taking an
        // optional callback, `write(chunk, cb?)`, still satisfies a method
        // that names only the chunk. For polymorphic `from` rules whose table
        // placeholders use `_` (`Ty::Void`), erase the placeholder to `unknown`
        // so generic interface methods like `runInAsyncScope<R>(fn: () => R): R`
        // match when held behind a witness.
        let mut params = (m.params)(got.inner());
        let mut ret = (m.ret)(got.inner());
        if m.ret_from.is_some() {
            if ret == Ty::Void {
                ret = Ty::Unknown;
            }
            for p in &mut params {
                if let Ty::Fn(f) = p
                    && f.ret == Ty::Void
                {
                    let mut erased = (**f).clone();
                    erased.ret = Ty::Unknown;
                    *p = Ty::Fn(Arc::new(erased));
                }
            }
        }
        Some(crate::ty::FnTy::with_rest(
            params,
            ret,
            m.min,
            false,
        ))
    }

    /// Whether one member of a tagged type has a field of this name.
    ///
    /// A member that is not an object has no fields, which is the answer for
    /// the `string` half of `string | { a: number }` rather than a reason to
    /// give up on the test.
    pub fn member_has_field(&self, m: &Ty, name: &str) -> bool {
        match m {
            Ty::Shape(_) | Ty::Class(_) => self.declared_field(m, name).is_some(),
            // A record's keys are not a layout, so whether one is there is a
            // question about the value rather than about the type and the
            // answer here is that it may be. Answering `false` took the record
            // out of every `in` narrowing over a sum holding one and left
            // `never`, which the second `in` of a chain then reported.
            Ty::Dict(_) => true,
            _ => false,
        }
    }

    /// Whether `name` on an instance of `class` is one of the properties a
    /// program attaches to an error, which an error has only where something
    /// set it: read as `undefined` elsewhere, and tested for by its value.
    pub fn attached_error_property(&self, class: &str, name: &str) -> bool {
        (class == "Error" || Infer::derives_from(self, class, "Error"))
            && self.classes.get("Error").and_then(|e| e.field(name)).is_some_and(|(_, f)| f.optional)
    }

    /// Whether `name` on an instance of `class` is an error's `stack`, which
    /// every error has as its own property whether or not anything wrote it:
    /// read through the getter, and never absent.
    pub fn error_stack(&self, class: &str, name: &str) -> bool {
        name == "stack"
            && self.builtin_error
            && self.classes.get(class).is_some_and(|c| {
                !c.setters.contains_key(name)
                    && c.getters.get(name).is_some_and(|g| g.ll_name == decl::ERROR_STACK_GETTER)
            })
    }

    pub fn has_property_adapter(&self, ty: &Ty) -> bool {
        match ty.inner() {
            Ty::Shape(_) | Ty::Dict(_) | Ty::Iface(_) | Ty::Fn(_) => true,
            Ty::Union(id) => self.unions[*id as usize].members.iter()
                .all(|(_, owner)| matches!(owner, FieldOwner::Shape(_))),
            Ty::Sum(id) => self.sums[*id as usize].members.iter()
                .all(|member| self.has_property_adapter(member)),
            _ => false,
        }
    }

    /// Whether a value of this type can be asked for a property under a
    /// name known as the program runs: what has a table to ask, and a type
    /// of several members each of which is asked as itself, a class, an
    /// array, the described box and what the runtime lays out among them.
    pub fn answers_presence(&self, ty: &Ty) -> bool {
        let alone = |member: &Ty| {
            matches!(
                member,
                Ty::Class(_) | Ty::Described | Ty::Null | Ty::Undef | Ty::Map(..) | Ty::Set(_) | Ty::Promise(_)
                    | Ty::Date | Ty::Num | Ty::Bool | Ty::BigInt
                    | Ty::Module(crate::loader::Dep::Builtin(_) | crate::loader::Dep::File(_))
            ) || crate::ty::has_own_length(member)
                || crate::ty::builtin(member).is_some()
        };
        match ty.inner() {
            Ty::Sum(_) | Ty::Unknown => self.tagged_members(ty.inner()).is_some_and(|members| {
                members.iter().all(|member| self.has_property_adapter(member) || alone(member))
            }),
            other => self.has_property_adapter(other) || alone(other),
        }
    }

    pub fn property_branch_possible(&self, ty: &Ty, name: &str, present: bool) -> bool {
        let field = match ty.inner() {
            Ty::Shape(id) | Ty::Iface(id) => self.shapes[*id as usize].field(name).map(|(_, field)| field),
            Ty::Class(name_) => self.classes.get(name_).and_then(|class| class.field(name)).map(|(_, field)| field),
            Ty::Dict(_) => return true,
            // A described box may hold a class or a layout with the field or
            // one without it; which is a question about the value.
            Ty::Described => return true,
            _ => return self.member_has_field(ty, name) == present,
        };
        match field {
            Some(field) => present || field.optional,
            None => !present,
        }
    }

    /// The members of anything held as a tagged cell.
    ///
    /// A `Sum`'s are an entry in `sums` and an `unknown`'s are a constant, and
    /// everything downstream, the widening, the narrowing, `typeof` and the
    /// release, wants only the list.
    /// What `new Date(value)` takes: an instant, a string to parse, a date to
    /// copy, or a union of them.
    pub fn date_value(&self, t: &Ty) -> bool {
        match t {
            Ty::Num | Ty::NumSet(_) | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Date => true,
            Ty::Sum(u) if self.cell_sum != Some(*u) => self.sums[*u as usize].members.iter().all(|m| self.date_value(m)),
            _ => false,
        }
    }

    /// Which member of a tagged type this type is, for an assertion that
    /// narrows one. `unknown`'s array member stands for any array and its
    /// record member for any record, so a shape lands on the tag it went in
    /// under.
    pub fn tagged_member_of(&self, of: &Ty, ty: &Ty) -> Option<Ty> {
        let members = self.tagged_members(of)?;
        let want = ty.inner();
        members
            .iter()
            .find(|m| *m == want)
            .cloned()
            .or_else(|| crate::ty::unknown_member_for(want).filter(|u| members.contains(u)))
    }

    /// Whether a value is a buffer source: an `ArrayBuffer` or a
    /// `SharedArrayBuffer`, a typed array or a `DataView` over one, or the
    /// `ArrayBufferView` view every one of those is under, which names the
    /// range it covers.
    pub fn buffer_source(&self, t: &Ty) -> bool {
        crate::api::text::buffer_source(t)
            || matches!(t, Ty::Iface(shape) if ["buffer", "byteOffset", "byteLength"]
                .iter()
                .all(|name| self.shapes[*shape as usize].fields.iter().any(|f| f.name == *name)))
    }

    pub fn tagged_members(&self, ty: &Ty) -> Option<Vec<Ty>> {
        match ty {
            Ty::Sum(u) => self.sums.get(*u as usize).map(|s| s.members.clone()),
            Ty::Unknown => {
                let mut ms = crate::ty::unknown_members();
                if !self.described.is_empty() {
                    ms.push(Ty::Described);
                }
                Some(ms)
            }
            _ => None,
        }
    }

    /// The sum a set of members makes, where the checker already interned one.
    ///
    /// The builder's side of `intern_sum`: a member whose result is a union
    /// answers one the checker made when it typed the read, and making a
    /// second here would hand the value tags nothing else uses.
    pub fn sum_of(&self, members: &[Ty]) -> Option<u32> {
        let mut want = members.to_vec();
        want.sort();
        self.sums.iter().position(|s| s.members == want).map(|i| i as u32)
    }

    /// Whether this layout is a set of methods and nothing else, which is
    /// what a type a value satisfies by having them looks like.
    ///
    /// A method signature already becomes a field of function type, so this is
    /// a question about the fields rather than about the syntax. A layout with
    /// one data member in it is not one: a witness would have to carry that
    /// value as well, and what it carries is code.
    pub fn is_method_shape(&self, i: u32) -> bool {
        let Some(sh) = self.shapes.get(i as usize) else { return false };
        // An optional method is still a method: `flush?(): void` says a value
        // may have one, and what a witness carries for the ones it does not is
        // a null slot. Requiring `Ty::Fn` exactly made an interface with one
        // of them a layout, and then no class was it.
        sh.iface
            && !sh.fields.is_empty()
            && sh.fields.iter().all(|f| matches!(f.ty.inner(), Ty::Fn(_)))
    }

    /// The type a named or written-out layout is.
    ///
    /// A layout whose members are all methods is not a layout any value has:
    /// it is what a value satisfies by having them, and a slot of it holds a
    /// witness. Everything else is the layout itself, so an options bag stays
    /// a set of offsets and pays nothing.
    pub fn shape_ty(&self, i: u32) -> Ty {
        let sh = &self.shapes[i as usize];
        if let Some(value) = &sh.index_value {
            // Optional names that each hold one of the index's values are
            // keys like any other: `IncomingHttpHeaders` is a
            // `NodeJS.Dict<string | string[]>` naming the headers it knows.
            if sh.fields.iter().all(|f| f.optional && !matches!(f.ty.inner(), Ty::Fn(_)) && self.value_within(f.ty.inner(), value.inner())) {
                return Ty::Dict(Arc::new(value.clone()));
            }
            return Ty::Indexed { object: Arc::new(Ty::Iface(i)), value: Arc::new(value.clone()) };
        }
        if self.is_method_shape(i) || self.viewed.contains(&i) { Ty::Iface(i) } else { Ty::Shape(i) }
    }

    /// Whether every value of `member` is one of `whole`'s, read off the two
    /// as lowered: the same type, or members of the same union.
    pub fn value_within(&self, member: &Ty, whole: &Ty) -> bool {
        if member == whole || matches!(member, Ty::Undef | Ty::Never) {
            return true;
        }
        let parts = |t: &Ty| -> Vec<Ty> {
            match t {
                Ty::Sum(id) => self.sums[*id as usize].members.clone(),
                other => vec![other.clone()],
            }
        };
        let wide = parts(whole);
        parts(member).iter().all(|m| *m == Ty::Undef || wide.contains(m) || (m.is_str() && wide.iter().any(Ty::is_str)))
    }

    /// A type with every layout that is a view read as one, at any depth
    /// a container or a signature reaches: what the checker records and
    /// what the builder reads, so that a slot declared as such a layout
    /// holds the witness it will be handed.
    pub fn viewed_ty(&self, t: &Ty) -> Ty {
        if self.viewed.is_empty() {
            return t.clone();
        }
        self.viewed_ty_opt(t).unwrap_or_else(|| t.clone())
    }

    fn viewed_ty_opt(&self, t: &Ty) -> Option<Ty> {
        match t {
            Ty::Shape(i) if self.viewed.contains(i) => Some(Ty::Iface(*i)),
            Ty::Opt(inner, n) => self.viewed_ty_opt(inner).map(|v| v.opt_with(*n)),
            Ty::Array(e) => self.viewed_ty_opt(e).map(|v| Ty::Array(Arc::new(v))),
            Ty::ArrayMin(e, minimum) => self.viewed_ty_opt(e).map(|v| Ty::ArrayMin(Arc::new(v), *minimum)),
            Ty::OpenTuple(o) => {
                let array = self.viewed_ty_opt(&o.array);
                let rest = self.viewed_ty_opt(&o.rest);
                let head_changed: Vec<Option<Ty>> = o.head.iter().map(|e| self.viewed_ty_opt(e)).collect();
                if array.is_none() && rest.is_none() && head_changed.iter().all(Option::is_none) {
                    return None;
                }
                let mut head = crate::ty::TupleTy::default();
                for (i, (orig, ch)) in o.head.iter().zip(head_changed).enumerate() {
                    head.push(ch.unwrap_or_else(|| orig.clone()), o.head.is_optional(i));
                }
                Some(Ty::OpenTuple(Arc::new(crate::ty::OpenTupleTy {
                    array: array.unwrap_or_else(|| o.array.clone()),
                    head,
                    rest: rest.unwrap_or_else(|| o.rest.clone()),
                    min_len: o.min_len,
                })))
            }
            Ty::Indexed { object, value } => {
                let o = self.viewed_ty_opt(object);
                let v = self.viewed_ty_opt(value);
                if o.is_none() && v.is_none() {
                    return None;
                }
                Some(Ty::Indexed {
                    object: Arc::new(o.unwrap_or_else(|| (**object).clone())),
                    value: Arc::new(v.unwrap_or_else(|| (**value).clone())),
                })
            }
            Ty::Dict(e) => self.viewed_ty_opt(e).map(|v| Ty::Dict(Arc::new(v))),
            Ty::Set(e) => self.viewed_ty_opt(e).map(|v| Ty::Set(Arc::new(v))),
            Ty::Promise(e) => self.viewed_ty_opt(e).map(|v| Ty::Promise(Arc::new(v))),
            Ty::Iter(e) => self.viewed_ty_opt(e).map(|v| Ty::Iter(Arc::new(v))),
            Ty::Gen(e, r, n) => {
                let e2 = self.viewed_ty_opt(e);
                let r2 = self.viewed_ty_opt(r);
                let n2 = self.viewed_ty_opt(n);
                if e2.is_none() && r2.is_none() && n2.is_none() {
                    return None;
                }
                Some(Ty::Gen(
                    Arc::new(e2.unwrap_or_else(|| (**e).clone())),
                    Arc::new(r2.unwrap_or_else(|| (**r).clone())),
                    Arc::new(n2.unwrap_or_else(|| (**n).clone())),
                ))
            }
            Ty::AsyncGen(e) => self.viewed_ty_opt(e).map(|v| Ty::AsyncGen(Arc::new(v))),
            Ty::Map(k, v) => {
                let k2 = self.viewed_ty_opt(k);
                let v2 = self.viewed_ty_opt(v);
                if k2.is_none() && v2.is_none() {
                    return None;
                }
                Some(Ty::Map(
                    Arc::new(k2.unwrap_or_else(|| (**k).clone())),
                    Arc::new(v2.unwrap_or_else(|| (**v).clone())),
                ))
            }
            Ty::Tuple(items) => {
                let changed: Vec<Option<Ty>> = items.as_slice().iter().map(|e| self.viewed_ty_opt(e)).collect();
                if changed.iter().all(Option::is_none) {
                    return None;
                }
                let mut out = crate::ty::TupleTy::default();
                let required = items.required_count();
                for (i, (orig, ch)) in items.as_slice().iter().zip(changed).enumerate() {
                    out.push(ch.unwrap_or_else(|| orig.clone()), i >= required);
                }
                Some(Ty::Tuple(out))
            }
            Ty::Fn(f) => {
                let params_ch: Vec<Option<Ty>> = f.params.iter().map(|p| self.viewed_ty_opt(p)).collect();
                let ret_ch = self.viewed_ty_opt(&f.ret);
                let this_ch = f.this_param.as_ref().and_then(|t| self.viewed_ty_opt(t));
                if ret_ch.is_none() && this_ch.is_none() && params_ch.iter().all(Option::is_none) {
                    return None;
                }
                let mut g = (**f).clone();
                g.params = f
                    .params
                    .iter()
                    .zip(params_ch)
                    .map(|(orig, ch)| ch.unwrap_or_else(|| orig.clone()))
                    .collect();
                if let Some(r) = ret_ch {
                    g.ret = r;
                }
                if let Some(tp) = this_ch {
                    g.this_param = Some(Arc::new(tp));
                }
                Some(Ty::Fn(Arc::new(g)))
            }
            _ => None,
        }
    }

    /// Every type the analysis recorded, read with the views as views.
    pub fn apply_views(&mut self) {
        self.apply_views_with(&HashMap::default());
    }

    /// Every type the analysis recorded, rewriting viewed layouts to `Ty::Iface`
    /// and any discriminated union containing a viewed member to its demoted
    /// tagged `Ty::Sum`.
    pub(crate) fn apply_views_with(&mut self, demoted: &HashMap<u32, u32>) {
        if self.viewed.is_empty() && demoted.is_empty() {
            return;
        }
        type CachedArc<T> = HashMap<usize, (Arc<T>, Option<Arc<T>>)>;
        struct RewriteCache<'b> {
            viewed: &'b HashSet<u32>,
            demoted: &'b HashMap<u32, u32>,
            /// Memoized `Arc<Ty>` rewrites keyed by `Arc::as_ptr as usize`.
            /// Keeping a clone of the original `Arc` alive prevents pointer
            /// reuse (ABA) for the duration of `apply_views_with`.
            tys: CachedArc<Ty>,
            fns: CachedArc<crate::ty::FnTy>,
            open_tuples: CachedArc<crate::ty::OpenTupleTy>,
        }
        fn rewrite_arc(arc: &Arc<Ty>, cache: &mut RewriteCache<'_>) -> Option<Arc<Ty>> {
            let key = Arc::as_ptr(arc) as usize;
            if let Some((_, cached)) = cache.tys.get(&key) {
                return cached.as_ref().map(Arc::clone);
            }
            let next = rewrite_ty(arc, cache).map(Arc::new);
            cache
                .tys
                .insert(key, (Arc::clone(arc), next.as_ref().map(Arc::clone)));
            next
        }
        fn rewrite_pair<F>(
            a: &Arc<Ty>,
            b: &Arc<Ty>,
            cache: &mut RewriteCache<'_>,
            make: F,
        ) -> Option<Ty>
        where
            F: FnOnce(Arc<Ty>, Arc<Ty>) -> Ty,
        {
            let ra = rewrite_arc(a, cache);
            let rb = rewrite_arc(b, cache);
            if ra.is_some() || rb.is_some() {
                Some(make(
                    ra.unwrap_or_else(|| Arc::clone(a)),
                    rb.unwrap_or_else(|| Arc::clone(b)),
                ))
            } else {
                None
            }
        }
        fn rewrite_tuple(
            items: &crate::ty::TupleTy,
            cache: &mut RewriteCache<'_>,
        ) -> Option<crate::ty::TupleTy> {
            let slice = items.as_slice();
            let mut first_change = None;
            for (idx, e) in slice.iter().enumerate() {
                if let Some(ne) = rewrite_ty(e, cache) {
                    first_change = Some((idx, ne));
                    break;
                }
            }
            let (idx, first_new) = first_change?;
            let required = items.required_count();
            let mut out = crate::ty::TupleTy::default();
            let mut first_new = Some(first_new);
            for (i, e) in slice.iter().enumerate() {
                let elem = if i < idx {
                    e.clone()
                } else if i == idx {
                    first_new.take().expect("first changed element")
                } else {
                    rewrite_ty(e, cache).unwrap_or_else(|| e.clone())
                };
                out.push(elem, i >= required);
            }
            Some(out)
        }
        fn rewrite_ty(t: &Ty, cache: &mut RewriteCache<'_>) -> Option<Ty> {
            match t {
                Ty::Shape(i) => cache.viewed.contains(i).then_some(Ty::Iface(*i)),
                Ty::Union(u) => cache.demoted.get(u).map(|&sum_id| Ty::Sum(sum_id)),
                Ty::Opt(inner, n) => rewrite_arc(inner, cache).map(|e| Ty::Opt(e, *n)),
                Ty::Array(inner) => rewrite_arc(inner, cache).map(Ty::Array),
                Ty::ArrayMin(inner, n) => rewrite_arc(inner, cache).map(|e| Ty::ArrayMin(e, *n)),
                Ty::Dict(inner) => rewrite_arc(inner, cache).map(Ty::Dict),
                Ty::Set(inner) => rewrite_arc(inner, cache).map(Ty::Set),
                Ty::Promise(inner) => rewrite_arc(inner, cache).map(Ty::Promise),
                Ty::Iter(inner) => rewrite_arc(inner, cache).map(Ty::Iter),
                Ty::AsyncGen(inner) => rewrite_arc(inner, cache).map(Ty::AsyncGen),
                Ty::ReadableStream(inner) => rewrite_arc(inner, cache).map(Ty::ReadableStream),
                Ty::WritableStream(inner) => rewrite_arc(inner, cache).map(Ty::WritableStream),
                Ty::StreamReader(inner) => rewrite_arc(inner, cache).map(Ty::StreamReader),
                Ty::StreamWriter(inner) => rewrite_arc(inner, cache).map(Ty::StreamWriter),
                Ty::StreamController(inner) => rewrite_arc(inner, cache).map(Ty::StreamController),
                Ty::TransformController(inner) => {
                    rewrite_arc(inner, cache).map(Ty::TransformController)
                }
                Ty::Group(inner) => rewrite_arc(inner, cache).map(Ty::Group),
                Ty::Awaitable(inner) => rewrite_arc(inner, cache).map(Ty::Awaitable),
                Ty::AsyncLocalStorage(inner) => {
                    rewrite_arc(inner, cache).map(Ty::AsyncLocalStorage)
                }
                Ty::PortEvent(inner) => rewrite_arc(inner, cache).map(Ty::PortEvent),
                Ty::RowIter(inner) => rewrite_arc(inner, cache).map(Ty::RowIter),
                Ty::PgStatement(inner) => rewrite_arc(inner, cache).map(Ty::PgStatement),
                Ty::Statement(inner) => rewrite_arc(inner, cache).map(Ty::Statement),
                Ty::TransformStream(i, o) => rewrite_pair(i, o, cache, Ty::TransformStream),
                Ty::Worker(i, o) => rewrite_pair(i, o, cache, Ty::Worker),
                Ty::MessagePort(i, o) => rewrite_pair(i, o, cache, Ty::MessagePort),
                Ty::MessageChannel(i, o) => rewrite_pair(i, o, cache, Ty::MessageChannel),
                Ty::Indexed { object, value } => {
                    rewrite_pair(object, value, cache, |object, value| Ty::Indexed {
                        object,
                        value,
                    })
                }
                Ty::Map(k, v) => rewrite_pair(k, v, cache, Ty::Map),
                Ty::Gen(e, r, n) => {
                    let re = rewrite_arc(e, cache);
                    let rr = rewrite_arc(r, cache);
                    let rn = rewrite_arc(n, cache);
                    if re.is_some() || rr.is_some() || rn.is_some() {
                        Some(Ty::Gen(
                            re.unwrap_or_else(|| Arc::clone(e)),
                            rr.unwrap_or_else(|| Arc::clone(r)),
                            rn.unwrap_or_else(|| Arc::clone(n)),
                        ))
                    } else {
                        None
                    }
                }
                Ty::Tuple(items) => rewrite_tuple(items, cache).map(Ty::Tuple),
                Ty::OpenTuple(o) => {
                    let key = Arc::as_ptr(o) as usize;
                    if let Some((_, cached)) = cache.open_tuples.get(&key) {
                        return cached.as_ref().map(|a| Ty::OpenTuple(Arc::clone(a)));
                    }
                    let r_arr = rewrite_ty(&o.array, cache);
                    let r_head = rewrite_tuple(&o.head, cache);
                    let r_rest = rewrite_ty(&o.rest, cache);
                    let next = if r_arr.is_some() || r_head.is_some() || r_rest.is_some() {
                        let mut updated = (**o).clone();
                        if let Some(a) = r_arr {
                            updated.array = a;
                        }
                        if let Some(h) = r_head {
                            updated.head = h;
                        }
                        if let Some(r) = r_rest {
                            updated.rest = r;
                        }
                        Some(Arc::new(updated))
                    } else {
                        None
                    };
                    cache
                        .open_tuples
                        .insert(key, (Arc::clone(o), next.as_ref().map(Arc::clone)));
                    next.map(Ty::OpenTuple)
                }
                Ty::Fn(f) => {
                    let key = Arc::as_ptr(f) as usize;
                    if let Some((_, cached)) = cache.fns.get(&key) {
                        return cached.as_ref().map(|a| Ty::Fn(Arc::clone(a)));
                    }
                    let mut first_param = None;
                    for (idx, p) in f.params.iter().enumerate() {
                        if let Some(np) = rewrite_ty(p, cache) {
                            first_param = Some((idx, np));
                            break;
                        }
                    }
                    let new_params = first_param.map(|(idx, first_new)| {
                        let mut out = Vec::with_capacity(f.params.len());
                        let mut first_new = Some(first_new);
                        for (i, p) in f.params.iter().enumerate() {
                            if i < idx {
                                out.push(p.clone());
                            } else if i == idx {
                                out.push(first_new.take().expect("first changed param"));
                            } else {
                                out.push(rewrite_ty(p, cache).unwrap_or_else(|| p.clone()));
                            }
                        }
                        out
                    });
                    let new_ret = rewrite_ty(&f.ret, cache);
                    let new_this = f
                        .this_param
                        .as_ref()
                        .and_then(|tp| rewrite_arc(tp, cache));
                    let next =
                        if new_params.is_some() || new_ret.is_some() || new_this.is_some() {
                            let mut updated = (**f).clone();
                            if let Some(ps) = new_params {
                                updated.params = ps;
                            }
                            if let Some(r) = new_ret {
                                updated.ret = r;
                            }
                            if let Some(tp) = new_this {
                                updated.this_param = Some(tp);
                            }
                            Some(Arc::new(updated))
                        } else {
                            None
                        };
                    cache
                        .fns
                        .insert(key, (Arc::clone(f), next.as_ref().map(Arc::clone)));
                    next.map(Ty::Fn)
                }
                _ => None,
            }
        }
        fn rewrite(cache: &mut RewriteCache<'_>, t: &mut Ty) {
            if let Some(next) = rewrite_ty(t, cache) {
                *t = next;
            }
        }
        fn rewrite_sig(cache: &mut RewriteCache<'_>, s: &mut FnSig) {
            for p in &mut s.params {
                rewrite(cache, p);
            }
            rewrite(cache, &mut s.ret);
            rewrite(cache, &mut s.yields);
            rewrite(cache, &mut s.sent);
            if let Some(p) = &mut s.predicate {
                rewrite(cache, &mut p.ty);
            }
            if let Some(r) = &mut s.receiver {
                rewrite(cache, r);
            }
        }
        let viewed = std::mem::take(&mut self.viewed);
        let mut cache = RewriteCache {
            viewed: &viewed,
            demoted,
            tys: HashMap::default(),
            fns: HashMap::default(),
            open_tuples: HashMap::default(),
        };
        for t in self.ty.values_mut() {
            rewrite(&mut cache, t);
        }
        for t in self.scoped_ty.values_mut() {
            rewrite(&mut cache, t);
        }
        for t in self.var_ty.values_mut() {
            rewrite(&mut cache, t);
        }
        for t in self.scoped_var_ty.values_mut() {
            rewrite(&mut cache, t);
        }
        for p in self.var_predicate.values_mut() {
            rewrite(&mut cache, &mut p.ty);
        }
        for t in self.narrow_call.values_mut() {
            rewrite(&mut cache, t);
        }
        for t in self.method_this.values_mut() {
            rewrite(&mut cache, t);
        }
        for t in self.implied_narrow.values_mut() {
            rewrite(&mut cache, t);
        }
        for rests in self.rest_members.values_mut() {
            for (member, rest) in rests {
                rewrite(&mut cache, member);
                rewrite(&mut cache, rest);
            }
        }
        for made in self.spread_members.values_mut() {
            for (member, layout, _) in made {
                rewrite(&mut cache, member);
                rewrite(&mut cache, layout);
            }
        }
        for overrides in self.proto_method_overrides.values_mut() {
            for (_, _, t) in overrides {
                rewrite(&mut cache, t);
            }
        }
        for s in self.fns.values_mut() {
            rewrite_sig(&mut cache, s);
        }
        for c in self.classes.values_mut() {
            for f in c.fields.iter_mut().chain(c.statics.iter_mut()).chain(c.proto.iter_mut()) {
                rewrite(&mut cache, &mut f.ty);
            }
            if let Some(iv) = &mut c.index_value {
                rewrite(&mut cache, iv);
            }
            if let Some((_, proto_ty)) = &mut c.instance_proto {
                rewrite(&mut cache, proto_ty);
            }
            for s in c
                .methods
                .values_mut()
                .chain(c.getters.values_mut())
                .chain(c.setters.values_mut())
            {
                rewrite_sig(&mut cache, s);
            }
            if let Some(ctor) = &mut c.ctor {
                for p in ctor {
                    rewrite(&mut cache, p);
                }
            }
            if let Some(surface) = &mut c.constructor_surface {
                for p in &mut surface.params {
                    rewrite(&mut cache, p);
                }
                rewrite(&mut cache, &mut surface.ret);
                if let Some(tp) = &mut surface.this_param
                    && let Some(next) = rewrite_arc(tp, &mut cache)
                {
                    *tp = next;
                }
            }
        }
        for sh in &mut self.shapes {
            if let Some(v) = &mut sh.index_value {
                rewrite(&mut cache, v);
            }
            for f in &mut sh.fields {
                rewrite(&mut cache, &mut f.ty);
            }
        }
        for set in &mut self.fn_sets {
            for o in set {
                for p in &mut o.params {
                    rewrite(&mut cache, p);
                }
                rewrite(&mut cache, &mut o.ret);
                if let Some(p) = &mut o.predicate {
                    rewrite(&mut cache, &mut p.ty);
                }
            }
        }
        for set in self.overloads.values_mut() {
            for o in set {
                for p in &mut o.params {
                    rewrite(&mut cache, p);
                }
                rewrite(&mut cache, &mut o.ret);
                if let Some(p) = &mut o.predicate {
                    rewrite(&mut cache, &mut p.ty);
                }
            }
        }
        for l in self.lambdas.values_mut() {
            for p in &mut l.params {
                rewrite(&mut cache, p);
            }
            rewrite(&mut cache, &mut l.ret);
            rewrite(&mut cache, &mut l.yields);
            rewrite(&mut cache, &mut l.sent);
            if let Some(t) = &mut l.captures_this {
                rewrite(&mut cache, t);
            }
            if let Some(t) = &mut l.this_param {
                rewrite(&mut cache, t);
            }
        }
        for site in self.factory_sites.values_mut() {
            for p in &mut site.params {
                rewrite(&mut cache, p);
            }
            rewrite(&mut cache, &mut site.ret_ty);
            for pre in &mut site.pre_consts {
                rewrite(&mut cache, &mut pre.ty);
            }
            for m in &mut site.members {
                if let Some(t) = &mut m.ctx_ret {
                    rewrite(&mut cache, t);
                }
            }
        }
        for lc in self.local_calls.values_mut() {
            for p in &mut lc.sig.params {
                rewrite(&mut cache, p);
            }
            rewrite(&mut cache, &mut lc.sig.ret);
            if let Some(tp) = &mut lc.sig.this_param
                && let Some(next) = rewrite_arc(tp, &mut cache)
            {
                *tp = next;
            }
        }
        let sum_members: Vec<Vec<Ty>> = if demoted.is_empty() {
            Vec::new()
        } else {
            self.sums.iter().map(|s| s.members.clone()).collect()
        };
        let mut collapsed_described: Vec<Ty> = Vec::new();
        for s in &mut self.sums {
            let has_demoted = !demoted.is_empty()
                && s.members
                    .iter()
                    .any(|m| matches!(m, Ty::Union(v) if demoted.contains_key(v)));
            if has_demoted || !fits_in_sum(&s.members) {
                let (next, newly_desc, fits) = collapse_demoted_sum(
                    &s.members,
                    |v| demoted.get(&v).map(|&sum_id| sum_members[sum_id as usize].clone()),
                    |m| rewrite(&mut cache, m),
                );
                if has_demoted || fits {
                    collapsed_described.extend(newly_desc);
                    s.members = next;
                } else {
                    for m in &mut s.members {
                        rewrite(&mut cache, m);
                    }
                }
            } else {
                for m in &mut s.members {
                    rewrite(&mut cache, m);
                }
            }
        }
        self.rebuild_union_sums();
        if !collapsed_described.is_empty() {
            let (sources_by_to, classes_by_to) = index_view_maps(
                &self.view_sources.read().unwrap(),
                &self.view_classes.read().unwrap(),
            );
            for ty in collapsed_described {
                push_described_collapsed(
                    ty,
                    &viewed,
                    &sources_by_to,
                    &classes_by_to,
                    &mut self.described,
                );
            }
            self.described.sort();
            self.described.dedup();
        }
        for (erased, concrete) in self.checked_param_narrows.values_mut() {
            rewrite(&mut cache, erased);
            rewrite(&mut cache, concrete);
        }
        for (p, q) in self.ports.values_mut() {
            if let Some(t) = p {
                rewrite(&mut cache, t);
            }
            if let Some(t) = q {
                rewrite(&mut cache, t);
            }
        }
        for t in self.worker_data.values_mut() {
            rewrite(&mut cache, t);
        }
        for (p, q) in self.channels.values_mut() {
            if let Some(t) = p {
                rewrite(&mut cache, t);
            }
            if let Some(t) = q {
                rewrite(&mut cache, t);
            }
        }
        for (p, q) in self.worklet_ports.values_mut() {
            if let Some(t) = p {
                rewrite(&mut cache, t);
            }
            if let Some(t) = q {
                rewrite(&mut cache, t);
            }
        }
        for t in self.worklet_port_types.values_mut() {
            rewrite(&mut cache, t);
        }
        for t in self.spread_elems.values_mut() {
            rewrite(&mut cache, t);
        }
        for t in self.tuple_receivers.values_mut() {
            rewrite(&mut cache, t);
        }
        for g in self.ext_globals.values_mut() {
            rewrite(&mut cache, &mut g.ty);
        }
        for e in &mut self.ext_bodies {
            rewrite(&mut cache, &mut e.recv);
            for m in &mut e.margs {
                rewrite(&mut cache, m);
            }
        }
        for s in self.class_base_signatures.values_mut() {
            for p in &mut s.params {
                rewrite(&mut cache, p);
            }
            rewrite(&mut cache, &mut s.ret);
            if let Some(tp) = &mut s.this_param
                && let Some(next) = rewrite_arc(tp, &mut cache)
            {
                *tp = next;
            }
        }
        for arms in self.union_calls.values_mut() {
            for (member, ret) in arms {
                rewrite(&mut cache, member);
                rewrite(&mut cache, ret);
            }
        }
        for (_, _, t) in self.keyed_calls.values_mut().flatten() {
            rewrite(&mut cache, t);
        }
        for (holder, ret) in self.described_calls.values_mut().flatten() {
            if !matches!(holder, Ty::Shape(_) | Ty::Union(_)) {
                rewrite(&mut cache, holder);
            }
            if let Some(t) = ret {
                rewrite(&mut cache, t);
            }
        }
        self.sequence_elements = std::mem::take(&mut self.sequence_elements)
            .into_iter()
            .map(|((mut held, at), mut t)| {
                rewrite(&mut cache, &mut held);
                rewrite(&mut cache, &mut t);
                ((held, at), t)
            })
            .collect();
        self.tuple_shape = std::mem::take(&mut self.tuple_shape)
            .into_iter()
            .map(|(mut k, v)| {
                for t in &mut k {
                    rewrite(&mut cache, t);
                }
                (k, v)
            })
            .collect();
        let value_views = self.value_views.get_mut().unwrap();
        *value_views = std::mem::take(value_views)
            .into_iter()
            .map(|(producer, mut from, mut to)| {
                rewrite(&mut cache, &mut from);
                rewrite(&mut cache, &mut to);
                (producer, from, to)
            })
            .collect();
        let generator_views = self.generator_views.get_mut().unwrap();
        *generator_views = std::mem::take(generator_views)
            .into_iter()
            .map(|(mut from, mut to)| {
                rewrite(&mut cache, &mut from);
                rewrite(&mut cache, &mut to);
                (from, to)
            })
            .collect();
        let published = self.published.get_mut().unwrap();
        *published = std::mem::take(published)
            .into_iter()
            .map(|mut t| {
                rewrite(&mut cache, &mut t);
                t
            })
            .collect();
        for answer in self.module_methods.get_mut().unwrap().values_mut() {
            rewrite(&mut cache, answer);
        }
        // Rewrite nested types inside `described` / `json_described` (e.g.
        // `Ty::Fn` parameter/return types, `Ty::Array` elements) to match the
        // post-`apply_views` types used by the builder, while keeping top-level
        // `Ty::Shape(i)` entries intact because boxed witnesses erase to their
        // underlying concrete layout.
        for list in [&mut self.described, &mut self.json_described] {
            for t in list.iter_mut() {
                if !matches!(t, Ty::Shape(_) | Ty::Union(_)) {
                    rewrite(&mut cache, t);
                }
            }
            let mut seen = HashSet::default();
            list.retain(|t| seen.insert(t.clone()));
        }
        drop(cache);
        self.viewed = viewed;
    }

    /// A type as a reader would write it, which is what an error has to say.
    ///
    /// `Display for Ty` cannot: a sum, a discriminated union and a layout are
    /// each an index into a table this holds, so it prints `sum#5`, which
    /// names nothing. Here the members are in hand, so the same type reads
    /// `boolean | string | undefined` and a layout reads by the name the
    /// program gave it.
    ///
    /// The depth bound is for a layout that holds itself: a linked list is one
    /// and the fields would not end. Past it the name is printed alone, which
    /// is what a reader wanted at that depth anyway.
    pub fn show(&self, t: &Ty) -> Shown<'_> {
        Shown { a: self, ty: t.clone(), depth: 0 }
    }

    /// Whether this renders with a `|` in it, so an array of it needs
    /// brackets around the whole.
    fn is_union(&self, t: &Ty) -> bool {
        match t {
            Ty::Opt(..) => true,
            Ty::Sum(i) => self.sums.get(*i as usize).is_some_and(|s| s.members.len() > 1),
            Ty::Union(i) => self.unions.get(*i as usize).is_some_and(|u| u.members.len() > 1),
            Ty::StrSet(m) => m.len() > 1,
            _ => false,
        }
    }

    fn write_ty(&self, f: &mut std::fmt::Formatter<'_>, t: &Ty, d: u32) -> std::fmt::Result {
        let inner = |f: &mut std::fmt::Formatter<'_>, t: &Ty| self.write_ty(f, t, d + 1);
        match t {
            // The cell a recursive alias settles on holds an array of itself
            // and a record of itself, so expanding it inside itself prints the
            // whole type twice and says nothing the first spelling did not.
            // The depth bound alone stopped at three levels of that, which for
            // one `found Date` was two hundred characters of context.
            Ty::Sum(i) if self.cell_sum == Some(*i) && d > 0 => f.write_str("..."),
            Ty::Sum(i) => match self.sums.get(*i as usize) {
                Some(s) => {
                    // The described box occurs in both `object` and `{}`.
                    // Only the complete member domain determines the spelling.
                    if s.members.contains(&Ty::Described) {
                        for (mut members, spelling) in [
                            (crate::ty::object_members(), "object"),
                            (crate::ty::non_nullish_members(), "{}"),
                        ] {
                            members.sort();
                            if s.members == members { return f.write_str(spelling); }
                        }
                    }
                    if d >= 3 { return write!(f, "{t}"); }
                    for (n, m) in s.members.iter().enumerate() {
                        if n > 0 {
                            f.write_str(" | ")?;
                        }
                        self.write_ty(f, m, d + 1)?;
                    }
                    Ok(())
                }
                _ => write!(f, "{t}"),
            },
            Ty::Union(i) => match self.unions.get(*i as usize) {
                Some(u) if d < 3 => {
                    for (n, (_, o)) in u.members.iter().enumerate() {
                        if n > 0 {
                            f.write_str(" | ")?;
                        }
                        let m = self.member_ty(o);
                        self.write_ty(f, &m, d + 1)?;
                    }
                    Ok(())
                }
                _ => write!(f, "{t}"),
            },
            Ty::Iface(i) => match self.shapes.get(*i as usize).and_then(|s| s.name.as_ref()) {
                Some(n) => f.write_str(n),
                None => self.write_ty(f, &Ty::Shape(*i), d),
            },
            Ty::Module(crate::loader::Dep::File(file)) => match self.file_names.get(*file as usize) {
                Some(n) => write!(f, "typeof import({n})"),
                None => write!(f, "{t}"),
            },
            Ty::Shape(i) => match self.shapes.get(*i as usize) {
                Some(sh) => match &sh.name {
                    Some(n) => f.write_str(n),
                    None if d < 3 => {
                        // In the order the program wrote them. The field list
                        // is alphabetical, that being the layout, and a reader
                        // looking for what they declared would not find it.
                        // A long layout is elided: a reader looking for what
                        // disagrees is not helped by fifty fields, and
                        // `first_disagreement` names the one that does.
                        const SHOWN: usize = 6;
                        f.write_str("{ ")?;
                        for (n, name) in sh.keys.iter().take(SHOWN).enumerate() {
                            let Some((_, x)) = sh.field(name) else { continue };
                            if n > 0 {
                                f.write_str("; ")?;
                            }
                            write!(f, "{name}: ")?;
                            self.write_ty(f, &x.ty, d + 1)?;
                        }
                        if sh.keys.len() > SHOWN {
                            write!(f, "; and {} more", sh.keys.len() - SHOWN)?;
                        }
                        f.write_str(" }")
                    }
                    None => write!(f, "{t}"),
                },
                None => write!(f, "{t}"),
            },
            Ty::Array(e) => {
                // A union inside an array needs the brackets to bind to the
                // whole of it: `PossibleValue | { name: string }[]` reads as
                // one member being an array, which is not what it says.
                let paren = self.is_union(e);
                if paren {
                    f.write_str("(")?;
                }
                inner(f, e)?;
                if paren {
                    f.write_str(")")?;
                }
                f.write_str("[]")
            }
            Ty::Opt(e, n) => {
                // A function type reads to the end of its return type, so
                // `(c) => void | undefined` says nothing about which of the
                // two the option is around. The brackets are what tell an
                // optional method from one that may answer with nothing.
                let wrap = matches!(e.as_ref(), Ty::Fn(_));
                if wrap {
                    f.write_str("(")?;
                }
                inner(f, e)?;
                if wrap {
                    f.write_str(")")?;
                }
                if n.null && **e != Ty::Null {
                    f.write_str(" | null")?;
                }
                if n.undef {
                    f.write_str(" | undefined")?;
                }
                Ok(())
            }
            Ty::Dict(v) => {
                f.write_str("Record<string, ")?;
                inner(f, v)?;
                f.write_str(">")
            }
            Ty::Map(k, v) => {
                f.write_str("Map<")?;
                inner(f, k)?;
                f.write_str(", ")?;
                inner(f, v)?;
                f.write_str(">")
            }
            Ty::Set(e) => {
                f.write_str("Set<")?;
                inner(f, e)?;
                f.write_str(">")
            }
            Ty::Promise(e) => {
                f.write_str("Promise<")?;
                inner(f, e)?;
                f.write_str(">")
            }
            Ty::Tuple(items) => items.fmt_with(f, |f, ty| self.write_ty(f, ty, d + 1)),
            Ty::Fn(sig) => {
                if sig.properties.is_some() { f.write_str("(")?; }
                if sig.abstract_construct { f.write_str("abstract ")?; }
                if sig.construct { f.write_str("new ")?; }
                f.write_str("(")?;
                for (n, x) in sig.params.iter().enumerate() {
                    if n > 0 {
                        f.write_str(", ")?;
                    }
                    self.write_ty(f, x, d + 1)?;
                }
                f.write_str(") => ")?;
                inner(f, &sig.ret)?;
                if let Some(properties) = sig.properties {
                    f.write_str(") & ")?;
                    inner(f, &Ty::Shape(properties))?;
                }
                Ok(())
            }
            other => write!(f, "{other}"),
        }
    }

    /// The global a static field lives in.
    pub fn static_global(owner: &str, name: &str) -> String {
        format!("g.{}.{}", sanitise_name(owner), sanitise_name(name))
    }
}

/// The name a class member is filed under, including one a computed key gave
/// it.
///
/// `field_name` reads what the syntax says outright, and `Analysis::key_names`
/// is where the checker recorded what a computed key settled on. Every pass
/// that walks a class body reads both, so none of them spells a slot the
/// others do not: a member the checker filed under a brand and the builder
/// looked up by syntax alone was declared and never defined, and what the
/// linker said was that the call had no target.
/// Whether a module's export is a `const` holding a function rather than a
/// declaration.
///
/// `export const map: { ... } = internal.map` is a value in a module slot, so
/// a call to it is the indirect one any function value gets rather than the
/// direct one a `function` declaration takes. That is Effect's whole public
/// surface, and both halves read this before dispatching so neither reaches
/// for a name the export list does not carry.
/// The builtin member a file's export `name` is, where the file re-exports
/// it from a builtin module rather than declaring it: the module, and the
/// member's name there.
pub fn builtin_export(a: &Analysis, f: FileId, name: &str) -> Option<(&'static str, String)> {
    if let Some(hit) = a.builtin_exports.get(f as usize).and_then(|m| m.get(name)) {
        return Some(hit.clone());
    }
    if name == "default" || a.exports.get(f as usize).is_some_and(|m| m.contains_key(name)) {
        return None;
    }
    let stars = a.builtin_stars.get(f as usize)?;
    stars.iter().find(|m| crate::api::module_has(m, name)).map(|m| (*m, name.to_string()))
}

/// The file over a table module that declares `name` itself, where there is
/// one.
///
/// That is the module a name read through it from `from` belongs to. Never
/// the file itself, which reaches the table under its internal name.
pub fn overlay_member(a: &Analysis, from: FileId, module: &str, name: &str) -> Option<FileId> {
    let f = *a.overlays.get(module)?;
    (f != from && a.overlay_names.get(module).is_some_and(|names| names.contains(name))).then_some(f)
}

pub fn module_value_fn(a: &Analysis, dep: Dep, prop: &str) -> bool {
    let Dep::File(f) = dep else { return false };
    let Some(e) = a.exports.get(f as usize).and_then(|m| m.get(prop)) else { return false };
    if e.func.is_some() {
        return false;
    }
    let Some(v) = e.var else { return false };
    matches!(a.var_ty.get(&v), Some(Ty::Fn(_) | Ty::Foreign(_)))
}

pub fn member_name(a: &Analysis, key: &PropertyKey<'_>) -> Option<String> {
    if let Some(n) = field_name(key) {
        return Some(n);
    }
    a.key_name(0, key.as_expression()?.node_id()).map(str::to_string)
}

pub fn sanitise_name(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '.' { c } else { '_' }).collect()
}

/// A type rendered against the tables that hold its members. See
/// `Analysis::show`.
pub struct Shown<'a> {
    a: &'a Analysis,
    ty: Ty,
    depth: u32,
}

impl std::fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.a.write_ty(f, &self.ty, self.depth)
    }
}

/// Whether two field types share identical runtime layout, reference counting,
/// and drop behaviour.
fn same_runtime_field_ty(a: &Ty, b: &Ty) -> bool {
    a == b
        || matches!((a, b), (Ty::Any, Ty::Unknown) | (Ty::Unknown, Ty::Any))
        || matches!(
            (a, b),
            (Ty::Opt(x, n1), Ty::Opt(y, n2)) if n1 == n2 && same_runtime_field_ty(x, y)
        )
}

impl Analysis {
    /// A handle on a worker whose file is this one: what `postMessage` on it
    /// takes, and what its `message` listener is handed.
    ///
    /// A side nothing annotated is `Ty::UNPAIRED`.
    pub fn worker_ty(&self, f: FileId) -> Ty {
        let (to, from) = self.ports.get(&f).cloned().unwrap_or((None, None));
        Ty::worker(to.unwrap_or(Ty::UNPAIRED), from.unwrap_or(Ty::UNPAIRED))
    }

    /// The same pair from the worker's own side, which is the parent's
    /// swapped: what the worker sends is what the parent's listener is handed.
    pub fn parent_port_ty(&self, f: FileId) -> Ty {
        let (to, from) = self.ports.get(&f).cloned().unwrap_or((None, None));
        Ty::message_port(from.unwrap_or(Ty::UNPAIRED), to.unwrap_or(Ty::UNPAIRED))
    }

    /// Whether two layouts are one in memory: the same fields under the same
    /// names at the same types and representations, which is every offset
    /// the same. Two interfaces a program declares once in each of two files
    /// are two shapes and this layout, and a value boxed as one is read as
    /// the other with no load that differs.
    pub fn same_shape_layout(&self, a: u32, b: u32) -> bool {
        let (Some(x), Some(y)) = (self.shapes.get(a as usize), self.shapes.get(b as usize)) else { return false };
        a == b
            || (!x.iface
                && !y.iface
                && x.size == y.size
                && match (&x.index_value, &y.index_value) {
                    (None, None) => true,
                    (Some(ix), Some(iy)) => same_runtime_field_ty(ix, iy),
                    _ => false,
                }
                && x.fields.len() == y.fields.len()
                && shape_presence_words(self, a) == shape_presence_words(self, b)
                && shape_order_slot(self, a) == shape_order_slot(self, b)
                && shape_log(self, a) == shape_log(self, b)
                && shape_rest_slot(self, a) == shape_rest_slot(self, b)
                && x.fields.iter().zip(&y.fields).all(|(f, g)| {
                    f.name == g.name
                        && same_runtime_field_ty(&f.ty, &g.ty)
                        && f.repr == g.repr
                        && f.optional == g.optional
                }))
    }

    /// A worklet port from one end: the node's sends what the processor
    /// hears, and the processor's is the node's swapped.
    pub fn worklet_port_ty(&self, name: &str, processor: bool) -> Ty {
        let (to, from) = self.worklet_ports.get(name).cloned().unwrap_or((None, None));
        let (to, from) = (to.unwrap_or(Ty::UNPAIRED), from.unwrap_or(Ty::UNPAIRED));
        if processor { Ty::message_port(from, to) } else { Ty::message_port(to, from) }
    }

    /// What a channel made at this `new` carries: what `port1` sends and what
    /// `port2` sends; a side nothing annotated is `Ty::UNPAIRED`.
    pub fn channel_ty(&self, at: NodeId) -> Ty {
        let (a, b) = self.channels.get(&at).cloned().unwrap_or((None, None));
        Ty::message_channel(a.unwrap_or(Ty::UNPAIRED), b.unwrap_or(Ty::UNPAIRED))
    }

    /// The number a value of this layout carries in its `kind` word.
    ///
    /// One numbering for both halves, because the builder writes the constant
    /// a tag is compared against and the collector writes the table that
    /// number indexes, and the two run in different passes. A shape and a
    /// tuple are their own index; a class takes one past every shape, from
    /// `union_classes`, and nothing else carries a number at all.
    /// Whether a value of this layout ever sits in a slot of a narrower one,
    /// or is one such a slot may hold: `widened` names it on either side. A
    /// layout this says yes for writes its number into the header when it is
    /// allocated, which is what a release through the narrower type reads.
    pub fn widened_layout(&self, i: u32) -> bool {
        if self.widened.contains_key(&i) {
            return true;
        }
        if !self.widened_targets.is_empty() {
            return self.widened_targets.contains(&i);
        }
        self.widened.values().any(|ws| ws.contains(&i))
    }

    pub fn layout_id(&self, owner: &FieldOwner) -> Option<u32> {
        match owner {
            FieldOwner::Shape(i) | FieldOwner::Tuple(i) => Some(*i),
            FieldOwner::Class(c) => self
                .union_class_ids
                .get(c)
                .copied()
                .map(|k| self.shapes.len() as u32 + k),
            _ => None,
        }
    }

    /// Release AST-level frontend tables that are only read during MIR lowering
    /// (`build_mir_initial`), reclaiming hundreds of MB before storage planning,
    /// DCE, compaction, and LLVM IR emission.
    pub fn release_frontend_tables(&mut self) {
        self.ty = HashMap::default();
        self.repr = HashMap::default();
        self.var_ty = HashMap::default();
        self.var_repr = HashMap::default();
        self.var_mut = HashMap::default();
        self.var_predicate = HashMap::default();
        self.predicate_narrowed = HashSet::default();
        self.checked_param_narrows = HashMap::default();
        self.scoped_ty = HashMap::default();
        self.scoped_repr = HashMap::default();
        self.scoped_var_ty = HashMap::default();
        self.scoped_var_repr = HashMap::default();
        self.scoped_index_key = HashMap::default();
        self.scoped_accessor_layouts = HashMap::default();
        self.scoped_key_names = HashMap::default();
        self.lambdas = HashMap::default();
        self.receiver_fields = HashMap::default();
        self.receiver_field_calls = HashMap::default();
        self.receiver_field_instances = HashMap::default();
        self.family_refs = HashMap::default();
        self.narrow_call = HashMap::default();
        self.implied_narrow = HashMap::default();
        self.index_key = HashMap::default();
        self.accessor_layouts = HashMap::default();
        self.key_names = HashMap::default();
        self.literal_keys = HashMap::default();
        self.spread_orders = HashMap::default();
        self.rest_members = HashMap::default();
        self.spread_members = HashMap::default();
        self.union_calls = HashMap::default();
        self.keyed_calls = HashMap::default();
        self.described_calls = HashMap::default();
        self.ext_targets = HashMap::default();
        self.ext_bodies = Vec::new();
        self.fn_sets = Vec::new();
        self.overloads = HashMap::default();
        self.exports = Vec::new();
        self.fn_scope = Vec::new();
        self.class_scope = Vec::new();
        self.enum_scope = Vec::new();
        self.generic_class_decls = Vec::new();
        self.loop_guards = HashMap::default();
        self.slice_guards = HashMap::default();
        self.folded_tests = HashMap::default();
        self.const_str = HashMap::default();
        self.const_str_at = HashMap::default();
        self.const_num = HashSet::default();
        self.file_module_members = HashMap::default();
        self.proto_assigns = HashMap::default();
        self.created = HashMap::default();
        self.created_scoped = HashMap::default();
    }

    /// Contiguous `[lo, hi]` `layout_id` range for `class` and all its
    /// descendants, guaranteed by the DFS pre-order numbering in
    /// `number_union_classes`.
    pub fn class_id_range(&self, class: &str) -> Option<(u32, u32)> {
        let &(lo, hi) = self.class_subtree.get(class)?;
        let base = self.shapes.len() as u32;
        Some((base + lo, base + hi))
    }

    /// The binding a name ultimately stands for, through however many files
    /// re-exported it.
    ///
    /// `alias` is one hop and a barrel is two: a program imports from a file
    /// that exported what it imported from a third. Reading one hop left the
    /// middle binding, which is nobody's global and which the MIR builder has
    /// nothing to load. Bounded, because a cycle of re-exports is a program
    /// that would otherwise spin here.
    pub fn aliased(&self, mut s: SymbolId) -> SymbolId {
        for _ in 0..16 {
            match self.alias.get(&s) {
                Some(next) if *next != s => s = *next,
                _ => break,
            }
        }
        s
    }

    /// Resolve a binding symbol (through import aliases and top-level `const`
    /// re-export aliases) to a specialized prototype-factory call site, if any.
    pub fn resolve_factory_site(&self, sym: SymbolId) -> Option<&FactorySite> {
        let mut cur = self.aliased(sym);
        for _ in 0..16 {
            if let Some(site) = self.factory_sites.get(&cur) {
                return Some(site);
            }
            if let Some(&next) = self.factory_site_aliases.get(&cur) {
                let next = self.aliased(next);
                if next == cur {
                    break;
                }
                cur = next;
            } else {
                break;
            }
        }
        None
    }

    /// Whether `unknown as T` has a reading. What a document holds is strings,
    /// numbers, booleans, `null`, arrays and records, so `T` is readable where
    /// it is made of those and of layouts whose fields are.
    pub fn reads_from_unknown(&self, want: &Ty) -> bool {
        fn go(a: &Analysis, t: &Ty, seen: &mut Vec<u32>) -> bool {
            match t.inner() {
                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Num | Ty::NumSet(_) | Ty::Bool | Ty::BoolLit(_)
                | Ty::Null | Ty::Undef | Ty::Unknown => true,
                Ty::Array(e) | Ty::Dict(e) => go(a, e, seen),
                Ty::Tuple(items) => items.iter().all(|i| go(a, i, seen)),
                // A sum is marked past the layouts' indices, so one reached
                // again through its own members is taken as readable, the way
                // a layout reached again is.
                Ty::Sum(u) => {
                    let mark = u32::MAX - u;
                    if seen.contains(&mark) { return true; }
                    seen.push(mark);
                    a.sums[*u as usize].members.clone().iter().all(|m| go(a, m, seen))
                }
                Ty::Union(u) => a.unions[*u as usize].members.iter().all(|(_, owner)| {
                    matches!(owner, FieldOwner::Shape(i) if go(a, &Ty::Shape(*i), seen))
                }),
                Ty::Shape(i) => {
                    if seen.contains(i) { return true; }
                    seen.push(*i);
                    a.shapes.get(*i as usize).is_some_and(|s| !s.iface && s.fields.iter().all(|f| go(a, &f.ty, seen)))
                }
                _ => false,
            }
        }
        matches!(want.inner(), Ty::Array(_) | Ty::Dict(_) | Ty::Shape(_) | Ty::Tuple(_) | Ty::Union(_) | Ty::Sum(_))
            && go(self, want, &mut Vec::new())
    }

    /// The type a union member is, which is the layout it names.
    /// The members of a union every one of which is a layout: a tagged sum
    /// of objects, or a union told apart by a discriminant.
    pub fn layout_members(&self, ty: &Ty) -> Option<Vec<Ty>> {
        let members = match ty {
            Ty::Union(u) => self.unions.get(*u as usize)?.members.iter().map(|(_, o)| self.member_ty(o)).collect(),
            _ => self.tagged_members(ty)?,
        };
        members.iter().all(|m| matches!(m, Ty::Shape(_) | Ty::Class(_))).then_some(members)
    }

    /// Each layout a union's dispatch answers, with the literal it answers
    /// for and the member it is read as: every member, and every layout the
    /// prefix rule wrote into a member's slot whose discriminant names that
    /// member, which is what a union widened into this one holds. Such a
    /// layout's fields sit where the member's do, so it is read as the
    /// member; it is released as itself.
    pub fn union_arms(&self, u: u32) -> Vec<(String, FieldOwner, FieldOwner)> {
        let Some(info) = self.unions.get(u as usize) else { return Vec::new() };
        let mut out: Vec<(String, FieldOwner, FieldOwner)> = Vec::new();
        for (lit, member) in &info.members {
            out.push((lit.clone(), member.clone(), member.clone()));
        }
        let class_widened = self.class_widened.read().unwrap();
        for (lit, member) in &info.members {
            match member {
                FieldOwner::Shape(m) => {
                    for &wide in self.widened.get(m).iter().flat_map(|v| v.iter()) {
                        let layout = FieldOwner::Shape(wide);
                        // What the layout's discriminant says is the literal it has
                        // as a member of a union told apart by the same field, or its
                        // own literal tag field recorded before erasure.
                        let says = self.unions.iter()
                            .filter(|other| other.tag == info.tag && other.numeric == info.numeric)
                            .find_map(|other| other.members.iter().find(|(_, o)| *o == layout).map(|(l, _)| l))
                            .or_else(|| {
                                self.shape_tags.get(&(wide, info.tag.clone())).filter(|_| {
                                    self.shapes
                                        .get(wide as usize)
                                        .and_then(|sh| sh.field(&info.tag))
                                        .is_some_and(|(_, f)| {
                                            if info.numeric {
                                                matches!(f.ty, Ty::Num | Ty::NumSet(_))
                                            } else {
                                                matches!(f.ty.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
                                            }
                                        })
                                })
                            });
                        if says == Some(lit) && !out.iter().any(|(_, l, _)| *l == layout) {
                            out.push((lit.clone(), layout, member.clone()));
                        }
                    }
                }
                FieldOwner::Class(d) => {
                    if let Some(wides) = class_widened.get(d) {
                        for wide in wides {
                            let layout = FieldOwner::Class(wide.clone());
                            if !out.iter().any(|(_, l, _)| *l == layout) {
                                out.push((lit.clone(), layout, member.clone()));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    pub fn member_ty(&self, owner: &FieldOwner) -> Ty {
        match owner {
            FieldOwner::Class(c) => Ty::Class(c.clone()),
            FieldOwner::Shape(i) => self.shape_ty(*i),
            _ => Ty::Error,
        }
    }

    /// A union member's fields, wherever the layout keeps them.
    /// The own enumerable properties a spread of a value copies, in the
    /// order it enumerates them: a layout's in the order its properties came
    /// in rather than layout order, which is alphabetical, since `{ ...p }`
    /// for a `{ x, y, tag }` claimed `tag, x, y` and cost `Object.keys` an
    /// answer; a class's in declaration order, base first, leaving out a
    /// `#private` one and one defined not to enumerate. A view's are the
    /// layout's it describes.
    pub fn enumerable_fields(&self, t: &Ty) -> Option<Vec<Field>> {
        match t {
            Ty::Shape(i) | Ty::Iface(i) => {
                let src = self.shapes.get(*i as usize)?;
                Some(if src.keys.is_empty() {
                    src.fields.clone()
                } else {
                    src.keys
                        .iter()
                        .filter_map(|k| src.fields.iter().find(|f| &f.name == k).cloned())
                        .collect()
                })
            }
            Ty::Class(c) => {
                let ci = self.classes.get(c)?;
                let mut fields: Vec<_> = ci.fields.iter().filter(|f| ci.enumerable(&f.name)).cloned().collect();
                fields.sort_by_key(|field| decl::key_index(&field.name).unwrap_or(u64::MAX));
                Some(fields)
            }
            _ => None,
        }
    }

    pub fn member_fields(&self, owner: &FieldOwner) -> &[Field] {
        match owner {
            FieldOwner::Class(c) => self.classes.get(c).map_or(&[], |ci| &ci.fields),
            FieldOwner::Shape(i) => self.shapes.get(*i as usize).map_or(&[], |s| &s.fields),
            _ => &[],
        }
    }

    /// One past the last number `layout_id` hands out, which is where the
    /// collector's own identifiers start.
    pub fn layout_ids(&self) -> u32 {
        self.shapes.len() as u32 + self.union_classes.len() as u32
    }

    /// Numbers the classes a discriminated union holds, once inference has
    /// stopped adding shapes.
    ///
    /// Sorted, so the numbers do not depend on hash iteration and
    /// `just reproducible` keeps holding.
    ///
    /// Every class, now, and not the union members alone: a method reads
    /// its `this` through a view by the number in the object's header, and
    /// an instance of any class may be the object.
    pub fn number_union_classes(&mut self) {
        let mut children: HashMap<&str, Vec<&str>> = HashMap::default();
        let mut roots: Vec<&str> = Vec::new();
        for (name, info) in &self.classes {
            match info.base.as_deref() {
                Some(base) if self.classes.contains_key(base) && base != name.as_str() => {
                    children.entry(base).or_default().push(name.as_str());
                }
                _ => roots.push(name.as_str()),
            }
        }
        roots.sort_unstable();
        for kids in children.values_mut() {
            kids.sort_unstable();
        }
        let mut order: Vec<String> = Vec::with_capacity(self.classes.len());
        let mut ids: HashMap<String, u32> = HashMap::default();
        let mut subtree: HashMap<String, (u32, u32)> = HashMap::default();
        fn dfs(
            name: &str,
            children: &HashMap<&str, Vec<&str>>,
            order: &mut Vec<String>,
            ids: &mut HashMap<String, u32>,
            subtree: &mut HashMap<String, (u32, u32)>,
        ) {
            if ids.contains_key(name) {
                return;
            }
            let lo = order.len() as u32;
            order.push(name.to_string());
            ids.insert(name.to_string(), lo);
            if let Some(kids) = children.get(name) {
                for &kid in kids {
                    dfs(kid, children, order, ids, subtree);
                }
            }
            let hi = (order.len() - 1) as u32;
            subtree.insert(name.to_string(), (lo, hi));
        }
        for root in roots {
            dfs(root, &children, &mut order, &mut ids, &mut subtree);
        }
        // Any remaining classes (e.g. from a malformed cyclic base chain).
        if order.len() < self.classes.len() {
            let mut rest: Vec<&str> = self
                .classes
                .keys()
                .map(String::as_str)
                .filter(|k| !ids.contains_key(*k))
                .collect();
            rest.sort_unstable();
            for k in rest {
                dfs(k, &children, &mut order, &mut ids, &mut subtree);
            }
        }
        self.union_classes = order;
        self.union_class_ids = ids;
        self.class_subtree = subtree;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ValueProducer {
    Promise,
    Generator,
}

/// A call to one instance of a generic function declared inside a body.
#[derive(Clone)]
pub struct LocalCall {
    /// The scope the instance was typed in.
    pub scope: u32,
    /// The function's own node, which with the scope names its lambda.
    pub node: NodeId,
    pub sig: crate::ty::FnTy,
}

/// Metadata for an ES5 prototype class (`function F(...) {}` + `F.prototype.m = fn`).
#[derive(Debug, Clone)]
pub struct Es5Class {
    pub file: FileId,
    pub local: String,
    pub ctor_sym: SymbolId,
    pub ctor_node: NodeId,
    /// `(method_name, fn_expr_node_id)` for `F.prototype.m = function(...) { ... }`.
    pub methods: Vec<(String, NodeId)>,
    /// `(alias_name, target_name)` for `F.prototype.alias = F.prototype.target`.
    pub aliases: Vec<(String, String)>,
    /// Static self-aliases like `EventEmitter.EventEmitter = EventEmitter`.
    pub self_aliases: Vec<String>,
    /// `(prop_name, rhs_node_id)` for static writes `F.prop = expr` (excluding `prototype` and self-aliases).
    pub statics: Vec<(String, NodeId)>,
}

/// Kind of member installed onto a class prototype from a static object-literal mixin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixinMemberKind {
    Method,
    Get,
    Set,
    Field,
}

/// One member installed onto a class prototype from a static mixin.
///
/// Discovered from `Object.assign(Class.prototype, obj)`,
/// `Object.defineProperties(Class.prototype, Object.getOwnPropertyDescriptors(obj))`,
/// or a helper function whose body performs that copy.
#[derive(Clone)]
pub struct MixinMember {
    pub file: FileId,
    pub name: String,
    pub kind: MixinMemberKind,
    /// For Method/Get/Set: the `Function` node id; for Field: the property value expression node id.
    pub node: NodeId,
}

/// How one static prototype slot on a specialized factory-site class is
/// initialized at the factory call site.
#[derive(Clone, Debug)]
pub enum FactoryProtoSlotInit {
    /// From a non-method property of the call-site's `argObj`, already evaluated once.
    SiteProp(String),
    /// From property `prop_idx` of the factory's `proto_obj` in `proto_file`
    /// (`nullish_rhs == true` selects the RHS of `options[k] ?? default`).
    TemplateProp { prop_idx: usize, nullish_rhs: bool },
    /// Omitted optional `options[k]` with no default: initialized to `undefined`.
    Undef,
}

/// One specialized method, getter, or setter installed on a factory-site class.
#[derive(Clone, Debug)]
pub struct FactorySiteMember {
    pub name: String,
    pub kind: MixinMemberKind,
    pub file: FileId,
    /// `Function` or `ArrowFunctionExpression` node id in `file`.
    pub node: NodeId,
    /// True if `node` came from the factory/helper template (so `options` and
    /// pre-`Proto` consts are bound when compiling it).
    pub from_template: bool,
    /// Contextual return type hint (e.g. from `checked_lowered`), if any.
    pub ctx_ret: Option<Ty>,
    /// True if the function has an explicit return type annotation in source.
    pub explicit_ret: bool,
}

/// One pre-`Proto` `const` binding in a prototype factory (e.g. `const opHash = Hash.string(options.op)`).
#[derive(Clone, Debug)]
pub struct FactoryPreConst {
    pub sym: SymbolId,
    /// `VariableDeclarator` node id in `factory_file`.
    pub declarator: NodeId,
    /// Hidden static field name on the specialized class (e.g. `"@@factory_pre$0"`).
    pub static_field: String,
    pub ty: Ty,
}

/// Metadata for one specialized prototype-factory call site (`const f = makeFactory({ ... })`).
#[derive(Clone, Debug)]
pub struct FactorySite {
    pub site_sym: SymbolId,
    pub declarator: NodeId,
    pub call: NodeId,
    pub arg_obj: NodeId,
    pub site_file: FileId,
    /// Non-zero scope id isolating all typed AST nodes, `scoped_var_ty`,
    /// `scoped_repr`, and `scoped_key_names` for this specialization.
    pub scope: u32,
    pub class: String,
    pub factory_file: FileId,
    pub proto_file: FileId,
    pub proto_obj: NodeId,
    pub options_sym: SymbolId,
    pub proto_options_sym: SymbolId,
    pub ctor_fn: NodeId,
    pub ctor_runs: bool,
    /// Non-method properties of `arg_obj` in source order: `(prop_name, prop_idx_in_arg_obj)`.
    pub site_props: Vec<(String, usize)>,
    /// Shape id of `@@factory_options` when any pre-`Proto` const or template
    /// member reads `options`.
    pub options_shape: Option<u32>,
    pub pre_consts: Vec<FactoryPreConst>,
    pub proto_inits: Vec<(String, FactoryProtoSlotInit)>,
    pub members: Vec<FactorySiteMember>,
    /// Bare MIR symbol name (without `@`) of the direct static constructor wrapper.
    pub wrapper_fn: String,
    /// Bare MIR symbol name (without `@`) of the closure thunk stored in the site binding.
    pub thunk_fn: String,
    pub params: Vec<Ty>,
    pub min_args: usize,
    pub rest: bool,
    pub ret_ty: Ty,
    pub ret_fn_node: NodeId,
}

/// What one member of a file module namespace resolves to when viewed through a
/// structural shape or interface witness.
#[derive(Clone, Debug)]
pub enum FileModuleMember {
    Var(SymbolId),
    Func(String),
    Builtin(&'static str, String),
}

#[derive(Default)]
pub struct Analysis {
    pub ty: HashMap<NodeId, Ty>,
    pub repr: HashMap<NodeId, Repr>,
    pub var_ty: HashMap<SymbolId, Ty>,
    /// What a `true` from a function held in a variable proves.
    ///
    /// `const isStr = (v: string | number): v is string => ...` is a closure
    /// rather than a declaration, so its guard cannot travel on `FnSig` the
    /// way a `function`'s does; a `FnTy` carries what a call needs to check
    /// and nothing that decides a branch. The binding is what names it, so
    /// this is keyed by the symbol the way its type is.
    pub var_predicate: HashMap<SymbolId, Predicate>,
    /// The bindings a program's own guard has narrowed: the argument of a
    /// call to a function declaring `v is T` or `asserts v is T`. Every other
    /// narrowing is a test the compiler wrote, so a read of a binding nothing
    /// writes may trust it; one of these keeps the tag test at every read,
    /// because the guard's answer is the program's claim and not a proof.
    pub predicate_narrowed: HashSet<SymbolId>,
    /// Closure parameter patterns whose ABI slot is `unknown`/`any` from an erased
    /// generic callback hint, narrowed to a concrete type from `crates/checker`
    /// inside the closure body: `(erased_abi_ty, concrete_body_ty)`.
    pub checked_param_narrows: HashMap<NodeId, (Ty, Ty)>,
    pub var_repr: HashMap<SymbolId, Repr>,
    pub var_mut: HashMap<SymbolId, bool>,
    pub is_global: HashSet<SymbolId>,
    /// Top-level bindings that some function body actually reads or writes.
    /// Everything else can live in `main`'s frame instead of a module global,
    /// which keeps it in a register across calls the optimiser cannot see into.
    pub captured: HashSet<SymbolId>,
    pub fns: HashMap<String, FnSig>,
    pub classes: HashMap<String, ClassInfo>,
    pub class_order: Vec<String>,
    pub observed_class_properties: HashSet<String>,
    /// Computed-member nodes whose index is provably within bounds.
    pub unchecked: HashSet<NodeId>,
    /// The `Boolean` of `filter(Boolean)`, at the nodes where it stands for a
    /// predicate rather than for a binding a program made.
    ///
    /// A builtin is not a value here, so there is no closure to pass; the
    /// array lowering reads this and asks the element for its truth in place
    /// of the call. The set is what tells the global apart from a `Boolean` a
    /// program declared, which the checker resolved and this did not.
    pub boolean_preds: HashSet<NodeId>,
    /// Methods read off a class as values whose bodies read `this`, by the
    /// class read through and the name. Every override of one under that
    /// class is emitted a second time as `<name>.detached`, the body a call
    /// with no receiver runs, so that it throws where node's does.
    pub detached_reads: HashSet<(String, String)>,
    /// `f.apply(t, list)` on a function value, whose list is read and never
    /// kept: the lowering loads its elements into the call or copies them
    /// into the callee's own rest array.
    pub function_applies: HashSet<NodeId>,
    /// One instantiation of a program-declared extension per receiver type:
    /// the surface, the member and the receiver, to the key its signature is
    /// filed under in `fns`.
    pub ext_instances: HashMap<(String, String, Ty, Vec<Ty>), String>,
    /// The same instantiations in the order they were made, which is what the
    /// builder walks to emit one body each.
    pub ext_bodies: Vec<ExtInstance>,
    /// Every surface and member a program declared an extension for, whether
    /// or not anything calls it.
    ///
    /// Not the same question as `ext_instances`, which holds the ones a call
    /// asked for. The write that gives a member its body emits nothing even
    /// where nothing calls it, so the builder has to know the member exists
    /// rather than that somebody used it: a shim file compiled on its own
    /// otherwise tried to store into a prototype object that is not there.
    pub ext_members: HashSet<(String, String)>,
    /// Which instantiation each extension call reached, by the scope it was
    /// typed in and the call's node. The builder and the representation pass
    /// both read it, for the reason `call_target` exists beside it: a member
    /// with type parameters of its own has no one signature under its name.
    pub ext_targets: HashMap<(u32, NodeId), String>,
    /// A global a `declare global { var x: T }` declared and an assignment
    /// gave a value, by the name a program reads it under.
    pub ext_globals: HashMap<String, ExtGlobal>,
    /// Direct module-global slots backing constant-key `globalThis[K]` reads
    /// and writes when `globalThis` never escapes dynamically. Maps constant
    /// key `K` -> global symbol name (`g.gslot.<hash>`), held at `Ty::Unknown`
    /// initialized to `undefined` (`zeroinitializer`), thread-local when
    /// workers exist.
    pub global_const_slots: HashMap<String, String>,
    /// True when `globalThis` / `global` escapes as a value or is indexed
    /// dynamically, disabling `global_const_slots` so direct slots can never
    /// desync with `ts_global_record`.
    pub global_record_dynamic: bool,
    /// Constant string key resolved before `erase_literal_types` for each
    /// eligible `ComputedMemberExpression` node on `globalThis` / `global`.
    pub global_const_key_nodes: HashMap<NodeId, String>,
    pub unchecked_index: bool,
    /// What the program is being built for. Every byte count the compiler
    /// computes of its own reads the pointer width from here.
    pub target: crate::target::Target,
    /// Layout index for each tuple type that appears in the program.
    pub tuple_shape: HashMap<Vec<Ty>, u32>,
    /// O(1) index of values in `tuple_shape` for `shape_tracks_presence`.
    pub tuple_shape_ids: HashSet<u32>,
    /// Structural object layouts, indexed by `Ty::Shape`.
    pub shapes: Vec<Shape>,
    /// O(1) lookup for runtime `@rec <name>` shapes by canonical `@rec ...` name.
    pub record_shapes: HashMap<String, u32>,
    /// What sqlite said the result columns of a `db.prepare(...)` are, by the
    /// file and the call that wrote it.
    ///
    /// Filled by a pass before the typecheck, because `prepare`'s result *is*
    /// its row: the schema has to be whole before the first statement is
    /// typed, and the `exec` that creates a table is regularly in another file.
    pub sql_rows: HashMap<(FileId, u32), Vec<SqlColumn>>,
    /// The row the binder resolved for the postgres statement written at this
    /// call, by file and by the offset the call starts at.
    ///
    /// The same shape `sql_rows` is and for the same reason, and the answer is
    /// a different thing: sqlite *prepared* the statement, so what it holds is
    /// a database's own answer, where this is a walk over postgres's parse
    /// tree against the `CREATE TABLE` the program's source carries.
    pub pg_rows: HashMap<(FileId, u32), Vec<crate::infer::pgbind::PgColumn>>,
    /// Which reader each field of a row of a `SELECT` takes, in the layout's
    /// own field order.
    ///
    /// It cannot be read off the field's type: a `STRICT INTEGER` and a
    /// `STRICT REAL` are both a `number` here and `sqlite3_column_int64` on a
    /// float truncates it. `intern_sql_row` folds the reader into the
    /// interning key for the same reason, so two rows that read differently
    /// are two layouts.
    pub sql_cells: HashMap<u32, Vec<Cell>>,
    /// Whether any file in the program so much as writes `setReadBigInts`.
    ///
    /// Which of `number` and `bigint` an `INTEGER` is, is a run-time question
    /// wherever that call can be reached, and the cell union names both for
    /// exactly that reason. A program that never writes the name cannot reach
    /// the flag.
    pub sql_bigints: bool,
    /// Discriminated unions, indexed by `Ty::Union`.
    /// Reads `o[k]` of a union of records and layouts, which the builder
    /// makes a switch on the tag and a comparison of the key per layout.
    /// `(f as any)[k]` over a value that holds one of several functions,
    /// with the name `k` is: a property of the closure, read or written.
    pub function_any_keys: HashMap<NodeId, String>,
    pub keyed_unions: HashSet<NodeId>,
    /// `x.f = v as unknown as T` where the field holds `v`'s own type: the
    /// value stored is `v`, from under the assertions.
    pub cast_stores: HashSet<NodeId>,
    pub unions: Vec<UnionInfo>,
    /// Every shape some union in `unions` has as a member. A union's members
    /// are only ever added or copied to another slot, so this only grows.
    pub union_shapes: HashSet<u32>,
    /// Inverted index `shape_id -> union_ids` containing `FieldOwner::Shape(shape_id)`.
    pub shape_unions: HashMap<u32, Vec<u32>>,
    /// Inverted index `union_id -> sum_ids` containing `Ty::Union(union_id)`.
    pub union_sums: HashMap<u32, Vec<u32>>,
    /// True once `union_sums` has been maintained via `index_sum_unions`/`rebuild_union_sums`.
    pub union_sums_indexed: bool,
    /// Literal tag field values recorded per `(shape_id, field_name)` before
    /// `erase_literal_types`, used by `union_arms` for standalone widened
    /// shapes and by `discriminants_agree` for post-erasure `Sum` dispatch.
    pub shape_tags: HashMap<(u32, String), String>,
    /// Literal tag field values recorded per `(class_name, field_name)` before
    /// `erase_literal_types`, so `class_discriminants` still knows a class's
    /// literal `_tag` (e.g. `Fail extends ReasonBase<"Fail">`) after erasure.
    pub class_tags: HashMap<(String, String), String>,
    /// Every class that is a member of a discriminated union, sorted.
    ///
    /// A shape's layout number is its index, which the builder and the
    /// collector both already know. A class has no such index, so it takes one
    /// past every shape, and this list is what makes that number the same on
    /// every run and the same in both halves. Filled once, after inference has
    /// stopped adding shapes, by `number_union_classes`.
    pub union_classes: Vec<String>,
    /// O(1) index into `union_classes` for `Analysis::layout_id`.
    pub union_class_ids: HashMap<String, u32>,
    /// DFS pre-order `[lo, hi]` index interval in `union_classes` for each
    /// class and its descendants, enabling O(1) `instanceof` range checks.
    pub class_subtree: HashMap<String, (u32, u32)>,
    /// The types this program puts in a described `unknown` box, sorted.
    ///
    /// Empty for a program that never widens past `unknown`'s six shapes, and
    /// what makes the seventh member present only where it can be reached:
    /// the narrowing, the printer and the release all read it.
    pub described: Vec<Ty>,
    /// Those of `described` and the classes derived from them that
    /// `JSON.stringify` writes, which the walk of an `unknown` hands back to a
    /// writer the builder emits over them.
    pub json_described: Vec<Ty>,
    pub dynamic_prototypes: std::sync::atomic::AtomicBool,
    pub value_views: std::sync::RwLock<std::collections::BTreeSet<(ValueProducer, Ty, Ty)>>,
    /// Every type `publish` is handed, which is where the emitter writes a
    /// publication walk from and which types' stores carry the guard.
    pub published: std::sync::RwLock<std::collections::BTreeSet<Ty>>,
    /// Every array of a subclass the program hands over as an array of one of
    /// its bases, as `(base, subclass)`. The array crosses as itself, which is
    /// node's, and a store through the base's view that the subclass's array
    /// cannot hold is what `Builder::covariant_guard` stops.
    pub covariant: std::sync::RwLock<std::collections::BTreeSet<(String, String)>>,
    /// Every object type a published value can reach, by `publish_key`,
    /// settled once checking is over: a store into one carries the guard.
    pub published_reach: std::sync::OnceLock<HashSet<String>>,
    /// The pairs of `value_views` that are an async generator read as one of
    /// another element: a promise's are not, though both settle through the
    /// same value slot, and only these say what a generator may be yielding.
    pub generator_views: std::sync::RwLock<std::collections::BTreeSet<(Ty, Ty)>>,
    /// Each layout a value was made at and the layout it went into as a
    /// view: what a write through the view may land on.
    pub view_sources: std::sync::RwLock<std::collections::BTreeSet<(u32, u32)>>,
    /// Structural interface views whose values may cross through an aliased
    /// mutable collection (`Map`/`Set` or shapes stored in one) carrying a
    /// witness of another compatible view. Call sites normalize the witness
    /// through `@ts.view.<id>` (2-instruction fast path when the view matches).
    pub aliased_views: std::sync::RwLock<std::collections::BTreeSet<u32>>,
    /// The same for a class whose instance went into a view, which is
    /// what a view erased into an `unknown` may hand over.
    pub view_classes: std::sync::RwLock<std::collections::BTreeSet<(String, u32)>>,
    /// Generic class instantiations widened into a union member class via
    /// covariant pointer fields (e.g. `Union<Literal>` into `Union<AST>`),
    /// keyed by the union member's class key.
    pub class_widened: std::sync::RwLock<std::collections::BTreeMap<String, std::collections::BTreeSet<String>>>,
    /// Whether some record of a declared value type is held where a
    /// `Record<string, unknown>` is declared. A table then may not hold what
    /// that type says, so a read, a listing and a store through it ask the
    /// table; in a program that never does this they are what they were.
    pub records_widened: std::sync::atomic::AtomicBool,
    /// The same for an array: one of strings, numbers or booleans has gone
    /// into an `unknown`, so every `unknown[]` is read and written through
    /// the array (`mir::ask_widened_arrays`).
    pub arrays_widened: std::sync::atomic::AtomicBool,
    /// What a function of one of node's modules answers called as a method
    /// of a structural type the module was taken as, keyed by the module,
    /// the type's layout and the method's name.
    ///
    /// Written by the relation as it decides the module fits, and read back
    /// by the builder where it writes the witness's entry. The builder cannot
    /// ask the rule again: a string literal type is erased once checking is
    /// over, and `readFile(p, encoding: "utf8")` is by then a read whose
    /// encoding is any text, which the rule refuses.
    pub module_methods: std::sync::RwLock<std::collections::BTreeMap<(String, u32, String), Ty>>,
    /// Resolved members of file modules viewed through a structural layout or
    /// interface witness, keyed by `(file_id, target_shape_id, field_name)`.
    pub file_module_members: HashMap<(FileId, u32, String), FileModuleMember>,
    /// Indices with interchangeable physical layouts, including each index itself.
    pub layout_twins: Vec<Arc<[u32]>>,
    /// Unions with no layout in common, indexed by `Ty::Sum`.
    pub sums: Vec<SumInfo>,
    /// The one sum whose members name it: what an alias that expands into
    /// itself settles on, where the shapes it holds are the ones `unknown`
    /// tags. `None` for a program with no such alias.
    ///
    /// It is `unknown`'s six shapes under `unknown`'s own tags, so a value of
    /// it is one the runtime already knows how to walk; what it is not is
    /// `unknown`, which is those six plus the described box and would take a
    /// `Date` where a JSON document will not.
    pub cell_sum: Option<u32>,
    /// The signatures behind a function type declared as an interface of more
    /// than one call signature, indexed by `FnTy::overloads`.
    ///
    /// The type itself is the widest of them, which is the entry a closure has;
    /// this is what a call is checked against, in declaration order, which is
    /// `tsc`'s rule and what stops the widest from accepting a call no
    /// signature does.
    pub fn_sets: Vec<Vec<Overload>>,
    /// One entry per arrow function or function expression, under the
    /// instantiation it was typed in.
    ///
    /// The scope is what a lambda written inside a generic body needs: two
    /// instantiations are one piece of syntax, so one `NodeId` names two
    /// lifted functions and the emitter would define the second over the
    /// first. Scope zero is the program's own.
    pub lambdas: HashMap<(u32, NodeId), Lambda>,
    /// The fields of a class that hold an arrow taking the instance as its
    /// receiver, by class and name, with the scope and node of the arrow's
    /// lambda: a call through one
    /// is a call to the arrow's body, and the field holds the closure bound to
    /// the instance only once something reads it as a value.
    pub receiver_fields: HashMap<(String, String), (u32, NodeId)>,
    /// A call on the instance through one of those whose arrow has type
    /// parameters of its own, by the scope and node of the call: the arrow
    /// typed again at the call's type arguments, in the scope named.
    pub receiver_field_calls: HashMap<(u32, NodeId), LocalCall>,
    /// The scopes each such arrow was typed again in, by the class whose
    /// constructor builds it and the field's name.
    pub receiver_field_instances: HashMap<(String, String), Vec<u32>>,
    /// Captured variables that are also assigned, so they live in a heap cell
    /// shared between the closure and the frame that declared them.
    pub boxed: HashSet<SymbolId>,
    /// The bindings a closure captures above their own declaration, in the
    /// function that declares both: `const ask = () => clearTimeout(hedge)`
    /// written ahead of `const hedge = ...`. JavaScript captures the binding,
    /// so the closure holds a cell made where it is made and the declaration
    /// below stores into that cell rather than making its own.
    pub late_bound: HashSet<SymbolId>,
    /// The functions of its own family each function declared in a body
    /// names, itself included, by the scope it was typed in and its node.
    ///
    /// A family is the functions one body declares. A declaration is hoisted,
    /// so each may name any other wherever it is written, and a closure
    /// holding the closure that holds it is a cycle counting never frees. So
    /// the ones that name one another share one environment, and a name read
    /// inside one is that environment under the other's code rather than a
    /// capture: these are left out of `Lambda::captures`. A declaration with
    /// an entry here is a member, whether or not the list is empty.
    pub family_refs: HashMap<(u32, NodeId), Vec<SymbolId>>,
    /// A call through an overload-set value whose answer is narrower than the
    /// entry declares, by the call's node. The entry answers the widest of the
    /// set, one closure having one entry, and the signature the call matched
    /// says which member of it: the builder reads that out with the tag
    /// checked rather than taking the widest at its word.
    pub narrow_call: HashMap<(u32, NodeId), Ty>,
    /// Declared `this: T` receiver type for an instance method whose explicit
    /// `this` annotation narrows or views the enclosing class (keyed by
    /// `FnSig::ll_name`). The method's ABI still receives the class instance;
    /// the builder narrows `this` on entry so field/method reads inside the
    /// body match the checked receiver type.
    pub method_this: HashMap<String, Ty>,
    /// `x instanceof Box` where `Box` is generic, by the test's node: the
    /// declaration whose every instantiation the builder asks about, since
    /// JavaScript's `Box` is one class and here it is one per set of type
    /// arguments. The builder reads the list once every instance is made.
    pub instanceof_generic: HashMap<(u32, NodeId), (crate::loader::FileId, NodeId)>,
    /// `#x in obj` private brand checks, by `(scope, node)`: the enclosing
    /// class (or generic declaration) that owns `#x` and whether `#x` is static.
    pub private_in_targets: HashMap<(u32, NodeId), PrivateInTarget>,
    /// Interned `{ source?: string }` shape for ES2026 `JSON.parse` revivers.
    pub json_reviver_ctx_shape: Option<u32>,
    /// Compiled `{ done: boolean, value: unknown }` shape for dynamic generator
    /// and iterator steps boxed into `Ty::Unknown`.
    pub iter_step_shape: Option<u32>,
    /// `Object.assign(C.prototype, source)` calls, by node: the class and
    /// the names copied, for the builder to store into the slots.
    pub proto_assigns: HashMap<(u32, NodeId), (String, Vec<String>)>,
    /// Methods patched via `Object.assign(Target.prototype, { m: fn })`, keyed
    /// by the implementing method body's `ll_name` -> list of `(target_class, method_name, opt_fn_ty)`.
    pub proto_method_overrides: HashMap<String, Vec<(String, String, Ty)>>,
    /// A module's `const` that `Object.create` makes objects out of, by its
    /// declarator: the class holding its properties as prototype slots,
    /// which the builder stores from the value where it is declared.
    pub proto_objects: HashMap<NodeId, String>,
    /// `Object.create(P)` calls, by node: the class the object they make is.
    pub created: HashMap<NodeId, String>,
    /// Per-scope `Object.create(P)` class overrides for generic factory
    /// instantiations (e.g. `MutableHashMap.empty<K, V>()`).
    pub created_scoped: HashMap<(u32, NodeId), String>,
    /// `Object.defineProperty(target, key, desc)` calls unwrapped into a
    /// prototype descriptor by `proto::created_writes`, so call checking and
    /// codegen pass through the target value cleanly.
    pub proto_defines: HashSet<NodeId>,
    /// The class whose slots a class made out of a prototype object reads
    /// what it does not hold itself: the prototype's, and that one's own.
    pub proto_parents: HashMap<String, String>,
    /// A generic method's instance at its type parameters' bounds, by class
    /// and the name it was written as: the member a view reads, where a
    /// call on the class reads its own type arguments instead.
    pub bound_methods: HashMap<(String, String), String>,
    /// A function whose `prototype` the program sets to a prototype object,
    /// by its binding: the class `new` makes of it.
    /// The flag says whether `new` runs the function, which one with an
    /// empty body has nothing to do.
    pub proto_ctors: HashMap<SymbolId, (String, bool)>,
    /// For multi-call factory constructors (`F.prototype = Proto` inside a
    /// factory function), maps constructor `SymbolId` to its local `Proto`
    /// `SymbolId` so closures capturing `F` also capture `Proto` and `new F`
    /// populates the per-instance `@@instance_proto` slot.
    pub proto_ctor_proto_sym: HashMap<SymbolId, SymbolId>,
    /// Structurally detected `SingleShotGen` iterator classes.
    pub single_shot_classes: HashSet<String>,
    /// Prototypes, classes, method `ll_name`s, and `shape:<id>` markers proven
    /// to implement `[Symbol.iterator]()` via `return new <SingleShotGen>(this)`.
    pub single_shot_protos: HashSet<String>,
    /// Function AST nodes proven to be `[Symbol.iterator]() { return new <SingleShotGen>(this) }`.
    pub single_shot_iter_fns: HashSet<NodeId>,
    /// Classes with a `[Symbol.iterator]` not proven to be single-shot.
    pub non_single_shot_iter_classes: HashSet<String>,
    /// Concrete object-literal shapes with a `[Symbol.iterator]` not proven to be single-shot.
    pub non_single_shot_iter_shapes: HashSet<u32>,
    /// Prototype-object classes with a `[Symbol.iterator]` not proven to be single-shot.
    pub non_single_shot_iter_protos: HashSet<String>,
    /// True if any dynamic/untrackable `[Symbol.iterator]` write was observed.
    pub has_unknown_iter_write: bool,
    /// True if an unbranded object literal (no spread, no `~effect/` brand)
    /// with a non-single-shot or dynamic-symbol `[Symbol.iterator]` was typed
    /// as `any`/`unknown`/`Record`, disqualifying unbranded views while
    /// preserving soundness for `~effect/`-branded views.
    pub has_unbranded_non_single_shot_obj: bool,
    /// The same functions by node, for the `this` their bodies write.
    pub ctor_this: HashMap<NodeId, String>,
    /// The cast around such a function where its `const` casts it, which is
    /// the function's own value here.
    pub ctor_inits: HashSet<NodeId>,
    /// `F.prototype = P` for one of them. The store still runs, for a
    /// program that reads `F.prototype`; what it means for `new F` was
    /// settled while compiling.
    pub prototype_writes: HashSet<NodeId>,
    /// Units detected as CommonJS modules (no ESM import/export, writing
    /// `module.exports` or `exports.<name>`).
    pub cjs_units: HashSet<FileId>,
    /// Empty ES5 constructors whose prototype is `Object.create(null)`
    /// (`new Events()` lowers as a null-prototype `Record<string, any>`).
    pub null_proto_ctors: HashSet<SymbolId>,
    /// ES5 prototype classes keyed by their `ClassInfo` name.
    pub es5_classes: HashMap<String, Es5Class>,
    /// Members statically mixed onto a class prototype, keyed by `ClassInfo` name.
    pub class_mixins: HashMap<String, Vec<MixinMember>>,
    /// Specialized prototype-factory call sites, keyed by the site's binding `SymbolId`.
    pub factory_sites: HashMap<SymbolId, FactorySite>,
    /// Specialized prototype-factory call sites indexed by `VariableDeclarator` `NodeId`.
    pub factory_site_decls: HashMap<NodeId, SymbolId>,
    /// Top-level `const` re-export aliases (`const a = b` / `const a = ns.b`) targeting a factory site.
    pub factory_site_aliases: HashMap<SymbolId, SymbolId>,
    /// Deterministic order of specialized prototype-factory call sites.
    pub factory_site_order: Vec<SymbolId>,
    /// Top-level mixin application calls whose work is lowered statically onto the target class.
    pub mixin_calls: HashSet<NodeId>,
    /// Object literals whose members are compiled directly as members of their target class.
    pub mixin_objects: HashSet<NodeId>,
    /// VariableDeclarator node ids of compiled TypeScript enum IIFEs in JS units
    /// (`var E = ((E2) => { E2[E2["A"] = 1] = "A"; return E2; })(E || {})`).
    pub js_enum_decls: HashSet<NodeId>,
    /// Symbols bound by compiled TypeScript enum IIFEs (exported as `Enum`, not `var`).
    pub js_enum_syms: HashSet<SymbolId>,
    /// Constructor `SymbolId` -> `ClassInfo` name for ES5 prototype classes.
    pub es5_ctor_syms: HashMap<SymbolId, String>,
    /// Assignment `NodeId`s that belong to ES5 prototype class definitions
    /// (`F.prototype.m = ...`, `F.prototype = Object.create(null)`, `F.F = F`)
    /// and emit nothing at runtime.
    pub es5_skipped_writes: HashSet<NodeId>,
    /// A `const` whose initialiser only defines one of them and answers it,
    /// `(function () { function F() {} F.prototype = P; return F })()`: the
    /// class, which is the value, by the binding.
    pub ctor_values: HashMap<SymbolId, String>,
    /// Those initialisers, by node, which build nothing but the class value.
    pub class_inits: HashMap<NodeId, String>,
    /// `(x as any)[k]` read through the cast: the member `x` has under `k`,
    /// which is what the cast was hiding from `tsc` and not from the value.
    pub cast_reads: HashSet<NodeId>,
    /// An array of objects handed over where a `readonly` array of a layout
    /// they each have a view into is wanted: the build makes the array of
    /// views. Only under `readonly`, where nothing can store through the copy
    /// and so nothing tells it from the original but `===`.
    pub array_views: HashSet<NodeId>,
    /// `const t = x as Sub` over an `x` of a base class: the assertion at that
    /// node is not tested, and the binding, keyed here with the base, is
    /// tested at each read that needs the subclass. Node never tests an `as`,
    /// so `t.flags` off a value that is only the base is node's answer, and
    /// only a read the base cannot answer stops.
    pub deferred_casts: HashSet<NodeId>,
    pub deferred_bindings: HashMap<SymbolId, String>,
    /// The classes such a binding is typed as. A value held as one may be any
    /// class of its base's, so its release asks the vtable which.
    pub deferred_targets: HashSet<String>,
    /// The object of a read the check stage types as present where the value
    /// is held as one that may be absent: `r.stdout.trim()` over a record
    /// whose `stdout` this compiler knows can be `null`. Node throws its
    /// `TypeError` off such a read, so the build asserts there as `!` does.
    pub implied_present: HashSet<NodeId>,
    /// A name that binds nothing, read under a `@ts-ignore`, by its file and
    /// where it starts: the read throws node's `ReferenceError`.
    pub unbound_reads: HashSet<(FileId, u32)>,
    /// A value the check stage types as `any`, held as a type wider than the
    /// position it is handed to, by its node: the position's type, which the
    /// builder reads it as with an assertion's test.
    pub implied_narrow: HashMap<(u32, NodeId), Ty>,
    /// `json.name` off a value `tsc` types `any` and this compiler holds as an
    /// `unknown`: the property the value has at run time, read by name.
    pub any_reads: HashSet<NodeId>,
    /// Dynamic property writes (`any.prop = v`, `any[k] = v`) lowered via `unknown_member_write`.
    pub any_writes: HashSet<NodeId>,
    /// Dynamic method calls (`any.m(args)`, `any[k](args)`) lowered via closed-world dispatch + `any_fn`.
    pub any_calls: HashSet<(u32, NodeId)>,
    /// Dynamic constructor invocations (`new anyCtor(args)`) lowered via `FnTy::any_ctor()`.
    pub any_news: HashSet<(u32, NodeId)>,
    /// Dynamic `x instanceof CtorVal` where the RHS is a runtime constructor value.
    pub dynamic_instanceof: HashSet<(u32, NodeId)>,
    /// JS dynamic `<local>.prototype.<prop> = rhs` writes ignored in closed-world AOT.
    pub ignored_proto_writes: HashSet<NodeId>,
    /// Concrete classes whose constructor is evaluated as a runtime value.
    pub class_values: HashSet<String>,
    /// A name read off a layout that also takes any other key, where the
    /// layout does not declare it: `m.patchedDependencies` on a
    /// `Record<string, unknown> & { pnpm?: P }`. It is one of the record's,
    /// asked of the value as the program runs.
    pub indexed_reads: HashSet<NodeId>,
    /// A key read off an `unknown` narrowed to a record, where a described
    /// box answers it as the type the box holds would.
    pub described_reads: HashSet<NodeId>,
    /// A `for...of` over a union of iterables.
    pub union_walks: HashSet<NodeId>,
    /// Calls through a method under `!` or `as`, `c.m!(x)` and `(c.m as F)(x)`,
    /// which are the method call once the types are gone.
    pub asserted_methods: HashSet<(u32, NodeId)>,
    /// The order each object literal wrote its properties in, which is how
    /// the builder finds which of its layout's orders the value it makes is.
    pub literal_keys: HashMap<NodeId, Vec<String>>,
    /// A literal spreading a value whose layout was made in more than one
    /// order: which of its entries that spread is, and the order the literal
    /// writes for each of the source's.
    pub spread_orders: HashMap<NodeId, (u32, Vec<Vec<String>>)>,
    /// An object rest over a union, by the rest's node: each member the
    /// value may hold and the layout its rest takes.
    pub rest_members: HashMap<NodeId, Vec<(Ty, Ty)>>,
    /// An object literal that opens by spreading a union, by the literal's
    /// node: each member the value may hold, the layout the literal is built
    /// at for it, and the order it writes that layout's properties in.
    pub spread_members: HashMap<NodeId, Vec<(Ty, Ty, Vec<String>)>>,
    /// A namespace of constants indexed by a key known as the program runs,
    /// `os.constants.signals[signal]`, by the indexing node: the surface,
    /// and the names the key may be, all of its members where it may be any
    /// string.
    pub namespace_index: HashMap<NodeId, (&'static str, Vec<String>, bool)>,
    /// A table method called on a union every member of which has it, by
    /// the call: each member and what its call answers.
    /// Calls whose receiver is `x as T` over a union `T` is one member of,
    /// where every member has the method: the call is made on what `x`
    /// holds, `(request as Request).arrayBuffer()` reaching a `HonoRequest`'s
    /// own. Each member's answer is in `union_calls`.
    pub asserted_receivers: HashSet<NodeId>,
    pub union_calls: HashMap<NodeId, Vec<(Ty, Ty)>>,
    /// A method called through a key that may be one of several names,
    /// `raw[key]()` with `key: "json" | "text"`, by the call: each name the
    /// builder compares the key against, the member it calls, which for a
    /// method with type parameters of its own is an instance's name, and
    /// what that call answers.
    pub keyed_calls: HashMap<(u32, NodeId), Vec<KeyedCall>>,
    /// A method called on an `unknown`, by the call: each type the program
    /// boxes that has the method, and what its call answers, `None` where
    /// the arguments do not fit it and a box holding it stops the call.
    pub described_calls: HashMap<(u32, NodeId), Vec<DescribedArm>>,
    /// A method calling back per element on a union of arrays, by the call:
    /// typed against the array of the members' elements, and made by a
    /// switch on the member.
    pub array_union_calls: HashSet<(u32, NodeId)>,
    /// `Array.prototype.map.call(source, f)`, by the call, which is
    /// `Array.from(source, f)` with the same arguments.
    pub array_prototype_maps: HashSet<(u32, NodeId)>,
    /// Whether the program makes `String` objects, so that a `string` may be
    /// one: `typeof`, `===` and `instanceof String` ask the value then.
    pub string_objects: bool,
    /// The layout every property a `string & L` declares lives in, the record
    /// a `String` object's properties are written to. Fixed where it is first
    /// read or written.
    pub string_props: Option<u32>,
    /// What a position of a union of tuples and arrays holds, by the union
    /// and the position: each member's element there, joined.
    pub sequence_elements: HashMap<(Ty, usize), Ty>,
    /// Class methods whose bodies read `this` or `super`, by symbol: a
    /// method read off an object as a value is called with no receiver, and
    /// one of these throws in node where it reads it.
    pub methods_reading_this: HashSet<String>,
    /// Methods a class declares optional and gives no body, `_final?(cb):
    /// void`, by symbol. The class is constructible all the same: an instance
    /// whose class nothing under it implements the method on reads it as
    /// `undefined`, and a call through one throws node's `TypeError`.
    pub absent_methods: HashSet<String>,
    /// `typeof it.return`, by scope and node, where the receiver is a value
    /// this compiler lays out and the member one of its methods. A method of
    /// one is not a value a program can hold, and the question is answered
    /// `"function"` without reading it, which is what feature tests ask.
    pub native_method_tests: HashSet<(u32, NodeId)>,
    /// An `if` test inside a generic instance whose type there is a literal
    /// boolean, by scope and the test's node: `Symbol.asyncIterator in s`
    /// with `s` an array. The arm it rules out is neither typed nor built in
    /// that instance, being written for the other ones.
    pub folded_tests: HashMap<(u32, NodeId), bool>,
    /// Class methods declared to answer `this`, by symbol. A call on a
    /// subclass answers the subclass, which is what `tsc`'s `this` type is:
    /// `server.on("x", f).listen(80)` with `on` declared on the base.
    pub methods_returning_this: HashSet<String>,
    /// `Object.defineProperty(x, k, { value })` calls that store a field of
    /// `x`'s class, which the constructor's pre-scan declared.
    pub own_defines: HashMap<(u32, NodeId), (String, String)>,
    /// Getter-only own properties defined via `Object.defineProperty`, keyed
    /// by `(class_key, prop_name)` to their resolved value type.
    pub getter_own_defines: HashMap<(String, String), Ty>,
    /// True when `Error` was synthesised rather than declared.
    pub builtin_error: bool,
    /// The standard error subclasses synthesised beside it, in declaration
    /// order. Each needs a constructor of its own, because each stores its own
    /// `name`, and the emitter writes those out from this list.
    pub synth_errors: Vec<String>,
    /// Synthesized inherited Error string methods, by symbol and receiver class.
    pub error_string_methods: HashMap<String, String>,
    /// `import { readFileSync } from "node:fs"` binds a symbol to a builtin.
    pub imports: HashMap<SymbolId, (String, String)>,
    /// `import { Buffer } from "node:buffer"` binds a name the table knows as
    /// a surface rather than as a member: a constructor or a namespace of
    /// statics. Nothing is bound to the symbol, so a lookup through it has to
    /// find the same thing the bare global would, which is what this says.
    pub ns_imports: HashMap<SymbolId, String>,
    /// `import { IncomingMessage } from "node:http"` binds a name whose type
    /// is the module's own rather than the bare global's: `Server` out of
    /// `node:http` is `http.Server` and `Socket` out of `node:net` is
    /// `net.Socket`, where the bare names are `serve`'s and `net/promises`'.
    /// The module and the exported name, so a type position can ask
    /// `api::builtin_type` the qualified question.
    pub class_imports: HashMap<SymbolId, (String, String)>,
    /// `import { ReadStream } from "node:tty"` binds the one stream surface
    /// under `WriteStream`'s name, the two classes being one type here. Which
    /// of them the program named is kept for the one place it shows: a
    /// `new ReadStream(fd)` is a stream `util.styleText` asks no colour depth
    /// of, node's having none to ask.
    pub tty_readers: HashSet<SymbolId>,
    /// `import * as fs from "node:fs"` and `import * as m from "./m"` bind a
    /// symbol to a whole module.
    pub namespaces: HashMap<SymbolId, Dep>,
    /// What crosses a worker file's port, each way: what the thread that
    /// started it sends, and what it sends back. `src/infer/ports.rs` reads
    /// both off the annotation on the `message` listener at each end, and a
    /// side nothing annotated is `number`, which is what a `postMessage` took
    /// before any of this.
    pub ports: HashMap<FileId, (Option<Ty>, Option<Ty>)>,
    /// What `workerData` is in a worker's own file, where every `new Worker`
    /// naming it hands over one type. See `ports::fill_worker_data`.
    pub worker_data: HashMap<FileId, Ty>,
    /// Every file a worker handed its file as a value may run, under the
    /// path the running program finds it by. Empty where no `new Worker` is.
    pub worker_files: Vec<(String, FileId)>,
    /// The same pair for a `MessageChannel`, keyed by the `new` that made it.
    ///
    /// A worker's pair is keyed by its *file*, which is what joins two files
    /// that never read each other. A channel has no file, so what stands in
    /// for one is the expression: `const ch = new MessageChannel()` is where
    /// the two ends meet, and `ch.port1` and `ch.port2` are how a program
    /// names them.
    pub channels: HashMap<NodeId, (Option<Ty>, Option<Ty>)>,
    /// The same pair for an `AudioWorkletNode` and its processor, keyed by
    /// the processor's name: what the node sends, which the processor hears,
    /// and what the processor sends back. The name is where the two meet, as
    /// a worker's file is: one end writes it at `new AudioWorkletNode(context,
    /// "name")` and the other at `registerProcessor("name", Class)`.
    pub worklet_ports: HashMap<String, (Option<Ty>, Option<Ty>)>,
    /// The processor names a class's instances talk to: a processor class's
    /// from each `registerProcessor` naming it, a node subclass's from what
    /// its constructor hands `super`.
    pub worklet_class_names: HashMap<String, Vec<String>>,
    /// The name a binding made by `new AudioWorkletNode(context, "name")`
    /// talks to.
    pub worklet_node_bindings: HashMap<SymbolId, String>,
    /// `AudioWorkletNode` and `AudioWorkletProcessor` by class key, where the
    /// program reaches the libraries that declare them.
    pub worklet_bases: (Option<String>, Option<String>),
    /// `AudioWorklet` by class key, whose `port` is the main thread's end of
    /// the conversation with the worklet's global scope, and the scope's own
    /// `port` binding, the other end. One conversation a program: every
    /// context's scope is made of the same files.
    pub worklet_scope: (Option<String>, Option<SymbolId>),
    /// What each `.port` read on a node or a processor answered, which the
    /// builder reads back: the library declares one `MessagePort` for every
    /// node, and the pair is the processor's.
    pub worklet_port_types: HashMap<NodeId, Ty>,
    /// A spread argument that is an iterable but not an array, by the node of
    /// what it spreads, and the element the array gathered from it holds:
    /// `f(...set)` is `f(...[...set])`, which is what node does.
    pub spread_elems: HashMap<NodeId, Ty>,
    /// A method call on a tuple, by the call's node, and the array its
    /// receiver is copied into for it: a tuple's methods are an array's.
    pub tuple_receivers: HashMap<NodeId, Ty>,
    /// The files `audioWorklet.addModule(...)` names, each under the key the
    /// running program looks it up by: `runtime/audio_worklet.c` is handed the
    /// table and the module's entry point beside each.
    pub worklet_modules: Vec<(String, crate::loader::FileId)>,
    /// An imported binding names the exporting file's binding. Resolving a
    /// reference through this is what makes the two one variable, so an
    /// exported `let` is not copied at the module boundary.
    pub alias: HashMap<SymbolId, SymbolId>,
    /// Enum layouts, by their global key.
    pub enums: HashMap<String, EnumInfo>,
    pub enum_scope: Vec<HashMap<String, String>>,
    /// Per file, the global key of every top-level function name in scope,
    /// including the ones an `import` brought in. Two files may each declare a
    /// `parse`, so the name a call site writes is not the key `fns` holds.
    pub fn_scope: Vec<HashMap<String, String>>,
    pub class_scope: Vec<HashMap<String, String>>,
    /// Each file's generic class names, to the declaration each names. A
    /// generic class has no key of its own, so `class_scope` holds none.
    pub generic_class_decls: Vec<HashMap<String, (crate::loader::FileId, NodeId)>>,
    /// The one instantiation of a generic declaration whose statics are the
    /// class's, by declaration. JavaScript's `Box` is one class with one
    /// `Box.count`; here every instantiation reads and writes this one's,
    /// which a static may do because it cannot name a type parameter.
    pub static_home: HashMap<(crate::loader::FileId, NodeId), String>,
    /// Every other instantiation of such a declaration, to that home.
    pub static_level: HashMap<String, String>,
    /// The binding behind a global whose `lib/` file exports one of its own
    /// name, by that name.
    ///
    /// `Temporal` is a namespace: `Temporal.Instant` is a member of the
    /// module and the global itself is not a value. `navigator` and
    /// `GPUBufferUsage` are the other shape, which is what the WebGPU
    /// specification and every page have: the global *is* the object, and
    /// `GPUBufferUsage.STORAGE` is a property read rather than an export
    /// lookup. A file that names one has the module as a dependency it never
    /// wrote, so the reference resolves to no symbol of its own and this is
    /// where the exporting file's is. Keyed by that file as well as the name,
    /// since a worklet's realm and a page's may give one name two libraries.
    pub global_values: HashMap<(FileId, String), SymbolId>,
    /// Per file, what each exported name names once types are gone, which is
    /// what a namespace member access resolves against.
    pub exports: Vec<HashMap<String, ExportVal>>,
    /// Per file, the names it re-exports from a builtin module by name,
    /// `export { join } from "node:path"`, and the member each is there.
    pub builtin_exports: Vec<HashMap<String, (&'static str, String)>>,
    /// Per file, the builtin modules it re-exports whole, `export * from
    /// "node:path"`. A name the file exports itself wins over these, as an
    /// `export *` loses to a local export in the specification.
    pub builtin_stars: Vec<Vec<&'static str>>,
    /// The file over each table module that has one, `fs` and
    /// `lib/node/fs.ts`: a name the file declares is the file's, and every
    /// other name the table's.
    pub overlays: HashMap<&'static str, FileId>,
    /// The names each overlay declares, read off its top level.
    pub overlay_names: HashMap<&'static str, HashSet<String>>,
    /// Each file as a diagnostic names it, for a namespace held as a value.
    pub file_names: Vec<String>,
    /// For each `for` statement whose induction variable this pass bounded,
    /// the arrays a length test outside the loop would let the stores inside
    /// it stop growing. Keyed by the statement so the builder can split the
    /// loop in two, one copy with the growth check and one without.
    pub loop_guards: HashMap<NodeId, LoopGuard>,
    /// The same for a loop whose range is computed. See [`SliceGuard`].
    pub slice_guards: HashMap<NodeId, SliceGuard>,
    /// What a generic function's body means for one set of type arguments.
    ///
    /// Two instantiations are the same syntax, so they carry the same
    /// `NodeId`s and the same `SymbolId`s, and typing the body twice would
    /// overwrite what the first pass found. The scope keeps them apart. Scope
    /// zero is the program's own, which is everything that is not generic, and
    /// it stays in the plain maps so that nothing else pays for this.
    pub scoped_ty: HashMap<(u32, NodeId), Ty>,
    pub scoped_repr: HashMap<(u32, NodeId), Repr>,
    /// The signatures an overload set declares, under the key its
    /// implementation is registered as.
    ///
    /// TypeScript checks a call against these and never against the
    /// implementation, whose parameter list is the union of theirs and is not
    /// callable. Here the implementation is still the only body, so what these
    /// add is which argument lists a call may write: an arity the signatures
    /// do not name is a call the implementation would otherwise accept.
    pub overloads: HashMap<String, Vec<Overload>>,
    /// The field a computed index names, where checking settled which one.
    ///
    /// `o[k]` reaches a fixed offset whenever `k`'s type is one literal, which
    /// is what makes `get<T, K extends keyof T>(o, k)` a field load rather
    /// than a lookup. The name cannot be read back off the node's type because
    /// `erase_literal_types` has run by then and every `StrLit` is a `string`,
    /// so what checking proved is recorded here instead.
    ///
    /// Scoped for the reason `scoped_ty` is: two instantiations of one generic
    /// are the same syntax and settle on different keys.
    pub index_key: HashMap<NodeId, IndexKey>,
    pub scoped_index_key: HashMap<(u32, NodeId), IndexKey>,
    /// The layout a literal with accessors is built at, by the literal:
    /// its data properties and the functions behind each accessor. What the
    /// program sees is a view over it. Scoped as `scoped_ty` is.
    pub accessor_layouts: HashMap<NodeId, u32>,
    pub scoped_accessor_layouts: HashMap<(u32, NodeId), u32>,
    /// The text a top-level `const` was written with, where it was written
    /// with a string.
    ///
    /// A computed key is read rather than typed, the way `[Symbol.iterator]`
    /// already is: `const TypeId = "~effect/BigDecimal"` names a property here
    /// however the value's type widens, which is `tsc`'s rule for a `const`
    /// binding and the only thing a brand written that way can mean. Kept by
    /// symbol so a key naming an imported one reaches the same string.
    pub const_str: HashMap<SymbolId, String>,
    /// Which of those were written as a number, `const MAX = 64`: a key all
    /// the same, and a `number` as a value.
    pub const_num: HashSet<SymbolId>,
    /// The same by the file and name it was declared under, which is how a key
    /// written `[Internal.TypeId]` reaches it: a namespace member is a name in
    /// another file rather than a binding in this one.
    pub const_str_at: HashMap<(FileId, String), String>,
    /// The property a computed key names, where checking settled which one.
    ///
    /// `[TypeId]` is a name whenever `TypeId`'s type is one literal, which is
    /// what `tsc` calls a late-bound name and takes from the key's type
    /// exactly this way. Recorded rather than derived twice, because the
    /// builder asks the same question of the same syntax and a second answer
    /// would put the value in a slot the layout reserved for another name.
    pub key_names: HashMap<NodeId, String>,
    pub scoped_key_names: HashMap<(u32, NodeId), String>,
    pub scoped_var_ty: HashMap<(u32, SymbolId), Ty>,
    /// How a variable declared inside an instantiated body holds its
    /// `number`. A module global is not in here: it is one variable whichever
    /// instantiation reads it, so it keeps its answer in `var_repr`.
    pub scoped_var_repr: HashMap<(u32, SymbolId), Repr>,
    /// Every instantiation a call site asked for, in the order they were
    /// asked. The builder emits one body each.
    pub instances: Vec<FnInstance>,
    /// Every instantiation of a generic class the program asked for. The
    /// builder emits its constructor and its methods, exactly as it does for a
    /// class the program declared without parameters.
    pub class_instances: Vec<ClassInstance>,
    /// Classes evaluated inside a function, keyed by syntax and type scope.
    /// Their layout is static, but their constructor and captures are values.
    pub local_class_nodes: HashMap<(u32, NodeId), String>,
    /// Declared visibility, kept apart from runtime storage and inherited layouts.
    pub class_member_visibility: HashMap<String, HashMap<String, bool>>,
    pub class_closures: HashMap<String, ClassClosure>,
    /// Concrete callable origins, independent of public structural views.
    /// Returned functions let curried factories retain their final constructor.
    pub callable_returns: HashMap<String, CallableOrigin>,
    pub callable_calls: HashMap<(u32, NodeId), CallableOrigin>,
    pub callable_values: HashMap<SymbolId, CallableOrigin>,
    pub static_alias_calls: HashSet<(u32, NodeId)>,
    /// A call to a function whose whole body is its one parameter, by the
    /// call's node: `Struct.lambda`'s `(f): L => f as any`. The call is its
    /// argument, in the checker and in the builder, which is what lets the
    /// argument keep the type the annotation gives it where the identity's
    /// own instance could only answer `unknown` for an `any`.
    pub identity_calls: HashSet<(u32, NodeId)>,
    /// A call to a generic function declared inside a body, by the scope it
    /// was typed in and its node: the scope the instance it names was typed
    /// in, and that instance's signature. Each set of type arguments is the
    /// function's body typed again under a scope of its own, the way a
    /// generic function's is, and a closure of its own made where the
    /// function is declared.
    pub local_calls: HashMap<(u32, NodeId), LocalCall>,
    /// The instance scopes of each such function, by the scope its
    /// declaration was typed in and its binding.
    pub local_instances: HashMap<(u32, SymbolId), Vec<u32>>,
    pub class_base_signatures: HashMap<String, crate::ty::FnTy>,
    /// The wider layouts a slot of each layout may be holding: every pair the
    /// relation licensed by the prefix rule, keyed by the narrower one and
    /// closed under layouts that are the same under another index.
    ///
    /// A release goes by the slot's type, and the slot's type is the
    /// narrower one, so without this a wider value released through it would
    /// free the wrong size and leave the fields past the prefix undropped.
    /// The emitter reads it twice: a layout on either side of a pair writes
    /// its number into the header at allocation, and a release through the
    /// narrower one reads the number back and runs the release it names.
    /// Recorded rather than recomputed so that only what a program actually
    /// widens pays for either.
    pub widened: HashMap<u32, Arc<[u32]>>,
    /// O(1) union of all target shape ids appearing in `widened.values()`.
    pub widened_targets: HashSet<u32>,
    /// The layouts that are views: every value of one is a witness, its
    /// members read through a table, because a value of another layout
    /// was written into it by having the members and not the offsets.
    /// Decided by one pass of the analysis and read by the next.
    pub viewed: HashSet<u32>,
    pub class_own_members: HashMap<String, HashSet<String>>,
    pub local_class_symbols: HashMap<(u32, SymbolId), String>,
    pub method_instances: Vec<MethodInstance>,
    /// The instantiation each call to a generic function resolved to, by the
    /// call's node and the scope it was typed in.
    ///
    /// The call site and the emitter have to agree about which body a set of
    /// type arguments picked, and inference is where that is worked out, so
    /// this is where the answer is written down rather than worked out twice.
    pub call_target: HashMap<(u32, NodeId), String>,
    /// A call `call_target` sends to a generic method that classes under the
    /// receiver's declare again: each of those, deepest first, with the member
    /// of its own the call reaches there, either the instance at the same type
    /// arguments or a method written without any. The builder tests the
    /// receiver against each in turn, a vtable slot being one per member name
    /// and these one per set of type arguments.
    pub generic_overrides: HashMap<(u32, NodeId), Vec<(String, String)>>,
    /// The body a generic name read as a *value* stands for.
    ///
    /// A slot holds one closure with one entry, so what goes in it is the
    /// instantiation at the widest each parameter admits, which is the same
    /// erasure a generic signature written as a type already gets. Recorded
    /// here for the reason `call_target` is: the builder reaches the body the
    /// checker picked rather than working the answer out a second time.
    pub fn_value: HashMap<(u32, NodeId), String>,
    /// Every `.wasm` module the program imports, in the order the loader
    /// reached them, which is the order their instantiation runs in.
    pub wasm: Vec<crate::wasm::Instance>,
    /// The keys in `fns` that name a wasm export.
    ///
    /// Their representations are the module's own and cannot move: the wrapper
    /// takes an `i32` parameter as an integer because that is what it is, and
    /// the demotion the fixpoint applies to a body it can rewrite would leave
    /// the call site passing a double to a function expecting an integer.
    pub wasm_fns: HashSet<String>,
    /// The declaration file of each Node-API addon, by the addon it describes.
    ///
    /// Two questions read this. Whether a value may leave a declaration file,
    /// which it may exactly when an addon is what carries the code; and which
    /// addon a wrapper belongs to, which is what the emitter writes the
    /// registration and the export resolve from.
    pub napi_dts: HashMap<crate::loader::FileId, u32>,
    /// Every function key that is a Node-API export, and which addon and name
    /// it is. The signature in `fns` is the declaration's; what these add is
    /// where the body comes from, which is a wrapper the emitter writes.
    pub napi_fns: HashMap<String, (u32, String)>,
    /// Static native C/C++ functions declared in `[native].bindings` `.d.ts` files,
    /// keyed by `FnSig::ll_name` (`@ts.native.<file>.<export>`).
    pub native_fns: HashMap<String, Arc<crate::ty::NativeSig>>,
    /// Every parsed native declaration with its group index and source span,
    /// consumed by compile-time `abi-header` verification.
    pub native_decls: Vec<(usize, crate::loader::FileId, Span, Arc<crate::ty::NativeSig>)>,
    /// An export whose signature says something this boundary cannot carry,
    /// and the sentence the program gets. Reported where the import is written
    /// rather than here, which is the line a reader can act on.
    pub napi_refused: HashMap<String, String>,
    /// The addons themselves, so the emitter can write the registration and
    /// `main.rs` can hand each `.node` file to the linker.
    pub napi_addons: Vec<crate::loader::Addon>,
    /// Every class key an addon's declarations export, and which addon. A
    /// member read on one is a call across the boundary rather than a load at
    /// an offset, and `new` resolves the class value off that addon's exports.
    pub addon_classes: HashMap<String, u32>,
    /// Every pattern the program writes, and which one each literal and each
    /// `const` bound to one is.
    ///
    /// A pattern is compiled where it is written, so what a use of it needs is
    /// the index: the emitter writes one matcher per entry and a call site
    /// names it.
    pub regexes: Vec<crate::regex::Regex>,
    pub regex_at: HashMap<NodeId, u32>,
    pub regex_of: HashMap<SymbolId, u32>,
    /// A `const` bound to an object over a pattern written down, `g` or `y`
    /// making it one: the pattern is still known, for what does not read the
    /// object's `lastIndex`.
    pub regex_object_of: HashMap<SymbolId, u32>,
    /// `x ?? {}` and `x || {}` destructured by an object pattern: each name
    /// is read off `x` where it is there and is `undefined` where it is not,
    /// which is the type `tsc`'s literal normalisation gives the union. No
    /// object is built for the `{}`.
    pub empty_fallback: HashSet<NodeId>,
    /// `...(a && { x })` and `...(maybe)`: a spread of what may be falsy or
    /// nullish, which spreads nothing then. The literal's fields from it are
    /// optional, and the builder copies them only where the value is there.
    pub conditional_spreads: HashSet<NodeId>,
    pub scoped_conditional_spreads: HashSet<(u32, NodeId)>,
    /// `...(x as any)` in a literal built at a declared layout: a spread of
    /// a value whose properties are not known until the program runs. The
    /// builder asks it for each property the layout declares.
    pub dynamic_spreads: HashSet<NodeId>,
    pub scoped_dynamic_spreads: HashSet<(u32, NodeId)>,
    /// The views an assertion made, `doc as Manifest`, each with the layout
    /// that was asserted: a spread of such a view copies the object behind
    /// it, which may hold more than either type declares.
    pub asserted_views: Vec<(u32, u32)>,
    /// What each `Intl` construction resolved its options to, and which one a
    /// `resolvedOptions()` belongs to.
    ///
    /// The same pair the patterns above use, and for the same reason: the
    /// answer is decided where the options were written, so a member reached
    /// on a value has to find the construction that made it. A `new`
    /// expression is one, a `const` bound to one is one, and anything else is
    /// refused by name.
    pub intl_opts: Vec<crate::intl::Resolved>,
    pub intl_at: HashMap<NodeId, u32>,
    pub intl_of: HashMap<SymbolId, u32>,
    /// The functions written as a `JSON.stringify` replacer. What one answers
    /// is walked as a plain value, so a list or an object it builds is made
    /// plain as it leaves: the type is in hand there and gone at the walk.
    pub json_replacers: HashSet<NodeId>,
    /// Which generic declaration and arguments produced each layout.
    ///
    /// It is the reverse of interning, and what reads it is inference: given a
    /// value that turned out to be some layout, and a parameter declared as
    /// `G<T>`, this is what says the layout is a `G` and what its `T` was.
    pub shape_origin: HashMap<u32, (String, Vec<Ty>)>,
    /// The same, for a class: which generic declaration and arguments produced
    /// each instantiation. `Box<number>` is a class of its own with a name of
    /// its own, so a parameter declared `Box<A>` has nothing in the value to
    /// read `A` off without this.
    pub class_origin: HashMap<String, (String, Vec<Ty>)>,
    /// Where each class the program declares is written, and the type
    /// arguments of the instantiation it is: what the check stage is handed
    /// for a value of it, so a type written over one is decided at that class.
    pub class_declarations: HashMap<String, (crate::loader::FileId, NodeId, Vec<Ty>)>,
    /// Module bindings that are the global of their own name,
    /// `const Array = globalThis.Array`: one value in JavaScript, so a
    /// reference to the binding resolves as the bare global does.
    pub global_aliases: HashSet<SymbolId>,
    /// How a `number` living in an array's payload is held.
    ///
    /// `number[]` is one type, so a function taking one sees every array in
    /// the program and two of them cannot disagree. That rules out making the
    /// representation a property of the allocation site, which would turn an
    /// ordinary assignment between two sites into a type error. It is a
    /// whole-program property instead: `Int` until the first store the
    /// fixpoint cannot prove integral, and `F64` for the rest of the
    /// compilation. One fractional array therefore slows every array, which is
    /// the price of never having to ask whether two of them agree.
    pub num_elem: Repr,
    /// Every class the program constructs.
    ///
    /// A receiver can only be a class something made, so a hierarchy with one
    /// concrete member has one implementation of each of its methods however
    /// many declare one. That is what makes an eight-deep chain of overrides,
    /// with a leaf that is the only thing anyone builds, a direct call.
    ///
    /// Seeded with the classes the runtime builds without the program writing
    /// `new`: it is handed `Error`'s layout and vtable and fills one in
    /// itself, and a cancelled task raises a `CancellationError` the same way.
    pub instantiated: HashSet<String>,
    /// Classes declared in a file no thread evaluates, which a type names
    /// and nothing runs: no call dispatches to one, and none of their bodies
    /// is built.
    pub unbuilt_classes: HashSet<String>,
    /// Synthetic base classes created by `class_for_shape` for dynamic factory
    /// heritage (`class X extends factory(...)`). Their declared statics live
    /// on the runtime base constructor closure rather than static globals.
    pub shape_classes: HashSet<String>,
    /// `class_order` with those classes still in it, for laying out structs.
    pub layout_order: Vec<String>,
}

/// What a loop over a computed range has to prove outside itself before the
/// accesses inside it can stop checking.
///
/// `for (let i = from; i < to; i++) a[i]` is in range exactly when
/// `from >= 0 && to <= a.length`, which is one test rather than one per
/// element. That is the shape every parallel kernel's slice has, and it is
/// worth 2x: a bounds branch in the body is on its own enough to stop the
/// vectoriser.
#[derive(Clone)]
pub struct SliceGuard {
    /// The names the loop runs between. Both are read again outside the loop,
    /// which is safe because both are plain names rather than expressions.
    pub from: SymbolId,
    pub to: SymbolId,
    /// Whether `from` is the induction variable itself, a binding from before
    /// the loop that the loop's own initialiser may move: the test is then
    /// made after the initialiser runs, and each copy of the loop starts
    /// without it.
    pub after_init: bool,
    /// The arrays the range has to be inside: a typed array whose length is
    /// under a name, or any array the body neither assigns nor shrinks, and a
    /// body with a call in it is not a slice at all.
    pub arrays: Vec<SymbolId>,
    /// The accesses the test makes safe. The fast copy reads them without a
    /// check and the slow copy reads them exactly as it did, which is what
    /// lets the *type* stay what the checker decided once.
    pub accesses: Vec<NodeId>,
}

/// What a loop has to prove outside itself before the stores inside it can
/// stop checking whether they grow an array.
#[derive(Clone)]
pub struct LoopGuard {
    /// The array whose length bounds the loop, so `bound.length` is how far
    /// the induction variable goes.
    pub bound: SymbolId,
    /// The other arrays a store in the body indexes at that variable. Each one
    /// long enough is what the guard tests.
    pub guarded: Vec<SymbolId>,
}

/// The name an object type is filed under in `Analysis::published_reach`.
fn publish_key(t: &Ty) -> Option<String> {
    match t {
        Ty::Shape(i) => Some(format!("S{i}")),
        Ty::Class(c) => Some(format!("C{c}")),
        Ty::Array(_) | Ty::Set(_) | Ty::Map(..) | Ty::Dict(_) | Ty::Tuple(_) => Some(format!("{t}")),
        _ => None,
    }
}

/// What `Analysis::iteration_protocol` answers: the iterator, what its `next`
/// takes and answers, and the `value` of each kind of step, those that hand a
/// value over and those that end the walk with one.
#[derive(Clone, Debug)]
pub struct IterationProtocol {
    pub iterator: Ty,
    pub next_params: Vec<Ty>,
    pub next_rest: bool,
    pub step: Ty,
    pub yielded: Vec<Ty>,
    pub returned: Vec<Ty>,
}

/// A discriminated union of object shapes.
///
/// Every member is a layout, and every member gives the discriminant field a
/// different string literal type. That is what makes `r.status === "rejected"`
/// decide which layout `r` is, and it is why a union of two classes with no
/// such field is rejected rather than guessed at.
#[derive(Clone)]
pub struct UnionInfo {
    /// The discriminant's field name, the same in every member.
    pub tag: String,
    /// One entry per member: the literal its discriminant holds, and the
    /// layout it is. In declaration order, and what the object's `kind` word
    /// carries is that layout's number, which `Analysis::layout_id` answers.
    ///
    /// A layout rather than a shape index, because a class is a layout too and
    /// a union of classes is what `type AST = Declaration | Null | ...` is
    /// wherever an interface stands beside a class of its name.
    pub members: Vec<(String, FieldOwner)>,
    /// The discriminant is a whole number rather than a string. The literal
    /// above is its decimal text either way, the word written into the object
    /// being the member's position and not the literal, so one table serves
    /// both; this is what a read of the tag needs to answer with the type the
    /// program wrote.
    pub numeric: bool,
}

impl UnionInfo {
    pub fn member_of(&self, lit: &str) -> Option<FieldOwner> {
        self.members.iter().find(|(l, _)| l == lit).map(|(_, s)| s.clone())
    }
}

/// A union whose members share no layout: `string | number`, `Map<K, V> | [K, V][]`.
///
/// A value is a pointer to an eight-byte cell holding one member, and the
/// position of that member in this list is the tag written into the cell's
/// `kind` word. So the list is three things at once: what a narrowing looks a
/// member up in, what the widening writes a tag from, and what the drop
/// switches on. It is in canonical order rather than the order the type was
/// written, so two spellings of one union agree about which tag is which.
#[derive(Clone)]
pub struct SumInfo {
    pub members: Vec<Ty>,
}

/// One `<T extends C = D>`, as the two things a use of it needs: what it must
/// satisfy, and what it is when the use says nothing.
#[derive(Clone)]
pub struct TypeParam<'a> {
    pub name: String,
    pub constraint: Option<&'a TSType<'a>>,
    pub default: Option<&'a TSType<'a>>,
    /// `<const T>`, which asks that what a call site reads for it keeps the
    /// literal types the value was written with. Without it
    /// `{ type: "number" }` is a `{ type: string }` and every conditional over
    /// it answers for the whole of `ArgType`.
    pub is_const: bool,
}

/// The syntax a generic function is written as.
///
/// A `function f<T>(...)` and a `const f = <T>(...) => ...` are one thing
/// here: a declaration with type parameters that the compiler can compile
/// again once a call site says what they are. Everything below reads the two
/// through the same six questions, so nothing downstream has to know which
/// one it was handed.
#[derive(Clone, Copy)]
pub enum GenericSyntax<'a> {
    Fn(&'a Function<'a>),
    Arrow(&'a ArrowFunctionExpression<'a>),
    /// A signature written as a type, over a body written elsewhere: the
    /// annotation of `const f: <T>(x: T) => T = (x) => x`, or the one call
    /// signature of `const f: { <T>(x: T): T } = ...`. Never a body.
    FnType(&'a TSFunctionType<'a>),
    Sig(&'a TSCallSignatureDeclaration<'a>),
}

impl<'a> GenericSyntax<'a> {
    pub fn function_kind(&self) -> crate::ty::FunctionKind {
        match self {
            Self::Arrow(_) => crate::ty::FunctionKind::Arrow,
            Self::Fn(f) if f.generator => crate::ty::FunctionKind::Generator,
            Self::Fn(f) if !f.r#async => crate::ty::FunctionKind::Ordinary,
            _ => crate::ty::FunctionKind::NonConstructor,
        }
    }

    pub fn arguments_use(&self) -> ArgumentsUse {
        let Self::Fn(f) = self else { return ArgumentsUse::None };
        if closure::params_bind_arguments(&f.params) {
            return ArgumentsUse::None;
        }
        self.body().map_or(ArgumentsUse::None, |body| body.arguments_use())
    }

    pub fn reads_arguments(&self) -> bool {
        self.arguments_use() != ArgumentsUse::None
    }

    pub fn params(&self) -> &'a FormalParameters<'a> {
        match self {
            Self::Fn(f) => &f.params,
            Self::Arrow(a) => &a.params,
            Self::FnType(f) => &f.params,
            Self::Sig(c) => &c.params,
        }
    }

    pub fn this_param(&self) -> Option<&'a TSThisParameter<'a>> {
        match self {
            Self::Fn(f) => f.this_param.as_deref(),
            Self::Arrow(_) => None,
            Self::FnType(f) => f.this_param.as_deref(),
            Self::Sig(c) => c.this_param.as_deref(),
        }
    }

    pub fn return_type(&self) -> Option<&'a TSTypeAnnotation<'a>> {
        match self {
            Self::Fn(f) => f.return_type.as_deref(),
            Self::Arrow(a) => a.return_type.as_deref(),
            Self::FnType(f) => Some(&f.return_type),
            Self::Sig(c) => c.return_type.as_deref(),
        }
    }

    pub fn type_parameters(&self) -> Option<&'a TSTypeParameterDeclaration<'a>> {
        match self {
            Self::Fn(f) => f.type_parameters.as_deref(),
            Self::Arrow(a) => a.type_parameters.as_deref(),
            Self::FnType(f) => f.type_parameters.as_deref(),
            Self::Sig(c) => c.type_parameters.as_deref(),
        }
    }

    pub fn is_async(&self) -> bool {
        match self {
            Self::Fn(f) => f.r#async,
            Self::Arrow(a) => a.r#async,
            Self::FnType(_) | Self::Sig(_) => false,
        }
    }

    /// An arrow cannot be one, `function*` being the only syntax that writes
    /// a generator.
    pub fn is_generator(&self) -> bool {
        matches!(self, Self::Fn(f) if f.generator)
    }

    pub fn span(&self) -> Span {
        match self {
            Self::Fn(f) => f.span,
            Self::Arrow(a) => a.span,
            Self::FnType(f) => f.span,
            Self::Sig(c) => c.span,
        }
    }

    pub fn node_id(&self) -> NodeId {
        match self {
            Self::Fn(f) => f.node_id(),
            Self::Arrow(a) => a.node_id(),
            Self::FnType(f) => f.node_id(),
            Self::Sig(c) => c.node_id(),
        }
    }

    /// Whether there is a body to compile. An overload signature, a `.d.ts`
    /// declaration and a signature written as a type have none; an arrow
    /// always has one.
    pub fn has_body(&self) -> bool {
        match self {
            Self::Fn(f) => f.body.is_some(),
            Self::Arrow(_) => true,
            Self::FnType(_) | Self::Sig(_) => false,
        }
    }

    /// The body, as the block or the single expression it is written as.
    pub fn body(&self) -> Option<LamBody<'a>> {
        match self {
            Self::Fn(f) => f.body.as_deref().map(LamBody::Block),
            Self::Arrow(a) => Some(match &a.body {
                ArrowFunctionBody::FunctionBody(b) => LamBody::Block(b),
                other => LamBody::Expr(
                    other.as_expression().expect("an arrow body is a body or an expression"),
                ),
            }),
            Self::FnType(_) | Self::Sig(_) => None,
        }
    }
}

/// A signature read again after every class has its base: a function or a
/// static, under its key in `Analysis::fns`, or a method under its class.
pub enum DeferredSig {
    Fn(String),
    Method(String, String),
}

/// Which half of `declare_consts` to run: `Infer::declare_consts` says why
/// there are two.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ConstStage {
    Names,
    Types,
}

/// Where a call's arguments are read from and what it answers, which is the
/// declaration's half of working out a type argument. One value because the
/// three travel together and are read together.
#[derive(Clone, Copy)]
pub struct Decl<'a> {
    pub params: &'a [FormalParameter<'a>],
    pub rest: Option<&'a TSType<'a>>,
    /// The result, which is what the position a call sits in is matched
    /// against. `None` for a `new`, whose answer is the class and not a type
    /// the declaration wrote.
    pub ret: Option<&'a TSType<'a>>,
}

/// A call signature with type parameters of its own, on a value.
///
/// A signature's own parameters are bound to their constraints where the
/// value's type is read, because a closure is one entry and the entry has
/// to be typed at something. That is the ABI and it stays; what it loses is
/// the call. `<const Fields extends Struct.Fields>(tag, fields)` read at its
/// bound checks the literal against a `Record<string, Constraint>` slot,
/// where a bound asks for the members, and answers the return at the bound
/// where `tsc` answers the fields the literal wrote. So the syntax is kept
/// beside the erased member and read again at each call, the way a generic
/// `function`'s is: `read_type_args` binds the parameters from the
/// arguments, the signature is resolved under them, and the call answers
/// that, recorded in `Analysis::narrow_call` for the builder to read out of
/// the entry's own answer.
///
/// `env` is the type parameters in scope where the signature was read.
/// `Schema.TaggedError`'s inner signature names the `Self` its outer one
/// bound, and the outer call is what bound it.
#[derive(Clone)]
pub struct GenericMember<'a> {
    pub file: FileId,
    pub env: Vec<HashMap<String, Ty>>,
    pub params: Vec<TypeParam<'a>>,
    pub formal: &'a FormalParameters<'a>,
    pub decl: Decl<'a>,
}

/// A generic member of an overload set resolved for one call: the signature
/// under the type arguments the call settled.
#[derive(Clone)]
pub struct Instantiated {
    pub params: Vec<Ty>,
    pub min_args: usize,
    pub rest: bool,
    pub ret: Ty,
    pub predicate: Option<Predicate>,
}

/// A `function f<T>(x: A): B`, kept whole until a call site says what `T` is.
#[derive(Clone)]
pub struct GenericFn<'a> {
    /// The file the signature is read and resolved in.
    pub file: FileId,
    /// The name before mangling, which is what an error message says.
    pub name: String,
    pub params: Vec<TypeParam<'a>>,
    /// The syntax the signature is read from.
    pub decl: GenericSyntax<'a>,
    /// The body, where the signature is not standing over it.
    ///
    /// `tsc` erases a type parameter along with everything else, so
    /// `defineCommand<const T extends ArgsDef>` reaches this compiler as a
    /// plain `function defineCommand(def)` with the whole of `<T>` next door
    /// in the `.d.ts`. Signature and body are then two files, exactly as they
    /// already are for a function that is not generic.
    pub body: Option<(FileId, GenericSyntax<'a>)>,
    /// The parameters an inner signature declared, where this is a curried
    /// factory instantiated for one inner call as well as its own.
    ///
    /// `TaggedError<Self>(id)(tag, fields)` answers a closure whose signature
    /// has `<Tag, const Fields>` of its own, and that closure is one body
    /// compiled once at the bounds unless the outer function is compiled
    /// again with those bound too. So the inner call instantiates the outer
    /// with `params` extended by these, and a signature declaring one of
    /// these names keeps the binding rather than shadowing it with the
    /// constraint, which is what makes the outer body's declared return the
    /// concrete signature the inner call is checked against.
    pub inner: Vec<String>,
}

impl<'a> GenericFn<'a> {
    /// The file and the syntax the body is compiled from, which is the
    /// declaration's own unless something else is standing in for it.
    pub fn code(&self) -> (FileId, GenericSyntax<'a>) {
        self.body.unwrap_or((self.file, self.decl))
    }
}

/// One instantiation of a generic function./// One instantiation of a generic function.
///
/// The name is what the call site emits a call to and what the emitter defines,
/// so the two cannot disagree about which body a set of arguments picked. The
/// node is the declaration, which is how the builder finds the syntax again.
#[derive(Clone)]
pub struct FnInstance {
    pub file: FileId,
    pub node: NodeId,
    pub scope: u32,
    pub key: String,
}

/// A `class C<T> { ... }`, kept whole until something says what `T` is.
///
/// There is no `C` at run time and no layout for one: `C<number>` and
/// `C<string>` hold different things at different offsets and have different
/// methods over them, so what the program gets is one class per set of
/// arguments it actually wrote.
#[derive(Clone)]
pub struct GenericClass<'a> {
    /// The file the declaration is read and resolved in.
    pub file: FileId,
    /// The name before mangling, which is what an error message says.
    pub name: String,
    pub params: Vec<TypeParam<'a>>,
    pub decl: &'a Class<'a>,
}

/// One instantiation of a generic class.
///
/// The same three questions `FnInstance` answers, for the bodies a class
/// carries: which syntax, under which set of type arguments, and by what name
/// the emitter defines them.
#[derive(Clone)]
pub struct ClassInstance {
    pub file: FileId,
    pub node: NodeId,
    pub scope: u32,
    pub key: String,
}

#[derive(Clone)]
pub struct ClassClosure {
    pub file: FileId,
    pub scope: u32,
    pub node: NodeId,
    pub global: bool,
    pub captures: Vec<SymbolId>,
    pub binding: Option<SymbolId>,
    /// A private slot retaining this evaluation's constructor closure.
    pub constructor_field: String,
}

/// A generic method body queued for typing: the class and member it was
/// registered as, the arguments its scope binds, the scope, and the syntax.
type PendingMethod<'a> =
    (String, String, HashMap<String, Ty>, u32, FileId, &'a MethodDefinition<'a>);

/// One instantiation of a method that has type parameters of its own.
///
/// A generic class is one class per set of arguments and a generic function one
/// body per set. A generic method is neither: the class is already settled and
/// the parameters belong to the call, so what varies is one member of a class
/// that otherwise stays as it is. Each instantiation is therefore a method of
/// its own under a mangled name, and this is what tells the emitter which
/// syntax to build it from.
#[derive(Clone)]
pub struct MethodInstance {
    pub file: FileId,
    /// The `MethodDefinition` this was instantiated from.
    pub node: NodeId,
    pub scope: u32,
    /// The class the method is on, under the name it is registered as.
    pub class: String,
    /// The mangled member name, which is the key in `ClassInfo::methods`.
    pub member: String,
}

/// A `type X<T, U = D> = body`, kept whole until something uses it./// A `type X<T, U = D> = body`, kept whole until something uses it.
///
/// The body is the syntax rather than a `Ty`, because there is no type to make
/// until the arguments are known: `X<string>` and `X<number>` are two answers
/// to one declaration and neither exists before it is written.
#[derive(Clone)]
pub struct GenericAlias<'a> {
    pub file: FileId,
    pub params: Vec<TypeParam<'a>>,
    pub body: &'a TSType<'a>,
}

/// One `enum`. Every member's value is known at compile time, so a read of one
/// is a constant and the declaration itself emits nothing.
#[derive(Clone)]
pub struct EnumInfo {
    /// Members in declaration order.
    pub members: Vec<(String, EnumVal)>,
}

#[derive(Clone, PartialEq)]
pub enum EnumVal {
    Num(f64),
    Str(String),
}

impl EnumInfo {
    /// True when every member is a number, which is what makes `E[0]` mean
    /// anything.
    pub fn numeric(&self) -> bool {
        self.members.iter().all(|(_, v)| matches!(v, EnumVal::Num(_)))
    }

    pub fn ty(&self) -> Ty {
        if self.numeric() { Ty::Num } else { Ty::Str }
    }

    pub fn value(&self, name: &str) -> Option<&EnumVal> {
        self.members.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }

    /// The name a numeric value answers to under `E[value]`. The last member
    /// holding it, as the object JavaScript builds stores each over the one
    /// before.
    pub fn name_of(&self, value: f64) -> Option<&str> {
        self.members.iter().rev().find(|(_, v)| *v == EnumVal::Num(value)).map(|(n, _)| n.as_str())
    }

    /// The properties of the object an enum is in JavaScript, in the order
    /// `Object.keys` walks them: each member by name, a numeric one by its
    /// value as well, with the keys that are array indices first and
    /// ascending and the rest as they were added.
    pub fn object_entries(&self) -> Vec<(String, EnumVal)> {
        let mut added: Vec<(String, EnumVal)> = Vec::new();
        let mut put = |key: String, value: EnumVal| match added.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => added.push((key, value)),
        };
        for (name, value) in &self.members {
            put(name.clone(), value.clone());
            if let EnumVal::Num(x) = value {
                let key = if is_integral(*x) { format!("{}", *x as i64) } else { format!("{x}") };
                put(key, EnumVal::Str(name.clone()));
            }
        }
        let index = |key: &str| key.parse::<u32>().ok().filter(|n| *n != u32::MAX && n.to_string() == key);
        let mut indices: Vec<(u32, (String, EnumVal))> =
            added.iter().filter_map(|e| index(&e.0).map(|n| (n, e.clone()))).collect();
        indices.sort_by_key(|(n, _)| *n);
        let rest = added.iter().filter(|e| index(&e.0).is_none()).cloned();
        indices.into_iter().map(|(_, e)| e).chain(rest).collect()
    }

    /// The names indexed by value, when the values are exactly `0..n`. That is
    /// what makes the reverse lookup an array rather than a table.
    pub fn dense_names(&self) -> Option<Vec<String>> {
        let mut out = vec![String::new(); self.members.len()];
        for (i, (n, v)) in self.members.iter().enumerate() {
            let EnumVal::Num(x) = v else { return None };
            if *x != i as f64 {
                return None;
            }
            out[i] = n.clone();
        }
        Some(out)
    }
}

/// The runnable half of an export.
#[derive(Clone, Default)]
pub struct ExportVal {
    pub func: Option<String>,
    pub class: Option<String>,
    pub var: Option<SymbolId>,
    /// The declaration of an exported generic class, which has no key.
    pub generic_class: Option<(FileId, NodeId)>,
}

/// A callback position written as nothing at all: `undefined`, `null` or
/// `void 0`, which `then(undefined, g)` uses to pass the value through.
pub fn absent_callback(e: &Expression<'_>) -> bool {
    match e.without_parentheses() {
        Expression::NullLiteral(_) => true,
        Expression::Identifier(id) => id.name == "undefined",
        Expression::UnaryExpression(u) => u.operator == oxc_ast::ast::UnaryOperator::Void,
        _ => false,
    }
}

/// The built-in modules node also puts on the global object, which a program
/// may hold as a value: `const proc = globalThis.process`.
pub fn global_module(name: &str) -> Option<&'static str> {
    match name {
        "process" => Some("process"),
        "performance" => Some("performance"),
        "crypto" => Some("crypto"),
        _ => None,
    }
}

pub(crate) struct DeferredUnion<'a> {
    at: u32,
    from: FileId,
    name: String,
    body: &'a TSType<'a>,
    span: Span,
    awaits_ifaces: Vec<u32>,
    awaits_classes: Vec<String>,
}

pub(crate) struct DeferredJoin {
    at: u32,
    parts: Vec<Ty>,
    written: Vec<Span>,
    span: Span,
    file: FileId,
    /// The utility type that maps the one part's fields, `Partial` or
    /// `Required`, where this is that and not an intersection.
    mapped: Option<String>,
}

/// A structural object type.
///
/// Fields are held in name order so that two object
/// literals written with their keys in different orders share one layout,
/// which is what makes a fixed field offset well defined at all.
#[derive(Clone, Default)]
pub struct Shape {
    pub name: Option<String>,
    pub index_value: Option<Ty>,
    /// Every member of this type was written as a method, `write(c): void`
    /// rather than `write: (c) => void`, which is what makes it a type a value
    /// satisfies by having them rather than a layout a value has.
    ///
    /// The two spellings are one type in TypeScript and two here, and the
    /// interning key says so: a record of function-typed properties is spread,
    /// indexed and built as a literal, and none of that is what a witness is
    /// for. `ROADMAP.md` names the difference.
    pub iface: bool,
    pub fields: Vec<Field>,
    pub size: u64,
    /// The order JavaScript enumerates these properties in: integer-like keys
    /// ascending, then the rest in the order they were written. Layout order
    /// is alphabetical, so that two literals written with their keys in
    /// different orders share one set of offsets, and that is not this order.
    pub keys: Vec<String>,
    /// The orders values of this layout were made in, each once.
    pub written_keys: Vec<Vec<String>>,
    /// Which of `key_orders` each of `written_keys` is.
    pub written_order: Vec<u32>,
    /// One order for each set of `written_keys` that agree, where two
    /// disagree: `{ x, y }` and `{ y, x }` of one interface are two values
    /// node enumerates two ways. The first is `keys`, and a value carries
    /// which one it was made in, in the word `shape_order_slot` names. Empty
    /// where there is one order, which is nearly every layout.
    pub key_orders: Vec<Vec<String>>,
    /// The order the layout's declaration names its properties in. A
    /// declaration makes no object, so this decides only what the orders
    /// values were made in leave open.
    pub declared_keys: Vec<String>,
    /// Two values of this layout were made with their properties in orders
    /// that disagree, so what enumerates one has to ask it which.
    pub key_conflict: bool,
    /// Whether this layout stands for an object made without a prototype,
    /// which `console.log` prints `[Object: null prototype]` in front of.
    ///
    /// It is part of the interning key, exactly as `iface` is, so a row of a
    /// `SELECT` and an object literal a program wrote with the same fields are
    /// two layouts rather than one. Keying on it is the whole of what makes
    /// the prefix correct: without it the second one would print with a prefix
    /// nothing gave it.
    pub null_proto: bool,
    /// What the construct signatures nothing can invoke answer: `new (_:
    /// never): T` needs a value of `never` and there is none, so the form
    /// is how a library makes a structural type nominal, and Effect brands
    /// its whole schema surface with one. Every `T` such a signature answers
    /// is here, sorted, so two spellings of one set are one key.
    ///
    /// Part of the interning key, exactly as `iface` and `null_proto` are: a
    /// branded layout and a plain one with the same fields are two layouts
    /// holding the same bytes. What that buys is the relation. A layout with
    /// no brand is refused where a branded one is wanted, which is `tsc`'s
    /// `provides no match for the signature`, and a branded one goes where
    /// its fields go. The value itself pays nothing: the signature has no
    /// entry, so there is nothing for it to be at run time but the fields.
    pub brands: Vec<Ty>,
    /// Values of this layout keep the order their properties were defined in
    /// as a list of their own, because no order the program spells can say
    /// it: a property written after the literal, or put back after a
    /// `delete`, comes after every one already there, and an object read
    /// out of a JSON document has the document's order. `shape_log` is where
    /// the list lives and `settle_key_logs` is what decides which layouts
    /// carry one; the walks that enumerate read it in place of `keys`.
    pub ordered: bool,
    /// Values of this layout may hold properties its type does not declare,
    /// because the program reads one out of a document or a record and node
    /// keeps what it finds there. `shape_rest_slot` is where a value keeps
    /// them, as a record of every name it has in the order it has them: the
    /// undeclared ones with their values, the declared ones as placeholders
    /// that say where each stands. Nothing for a value made by a literal,
    /// whose list is its order as it is for any `ordered` layout.
    pub open: bool,
    /// Set once shapes freeze in `finish_analyze`: true when `fields.len() >= 8`
    /// and `fields` is strictly sorted by `layout_name_cmp`, enabling O(log N)
    /// binary search in `Shape::field`.
    pub fields_sorted: bool,
    /// Set once shapes freeze in `finish_analyze`: true when no field name
    /// starts with `'\0'`, enabling O(1) early exit in `Shape::accessor`.
    pub no_accessors: bool,
}

impl Shape {
    /// Witness rows have separate call, read, and write operations. A
    /// function-valued data field needs all three; its setter cannot share
    /// the slot used to read the closure.
    pub fn witness_get_slot(&self, field: usize) -> u32 {
        (self.fields.len() + field) as u32
    }

    pub fn witness_set_slot(&self, field: usize) -> u32 {
        (2 * self.fields.len() + field) as u32
    }

    /// Dynamic property operations follow the declared call/get/set rows.
    pub fn witness_property_slot(&self, operation: usize) -> u32 {
        (3 * self.fields.len() + operation) as u32
    }

    pub fn field(&self, name: &str) -> Option<(usize, &Field)> {
        if self.fields_sorted {
            return self
                .fields
                .binary_search_by(|f| layout_name_cmp(&f.name, name))
                .ok()
                .map(|i| (i, &self.fields[i]));
        }
        self.fields.iter().position(|f| f.name == name).map(|i| (i, &self.fields[i]))
    }

    /// The function behind one half of an accessor this layout holds.
    pub fn accessor(&self, getter: bool, name: &str) -> Option<(usize, &crate::ty::FnTy)> {
        if self.no_accessors {
            return None;
        }
        let prefix = if getter { "\0get " } else { "\0set " };
        for (index, field) in self.fields.iter().enumerate() {
            if field.name.as_bytes().first() == Some(&0)
                && field.name.strip_prefix(prefix) == Some(name)
            {
                return match &field.ty {
                    Ty::Fn(sig) => Some((index, sig)),
                    _ => None,
                };
            }
        }
        None
    }

    /// What a property behind an accessor is typed as: what its getter
    /// answers, or what its setter takes where it has no getter, which is
    /// `tsc`'s reading of one.
    pub fn accessed(&self, name: &str) -> Option<Ty> {
        self.accessor(true, name)
            .map(|(_, sig)| sig.ret.clone())
            .or_else(|| self.accessor(false, name).and_then(|(_, sig)| sig.params.first().cloned()))
    }

    /// Whether values of this layout hold accessors, so that its fields
    /// are not its properties.
    pub fn holds_accessors(&self) -> bool {
        self.fields.iter().any(|field| field.name.starts_with('\0'))
    }
}

/// Total ordering matching `decl::layout_cmp`: array-index keys ascending,
/// then all other keys lexicographically.
#[inline]
pub(crate) fn layout_name_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let a_digit = a.as_bytes().first().is_some_and(u8::is_ascii_digit);
    let b_digit = b.as_bytes().first().is_some_and(u8::is_ascii_digit);
    if !a_digit && !b_digit {
        return a.cmp(b);
    }
    let ka = if a_digit { decl::key_index(a) } else { None };
    let kb = if b_digit { decl::key_index(b) } else { None };
    match (ka, kb) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.cmp(b),
    }
}

/// The property a field is one half of an accessor of, and whether it is
/// the getter's half.
pub fn accessor_half(field: &str) -> Option<(bool, &str)> {
    let half = field.strip_prefix('\0')?;
    half.strip_prefix("get ").map(|name| (true, name)).or_else(|| half.strip_prefix("set ").map(|name| (false, name)))
}

/// The name a layout keeps one half of an accessor under. No property a
/// program writes begins with U+0000 here, a literal that spells one being
/// refused, so the two cannot meet.
pub fn accessor_field(getter: bool, name: &str) -> String {
    format!("\0{} {name}", if getter { "get" } else { "set" })
}

/// The name an instance keeps a method it was given in place of its class's
/// under, beside `accessor_field`'s.
pub fn own_slot_field(method: &str) -> String {
    format!("\0own {method}")
}

/// The entry a class with such a slot answers the method through, one per
/// class: it asks the instance, then runs that class's own implementation.
pub fn own_entry_symbol(class: &str, method: &str) -> String {
    format!("@ts.{class}.{}.own", symbolic(method))
}

/// The table entry for a member a class answers in a narrower type than the
/// table's signature says, converting to it.
pub fn slot_thunk_symbol(class: &str, slot: &VSlot) -> String {
    let member = match slot {
        VSlot::Method(m) => symbolic(m),
        VSlot::Get(n) => format!("get${}", symbolic(n)),
        VSlot::Set(n) => format!("set${}", symbolic(n)),
    };
    format!("@ts.{class}.{member}.vt")
}

/// The function a gathering of `return`s started in, and each `return` it
/// found with whether it was bare.
/// The function whose `return`s are being read, what each answered, and
/// the type the position the function was written in gives what it returns.
type ReturnsSeen = (Option<FnKey>, Vec<(bool, Ty)>, Option<Ty>);

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum FnKey {
    Free(String),
    Method(String, String),
    Ctor(String),
    Lambda(NodeId),
}

#[derive(Clone)]
pub struct Lambda {
    pub function_kind: crate::ty::FunctionKind,
    pub ll_name: String,
    pub params: Vec<Ty>,
    pub param_repr: Vec<Repr>,
    pub ret: Ty,
    pub ret_repr: Repr,
    /// What the body actually computes, before the closure ABI widens it.
    ///
    /// Every closure passes and returns a `number` as a double, because a
    /// function value carries no representation in its type and two closures
    /// reaching one indirect call have to agree. `Int` here says the double
    /// coming back is integral anyway, which is what licenses `map` narrowing
    /// it into an integer array.
    pub nat_ret: Repr,
    /// Free variables, in env-slot order.
    pub captures: Vec<SymbolId>,
    /// The receiver, when the body reads `this`.
    ///
    /// An arrow takes `this` from where it is written rather than from how it
    /// is called, so a lifted body needs the receiver carried to it. It is not
    /// a variable and has no symbol, so it rides in a slot of its own after
    /// the captures rather than through the machinery above.
    pub captures_this: Option<Ty>,
    /// Whether the body is a coroutine. An `async` lambda is compiled the way
    /// an `async function` is, as a state machine over a heap frame plus a
    /// spawner, and `ret` above is what the *body* answers with rather than
    /// what a caller gets, which is a promise of it.
    pub is_async: bool,
    /// Whether the body is a `function*`, compiled as a generator's state
    /// machine with a spawner in front that hands back the generator, and
    /// what each `yield` hands over and reads of what `next(v)` sent. What its
    /// `return` hands back is `ret`.
    pub is_generator: bool,
    pub yields: Ty,
    pub sent: Ty,
    /// Whether the last parameter is a rest, and how few arguments a call may
    /// pass, as the type the checker answered for this lambda says.
    ///
    /// The builder used to build that type again from `params` alone, so a
    /// lambda with a rest had `rest: false` where the checker had `true`. The
    /// two are compared, `Function` against what is written into it being one
    /// place, and a disagreement there wrapped a value in an adapter that
    /// unpacked the array it had just been handed.
    pub rest: bool,
    pub min_args: usize,
    /// Whether the body names `arguments`, in which case the lifted body
    /// builds one on entry from its own parameters and the count the closure
    /// ABI carries.
    pub reads_arguments: bool,
    pub arguments_length_only: bool,
    /// Whether the body names `arguments` and takes the enclosing function's,
    /// which is what an arrow does: it has none of its own, so the value rides
    /// in a slot after the receiver exactly as `this` does. `dual`'s
    /// `(self) => body(self, ...arguments)` is the one that wanted it.
    pub captures_arguments: bool,
    /// The receiver the body takes as its first parameter, for a method
    /// written in an object literal or a `function(this: T)`: `FnTy::this_param`
    /// on the type, and a `this` that is whatever the call handed over
    /// rather than the frame the body was written in.
    pub this_param: Option<Ty>,
    /// How many parameters a rest the source wrote gathers, where the
    /// function takes them one by one: `then((...args) => ...)` is called with
    /// a value and not with an array, so its one parameter is the position's
    /// and `args` is a tuple built from it as the body starts.
    pub spread_rest: Option<usize>,
}

impl Lambda {
    /// The signature a call through the closure sees, receiver included.
    pub fn signature(&self) -> crate::ty::FnTy {
        let mut sig = crate::ty::FnTy::with_rest(self.params.clone(), self.call_result(), self.min_args, self.rest);
        sig.this_param = self.this_param.clone().map(Arc::new);
        sig
    }

    /// What calling it answers: the body's `ret`, or the promise or the
    /// generator a coroutine body is driven through.
    pub fn call_result(&self) -> Ty {
        match (self.is_generator, self.is_async) {
            (true, false) => Ty::Gen(Arc::new(self.yields.clone()), Arc::new(self.ret.clone()), Arc::new(self.sent.clone())),
            (true, true) => Ty::AsyncGen(Arc::new(self.yields.clone())),
            (false, true) => Ty::Promise(Arc::new(self.ret.clone())),
            (false, false) => self.ret.clone(),
        }
    }
}

impl Analysis {
    /// The signature of a member a program added to a builtin surface, under
    /// the same surface order the table itself is walked in.
    ///
    /// The table is asked first everywhere this is: a built member wins, and a
    /// program declaring one that already exists was refused where it was
    /// declared rather than shadowed here.
    /// Only where the member has no type parameters of its own. One that has
    /// them is one instantiation per set of arguments as well as per receiver,
    /// and which one a call reached is what `call_target` records; both
    /// readers ask that first.
    pub fn extension(&self, recv: &Ty, name: &str) -> Option<&FnSig> {
        let recv = recv.inner().widen_lits();
        for surface in crate::api::surfaces_for(&recv) {
            let key = (surface.to_string(), name.to_string(), recv.clone(), Vec::new());
            if let Some(k) = self.ext_instances.get(&key) {
                return self.fns.get(k);
            }
        }
        None
    }

    /// The getter or setter behind a computed property a program added.
    pub fn ext_property(&self, recv: &Ty, name: &str, setter: bool) -> Option<&FnSig> {
        let recv = recv.inner().widen_lits();
        let half = if setter { format!("{name}=") } else { name.to_string() };
        for surface in crate::api::surfaces_for(&recv) {
            let key = (surface.to_string(), half.clone(), recv.clone(), Vec::new());
            if let Some(k) = self.ext_instances.get(&key) {
                return self.fns.get(k);
            }
        }
        None
    }

    /// The extension a call reached, whatever its type arguments were.
    pub fn ext_at(&self, scope: u32, node: NodeId) -> Option<&FnSig> {
        let k = self.ext_targets.get(&(scope, node))?;
        self.fns.get(k)
    }

    /// The same for a static surface, whose receiver is the constructor and
    /// carries no type arguments.
    pub fn static_extension(&self, surface: &str, name: &str) -> Option<&FnSig> {
        let k =
            self.ext_instances.get(&(surface.to_string(), name.to_string(), Ty::Void, Vec::new()))?;
        self.fns.get(k)
    }

    /// How an element of `T[]` is held. Only `number` has a choice; every
    /// other element type has one shape, and `Repr` says nothing about it.
    pub fn elem_repr(&self, elem: &Ty) -> Repr {
        if elem.is_num() { self.num_elem } else { Repr::F64 }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum CallableOrigin {
    Constructor(String),
    Function(String),
}

impl CallableOrigin {
    fn into_constructor(self) -> Option<String> {
        match self {
            Self::Constructor(class) => Some(class),
            Self::Function(_) => None,
        }
    }
}

#[derive(Clone, Copy)]
struct ConstInitializer<'a> {
    file: FileId,
    expression: &'a Expression<'a>,
    annotation: Option<&'a TSTypeAnnotation<'a>>,
}

type InstantiationKey = (FileId, String, Vec<Ty>);

#[derive(Clone, Copy)]
enum InterfaceHeaderState {
    Resolving,
    Resolved,
}

/// What one exported name gives the file that imports it. A name can be more
/// than one of these at once: a class is a value and a type, and an interface
/// may share a name with a function.
#[derive(Clone, Default)]
pub struct Export<'a> {
    /// Canonical declaration identity, retained across renamed type exports.
    type_origin: Option<(FileId, String)>,
    func: Option<String>,
    class: Option<String>,
    shape: Option<u32>,
    alias: Option<(FileId, &'a TSType<'a>)>,
    /// A `type X<T> = ...` and an `interface I<T> { ... }`. Neither has a type
    /// until something gives it arguments, so what crosses the boundary is the
    /// declaration rather than a layout index.
    generic_alias: Option<GenericAlias<'a>>,
    generic_shape: Option<(FileId, &'a TSInterfaceDeclaration<'a>)>,
    generic_fn: Option<GenericFn<'a>>,
    generic_class: Option<GenericClass<'a>>,
    /// A namespace of types: the file that declares it and the prefix its
    /// members carry there.
    type_ns: Option<(FileId, String)>,
    var: Option<SymbolId>,
    enumeration: Option<String>,
    /// `export * as ns from "./m"`.
    module: Option<Dep>,
    /// `import { x } from "./m"` and then `export { x }`: the export is
    /// whatever `./m` exports as `x` when it is read, rather than what it had
    /// when this file was walked. In a cycle the two differ, a chain of these
    /// reaching its origin before the origin's own functions are collected.
    via: Option<(FileId, String)>,
}

impl Export<'_> {
    fn has_type(&self) -> bool {
        self.class.is_some() || self.shape.is_some() || self.alias.is_some()
            || self.generic_alias.is_some() || self.generic_shape.is_some()
            || self.generic_class.is_some() || self.enumeration.is_some()
    }

    fn is_empty(&self) -> bool {
        self.func.is_none()
            && self.class.is_none()
            && self.shape.is_none()
            && self.alias.is_none()
            && self.generic_alias.is_none()
            && self.generic_shape.is_none()
            && self.generic_fn.is_none()
            && self.generic_class.is_none()
            && self.type_ns.is_none()
            && self.var.is_none()
            && self.enumeration.is_none()
            && self.module.is_none()
    }

    /// True when importing this name brings code across, not just a type.
    fn is_value(&self) -> bool {
        self.func.is_some()
            || self.class.is_some()
            || self.var.is_some()
            || self.generic_fn.is_some()
            || self.generic_class.is_some()
    }
}

/// What a parameter is while nothing has said yet.
///
/// The bottom type stands in because it is the one that says nothing: a slot
/// holding it has no call site behind it, so joining it with what a call site
/// did pass is that. Nothing reaches type checking still holding one, because
/// a parameter that never settles is the error it is today.
pub(super) const PENDING: Ty = Ty::Never;

/// How far a parameter type is carried inward from the declared boundary.
///
/// One round settles the helpers called from what settled last, so this is the
/// depth of the helper chain a package may have and still compile: the four
/// levels between `clap-ts`'s exported surface and its `readEnv` sit well
/// inside it. Bounded rather than run to exhaustion because a bounded answer
/// beats an unbounded search and the refusal over the cap is free, being the
/// diagnostic the parameter had anyway.
const PARAM_DEPTH: usize = 16;

/// A union being assembled, member by member.
///
/// The literal halves are collected apart from the rest because a union of
/// them is one type rather than a sum: `"a" | "b"` is a `StrSet` and
/// `100 | 200` is a `NumSet`, each held exactly as the type it is a set of.
/// Threading four values through the walk instead is what this replaced.
#[derive(Default)]
pub(super) struct UnionParts {
    pub n: crate::ty::Nullish,
    pub lits: Vec<String>,
    pub nums: Vec<i64>,
    pub members: Vec<Ty>,
}

/// How deep a type may expand before it is refused by name.
///
/// A type that resolves into itself has no answer to settle on and there is
/// nothing to stop at but a number. TypeScript bounds the same thing and
/// reports TS2589 for it.
///
/// TypeScript's number is a hundred and this one is not, because TypeScript
/// caches an instantiation and this does not: without the cache the work is
/// exponential in the bound, and Hono's own types measure 0.02 seconds at 32,
/// 0.59 at 64 and past two minutes at 100. The answer is the same at every
/// bound that finishes, which is what says 64 is far enough: it is well past
/// anything written on purpose, and raising it waits on the cache rather than
/// on the number.
pub(super) const ALIAS_DEPTH: usize = 64;

/// A function whose parameters were written without types, and what the calls
/// that reach it have said about them so far.
///
/// A published `dist/` is made of these: `tsc` erases the annotations into the
/// `.js` and re-declares only the exports into the `.d.ts`, so about a quarter
/// of a package's functions have a description anywhere and the rest are
/// described only by the arguments they are handed.
/// Which kind of callable a [`Pending`] entry updates once its parameters settle.
enum PendingKind {
    /// A top-level or static function filed in `Analysis::fns` under `key`.
    Fn,
    /// An instance method filed in `ClassInfo::methods` whose `sig.ll_name == key`.
    Method,
    /// A class constructor filed in `Analysis::classes[&class].ctor`.
    Ctor(String),
}

struct Pending {
    /// The lookup key (`fns` key for `Fn`, `ll_name` for `Method`, `ctor:<class>` for `Ctor`).
    key: String,
    kind: PendingKind,
    /// The file the function was written in, which is where its diagnostic
    /// points.
    file: FileId,
    slots: Vec<Slot>,
}

/// One parameter that said nothing, and what the call sites made of it.
struct Slot {
    at: usize,
    span: Span,
    /// Whether this slot is a `...rest` parameter (collects `args[at..]` as `T[]`).
    rest: bool,
    /// What every call site so far agreed the argument was.
    seen: Option<Ty>,
    /// The first two that did not agree, which is a refusal rather than a
    /// union: a union here would be a guess about a type nobody wrote down.
    clash: Option<(Ty, Ty)>,
    /// True if any call site in the current probing round passed an unresolved
    /// (`Error`/`Never`/`Void`) argument, preventing premature lock-in before
    /// all call sites have settled.
    unresolved: bool,
}

pub struct Infer<'a> {
    graph: &'a Graph<'a>,
    /// Every file some thread evaluates. A `new` in any other is reached only
    /// for its types, and constructs nothing a call could dispatch to.
    evaluated: HashSet<FileId>,
    /// The check stage over this program, made the first time a type is
    /// asked of it.
    checked: Option<Box<lower::Checked<'a>>>,
    /// The value each destructuring pattern was read out of, which is the
    /// parent a test on one of its names narrows.
    pattern_parents: HashMap<NodeId, Ty>,
    /// Whether the expression being typed is the receiver `call` or `apply`
    /// drops, which is the one position a `function` expression's own `this`
    /// may be written in: a function value here carries no receiver, so
    /// nothing can observe which value it was.
    this_dropped: bool,
    /// Whether the body being typed binds `arguments`, one entry per function
    /// body entered. A `function` whose body names it does; an arrow never
    /// does, taking the enclosing one instead, so the entry it pushes is the
    /// one already there.
    binds_arguments: Vec<bool>,
    /// Switches that name every value their discriminant can take, by file
    /// and by the offset the statement starts at. A switch over a set of
    /// string literals needs no `default`, so a function whose every arm
    /// returns has answered on every path.
    exhaustive: HashSet<(u32, u32)>,
    /// Top-level functions that are not generic, by the name their signature
    /// is filed under, which is unique across the program, and the file they
    /// were declared in. A call that hands a structural parameter a layout it
    /// merely contains compiles the callee again against that layout, and
    /// this is how that pass finds the syntax to compile.
    plain_fns: HashMap<String, (&'a Function<'a>, FileId)>,
    /// Which declaration of a declaration file is being resolved, and the
    /// errors held against each. See `Infer::deferring`.
    deferring_at: Option<(FileId, String)>,
    deferred_errs: HashMap<(FileId, String), Vec<Error>>,
    /// postgres's own parser, opened on the first statement written for one
    /// and kept for the rest of the compilation.
    ///
    /// Two layers of `Option` and both mean something: the outer is whether
    /// this has been asked for at all, so a program with no postgres in it
    /// never links a parser's worth of work into its compile, and the inner is
    /// whether opening one answered.
    pg: Option<Option<pgcheck::Parser>>,
    /// The tables the program's own source creates, which is what the binder
    /// resolves a statement against. Empty for a program whose database it did
    /// not make, and there every statement keeps what it had.
    pg_catalog: pgbind::PgCatalog,
    /// The pairs the assignability rule is already deciding.
    ///
    /// A layout that holds itself, which `CommandDef.subCommands` is, walks
    /// back to the pair it started from, and a walk that never ends decides
    /// nothing. Re-entering a pair answers yes, which is the reading that
    /// makes a recursive type decidable: the two are compatible unless some
    /// field reachable from them is not, and that field is still checked.
    assuming: std::cell::RefCell<HashSet<(Ty, Ty)>>,
    /// `Analysis::widened`, gathered as the relation answers.
    widened: std::cell::RefCell<HashSet<(u32, u32)>>,
    /// A layout and a member `delete` names on it. `admit_deletions` reads it.
    deleted_members: HashSet<(u32, String)>,
    /// The layouts `admit_deletions` gave a member a presence bit in, each
    /// of which lists its keys in the order a run leaves them: a member
    /// removed and written again is the last of them.
    removable: Vec<u32>,
    /// The layouts the relation made views of this pass: `TypeRelation::viewed`.
    viewed: std::cell::RefCell<HashSet<u32>>,
    /// Types an `unknown` is read at, every layout in which is built from a
    /// record or a document whose order it keeps. `settle_key_logs` reads it.
    order_reads: std::cell::RefCell<HashSet<Ty>>,
    /// Every type a message or a `structuredClone` copies: the views it
    /// reaches copy the values behind them, which are boxed for that.
    cloned: std::cell::RefCell<Vec<Ty>>,
    /// A layout asserted to another it is not assignable to, as `(asserted,
    /// view)`: the object is read through a view of the asserted type, and a
    /// member the view names and its own layout does not is one it keeps
    /// with the properties its type does not declare.
    asserted_views: std::cell::RefCell<Vec<(u32, u32)>>,
    /// A layout whose values are made from another's, as `(source, copy)`:
    /// the copy keeps an order where the source does.
    order_edges: Vec<(u32, u32)>,
    /// `(target_shape, merged_shape, target_was_iface)` from `Object.assign`
    /// where extra source properties produced a new merged layout. When
    /// `target_shape` is a view (`Ty::Iface`), `merged_shape` becomes a view
    /// too so `assign_onto_view` converts `Iface -> Iface` rather than calling
    /// `witness_layout` on a layout the underlying class/shape does not declare.
    assign_merged: Vec<(u32, u32, bool)>,
    /// The properties `delete` took off a local, by the local: what
    /// `Object.assign` from it then leaves out. `delete (proto as any).toString`
    /// before `Object.assign(Class.prototype, proto)` is Effect's `YieldableError`.
    deleted: HashMap<SymbolId, HashSet<String>>,
    /// Whether literals are being read for a `const` type parameter, which is
    /// what keeps `"number"` a `"number"` rather than a `string`.
    const_ctx: bool,
    tuple_context: Option<NodeId>,
    /// What the call being typed is wanted as, which a table rule whose
    /// answer `tsc` types as `any` takes its type from.
    call_wanted: Option<Ty>,
    /// The types this pass saw cross into an `unknown` as a described box.
    ///
    /// Behind a cell because the assignability rule that decides it answers
    /// without mutating anything else, and threading a `&mut` through every
    /// caller of it to record one set would be the wrong trade.
    boxed: std::cell::RefCell<std::collections::BTreeSet<Ty>>,
    scratch_boxed: std::cell::RefCell<std::collections::BTreeSet<Ty>>,
    /// The kinds of `Map` and `Set` the value a replacer is being typed for
    /// can hold, while that replacer is being typed.
    pub(super) json_kinds: Option<Vec<Ty>>,
    /// Whether a diagnostic is being dropped rather than reported.
    ///
    /// One pass looks at a function body before the pass that checks it, to
    /// find out what it returns. Anything wrong in there is reported by the
    /// second look, and reporting it twice would be worse than not reporting
    /// it at all.
    quiet: bool,
    /// True during speculative overload/probe checks (even when `quiet` is
    /// temporarily cleared to observe errors), preventing `Carry` mutations.
    speculative: bool,
    /// The object literal an `as` is asserting a type of, which may write
    /// properties the type has not got: `tsc` checks an assertion by
    /// comparability, not by excess, and the literal is then built at a
    /// layout of its own and read at the asserted one.
    asserted_literal: Option<NodeId>,
    /// How many arguments the function type a callee was cast to takes,
    /// while the call under that cast is checked: `(o.m as (x?: number) => T)(1)`
    /// passes what the cast says and the member hands the rest to nothing.
    cast_arity: Option<usize>,
    /// Names a `const` destructured out of one union of layouts, and the
    /// union: `const { done, value } = r` reads `value` as what the members
    /// still possible under the test on `done` hold.
    quiet_errors: u64,
    /// The file whose statements are being walked. Every name-keyed scope and
    /// every error reads it, so it is set once per file by each pass rather
    /// than threaded through the walk.
    file: FileId,
    /// The files with code in them, which is every file but the declarations.
    code: Vec<FileId>,
    /// `type X = ...` bodies, resolved on demand so aliases may be recursive.
    /// A body is resolved in the file that wrote it, which is why the file it
    /// came from travels with it.
    aliases: Vec<HashMap<String, (FileId, &'a TSType<'a>)>>,
    /// A namespace of types, by the name this file reaches it under: the file
    /// that declares it and the prefix its members carry there.
    ///
    /// `export declare namespace Repeat { interface Options {} }` puts the
    /// member at `Repeat.Options` in its own file, and an importer writing
    /// `import type { Repeat }` then `Repeat.Options` has only the local name
    /// to go on. A namespace import is the other spelling and needs no prefix,
    /// which is why this is a pair rather than a file.
    type_ns: Vec<HashMap<String, (FileId, String)>>,
    /// A namespace member's bare name, and the qualified one it stands for.
    ///
    /// `declare namespace dayjs { type ConfigType = ...; class Dayjs {} }`
    /// puts those at `dayjs.ConfigType` and `dayjs.Dayjs`, and the bodies
    /// inside the namespace write `Dayjs` unqualified, which is what its own
    /// scope means. Resolution here is lazy and out of context, so the scope
    /// cannot travel with the body; this is the rewrite instead.
    ///
    /// Only where the bare name is unambiguous: one namespace in the file
    /// declaring it and no top-level type of that name. Two namespaces with a
    /// member of the same name put nothing here, so the reference is refused
    /// rather than answered with whichever was seen first.
    ns_bare: Vec<HashMap<String, String>>,
    /// The namespace whose body is being resolved, as the prefix its members
    /// carry.
    ///
    /// `ns_bare` is the rewrite for a bare name exactly one namespace
    /// declares. Two that declare it put nothing there, and `namespace
    /// DateTime` and `namespace TimeZone` each declaring a `Proto` is what
    /// that costs: `interface Offset extends Proto` inside one of them named
    /// its own and was refused. A member's own namespace wins, which is what
    /// this says and what makes the rewrite unnecessary for it.
    ns_scope: Option<String>,
    /// Lexical namespace recovered from the semantic AST for lazy type reads.
    type_namespace_cache: HashMap<(FileId, NodeId), Option<String>>,
    /// An interface whose whole content is one `extends` naming a type that is
    /// not a layout, and the type it therefore is.
    ///
    /// `interface JsonArray extends ReadonlyArray<Json> {}` is an alias
    /// written as an interface, which is how a library gives a name to an
    /// array or a record it means to be one type: there are no members of its
    /// own for a layout to hold, so there is nothing to reconcile and the
    /// answer is the base. `call_ifaces` beside this is the same arrangement
    /// for an interface whose whole content is a call signature.
    iface_alias: Vec<HashMap<String, Ty>>,
    /// A type a global declaration script declares, and where.
    ///
    /// A `.d.ts` with no top-level `import` or `export` is a script rather
    /// than a module, so what it declares is what a program writes without
    /// importing it. That is how `/// <reference />` contributes anything at
    /// all: `@types/express` reaches `express-serve-static-core` that way and
    /// the names it wants are declared, not exported.
    ///
    /// `None` where two scripts declare the name, because merging two
    /// declarations is what TypeScript does here and what this compiler has no
    /// answer for. The reference is then refused rather than answered with
    /// whichever file was read first.
    global_types: HashMap<String, Option<(FileId, String)>>,
    /// A `type X<T> = ...`, by name: which file declared it, its parameter
    /// list and its body. A generic alias is not resolved where it is written
    /// but where it is used, once per set of arguments.
    generic_aliases: Vec<HashMap<String, GenericAlias<'a>>>,
    /// An `interface I<T> { ... }`, by name. One layout per set of arguments,
    /// which is what makes a generic type cost nothing: there is no `I` at run
    /// time, only the layouts a program actually asked for.
    generic_shapes: Vec<HashMap<String, (FileId, &'a TSInterfaceDeclaration<'a>)>>,
    /// Plain interface bodies remain available while recursive callable headers
    /// are discovered, before their member layouts are filled.
    interface_declarations: HashMap<u32, (FileId, String, &'a TSInterfaceDeclaration<'a>)>,
    /// The interfaces a `declare module` block adds to another module's,
    /// keyed by the declaration they merge into, so the members are in the
    /// layout from the moment it is defined: a signature of the module
    /// reading `keyof` of it is lowered in the same pass, and read before the
    /// merge it had no names. `augmented` is those merged this way.
    augmenting: HashMap<NodeId, Vec<(FileId, &'a TSInterfaceDeclaration<'a>)>>,
    augmented: HashSet<NodeId>,
    /// The interfaces whose layouts are whole: their own members read and
    /// their bases merged in. One that is not yet cannot be joined by `&`.
    interfaces_done: HashSet<u32>,
    /// `I & J` read before `I` or `J` was whole, which happens to a member of
    /// one interface naming two others whose `extends` is merged later. The
    /// layout is reserved where it is written and filled once both are.
    deferred_joins: Vec<DeferredJoin>,
    /// An alias for a union of interfaces read while one of them was not yet
    /// whole, which has no field to tell its members apart until it is: the
    /// discriminated union is reserved where the alias was read and filled
    /// once they are, so every occurrence is the one union.
    deferred_unions: Vec<DeferredUnion<'a>>,
    interface_headers: HashMap<u32, InterfaceHeaderState>,
    interface_projections: HashSet<(u32, String)>,
    /// Scoped stack of `(shape_id, fields)` populated while an interface's
    /// members are being resolved so method signatures can resolve
    /// `this["prop"]` / `Self["prop"]` before `a.shapes[shape_id].fields` is
    /// committed.
    in_progress_fields: Vec<(u32, Vec<Field>)>,
    /// A `function f<T>(...)`, by name. It has no signature until a call site
    /// says what `T` is, so what is kept is the declaration.
    generic_fns: Vec<HashMap<String, GenericFn<'a>>>,
    /// A static method with type parameters of its own, under the key statics
    /// are filed by. It has no receiver, so it is a generic function that
    /// happens to be written inside a class and the same machinery serves it.
    generic_statics: HashMap<String, GenericFn<'a>>,
    /// A `class C<T> { ... }`, by name. There is no layout until something
    /// writes `C<string>`, so what is kept is the declaration.
    generic_classes: Vec<HashMap<String, GenericClass<'a>>>,
    /// A `const C = class<T> { ... }` inside a body, by its binding, which is
    /// one of those whose only use is `new C<...>()`.
    local_generic_classes: HashMap<SymbolId, GenericClass<'a>>,
    /// How many callable interfaces' signatures are being read, during
    /// which a class instance they name is laid out later, and those.
    reading_callables: u32,
    /// Whether an alias is being read only to check it, nothing having used
    /// it, where a refusal about a value's representation is not one yet.
    reading_unused_alias: bool,
    /// Which type parameters of each generic declaration reach no value, by
    /// the file and the declaration's node: `phantom_params`.
    phantoms: HashMap<(FileId, NodeId), Vec<bool>>,
    self_erased: HashMap<(FileId, NodeId), Vec<generic::SelfErased<'a>>>,
    self_erased_classes: HashSet<String>,
    deferred_layouts: Vec<(GenericClass<'a>, HashMap<String, Ty>, String)>,
    /// Instances laid out while a base was still unread, by `record_base`
    /// naming `R<Uint8Array>` before `define_class` reached the base: laid
    /// out again once it has been, so what they inherit is there.
    relayouts: Vec<(GenericClass<'a>, HashMap<String, Ty>, String)>,
    /// The class each `(file, name, arguments)` already produced, so a second
    /// use with the same arguments names the first one.
    class_instances: HashMap<InstantiationKey, String>,
    /// The class standing for each layout a construct signature answers, so
    /// two bases over one instance type are one layout and `instanceof`
    /// compares against one constant.
    shape_classes: HashMap<(u32, Option<u32>), String>,
    /// The declaration of every method that has type parameters of its own,
    /// under the class it is on. There is no signature until a call says what
    /// the parameters are, so this is kept the way a generic function's
    /// declaration is.
    generic_methods: HashMap<(String, String), (FileId, &'a MethodDefinition<'a>)>,
    /// Generic `.d.ts` method declarations overlaid onto a single erased JS
    /// runtime implementation, keyed by `Class.method` or `Class.static.method`.
    /// Call sites instantiate these to narrow the erased `any` result via
    /// `Analysis::narrow_call`.
    dts_generic_members: HashMap<String, Vec<GenericMember<'a>>>,
    /// What each class instantiation bound its own type parameters to, under
    /// the name it is registered as. A generic method on a generic class reads
    /// its signature in the declaration's scope, where `T` is the class's and
    /// only the instance knows what it is.
    class_args: HashMap<String, HashMap<String, Ty>>,
    /// The member name one set of type arguments settled on, so a second call
    /// with the same arguments reaches the same body.
    method_instances: HashMap<(String, String, Vec<Ty>), String>,
    pending_methods: Vec<PendingMethod<'a>>,
    /// Class bodies still to be typed, queued because typing one may ask for
    /// another: a `Node<T>` holding a `Node<T>` is the shape.
    pending_classes: Vec<(GenericClass<'a>, HashMap<String, Ty>, u32, String)>,
    /// The classes whose fields have been merged with their base's. A class
    /// instantiated while the declarations are still being collected is
    /// flattened where it is made, so `resolve_hierarchy` has to know not to
    /// do it a second time.
    flattened: HashSet<String>,
    /// Classes whose members have been read, which a base must be before an
    /// instance made under it is merged with it: `record_base` runs over a
    /// file's classes before `define_class` does, and a subclass naming
    /// `R<Uint8Array>` makes that instance there.
    defined: HashSet<String>,
    /// The classes whose members `define_class` is reading now, which a
    /// class extending one cannot be flattened against yet.
    defining: HashSet<String>,
    class_sources: HashMap<String, (FileId, u32, &'a Class<'a>)>,
    pending_bases: Vec<String>,
    /// Whether a type read since this was cleared named a member of a class
    /// whose expression base is still pending, so the signature around it
    /// is read again after `resolve_base_expressions`: `deferred_sigs`.
    /// What a class's base signature declared beyond the class it answers,
    /// by the class's key, until `apply_base_extras` makes them its own.
    base_extras: HashMap<String, Vec<Field>>,
    /// Interface shapes whose own declaration referenced polymorphic `this`
    /// (`TSThisType`).
    shapes_with_this: HashSet<u32>,
    /// Polymorphic-`this` base shape ids whose members flowed into a derived
    /// or intersected shape.
    shape_this_origins: HashMap<u32, Vec<u32>>,
    /// Instantiated generic interface shapes mapped back to their source
    /// declaration `(file, node, type_args)` so `raise_one` hands `crates/checker`
    /// the real interface reference instead of an anonymous stand-in object.
    shape_declarations: HashMap<u32, (FileId, NodeId, Vec<Ty>)>,
    sig_deferred: bool,
    /// Each `(x as any).m()` whose receiver was read as the one class
    /// that has `m`, asked again once every instance exists: where it was
    /// written, what `x` is, the member and the class answered.
    any_receivers: Vec<(FileId, Span, Ty, String, String)>,
    deferred_sigs: Vec<(DeferredSig, FileId, &'a Function<'a>)>,
    const_initializers: HashMap<SymbolId, ConstInitializer<'a>>,
    /// Each parameter's declared type as its signature is read, which is
    /// what `typeof p.member` in a later parameter or the return type reads
    /// before any body has bound the parameter.
    param_declared: HashMap<SymbolId, Ty>,
    /// The same parameter as its body reads it, which a later parameter's
    /// default reads before any body has bound it: a defaulted one is never
    /// `undefined` there, where its signature type says a caller may omit it.
    param_value: HashMap<SymbolId, Ty>,
    /// On-demand value resolution starts after module declarations are bound.
    initializers_ready: bool,
    /// Set once `resolve_hierarchy` has finalized class layouts and base prefixes.
    hierarchy_resolved: bool,
    resolving_constructors: HashSet<SymbolId>,
    /// Nesting depth of `resolve_constructor_class`, so generic class factories
    /// whose explicit return annotation is `any` or a curried function eagerly
    /// populate `callable_returns` before `constructed_base` falls back.
    resolving_callable_origin: u32,
    /// Concrete constructor classes passed to construct-typed parameters of
    /// generic class factories, keyed by `(scope, param_sym)`. Read only by
    /// `callable_origin` so `TSTypeReference` never mistakes the parameter for
    /// a local class type.
    param_ctor_origins: HashMap<(u32, SymbolId), String>,
    /// Expression whose contextual hint is only a sibling inference hint (e.g.
    /// an element of an unannotated array literal) and must not trigger
    /// `implied_narrow`.
    no_narrow_node: Option<NodeId>,
    /// Functions with members assigned where they are declared, by binding.
    expandos: HashMap<SymbolId, expando::Expando<'a>>,
    /// The top-level functions whose members are typed.
    expandos_settled: HashSet<SymbolId>,
    expandos_resolving: HashSet<SymbolId>,
    /// The last instantiation scope handed out. Zero is the program's own, so
    /// the first body that needs one of its own gets one.
    scope_n: u32,
    /// How many generic classes are being made at once.
    ///
    /// A class whose own field mentions itself with a bigger argument, which
    /// `Node<T> { next: Node<T[]> }` is, has no fixpoint: each layout asks for
    /// a layout that does not exist yet. `type_params` cannot count it, an
    /// instantiation resolving its members under its own arguments and nobody
    /// else's, so the depth is kept here.
    class_depth: usize,
    /// The instantiation each `(file, name, arguments)` already produced, so a
    /// second call with the same arguments calls the first body.
    fn_instances: HashMap<InstantiationKey, String>,
    /// Bodies still to be typed, queued because typing one may ask for
    /// another.
    pending_instances: Vec<(GenericFn<'a>, HashMap<String, Ty>, u32, String)>,
    return_inference_depth: usize,
    /// The resolved type for each generic declaration and argument list.
    /// Shapes are reserved before their body is read; completion can replace
    /// the reservation with a callable or dictionary type.
    instantiations: HashMap<InstantiationKey, Ty>,
    erased_instantiations: HashMap<InstantiationKey, Ty>,
    plain_alias_cache: HashMap<(FileId, String), Ty>,
    erased_plain_alias_cache: HashMap<(FileId, String), Ty>,
    /// Active generic interface declarations currently on the instantiation
    /// stack `(file, name, reserved_shape_idx)`, used to detect self-expanding
    /// polymorphic towers (`Foo<T>` -> `Wrap<Foo<T>>` -> `Foo<Wrap<...>>`)
    /// before combinatorial blowup.
    active_generic_shapes: Vec<(FileId, String, u32)>,
    /// Active `(file, name, shape_idx)` pairs in `shape_iface_args`, preventing
    /// infinite recursion on self-referential generic interface shapes.
    unifying_shape_ifaces: HashSet<(FileId, String, u32)>,
    /// The generic aliases whose bodies are being read, and for each the
    /// layout reserved for it by a use of itself met on the way, if one was.
    instances_open: HashMap<InstantiationKey, Option<u32>>,
    /// For each of those, how deep in containers its reading began, and the
    /// sum reserved for it where a use of itself was met inside something it
    /// holds and its body is not a layout: a conditional type that comes to
    /// a record of itself.
    instances_held: HashMap<InstantiationKey, (usize, Option<u32>)>,
    /// The instantiations made since a caller asked to be told, so it can undo
    /// them.
    ///
    /// A generic interface is laid out once per set of arguments and the
    /// answer is kept, which is what makes two files naming one instantiation
    /// name one layout. One built before its bases have their members would
    /// keep a layout missing every inherited one, so `declare_consts`, which
    /// reads an annotation ahead of everything, undoes those and lets the walk
    /// build them again against a filled base. Only those: an instantiation
    /// whose bases were filled is the same layout whenever it is made.
    fresh_instances: Option<Vec<InstantiationKey>>,
    incomplete_instantiations: HashSet<InstantiationKey>,
    refresh_instantiations: HashSet<InstantiationKey>,
    /// Whether the base just merged had no members yet, which is what makes
    /// the instantiation around it provisional.
    base_unfilled: bool,
    /// Whether a member just read had a computed key nothing could name yet,
    /// which makes the instantiation around it provisional for the same
    /// reason a base with no members does.
    ///
    /// `readonly [Unify.typeSymbol]?: unknown` is a name another file's
    /// `declare const` hands out, and a file walked before that one dropped
    /// the member and kept the layout. Effect's `Effect` was then four fields
    /// where it was read early and seven where it was read late, which is two
    /// layouts for one instantiation and every value of it refused for the
    /// other.
    key_unnamed: bool,
    /// The type each parameter in scope stands for, innermost last.
    type_params: Vec<HashMap<String, Ty>>,
    /// Nesting depth of erased generic type-parameter scopes (signatures/bodies
    /// evaluated at their own type-parameter bounds rather than concrete call arguments).
    erased_depth: u32,
    /// `type_params` index of the currently-resolving uninstantiated generic
    /// signature's own erased scope (set only while resolving its return type).
    erased_sig_scope: Option<usize>,
    /// Nesting depth inside a type-parameter constraint (`T extends ...`).
    in_type_param_constraint: u32,
    /// Nesting depth inside a mapped type's key constraint (`[K in ...]`).
    in_mapped_constraint: u32,
    /// Type parameters bound to `Ty::Unknown` because an explicit `any` type
    /// argument was written for an unconstrained parameter, tagged by `type_params`
    /// depth so `checked_type_node` raises them as `any` rather than `unknown`.
    any_type_params: Vec<(usize, String)>,
    /// Generic function instance names instantiated at erased bounds by
    /// `generic_as_value`, so `drain_generic_bodies` checks their bodies with
    /// `erased_depth > 0`.
    erased_instance_names: HashSet<String>,
    /// Local classes (by class AST `NodeId`) whose prototype receives a helper
    /// prototype (e.g. `Object.assign(LocalClass.prototype, makePrimitiveProto(...))`),
    /// mapped to that parent prototype's class name.
    local_proto_parents: HashMap<NodeId, String>,
    /// Signatures requiring call-site resolution, including predicates without
    /// type parameters, in the same order as `Analysis::fn_sets`.
    generic_sets: HashMap<u32, Vec<Option<GenericMember<'a>>>>,
    /// Generic overload members parallel to `Analysis::overloads`.
    generic_overloads: HashMap<String, Vec<Option<GenericMember<'a>>>>,
    call_predicates: HashMap<(u32, NodeId), Predicate>,
    /// What each instance of a generic function was made from, by the
    /// instance's name: the declaration and the arguments. A call through an
    /// instance's answer reads it to make the instance again with more.
    instance_args: HashMap<String, (GenericFn<'a>, HashMap<String, Ty>)>,
    /// `GenericFn::inner` of the instance whose signature or body is being
    /// read, so `own_type_params` keeps those bindings.
    composite: Vec<String>,
    /// An `interface C` standing beside a `class C`, by the name both carry.
    ///
    /// TypeScript merges the two and so does this: the interface's properties
    /// become the class's, laid out where the class's own are. Kept here
    /// rather than registered as a shape, because two things of one name are
    /// one thing and a layout compared by index has to be one.
    /// Methods declared on a companion `interface C` beside `class C` whose
    /// bodies may be supplied by a prototype mixin before hierarchy resolution.
    pending_iface_methods: Vec<(String, String, FileId, Span)>,
    class_ifaces: Vec<HashMap<String, &'a TSInterfaceDeclaration<'a>>>,
    /// Every member a program declared on a builtin surface, paired with the
    /// assignment that gives it a body. `extend.rs` is the whole of it.
    ext_decls: HashMap<(String, String), extend::ExtDecl<'a>>,
    /// Instantiations whose body has not been typed yet.
    pending_ext: Vec<String>,
    /// How many generic *aliases* are being expanded right now.
    ///
    /// A generic interface reserves its layout before it resolves its fields,
    /// which is what makes `CommandDef<T>` holding a
    /// `Record<string, CommandDef<unknown>>` terminate. An alias has no layout
    /// to reserve: `type A<T> = ... A<F<T>> ...` is a rewrite, and one that
    /// rewrites into itself has no fixed point. TypeScript bounds the same
    /// thing and reports TS2589 for it; this bounds it and names the alias.
    alias_depth: usize,
    /// The aliases whose bodies are being rewritten right now, by the file
    /// that wrote each. An alias reached while it is already in here names
    /// itself, which is the refusal rather than the depth bound.
    expanding: HashSet<(FileId, String)>,
    /// How many unions have settled on `unknown` since the pass began.
    ///
    /// A union holding `unknown` beside shapes `unknown` already holds is
    /// `unknown`, which is an ordinary simplification and also the one thing
    /// that can close a cycle of aliases: `JSONValue` names itself through a
    /// record and an array, and what it settles on is the cell `unknown` is.
    /// Reading this either side of an alias body is how the refusal tells that
    /// cycle from `type Loop = Loop[]`, which settles on nothing.
    cells: u32,
    /// The aliases that named themselves during the expansion running now, so
    /// the exit knows to check what the cycle settled on rather than answering
    /// whatever the body happened to rewrite to.
    recursed: HashSet<(FileId, String)>,
    /// The discriminated union reserved for an alias that names itself through
    /// a union body, by the file that wrote it.
    ///
    /// A union of layouts is a layout, so an alias that is one can be reserved
    /// before its members are known exactly as a generic interface's shape is,
    /// and the occurrence inside the body then finds the reservation instead
    /// of expanding again. Kept past the expansion rather than cleared with
    /// `expanding`, because a second use of the alias has to reach the same
    /// index: two reservations would make `Wrap<AST>` two shapes, and the
    /// union over them two types that no value is both of.
    alias_unions: HashMap<(FileId, String), u32>,
    plain_alias_sums: HashMap<(FileId, String), u32>,
    /// Stable tagged types for recursive container unions, including generic instances.
    alias_sums: HashMap<InstantiationKey, (Ty, Option<usize>)>,
    /// The first sum holding each list of members, which `intern_sum` asks
    /// for every union the program spells: scanning every sum for it was a
    /// comparison of member lists per sum per union, and Effect's program
    /// has thousands of both.
    sum_index: HashMap<Vec<Ty>, u32>,
    /// Per scope a generic function's instance is typed in, the function and
    /// how many of its own instances stand behind this one: an instance whose
    /// type arguments name a class an instance of the same function made is
    /// one generation further.
    instance_generation: HashMap<u32, (FileId, String, u32)>,
    type_container_depth: usize,
    shape_by_name: Vec<HashMap<String, u32>>,
    /// An interface whose whole body is a call signature, which is a function
    /// type written the long way. It has no layout, so the name answers the
    /// signature and never the shape reserved for it.
    call_ifaces: Vec<HashMap<String, crate::ty::FnTy>>,
    exports: Vec<HashMap<String, Export<'a>>>,
    imported_type_origins: Vec<HashMap<String, (FileId, String)>>,
    /// Every global key handed out, so a second `Point` gets a second key
    /// rather than overwriting the first.
    taken: HashSet<String>,
    shape_intern: HashMap<LayoutKey, u32>,
    /// What each field written through a key `tsc` types as `any` holds past
    /// its declared type, from the last reading, by the layout's key and the
    /// field's name.
    held_past: Widened,
    /// `held_past` grouped by `LayoutKey` so `widen_fields` checks membership
    /// by slice borrow without cloning `key` per field.
    held_past_by_layout: WidenedByLayout,
    /// The same, found this reading.
    held_found: Widened,
    /// What each annotation is read as from the last reading, where what is
    /// handed to it holds its layouts at others, and what this reading found:
    /// `None` where two values disagreed and the annotation stays as written.
    refined_past: Refined,
    refined_found: HashMap<NodeId, Option<(NodeId, Refinement)>>,
    refused_past: HashSet<NodeId>,
    refused_found: HashSet<NodeId>,
    /// Bindings declared present that are handed a value `tsc` types present
    /// under unchecked indexing and this compiler holds as possibly absent,
    /// from the last reading and found in this one: each is held as absent
    /// too, so a test of it sees `undefined` and a read through it is where
    /// it is asserted, as in node.
    absent_past: HashSet<SymbolId>,
    absent_found: HashSet<SymbolId>,
    /// Element reads held as possibly absent under unchecked indexing because
    /// the program tests what they answer.
    read_absent: HashSet<NodeId>,
    /// Every property a `string & L` declares, which the record a `String`
    /// object's properties live in is laid out from.
    string_prop_fields: Vec<Field>,
    lambda_n: u32,
    /// The declarators whose initializers are being typed, innermost last.
    ///
    /// A closure written inside one of these captures a name that has no value
    /// yet: `const server = createServer(() => server.address())` makes the
    /// closure before the assignment happens. JavaScript captures the binding
    /// rather than the value, so the capture has to be a cell whichever way
    /// the variable was declared, and a `const` is otherwise copied.
    initializing: Vec<SymbolId>,
    /// The member of a family whose body is being typed, and the family: see
    /// `Analysis::family_refs`.
    member_decl: Option<(NodeId, Vec<SymbolId>)>,
    /// The declarations typed where a use above them asked, each until the
    /// walk reaches where it is written.
    hoisted_typed: HashSet<(u32, SymbolId)>,
    pub a: Analysis,
    pub errors: Vec<Error>,
    cur_fn: Option<FnKey>,
    /// The `return`s of the body whose answer is being read, each with
    /// whether it was bare, gathered where `cur_fn` is the function the
    /// gathering started in: a nested function's own are its own.
    return_collect: Option<ReturnsSeen>,
    /// The getters that said nothing about what they answer, waiting to see
    /// whether their bodies do.
    ///
    /// The signature is built where the class is declared and no body has been
    /// typed by then, so the refusal is held here and reported after
    /// `infer_params` has had its rounds. What is kept is the class, the
    /// member and the line, which is all the message needs.
    ///
    /// The file travels with the span because `err` reads `self.file` for
    /// it, and by the time this is drained that is whatever the last walk
    /// left behind: a span from the declaring file was being reported
    /// against an unrelated one, at whatever line the offset happened to
    /// land on.
    inferring_members: bool,
    /// Return types a member inference attempt must wait for.
    pending_member_returns: HashSet<String>,
    /// The members `infer_members` has settled, by class, which a later pass
    /// does not type again. A class made again from blank, as a local class
    /// is when its factory is revisited, starts with none.
    settled_members: HashMap<String, HashSet<String>>,
    /// The classes made again from blank since the member pass running now
    /// began, which that pass did not see as they are now.
    remade_classes: HashSet<String>,
    /// The member whose return is being read off its body, by symbol.
    inferring_member: Option<String>,
    /// The JS class field `(class, field)` whose type is being inferred from
    /// assignments inside its own methods, so self-reads do not stall inference.
    inferring_js_field: Option<(String, String)>,
    member_read_pending: bool,
    pending_getters: Vec<(String, String, FileId, Span)>,
    /// The fields whose type only their initialiser knows, waiting for a pass
    /// that may ask it. The layout is sorted by name and every slot is one
    /// word, so a type settled later moves no offset. The flag says the
    /// field is a static, a class holding the two under separate names.
    pending_fields: Vec<(String, String, bool, FileId, Span)>,
    /// Whether the expression being typed is written outside every function
    /// and runs inside one.
    ///
    /// A parameter's default runs in the callee and a class field's
    /// initialiser runs in the constructor, so a module binding either of them
    /// names is captured by that body and has to be a global rather than a
    /// slot in `main`'s frame. `cur_fn` cannot say so: signatures and field
    /// lists are both resolved before any body is walked.
    runs_elsewhere: bool,
    cur_class: Option<String>,
    /// The arguments an open instance takes this reading, from the last.
    rebound: HashMap<Site, Vec<Ty>>,
    /// Generic class declarations erased to `Ty::Unknown` because an erased
    /// (`unknown`) instance is constructed while a concrete uninstantiated
    /// specialization is referenced (e.g. `self as HashMapImpl<K, V>`).
    erased_classes: HashSet<(FileId, NodeId)>,
    /// Each open instance made, and the contexts it was read in.
    open_sites: HashMap<String, Vec<Site>>,
    /// The parameters `read_type_args` last fell back to a default for.
    defaulted_args: Vec<String>,
    /// How deep the scope stack was at a generic method call, before the
    /// receiver class's own arguments were pushed for its declaration: what
    /// the check stage inferred for the call is written in the caller's
    /// names, and read under the callee's a `T` of each would be the other.
    caller_scope: Option<usize>,
    /// The instance each open site met this reading, or `None` where it met
    /// two.
    rebinds: HashMap<Site, Option<Vec<Ty>>>,
    defining_class: Option<String>,
    /// The interface whose members are being resolved, so `this` written in
    /// one has the answer a class member's does.
    ///
    /// The layout is reserved before its fields are filled, which is what lets
    /// a member name it; monomorphic the way the class answer is, so an
    /// interface extended by another answers itself and never the extender.
    cur_shape: Option<u32>,
    changed: bool,
    /// Whether the expression the representation pass is about to read
    /// answers into something that cannot tell `-0` from `0`. An integer has
    /// no negative zero, so an operator that can answer one is an integer
    /// only where it cannot arise or where nothing downstream can see it.
    blind: bool,
    /// Bindings a read has shown can tell `-0` from `0`, which only grows.
    /// Every other `let` and `const` is taken to be blind to it, so what is
    /// stored in one is read the way its readers are.
    sign_read: HashSet<SymbolId>,
    /// This round's blind reads, and the bindings taken to be blind:
    /// `verify_blind_bindings` holds each of those to every one of its reads
    /// having been one of these.
    blind_reads: HashSet<(FileId, oxc_syntax::reference::ReferenceId)>,
    assumed_blind: HashMap<SymbolId, FileId>,
    force_f64: bool,
    /// Compile under TypeScript's default index typing (`a[i]: T`) instead of
    /// `noUncheckedIndexedAccess`.
    unchecked_index: bool,
    in_async: bool,
    /// Whether the function being checked took its `boolean` return from the
    /// position it is going into rather than from an annotation of its own.
    ///
    /// A predicate is asked whether what it answers is true, which every value
    /// is, and TypeScript declares that return `unknown` on `some`, `every`,
    /// `filter` and the `find` family for exactly that. A `boolean` the
    /// program wrote down is still checked: an annotation is the author saying
    /// what the body answers.
    ret_hinted: bool,
    /// What `yield` in the body being checked must hand over, when that body
    /// is a generator.
    yield_ty: Option<Ty>,
    /// What each `yield` hands over, collected while a generator that did not
    /// say is read for it.
    yield_probe: Option<Vec<Ty>>,
    /// Every generic function declared inside a body, by its binding.
    local_generics: HashMap<SymbolId, (FileId, &'a Function<'a>)>,
    /// Every function declared in a body that is not generic, which a call
    /// handing a structural parameter a wider layout compiles again for it.
    local_plain: HashMap<SymbolId, (FileId, &'a Function<'a>)>,
    /// The parameter types the next lambda typed takes in place of its
    /// annotations: an instance of a body-local function made for a call.
    forced_params: Option<Vec<Ty>>,
    any_callback_nodes: HashSet<NodeId>,
    /// A `catch` handler typed to ask whether it reads a member off its
    /// reason, which is the question a read off an `any` would answer away.
    reason_probe: bool,
    /// Each one's instances, by the scope the call was typed in, the binding
    /// and the type arguments: the instance's scope and signature.
    local_generic_instances: HashMap<(u32, SymbolId, Vec<Ty>), (u32, crate::ty::FnTy)>,
    /// The scope each instance's declaration was typed in, by the
    /// instance's scope and the binding.
    local_generic_owner: HashMap<(u32, SymbolId), u32>,
    /// What `prototype_classes` found before the classes were defined, for
    /// `prototype_objects` to lay out once types can be read.
    proto_plan: proto::Plan,
    /// Each instance's body, the file it is in and its scope, for the passes
    /// that walk bodies after typing.
    local_instance_fns: Vec<(FileId, u32, &'a Function<'a>)>,
    /// The same for a module's `const` arrow, by its initialiser.
    local_instance_arrows: Vec<(FileId, u32, &'a Expression<'a>)>,
    /// Each receiver field's instances, by class, name and type arguments.
    receiver_instances: HashMap<(String, String, Vec<Ty>), (u32, crate::ty::FnTy)>,
    /// How deep inside a type argument `unify_ty` is, where an absence in
    /// what it reads belongs to the type parameter rather than to a
    /// parameter that may be left off.
    unify_nested: u32,
    /// Final pass: record per-node reprs instead of only propagating.
    recording: bool,
    /// Which instantiation is being typed, or zero for the program itself.
    scope: u32,
    this_sym: Vec<Ty>,
    loop_facts: Vec<LoopFact>,
    /// A typed array whose length is a name the program already has.
    ///
    /// `const data = new Float64Array(N)` says `data.length === N` for the
    /// whole life of `data`: a typed array's length is its buffer's, and the
    /// only two things that change a buffer's length are `resize` and
    /// `transfer`, both of which have to be reached through `data.buffer`.
    /// So a loop bounded by `N` is bounded by the length, and `a[i]` in it
    /// needs no check.
    ///
    /// `bce.rs` fills it, once per body it walks, from the array's symbol to
    /// the bound's. Keyed the way `loop_fact` asks: it has the identifier the
    /// test names and wants the array it bounds.
    len_facts: std::collections::BTreeMap<SymbolId, SymbolId>,
    /// Functions still waiting on their call sites, in the order they were
    /// declared.
    ///
    /// A `Vec` rather than a map because `infer_params` walks it to a
    /// fixpoint and `just reproducible` holds this compiler to emitting the same
    /// module for the same source: a fixpoint whose result depends on hash
    /// iteration order would break that gate intermittently, which is the
    /// worst way to break it.
    pending: Vec<Pending>,
    /// O(1) index from `Pending::key` to its position in `pending`.
    /// Verified and rebuilt lazily by `pending_pos` if `pending` is mutated externally.
    pending_index: HashMap<String, usize>,
    /// The keys in `pending` that have not settled, for the lookup the walk
    /// does at every call. Read, never iterated.
    unsettled: HashSet<String>,
    /// Whether the walk is collecting what call sites pass rather than
    /// checking a program.
    probing: bool,
    /// True while `fill.rs` speculatively types writes to an empty container:
    /// an unbound local must return `Ty::Error` instead of recovering as `Ty::Num`.
    probing_fill: bool,
    /// Set whenever a speculative `fill.rs` read hits an unbound local so `agreed`
    /// discards composite literals containing `<refused>` fields.
    probing_fill_miss: bool,
    platform_lower_depth: u32,
    /// Per-round memoization of `lower(span, TypeId)` when context-independent.
    lowered_types: HashMap<(checker::TypeId, bool), Ty>,
    /// Counts cycle hits encountered during `lower()` so cycle-dependent results
    /// are never cached into `lowered_types`.
    lower_cycle_hits: u64,
    /// Counts `V::Reference` fallbacks to `lower_object` during `lower()` so
    /// pre-definition fallbacks are never cached into `lowered_types`.
    lower_fallback_hits: u64,
    /// Counts type-parameter / type-variable dependencies encountered during
    /// `lower()` so type-param-dependent results are never cached into
    /// `lowered_types`.
    lower_tp_hits: u64,
    /// Lazily built index of described types and class methods for O(1) dispatch
    /// in `tc_described_call` and `box_described_method`.
    described_index: std::cell::RefCell<Option<DescribedIndex>>,
    /// The binding a value being typed is on its way to, and the property of
    /// it where the value is a field of an object literal.
    ///
    /// An empty container has to look at what is put into it, and what is put
    /// into it is written `state.errors.push(...)`, so the walk has to know
    /// the literal is on its way to `state`.
    bound_to: Option<(SymbolId, Option<String>)>,
    /// What each empty container settled on, by the node it was written at.
    container: HashMap<NodeId, Ty>,
    /// Evaluated non-`.d.ts` files that contain an unhinted empty container.
    empty_files: Vec<FileId>,
    /// Set during an `infer_params` probing round if any empty container
    /// failed to settle in `settled_container`.
    empty_unsettled: bool,
    /// Per-file lazily constructed AST index for `fill.rs`.
    fill_indices: Vec<Option<std::rc::Rc<fill::FillIndex<'a>>>>,
    /// Lambdas written inline as an array method's callback.
    ///
    /// Every closure takes and returns a `number` as a double, because a
    /// function value carries no representation in its type. A callback
    /// written at the call site has exactly one caller, though, and that
    /// caller is a loop the compiler wrote: what it feeds in is the payload,
    /// so the body may hold the parameter as an integer and narrow once on
    /// entry. Any other lambda keeps the ABI's doubles throughout.
    elem_cb: HashSet<NodeId>,
    /// A function's parameter of function type that its body only ever calls,
    /// by the parameter's symbol: what every call through it passes, and what
    /// every lambda written at a call of the function hands back.
    fed: HashMap<SymbolId, Fed>,
    /// Those parameters by the function's key and their position, which is
    /// how a call of the function finds the lambdas it is handing over.
    fed_of: HashMap<String, Vec<(usize, SymbolId)>>,
    /// The functions `widen_entry` has seen reached other than by a call by
    /// name, kept because the body that registers a parameter in `fed` may be
    /// walked after the read that opens it.
    entry_widened: HashSet<String>,
    /// Precomputed Pass-B lookup of scope-0 generic function/arrow instances by AST node.
    scope0_instance: HashMap<NodeId, String>,
    /// Precomputed Pass-B lookup of class method AST nodes by `(FileId, NodeId)`.
    method_ast_by_node: HashMap<(FileId, NodeId), &'a MethodDefinition<'a>>,
    /// Cached result of whether any shape or class field snapshots a `number` collection.
    any_layout_snapshots_num: Option<bool>,
}

/// Precomputed per-round index of described classes/types and class methods
/// used by `tc_described_call` and `box_described_method` to avoid O(D * C * (D + C))
/// scans per dynamic call or property read.
pub(super) struct DescribedIndex {
    described_len: usize,
    class_order_len: usize,
    classes_len: usize,
    /// Non-class types in `a.described` that can carry a method (`Promise`,
    /// `Tuple`, or a builtin surface).
    pub(super) non_class_described: Vec<Ty>,
    /// `is_any == true`: classes in `a.described` plus all subclasses in
    /// `class_order`, pre-sorted deepest-subclass-first, indexed by method name.
    pub(super) any_class_methods: HashMap<String, Vec<Ty>>,
    /// `is_any == false`: classes directly in `a.described`, indexed by method name.
    pub(super) exact_class_methods: HashMap<String, Vec<Ty>>,
    /// Every class in `class_order` defining a non-abstract method `prop`,
    /// indexed by `prop`, for O(1) lookup in `box_described_method`.
    pub(super) method_classes: HashMap<String, Vec<String>>,
    /// Set of every class in `a.described` and all its descendants in `class_order`.
    pub(super) described_classes: HashSet<String>,
}

impl<'a> Infer<'a> {
    pub(super) fn ensure_described_index(&self) -> std::cell::Ref<'_, DescribedIndex> {
        let stamp = (self.a.described.len(), self.a.class_order.len(), self.a.classes.len());
        let stale = {
            let idx = self.described_index.borrow();
            idx.as_ref().is_none_or(|d| {
                (d.described_len, d.class_order_len, d.classes_len) != stamp
            })
        };
        if stale {
            let built = self.build_described_index(stamp);
            *self.described_index.borrow_mut() = Some(built);
        }
        std::cell::Ref::map(self.described_index.borrow(), |opt| opt.as_ref().expect("populated above"))
    }

    fn build_described_index(&self, stamp: (usize, usize, usize)) -> DescribedIndex {
        let mut exact_classes: Vec<String> = Vec::new();
        let mut exact_set: HashSet<&str> = HashSet::default();
        let mut non_class_described: Vec<Ty> = Vec::new();
        for t in &self.a.described {
            match t {
                Ty::Class(cls) => {
                    if exact_set.insert(cls.as_str()) {
                        exact_classes.push(cls.clone());
                    }
                }
                Ty::Promise(_) | Ty::Tuple(_) | Ty::Gen(..) | Ty::AsyncGen(_) | Ty::Iter(_) => {
                    non_class_described.push(t.clone())
                }
                _ => {
                    if !crate::api::surfaces_for(t).is_empty() {
                        non_class_described.push(t.clone());
                    }
                }
            }
        }

        let mut described_classes: HashSet<String> = exact_classes.iter().cloned().collect();
        let mut any_classes: Vec<String> = exact_classes.clone();
        if !exact_set.is_empty() {
            let max_hops = self.a.classes.len();
            for k in &self.a.class_order {
                if described_classes.contains(k.as_str()) {
                    continue;
                }
                let mut at = self.a.classes.get(k).and_then(|ci| ci.base.as_deref());
                let mut hops = 0usize;
                while let Some(b) = at {
                    if exact_set.contains(b) {
                        described_classes.insert(k.clone());
                        any_classes.push(k.clone());
                        break;
                    }
                    hops += 1;
                    if hops > max_hops {
                        break;
                    }
                    at = self.a.classes.get(b).and_then(|ci| ci.base.as_deref());
                }
            }
        }

        // Deepest subclass first so `DescAsk::Class` matches overrides before bases.
        let max_hops = self.a.classes.len();
        let depth = |c: &str| -> usize {
            let mut n = 0usize;
            let mut at = self.a.classes.get(c).and_then(|ci| ci.base.as_deref());
            while let Some(b) = at {
                n += 1;
                if n > max_hops {
                    break;
                }
                at = self.a.classes.get(b).and_then(|ci| ci.base.as_deref());
            }
            n
        };
        any_classes.sort_by_key(|c| std::cmp::Reverse(depth(c)));

        let mut exact_class_methods: HashMap<String, Vec<Ty>> = HashMap::default();
        for cls in &exact_classes {
            let Some(ci) = self.a.classes.get(cls) else { continue };
            let cty = Ty::Class(cls.clone());
            for prop in ci.methods.keys() {
                if self.a.class_member_visible(cls, prop) && ci.field(prop).is_none() {
                    exact_class_methods.entry(prop.clone()).or_default().push(cty.clone());
                }
            }
        }

        let mut any_class_methods: HashMap<String, Vec<Ty>> = HashMap::default();
        for cls in &any_classes {
            let Some(ci) = self.a.classes.get(cls) else { continue };
            let cty = Ty::Class(cls.clone());
            for prop in ci.methods.keys() {
                if self.a.class_member_visible(cls, prop) && ci.field(prop).is_none() {
                    any_class_methods.entry(prop.clone()).or_default().push(cty.clone());
                }
            }
        }

        let mut method_classes: HashMap<String, Vec<String>> = HashMap::default();
        for cls in &self.a.class_order {
            let Some(ci) = self.a.classes.get(cls) else { continue };
            for prop in ci.methods.keys() {
                if ci
                    .abstract_members
                    .iter()
                    .any(|s| matches!(s, crate::infer::VSlot::Method(n) if n == prop))
                {
                    continue;
                }
                method_classes.entry(prop.clone()).or_default().push(cls.clone());
            }
        }

        DescribedIndex {
            described_len: stamp.0,
            class_order_len: stamp.1,
            classes_len: stamp.2,
            non_class_described,
            any_class_methods,
            exact_class_methods,
            method_classes,
            described_classes,
        }
    }
}

/// What flows through a parameter of function type that is only ever called.
///
/// The closure ABI passes every number as a double, but a lambda written at a
/// call of a function whose parameter goes nowhere but into calls has exactly
/// the callers that body writes, which is what `feed_callback` already relies
/// on for the loops the compiler writes. `args` is the join of what those
/// calls pass, so the lambda may hold a parameter as an integer and narrow
/// once on entry, and `ret` is the join of what every lambda handed over
/// computes, so the call may narrow the double it gets back. `open` is the
/// parameter reached any other way: read as a value, handed something that is
/// not a lambda written at the call, or its function reached as a value, any
/// of which brings callers or callees this cannot see.
#[derive(Clone)]
struct Fed {
    args: Vec<Repr>,
    arity: Option<usize>,
    ret: Repr,
    open: bool,
}

/// A loop whose induction variable is known to stay inside an array's bounds.
#[derive(Clone)]
struct LoopFact {
    /// The arrays a length guard outside the loop would free from growing.
    guarded: Vec<SymbolId>,
    iv: SymbolId,
    /// Array whose `.length` bounds the induction variable, if any.
    bound_array: Option<SymbolId>,
    /// Typed arrays whose length is the name the test bounds against.
    ///
    /// `for (let i = 0; i < N; i++)` over a `new Float64Array(N)` is the same
    /// fact as `i < data.length` written the way a program that has the length
    /// under a name writes it, and it is the shape every numeric kernel has.
    /// More than one, because two views built from one `N` are both bounded.
    bound_lens: Vec<SymbolId>,
    /// The induction variable starts at a provably non-negative value.
    nonneg: bool,
    /// A loop whose range is computed rather than written: the name it starts
    /// at and the name it stops at.
    ///
    /// Nothing about the range is provable here, so an access under one is
    /// proved *conditionally*: `from >= 0 && to <= a.length` is one test the
    /// builder emits outside the loop, and the loop is emitted twice. The
    /// accesses go in `slice_guards` rather than in `unchecked`, which is what
    /// keeps the slow copy the program as it was.
    slice: Option<(SymbolId, SymbolId)>,
    /// Where the body first steps the induction variable forward, for a slice
    /// whose body does. An access written after it may be at `to` and is left
    /// checked; one written before it is inside the range the test proved.
    first_step: Option<u32>,
    /// The names the body assigns or resizes, none of which a slice's test
    /// may rest on: an array read under it has to hold the length the test
    /// saw for the whole loop.
    moved: Vec<SymbolId>,
    /// Which loop the guard belongs to, for the entry the accesses are filed
    /// under.
    at: Option<NodeId>,
}

/// What a loop body does to the names a loop fact depends on.
#[derive(Default)]
struct Effects {
    assigned: HashSet<SymbolId>,
    /// Arrays whose length the body may change.
    resized: HashSet<SymbolId>,
    /// The body calls something this pass cannot see into.
    ///
    /// Naming `pop` is not enough: a closure that pops is a call to an
    /// identifier, and a loop bounded by `a.length` whose body shrinks `a`
    /// before reading `a[i]` reads past the end. The read is inside the
    /// allocation, so it answers with rubbish rather than trapping, which is
    /// the worst way for it to be wrong.
    opaque_call: bool,
    /// The induction variable and the array whose length bounds it, for the
    /// fact currently under test. A store through that exact pair is the one
    /// store that cannot resize.
    exempt: Option<(SymbolId, SymbolId)>,
    /// Arrays a store in the body indexes at that induction variable. Such a
    /// store cannot grow its array once the array is as long as the loop's
    /// bound, which is a condition the loop can be split on.
    at_iv: HashSet<SymbolId>,
    /// Typed arrays, whose length a store can never change: writing past the
    /// end of a view is a no-op rather than a growth, and the only two things
    /// that move a view's length are on the buffer under it.
    views: HashSet<SymbolId>,
    /// Arrays the body may lengthen by some *other* means than a store at the
    /// induction variable. A guard on the length only survives the loop if
    /// nothing in here touches the array, and `resized` cannot answer that:
    /// the very store the guard is for puts its array in `resized`.
    resized_elsewhere: HashSet<SymbolId>,
}

impl Effects {
    fn bounded_store(
        &self,
        inf: &Infer<'_>,
        target: SymbolId,
        index: &Expression<'_>,
    ) -> bool {
        if self.views.contains(&target) {
            return true;
        }
        let Some((_, arr)) = self.exempt else { return false };
        target == arr && self.indexed_at_iv(inf, index)
    }

    fn indexed_at_iv(&self, inf: &Infer<'_>, index: &Expression<'_>) -> bool {
        let Some((iv, _)) = self.exempt else { return false };
        let Expression::Identifier(id) = index else { return false };
        inf.sym_of(id) == Some(iv)
    }
}

#[derive(Clone, Copy, Default)]
pub struct Options {
    pub strict_f64: bool,
    pub unchecked_index: bool,
    /// What the program is being built for, which decides how wide a pointer
    /// is in every layout the checker settles.
    pub target: crate::target::Target,
}

/// Type check the program, and again if it turns out to box.
///
/// Whether a value of a type outside `unknown`'s six shapes ever crosses into
/// one is whole-program information, and the narrowing needs it: with the
/// described member present `typeof x === "object"` admits a box, and a
/// program that has none would narrow to a wider set than it can reach. So the
/// first pass runs without it and records the coercions that wanted it, and
/// only a program that actually boxes pays for the second.
///
/// Recording is independent of the member list: `boxable` is asked of the
/// value's own type, so what the first pass finds is what the second will.
/// The exception is a pass that lays a field out wider than the pass that
/// decided the list did: it boxes what that field now holds, which no earlier
/// pass could, so the list it finds is the one the next pass takes.
///
/// An open instance of a generic class, made by a `new` that pinned no
/// argument but to `any`, which `tsc` lets go anywhere an instance is wanted,
/// is the same kind of answer: the first reading records the instance it
/// meets in each class instance, and the next makes that one at the `new`.
///
/// Only a `new`'s: a class's field written with the class bare is part of
/// that class's layout, and rebinding it made two instances that were one
/// layout two layouts, which refused more of Effect than it allowed.
pub fn analyze<'a>(graph: &'a Graph<'a>, opts: Options) -> Result<Analysis, Vec<Error>> {
    crate::own::table::set_native_classes(HashMap::default());
    let phase = std::env::var_os("FERRITS_PHASES").is_some();
    let mut carry = Carry::default();
    let mut decided_under: Option<Widened> = None;
    let mut pass_a_ms: u128 = 0;
    let mut rounds: usize = 0;

    let mut settled_inf: Option<Infer<'a>> = None;
    let mut last_err: Option<Vec<Error>> = None;
    let mut reusable_checked: Option<Box<lower::Checked<'a>>> = None;

    for round in 0..6 {
        rounds = round + 1;
        let ta = std::time::Instant::now();
        let reused = reusable_checked.is_some();
        let mut found = Carry::default();
        let inf = match typed(graph, opts, &carry, false, reusable_checked.take()) {
            Ok(mut inf) => {
                found.rebound = inf.rebinds_found();
                found.widened = inf.widenings_found();
                found.refined = inf.refinements_found();
                found.refused = inf.refusals_found();
                found.absent = inf.absent_found.clone();
                found.erased_classes = inf.erased_classes_found();
                found.described = inf.boxed_types();
                if !inf.errors.is_empty() {
                    reusable_checked = reuse_checked(inf.checked.take());
                    last_err = Some(inf.errors);
                    None
                } else {
                    last_err = None;
                    Some(inf)
                }
            }
            Err(failed) => {
                let (errors, c, chk) = *failed;
                found = c;
                reusable_checked = reuse_checked(chk);
                last_err = Some(errors);
                None
            }
        };
        let round_ms = ta.elapsed().as_millis();
        pass_a_ms += round_ms;

        let fresh = decided_under.as_ref() != Some(&carry.widened) && !found.described.is_empty();
        let described = if carry.described.is_empty() || fresh {
            decided_under = Some(carry.widened.clone());
            std::mem::take(&mut found.described)
        } else {
            carry.described.clone()
        };
        let described_new = described != carry.described;
        let rebound_new = found.rebound.iter().any(|(site, args)| carry.rebound.get(site) != Some(args));
        let widened_new = found.widened.iter().any(|(at, held)| carry.widened.get(at) != Some(held));
        let refined_new = found.refined.iter().any(|(at, ty)| carry.refined.get(at) != Some(ty));
        let refused_new = found.refused.iter().any(|at| !carry.refused.contains(at));
        let absent_new = found.absent.iter().any(|at| !carry.absent.contains(at));
        let erased_new = found.erased_classes.iter().any(|d| !carry.erased_classes.contains(d));
        let converged = !described_new
            && !rebound_new
            && !widened_new
            && !refined_new
            && !refused_new
            && !absent_new
            && !erased_new;
        if phase {
            eprintln!(
                "    infer round {round}: {round_ms} ms (checker_reused={reused}, converged={converged}, \
                 described={described_new}, rebound={rebound_new}, widened={widened_new}, \
                 refined={refined_new}, refused={refused_new}, absent={absent_new}, erased={erased_new})"
            );
        }

        if converged || round == 5 {
            settled_inf = inf;
            break;
        }
        if let Some(mut inf) = inf {
            reusable_checked = reuse_checked(inf.checked.take());
        }
        carry.described = described;
        carry.rebound.extend(std::mem::take(&mut found.rebound));
        carry.widened.extend(std::mem::take(&mut found.widened));
        carry.refined.extend(std::mem::take(&mut found.refined));
        carry.refused.extend(std::mem::take(&mut found.refused));
        carry.absent.extend(std::mem::take(&mut found.absent));
        carry.erased_classes.extend(std::mem::take(&mut found.erased_classes));
        carry.refined.retain(|at, _| !carry.refused.contains(at));
    }

    let Some(inf) = settled_inf else {
        return Err(last_err.unwrap_or_default());
    };
    let tb = std::time::Instant::now();
    let res = finish_analyze(inf, opts.strict_f64);
    if phase {
        eprintln!(
            "  infer breakdown: {} round(s), pass_a={} ms, pass_b={} ms",
            rounds,
            pass_a_ms,
            tb.elapsed().as_millis(),
        );
    }
    res
}

/// A generic class, by its declaration, and the class instance an open
/// instance of it is read in.
pub(crate) type Site = ((FileId, NodeId), Option<String>);

/// One name a keyed call may reach: the name, the member it calls and what
/// that call answers.
pub type KeyedCall = (String, String, Ty);

/// One type a box may hold where a method is called on it, and what the
/// call answers there, `None` where the box stops the call instead.
pub type DescribedArm = (Ty, Option<Ty>);

/// A layout as `intern_layout` keys it: each field's name, type and whether
/// it may be left out.
pub(crate) type LayoutKey = Vec<(String, Ty, bool)>;

/// The types a layout's field holds past the one it declares, by the
/// layout's key as declared and the field's name.
pub(crate) type Widened = HashMap<(LayoutKey, String), Vec<Ty>>;

/// `Widened` indexed by `LayoutKey` first so `widen_fields` can probe by slice.
pub(crate) type WidenedByLayout = HashMap<LayoutKey, HashMap<String, Vec<Ty>>>;

/// What one reading of the program hands the next.
#[derive(Default)]
pub(crate) struct Carry {
    /// The types the program boxes, which `unknown` describes.
    described: Vec<Ty>,
    /// The arguments each open instance takes in a context, those of the
    /// instance it met there.
    rebound: HashMap<Site, Vec<Ty>>,
    /// What a field stored through a key `tsc` types as `any` holds.
    widened: Widened,
    /// What an annotation is read as where every value handed to it holds
    /// its layouts at others, by the annotation's node.
    refined: Refined,
    /// The annotations a refinement was tried on and a second value did not
    /// fit, read as written from then on.
    refused: HashSet<NodeId>,
    /// The bindings held as possibly absent though declared present.
    absent: HashSet<SymbolId>,
    /// Generic class declarations erased to `Ty::Unknown` across rounds.
    erased_classes: HashSet<(FileId, NodeId)>,
}

/// Where an annotation's reading comes from, said so the next reading can
/// answer it in its own tables: a type carried over would name layouts and
/// unions that reading has not made yet, or has made under other numbers.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Refinement {
    /// What the check stage types the expression at this node of this file.
    Expr(FileId, NodeId),
    /// What another annotation is read as.
    Annotation(NodeId),
    /// The container the annotation names, holding `unknown`s: a record the
    /// program stores values into that its type does not admit, through
    /// aliases `tsc` takes by covariance, holds every one of them only as
    /// the cell does.
    Opaque,
}

pub(crate) type Refined = HashMap<NodeId, Refinement>;

fn reuse_checked<'a>(mut checked: Option<Box<lower::Checked<'a>>>) -> Option<Box<lower::Checked<'a>>> {
    if let Some(c) = checked.as_mut() {
        if c.host_standing {
            return None;
        }
        c.reset_round();
    }
    checked
}

type TypedErr<'a> = Box<(Vec<Error>, Carry, Option<Box<lower::Checked<'a>>>)>;

/// Every expression typed, every body checked, and nothing laid out: the
/// half of the analysis that answers what TypeScript answers.
///
/// `keep_going` reads past the checkpoint between the declarations and the
/// bodies, so a program with errors in both is still typed throughout.
fn typed<'a>(
    graph: &'a Graph<'a>,
    opts: Options,
    carry: &Carry,
    keep_going: bool,
    checked: Option<Box<lower::Checked<'a>>>,
) -> Result<Infer<'a>, TypedErr<'a>> {
    let (described, rebound) = (&carry.described, carry.rebound.clone());
    let mut held_past_by_layout = WidenedByLayout::default();
    for ((layout, field_name), tys) in &carry.widened {
        held_past_by_layout
            .entry(layout.clone())
            .or_default()
            .insert(field_name.clone(), tys.clone());
    }
    let n = graph.units.len();
    let mut inf = Infer {
        evaluated: graph.evaluated(),
        graph,
        checked,
        pattern_parents: HashMap::default(),
        this_dropped: false,
        binds_arguments: Vec::new(),
        quiet: false,
        speculative: false,
        asserted_literal: None,
        cast_arity: None,
        quiet_errors: 0,
        runs_elsewhere: false,
        inferring_members: false,
        pending_member_returns: HashSet::default(),
        settled_members: HashMap::default(),
        remade_classes: HashSet::default(),
        inferring_member: None,
        inferring_js_field: None,
        member_read_pending: false,
        pending_getters: Vec::new(),
        pending_fields: Vec::new(),
        file: 0,
        code: Vec::new(),
        aliases: vec![HashMap::default(); n],
        type_ns: vec![HashMap::default(); n],
        ns_bare: vec![HashMap::default(); n],
        ns_scope: None,
        type_namespace_cache: HashMap::default(),
        iface_alias: vec![HashMap::default(); n],
        global_types: HashMap::default(),
        generic_aliases: vec![HashMap::default(); n],
        generic_shapes: vec![HashMap::default(); n],
        interface_declarations: HashMap::default(),
        augmenting: HashMap::default(),
        augmented: HashSet::default(),
        interfaces_done: HashSet::default(),
        deferred_joins: Vec::new(),
        deferred_unions: Vec::new(),
        interface_headers: HashMap::default(),
        interface_projections: HashSet::default(),
        in_progress_fields: Vec::new(),
        generic_fns: vec![HashMap::default(); n],
        generic_statics: HashMap::default(),
        generic_classes: vec![HashMap::default(); n],
        local_generic_classes: HashMap::default(),
        reading_callables: 0,
        reading_unused_alias: false,
        phantoms: HashMap::default(),
        self_erased: HashMap::default(),
        self_erased_classes: HashSet::default(),
        deferred_layouts: Vec::new(),
        relayouts: Vec::new(),
        class_instances: HashMap::default(),
        shape_classes: HashMap::default(),
        generic_methods: HashMap::default(),
        dts_generic_members: HashMap::default(),
        class_args: HashMap::default(),
        method_instances: HashMap::default(),
        pending_methods: Vec::new(),
        pending_classes: Vec::new(),
        flattened: HashSet::default(),
        defined: HashSet::default(),
        defining: HashSet::default(),
        class_sources: HashMap::default(),
        pending_bases: Vec::new(),
        base_extras: HashMap::default(),
        shapes_with_this: HashSet::default(),
        shape_this_origins: HashMap::default(),
        shape_declarations: HashMap::default(),
        sig_deferred: false,
        any_receivers: Vec::new(),
        deferred_sigs: Vec::new(),
        const_initializers: HashMap::default(),
        param_declared: HashMap::default(),
        param_value: HashMap::default(),
        initializers_ready: false,
        hierarchy_resolved: false,
        resolving_constructors: HashSet::default(),
        resolving_callable_origin: 0,
        param_ctor_origins: HashMap::default(),
        no_narrow_node: None,
        expandos: HashMap::default(),
        expandos_settled: HashSet::default(),
        expandos_resolving: HashSet::default(),
        scope_n: 0,
        class_depth: 0,
        fn_instances: HashMap::default(),
        pending_instances: Vec::new(),
        return_inference_depth: 0,
        instantiations: HashMap::default(),
        erased_instantiations: HashMap::default(),
        plain_alias_cache: HashMap::default(),
        erased_plain_alias_cache: HashMap::default(),
        active_generic_shapes: Vec::new(),
        unifying_shape_ifaces: HashSet::default(),
        instances_open: HashMap::default(),
        instances_held: HashMap::default(),
        fresh_instances: None,
        incomplete_instantiations: HashSet::default(),
        refresh_instantiations: HashSet::default(),
        base_unfilled: false,
        key_unnamed: false,
        type_params: Vec::new(),
        erased_depth: 0,
        erased_sig_scope: None,
        in_type_param_constraint: 0,
        in_mapped_constraint: 0,
        any_type_params: Vec::new(),
        erased_instance_names: HashSet::default(),
        local_proto_parents: HashMap::default(),
        generic_sets: HashMap::default(),
        generic_overloads: HashMap::default(),
        call_predicates: HashMap::default(),
        instance_args: HashMap::default(),
        composite: Vec::new(),
        pending_iface_methods: Vec::new(),
        class_ifaces: vec![HashMap::default(); n],
        ext_decls: HashMap::default(),
        pending_ext: Vec::new(),
        alias_depth: 0,
        alias_unions: HashMap::default(),
        plain_alias_sums: HashMap::default(),
        alias_sums: HashMap::default(),
        sum_index: HashMap::default(),
        instance_generation: HashMap::default(),
        type_container_depth: 0,
        expanding: HashSet::default(),
        cells: 0,
        recursed: HashSet::default(),
        shape_by_name: vec![HashMap::default(); n],
        call_ifaces: vec![HashMap::default(); n],
        exports: vec![HashMap::default(); n],
        imported_type_origins: vec![HashMap::default(); n],
        taken: HashSet::default(),
        shape_intern: HashMap::default(),
        held_past: carry.widened.clone(),
        held_past_by_layout,
        refined_past: carry.refined.clone(),
        refined_found: HashMap::default(),
        refused_past: carry.refused.clone(),
        refused_found: HashSet::default(),
        absent_past: carry.absent.clone(),
        absent_found: HashSet::default(),
        read_absent: HashSet::default(),
        held_found: Widened::default(),
        string_prop_fields: Vec::new(),
        lambda_n: 0,
        initializing: Vec::new(),
        member_decl: None,
        hoisted_typed: HashSet::default(),
        a: Analysis::default(),
        pg: None,
        pg_catalog: pgbind::PgCatalog::default(),
        errors: Vec::new(),
        cur_fn: None,
        cur_class: None,
        rebound,
        erased_classes: carry.erased_classes.clone(),
        open_sites: HashMap::default(),
        defaulted_args: Vec::new(),
        caller_scope: None,
        rebinds: HashMap::default(),
        defining_class: None,
        cur_shape: None,
        changed: false,
        blind: false,
        sign_read: HashSet::default(),
        blind_reads: HashSet::default(),
        assumed_blind: HashMap::default(),
        force_f64: false,
        unchecked_index: opts.unchecked_index,
        in_async: false,
        ret_hinted: false,
        return_collect: None,
        yield_ty: None,
        yield_probe: None,
        local_generics: HashMap::default(),
        local_plain: HashMap::default(),
        forced_params: None,
        any_callback_nodes: HashSet::default(),
        reason_probe: false,
        local_generic_instances: HashMap::default(),
        local_generic_owner: HashMap::default(),
        proto_plan: proto::Plan::default(),
        local_instance_fns: Vec::new(),
        local_instance_arrows: Vec::new(),
        receiver_instances: HashMap::default(),
        unify_nested: 0,
        recording: false,
        scope: 0,
        this_sym: Vec::new(),
        loop_facts: Vec::new(),
        len_facts: Default::default(),
        elem_cb: HashSet::default(),
        fed: HashMap::default(),
        fed_of: HashMap::default(),
        entry_widened: HashSet::default(),
        scope0_instance: HashMap::default(),
        method_ast_by_node: HashMap::default(),
        any_layout_snapshots_num: None,
        pending: Vec::new(),
        pending_index: HashMap::default(),
        unsettled: HashSet::default(),
        probing: false,
        probing_fill: false,
        probing_fill_miss: false,
        platform_lower_depth: 0,
        lowered_types: HashMap::default(),
        lower_cycle_hits: 0,
        lower_fallback_hits: 0,
        lower_tp_hits: 0,
        described_index: std::cell::RefCell::new(None),
        bound_to: None,
        container: HashMap::default(),
        empty_files: Vec::new(),
        empty_unsettled: false,
        fill_indices: vec![None; n],
        plain_fns: HashMap::default(),
        deferring_at: None,
        deferred_errs: HashMap::default(),
        assuming: std::cell::RefCell::new(HashSet::default()),
        widened: std::cell::RefCell::new(HashSet::default()),
        deleted_members: HashSet::default(),
        removable: Vec::new(),
        viewed: std::cell::RefCell::new(HashSet::default()),
        order_reads: std::cell::RefCell::new(HashSet::default()),
        cloned: std::cell::RefCell::new(Vec::new()),
        asserted_views: std::cell::RefCell::new(Vec::new()),
        order_edges: Vec::new(),
        assign_merged: Vec::new(),
        deleted: HashMap::default(),
        const_ctx: false,
        tuple_context: None,
        call_wanted: None,
        exhaustive: HashSet::default(),
        boxed: std::cell::RefCell::new(std::collections::BTreeSet::new()),
        scratch_boxed: std::cell::RefCell::new(std::collections::BTreeSet::new()),
        json_kinds: None,
    };
    for (module, _) in crate::api::libs::NODE_OVERLAYS {
        let key = crate::api::libs::overlay_key(module);
        if let Some(Dep::File(f)) = graph.units.iter().find_map(|u| u.dep(&key)) {
            inf.a.overlays.insert(module, f);
            inf.a.overlay_names.insert(module, decl::exported_names(&graph.unit(f).program.body));
        }
    }
    inf.a.described = described.to_vec();
    inf.a.string_objects = graph.makes_string_objects();
    inf.a.global_aliases = global_aliases(graph);
    inf.a.fn_scope = vec![HashMap::default(); n];
    inf.a.class_scope = vec![HashMap::default(); n];
    inf.a.generic_class_decls = vec![HashMap::default(); n];
    inf.a.enum_scope = vec![HashMap::default(); n];
    // A `FormData`'s entries before anything else, so every reading numbers
    // that union alike and a type holding a `FormData` means the same in the
    // next one: `numbered_by_reading` leaves it out for this reason.
    inf.formdata_ty();

    inf.builtin_error();
    inf.builtin_aggregate_error();
    inf.builtin_cancellation_error();
    inf.builtin_error_subclasses();
    // A wasm module's exports are signatures the binary already carries, so
    // they go in before any file is read: an import of one then resolves the
    // way an import of a source file's function does, and the call is direct.
    inf.a.wasm = graph.wasm.clone();
    inf.a.napi_addons = graph.addons.clone();
    inf.declare_wasm();
    // Which declaration file describes which addon, before any import is
    // bound: the guard that keeps a value from leaving a `.d.ts` reads it.
    inf.declare_napi_files();
    // What a declaration introduces is local to the file that writes it, so
    // every name in the graph is registered before any import is bound. A
    // cycle closing through `import type` is allowed and has no order that
    // puts both of its files after the other, so without this the file at the
    // head of one binds a type import against a file nothing has read yet.
    for f in graph.order.clone() {
        inf.file = f;
        let body = &graph.unit(f).program.body;
        inf.collect_enums(body);
        // Before the imports are bound, which is the pass below: it returns on
        // its first error, so an augmentation refused after it is one the
        // program is never told about.
        inf.refuse_augmentations(body);
        inf.declare_types(body);
        if !graph.unit(f).declaration {
            inf.detect_cjs_unit(body);
            inf.declare_classes(body);
            inf.declare_es5_classes(body);
        }
    }
    for f in graph.order.clone() {
        inf.file = f;
        let body = &graph.unit(f).program.body;
        if graph.unit(f).declaration {
            inf.declare_classes(body);
        }
        inf.declare_exports(body);
    }
    inf.index_augmentations();
    // Every const in the program named before any layout is built, reporting
    // nothing. Named and not typed: what a layout needs of one is the string
    // a computed key reads, and typing an annotation here would instantiate
    // every generic it names against interfaces no file has filled yet.
    //
    // A computed key is a name read off the key's own type, so `[TypeId]` is
    // the property `~effect/Effect` only where `TypeId` has been typed. The
    // passes below run a file at a time, so that holds for the file declaring
    // both and for nothing else: `Effect`'s layout was built while `Layer.ts`
    // was being read, with `Effect.ts` not yet reached, and the brand was
    // silently not a member. Every other instantiation then had eight fields
    // against that one's seven and disagreed with it, which was 1,111 of the
    // field pairs behind the largest bucket in Effect.
    //
    // A file at a time is what the passes below have to be: `collect_imports`
    // reads what `collect_exports` wrote, so the file being imported has to
    // have finished its whole list first. Splitting them by phase over the
    // graph unbinds every import in the program. What is left is to walk the
    // graph once more, ahead of them, for the one answer a layout needs.
    //
    // It reports nothing because it cannot: binding an import here finds
    // nothing exported, no pass having reached `collect_exports` yet, and that
    // is this walk's own position rather than anything the program did. The
    // imports are bound all the same, because an annotation naming an
    // imported type cannot resolve without them; leaving the call out settles
    // 396 fewer of Effect's bodies. `quiet` and not truncating what it wrote,
    // because `err` tests it before the deferred path and truncating the error
    // list leaves a declaration file's held errors behind.
    {
        let quiet = std::mem::replace(&mut inf.quiet, true);
        let taken = inf.taken.clone();
        for f in graph.order.clone() {
            inf.file = f;
            inf.collect_imports(&graph.unit(f).program.body);
        }
        for f in graph.order.clone() {
            inf.file = f;
            inf.declare_consts(&graph.unit(f).program.body, ConstStage::Names);
        }
        inf.quiet = quiet;
        inf.taken = taken;
    }
    // Bound for the whole graph before anything is resolved, and quietly.
    //
    // An alias keeps its body unresolved and is read under the scope of the
    // file that wrote it, which for a cycle is not the file being walked and
    // may be one no import has been bound for yet. `type Handler = (c:
    // Context) => string` in the middle of one read as `unknown type
    // `Context`` for exactly that reason. A value has nothing to find here,
    // `collect_fns` not having run, so what fails is bound and reported by the
    // pass below instead.
    let quiet = inf.errors.len();
    for f in graph.order.clone() {
        inf.file = f;
        inf.collect_imports(&graph.unit(f).program.body);
    }
    inf.errors.truncate(quiet);
    inf.deferred_errs.clear();
    // The same again for what a signature needs, and only where there is a
    // cycle to need it.
    //
    // Dependency-first order puts a file after the ones it reads declarations
    // from, and a cycle has no such order: one of its files is walked before
    // the file it imports a function from has had `collect_fns` run, and the
    // import reads as `is not exported by`. `lib/global/temporal/` is three files
    // that name each other, `PlainDate.toZonedDateTime` against
    // `ZonedDateTime.toPlainDate`, and this is what that cost. One pass
    // collects everything and the pass below binds against it; the errors it
    // can raise are the ones that pass raises again, so they are dropped.
    let phase = std::env::var_os("FERRITS_PHASES").is_some();
    let mut tp = std::time::Instant::now();
    let mut mark_phase = |name: &str| {
        if phase {
            let ms = tp.elapsed().as_millis();
            if ms >= 100 {
                eprintln!("      typed.{name}: {ms} ms");
            }
            tp = std::time::Instant::now();
        }
    };
    if graph.cycle {
        let quiet = inf.errors.len();
        let taken = inf.taken.clone();
        for f in graph.order.clone() {
            inf.file = f;
            let body = &graph.unit(f).program.body;
            inf.collect_imports(body);
            inf.declare_consts(body, ConstStage::Names);
            inf.define_types(body);
            inf.declare_consts(body, ConstStage::Types);
            inf.define_classes(body);
            inf.collect_fns(body);
            inf.collect_exports(body);
        }
        inf.errors.truncate(quiet);
        inf.deferred_errs.clear();
        // Everything the pass below writes to a key it writes again. Two
        // things here do not, and both make the second pass disagree with the
        // first about a name rather than repeat it: a global name is handed
        // out by `unique`, which would answer `dateFrom$2` the second time and
        // define the function under a symbol its callers never reach, and an
        // overload signature is pushed onto a list, which would hold each of
        // them twice.
        inf.taken = taken;
        inf.taken.extend(inf.a.class_origin.keys().cloned());
        for id in std::mem::take(&mut inf.incomplete_instantiations) {
            inf.refresh_instantiations.insert(id);
        }
        // Except a generic class's instances': an instance is made once and
        // kept between the passes, so nothing registers its overloads again.
        let instances = &inf.a.class_origin;
        inf.a.overloads.retain(|key, _| key.rsplit_once('.').is_some_and(|(class, _)| instances.contains_key(class)));
        inf.generic_overloads.retain(|key, _| key.rsplit_once('.').is_some_and(|(class, _)| instances.contains_key(class)));
        // A generic class instance instantiated during cycle Pass 1 whose
        // heritage is a runtime constructor expression (e.g. `extends Base<A,E,R>`
        // before `prototype_classes` and Pass-2 `define_types` finalize `Base`
        // and its return interface) must re-resolve its base after Pass 2.
        let pass1_deferred: Vec<String> = inf
            .class_instances
            .values()
            .filter(|key| {
                inf.class_sources
                    .get(*key)
                    .is_some_and(|(_, _, class)| class.heritage.is_some())
                    && inf.a.classes.get(*key).is_none_or(|c| c.native.is_none())
                    && (inf.a.classes.get(*key).is_none_or(|c| c.base.is_none())
                        || inf
                            .a
                            .classes
                            .get(*key)
                            .and_then(|c| c.base.as_ref())
                            .is_some_and(|b| inf.shape_classes.values().any(|sc| sc == b)))
            })
            .cloned()
            .collect();
        for key in pass1_deferred {
            inf.flattened.remove(&key);
            if !inf.pending_bases.contains(&key) {
                inf.pending_bases.push(key);
            }
        }
        inf.lowered_types.clear();
        inf.erased_instantiations.clear();
        inf.plain_alias_cache.clear();
        inf.erased_plain_alias_cache.clear();
        if let Some(c) = &mut inf.checked {
            c.reset_round();
        }
        mark_phase("cycle_pass1");
    }
    // Dependency-first, so that by the time a file's imports are bound the
    // file they name has had its declarations collected. File at a time and
    // not phase at a time: `collect_imports` reads what `collect_exports`
    // wrote, so a file's whole list has to have run before the file that
    // imports it starts. Splitting the phases over the graph unbinds every
    // import in the program, which is 121 of the gate's checks.
    // Functions a program makes classes of by setting their prototype, before
    // any class is defined, so a class extending one finds it.
    let sources: Vec<FileId> = graph.order.iter().copied().filter(|f| !graph.unit(*f).declaration).collect();
    inf.prototype_classes(&sources);
    mark_phase("prototype_classes");
    for f in graph.order.clone() {
        inf.file = f;
        let body = &graph.unit(f).program.body;
        inf.collect_imports(body);
        // Before any signature is resolved, and after the classes are named so
        // that a `new X()` initialiser has an `X` to find. A parameter's
        // default is an expression that `define_classes` and `collect_fns`
        // both resolve, and an unknown symbol answers `number` there.
        inf.check_redeclared(body);
        inf.declare_consts(body, ConstStage::Names);
        inf.define_types(body);
        inf.declare_consts(body, ConstStage::Types);
        inf.define_classes(body);
        inf.define_es5_classes(body);
        inf.collect_fns(body);
        inf.collect_exports(body);
        // An addon's exports, whose signatures were collected with every other
        // declaration: what this adds is that the body is a wrapper rather
        // than a function nothing defines, and that a signature this boundary
        // cannot carry is a sentence at the import rather than a symbol the
        // assembler cannot find.
        inf.declare_napi(f);
        inf.declare_native(f);
    }
    inf.fill_deferred_joins(true);
    mark_phase("pass2_decls");
    // A `.d.ts` has no bodies to check and nothing to run. Its types are
    // collected above; its values are an error at whichever import reaches
    // for one, which `bind_import` reports against the import rather than
    // here, where there is nothing to point at.
    // A file reached only for its types has nothing a program can call, so its
    // bodies are not typed: Hono's `index.ts` re-exports three types from its
    // client, and typing the client's bodies was 32 refusals in code node
    // never loads.
    let evaluated = graph.evaluated();
    inf.code = graph
        .order
        .iter()
        .copied()
        .filter(|f| !graph.unit(*f).declaration && evaluated.contains(f))
        .collect();
    for f in inf.code.clone() {
        inf.file = f;
        if inf.has_empty() {
            inf.empty_files.push(f);
        }
    }
    // Every member a program adds to a builtin surface, over the whole graph
    // rather than per file: an extension is in effect wherever the file
    // carrying it is reachable, so the file that declares one is rarely the
    // file that calls it.
    inf.collect_extensions();
    // And what a program adds to another module's types, after every file's
    // own are defined: the shape being merged into has to exist and hold its
    // own fields before anything is added to it.
    inf.apply_augmentations();
    inf.plain_alias_cache.clear();
    inf.erased_plain_alias_cache.clear();
    inf.a.file_names = graph.units.iter().map(|u| u.display()).collect();
    inf.a.exports = inf
        .exports
        .iter()
        .map(|m| {
            m.iter()
                .map(|(k, e)| {
                    (
                        k.clone(),
                        ExportVal {
                            func: e.func.clone(),
                            class: e.class.clone(),
                            var: e.var,
                            generic_class: e.generic_class.as_ref().map(|g| (g.file, g.decl.node_id())),
                        },
                    )
                })
                .collect()
        })
        .collect();
    inf.initializers_ready = true;
    // Populate `Error`'s discovered dynamic properties before any factory
    // return inference defines and flattens local `Error` subclasses, so
    // base and derived classes always share the exact same `Error` prefix.
    inf.error_properties();
    // A heritage expression can call a factory whose return is inferred.
    // Resolve those returns before fixing the layouts that inherit them.
    if !inf.pending_bases.is_empty() {
        for _ in 0..2 {
            for f in inf.code.clone() {
                inf.file = f;
                inf.infer_returns(&graph.unit(f).program.body);
            }
        }
        inf.resolve_base_expressions();
    }
    inf.prototype_objects();
    mark_phase("prototype_objects");
    inf.apply_prototype_mixins();
    mark_phase("apply_prototype_mixins");
    for (cname, mname, file, span) in std::mem::take(&mut inf.pending_iface_methods) {
        let supplied = inf.a.classes.get(&cname).is_some_and(|info| {
            info.methods.contains_key(&mname)
                || info.getters.contains_key(&mname)
                || info.setters.contains_key(&mname)
        });
        if !supplied {
            inf.file = file;
            inf.err(
                span,
                format!(
                    "`{cname}.{mname}` is declared on the interface beside \
                     the class and the class has no body for it. A method \
                     merged in this way has nowhere else to come from"
                ),
            );
        }
    }
    inf.bound_method_instances();
    inf.resolve_hierarchy();
    inf.hierarchy_resolved = true;
    inf.lowered_types.clear();
    crate::own::table::set_native_classes(
        inf.a.classes.keys()
            .filter_map(|c| Infer::native_of(&inf.a, c).map(|t| (c.clone(), t)))
            .collect(),
    );
    inf.refuse_native_overrides();
    inf.resolve_deferred_sigs();
    // A parameter with no annotation is settled from the calls that reach it,
    // before anything reads a parameter type: the layouts, the representation
    // fixpoint and the escape analysis all consume these, and a type arriving
    // after a layout is computed would be a wrong answer rather than a coarse
    // one. Returns settle inside the same walk, the two being mutually
    // recursive.
    // Member inference also runs when every function parameter is annotated.
    inf.each_file(|inf, _| inf.collect_expandos());
    for key in inf.a.class_order.clone() {
        inf.settle_static_receivers(&key);
    }
    inf.infer_members();
    mark_phase("infer_members_1");
    let _ = inf.infer_params();
    mark_phase("infer_params");
    // Re-run once so JS class fields assigned from parameters that
    // `infer_params` just settled can pick up their types.
    inf.infer_members();
    mark_phase("infer_members_2");
    // Once more, a constructor's unannotated parameters having settled.
    for key in inf.a.class_order.clone() {
        inf.settle_static_receivers(&key);
    }
    // A getter whose body settled nothing still has none. Reported here rather
    // than where the class was declared, which is before any body is typed.
    for (class, field, is_static, file, span) in std::mem::take(&mut inf.pending_fields) {
        if !inf.evaluated.contains(&file) {
            continue;
        }
        inf.file = file;
        if !inf.a.field_settled(&class, &field, is_static) {
            inf.err(
                span,
                "a field needs a type annotation, or an initialiser simple enough to \
                 read one from",
            );
        }
    }
    for (class, prop, file, span) in std::mem::take(&mut inf.pending_getters) {
        if !inf.evaluated.contains(&file) {
            continue;
        }
        inf.file = file;
        let said = inf
            .a
            .classes
            .get(&class)
            .and_then(|c| c.getters.get(&prop))
            .is_some_and(|g| !matches!(g.ret, Ty::Error));
        if !said {
            inf.err(span, "a getter needs a return type, or a body to read one from");
        }
    }
    // Twice, because one unannotated function may call another: the first
    // round leaves a caller reading the callee's `void` and the second sees
    // what the callee settled on. Two is not a fixpoint and it is not meant to
    // be; a chain deeper than that says what it returns.
    for _ in 0..2 {
        for f in inf.code.clone() {
            inf.file = f;
            let body = &graph.unit(f).program.body;
            inf.infer_returns(body);
        }
    }
    mark_phase("infer_returns");
    inf.infer_factory_site_returns();
    mark_phase("infer_factory_site_returns");
    inf.settle_own_slots();
    mark_phase("settle_own_slots");
    // `FERRITS_NO_CHECKPOINT` reads on past the declarations with errors in
    // them, for measuring how far a package is from compiling: what the
    // bodies would say once the declarations are clean. Like
    // `FERRITS_MAX_ERRORS`, it is for that and for nothing a program should
    // depend on; a body typed over a broken declaration reports about the
    // recovery type as often as about the program.
    if !inf.errors.is_empty() && !keep_going && std::env::var("FERRITS_NO_CHECKPOINT").is_err() {
        let carry = Carry { described: inf.boxed_types(), rebound: inf.rebinds_found(), widened: inf.widenings_found(), refined: inf.refinements_found(), refused: inf.refusals_found(), absent: inf.absent_found.clone(), erased_classes: inf.erased_classes_found() };
        return Err(Box::new((inf.errors, carry, inf.checked.take())));
    }

    // Every statement the program writes out, prepared by sqlite against the
    // schema the program's own source carries. Before the typecheck rather
    // than inside it: `prepare`'s result *is* its row, so the schema has to be
    // whole before the first statement is typed. After the checkpoint above,
    // so that a program whose imports do not bind is told that first.
    inf.a.sql_bigints = inf.reads_bigints();
    inf.check_sql();
    // The same for postgres, which is the syntax half only: what is linked
    // there is postgres's own parser rather than postgres, and a parser
    // resolves no name. `src/infer/pgsql.rs` says why a name is never an
    // error there.
    inf.check_pg();

    // What crosses each worker file's port, read off the annotation on the
    // `message` listener at each end. Before any body is typed, because the
    // two ends constrain each other: the parent's `postMessage` is checked
    // against what the worker's own listener declared, and that is a file the
    // parent never reads.
    inf.ports_pass();
    inf.a.worklet_modules = graph.worklet_modules();
    if graph.workers_by_value {
        inf.a.worker_files = graph.worker_table();
    }

    // Pass 0: prove which array accesses are in range. This is purely
    // syntactic, and it has to run first because whether `a[i]` has type `T`
    // or `T | undefined` depends on it.
    inf.a.unchecked_index = opts.unchecked_index;
    inf.a.target = opts.target;
    inf.each_file(|inf, p| inf.bce_pass(p));

    inf.settle_expandos();
    // Pass A: type every expression, bind variable types, report type errors.
    // Discard speculative `any_writes`/`any_reads`/`cast_reads` recorded during
    // `infer_params` / `infer_members` probing before containers and parameters
    // settled, so Pass A records only the settled dispatch paths.
    inf.a.any_writes.clear();
    inf.a.any_reads.clear();
    inf.a.cast_reads.clear();
    inf.a.any_calls.clear();
    inf.a.described_calls.clear();
    inf.boxed.borrow_mut().clear();
    inf.scratch_boxed.borrow_mut().clear();
    // Preserve `Error` boxing registered by `builtin_error` when `fetch` is present.
    if inf.a.classes.contains_key(decl::ERRNO_ERROR)
        && graph.units.iter().any(|u| u.source.contains("fetch"))
    {
        inf.boxed.borrow_mut().insert(Ty::Class("Error".into()));
    }
    inf.held_found.clear();
    inf.absent_found.clear();
    inf.refined_found.clear();
    inf.refused_found.clear();
    inf.rebinds.clear();
    inf.lowered_types.clear();
    inf.described_index.borrow_mut().take();
    inf.sync_abstract_generic_polymorphic();
    inf.each_file(|inf, p| inf.typecheck(p));
    mark_phase("typecheck");
    inf.tc_proto_accessors();
    inf.tc_factory_sites();
    mark_phase("tc_factory_sites");
    // After the bodies, since an alias may name a value's type, `typeof`
    // a `const` that only the pass above has typed.
    inf.each_file(|inf, p| inf.check_aliases(&p.body));
    // A generic function's body is typed once per set of type arguments a call
    // site asked for, and typing one may ask for another, so this runs until
    // the queue is empty rather than as part of the walk. A class's members
    // are the same, and each queue may fill the other: a method may call a
    // generic function and a generic function may build a class.
    for _ in 0..64 {
        inf.drain_class_instances();
        inf.drain_instances();
        inf.drain_methods();
        // An extension body may reach another extension, and typing it is
        // what queues the second, so this drains in the same loop.
        inf.drain_extensions();
        if inf.pending_classes.is_empty()
            && inf.pending_ext.is_empty()
            && inf.pending_instances.is_empty()
            && inf.pending_methods.is_empty()
        {
            break;
        }
    }
    mark_phase("drain");
    inf.settle_any_receivers();
    Ok(inf)
}

/// The types `typed` settled, and every error it reported on the way.
///
/// Twice where the first reading boxed anything, as `analyze` does: what an
/// `unknown` may hold is only known once the program has been read, and a
/// single reading reports every value handed to one as a refusal the
/// compiler does not make.
pub fn probe<'a>(graph: &'a Graph<'a>, opts: Options) -> (Analysis, Vec<Error>) {
    crate::own::table::set_native_classes(HashMap::default());
    let mut first = typed(graph, opts, &Carry::default(), true, None);
    let carry = match &first {
        Ok(inf) => Carry { described: inf.boxed_types(), rebound: HashMap::default(), widened: inf.widenings_found(), refined: inf.refinements_found(), refused: inf.refusals_found(), absent: inf.absent_found.clone(), erased_classes: inf.erased_classes_found() },
        Err(failed) => Carry { described: failed.1.described.clone(), rebound: HashMap::default(), widened: failed.1.widened.clone(), refined: failed.1.refined.clone(), refused: failed.1.refused.clone(), absent: failed.1.absent.clone(), erased_classes: failed.1.erased_classes.clone() },
    };
    let settled = if carry.described.is_empty() && carry.widened.is_empty() && carry.refined.is_empty() && carry.absent.is_empty() && carry.erased_classes.is_empty() {
        first
    } else {
        let chk = match &mut first {
            Ok(inf) => reuse_checked(inf.checked.take()),
            Err(failed) => reuse_checked(failed.2.take()),
        };
        typed(graph, opts, &carry, true, chk)
    };
    match settled {
        Ok(inf) => (inf.a, inf.errors),
        Err(failed) => (Analysis::default(), failed.0),
    }
}

fn finish_analyze<'a>(mut inf: Infer<'a>, strict_f64: bool) -> Result<Analysis, Vec<Error>> {
    // Structural fields have a uniform floating representation. Establish it
    // before inferring their readers; changing it only in finish_layouts leaves
    // interface reads annotated as integers and truncates fractional values.
    for shape in &mut inf.a.shapes {
        for field in &mut shape.fields {
            field.repr = Repr::F64;
        }
    }

    let phase = std::env::var_os("FERRITS_PHASES").is_some();
    let mut t_step = std::time::Instant::now();
    // Pass B: representation fixpoint. Demotion only, so this converges.
    inf.prepare_repr_pass();
    if strict_f64 {
        inf.force_f64 = true;
        inf.demote_everything();
    } else {
        // Every implementation of a virtual slot is reached through one
        // function pointer, so they must agree on how a `number` is
        // passed and returned. Invariant across the demotion fixpoint, so run
        // once up front.
        inf.widen_viewed_methods();
        for _ in 0..64 {
            inf.changed = false;
            inf.begin_repr_round();
            inf.each_file(|inf, p| inf.repr_pass(p));
            inf.unify_virtual_reprs();
            inf.unify_body_reprs();
            inf.unify_class_field_reprs();
            // Every instantiation past the first is a body the walk above
            // never reaches, the declaration having no name in scope. Each is
            // walked under the scope it was typed in, so two of them may hold
            // a number differently: which one they are is what decides it.
            inf.rp_fn_instances();
            inf.rp_local_instances();
            inf.rp_ext_instances();
            inf.rp_class_instances();
            inf.rp_method_instances();
            inf.verify_blind_bindings();
            if !inf.changed {
                break;
            }
        }
    }
    // Final pass records the settled representation of every expression.
    inf.recording = true;
    inf.begin_repr_round();
    inf.each_file(|inf, p| inf.repr_pass(p));
    inf.rp_fn_instances();
    inf.rp_local_instances();
    inf.rp_ext_instances();
    inf.rp_class_instances();
    inf.rp_method_instances();
    if phase {
        eprintln!("    finish_analyze: repr_pass {} ms", t_step.elapsed().as_millis());
        t_step = std::time::Instant::now();
    }

    // Literal string types have done their work: every check that needed to
    // know `"pending"` is not a `Status` has run. From here down they are a
    // `string` in every machine sense, so they are erased rather than threaded
    // through eighty-odd places that ask whether a type is `Ty::Str`. Missing
    // one of those is a wrong answer, not a compile error, which is why this
    // is a single pass and not a wider match.
    if inf.reads_described() {
        inf.a.described = inf.boxed_types();
    }
    let discriminant_tag = |ty: &Ty| {
        decl::tag_literal(ty).or_else(|| match ty.inner() {
            Ty::BoolLit(b) => Some(if *b { "bool:true" } else { "bool:false" }.into()),
            _ => None,
        })
    };
    for (i, sh) in inf.a.shapes.iter().enumerate() {
        for f in &sh.fields {
            if let Some(lit) = discriminant_tag(&f.ty) {
                inf.a.shape_tags.insert((i as u32, f.name.clone()), lit);
            }
        }
    }
    let class_names: Vec<String> = inf.a.classes.keys().cloned().collect();
    for c in class_names {
        let mut tags: Vec<(String, String)> = Vec::new();
        if let Some(ci) = inf.a.classes.get(&c) {
            for f in &ci.fields {
                if let Some(lit) = discriminant_tag(f.ty.inner()) {
                    tags.push((f.name.clone(), lit));
                }
            }
            for (gname, g) in &ci.getters {
                if let Some(lit) = discriminant_tag(g.ret.inner()) {
                    tags.push((gname.clone(), lit));
                }
            }
            for f in &ci.proto {
                if !tags.iter().any(|(n, _)| n == &f.name)
                    && let Some(lit) = discriminant_tag(f.ty.inner())
                {
                    tags.push((f.name.clone(), lit));
                }
            }
        }
        for (name, lit) in tags {
            inf.a.class_tags.insert((c.clone(), name), lit);
        }
    }
    inf.detect_single_shot_iterables();
    inf.collect_global_const_slots();
    erase_literal_types(&mut inf.a);

    // Tuples borrow the structural-layout machinery, so every tuple type that
    // survived type checking needs a layout allocated before codegen. It keys
    // its layouts on the type list, so it runs after the erasure or a lookup
    // made with an erased type misses the layout interned with a literal one.
    inf.intern_all_tuples();

    // The layout numbers for the classes a discriminated union holds, once
    // nothing else adds a shape: the numbers are taken past the last shape, so
    // one handed out earlier would collide with a shape interned after it.
    inf.a.number_union_classes();

    inf.a.layout_twins = inf.type_relation().layout_twins();
    if phase {
        eprintln!(
            "    finish_analyze: layout_twins {} ms (shapes={})",
            t_step.elapsed().as_millis(),
            inf.a.shapes.len()
        );
        t_step = std::time::Instant::now();
    }
    let raw_widened: Vec<(u32, u32)> = inf.widened.borrow().iter().copied().collect();
    inf.a.widened = inf.widened_closed();
    inf.a.widened_targets.clear();
    for ws in inf.a.widened.values() {
        inf.a.widened_targets.extend(ws.iter().copied());
    }
    inf.admit_deletions();
    inf.view_class_members();
    let mut viewed = inf.viewed_closed(&raw_widened);
    if !inf.assign_merged.is_empty() {
        loop {
            let mut added = false;
            for &(ti, merged, was_iface) in &inf.assign_merged {
                let target_is_view =
                    was_iface || viewed.contains(&ti) || inf.a.shapes[ti as usize].iface;
                if target_is_view && !viewed.contains(&merged) {
                    inf.viewed.borrow_mut().insert(merged);
                    added = true;
                }
            }
            if !added {
                break;
            }
            viewed = inf.viewed_closed(&raw_widened);
        }
        let active_merges: Vec<(u32, u32)> = inf
            .assign_merged
            .iter()
            .filter_map(|&(ti, merged, was_iface)| {
                (was_iface || viewed.contains(&ti) || inf.a.shapes[ti as usize].iface)
                    .then_some((ti, merged))
            })
            .collect();
        if !active_merges.is_empty() {
            // Propagate view sources and classes across Object.assign merge
            // edges (transitively for chained assigns) and mark classes behind
            // viewed targets as open so overflow properties stored by
            // `assign_onto_view` have a `class_rest_slot` and satisfy the
            // merged view.
            let mut view_sources = inf.a.view_sources.write().unwrap();
            let mut view_classes = inf.a.view_classes.write().unwrap();
            let mut opened_classes: HashSet<(String, u32, u32)> = HashSet::default();
            loop {
                let before_s = view_sources.len();
                let before_c = view_classes.len();
                let mut rev_sources: HashMap<u32, Vec<u32>> = HashMap::default();
                for &(from, to) in view_sources.iter() {
                    rev_sources.entry(to).or_default().push(from);
                }
                for &(from, to) in &raw_widened {
                    rev_sources.entry(to).or_default().push(from);
                }
                let mut add_sources: Vec<(u32, u32)> = Vec::new();
                let mut add_classes: Vec<(String, u32)> = Vec::new();
                for &(ti, merged) in &active_merges {
                    let mut ancestors: HashSet<u32> = HashSet::default();
                    let mut stack = vec![ti];
                    ancestors.insert(ti);
                    while let Some(cur) = stack.pop() {
                        if let Some(prevs) = rev_sources.get(&cur) {
                            for &p in prevs {
                                if ancestors.insert(p) {
                                    stack.push(p);
                                }
                            }
                        }
                    }
                    for &(from, to) in view_sources.iter() {
                        if to == ti {
                            add_sources.push((from, merged));
                        }
                    }
                    for (cls, to) in view_classes.iter() {
                        if ancestors.contains(to) {
                            add_classes.push((cls.clone(), merged));
                            opened_classes.insert((cls.clone(), ti, merged));
                        }
                    }
                }
                view_sources.extend(add_sources);
                view_classes.extend(add_classes);
                if view_sources.len() == before_s && view_classes.len() == before_c {
                    break;
                }
            }
            drop(view_sources);
            drop(view_classes);
            for (cls, ti, merged) in opened_classes {
                let needs_open = inf.a.classes.get(&cls).is_some_and(|ci| {
                    inf.a.shapes[merged as usize].fields.iter().any(|f| {
                        inf.a.shapes[ti as usize].field(&f.name).is_none()
                            && !ci.fields.iter().any(|cf| cf.name == f.name)
                    })
                });
                if needs_open && let Some(ci) = inf.a.classes.get_mut(&cls) {
                    ci.open = true;
                }
            }
        }
    }
    if phase {
        eprintln!(
            "    finish_analyze: viewed_closed {} ms (viewed={})",
            t_step.elapsed().as_millis(),
            viewed.len()
        );
        t_step = std::time::Instant::now();
    }
    // A member of a discriminated union is told apart by the layout number in
    // its header, which a witness has not got. Demote any discriminated union
    // containing a viewed shape to a tagged `Ty::Sum` carrying `Ty::Iface` for
    // its viewed members; if the union (or a `Sum` holding it) exceeds the
    // seven tagged slots `Ty::Sum` can carry, keep the hard error by name.
    let mut demoted_members: HashMap<u32, Vec<Ty>> = HashMap::default();
    let mut union_errors: Vec<(u32, u32)> = Vec::new();
    let mut demotion_described: Vec<Ty> = Vec::new();
    for (v, u) in inf.a.unions.iter().enumerate() {
        let Some(viewed_shape) = u.members.iter().find_map(|(_, m)| match m {
            crate::mir::FieldOwner::Shape(i) if viewed.contains(i) => Some(*i),
            _ => None,
        }) else {
            continue;
        };
        let mut members: Vec<Ty> = u
            .members
            .iter()
            .map(|(_, m)| match m {
                crate::mir::FieldOwner::Shape(i) if viewed.contains(i) => Ty::Iface(*i),
                other => inf.a.member_ty(other),
            })
            .collect();
        members.sort();
        members.dedup();
        if !fits_in_sum(&members) {
            let (collapsed, newly_desc, fits) = collapse_demoted_sum(&members, |_| None, |_| {});
            if fits {
                demotion_described.extend(newly_desc);
                demoted_members.insert(v as u32, collapsed);
            } else {
                union_errors.push((v as u32, viewed_shape));
            }
            continue;
        }
        demoted_members.insert(v as u32, members);
    }
    for (v, viewed_shape) in union_errors {
        let name = inf.a.show(&Ty::Shape(viewed_shape)).to_string();
        let tag = inf.a.unions[v as usize].tag.clone();
        inf.err(
            Span::default(),
            format!(
                "`{name}` is read through a view, a value of another layout having been \
                 written into it, and it is also a member of a union tagged by `{tag}`; \
                 a view carries no tag, so one type cannot be both yet"
            ),
        );
    }
    if !demoted_members.is_empty() {
        let mut overflow_culprits: Vec<(u32, u32)> = Vec::new();
        for s in &inf.a.sums {
            if !s.members.iter().any(|m| matches!(m, Ty::Union(v) if demoted_members.contains_key(v))) {
                continue;
            }
            if !fits_in_sum(&s.members) {
                continue;
            }
            let mut culprit: Option<u32> = None;
            let (_, newly_desc, fits) = collapse_demoted_sum(
                &s.members,
                |v| {
                    if let Some(dm) = demoted_members.get(&v) {
                        culprit.get_or_insert(v);
                        Some(dm.clone())
                    } else {
                        None
                    }
                },
                |m| {
                    if let Ty::Shape(i) = m
                        && viewed.contains(i)
                    {
                        *m = Ty::Iface(*i);
                    }
                },
            );
            if !fits
                && let Some(v) = culprit
            {
                let u = &inf.a.unions[v as usize];
                let viewed_shape = u
                    .members
                    .iter()
                    .find_map(|(_, m)| match m {
                        crate::mir::FieldOwner::Shape(i) if viewed.contains(i) => Some(*i),
                        _ => None,
                    })
                    .unwrap_or(0);
                overflow_culprits.push((v, viewed_shape));
            } else if fits {
                demotion_described.extend(newly_desc);
            }
        }
        for (v, viewed_shape) in overflow_culprits {
            let name = inf.a.show(&Ty::Shape(viewed_shape)).to_string();
            let tag = inf.a.unions[v as usize].tag.clone();
            inf.err(
                Span::default(),
                format!(
                    "`{name}` is read through a view, a value of another layout having been \
                     written into it, and it is also a member of a union tagged by `{tag}`; \
                     a view carries no tag, so one type cannot be both yet"
                ),
            );
        }
    }
    for s in &inf.a.sums {
        if !fits_in_sum(&s.members) {
            let (_, newly_desc, fits) = collapse_demoted_sum(
                &s.members,
                |v| demoted_members.get(&v).cloned(),
                |m| {
                    if let Ty::Shape(i) = m
                        && viewed.contains(i)
                    {
                        *m = Ty::Iface(*i);
                    }
                },
            );
            if fits {
                demotion_described.extend(newly_desc);
            }
        }
    }
    type ViewMaps = (HashMap<u32, Vec<u32>>, HashMap<u32, Vec<String>>);
    let mut view_maps: Option<ViewMaps> = None;
    if !demotion_described.is_empty() {
        let (sources_by_to, classes_by_to) = view_maps.get_or_insert_with(|| {
            index_view_maps(
                &inf.a.view_sources.read().unwrap(),
                &inf.a.view_classes.read().unwrap(),
            )
        });
        for ty in demotion_described {
            push_described_collapsed(
                ty,
                &viewed,
                sources_by_to,
                classes_by_to,
                &mut inf.a.described,
            );
        }
        inf.a.described.sort();
        inf.a.described.dedup();
    }
    let mut demoted_unions: HashMap<u32, u32> = HashMap::default();
    if !demoted_members.is_empty() {
        let mut sum_by_members: HashMap<Vec<Ty>, u32> = HashMap::default();
        sum_by_members.reserve(inf.a.sums.len());
        for (idx, s) in inf.a.sums.iter().enumerate() {
            sum_by_members.entry(s.members.clone()).or_insert(idx as u32);
        }
        let mut demoted_keys: Vec<u32> = demoted_members.keys().copied().collect();
        demoted_keys.sort_unstable();
        for v in demoted_keys {
            let members = demoted_members.remove(&v).unwrap();
            let sum_id = if let Some(&pos) = sum_by_members.get(&members) {
                pos
            } else {
                let id = inf.a.sums.len() as u32;
                sum_by_members.insert(members.clone(), id);
                inf.a.sums.push(SumInfo { members });
                id
            };
            demoted_unions.insert(v, sum_id);
        }
    }
    if !demoted_unions.is_empty()
        && inf
            .a
            .described
            .iter()
            .any(|t| matches!(t, Ty::Union(v) if demoted_unions.contains_key(v)))
    {
        let (sources_by_to, classes_by_to) = view_maps.get_or_insert_with(|| {
            index_view_maps(
                &inf.a.view_sources.read().unwrap(),
                &inf.a.view_classes.read().unwrap(),
            )
        });
        let mut expanded = Vec::with_capacity(inf.a.described.len());
        for t in std::mem::take(&mut inf.a.described) {
            if let Ty::Union(v) = t
                && demoted_unions.contains_key(&v)
            {
                for (_, owner) in &inf.a.unions[v as usize].members {
                    match owner {
                        crate::mir::FieldOwner::Shape(i) => {
                            if viewed.contains(i) {
                                if let Some(froms) = sources_by_to.get(i) {
                                    for &from in froms {
                                        expanded.push(Ty::Shape(from));
                                    }
                                }
                                if let Some(classes) = classes_by_to.get(i) {
                                    for cls in classes {
                                        expanded.push(Ty::Class(cls.clone()));
                                    }
                                }
                            } else {
                                expanded.push(Ty::Shape(*i));
                            }
                        }
                        crate::mir::FieldOwner::Class(c) => expanded.push(Ty::Class(c.clone())),
                        _ => {}
                    }
                }
            } else {
                expanded.push(t);
            }
        }
        expanded.sort();
        expanded.dedup();
        inf.a.described = expanded;
    }
    // When any `Generator` or `Iterator` can be boxed into `unknown`, reserve a
    // dedicated compiled `{ done: boolean, value: unknown }` layout so dynamic
    // `next()`/`return()`/`throw()` steps allocate a 24-byte inline `TS_OBJ_PLAIN`
    // struct instead of a 296-byte `TsMap`. Allocated after `widened_closed` and
    // `viewed_closed` with a singleton `layout_twins` entry so it never gets
    // pulled into user shapes' views or widenings and always stays inline-desc.
    if inf.a.described.iter().any(|t| matches!(t.inner(), Ty::Gen(..) | Ty::Iter(_))) {
        let sid = inf.a.shapes.len() as u32;
        inf.a.shapes.push(Shape {
            name: None,
            index_value: None,
            iface: false,
            fields: vec![
                Field { optional: false, name: "done".into(), ty: Ty::Bool, repr: Repr::F64 },
                Field { optional: false, name: "value".into(), ty: Ty::Unknown, repr: Repr::F64 },
            ],
            size: 0,
            keys: vec!["value".into(), "done".into()],
            written_keys: vec![vec!["value".into(), "done".into()]],
            written_order: vec![0],
            key_orders: Vec::new(),
            declared_keys: Vec::new(),
            key_conflict: false,
            null_proto: false,
            brands: Vec::new(),
            ordered: false,
            open: false,
            ..Default::default()
        });
        inf.a.layout_twins.push(Arc::from([sid]));
        inf.a.iter_step_shape = Some(sid);
        inf.a.described.push(Ty::Shape(sid));
        inf.a.described.sort();
        inf.a.described.dedup();
    }
    inf.settle_key_logs();
    if phase {
        eprintln!(
            "    finish_analyze: settle_key_logs {} ms",
            t_step.elapsed().as_millis()
        );
        t_step = std::time::Instant::now();
    }
    // A box of a class may hold one derived from it, and the writer switches
    // on the class the value has, so each descendant is asked on its own: a
    // writable `Duplex` says nothing about a `net.Socket` under it.
    inf.a.json_described =
        inf.filter_json_writable(with_descendants(&inf.a, inf.a.described.clone()));
    if phase {
        eprintln!(
            "    finish_analyze: json_described {} ms (json_described={})",
            t_step.elapsed().as_millis(),
            inf.a.json_described.len()
        );
        t_step = std::time::Instant::now();
    }
    inf.check_wasm_imports();
    if !inf.errors.is_empty() {
        return Err(inf.errors);
    }
    inf.a.viewed = viewed;
    inf.a.apply_views_with(&demoted_unions);
    for sh in &mut inf.a.shapes {
        sh.no_accessors = !sh.fields.iter().any(|f| f.name.as_bytes().first() == Some(&0));
        sh.fields_sorted = sh.fields.len() >= 8
            && sh
                .fields
                .windows(2)
                .all(|w| layout_name_cmp(&w[0].name, &w[1].name) == std::cmp::Ordering::Less);
    }
    if phase {
        eprintln!(
            "    finish_analyze: apply_views {} ms (described={}, classes={}, class_insts={}, sums={})",
            t_step.elapsed().as_millis(),
            inf.a.described.len(),
            inf.a.classes.len(),
            inf.a.class_instances.len(),
            inf.a.sums.len(),
        );
    }
    // Every walk that names a class's methods or its constructor reads
    // `class_order`, which a class in a file nothing evaluates leaves: no
    // value of it exists to call anything on. Its layout is still a type's,
    // so `layout_order` keeps it for the structs.
    let mut unbuilt: HashSet<String> = inf.class_sources.iter()
        .filter(|(_, (file, _, _))| !inf.evaluated.contains(file))
        .map(|(key, _)| key.clone())
        .collect();
    unbuilt.extend(inf.a.class_instances.iter().filter(|i| !inf.evaluated.contains(&i.file)).map(|i| i.key.clone()));
    inf.a.layout_order = inf.a.class_order.clone();
    inf.a.class_order.retain(|c| !unbuilt.contains(c));
    // Nor is one ever in a box, so a read through `unknown` asks about the
    // classes that can be there. Also drop stale/unbuilt class constructors so
    // `instanceof` and `ts_class_is` never reference a class absent from `classes`.
    inf.a.described.retain(|t| match t {
        Ty::Class(c) => !unbuilt.contains(c) && inf.a.classes.contains_key(c),
        Ty::Fn(f) => crate::infer::class_constructed(f)
            .is_none_or(|c| !unbuilt.contains(&c) && inf.a.classes.contains_key(&c)),
        _ => true,
    });
    inf.a.unbuilt_classes = unbuilt;
    Ok(inf.a)
}

/// Zero-allocation equivalent of `crate::ty::sum_slots(members).is_some()`.
fn fits_in_sum(members: &[Ty]) -> bool {
    let mut non_null = 0usize;
    for m in members {
        if *m == Ty::Null {
            continue;
        }
        non_null += 1;
        if non_null > 7 {
            return false;
        }
        if !matches!(
            m,
            Ty::Bool | Ty::BoolLit(_) | Ty::Num | Ty::NumSet(_) | Ty::Described
        ) && !m.is_ptr()
        {
            return false;
        }
    }
    true
}

/// Flatten any demoted `Ty::Union` members inside a `Sum` and collapse boxable
/// object members into `Ty::Described` when the sum already holds `Ty::Described`
/// or would otherwise exceed the seven-slot `Sum` limit.
///
/// Returns `(flat_members, newly_described_members, fits_in_sum)`.
pub(super) fn collapse_demoted_sum(
    sum_members: &[Ty],
    mut demoted_of: impl FnMut(u32) -> Option<Vec<Ty>>,
    mut rewrite_other: impl FnMut(&mut Ty),
) -> (Vec<Ty>, Vec<Ty>, bool) {
    let has_described = sum_members.contains(&Ty::Described);
    let mut flat: Vec<Ty> = Vec::with_capacity(sum_members.len());
    let mut collapsed_described: Vec<Ty> = Vec::new();
    for m in sum_members {
        if let Ty::Union(v) = m
            && let Some(dm) = demoted_of(*v)
        {
            for d in dm {
                if has_described && matches!(d, Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_)) {
                    collapsed_described.push(d);
                    flat.push(Ty::Described);
                } else {
                    flat.push(d);
                }
            }
        } else {
            let mut r = m.clone();
            rewrite_other(&mut r);
            flat.push(r);
        }
    }
    flat.sort();
    flat.dedup();
    if fits_in_sum(&flat) {
        return (flat, collapsed_described, true);
    }
    let mut collapsed = Vec::with_capacity(flat.len());
    for m in flat {
        if matches!(m, Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_)) {
            collapsed_described.push(m);
            collapsed.push(Ty::Described);
        } else {
            collapsed.push(m);
        }
    }
    collapsed.sort();
    collapsed.dedup();
    if fits_in_sum(&collapsed) {
        return (collapsed, collapsed_described, true);
    }
    let mut fallback = Vec::with_capacity(collapsed.len());
    for m in collapsed {
        if crate::ty::boxable(&m) {
            collapsed_described.push(m);
            fallback.push(Ty::Described);
        } else {
            fallback.push(m);
        }
    }
    fallback.sort();
    fallback.dedup();
    let fits = fits_in_sum(&fallback);
    (fallback, collapsed_described, fits)
}

fn index_view_maps(
    view_sources: &std::collections::BTreeSet<(u32, u32)>,
    view_classes: &std::collections::BTreeSet<(String, u32)>,
) -> (HashMap<u32, Vec<u32>>, HashMap<u32, Vec<String>>) {
    let mut sources_by_to: HashMap<u32, Vec<u32>> = HashMap::default();
    for &(from, to) in view_sources {
        sources_by_to.entry(to).or_default().push(from);
    }
    let mut classes_by_to: HashMap<u32, Vec<String>> = HashMap::default();
    for (cls, to) in view_classes {
        classes_by_to.entry(*to).or_default().push(cls.clone());
    }
    (sources_by_to, classes_by_to)
}

fn push_described_collapsed(
    ty: Ty,
    viewed: &HashSet<u32>,
    sources_by_to: &HashMap<u32, Vec<u32>>,
    classes_by_to: &HashMap<u32, Vec<String>>,
    out: &mut Vec<Ty>,
) {
    let viewed_shape = match &ty {
        Ty::Iface(i) => Some(*i),
        Ty::Shape(i) if viewed.contains(i) => Some(*i),
        _ => None,
    };
    if let Some(i) = viewed_shape {
        out.push(Ty::Iface(i));
        out.push(Ty::Shape(i));
        if let Some(froms) = sources_by_to.get(&i) {
            for &from in froms {
                if viewed.contains(&from) {
                    out.push(Ty::Iface(from));
                } else {
                    out.push(Ty::Shape(from));
                }
            }
        }
        if let Some(classes) = classes_by_to.get(&i) {
            for cls in classes {
                out.push(Ty::Class(cls.clone()));
            }
        }
    } else {
        out.push(ty);
    }
}

/// Replace every string literal type with `string`, everywhere the analysis
/// records one. See the call site for why this exists.
type CachedArc<T> = HashMap<usize, (Arc<T>, Option<Arc<T>>)>;

#[derive(Default)]
struct EraseCache {
    tys: CachedArc<Ty>,
    fns: CachedArc<crate::ty::FnTy>,
    open_tuples: CachedArc<crate::ty::OpenTupleTy>,
}

fn erase_arc(arc: &Arc<Ty>, cache: &mut EraseCache) -> Option<Arc<Ty>> {
    let key = Arc::as_ptr(arc) as usize;
    if let Some((_, cached)) = cache.tys.get(&key) {
        return cached.as_ref().map(Arc::clone);
    }
    let next = erase_ty_cow(arc, cache).map(Arc::new);
    cache
        .tys
        .insert(key, (Arc::clone(arc), next.as_ref().map(Arc::clone)));
    next
}

fn erase_pair<F>(a: &Arc<Ty>, b: &Arc<Ty>, cache: &mut EraseCache, make: F) -> Option<Ty>
where
    F: FnOnce(Arc<Ty>, Arc<Ty>) -> Ty,
{
    let ra = erase_arc(a, cache);
    let rb = erase_arc(b, cache);
    if ra.is_some() || rb.is_some() {
        Some(make(
            ra.unwrap_or_else(|| Arc::clone(a)),
            rb.unwrap_or_else(|| Arc::clone(b)),
        ))
    } else {
        None
    }
}

fn erase_tuple(
    items: &crate::ty::TupleTy,
    cache: &mut EraseCache,
) -> Option<crate::ty::TupleTy> {
    let slice = items.as_slice();
    let mut first_change = None;
    for (idx, e) in slice.iter().enumerate() {
        if let Some(ne) = erase_ty_cow(e, cache) {
            first_change = Some((idx, ne));
            break;
        }
    }
    let (idx, first_new) = first_change?;
    let required = items.required_count();
    let mut out = crate::ty::TupleTy::default();
    let mut first_new = Some(first_new);
    for (i, e) in slice.iter().enumerate() {
        let elem = if i < idx {
            e.clone()
        } else if i == idx {
            first_new.take().expect("first changed tuple element")
        } else {
            erase_ty_cow(e, cache).unwrap_or_else(|| e.clone())
        };
        out.push(elem, i >= required);
    }
    Some(out)
}

fn erase_ty_cow(t: &Ty, cache: &mut EraseCache) -> Option<Ty> {
    match t {
        Ty::StrLit(_) | Ty::StrSet(_) => Some(Ty::Str),
        Ty::Array(e) => erase_arc(e, cache).map(Ty::Array),
        Ty::Set(e) => erase_arc(e, cache).map(Ty::Set),
        Ty::Promise(e) => erase_arc(e, cache).map(Ty::Promise),
        Ty::Iter(e) => erase_arc(e, cache).map(Ty::Iter),
        Ty::AsyncGen(e) => erase_arc(e, cache).map(Ty::AsyncGen),
        Ty::Group(e) => erase_arc(e, cache).map(Ty::Group),
        Ty::Dict(v) => erase_arc(v, cache).map(Ty::Dict),
        Ty::Opt(e, n) => erase_arc(e, cache).map(|e| Ty::Opt(e, *n)),
        Ty::Gen(e, r, n) => {
            let re = erase_arc(e, cache);
            let rr = erase_arc(r, cache);
            let rn = erase_arc(n, cache);
            if re.is_some() || rr.is_some() || rn.is_some() {
                Some(Ty::Gen(
                    re.unwrap_or_else(|| Arc::clone(e)),
                    rr.unwrap_or_else(|| Arc::clone(r)),
                    rn.unwrap_or_else(|| Arc::clone(n)),
                ))
            } else {
                None
            }
        }
        Ty::Map(k, v) => erase_pair(k, v, cache, Ty::Map),
        Ty::Indexed { object, value } => {
            erase_pair(object, value, cache, |object, value| Ty::Indexed { object, value })
        }
        Ty::Tuple(ts) => erase_tuple(ts, cache).map(Ty::Tuple),
        Ty::OpenTuple(o) => {
            let key = Arc::as_ptr(o) as usize;
            if let Some((_, cached)) = cache.open_tuples.get(&key) {
                return cached.as_ref().map(|a| Ty::OpenTuple(Arc::clone(a)));
            }
            let r_arr = erase_ty_cow(&o.array, cache);
            let r_head = erase_tuple(&o.head, cache);
            let r_rest = erase_ty_cow(&o.rest, cache);
            let next = if r_arr.is_some() || r_head.is_some() || r_rest.is_some() {
                let mut updated = (**o).clone();
                if let Some(a) = r_arr {
                    updated.array = a;
                }
                if let Some(h) = r_head {
                    updated.head = h;
                }
                if let Some(r) = r_rest {
                    updated.rest = r;
                }
                Some(Arc::new(updated))
            } else {
                None
            };
            cache
                .open_tuples
                .insert(key, (Arc::clone(o), next.as_ref().map(Arc::clone)));
            next.map(Ty::OpenTuple)
        }
        Ty::Fn(f) => {
            let key = Arc::as_ptr(f) as usize;
            if let Some((_, cached)) = cache.fns.get(&key) {
                return cached.as_ref().map(|a| Ty::Fn(Arc::clone(a)));
            }
            let mut first_param = None;
            for (idx, p) in f.params.iter().enumerate() {
                if let Some(np) = erase_ty_cow(p, cache) {
                    first_param = Some((idx, np));
                    break;
                }
            }
            let new_params = first_param.map(|(idx, first_new)| {
                let mut out = Vec::with_capacity(f.params.len());
                let mut first_new = Some(first_new);
                for (i, p) in f.params.iter().enumerate() {
                    if i < idx {
                        out.push(p.clone());
                    } else if i == idx {
                        out.push(first_new.take().expect("first changed param"));
                    } else {
                        out.push(erase_ty_cow(p, cache).unwrap_or_else(|| p.clone()));
                    }
                }
                out
            });
            let new_ret = erase_ty_cow(&f.ret, cache);
            let next = if new_params.is_some() || new_ret.is_some() {
                let mut updated = (**f).clone();
                if let Some(ps) = new_params {
                    updated.params = ps;
                }
                if let Some(r) = new_ret {
                    updated.ret = r;
                }
                Some(Arc::new(updated))
            } else {
                None
            };
            cache
                .fns
                .insert(key, (Arc::clone(f), next.as_ref().map(Arc::clone)));
            next.map(Ty::Fn)
        }
        _ => None,
    }
}

fn erase_ty(t: &mut Ty, cache: &mut EraseCache) {
    if let Some(next) = erase_ty_cow(t, cache) {
        *t = next;
    }
}

fn erase_sig(s: &mut FnSig, cache: &mut EraseCache) {
    for p in &mut s.params {
        erase_ty(p, cache);
    }
    erase_ty(&mut s.ret, cache);
    erase_ty(&mut s.yields, cache);
}

fn erase_fields(fs: &mut [Field], cache: &mut EraseCache) {
    for f in fs {
        erase_ty(&mut f.ty, cache);
    }
}

fn erase_literal_types(a: &mut Analysis) {
    let mut cache = EraseCache::default();
    for t in &mut a.described {
        erase_ty(t, &mut cache);
    }
    a.described.sort();
    a.described.dedup();
    let value_views = a.value_views.get_mut().unwrap();
    *value_views = std::mem::take(value_views)
        .into_iter()
        .map(|(producer, mut from, mut to)| {
            erase_ty(&mut from, &mut cache);
            erase_ty(&mut to, &mut cache);
            (producer, from, to)
        })
        .collect();
    let generator_views = a.generator_views.get_mut().unwrap();
    *generator_views = std::mem::take(generator_views)
        .into_iter()
        .map(|(mut from, mut to)| {
            erase_ty(&mut from, &mut cache);
            erase_ty(&mut to, &mut cache);
            (from, to)
        })
        .collect();
    for t in a.module_methods.get_mut().unwrap().values_mut() {
        erase_ty(t, &mut cache);
    }
    for t in a.ty.values_mut() {
        erase_ty(t, &mut cache);
    }
    // The same types recorded under a scope, a closure's or an instance's,
    // which the builder reads first where it is in one.
    for t in a
        .scoped_ty
        .values_mut()
        .chain(a.scoped_var_ty.values_mut())
        .chain(a.narrow_call.values_mut())
        .chain(a.method_this.values_mut())
    {
        erase_ty(t, &mut cache);
    }
    for t in a.var_ty.values_mut() {
        erase_ty(t, &mut cache);
    }
    for t in a.implied_narrow.values_mut() {
        erase_ty(t, &mut cache);
    }
    for (erased, concrete) in a.checked_param_narrows.values_mut() {
        erase_ty(erased, &mut cache);
        erase_ty(concrete, &mut cache);
    }
    for (_, _, t) in a.keyed_calls.values_mut().flatten() {
        erase_ty(t, &mut cache);
    }
    a.sequence_elements = std::mem::take(&mut a.sequence_elements)
        .into_iter()
        .map(|((mut held, at), mut t)| {
            erase_ty(&mut held, &mut cache);
            erase_ty(&mut t, &mut cache);
            ((held, at), t)
        })
        .collect();
    for (holder, t) in a.described_calls.values_mut().flatten() {
        erase_ty(holder, &mut cache);
        if let Some(t) = t {
            erase_ty(t, &mut cache);
        }
    }
    for s in a.fns.values_mut() {
        erase_sig(s, &mut cache);
    }
    for l in a.lambdas.values_mut() {
        for p in &mut l.params {
            erase_ty(p, &mut cache);
        }
        erase_ty(&mut l.ret, &mut cache);
    }
    for site in a.factory_sites.values_mut() {
        for p in &mut site.params {
            erase_ty(p, &mut cache);
        }
        erase_ty(&mut site.ret_ty, &mut cache);
        for pre in &mut site.pre_consts {
            erase_ty(&mut pre.ty, &mut cache);
        }
        for m in &mut site.members {
            if let Some(t) = &mut m.ctx_ret {
                erase_ty(t, &mut cache);
            }
        }
    }
    for sh in &mut a.shapes {
        if let Some(value) = &mut sh.index_value {
            erase_ty(value, &mut cache);
        }
        erase_fields(&mut sh.fields, &mut cache);
    }
    for c in a.classes.values_mut() {
        erase_fields(&mut c.fields, &mut cache);
        erase_fields(&mut c.statics, &mut cache);
        for s in c
            .methods
            .values_mut()
            .chain(c.getters.values_mut())
            .chain(c.setters.values_mut())
        {
            erase_sig(s, &mut cache);
        }
        if let Some(ps) = &mut c.ctor {
            for p in ps {
                erase_ty(p, &mut cache);
            }
        }
    }
    // Keyed on the type list, so the keys move rather than the values.
    a.tuple_shape = std::mem::take(&mut a.tuple_shape)
        .into_iter()
        .map(|(mut k, v)| {
            for t in &mut k {
                erase_ty(t, &mut cache);
            }
            (k, v)
        })
        .collect();
}

/// These types and every class deriving from a class among them, sorted.
pub fn with_descendants(a: &Analysis, types: Vec<Ty>) -> Vec<Ty> {
    let mut seen: std::collections::BTreeSet<Ty> = types.into_iter().collect();
    let bases: std::collections::BTreeSet<String> = seen.iter().filter_map(|ty| match ty {
        Ty::Class(c) => Some(c.clone()), _ => None,
    }).collect();
    for class in a.classes.keys() {
        let mut ancestor = Some(class.as_str());
        while let Some(name) = ancestor {
            if bases.contains(name) {
                seen.insert(Ty::Class(class.clone()));
                break;
            }
            ancestor = a.classes.get(name).and_then(|c| c.base.as_deref());
        }
    }
    seen.into_iter().collect()
}

/// Every `const NAME = globalThis.NAME` at a module's top level, by symbol.
fn global_aliases(graph: &crate::loader::Graph<'_>) -> HashSet<SymbolId> {
    let mut out = HashSet::default();
    for unit in &graph.units {
        for top in crate::loader::top_level(&unit.program.body) {
            let Some(Statement::VariableDeclaration(decl)) = top.as_stmt() else { continue };
            if decl.kind != VariableDeclarationKind::Const {
                continue;
            }
            for d in &decl.declarations {
                let BindingPattern::BindingIdentifier(id) = &d.id else { continue };
                let Some(Expression::StaticMemberExpression(m)) = d.init.as_ref().map(|e| e.without_parentheses()) else { continue };
                let Expression::Identifier(root) = &m.object else { continue };
                let unbound = root.reference_id.get()
                    .and_then(|r| unit.semantic.scoping().get_reference(r).symbol_id())
                    .is_none();
                if unbound
                    && matches!(root.name.as_str(), "globalThis" | "global")
                    && m.property.name == id.name
                    && let Some(s) = id.symbol_id.get()
                {
                    out.insert(SymbolId::from_usize(s.index() + unit.sym_base));
                }
            }
        }
    }
    out
}

/// The expression under any casts around it.
pub fn cast_inner<'b, 'a>(mut e: &'b Expression<'a>) -> &'b Expression<'a> {
    loop {
        e = match e.without_parentheses() {
            Expression::TSAsExpression(x) => &x.expression,
            Expression::TSSatisfiesExpression(x) => &x.expression,
            Expression::TSNonNullExpression(x) => &x.expression,
            other => return other,
        };
    }
}
