//! The API surface, declared once.
//!
//! A built-in used to be spelled out in three unrelated places: its TypeScript
//! signature in one file, its lowering to a runtime call in another, and the
//! runtime's own prototype in a third. Nothing tied them together, so an arity
//! that disagreed produced IR that verified and then miscompiled. That is
//! survivable for six functions and not for the surface a real program needs.
//!
//! Here each member is one line carrying both halves. `infer.rs` reads the
//! signature to type a call and `build.rs` reads the lowering to emit one, so
//! the two cannot disagree. Adding a function means adding a line here and its
//! implementation in the runtime; nothing else has to know.
//!
//! ```text
//! opt1 readFileSync(Str, Str) -> Str     = ts_read_file(0);
//! ```
//!
//! reads as: takes two strings of which the first is required, returns a
//! string, and lowers to `ts_read_file` passing argument 0. The lowering names
//! its arguments by position so a helper can reorder them, drop them, or take
//! a constant the source never wrote, which is what the flag arguments in the
//! runtime are.

#![allow(dead_code)]

use std::sync::Arc;
use crate::ty::Ty;

/// Properties outside a function's dynamic own-property store.
pub(crate) fn function_property_needs_descriptor(name: &str) -> bool {
    matches!(name, "name" | "length" | "caller" | "arguments"
        | "constructor" | "__proto__" | "__defineGetter__" | "__defineSetter__"
        | "__lookupGetter__" | "__lookupSetter__")
        || find("Function.prototype", name).is_some()
        || find("Object.prototype", name).is_some()
}

/// One argument to the runtime helper.
#[derive(Clone, Copy, Debug)]
pub enum Arg {
    /// The call's n-th argument.
    At(usize),
    /// The n-th argument, or this constant when the caller left it off.
    AtOr(usize, Lit),
    /// A constant the source never wrote, such as an append-or-truncate flag.
    Const(Lit),
    /// How many arguments the caller actually passed.
    Given,
    /// The object the method was called on. A module function has none.
    Recv,
    /// The receiver's length, which is what a method whose range defaults to
    /// the whole thing needs: `fill(v)` is `fill(v, 0, this.length)`.
    RecvLen,
    /// The n-th argument, or the receiver's length when it was left off.
    AtOrLen(usize),
    /// Whether the caller wrote an n-th argument at all, as a boolean.
    ///
    /// Not the same question as what it was: `s.slice(2)` runs to the end and
    /// `s.slice(2, 0)` is empty, so a default of zero cannot stand in for it.
    Have(usize),
    /// The counting operations for what this member's result carries: a
    /// `Promise` and an `Array` are both unwrapped, so `Promise<[Mx]>` and
    /// `Promise<Mx>` each answer the operations for an `Mx`.
    ///
    /// This is what lets the runtime build a value whose layout the compiler
    /// owns. A shape's id is interning order and varies per program, so the
    /// runtime can never name one; what it can be handed is the `dup`/`drop`
    /// pair the emitter wrote for that shape, which is a pointer like any
    /// other argument. `src/api/record.rs` is the other half.
    Ops,
    /// The counting operations for a record named here rather than read off
    /// the result.
    ///
    /// `os.cpus()` answers an array of `CpuInfo`, and each of those holds a
    /// `CpuTimes` the same helper builds. `Ops` can only speak for the outer
    /// one, so the inner shape's pair travels beside it; the runtime is handed
    /// two tables and writes two objects, and still never names a shape.
    OpsOf(&'static str),
    /// The receiver's element width, as the tag `runtime/rt.h` spells
    /// `TsPrim`. A constant at every call site, because the width is the
    /// receiver's type rather than anything it holds.
    ///
    /// `elem_size` cannot stand in for it: it tells `Int8Array` from
    /// `Int16Array` and not from `Uint8Array`, and `Float32Array` from
    /// neither `Int32Array` nor `Uint32Array`.
    RecvWidth,
    /// Every argument from the n-th, as an array of the declared parameter
    /// type. What a variadic member's helper takes, so `fromCharCode` and
    /// `hypot` each stay one line here rather than a case in the emitter.
    RestFrom(usize),
}

#[derive(Clone, Copy, Debug)]
pub enum Lit {
    Int(i64),
    F64(f64),
    Bool(bool),
    /// An interned string literal, given by its text.
    Str(&'static str),
    Undef,
}

#[derive(Clone, Copy, Debug)]
pub enum Lower {
    /// Call this helper with these arguments.
    Rt(&'static str, &'static [Arg]),
    /// Read a runtime value that takes no arguments, such as `process.argv`.
    Value(&'static str),
    /// The lowering is control flow rather than a call, and this is where it
    /// is. Naming it here is what stops a member being declared with nothing
    /// behind it, or a lowering surviving the member it was written for: both
    /// are `rustc` errors now rather than something a program finds.
    Custom(crate::build::lower::Lowering),
    /// Control flow as `Custom` is, written against the member's arguments
    /// rather than against the call that wrote them.
    ///
    /// An argument reaches one of these as an expression or as a value, and
    /// its options are read through `build/options.rs` either way, so the same
    /// function lowers the call, the member held as a value, and the entry a
    /// module standing behind an interface answers a method with.
    Args(crate::build::lower::ArgsLowering),
    /// An LLVM intrinsic over doubles, named without its `llvm.` and `.f64`.
    /// These fold at compile time for a constant argument and become one
    /// instruction otherwise, which is why they are not runtime calls.
    Intrinsic(&'static str),
    /// A property whose value the compiler builds rather than reads.
    ///
    /// `Custom` cannot serve here: a property has no call expression, and
    /// every `Custom` lowering is written against one. `module.builtinModules`
    /// is the array of names `import` is resolved against, which is a list the
    /// compiler holds and the runtime has never seen.
    CustomProp(crate::build::lower::PropLowering),
    /// A value the compiler already knows: `path.sep`, `os.EOL`, the numbers
    /// under `os.constants`.
    ///
    /// A helper answering one would be a call and a relocation per read for a
    /// value that is settled by the platform being compiled for. Every one of
    /// these is a property rather than a call, so there is nothing else the
    /// lowering could be reading.
    Const(Lit),
    Config(crate::compilation::Field),
    Query(crate::compilation::Query),
    /// Declared here so the surface is one list, and not implemented.
    ///
    /// A program reaching one gets an error naming it, which is the contract:
    /// the alternative to a divergence is stopping. Listing them is what makes
    /// the table an inventory of what exists rather than only of what works.
    Todo,
    /// Declared, and not going to be built, with the reason the program gets.
    ///
    /// The difference from `Todo` is a promise rather than a message. A `Todo`
    /// is a gap and someone will close it; this is a decision, and the sentence
    /// is what tells a program author to route around it rather than wait. Both
    /// used to be `Todo`, and the reason lived in a comment beside the line,
    /// where the one person who needed it could not see it.
    Refused(&'static str),
}

impl Lower {
    /// The sentence a program gets for a member the table declares and does
    /// not build, or `None` for one it does.
    pub fn unbuilt(&self, surface: &str, name: &str) -> Option<String> {
        match self {
            Lower::Todo => Some(format!("`{surface}.{name}` is declared and not built yet")),
            Lower::Refused(why) => Some(format!("`{surface}.{name}` is declared and not built: {why}")),
            _ => None,
        }
    }

    /// The same, for a global, which has no surface in front of its name.
    pub fn unbuilt_global(&self, name: &str) -> Option<String> {
        match self {
            Lower::Todo => Some(format!("`{name}` is declared and not built yet")),
            Lower::Refused(why) => Some(format!("`{name}` is declared and not built: {why}")),
            _ => None,
        }
    }
}

/// What a lookup answers with: the types a call has to match and how many of
/// them are required.
pub struct Sig {
    pub params: Vec<Ty>,
    pub ret: Ty,
    /// Arguments that must be present; the rest are optional.
    pub min: usize,
    /// True where the member takes any number of arguments, so `params` is a
    /// lower bound and not an upper one.
    ///
    /// This used to be on `Member` and not here, so every arity check that
    /// read a `Sig` lost it: `util.format("%s", x)` was "takes 0..0
    /// argument(s)" because `rest` declares no parameters at all.
    pub variadic: bool,
}

/// Which parameter an argument answers to.
///
/// Positional, but for the one shape node has that a parameter list cannot
/// say. Node puts the callback last, so `(path, options, callback)` is also
/// `(path, callback)` and the slot that goes is the options one in the middle.
/// `fs.watchFile`, `fs.readFile` and `child_process.exec` are all that shape,
/// and declaring the short form on its own is why `interval`, `encoding` and
/// `cwd` could not be passed to any of them.
///
/// What says which of the two was written is the last argument being a
/// function, which is `typeof cb === "function"` in node's own overload and is
/// as decidable here. Only that last argument moves: everything ahead of it is
/// still at the position it was declared in.
pub fn param_at(params: &[Ty], given: usize, i: usize, tail_is_fn: bool) -> Option<&Ty> {
    let short = given > 0 && given < params.len();
    if tail_is_fn && short && i + 1 == given && matches!(params.last(), Some(Ty::Fn(_))) {
        return params.last();
    }
    params.get(i)
}

/// What a member's result is allowed to depend on when the receiver cannot
/// say what it is.
///
/// Deliberately this narrow. A rule below is a type-level function of what was
/// written at the call, and naming what it may reach for is what stops it
/// growing into a second type checker beside the real one. `Infer` implements
/// it; nothing else does.
pub trait Ret {
    /// The member the rule is answering for, as the table spells it.
    ///
    /// A refusal names what was refused, and one rule may serve several
    /// members: `node:zlib`'s three answer for twenty-one names. Empty where
    /// what is being resolved is a record or a listener rather than a
    /// member's call.
    fn member(&self) -> &str;
    /// The arguments actually written, typed, in order.
    fn args(&self) -> &[Ty];
    /// The types written at the call, as in `withResolvers<number>()`, for a
    /// member with no argument to infer from.
    fn type_args(&self) -> &[Ty];
    /// The name written at argument `n`: the string itself where the argument
    /// is one, or its `name` property where the argument is an object literal
    /// carrying one.
    ///
    /// Not the same question as its type. A string literal is typed `string`
    /// unless something asked for the narrower type, so a rule that has to
    /// know which of a set of names was written cannot ask the type for it.
    /// Web Crypto is what wanted this: every member of `crypto.subtle` is a
    /// different operation depending on the algorithm written at the call, and
    /// `generateKey` answers one key for `AES-GCM` and two for `ECDSA`.
    fn written_name(&self, n: usize) -> Option<String>;
    /// The string written at `key` of the object literal at argument `n`, or a
    /// boolean written there as its own spelling.
    ///
    /// The same question `written_name` asks, of any other option. A member
    /// whose *result type* depends on one has no other way to reach it:
    /// `KeyObject.export({ format: "pem" })` answers a string and
    /// `{ format: "der" }` answers a `Buffer`, and
    /// `statSync(p, { throwIfNoEntry: false })` answers `Stats | undefined`
    /// where the same call without it answers `Stats`. Which of the two it is
    /// was written at the call rather than carried by a type.
    fn written_opt(&self, n: usize, key: &str) -> Option<String>;
    /// The fields of the object literal written at argument `n` under an
    /// assertion, each with the type its value has.
    ///
    /// `args` answers what the argument is typed as, which under an assertion
    /// is what was asserted: `{ level: 9 } as object` is an `object` there. A
    /// rule that holds each option to a list is asking what was written, and
    /// the literal is still written out for the lowering to read.
    fn written_fields(&self, _n: usize) -> Option<Vec<crate::infer::Field>> { None }
    /// The iterator a class of the program's own is walked by: what its
    /// `[Symbol.asyncIterator]` answers where it declares one and its
    /// `[Symbol.iterator]` otherwise, which is the order node asks in.
    fn iterator_of(&self, _class: &str) -> Option<Ty> { None }
    /// The fields of a structural layout. `Object.entries` is why this exists.
    fn fields_of(&self, shape: u32) -> Vec<crate::infer::Field>;
    /// The members of a tagged value, which `Object.keys` over an `unknown`
    /// narrowed to an object reads to know it holds a record or a box.
    fn tagged_members(&self, _t: &Ty) -> Option<Vec<Ty>> { None }
    fn buffer_source(&self, t: &Ty) -> bool { crate::api::text::buffer_source(t) }
    /// The record of either in a union of records, `Analysis::record_of_either`.
    fn record_of_either(&self, _t: &Ty) -> Option<Ty> { None }
    /// A type as a message names it, with the program's own names for its
    /// layouts and unions rather than their numbers.
    fn show(&self, t: &Ty) -> String { t.to_string() }
    fn uses_view(&self, _shape: u32) -> bool { false }
    fn require_dynamic_prototypes(&self) {}
    /// Check a conversion required by the runtime representation, recording
    /// described values when the target is `unknown`.
    fn compatible(&self, got: &Ty, want: &Ty) -> bool { got.assignable_to(want) }
    /// A value sent as a message: one the emitter can copy, whose type is
    /// given the id a message carries so the other end can read it back.
    fn message(&self, t: &Ty) -> Result<(), String> { Err(format!("a `{t}` cannot be sent here")) }
    /// A value copied by `structuredClone`, whose views copy the values
    /// behind them and so need those values' walks.
    fn cloned(&self, _t: &Ty) {}
    /// A value handed to `publish`: one whose whole reach the publication
    /// walk can mark, recorded so the walk is written and its stores guarded.
    fn published(&self, t: &Ty) -> Result<(), String> { Err(format!("a `{t}` cannot be published here")) }
    /// The order that layout enumerates its properties in, which is not the
    /// order `fields_of` answers: that one is the layout's, which is
    /// alphabetical so two literals written with their keys in different
    /// orders share one set of offsets.
    ///
    /// `Object.assign` is why this exists. Its result is the target's
    /// properties and then whatever the sources added, in that order, and a
    /// rule that interned the merged layout from `fields_of` alone would claim
    /// the alphabetical one and conflict with every literal that wrote the
    /// same layout out.
    fn keys_of(&self, shape: u32) -> Vec<String>;
    /// What the argument at `n` says of the option `key`, wherever the
    /// options are: written at the call, held in a value, or standing alone
    /// where the bag goes, as `readFile(p, "utf8")` writes its encoding.
    ///
    /// `written_opt` is this question asked of a literal alone. A rule that
    /// decides a result by an option asks here instead, because the type of a
    /// value says as much as the literal did wherever it is a literal type,
    /// which is also what `tsc`'s overloads key on.
    fn option(&self, n: usize, key: &str) -> Said {
        match self.written_opt(n, key) {
            Some(written) => Said::Known(written),
            None => said_by_type(self.args().get(n), key, &|shape| self.fields_of(shape)),
        }
    }
    /// Whether the program declares a class, for a member that rejects with
    /// one: `Promise.any` needs an `AggregateError` to exist.
    fn has_class(&self, name: &str) -> bool;
    fn observe_class_properties(&mut self, _name: &str) {}
    fn constructed(&mut self, _class: &str) {}
    fn intern_shape(&mut self, fields: Vec<crate::infer::Field>) -> u32;
    fn intern_record(&mut self, _name: &str, fields: Vec<crate::infer::Field>) -> u32 {
        self.intern_shape(fields)
    }
    /// The same layout as a declaration names it, which makes no object: the
    /// order the fields arrive in is not one any value was written in.
    fn intern_spelled(&mut self, fields: Vec<crate::infer::Field>) -> u32 {
        self.intern_shape(fields)
    }
    /// The same, for a layout standing for an object made without a
    /// prototype: a `SELECT`'s row is one and `console.log` prints
    /// `[Object: null prototype]` in front of it. Interned apart from the
    /// layout with the same fields, so an object literal that happens to have
    /// them does not inherit the prefix.
    fn intern_row(&mut self, fields: Vec<crate::infer::Field>) -> u32;
    /// The general union, for a member whose result is one: `MessageEvent`'s
    /// `data` is `string | ArrayBuffer | Blob` and the tags a sum hands its
    /// members are the checker's, so the type cannot be written in the table
    /// any more than a shape can.
    fn intern_sum(&mut self, members: Vec<Ty>) -> Ty;
    /// The union `allSettled` answers an array of.
    fn settled_union(&mut self, value: Ty) -> Ty;
    /// What the method was called on, or `void` where it was called on
    /// nothing: a static and a module function have no receiver.
    fn recv(&self) -> &Ty;
    /// The row sqlite described for the statement written at this call.
    ///
    /// The one question here whose answer comes from outside the program: the
    /// compiler links sqlite, and a `db.prepare(...)` on a database the
    /// program's own `CREATE TABLE` built has been prepared already, against
    /// that schema, before this rule runs. `None` is a program with no schema
    /// in its source, a database it did not make, or a statement whose text
    /// was not written out, and each of those is answered by the token walk
    /// below exactly as it was before.
    fn sql_row(&mut self) -> Option<Ty>;
    /// The same question for postgres, whose answer comes from a different
    /// place: sqlite *prepared* the statement, so what it says is a database's
    /// own; postgres has no embeddable form, so this is a walk over postgres's
    /// parse tree against the `CREATE TABLE` the program's source carries.
    /// `None` is a program that does not create the tables it queries, a
    /// statement this binder does not read, or a text that was not written
    /// out, and each keeps what it had.
    fn pg_row(&mut self) -> Option<Ty>;
    /// The layout `resolvedOptions` answers, which is decided where the
    /// options were written rather than here.
    ///
    /// The one member whose *shape* the call site settles: `{ style:
    /// "currency" }` answers three keys a decimal format does not have. So
    /// there is no record for it, and this is the interned layout of whichever
    /// construction the receiver came from. `None` is a receiver this cannot
    /// see, and the member says so by name.
    fn intl_resolved(&mut self) -> Result<Ty, String>;
    /// What a `true` from the function at argument `n` proves about its first
    /// parameter, where that function declares a type predicate.
    ///
    /// `xs.filter(isStr)` is what wanted it. Neither the argument's type nor
    /// its name says that `isStr` is a guard: the predicate travels on the
    /// signature, the binding or the class table depending on how the function
    /// was written, and this is the one question a rule has to ask of all
    /// three at once.
    fn proves(&self, n: usize) -> Option<Ty>;
    /// What the call is wanted as where it is written, for a member whose
    /// answer `tsc` types as `any` and whose value is made to fit the place.
    fn wanted(&self) -> Option<Ty> { None }
}

/// What a rule is told of one option.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// Nothing: no such argument, or one whose type has no member of the name.
    Absent,
    /// A constant while compiling, spelled the way `written_opt` spells one.
    Known(String),
    /// Whatever the value holds as the program runs, which is of this type.
    Runs(Ty),
    /// The same, where the option or the bag holding it may also be missing.
    Maybe(Ty),
}

/// `Ret::option` answered from the argument's type: a member whose type is a
/// literal is a constant wherever the object is held.
pub fn said_by_type(arg: Option<&Ty>, key: &str, fields_of: &dyn Fn(u32) -> Vec<crate::infer::Field>) -> Said {
    let Some(arg) = arg else { return Said::Absent };
    let (Ty::Shape(shape) | Ty::Iface(shape)) = arg.inner() else { return Said::Absent };
    let Some(field) = fields_of(*shape).into_iter().find(|f| f.name == key) else { return Said::Absent };
    let missing = arg.is_opt() || field.optional || field.ty.is_opt();
    match (missing, field.ty.inner()) {
        (_, Ty::Undef | Ty::Null | Ty::Void) => Said::Absent,
        (false, Ty::BoolLit(b)) => Said::Known(b.to_string()),
        (false, Ty::StrLit(s)) => Said::Known(s.clone()),
        (false, held) => Said::Runs(held.clone()),
        (true, held) => Said::Maybe(held.clone()),
    }
}

/// The result as a function of what was written at the call.
///
/// `Err` carries the message, so a refusal still names the member and says
/// what it wanted, which is the contract everywhere else here.
pub type RetFrom = fn(&mut dyn Ret) -> Result<Ty, String>;

/// The parameter types a call asks for, given the arguments typed before this
/// one.
///
/// `params` reads the receiver, which is enough for a method on a container:
/// `Array<T>.map`'s callback takes a `T` because the receiver holds one. It is
/// not enough for a module function whose callback follows an *argument*, and
/// `parMap(xs, (x) => ...)` is that shape: what the body is handed is what
/// `xs` holds, and a module function has no receiver to read it off.
///
/// A hint rather than a second check. `ret_from` is still what validates the
/// call, which is what keeps this from growing into a signature language: all
/// it decides is what an unannotated lambda infers its parameters from.
///
/// The second slice is the type arguments the call wrote. A hint computed
/// from those is the program's own declaration of what an argument is, so it
/// types any argument, not only a callback: `Promise.resolve<"a" | "b">("a")`
/// is that shape.
pub type ParamsFrom = fn(&[Ty], &[Ty], Option<&Ty>) -> Vec<Ty>;

pub struct Member {
    /// What this member hangs off: a node module such as `fs`, or a type such
    /// as `Uint8Array`. The two are looked up the same way; only the first
    /// kind can be imported.
    pub surface: &'static str,
    pub name: &'static str,
    /// Parameter types, given the receiver.
    ///
    /// A method on a container answers in terms of what it holds, so the
    /// receiver has to reach the signature: `Array<T>.push` takes a `T` and
    /// `Map<K, V>.get` answers a `V | undefined`. Without that, a container's
    /// methods cannot be in a table at all, which is why they used to be four
    /// hand-written lookups instead. The module half never needs it.
    pub params: fn(&Ty) -> Vec<Ty>,
    pub ret: fn(&Ty) -> Ty,
    /// The declared result contains `_`, so its rule must supply the type.
    pub return_inferred: bool,
    /// How many parameters are required; the rest are optional.
    pub min: usize,
    /// True where the member takes any number of arguments, so the arity
    /// check has only a lower bound.
    pub is_variadic: bool,
    /// A repeated parameter, as distinct from permissive JavaScript call arity.
    pub is_rest: bool,
    /// True for a property such as `process.argv`, which is read rather than
    /// called.
    pub is_property: bool,
    /// True for the write half of a property, which is a call the assignment
    /// lowers to rather than a store: `url.hash = "x"` has no field to store
    /// into, and a component the standard says cannot hold that value is left
    /// as it was.
    pub is_setter: bool,
    /// The result as a function of the arguments, where `ret` cannot say.
    ///
    /// `ret` reads the receiver, and a static has none, so `Object.entries`
    /// and `Promise.all` could not be described at all: each was an arm in
    /// `tc_call` computing a type the table then had to be trusted not to
    /// contradict. Most members have nothing here.
    pub ret_from: Option<RetFrom>,
    /// What a callback argument is hinted with, where the declared parameters
    /// cannot say it. See [`ParamsFrom`]. Most members have nothing here.
    pub params_from: Option<ParamsFrom>,
    pub tuple_args: &'static [usize],
    /// The layout the member's last parameter is where the member is held as
    /// a value, named in `record::OPTIONS`.
    ///
    /// At a call that parameter is `Opts`, and what was passed is read as
    /// whatever it is. A function has to say what it takes, so the value's
    /// signature names the options the member reads with the types it reads
    /// them at, every one of them optional.
    pub bag: Option<&'static str>,
    pub lower: Lower,
    pub value: Option<crate::build::lower::ValueLowering>,
}

impl Member {
    /// Whether the member is one runtime call over its arguments as written,
    /// with nothing read off a receiver or a call site: such a member read as
    /// a value is a function making that call.
    pub fn plain_call(&self) -> bool {
        let Lower::Rt(_, spec) = self.lower else { return false };
        self.ret_from.is_none()
            && self.params_from.is_none()
            && !self.is_property
            && !self.is_variadic
            && !self.is_rest
            && spec.iter().all(|a| matches!(a, Arg::At(_) | Arg::AtOr(..) | Arg::Const(_) | Arg::Ops | Arg::OpsOf(_)))
    }

    /// Whether the table says what leaving argument `i` off means: a default,
    /// the receiver's length, or the helper being told it was not written.
    /// An `undefined` there is the same as leaving it off, as TypeScript's
    /// optional parameter is.
    pub fn defaults_at(&self, i: usize) -> bool {
        let Lower::Rt(_, spec) = self.lower else { return false };
        i >= self.min && spec.iter().any(|a| matches!(a, Arg::AtOr(j, _) | Arg::AtOrLen(j) | Arg::Have(j) if *j == i))
    }

    /// Whether the member read as a value is a function: one runtime call,
    /// a lowering written for the value, or one written against arguments
    /// wherever they come from.
    pub fn has_value(&self) -> bool {
        !self.is_property
            && (self.value.is_some() || self.plain_call() || matches!(self.lower, Lower::Args(_)))
    }

    pub fn value_type(&self) -> Option<Ty> {
        if !self.has_value() {
            return None;
        }
        let mut params: Vec<Ty> = (self.params)(&Ty::Void).into_iter()
            .map(|ty| if ty == Ty::Void { Ty::Unknown } else { ty }).collect();
        // A rule reads what a call wrote in its optional arguments, and a
        // function value has no call to read: it is the member with what it
        // requires. `fs.fstatSync` held as a value takes a descriptor and
        // answers a `Stats`, there being nowhere for `bigint: true` to have
        // been written. A member naming its options keeps them, as the
        // layout a function can say it takes.
        match self.bag {
            Some(bag) => {
                if let Some(last) = params.last_mut() {
                    *last = Ty::Class(format!("@rec {bag}")).opt();
                }
            }
            None if (self.ret_from.is_some() || matches!(self.lower, Lower::Args(_))) && !self.is_variadic => {
                params.truncate(self.min);
            }
            None => {}
        }
        let mut ft = crate::ty::FnTy::with_rest(
            params, (self.ret)(&Ty::Void), self.min, false,
        );
        if self.surface.ends_with(".prototype") {
            ft.this_param = Some(Arc::new(Ty::Any));
        }
        Some(Ty::Fn(Arc::new(ft)))
    }

    /// `Ty::Void` is the receiver for a module function, which has none.
    pub fn sig(&self, recv: &Ty) -> Sig {
        Sig {
            params: (self.params)(recv),
            ret: (self.ret)(recv),
            min: self.min,
            variadic: self.is_variadic,
        }
    }
}

/// What a container holds, for the projections the table writes as `Elem`,
/// `Key` and `Val`. A receiver of the wrong shape answers `Num`, which is what
/// every other unreachable branch here answers.
pub fn elem_of(t: &Ty) -> Ty {
    match t.inner() {
        Ty::Array(e)
        | Ty::Set(e)
        | Ty::Iter(e)
        | Ty::Promise(e)
        | Ty::ReadableStream(e)
        | Ty::StreamReader(e)
        | Ty::StreamController(e)
        | Ty::WritableStream(e)
        | Ty::StreamWriter(e)
        | Ty::TransformController(e) => (**e).clone(),
        Ty::MatchResult | Ty::TemplateStrings => Ty::Str,
        // A zlib stream's chunks, either way round, which node hands over as
        // `Buffer`s.
        // A typed array's element is a number whatever its width, which is
        // storage rather than type. The `BigInt64Array` pair is the exception
        // that makes this a question: its element is a `bigint`, and a table
        // line spelled `Elem` has to say so rather than answer `number` for a
        // width whose values are not.
        Ty::TypedArray(p) => p.elem_ty(),
        Ty::Str => Ty::Str,
        _ => Ty::Num,
    }
}

/// The two halves of a `TransformStream`, for the table's `In` and `Out`.
///
/// The encoding streams are transforms by every other measure, so they answer
/// here too: what a `TextDecoderStream` takes is bytes and what it gives back
/// is strings, which is the whole of what `readable` and `writable` need.
pub fn in_of(t: &Ty) -> Ty {
    match t.inner() {
        Ty::TransformStream(i, _) => (**i).clone(),
        Ty::TextDecoderStream => Ty::TypedArray(crate::ty::Prim::U8),
        Ty::TextEncoderStream => Ty::Str,
        _ => Ty::Num,
    }
}

pub fn out_of(t: &Ty) -> Ty {
    match t.inner() {
        Ty::TransformStream(_, o) => (**o).clone(),
        Ty::TextDecoderStream => Ty::Str,
        Ty::TextEncoderStream => Ty::TypedArray(crate::ty::Prim::U8),
        _ => Ty::Num,
    }
}

pub fn key_of(t: &Ty) -> Ty {
    match t.inner() {
        Ty::Map(k, _) => (**k).clone(),
        Ty::Set(e) => (**e).clone(),
        _ => Ty::Num,
    }
}

pub fn val_of(t: &Ty) -> Ty {
    match t.inner() {
        Ty::Map(_, v) => (**v).clone(),
        Ty::FormData(id) => Ty::Sum(*id),
        // What an `AsyncLocalStorage` stores, which is the whole of what a
        // `run` takes and a `getStore` answers.
        Ty::AsyncLocalStorage(v) => (**v).clone(),
        other => elem_of(other),
    }
}

/// Spells a type in the table without writing `Box::new` five times.
///
/// Every arm carries the receiver, because `Elem`, `Key`, `Val` and `Self`
/// are projections out of it and macro hygiene will not let one be picked up
/// from the surrounding closure.
macro_rules! t {
    // What a `from` rule computes. Written out so a reader sees at the
    // declaration that this position is not what the line says it is; every
    // one of these used to be `Str`, which was simply untrue.
    ($r:expr, _) => { Ty::Void };
    ($r:expr, Str) => { Ty::Str };
    // The wider set node's `Buffer` takes, spelled out so that an encoding
    // this runtime does not decode is a type error naming it rather than a
    // string that is accepted and then read as UTF-8.
    ($r:expr, BufEnc) => {
        Ty::StrSet(vec![
            "ascii".into(),
            "base64".into(),
            "base64url".into(),
            "binary".into(),
            "hex".into(),
            "latin1".into(),
            "ucs-2".into(),
            "ucs2".into(),
            "utf-16le".into(),
            "utf-8".into(),
            "utf16le".into(),
            "utf8".into(),
        ])
    };
    // The three spellings a digest is written in. Node's `digest` takes
    // node's whole encoding list, and the rest of it is either the raw bytes
    // under a name (`latin1`, `binary`) or a decode of a digest as text
    // (`utf8`, `ascii`), neither of which is a string this runtime can hold
    // faithfully. Naming the three is what turns the others into an error
    // naming them rather than a string that is wrong in the high bytes.
    // Sorted, because `StrSet` holds its members that way.
    ($r:expr, DigestEnc) => {
        Ty::StrSet(vec!["base64".into(), "base64url".into(), "hex".into()])
    };
    // The three key formats this imports and exports. `jwk` is node's fourth
    // and is JSON rather than bytes, so it is refused by name here rather than
    // accepted and answered with something that is not a key.
    ($r:expr, KeyFormat) => {
        Ty::StrSet(vec!["pkcs8".into(), "raw".into(), "spki".into()])
    };
    // What `tsllvm:tui` renders colour as. `"truecolor"` is the default and
    // the rest are what a terminal that cannot do it wants; naming the set is
    // what turns a misspelling into an error at the call rather than a mode
    // that was accepted and ignored. Sorted, because `StrSet` holds its
    // members that way.
    ($r:expr, OutputMode) => {
        Ty::StrSet(vec![
            "216".into(),
            "256".into(),
            "grayscale".into(),
            "normal".into(),
            "truecolor".into(),
        ])
    };
    // A `Request`'s policy words, each the set `lib.dom.d.ts` names, so a
    // program building a `RequestInit` out of another request's fields hands
    // over the type `tsc` checked rather than a wider `string`. Sorted,
    // because `StrSet` holds its members that way.
    ($r:expr, RequestCache) => {
        Ty::StrSet(vec![
            "default".into(),
            "force-cache".into(),
            "no-cache".into(),
            "no-store".into(),
            "only-if-cached".into(),
            "reload".into(),
        ])
    };
    ($r:expr, RequestCredentials) => {
        Ty::StrSet(vec!["include".into(), "omit".into(), "same-origin".into()])
    };
    ($r:expr, RequestMode) => {
        Ty::StrSet(vec!["cors".into(), "navigate".into(), "no-cors".into(), "same-origin".into()])
    };
    ($r:expr, RequestRedirect) => {
        Ty::StrSet(vec!["error".into(), "follow".into(), "manual".into()])
    };
    ($r:expr, ReferrerPolicy) => {
        Ty::StrSet(vec![
            "".into(),
            "no-referrer".into(),
            "no-referrer-when-downgrade".into(),
            "origin".into(),
            "origin-when-cross-origin".into(),
            "same-origin".into(),
            "strict-origin".into(),
            "strict-origin-when-cross-origin".into(),
            "unsafe-url".into(),
        ])
    };
    // Whether a lone escape is a key of its own or a modifier on the next one.
    ($r:expr, InputMode) => { Ty::StrSet(vec!["alt".into(), "esc".into()]) };
    // `DECSCUSR`. Sorted, because `StrSet` holds its members that way.
    ($r:expr, CursorStyle) => {
        Ty::StrSet(vec![
            "bar".into(),
            "bar-blink".into(),
            "block".into(),
            "block-blink".into(),
            "default".into(),
            "underline".into(),
            "underline-blink".into(),
        ])
    };
    // How much of the mouse to ask the terminal for. Sorted, because `StrSet`
    // holds its members that way.
    ($r:expr, MouseMode) => {
        Ty::StrSet(vec!["click".into(), "hover".into(), "off".into()])
    };
    ($r:expr, Num) => { Ty::Num };
    ($r:expr, Bool) => { Ty::Bool };
    ($r:expr, Void) => { Ty::Void };
    ($r:expr, Never) => { Ty::Never };
    ($r:expr, Stats) => { Ty::Stats };
    ($r:expr, BigIntStats) => { Ty::BigIntStats };
    ($r:expr, StatWatcher) => { Ty::StatWatcher };
    ($r:expr, FSWatcher) => { Ty::FsWatcher };
    ($r:expr, Dirent) => { Ty::Dirent };
    ($r:expr, PerfEntry) => { Ty::PerfEntry };
    ($r:expr, IntervalHistogram) => { Ty::IntervalHistogram };
    ($r:expr, Process) => { Ty::Process };
    ($r:expr, Dir) => { Ty::Dir };
    ($r:expr, Stdio) => { Ty::Stdio };
    ($r:expr, Console) => { Ty::Console };
    ($r:expr, Region) => { Ty::Region };
    ($r:expr, Date) => { Ty::Date };
    ($r:expr, FileHandle) => { Ty::FileHandle };
    ($r:expr, Socket) => { Ty::Socket };
    ($r:expr, Listener) => { Ty::Listener };
    ($r:expr, UdpSocket) => { Ty::UdpSocket };
    ($r:expr, DgramSocket) => { Ty::DgramSocket };
    ($r:expr, IncomingMessage) => { Ty::IncomingMessage };
    ($r:expr, Server) => { Ty::Server };
    ($r:expr, Request) => { Ty::Request };
    ($r:expr, Response) => { Ty::Response };
    ($r:expr, Headers) => { Ty::Headers };
    ($r:expr, TextDecoder) => { Ty::TextDecoder };
    ($r:expr, StringDecoder) => { Ty::StringDecoder };
    ($r:expr, AsyncResource) => { Ty::AsyncResource };
    ($r:expr, WebSocket) => { Ty::WebSocket };
    ($r:expr, WsServer) => { Ty::WsServer };
    ($r:expr, JsValue) => { Ty::JsValue };
    ($r:expr, GPUValue) => { Ty::GpuValue };
    ($r:expr, SkiaValue) => { Ty::SkiaValue };
    ($r:expr, AudioValue) => { Ty::AudioValue };
    ($r:expr, MediaValue) => { Ty::MediaValue };
    ($r:expr, Blob) => { Ty::Blob };
    ($r:expr, File) => { Ty::File };
    ($r:expr, Timeout) => { Ty::Timeout };
    ($r:expr, Signal) => { Ty::Signal };
    ($r:expr, Immediate) => { Ty::Immediate };
    // Both ends carry what crosses each way. Where a line spells one bare it
    // means the pair nothing has narrowed, `Ty::UNPAIRED` each way.
    ($r:expr, Worker) => { Ty::worker(Ty::UNPAIRED, Ty::UNPAIRED) };
    ($r:expr, ParScope) => { Ty::ParScope };
    ($r:expr, MessagePort) => { Ty::message_port(Ty::UNPAIRED, Ty::UNPAIRED) };
    ($r:expr, MessageChannel) => { Ty::message_channel(Ty::UNPAIRED, Ty::UNPAIRED) };
    // The two ends of a channel, read off the channel's own pair. `port1`
    // sends the first half and hears the second; `port2` is that swapped,
    // which is what makes one `postMessage` on either end check against the
    // annotation the other end's listener wrote.
    ($r:expr, Port1) => { crate::api::channel_end($r, 0) };
    ($r:expr, Port2) => { crate::api::channel_end($r, 1) };
    // What crosses this end of a port, which is the receiver's own and is why
    // both ends carry the pair rather than taking two type arguments.
    // Where nothing pairs the port the argument is typed as written: it
    // carries its own type, and a hint of `any` would read every field of a
    // literal as one.
    ($r:expr, Sends) => { match crate::api::sends_of($r) { Ty::Any => Ty::Void, t => t } };
    ($r:expr, Sent) => { crate::api::sent_to($r) };
    // The event a port's standard listener is handed, whose `data` is what
    // the other end sent.
    ($r:expr, PortEvent) => { Ty::PortEvent(Arc::new(crate::api::sent_to($r))) };
    ($r:expr, TextEncoder) => { Ty::TextEncoder };
    ($r:expr, Url) => { Ty::Url };
    ($r:expr, NumberFormat) => { Ty::NumberFormat };
    ($r:expr, ListFormat) => { Ty::ListFormat };
    ($r:expr, Locale) => { Ty::Locale };
    ($r:expr, Collator) => { Ty::Collator };
    ($r:expr, RelativeFormat) => { Ty::RelativeFormat };
    ($r:expr, DisplayNames) => { Ty::DisplayNames };
    ($r:expr, DateTimeFormat) => { Ty::DateTimeFormat };
    ($r:expr, Segments) => { Ty::Segments(false) };
    ($r:expr, PluralRules) => { Ty::PluralRules };
    ($r:expr, RawJson) => { Ty::RawJson };
    ($r:expr, SearchParams) => { Ty::SearchParams };
    ($r:expr, RegExp) => { Ty::RegExp };
    ($r:expr, Readline) => { Ty::Readline };
    ($r:expr, Hash) => { Ty::Hash };
    ($r:expr, Hmac) => { Ty::Hmac };
    ($r:expr, Cipher) => { Ty::Cipher };
    ($r:expr, Decipher) => { Ty::Decipher };
    ($r:expr, CryptoKey) => { Ty::CryptoKey };
    ($r:expr, KeyObject) => { Ty::KeyObject };
    ($r:expr, Zlib) => { Ty::Zlib };
    ($r:expr, StreamWrap) => { Ty::StreamWrap };
    ($r:expr, HttpParser) => { Ty::HttpParser };
    ($r:expr, Database) => { Ty::Database };
    ($r:expr, Sql) => { Ty::Sql };
    ($r:expr, SqlConn) => { Ty::SqlConn };
    ($r:expr, Library) => { Ty::Library };
    ($r:expr, Session) => { Ty::Session };
    // The five statement counters node exposes, which are the ones
    // `sqlite3_stmt_status` has a name for here. Naming the set is what turns
    // a misspelling into an error at the call rather than a counter that
    // quietly reads zero. Sorted, because `StrSet` holds its members that way.
    ($r:expr, StrSet<StatCounter>) => {
        Ty::StrSet(vec![
            "autoindex".into(),
            "memused".into(),
            "reprepare".into(),
            "run".into(),
            "sort".into(),
        ])
    };
    // What the receiver answers a row of. A statement carries its row type, so
    // one line of table serves both the laid-out row and node's own record.
    ($r:expr, Row) => { crate::api::sqlite::row_ty($r) };
    ($r:expr, Http2Session) => { Ty::Http2Session };
    ($r:expr, QuicEndpoint) => { Ty::QuicEndpoint };
    ($r:expr, QuicSession) => { Ty::QuicSession };
    ($r:expr, SecureContext) => { Ty::SecureContext };
    ($r:expr, MatchResult) => { Ty::MatchResult };
    ($r:expr, TemplateStrings) => { Ty::TemplateStrings };
    ($r:expr, Arguments) => { Ty::Arguments };
    // The Web platform's event objects, which is what `addEventListener` and
    // the `on*` setters hand a listener.
    ($r:expr, Event) => { Ty::Event };
    ($r:expr, MessageEvent) => { Ty::MessageEvent };
    ($r:expr, CloseEvent) => { Ty::CloseEvent };
    ($r:expr, ErrorEvent) => { Ty::ErrorEvent };
    ($r:expr, CustomEvent) => { Ty::CustomEvent };
    ($r:expr, EventTarget) => { Ty::EventTarget };
    // What a listener taking a failure is handed. The program's own `Error`,
    // which is the one the runtime lays out from `ts_set_error_layout`.
    ($r:expr, Error) => { Ty::Class("Error".into()) };
    ($r:expr, Stream<$inner:tt>) => { Ty::ReadableStream(Arc::new(t!($r, $inner))) };
    // Node's own shape over that stream, which carries its chunk type for the
    // same reason.
    ($r:expr, Reader<$inner:tt>) => { Ty::StreamReader(Arc::new(t!($r, $inner))) };
    ($r:expr, Controller<$inner:tt>) => {
        Ty::StreamController(Box::new(t!($r, $inner)))
    };
    ($r:expr, Sink<$inner:tt>) => { Ty::WritableStream(Arc::new(t!($r, $inner))) };
    ($r:expr, Writer<$inner:tt>) => { Ty::StreamWriter(Arc::new(t!($r, $inner))) };
    ($r:expr, SinkController) => { Ty::WritableController };
    ($r:expr, Transform<$i:tt, $o:tt>) => {
        Ty::TransformStream(Arc::new(t!($r, $i)), Arc::new(t!($r, $o)))
    };
    ($r:expr, TransformController<$inner:tt>) => {
        Ty::TransformController(Box::new(t!($r, $inner)))
    };
    // The two halves of whatever transform the receiver is, which is how one
    // line of table serves `TransformStream`, `TextDecoderStream` and
    // `TextEncoderStream` at once.
    ($r:expr, In) => { in_of($r) };
    ($r:expr, Out) => { out_of($r) };
    // The value or a promise of it. Only a callback's return position uses
    // this, and it is what lets one line accept a handler either way.
    ($r:expr, Await<$inner:tt>) => { Ty::Awaitable(Arc::new(t!($r, $inner))) };
    // `T | null`, which is not the same as `T | undefined`: `Headers.get`
    // answers the first and a missing property answers the second, and a
    // program can tell them apart.
    ($r:expr, Null<$inner:tt>) => {
        t!($r, $inner).opt_with(crate::ty::Nullish::NULL)
    };
    // A typed array at a named width, for the statics: `Int32Array.from`
    // answers an `Int32Array` and a static has no receiver to read the width
    // off, so the line spells it.
    ($r:expr, Prim<$p:ident>) => { Ty::TypedArray(crate::ty::Prim::$p) };
    // The bytes a socket reads into and writes from. A width is storage, so
    // there is one spelling here and `Prim` is what would grow.
    ($r:expr, Bytes) => { Ty::TypedArray(crate::ty::Prim::U8) };
    // The bytes themselves, with nothing said about how to read them, and the
    // view that says so one access at a time.
    ($r:expr, ArrayBuffer) => { Ty::ArrayBuffer };
    ($r:expr, SharedArrayBuffer) => { Ty::SharedArrayBuffer };
    ($r:expr, DataView) => { Ty::DataView };
    // Node's `Buffer`, which is a `Uint8Array` at run time and a surface of
    // its own to the type checker.
    ($r:expr, Buffer) => { Ty::TypedArray(crate::ty::Prim::U8B) };
    ($r:expr, BigInt) => { Ty::BigInt };
    ($r:expr, Symbol) => { Ty::Symbol };
    // What a value that came from outside the program is: the six shapes
    // `ty::unknown_members` names, narrowed by `typeof`, `Array.isArray` or a
    // comparison with `null`. `JSON.parse` is what answers one.
    ($r:expr, Unknown) => { Ty::Unknown };
    // The same cell where node's own declarations say `any`, so a member read
    // off it is checked where it is read rather than refused.
    ($r:expr, Any) => { Ty::Any };
    // An options bag read by the lowering rather than checked against a type.
    //
    // It is `unknown` because the checker has no type for "an object whose
    // keys this member names", shapes being interned per program and so
    // unspellable in a `'static` table. What checks the keys is the lowering,
    // which reads them off the literal or off the type of the value holding
    // them (`build/options.rs`) and refuses a name it does not know; what
    // this arm buys is that the declaration says so.
    ($r:expr, Opts) => { Ty::Unknown };
    // A field holding another record, named rather than spelled: a shape's id
    // is interning order, so there is no type to write until a program is
    // being checked. `record::ty` is what turns this into one, and it is only
    // resolved in both record fields and member signatures before checking
    // or lowering a call.
    ($r:expr, Rec<$n:ident>) => {
        Ty::Class(concat!("@rec ", stringify!($n)).into())
    };
    // The receiver itself, for a method that answers the thing it was called
    // on: `fill`, `set`, `sort`, `reverse`.
    ($r:expr, Self) => { $r.clone() };
    ($r:expr, Elem) => { elem_of($r) };
    ($r:expr, Key) => { key_of($r) };
    ($r:expr, Val) => { val_of($r) };
    ($r:expr, [$($inner:tt)+]) => { Ty::Array(Arc::new(t!($r, $($inner)+))) };
    // An object whose keys are not known, which is what node's own types call
    // a `Record`. Held as a map and offered as an object, so `process.env.HOME`
    // and `process.env[name]` are both the reads they look like.
    ($r:expr, Record<$v:tt>) => { Ty::Dict(Arc::new(t!($r, $v))) };
    ($r:expr, Map<$k:tt, $v:tt>) => {
        Ty::Map(Arc::new(t!($r, $k)), Arc::new(t!($r, $v)))
    };
    ($r:expr, Set<$inner:tt>) => { Ty::Set(Arc::new(t!($r, $inner))) };
    ($r:expr, Iter<$inner:tt>) => { Ty::Iter(Arc::new(t!($r, $inner))) };
    ($r:expr, AsyncGen<$inner:tt>) => { Ty::AsyncGen(Arc::new(t!($r, $inner))) };
    // A callback, which every array method that takes one needs.
    ($r:expr, Fn($($p:tt),*) -> $fr:tt) => {
        Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![$(t!($r, $p)),*], t!($r, $fr))))
    };
    ($r:expr, Tuple<$a:tt, $b:tt>) => { Ty::tuple(vec![t!($r, $a), t!($r, $b)]) };
    ($r:expr, Promise<$inner:tt>) => { Ty::Promise(Arc::new(t!($r, $inner))) };
    ($r:expr, Opt<$inner:tt>) => { t!($r, $inner).opt() };
    // What `.groups` answers: the named groups, or `undefined` where the
    // pattern declared none. Named here because `Opt<Record<Opt<Str>>>` is
    // three nested arguments and this takes one token tree.
    ($r:expr, Groups) => { Ty::Dict(Arc::new(Ty::Str.opt())).opt() };
    // A type spelled with angle brackets is more than one token, so the table
    // writes it parenthesised to keep it a single tree.
    ($r:expr, ($($inner:tt)+)) => { t!($r, $($inner)+) };
}

macro_rules! members {
    (@inferred _) => { true };
    (@inferred ($($inside:tt)*)) => { members!(@inferred $($inside)*) };
    (@inferred [$($inside:tt)*]) => { members!(@inferred $($inside)*) };
    (@inferred $first:tt $($rest:tt)+) => { members!(@inferred $first) || members!(@inferred $($rest)+) };
    (@inferred $other:tt) => { false };
    (@inferred) => { false };
    // The optional `from` clause, which most members do not have.
    (@from) => { None };
    (@from $p:ident) => { Some($p) };
    // And `hint`, which is `from` for the parameters rather than the result.
    // It comes first because a `path` fragment may not be followed by a bare
    // word, and one written after `from` would be exactly that.
    (@hint) => { None };
    (@hint $p:ident) => { Some($p) };
    (@value) => { None };
    (@value $p:path) => { Some($p) };
    // And `bag`, the options a member held as a value takes, by the name
    // `record::OPTIONS` declares them under.
    (@bag) => { None };
    (@bag $p:ident) => { Some(stringify!($p)) };
    ($(
        $module:literal {
            $(
                $(#[$meta:meta])*
                $kind:ident $name:ident ( $($ptype:tt),* ) -> $ret:tt
                    $(tuples [$($tuple:literal),*])? $(hint $hint:ident)? $(from $from:ident)? $(bag $bag:ident)? $(value $value:path)? = $lower:expr ;
            )*
        }
    )*) => {
        pub static MEMBERS: &[Member] = &[
            $($(
                $(#[$meta])*
                Member {
                    surface: $module,
                    name: bare(stringify!($name)),
                    params: |__r: &Ty| vec![$(t!(__r, $ptype)),*],
                    ret: |__r: &Ty| t!(__r, $ret),
                    return_inferred: members!(@inferred $ret),
                    min: min_of(stringify!($kind), &[$(stringify!($ptype)),*]),
                    is_variadic: is_variadic(stringify!($kind)),
                    is_rest: matches!(stringify!($kind).as_bytes(), b"rest"),
                    is_property: is_property(stringify!($kind)),
                    is_setter: is_setter(stringify!($kind)),
                    ret_from: members!(@from $($from)?),
                    params_from: members!(@hint $($hint)?),
                    tuple_args: &[$($($tuple),*)?],
                    bag: members!(@bag $($bag)?),
                    lower: $lower,
                    value: members!(@value $($value)?),
                },
            )*)*
        ];

        pub static SURFACES: &[&str] = &[$($module),*];
    };
}

/// The name as the program spells it. A member whose name is a Rust keyword is
/// written `r#type` in the table, and `stringify!` keeps the prefix.
const fn bare(name: &'static str) -> &'static str {
    let b = name.as_bytes();
    if b.len() > 2 && b[0] == b'r' && b[1] == b'#' {
        let (_, rest) = name.split_at(2);
        rest
    } else {
        name
    }
}

/// `fn` takes every parameter, `opt1`/`opt2` make that many required, and
/// `prop` is read rather than called.
///
/// The attributes a line carries reach the entry, so `#[cfg]` decides whether
/// a member is in the table at all. `os.constants.signals.SIGSTKFLT` is why:
/// it exists on Linux and not on Darwin, and a table that named it everywhere
/// would answer a number on a platform where node has no such property. They
/// used to be captured and dropped, which made writing one a silent no-op.
const fn is_property(kind: &str) -> bool {
    matches!(kind.as_bytes(), b"prop")
}

const fn is_variadic(kind: &str) -> bool {
    matches!(kind.as_bytes(), b"rest" | b"loose")
}

const fn is_setter(kind: &str) -> bool {
    matches!(kind.as_bytes(), b"set")
}

const fn min_of(kind: &str, params: &[&str]) -> usize {
    match kind.as_bytes() {
        b"rest" | b"loose" => 0,
        b"set" => 1,
        b"opt0" => 0,
        b"opt1" => 1,
        b"opt2" => 2,
        b"opt3" => 3,
        b"opt4" => 4,
        b"prop" => 0,
        _ => params.len(),
    }
}

use Arg::{At, AtOr, AtOrLen, Const, Given, Have, Ops, OpsOf, Recv, RecvWidth, RestFrom};
use Lit::Bool as B;
use Lit::F64 as F;
use Lit::Int as I;
use Lit::Str as S;
// The absent argument, for a member whose optional one means "every one of
// them" rather than a default value: `performance.clearMarks()` clears the
// lot and the runtime reads the null as saying so.
use Lit::Undef as U;

// Every surface under this directory, and one table per surface, written
// by `build.rs` from the listing: a new surface is a new file and nothing
// else. Nothing here depends on the order.
include!(concat!(env!("OUT_DIR"), "/api_registry.rs"));

/// The surfaces that can be imported. A type's methods and a global object's
/// statics live in the same table and are not among them.
pub static MODULES: &[&str] = &[
    "tsllvm:build",
    "assert",
    // `node:assert/strict` is `assert.strict`, a surface this table already
    // holds. `MODULE_ALIASES` is what maps the one to the other; the
    // specifier is here because this list is `module.builtinModules` and
    // node's carries it.
    "assert/strict",
    "async_hooks",
    // The WASI host, which is a class rather than a set of functions: what a
    // module needs is the arguments, the environment and the preopens, and
    // those are settled once by a constructor.
    "wasi",
    // `node:console` is the same surface as the global, plus the class. A
    // program that imports it gets the object it would have had anyway.
    "console",
    "buffer",
    "child_process",
    "crypto",
    "dgram",
    "dgram/promises",
    "diagnostics_channel",
    "dns",
    "dns/promises",
    "events",
    "fs",
    "fs/promises",
    "http",
    "http2",
    "https",
    "module",
    "net",
    "net/promises",
    "os",
    "path",
    // `path.posix`, under the specifier node also gives it. `node:path/win32`
    // is deliberately absent: there is no surface behind it, and aliasing it
    // to the posix one would answer POSIX separators to a program that asked
    // for Windows ones.
    "path/posix",
    "perf_hooks",
    "process",
    "querystring",
    "readline",
    "readline/promises",
    // Prefix-only, which `PREFIX_ONLY` is what says: node answers
    // `MODULE_NOT_FOUND` for the bare name, so `normalise` takes these only as
    // `node:sqlite` and `node:ffi`, and `node_modules` leaves both out of the
    // bare list.
    "ffi",
    "sqlite",
    "stream",
    // The promise half of `node:stream`, `lib/node/stream/promises.ts`.
    "stream/promises",
    // The drains, which are `lib/node/stream/consumers.ts` rather than a table.
    // Here as well as in `LIBRARIES` because this list is
    // `module.builtinModules` and node's carries it.
    "stream/consumers",
    // Every class the standard's stream layer has is already a global here, so
    // this specifier is the whole of what was missing. `MODULE_CLASSES` is
    // what says which, and the five node also exports and this compiler has
    // not built are named there so that importing one is refused by name.
    "stream/web",
    "string_decoder",
    // The callback half is a table and the promise half is TypeScript, which
    // is why only one of them is in `TABLES`. Both are here, because
    // `module.builtinModules` is this list and node's carries both.
    "timers",
    "timers/promises",
    "tls",
    "tty",
    "url",
    "util",
    // `util.types`, likewise.
    "util/types",
    "worker_threads",
    // Not one of node's. `ws` is the package every WebSocket program in node
    // imports its server from, node having none of its own, and what it
    // exports under that name is the surface `src/api/ws.rs` declares: a
    // program that writes `import { WebSocketServer } from "ws"` gets this
    // one rather than a resolution into `node_modules`. `WebSocket` comes out
    // of it too, which is the same global the standard gives.
    "ws",
    "zlib",
    // The `tsllvm:` namespace, which is this project's own rather than node's.
    // The prefix is part of the name here and not stripped on the way in:
    // `normalise` answers this for `tsllvm:tui` and nothing at all for `tui`,
    // so adding one of these takes no name off a program that has a file or a
    // package called that. node's half gets the bare spelling because node
    // gives it one.
    "tsllvm:tui",
    // raylib, split by what a program is doing rather than by raylib's own
    // file layout. These are the boundary and their names say so: doubles,
    // packed colours, `Float64Array` windows and `i64` handles, which is all a
    // table can spell.
    //
    // What a program imports is `tsllvm:raylib`, the TypeScript in `lib/@tsllvm/raylib/`,
    // where a texture is a class with a `draw` method and a colour is a class
    // that does not allocate. `tsllvm:raylib/raylib` is the same surface under
    // raylib's own C names, one function per entry point, so a raylib example
    // ports across without being rewritten. These eight are under both, and
    // they are reachable rather than hidden: a binding whose lower half a
    // program may not reach is one it cannot escape from when the upper half
    // turns out to be wrong.
    "tsllvm:raylib/raw/core",
    "tsllvm:raylib/raw/shapes",
    "tsllvm:raylib/raw/textures",
    "tsllvm:raylib/raw/text",
    "tsllvm:raylib/raw/models",
    "tsllvm:raylib/raw/audio",
    // rlgl, raylib's own OpenGL abstraction, and raygui, its immediate-mode UI.
    "tsllvm:raylib/raw/gl",
    "tsllvm:raylib/raw/gui",
    // The Web platform's own interfaces, as calls over a handle the page
    // holds, generated from the standard's WebIDL by
    // `runtime/browser/genidl.py`. What a program imports is `tsllvm:dom`,
    // the classes in `lib/@tsllvm/dom/`, where an `Element` is a class
    // holding one of those handles; this is the table underneath, reachable
    // for the reason the eight above it are.
    "tsllvm:dom/raw",
    // A map, a loop and a fold that run on every core. Not `node:` because
    // node has nothing like it: what it replaces there is `worker_threads`
    // plus a second file plus a message protocol per call site.
    "tsllvm:parallel",
    // Immutable object graphs shared between threads by reference rather
    // than copied: `publish` and `sharesPublishedGraphs`.
    "tsllvm:threads",
    // A pseudoterminal and a child on the far end of it, which node has no
    // surface for at all: a terminal pane in a TUI needs one, and
    // `child_process` cannot give a child a controlling terminal.
    "tsllvm:pty",
    "tsllvm:window/raw",
    "tsllvm:webgpu/raw",
    "tsllvm:canvas/raw",
    "tsllvm:audio/raw",
    "tsllvm:hardware/raw",
    // `node:fs`'s descriptor operations as promises, for `lib/node/fs.ts`
    // alone; `INTERNAL_NS` is what keeps a program from naming it.
    "tsllvm:internal/fd",
    // node's `process_wrap` and `uv` bindings, which `lib/node/child_process.ts`
    // and the `Socket` under a child's pipes are written over.
    "tsllvm:internal/process_wrap",
    "tsllvm:internal/pipe_wrap",
    "tsllvm:internal/tcp_wrap",
    "tsllvm:internal/http_parser",
    "tsllvm:internal/http2_session",
    "tsllvm:internal/quic",
    "tsllvm:internal/ws_upgrade",
    "tsllvm:internal/tls_wrap",
    "tsllvm:internal/uv",
    "tsllvm:webcodecs/raw",
    // postgres, over the protocol rather than over libpq. Not `node:` because
    // node has no such module and `sql` is nobody's name to take: a program
    // with a `./sql.ts` beside it keeps it.
    "tsllvm:sql",
];

/// Which classes each builtin module exports by name.
///
/// A class is neither a member that is called nor one that is read, so the
/// members table cannot say a module has one: `import { Console } from
/// "node:console"` binds a constructor the table names by its prototype
/// surface. Asking only whether that surface exists is a question about the
/// whole program rather than about this module, and it accepted
/// `import { Blob } from "node:fs"`, which node answers with a `SyntaxError`
/// and `tsc` rejects. A program this compiler accepts that `tsc` rejects is a
/// bug in the same way the reverse is.
///
/// Read off node 26 rather than guessed, by importing each module and asking
/// which of this compiler's surface names it answers a function for. Two
/// results are worth knowing: `Event`, `EventTarget` and `CustomEvent` are
/// globals there and `node:events` exports none of them, and `node:http` is
/// where `WebSocket`, `MessageEvent` and `CloseEvent` come from. A module with
/// no line here exports no class this compiler has.
///
/// `ws` is the one entry that is not node's, node having no WebSocket server;
/// its two are the package's own.
pub static MODULE_CLASSES: &[(&str, &[&str])] = &[
    ("async_hooks", &["AsyncLocalStorage", "AsyncResource"]),
    ("buffer", &["Blob", "Buffer", "File"]),
    ("console", &["Console"]),
    ("crypto", &["Hash", "Hmac", "KeyObject"]),
    ("dgram", &["Socket"]),
    ("fs", &["Dir", "Dirent", "FSWatcher", "ReadStream", "Stats", "WriteStream"]),
    // `tsllvm:internal/http`'s, which `lib/node/http.ts` re-exports: node
    // hangs the Web socket classes on `node:http`.
    ("http", &["CloseEvent", "MessageEvent", "WebSocket"]),
    ("ffi", &["DynamicLibrary"]),
    ("readline", &["Interface"]),
    // `Session` is node's third and this declares its surface without building
    // it, so the name binds and every member of it refuses by name.
    ("sqlite", &["DatabaseSync", "Session", "StatementSync"]),
    ("tsllvm:sql", &["SQL", "SQLConnection", "SQLStatement"]),
    ("readline/promises", &["Interface"]),
    ("string_decoder", &["StringDecoder"]),
    ("tty", &["ReadStream", "WriteStream"]),
    ("url", &["URL", "URLSearchParams"]),
    // The standard's stream layer, every class of which is a global here
    // already: the specifier was the whole of what was missing. The five with
    // no surface behind them are node's too and are listed for that reason,
    // so that importing one is refused by name rather than reported as
    // something node does not export.
    (
        "stream/web",
        &[
            "ByteLengthQueuingStrategy",
            "CompressionStream",
            "CountQueuingStrategy",
            "DecompressionStream",
            "ReadableByteStreamController",
            "ReadableStream",
            "ReadableStreamBYOBReader",
            "ReadableStreamBYOBRequest",
            "ReadableStreamDefaultController",
            "ReadableStreamDefaultReader",
            "TextDecoderStream",
            "TextEncoderStream",
            "TransformStream",
            "TransformStreamDefaultController",
            "WritableStream",
            "WritableStreamDefaultController",
            "WritableStreamDefaultWriter",
        ],
    ),
    ("util", &["TextDecoder", "TextEncoder"]),
    // `Worker` is the one with a constructor, and `MessagePort` is what
    // `parentPort` answers rather than something a program makes.
    // `MessageChannel` and `BroadcastChannel` are node's other two and have no
    // surface behind them yet; they are here so that importing one is refused
    // as a class this compiler has not built, which is true, rather than as a
    // name `node:worker_threads` does not export, which is a claim about node
    // and is false.
    (
        "worker_threads",
        &["BroadcastChannel", "MessageChannel", "MessagePort", "Worker"],
    ),
    ("wasi", &["WASI"]),
    ("ws", &["WebSocket", "WebSocketServer"]),
];

/// The types a builtin module exports that are not classes.
///
/// `tsc` finds them in `@types/node`, and the checker answers each by name
/// wherever one is written, so an import of one binds a spelling and nothing
/// else.
pub static MODULE_TYPES: &[(&str, &[&str])] = &[
    ("stream/web", &["ReadableStreamReadDoneResult", "ReadableStreamReadResult", "ReadableStreamReadValueResult"]),
    // A class in node and not one it exports: `fs.BigIntStats` is
    // `undefined` there, so the name is a type and never a value.
    ("fs", &["BigIntStats"]),
    // The same: node has the class and its typings name it, and the module
    // exports neither a constructor nor the name.
    ("perf_hooks", &["IntervalHistogram"]),
    // The records a module's calls answer, under the names node's typings
    // give them.
    ("dgram", &["RemoteInfo"]),
    ("dns", &["LookupAddress"]),
    ("dns/promises", &["LookupAddress"]),
];

/// Whether a builtin module exports this type by name.
pub fn module_type(module: &str, name: &str) -> bool {
    MODULE_TYPES.iter().any(|(m, names)| *m == module && names.contains(&name))
}

/// Whether a builtin module exports this class by name.
pub fn module_class(module: &str, name: &str) -> bool {
    MODULE_CLASSES
        .iter()
        .any(|(m, cs)| *m == module && cs.contains(&name))
}

/// The implemented binding behind a named builtin export.
#[derive(Clone, Copy)]
pub enum ModuleExport {
    Class,
    Namespace(&'static str),
    Member,
}

/// The surface a member of a module or of a namespace inside one is, where it
/// is a namespace itself.
///
/// `util.types` is written under its dotted path, and `fs.promises` is the
/// module `fs/promises`, which node hangs on the parent under that name for
/// each of the four that have one.
///
/// A name with nothing at it and a surface under it is one too:
/// `module.constants` holds `compileCacheStatus` and no member of its own, and
/// is spelled out of the name of what it holds.
pub fn nested_surface(base: &str, name: &str) -> Option<&'static str> {
    let dotted = format!("{base}.{name}");
    surface_name(&dotted)
        .or_else(|| (name == "promises").then(|| surface_name(&format!("{base}/promises"))).flatten())
        .or_else(|| {
            // Not a class, whose `prototype` is a surface under its name and
            // which is a value in its own right.
            if surface_name(&format!("{dotted}.prototype")).is_some() {
                return None;
            }
            surfaces()
                .iter()
                .find(|held| held.len() > dotted.len() && held.starts_with(&dotted) && held.as_bytes()[dotted.len()] == b'.')
                .map(|held| &held[..dotted.len()])
        })
}

/// Resolve named builtin exports once for import binding and dependency discovery.
/// TTY's two stream classes intentionally use the same implemented surface.
pub fn module_export<'a>(module: &str, name: &'a str) -> Option<(&'a str, ModuleExport)> {
    let name = if module == "tty" && name == "ReadStream" { "WriteStream" } else { name };
    let kind = if let Some(nested) = nested_surface(module, name) {
        ModuleExport::Namespace(nested)
    } else if module_class(module, name)
        && (has_surface(&format!("{name}.prototype"))
            || constructor_only(name)
            || builtin_type(module, name).is_some())
    {
        ModuleExport::Class
    } else if callable(module, name).is_some() || property(module, name).is_some() {
        ModuleExport::Member
    } else { return None };
    Some((name, kind))
}

/// Whether a builtin module has `name` among its exports, as a value or a
/// type, built or declared and not built: what an `export *` from it carries.
pub fn module_has(module: &str, name: &str) -> bool {
    module_export(module, name).is_some() || module_type(module, name) || module_class(module, name)
}

/// The classes whose whole surface is the constructor.
///
/// `new X(...)` is an arm in `tc_new` and in `new_expr` rather than a member,
/// and what these two answer is a `TransformStream`, whose surface carries
/// everything that may then be asked of one. So there is no
/// `CompressionStream.prototype` for `has_surface` to find, and without this
/// the import would read as a class node exports and this compiler has not
/// built.
pub static CONSTRUCTOR_ONLY: &[&str] = &["CompressionStream", "DecompressionStream"];

/// Whether a class is one of those, which an import has to ask because the
/// question it would otherwise ask is about a prototype surface.
pub fn constructor_only(name: &str) -> bool {
    CONSTRUCTOR_ONLY.contains(&name)
}

/// A builtin module that does export it, for the error that names one which
/// does not. The first, which is enough to point at: two modules exporting the
/// same class export the same class.
pub fn module_with_class(name: &str) -> Option<&'static str> {
    MODULE_CLASSES
        .iter()
        .find(|(_, cs)| cs.contains(&name))
        .map(|(m, _)| *m)
}

/// A library under this module's own name, for the error a program written
/// against the wrong half of a namespace gets.
///
/// `tsllvm:tui` is the terminal
/// and `tsllvm:tui/widgets` is the widget layer, and every class is in the
/// second.
pub fn library_under(module: &str) -> Option<String> {
    libs::library_under(module)
}

pub fn all() -> impl Iterator<Item = &'static Member> {
    TABLES.iter().flat_map(|t| t.iter())
}

/// Which half of a surface a name is being asked about.
///
/// A getter and a setter share a name, so this cannot be left out: an index
/// keyed on the pair alone answers whichever the table happens to list first,
/// which is the bug `setter_on` exists to avoid.
#[derive(PartialEq, Eq, Hash, Clone, Copy)]
enum Half {
    Callable,
    Property,
    Setter,
}

fn half_of(m: &Member) -> Half {
    if m.is_setter {
        Half::Setter
    } else if m.is_property {
        Half::Property
    } else {
        Half::Callable
    }
}

/// The table by name, built once.
///
/// Six hundred members and a linear scan per lookup, with two string compares
/// each. Every method call in the program does one in the checker, one in the
/// representation pass and one in the builder, so this was the front end's
/// largest single cost that was not parsing.
fn index() -> &'static rustc_hash::FxHashMap<(&'static str, &'static str, Half), &'static Member> {
    static IDX: std::sync::OnceLock<
        rustc_hash::FxHashMap<(&'static str, &'static str, Half), &'static Member>,
    > = std::sync::OnceLock::new();
    IDX.get_or_init(|| {
        let mut m = rustc_hash::FxHashMap::default();
        for x in all() {
            // First wins, which is what `find` did.
            m.entry((x.surface, x.name, half_of(x))).or_insert(x);
        }
        m
    })
}

/// The table by name alone, in table order.
///
/// `find` answers whichever half the table lists first, which is not the same
/// question `method` and `setter_on` ask: a getter and its setter share a name
/// and a surface may list them either way round.
fn first_index() -> &'static rustc_hash::FxHashMap<(&'static str, &'static str), &'static Member> {
    static IDX: std::sync::OnceLock<
        rustc_hash::FxHashMap<(&'static str, &'static str), &'static Member>,
    > = std::sync::OnceLock::new();
    IDX.get_or_init(|| {
        let mut m = rustc_hash::FxHashMap::default();
        for x in all() {
            m.entry((x.surface, x.name)).or_insert(x);
        }
        m
    })
}

fn surfaces() -> &'static rustc_hash::FxHashSet<&'static str> {
    static S: std::sync::OnceLock<rustc_hash::FxHashSet<&'static str>> =
        std::sync::OnceLock::new();
    S.get_or_init(|| all().map(|m| m.surface).collect())
}

/// The table's name for a receiver's surface, where it has one.
///
/// A type absent here has no methods the table names, and its call falls
/// through to whatever `method_on` does with it: the iterator, generator,
/// promise and group surfaces are still arms there. `AbortSignal` is half and
/// half: the table holds its listener, because an event's listener signature
/// is looked up by surface, and `aborted`, `reason` and `throwIfAborted` are
/// still arms.
/// The representation a member's helper actually takes and answers, by call
/// argument position, from the one table that declares it.
///
/// The reprs used to be assumed: every argument was widened to a double and
/// every result read back as one, whatever the helper's own signature said.
/// Where the helper took an `i64` that is a conversion each way around a value
/// that was already an integer, and the pair does not fold because
/// `i64 -> double -> i64` is lossy above 2^53 and the optimiser has to assume
/// it might be. On a walk of four hundred thousand lines that was two
/// milliseconds of arithmetic wrapped around three of searching.
///
/// Reading it from `src/rt` rather than listing members here is what keeps the
/// two from disagreeing, which is the same reason the arity comes from there.
pub fn rt_arg_reprs(
    spec: &'static [Arg],
    sig: &'static crate::rt::Rt,
    n: usize,
) -> Vec<crate::ty::Repr> {
    let mut out = vec![crate::ty::Repr::F64; n];
    for (k, a) in spec.iter().enumerate() {
        let (Arg::At(i) | Arg::AtOr(i, _)) = a else { continue };
        if *i >= n {
            continue;
        }
        if let Some(r) = sig.params.get(k).and_then(|t| repr_of_c(t)) {
            out[*i] = r;
        }
    }
    out
}

/// The same for the result.
pub fn rt_ret_repr(sig: &'static crate::rt::Rt) -> crate::ty::Repr {
    repr_of_c(sig.ret).unwrap_or(crate::ty::Repr::F64)
}

fn repr_of_c(t: &str) -> Option<crate::ty::Repr> {
    match t {
        // Only `i64`. An `i32` or an `i1` is a flag or a boolean, which is not
        // how a `number` is held, and `table_args` already converts those.
        "i64" => Some(crate::ty::Repr::Int),
        "double" => Some(crate::ty::Repr::F64),
        _ => None,
    }
}

/// The reprs a member's helper takes and answers, where it has one.
pub fn member_reprs(
    m: &Member,
    n: usize,
) -> Option<(Vec<crate::ty::Repr>, crate::ty::Repr)> {
    let Lower::Rt(name, spec) = m.lower else { return None };
    let sig = crate::rt::find(name)?;
    Some((rt_arg_reprs(spec, sig, n), rt_ret_repr(sig)))
}

/// `net.Socket` and the rest: a builtin type named through the module that
/// exports it.
///
/// The surface is the pair spelled out, so `net` and `Socket` find
/// `net.Socket.prototype` and nothing else can be reached by accident. A type
/// whose surface is not qualified that way, which is every one that predates
/// two modules wanting the same name, is not reachable here yet and is an
/// error naming the pair rather than a guess at which module meant it.
pub fn builtin_type(module: &str, name: &str) -> Option<crate::ty::Ty> {
    let want = format!("{module}.{name}.prototype");
    crate::ty::BUILTINS
        .iter()
        .find(|b| b.surface == Some(want.as_str()))
        .map(|b| b.ty.clone())
}

/// The sentence a receiver's own surface answers for a member it declares and
/// has not built.
///
/// The lookup for a shape, a regexp, a function or a boolean ends in "has no
/// method", which names the member and says nothing about why. Where the table
/// has a line for it, that line is the better answer: a `Refused` carries a
/// sentence somebody wrote about why it will not be built, and this is the
/// only way a program ever sees it. Without this, twenty-seven declarations
/// were unreachable and the ledger counted them as members nobody had made a
/// decision about.
pub fn receiver_refusal(recv: &Ty, prop: &str) -> Option<String> {
    let surface = prototype_surface(recv)?;
    find(surface, prop)?.lower.unbuilt(surface, prop)
}

/// `surface_of`, plus the four whose values do not carry a builtin row.
///
/// Separate from `surface_of` because that one also decides which event names
/// a receiver has, and a shape does not have events: widening it there would
/// send every object literal through the listener path.
fn prototype_surface(t: &Ty) -> Option<&'static str> {
    match t.inner() {
        Ty::Shape(_) => Some("Object.prototype"),
        Ty::RegExp | Ty::Regex => Some("RegExp.prototype"),
        Ty::Fn(_) => Some("Function.prototype"),
        Ty::Bool | Ty::BoolLit(_) => Some("Boolean.prototype"),
        _ => surface_of(t),
    }
}

/// What `postMessage` on this end of a port takes.
///
/// Both ends carry the pair, so a member's signature can read it: a
/// signature is `(self.params)(recv)` and this is the receiver's own half.
/// A receiver that is neither has nothing pairing it: `Ty::UNPAIRED`.
pub fn sends_of(recv: &Ty) -> Ty {
    match recv.inner() {
        Ty::Worker(to, _) | Ty::MessagePort(to, _) => (**to).clone(),
        _ => Ty::UNPAIRED,
    }
}

/// The other half: what this end's `message` listener is handed.
pub fn sent_to(recv: &Ty) -> Ty {
    match recv.inner() {
        Ty::Worker(_, from) | Ty::MessagePort(_, from) => (**from).clone(),
        _ => Ty::UNPAIRED,
    }
}

/// One end of a channel, as a port.
///
/// `port1` sends what the channel's first half carries and hears the second;
/// `port2` is that swapped. Both are the receiver's own pair read two ways,
/// which is why a channel carries one rather than each port carrying its own.
pub fn channel_end(recv: &Ty, which: usize) -> Ty {
    let (a, b) = match recv.inner() {
        Ty::MessageChannel(a, b) => ((**a).clone(), (**b).clone()),
        _ => (Ty::UNPAIRED, Ty::UNPAIRED),
    };
    if which == 0 { Ty::message_port(a, b) } else { Ty::message_port(b, a) }
}

pub fn surface_of(t: &Ty) -> Option<&'static str> {
    // A builtin object's surface comes from the one row that also holds
    // its counting pair, so the two cannot name different types.
    if let Some(x) = crate::ty::builtin(t.inner()) {
        return x.surface;
    }
    match t.inner() {
        // One surface for every width, which is what the specification has:
        // `%TypedArray%.prototype` is a single object and each width's own
        // prototype inherits from it. `Self` and `Elem` in `t!` are what make
        // one line serve all of them, so `slice` on a `Float64Array` answers a
        // `Float64Array` from the line that also serves `Uint8Array`.
        Ty::TypedArray(_) => Some("TypedArray.prototype"),
        // A literal type is a string in every machine sense and the receiver
        // has been through `widen_lits` before it arrives here, so this covers
        // those too.
        Ty::Str => Some("String.prototype"),
        // A set of numeric literal types has every method a `number` has, so
        // it reaches the same surface: what the set says is which values a
        // program may write, not what may be asked of one.
        Ty::Num | Ty::NumSet(_) => Some("Number.prototype"),
        // A `boolean` is one machine bit and has no wrapper object, and its
        // two members are the bit and the two words for it. `prototype_surface`
        // knew this and the lookup did not, so `true.toString()` was refused as
        // a member `boolean` has not got.
        Ty::Bool | Ty::BoolLit(_) => Some("Boolean.prototype"),
        Ty::Array(_) => Some("Array.prototype"),
        Ty::Map(..) => Some("Map.prototype"),
        Ty::AsyncLocalStorage(_) => Some("AsyncLocalStorage.prototype"),
        Ty::Worker(..) => Some("Worker.prototype"),
        Ty::MessageChannel(..) => Some("MessageChannel.prototype"),
        Ty::MessagePort(..) => Some("MessagePort.prototype"),
        Ty::PortEvent(_) => Some("MessageEvent.prototype"),
        Ty::Set(_) => Some("Set.prototype"),
        // The iterator helpers. `next` is not one of them and is not in that
        // table: it is the one member of an iterator that is a step rather
        // than a stage, and `build/call.rs` lowers it beside a generator's.
        Ty::Iter(_) => Some("Iterator.prototype"),
        // `then`, `catch` and `finally`, which the table names now: they used
        // to be an arm of the receiver match in `build/call.rs` and the doc
        // above said so.
        Ty::Promise(_) => Some("Promise.prototype"),
        // A statement, whose row type is what the parameter carries and what
        // `Row` in the table projects back out.
        Ty::Statement(_) => Some("StatementSync.prototype"),
        Ty::PgStatement(_) => Some("SQLStatement.prototype"),
        Ty::ReadableStream(_) => Some("ReadableStream.prototype"),
        Ty::StreamReader(_) => Some("ReadableStreamDefaultReader.prototype"),
        Ty::StreamController(_) => Some("ReadableStreamDefaultController.prototype"),
        Ty::WritableStream(_) => Some("WritableStream.prototype"),
        Ty::StreamWriter(_) => Some("WritableStreamDefaultWriter.prototype"),
        Ty::TransformStream(..) => Some("TransformStream.prototype"),
        Ty::TransformController(_) => Some("TransformStreamDefaultController.prototype"),
        _ => None,
    }
}

/// A property read off a receiver, such as `stats.size`.
///
/// The same table the methods come from, so a value's fields and its methods
/// cannot disagree about which type they belong to. `Stats` is the surface
/// this exists for: fourteen numbers that would otherwise be fourteen
/// hand-written arms in two files.
pub fn property_on(recv: &Ty, name: &str) -> Option<&'static Member> {
    on_surface(recv, name, Half::Property)
}

/// The write half of a property, where the surface has one.
///
/// A getter and a setter share a name, so this cannot go through `find`: that
/// answers whichever of the two the table happens to list first.
pub fn setter_on(recv: &Ty, name: &str) -> Option<&'static Member> {
    on_surface(recv, name, Half::Setter)
}

/// The table's own `'static` spelling of a surface, where it has one.
///
/// A nested namespace is reached by joining names the source wrote, which is
/// an owned `String`, and `Dep::Builtin` carries a `&'static str`. The table
/// already holds every surface name for the life of the program, so this hands
/// one back rather than leaking a second copy.
pub fn surface_name(name: &str) -> Option<&'static str> {
    surfaces().get(name).copied()
}

/// The name, where it is a namespace holding surfaces rather than a surface.
///
/// `Temporal` is the one this exists for: the table has `Temporal.Now` and the
/// eight classes under it and nothing at `Temporal` itself, so a walk looking
/// for a surface of that name finds none and every member under it reads as a
/// type used as a value. `Math` and `JSON` are surfaces in their own right and
/// answer `None` here, which is what keeps them on the path they already take.
pub fn namespace_root(name: &str) -> Option<&'static str> {
    if surfaces().contains(name) {
        return None;
    }
    surfaces()
        .iter()
        .find(|s| s.len() > name.len() && s.as_bytes()[name.len()] == b'.' && s.starts_with(name))
        .map(|s| &s[..name.len()])
}

/// Whether the table names this surface at all.
///
/// A constructor is not a member, so `new WeakMap()` cannot be looked up by
/// name. What the table can still say is that the type is one it knows about
/// and has not built, which is a better answer than not knowing the name.
pub fn has_surface(name: &str) -> bool {
    // The nested half is `util.types` under `util`, tested without building
    // the `"util."` this used to allocate on every call.
    surfaces().contains(name)
        || surfaces().iter().any(|s| {
            s.len() > name.len() && s.as_bytes()[name.len()] == b'.' && s.starts_with(name)
        })
}

/// A module member that is called rather than read.
pub fn callable(module: &str, name: &str) -> Option<Sig> {
    let m = find(module, name)?;
    if m.is_property {
        return None;
    }
    Some(m.sig(&Ty::Void))
}

/// A module member that is read rather than called, such as `process.argv`.
pub fn property(module: &str, name: &str) -> Option<Ty> {
    let m = find(module, name)?;
    if !m.is_property {
        return None;
    }
    Some((m.ret)(&Ty::Void))
}

pub fn numeric_constant(object: &str, name: &str) -> Option<f64> {
    Some(match (object, name) {
        ("Math", "PI") => std::f64::consts::PI,
        ("Math", "E") => std::f64::consts::E,
        ("Math", "LN2") => std::f64::consts::LN_2,
        ("Math", "LN10") => std::f64::consts::LN_10,
        ("Math", "LOG2E") => std::f64::consts::LOG2_E,
        ("Math", "LOG10E") => std::f64::consts::LOG10_E,
        ("Math", "SQRT2") => std::f64::consts::SQRT_2,
        ("Math", "SQRT1_2") => std::f64::consts::FRAC_1_SQRT_2,
        // 2^53 - 1: the largest integer a double represents exactly.
        ("Number", "MAX_SAFE_INTEGER") => 9007199254740991.0,
        ("Number", "MIN_SAFE_INTEGER") => -9007199254740991.0,
        ("Number", "MAX_VALUE") => f64::MAX,
        ("Number", "MIN_VALUE") => 5e-324,
        ("Number", "EPSILON") => f64::EPSILON,
        ("Number", "POSITIVE_INFINITY") => f64::INFINITY,
        ("Number", "NEGATIVE_INFINITY") => f64::NEG_INFINITY,
        ("Number", "NaN") => f64::NAN,
        _ => return None,
    })
}

/// The member a method call names, where the table has it.
/// The surface a receiver has of its own, ahead of the one it shares.
///
/// `Uint8Array.prototype` inherits from `%TypedArray%.prototype` in the
/// specification, and the ES2026 base64 and hex pairs are why that structure
/// has to survive here: they are `Uint8Array`'s and not every width's, so
/// declaring them on the shared surface would accept
/// `new Float64Array(2).toHex()`, which `tsc` rejects. A program this compiler
/// accepts that `tsc` rejects is a bug in the same way the reverse is.
fn own_surfaces_of(t: &Ty) -> &'static [&'static str] {
    match t.inner() {
        Ty::TypedArray(crate::ty::Prim::U8) => &["Uint8Array.prototype"],
        Ty::TypedArray(crate::ty::Prim::U8B) => &["Buffer.prototype"],
        // The `BigInt64Array` pair shadows every shared member that takes or
        // answers an element. Those are shaped for a `number` and would hand
        // the runtime a double where the value is a counted pointer, which is
        // IR that verifies and then reads the wrong eight bytes.
        Ty::TypedArray(p) if p.is_big() => &["BigIntArray.prototype"],
        // The four event subclasses, each of which is an `Event` as well:
        // `type` is declared once and `code` is a `CloseEvent`'s alone, which
        // is the same structure the typed array widths have.
        Ty::MessageEvent | Ty::PortEvent(_) => &["MessageEvent.prototype"],
        Ty::CloseEvent => &["CloseEvent.prototype"],
        Ty::ErrorEvent => &["ErrorEvent.prototype"],
        Ty::CustomEvent => &["CustomEvent.prototype"],
        Ty::MatchResult => &["RegExpMatchArray.prototype"],
        Ty::TemplateStrings => &["TemplateStringsArray.prototype"],
        // A function value's own surface. `surface_of` has no arm for one, a
        // closure carrying no builtin row, so `prototype_surface` is where it
        // was said and only a property read went through that: `f.call` and
        // `f.apply` reported that a `(number, number) => number` has no
        // method of either name.
        Ty::Fn(_) => &["Function.prototype"],
        _ => &[],
    }
}

/// What a surface inherits, nearest first, named rather than typed.
///
/// Node's `Buffer` inherits from `Uint8Array`, which inherits from
/// `%TypedArray%`, and each level has members the one below does not:
/// `readUInt32BE` is a `Buffer`'s, `toBase64` is a `Uint8Array`'s, and
/// `subarray` is shared. The four event subclasses are the same structure, and
/// so is a `RegExpMatchArray`, an array of strings with three properties more.
///
/// A receiver's type used to carry the chain and a surface's name used to
/// carry one level of it, so the two answered different questions: `buf.fill`
/// resolved on `%TypedArray%.prototype` while `surface_has("Buffer.prototype",
/// "fill")` said no. `@types/node` merging into `interface Buffer` therefore
/// read as thirty-seven members declared with nothing giving them a body, and
/// `"fill" in Buffer.prototype` folded to `false` for a member that is there,
/// which is a wrong answer rather than an error.
fn inherited(surface: &str) -> &'static [&'static str] {
    match surface {
        "Buffer.prototype" => &["Uint8Array.prototype", "TypedArray.prototype"],
        "Uint8Array.prototype" => &["TypedArray.prototype"],
        "MessageEvent.prototype" | "CloseEvent.prototype" | "ErrorEvent.prototype"
        | "CustomEvent.prototype" => &["Event.prototype"],
        "RegExpMatchArray.prototype" | "TemplateStringsArray.prototype" => &["Array.prototype"],
        _ => &[],
    }
}

/// The member a lookup finds, its own surface before the one it inherits.
fn on_surface(recv: &Ty, name: &str, half: Half) -> Option<&'static Member> {
    for s in own_surfaces_of(recv) {
        for s in std::iter::once(s).chain(inherited(s)) {
            if let Some(m) = index().get(&(*s, name, half)) {
                return Some(m);
            }
        }
    }
    let s = surface_of(recv)?;
    index().get(&(s, name, half)).copied()
}

/// The type an inherited member is called on, where that is another type.
///
/// A `RegExpMatchArray` is called as the `string[]` it is, word for word, for
/// every member that is an array's, so `slice` answers an array and `map` is
/// the array's own loop.
pub fn inherited_receiver(recv: &Ty, name: &str) -> Option<Ty> {
    let surface = match recv.inner() {
        Ty::MatchResult => "RegExpMatchArray.prototype",
        Ty::TemplateStrings => "TemplateStringsArray.prototype",
        _ => return None,
    };
    let own = |half| index().contains_key(&(surface, name, half));
    (!own(Half::Callable) && !own(Half::Property)).then(|| Ty::Array(Arc::new(Ty::Str)))
}

pub fn method(recv: &Ty, name: &str) -> Option<&'static Member> {
    if matches!(recv.inner(), Ty::Tuple(_)) && name == "join" {
        return on_surface(&Ty::Array(Arc::new(Ty::Unknown)), name, Half::Callable);
    }
    on_surface(recv, name, Half::Callable)
}

/// Fallback to built `Object.prototype` methods (`hasOwnProperty`,
/// `propertyIsEnumerable`, `toString`, `valueOf`) after a receiver's own
/// surface, fields, and class methods have been checked.
pub fn object_proto_method(recv: &Ty, name: &str) -> Option<&'static Member> {
    if matches!(
        recv.inner(),
        Ty::Null | Ty::Undef | Ty::Void | Ty::Never | Ty::Error | Ty::Any | Ty::Unknown | Ty::Module(_)
    ) {
        return None;
    }
    let m = index().get(&("Object.prototype", name, Half::Callable)).copied()?;
    if matches!(m.lower, Lower::Todo | Lower::Refused(_)) {
        return None;
    }
    Some(m)
}

/// Every surface a receiver reaches, its own before the one it inherits.
///
/// The lookup order `on_surface` walks, handed out rather than walked, because
/// a member a *program* declared is not in this table and has to be looked for
/// under the same names in the same order. `Uint8Array` reaching
/// `Uint8Array.prototype` before `TypedArray.prototype` is the property that
/// matters: an extension on the narrower one wins, the way a built member on
/// it already does.
pub fn surfaces_for(recv: &Ty) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for s in own_surfaces_of(recv).iter().flat_map(|s| std::iter::once(s).chain(inherited(s))) {
        if !out.contains(s) {
            out.push(s);
        }
    }
    if let Some(s) = surface_of(recv)
        && !out.contains(&s)
    {
        out.push(s);
    }
    out
}

/// The surface a `declare global { interface X { ... } }` extends, or `None`
/// where `X` is a name the program is declaring for itself.
///
/// Two spellings, both `lib.d.ts`'s. `interface Array<T>` is the instance
/// surface and `interface ArrayConstructor` is the static one, which is how
/// TypeScript separates `[].map` from `Array.from`. A name matching neither is
/// an ordinary global interface and keeps meaning what it means today.
pub fn extended_surface(name: &str) -> Option<&'static str> {
    let proto = format!("{name}.prototype");
    if let Some(s) = surface_name(&proto) {
        return Some(s);
    }
    let stem = name.strip_suffix("Constructor")?;
    surface_name(stem)
}

/// Whether a witness can carry this member.
///
/// A value satisfies a structural type by having its methods, and what crosses
/// is an object holding one closure per method. The code behind each is a
/// thunk the emitter writes, which it can do for a member that lowers to a
/// runtime call whose arguments the table fills from the receiver and what
/// the witness was handed: each in place, a default for one left off, or a
/// constant. A lowering that is control flow, or one that reads the call's
/// syntax, is refused where the value is assigned rather than left to fail at
/// the link.
pub fn thunkable(m: &Member) -> bool {
    let Lower::Rt(_, args) = m.lower else { return false };
    !m.is_variadic
        && args.iter().all(|a| matches!(a, Arg::Recv | Arg::At(_) | Arg::AtOr(..) | Arg::Const(_) | Arg::Have(_)))
}

pub fn find(module: &str, name: &str) -> Option<&'static Member> {
    first_index().get(&(module, name)).copied()
}

/// The write half of a property on a named surface.
///
/// `setter_on` asks the same question of a receiver's type, and a module has
/// no value to have a type: `process.exitCode = 2` names a surface directly.
pub fn setter(surface: &str, name: &str) -> Option<&'static Member> {
    index().get(&(surface, name, Half::Setter)).copied()
}

/// What `typeof <name>` answers for a global, where the answer is the same in
/// every program this compiler builds.
///
/// The values are node 26's own, read from it rather than assumed, because the
/// contract is that the observable result is node's. They are what lets a
/// cross-runtime program be resolved at compile time: `typeof window` is
/// `"undefined"` here and in node, so the browser branch is dead and the
/// loader never reads what it imports.
///
/// Deliberately absent, and each for a reason:
///
/// - `navigator` and `fetch`, which node has and this does not fully, so an
///   answer either way is a claim this compiler cannot keep.
/// - `module`, `require`, `__dirname` and `__filename`, whose answer depends on
///   whether the file is a module or a script rather than on the runtime.
///
/// `src/loader.rs` reads this to decide which arm of a runtime check is dead.
/// Adding a name here therefore changes what is compiled, not only what
/// `typeof` says, so a name belongs here only when its answer cannot vary.
pub fn global_typeof(name: &str) -> Option<&'static str> {
    // The runtime keys the WinterCG proposal names, which is the same list a
    // package's `exports` conditions are keyed on and the one `std-env`
    // detects. This compiler is none of them but node.
    const TABLE: &[(&str, &str)] = &[
        ("globalThis", "object"),
        ("Tsllvm", "object"),
        ("process", "object"),
        ("global", "object"),
        ("Bun", "undefined"),
        ("Deno", "undefined"),
        ("EdgeRuntime", "undefined"),
        ("Netlify", "undefined"),
        ("fastly", "undefined"),
        ("WorkerGlobalScope", "undefined"),
        ("importScripts", "undefined"),
        ("window", "undefined"),
        ("document", "undefined"),
        ("self", "undefined"),
        ("location", "undefined"),
        // Browser DOM classes absent in a non-browser runtime (matching Node),
        // folded so `globalThis.HTMLCanvasElement && x instanceof HTMLCanvasElement`
        // kills the dead browser branch at compile time.
        ("HTMLCanvasElement", "undefined"),
        ("HTMLImageElement", "undefined"),
        ("HTMLVideoElement", "undefined"),
        ("SVGImageElement", "undefined"),
        ("HTMLElement", "undefined"),
        ("Element", "undefined"),
        ("Node", "undefined"),
        ("Image", "undefined"),
        ("DOMParser", "undefined"),
        ("WebGLRenderingContext", "undefined"),
        ("WebGL2RenderingContext", "undefined"),
        ("FileReader", "undefined"),
        // Platform globals present in this runtime.
        ("OffscreenCanvas", "function"),
        ("ImageBitmap", "function"),
        ("VideoFrame", "function"),
        ("AudioData", "function"),
        ("GPUDevice", "function"),
        ("GPUAdapter", "function"),
        ("WebAssembly", "object"),
    ];
    TABLE.iter().find(|(n, _)| *n == name).map(|(_, t)| *t)
}

/// Whether `name`, called on a value of type `answer`, answers the receiver
/// itself.
///
/// What it buys is a hint. A method's receiver is typed before the member is
/// looked up -- it has to be, the lookup is keyed on its type -- so nothing
/// flows into it from the position the call is in. For a method that answers
/// the receiver that is exactly wrong: `const xs: number[] = new Array(n).fill(0)`
/// refused, because `new Array(n)` was typed with nothing in hand and cannot
/// tell what it holds, while the annotation saying so was two tokens away.
///
/// The question is asked of the surface the position names, because a name
/// alone decides nothing: a typed array's `map` answers its receiver and an
/// array's answers another array, so a `string[]` wanted from `.map` says
/// nothing about what it was called on. The probe is a type no signature
/// mentions, so a member that answers it is answering its receiver and
/// nothing else could be.
pub fn returns_self(answer: &Ty, name: &str) -> bool {
    method(answer, name).is_some_and(|m| (m.ret)(&Ty::Blob) == Ty::Blob)
}

/// Whether a surface this compiler declares has a working member by that name.
///
/// `"trimStart" in String.prototype` is how a polyfill asks, and it is the
/// same question `global_typeof` answers for a name on the global object. The
/// answer comes from the one table, so what the fold claims and what a call to
/// the member would do cannot disagree.
///
/// `None` for a surface not declared here, which leaves the branch to be
/// walked. A member declared and not built answers `false`, which is the
/// truthful reading: the program cannot call it either.
pub fn surface_has(surface: &str, name: &str) -> Option<bool> {
    if !surfaces().contains(surface) {
        return None;
    }
    let built = |s: &str| find(s, name).is_some_and(|m| m.lower.unbuilt(s, name).is_none());
    Some(std::iter::once(surface).chain(inherited(surface).iter().copied()).any(built))
}

/// `node:fs` and `fs` name the same module; anything else is not one we have.
///
/// A `tsllvm:` name is the exception and is deliberately not symmetrical. node
/// resolves `fs` as well as `node:fs`, so this compiler must too, and that is
/// an obligation node's own history created. Nothing obliges the same of a
/// namespace this project invented, and taking the bare `tui` would quietly
/// shadow whatever a program had at `./tui.ts` or in `node_modules`. So the
/// prefix is required, which is also what makes the namespace safe to grow.
/// Packages of another compiler's whose contract a surface of this project's
/// own implements, so a program written against one compiles here unchanged:
/// the import resolves to ours ahead of whatever `node_modules` holds, which
/// for these is the Node.js fallback the package ships.
const PACKAGE_REPLACEMENTS: &[(&str, &str)] = &[("@scriptc/threads", "tsllvm:threads")];

pub fn normalise(spec: &str) -> Option<&'static str> {
    if let Some((_, ours)) = PACKAGE_REPLACEMENTS.iter().find(|(theirs, _)| *theirs == spec) {
        return MODULES.iter().find(|m| *m == ours).copied();
    }
    if let Some(name) = spec.strip_prefix(TSLLVM_NS) {
        return MODULES
            .iter()
            .find(|m| m.strip_prefix(TSLLVM_NS) == Some(name))
            .copied();
    }
    let bare = spec.trim_start_matches("node:");
    // Before the list, because a name in both has to answer the surface: the
    // specifier is in `MODULES` for `module.builtinModules` and the members
    // are under the dotted name.
    if let Some((_, surface)) = MODULE_ALIASES.iter().find(|(m, _)| *m == bare) {
        return Some(surface);
    }
    MODULES.iter().find(|m| **m == bare && !m.starts_with(TSLLVM_NS)).copied()
}

/// A module name this compiler already resolved, back as the static it was.
///
/// Not the same question as `normalise`, which is about what a *specifier*
/// names: `assert.strict` is not one, and a program that writes it has to
/// fall through to the resolver the way any other bare name does. What the
/// builder holds is the name the checker recorded, which is a module or an
/// alias's surface, so it asks this and the round trip cannot accept a
/// spelling no program may write.
pub fn resolved(name: &str) -> Option<&'static str> {
    MODULES
        .iter()
        .find(|m| **m == name)
        .copied()
        .or_else(|| MODULE_ALIASES.iter().map(|(_, s)| *s).find(|s| *s == name))
}

/// The specifiers that are a second spelling of a surface this table already
/// holds under a dotted name.
///
/// node has `node:assert/strict`, `node:util/types` and `node:path/posix` as
/// modules, and each of the three is an object reachable from the module
/// beside it: `assert.strict`, `util.types` and `path.posix`. Declaring the
/// members a second time would be two lists of one surface, which is the pair
/// that can disagree about arity that `src/api/` exists to stop, so the
/// specifier resolves to the surface and the surface stays the only list.
///
/// `node:path/win32` is not here. Node has it, and there is no surface behind
/// it: aliasing it to the posix one would answer `/` to a program that asked
/// for `\`, which is a divergence rather than a gap.
pub static MODULE_ALIASES: &[(&str, &str)] = &[
    ("assert/strict", "assert.strict"),
    ("path/posix", "path.posix"),
    ("util/types", "util.types"),
];

/// The same, for a specifier a **program wrote** rather than a name this
/// compiler already resolved.
///
/// The difference is the prefix-only half. `require("sqlite")` is
/// `MODULE_NOT_FOUND` in node, so the bare name has to fall through to the
/// resolver and a `./sqlite.ts` beside the file still wins; but `MODULES`
/// holds the bare spelling, and every reader downstream of the loader asks
/// about that. Asking one question of both is what made a `dlopen` imported
/// from `node:ffi` resolve for the checker and not for the builder.
pub fn normalise_specifier(spec: &str) -> Option<&'static str> {
    if !spec.starts_with("node:") && PREFIX_ONLY.contains(&spec) {
        return None;
    }
    normalise(spec)
}

/// The prefix a surface of this project's own carries, in the one place it is
/// written.
///
/// `src/loader.rs` reads it too, to tell a name in this namespace that
/// does not exist from a specifier that was never meant to be one.
pub const TSLLVM_NS: &str = "tsllvm:";

/// The specifiers a file under `lib/` reaches a node module's table by when
/// that module is a file there itself.
///
/// `lib/node/fs.ts` is `node:fs`, and the
/// table under it is `tsllvm:internal/fs`, which is what node's
/// `internalBinding("fs")` is to its `lib/fs.js`. Nothing outside `lib/`
/// resolves one, so the table stays this compiler's and never a program's.
pub const INTERNAL_NS: &str = "tsllvm:internal/";

/// The table module an internal specifier names.
pub fn internal_binding(spec: &str) -> Option<&'static str> {
    let rest = spec.strip_prefix(INTERNAL_NS)?;
    normalise_specifier(&format!("node:{rest}")).or_else(|| normalise(spec))
}

/// The node modules whose only spelling is the prefixed one.
///
/// `require("test")` is `MODULE_NOT_FOUND` in node and `require("node:test")`
/// is the test runner, so `module.builtinModules` leaves it out while
/// `module.isBuiltin` answers true for the prefixed spelling. That asymmetry
/// is node's own and was read off `node -e` rather than out of a list.
pub static PREFIX_ONLY: &[&str] = &["ffi", "sqlite", "test"];

/// The members a global-backed library adds to a surface *this* table laid
/// out, and the global each one belongs to.
///
/// `Date.prototype.toTemporalInstant` answers a `Temporal.Instant`, which is
/// an ordinary program class in `lib/global/temporal/`: it has no `ty::BUILTINS` row
/// and no `t!` arm, so no row here can spell its type. What can is TypeScript,
/// and `src/infer/extend.rs` is already the mechanism for a member declared
/// and defined there over a surface laid out here. So the library carries both
/// halves and this file carries nothing.
///
/// The name is here because the *loader* has to know. A program that writes
/// `new Date().toTemporalInstant().toString()` never writes `Temporal`, so
/// the unresolved-reference scan that carries the module finds no reason to,
/// and the member would be undeclared in exactly the programs that reach for
/// it. A file naming one of these carries the library the way a file naming
/// the global does.
pub static GLOBAL_LIBRARY_MEMBERS: &[(&str, &str)] = &[
    ("toTemporalInstant", "Temporal"),
    ("atimeInstant", "Temporal"),
    ("mtimeInstant", "Temporal"),
    ("ctimeInstant", "Temporal"),
    ("birthtimeInstant", "Temporal"),
];

/// The global whose library defines this member, where the name is one of
/// them.
pub fn global_library_member(name: &str) -> Option<&'static str> {
    GLOBAL_LIBRARY_MEMBERS.iter().find(|(m, _)| *m == name).map(|(_, g)| *g)
}

/// The key a global-backed library is filed under in a unit's dependencies.
///
/// Not a specifier: no program can write one of these, which is the point.
/// The dependency is real -- the module's body runs and its order matters --
/// but the only way to reach it is by naming the global.
pub fn global_library_key(name: &str) -> String {
    format!("{GLOBAL_LIBRARY_PREFIX}{name}")
}

/// The prefix those keys carry, which is what a walk over a unit's
/// dependencies reads to find them.
pub const GLOBAL_LIBRARY_PREFIX: &str = "global:";

/// The global a dependency key names, where the key is one of these.
pub fn global_library_named(key: &str) -> Option<&str> {
    key.strip_prefix(GLOBAL_LIBRARY_PREFIX)
}

/// Every name in this namespace, for the error that follows one that is not.
pub fn tsllvm_modules() -> Vec<String> {
    MODULES
        .iter()
        .filter(|m| m.starts_with(TSLLVM_NS))
        .map(|m| (*m).to_string())
        .chain(libs::package_specifiers())
        .collect()
}

/// The half of `MODULES` node also has, which is what `module.builtinModules`
/// and `module.isBuiltin` answer about. Node has never heard of `tsllvm:tui`
/// and neither of them may claim it has.
pub fn node_modules() -> Vec<&'static str> {
    MODULES
        .iter()
        .filter(|m| !m.starts_with(TSLLVM_NS) && !PREFIX_ONLY.contains(m))
        .copied()
        .collect()
}

/// `module.builtinModules`, in node's own order and node's own spelling.
///
/// The prefix-only ones appear here **with** the prefix, which is the
/// asymmetry `PREFIX_ONLY` exists for: node lists `node:sqlite` and answers
/// `false` for `isBuiltin("sqlite")`, so an array spelling it bare would
/// contradict the predicate beside it. That is what this used to do.
///
/// The order is node's and is not one sort: the bare names sorted, then the
/// prefixed ones sorted after them, which puts `node:sea` behind `zlib` where
/// a single sort would put it in front.
pub fn builtin_module_names() -> Vec<String> {
    let mut bare: Vec<String> = node_modules().into_iter().map(String::from).collect();
    bare.sort();
    let mut prefixed: Vec<String> =
        PREFIX_ONLY.iter().map(|m| format!("node:{m}")).collect();
    prefixed.sort();
    bare.extend(prefixed);
    bare
}

/// Every spelling `module.isBuiltin` answers true for.
///
/// Both, for a name node takes either way, and only the prefixed one for a
/// name it does not. The literal case folds to a constant and never builds
/// this; what it is for is `isBuiltin(name)` over a name the program computed,
/// where the answer used to be a comparison against the bare list alone and so
/// was false for the `node:fs` node says true to.
pub fn builtin_module_spellings() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in node_modules() {
        out.push(m.to_string());
        out.push(format!("node:{m}"));
    }
    out.extend(PREFIX_ONLY.iter().map(|m| format!("node:{m}")));
    out.sort();
    out
}

/// Every member a module exports, for `import * as fs`.
pub fn members_of(module: &str) -> Vec<&'static Member> {
    all().filter(|m| m.surface == module).collect()
}

/// Where an unresolved name lives, so the error can say what to import.
///
/// A name a program wrote and did not bind is nearly always one of three
/// things: a member of a module nobody imported, a type this compiler has and
/// the program did not name, or a misspelling. Answering the first two by
/// looking them up here is the difference between an error a reader can act on
/// and one that restates the source.
///
/// The module is the one that exports it, preferring the shortest name where
/// several do: `createServer` is `http`'s and `net`'s, and naming one of them
/// is more use than naming neither.
pub fn exported_by(name: &str) -> Option<&'static str> {
    let mut best: Option<&'static str> = None;
    for m in all() {
        if m.name != name {
            continue;
        }
        if !MODULES.contains(&m.surface) {
            continue;
        }
        if best.is_none_or(|b| m.surface.len() < b.len()) {
            best = Some(m.surface);
        }
    }
    best
}

/// Every name a program could have meant, for the "did you mean" that follows
/// a name none of the above explains.
///
/// Module functions and the surfaces themselves, which is what a bare
/// identifier can be: a method is reached through a receiver and is never
/// what an unbound name was.
pub fn global_names() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = all()
        .filter(|m| m.surface.is_empty() || MODULES.contains(&m.surface))
        .map(|m| m.name)
        .collect();
    // The surfaces themselves, which are what `new X()` and a static are
    // written against: a bare `Headers` is one of these rather than a member.
    out.extend(all().map(|m| m.surface).filter(|s| !s.contains('.') && !s.is_empty()));
    out.extend(MODULES.iter().copied());
    out.sort_unstable();
    out.dedup();
    out
}

/// How far apart two names are, capped so that a long name cannot be near
/// everything. Damerau-Levenshtein, which catches the transposition that a
/// plain edit distance calls two mistakes.
pub fn near(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

/// The table against the runtime's, which nothing else compares.
///
/// A member naming a helper the runtime does not have, or naming one with the
/// wrong number of arguments, produced IR that verified and then miscompiled.
/// It was only reachable by writing a program that called that member, so a
/// surface nothing exercised could carry the mistake indefinitely. This is the
/// same check `abi-check` makes of the other end, one rung up.
pub fn check_table() -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: Vec<(&str, &str, bool, bool)> = Vec::new();
    for m in all() {
        let key = (m.surface, m.name, m.is_property, m.is_setter);
        if seen.contains(&key) {
            out.push(format!(
                "`{}.{}` is declared twice; the second is unreachable",
                m.surface, m.name
            ));
        }
        seen.push(key);

        let Lower::Rt(name, args) = m.lower else { continue };
        let Some(rt) = crate::rt::find(name) else {
            out.push(format!("`{}.{}` lowers to `{name}`, which the runtime has no declaration for", m.surface, m.name));
            continue;
        };
        if args.len() != rt.params.len() {
            out.push(format!(
                "`{}.{}` passes {} argument(s) to `{name}`, which takes {}",
                m.surface,
                m.name,
                args.len(),
                rt.params.len()
            ));
        }
        // An argument named by position has to exist in the signature, or the
        // lowering reads past the end of what the member declares.
        let declared = (m.params)(&Ty::Void).len();
        for a in args {
            let at = match a {
                Arg::At(i) | Arg::AtOr(i, _) | Arg::AtOrLen(i) | Arg::Have(i) | Arg::RestFrom(i) => *i,
                _ => continue,
            };
            if at >= declared && !m.is_variadic {
                out.push(format!(
                    "`{}.{}` passes argument {at} to `{name}` and declares {declared}",
                    m.surface, m.name
                ));
            }
        }
    }
    out
}

pub fn member_count() -> usize {
    all().count()
}
