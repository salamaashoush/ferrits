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

use std::collections::{HashMap, HashSet};

use oxc_ast::ast::*;
use oxc_semantic::Semantic;
use oxc_span::{GetSpan, Span};
use oxc_syntax::node::NodeId;
use oxc_syntax::operator::{
    AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator,
};
use oxc_syntax::symbol::SymbolId;

use crate::loader::{Dep, FileId, Graph};
use crate::ty::{Nullish, Repr, Ty};

pub struct Error {
    pub file: FileId,
    pub span: Span,
    pub msg: String,
}

#[derive(Clone)]
pub struct FnSig {
    pub ll_name: String,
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
    /// a generator. What `yield` hands over is `yields`; the body itself
    /// returns nothing.
    pub is_generator: bool,
    pub yields: Ty,
    pub params: Vec<Ty>,
    pub ret: Ty,
    pub param_repr: Vec<Repr>,
    pub ret_repr: Repr,
}

#[derive(Clone)]
pub struct Field {
    pub name: String,
    pub ty: Ty,
    pub repr: Repr,
}

#[derive(Clone)]
pub struct ClassInfo {
    pub name: String,
    pub base: Option<String>,
    pub fields: Vec<Field>,
    pub methods: HashMap<String, FnSig>,
    /// Virtual dispatch slot for each method reachable on this class,
    /// inherited slots keeping their base-class index.
    pub vslots: Vec<String>,
    /// True when the class takes part in a hierarchy, in which case objects
    /// carry a vtable pointer. A standalone class pays nothing.
    pub polymorphic: bool,
    pub getters: HashMap<String, FnSig>,
    pub setters: HashMap<String, FnSig>,
    /// Static fields, in declaration order. A static is one variable the class
    /// owns, so it is a module global rather than a slot in an instance, and a
    /// subclass reaches the same one by walking up to whoever declared it.
    pub statics: Vec<Field>,
    /// Method name to the key `fns` holds its signature under, so the
    /// representation fixpoint sees a static call like any other call.
    pub static_methods: HashMap<String, String>,
    pub ctor: Option<Vec<Ty>>,
    pub ctor_repr: Vec<Repr>,
    pub ctor_min: usize,
    /// Whether `new` has a constructor function to call at all.
    ///
    /// Not the same question as `ctor.is_some()`, which is only about a
    /// declared one. A class with field initialisers and no `constructor` has
    /// a body to run and no parameters, and reading the wrong question left
    /// those initialisers uncalled: every field stayed at the zero the
    /// allocation gave it, so a string field was a null pointer.
    pub has_ctor: bool,
    pub size: u64,
}

impl ClassInfo {
    pub fn field(&self, name: &str) -> Option<(usize, &Field)> {
        self.fields.iter().position(|f| f.name == name).map(|i| (i, &self.fields[i]))
    }

    pub fn r#static(&self, name: &str) -> Option<&Field> {
        self.statics.iter().find(|f| f.name == name)
    }
}

impl Analysis {
    /// The class that declared a static, walking up the chain, because a
    /// subclass reads and writes the one variable its base owns.
    pub fn static_field(&self, class: &str, name: &str) -> Option<(String, Field)> {
        let mut cur = Some(class.to_string());
        while let Some(k) = cur {
            let ci = self.classes.get(&k)?;
            if let Some(f) = ci.r#static(name) {
                return Some((k, f.clone()));
            }
            cur = ci.base.clone();
        }
        None
    }

    pub fn static_method(&self, class: &str, name: &str) -> Option<FnSig> {
        Some(self.fns.get(&self.static_key(class, name)?)?.clone())
    }

    pub fn static_key(&self, class: &str, name: &str) -> Option<String> {
        let mut cur = Some(class.to_string());
        while let Some(k) = cur {
            let ci = self.classes.get(&k)?;
            if let Some(key) = ci.static_methods.get(name) {
                return Some(key.clone());
            }
            cur = ci.base.clone();
        }
        None
    }

    /// The global a static field lives in.
    pub fn static_global(owner: &str, name: &str) -> String {
        format!("g.{}.{}", sanitise_name(owner), sanitise_name(name))
    }
}

/// Keeps a name to what an LLVM identifier accepts.
pub fn sanitise_name(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '.' { c } else { '_' }).collect()
}

#[derive(Default)]
pub struct Analysis {
    pub ty: HashMap<NodeId, Ty>,
    pub repr: HashMap<NodeId, Repr>,
    pub var_ty: HashMap<SymbolId, Ty>,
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
    /// Computed-member nodes whose index is provably within bounds.
    pub unchecked: HashSet<NodeId>,
    /// `new` expressions whose object provably does not escape its frame.
    pub stack_new: HashSet<NodeId>,
    pub unchecked_index: bool,
    /// Layout index for each tuple type that appears in the program.
    pub tuple_shape: HashMap<Vec<Ty>, u32>,
    /// Structural object layouts, indexed by `Ty::Shape`.
    pub shapes: Vec<Shape>,
    /// Discriminated unions, indexed by `Ty::Union`.
    pub unions: Vec<UnionInfo>,
    /// One entry per arrow function or function expression.
    pub lambdas: HashMap<NodeId, Lambda>,
    /// Captured variables that are also assigned, so they live in a heap cell
    /// shared between the closure and the frame that declared them.
    pub boxed: HashSet<SymbolId>,
    /// True when `Error` was synthesised rather than declared.
    pub builtin_error: bool,
    /// `import { readFileSync } from "node:fs"` binds a symbol to a builtin.
    pub imports: HashMap<SymbolId, (String, String)>,
    /// `import * as fs from "node:fs"` and `import * as m from "./m"` bind a
    /// symbol to a whole module.
    pub namespaces: HashMap<SymbolId, Dep>,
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
    /// Per file, what each exported name names once types are gone, which is
    /// what a namespace member access resolves against.
    pub exports: Vec<HashMap<String, ExportVal>>,
    /// For each `for` statement whose induction variable this pass bounded,
    /// the arrays a length test outside the loop would let the stores inside
    /// it stop growing. Keyed by the statement so the builder can split the
    /// loop in two, one copy with the growth check and one without.
    pub loop_guards: HashMap<NodeId, LoopGuard>,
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
    /// layout it is. In declaration order, and the position is the runtime
    /// tag written into the object's `kind` word.
    pub members: Vec<(String, u32)>,
}

impl UnionInfo {
    pub fn member_of(&self, lit: &str) -> Option<u32> {
        self.members.iter().find(|(l, _)| l == lit).map(|(_, s)| *s)
    }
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
}

/// A structural object type. Fields are held in name order so that two object
/// literals written with their keys in different orders share one layout,
/// which is what makes a fixed field offset well defined at all.
#[derive(Clone, Default)]
pub struct Shape {
    pub name: Option<String>,
    pub fields: Vec<Field>,
    pub size: u64,
    /// The order JavaScript enumerates these properties in: integer-like keys
    /// ascending, then the rest in the order they were written. Layout order
    /// is alphabetical, so that two literals written with their keys in
    /// different orders share one set of offsets, and that is not this order.
    pub keys: Vec<String>,
    /// Two definitions of this layout disagreed about that order. One layout
    /// can only have one, so a program that asks for it here is asking a
    /// question with two right answers.
    pub key_conflict: bool,
}

impl Shape {
    pub fn field(&self, name: &str) -> Option<(usize, &Field)> {
        self.fields.iter().position(|f| f.name == name).map(|i| (i, &self.fields[i]))
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum FnKey {
    Free(String),
    Method(String, String),
    Ctor(String),
    Lambda(NodeId),
}

#[derive(Clone)]
pub struct Lambda {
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
    /// Whether the body is a coroutine. An `async` lambda is compiled the way
    /// an `async function` is, as a state machine over a heap frame plus a
    /// spawner, and `ret` above is what the *body* answers with rather than
    /// what a caller gets, which is a promise of it.
    pub is_async: bool,
}

impl Analysis {
    /// How an element of `T[]` is held. Only `number` has a choice; every
    /// other element type has one shape, and `Repr` says nothing about it.
    pub fn elem_repr(&self, elem: &Ty) -> Repr {
        if elem.is_num() { self.num_elem } else { Repr::F64 }
    }
}

/// What one exported name gives the file that imports it. A name can be more
/// than one of these at once: a class is a value and a type, and an interface
/// may share a name with a function.
#[derive(Clone, Default)]
pub struct Export<'a> {
    func: Option<String>,
    class: Option<String>,
    shape: Option<u32>,
    alias: Option<(FileId, &'a TSType<'a>)>,
    var: Option<SymbolId>,
    enumeration: Option<String>,
    /// `export * as ns from "./m"`.
    module: Option<Dep>,
}

impl Export<'_> {
    fn is_empty(&self) -> bool {
        self.func.is_none()
            && self.class.is_none()
            && self.shape.is_none()
            && self.alias.is_none()
            && self.var.is_none()
            && self.enumeration.is_none()
            && self.module.is_none()
    }

    /// True when importing this name brings code across, not just a type.
    fn is_value(&self) -> bool {
        self.func.is_some() || self.class.is_some() || self.var.is_some()
    }
}

pub struct Infer<'a> {
    graph: &'a Graph<'a>,
    /// Whether a diagnostic is being dropped rather than reported.
    ///
    /// One pass looks at a function body before the pass that checks it, to
    /// find out what it returns. Anything wrong in there is reported by the
    /// second look, and reporting it twice would be worse than not reporting
    /// it at all.
    quiet: bool,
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
    shape_by_name: Vec<HashMap<String, u32>>,
    exports: Vec<HashMap<String, Export<'a>>>,
    /// Every global key handed out, so a second `Point` gets a second key
    /// rather than overwriting the first.
    taken: HashSet<String>,
    shape_intern: HashMap<Vec<(String, Ty)>, u32>,
    lambda_n: u32,
    pub a: Analysis,
    pub errors: Vec<Error>,
    cur_fn: Option<FnKey>,
    cur_class: Option<String>,
    changed: bool,
    force_f64: bool,
    /// Compile under TypeScript's default index typing (`a[i]: T`) instead of
    /// `noUncheckedIndexedAccess`.
    unchecked_index: bool,
    in_async: bool,
    /// What `yield` in the body being checked must hand over, when that body
    /// is a generator.
    yield_ty: Option<Ty>,
    /// Flow-narrowed types, keyed by a canonical access path.
    narrowed: HashMap<String, Ty>,
    /// Final pass: record per-node reprs instead of only propagating.
    recording: bool,
    this_sym: Vec<Ty>,
    loop_facts: Vec<LoopFact>,
    /// Lambdas written inline as an array method's callback.
    ///
    /// Every closure takes and returns a `number` as a double, because a
    /// function value carries no representation in its type. A callback
    /// written at the call site has exactly one caller, though, and that
    /// caller is a loop the compiler wrote: what it feeds in is the payload,
    /// so the body may hold the parameter as an integer and narrow once on
    /// entry. Any other lambda keeps the ABI's doubles throughout.
    elem_cb: HashSet<NodeId>,
}

/// A loop whose induction variable is known to stay inside an array's bounds.
#[derive(Clone)]
struct LoopFact {
    /// The arrays a length guard outside the loop would free from growing.
    guarded: Vec<SymbolId>,
    iv: SymbolId,
    /// Array whose `.length` bounds the induction variable, if any.
    bound_array: Option<SymbolId>,
    /// The induction variable starts at a provably non-negative value.
    nonneg: bool,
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
}

pub fn analyze<'a>(graph: &'a Graph<'a>, opts: Options) -> Result<Analysis, Vec<Error>> {
    let strict_f64 = opts.strict_f64;
    let n = graph.units.len();
    let mut inf = Infer {
        graph,
        quiet: false,
        file: 0,
        code: Vec::new(),
        aliases: vec![HashMap::new(); n],
        shape_by_name: vec![HashMap::new(); n],
        exports: vec![HashMap::new(); n],
        taken: HashSet::new(),
        shape_intern: HashMap::new(),
        lambda_n: 0,
        a: Analysis::default(),
        errors: Vec::new(),
        cur_fn: None,
        cur_class: None,
        changed: false,
        force_f64: false,
        unchecked_index: opts.unchecked_index,
        in_async: false,
        yield_ty: None,
        narrowed: HashMap::new(),
        recording: false,
        this_sym: Vec::new(),
        loop_facts: Vec::new(),
        elem_cb: HashSet::new(),
    };
    inf.a.fn_scope = vec![HashMap::new(); n];
    inf.a.class_scope = vec![HashMap::new(); n];
    inf.a.enum_scope = vec![HashMap::new(); n];

    inf.builtin_error();
    inf.builtin_aggregate_error();
    inf.builtin_cancellation_error();
    // Dependency-first, so that by the time a file's imports are bound the
    // file they name has had its declarations collected.
    for f in graph.order.clone() {
        inf.file = f;
        let body = &graph.unit(f).program.body;
        inf.collect_imports(body);
        inf.collect_enums(body);
        inf.declare_types(body);
        inf.declare_classes(body);
        inf.define_types(body);
        inf.define_classes(body);
        inf.collect_fns(body);
        inf.collect_exports(body);
    }
    // A `.d.ts` has no bodies to check and nothing to run. Its types are
    // collected above; its values are an error at whichever import reaches
    // for one, which `bind_import` reports against the import rather than
    // here, where there is nothing to point at.
    inf.code = graph.order.iter().copied().filter(|f| !graph.unit(*f).declaration).collect();
    inf.resolve_hierarchy();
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
    inf.a.exports = inf
        .exports
        .iter()
        .map(|m| {
            m.iter()
                .map(|(k, e)| {
                    (
                        k.clone(),
                        ExportVal { func: e.func.clone(), class: e.class.clone(), var: e.var },
                    )
                })
                .collect()
        })
        .collect();
    if !inf.errors.is_empty() {
        return Err(inf.errors);
    }

    // Pass 0: prove which array accesses are in range. This is purely
    // syntactic, and it has to run first because whether `a[i]` has type `T`
    // or `T | undefined` depends on it.
    inf.a.unchecked_index = opts.unchecked_index;
    inf.each_file(|inf, p| inf.bce_pass(p));

    // Pass A: type every expression, bind variable types, report type errors.
    inf.each_file(|inf, p| inf.typecheck(p));
    if !inf.errors.is_empty() {
        return Err(inf.errors);
    }

    // Pass B: representation fixpoint. Demotion only, so this converges.
    if strict_f64 {
        inf.force_f64 = true;
        inf.demote_everything();
    } else {
        for _ in 0..64 {
            inf.changed = false;
            inf.each_file(|inf, p| inf.repr_pass(p));
            // Every implementation of a virtual slot is reached through one
            // function pointer, so they must agree on how a `number` is
            // passed and returned.
            inf.unify_virtual_reprs();
            if !inf.changed {
                break;
            }
        }
    }
    // Final pass records the settled representation of every expression.
    inf.recording = true;
    inf.each_file(|inf, p| inf.repr_pass(p));

    // Literal string types have done their work: every check that needed to
    // know `"pending"` is not a `Status` has run. From here down they are a
    // `string` in every machine sense, so they are erased rather than threaded
    // through eighty-odd places that ask whether a type is `Ty::Str`. Missing
    // one of those is a wrong answer, not a compile error, which is why this
    // is a single pass and not a wider match.
    erase_literal_types(&mut inf.a);

    // Tuples borrow the structural-layout machinery, so every tuple type that
    // survived type checking needs a layout allocated before codegen. It keys
    // its layouts on the type list, so it runs after the erasure or a lookup
    // made with an erased type misses the layout interned with a literal one.
    inf.intern_all_tuples();

    // Pass D: escape analysis.
    inf.each_file(|inf, p| inf.escape_pass(p));

    Ok(inf.a)
}

// ---------------------------------------------------------------- utilities

impl<'a> Infer<'a> {
    fn err(&mut self, span: Span, msg: impl Into<String>) {
        if self.quiet {
            return;
        }
        if self.errors.len() < 20 {
            let file = self.file;
            self.errors.push(Error { file, span, msg: msg.into() });
        }
    }

    /// Runs a pass over every file in dependency order. `file` is what the
    /// name-keyed scopes and the error reporting read, so it is set here once
    /// per file rather than threaded through the walk.
    fn each_file(&mut self, mut pass: impl FnMut(&mut Self, &'a Program<'a>)) {
        for f in self.code.clone() {
            self.file = f;
            let p = self.graph.unit(f).program;
            pass(self, p);
        }
    }

    fn sem(&self) -> &'a Semantic<'a> {
        &self.graph.units[self.file as usize].semantic
    }

    /// A file's own symbol numbering shifted into the program's, which is what
    /// every table in `Analysis` is keyed on.
    fn global_sym(&self, s: SymbolId) -> SymbolId {
        SymbolId::from_usize(s.index() + self.graph.unit(self.file).sym_base)
    }

    fn sym_of(&self, id: &IdentifierReference<'a>) -> Option<SymbolId> {
        let rid = id.reference_id.get()?;
        let s = self.sem().scoping().get_reference(rid).symbol_id()?;
        let g = self.global_sym(s);
        // An imported binding and the binding it was exported from are one
        // variable, so a read here reaches the same slot the other file wrote.
        Some(self.a.alias.get(&g).copied().unwrap_or(g))
    }

    fn binding_sym(&self, id: &BindingIdentifier<'a>) -> Option<SymbolId> {
        Some(self.global_sym(id.symbol_id.get()?))
    }

    /// A global key for a top-level name. The first file to declare a name
    /// keeps it, so a program of one file names everything as it always did.
    fn unique(&mut self, name: &str) -> String {
        if self.taken.insert(name.to_string()) {
            return name.to_string();
        }
        let mut n = 2;
        loop {
            let k = format!("{name}${n}");
            if self.taken.insert(k.clone()) {
                return k;
            }
            n += 1;
        }
    }

    fn fn_key(&self, name: &str) -> Option<&String> {
        self.a.fn_scope[self.file as usize].get(name)
    }

    fn fn_sig(&self, name: &str) -> Option<&FnSig> {
        self.a.fns.get(self.fn_key(name)?)
    }

    fn class_key(&self, name: &str) -> Option<&String> {
        self.a.class_scope[self.file as usize].get(name)
    }

    fn set_ty(&mut self, node: NodeId, t: Ty) -> Ty {
        self.a.ty.insert(node, t.clone());
        t
    }

    fn set_repr(&mut self, node: NodeId, r: Repr) -> Repr {
        let r = if self.force_f64 { Repr::F64 } else { r };
        if self.recording {
            self.a.repr.insert(node, r);
        }
        r
    }

    fn demote_var(&mut self, s: SymbolId) {
        if self.a.var_repr.get(&s) != Some(&Repr::F64) {
            self.a.var_repr.insert(s, Repr::F64);
            self.changed = true;
        }
    }

    fn var_r(&self, s: SymbolId) -> Repr {
        if self.force_f64 {
            return Repr::F64;
        }
        self.a.var_repr.get(&s).copied().unwrap_or(Repr::Int)
    }

    fn demote_everything(&mut self) {
        self.a.num_elem = Repr::F64;
        // `var_repr` only holds entries for variables that were demoted, and
        // an absent entry reads back as `Int`, so every numeric symbol needs an
        // explicit entry here rather than just rewriting the ones present.
        let nums: Vec<SymbolId> = self
            .a
            .var_ty
            .iter()
            .filter(|(_, t)| t.is_num())
            .map(|(s, _)| *s)
            .collect();
        for s in nums {
            self.a.var_repr.insert(s, Repr::F64);
        }
        for f in self.a.fns.values_mut() {
            f.ret_repr = Repr::F64;
            f.param_repr.iter_mut().for_each(|p| *p = Repr::F64);
        }
        for sh in self.a.shapes.iter_mut() {
            sh.fields.iter_mut().for_each(|f| f.repr = Repr::F64);
        }
        let names: Vec<String> = self.a.class_order.clone();
        for n in names {
            let c = self.a.classes.get_mut(&n).unwrap();
            c.fields.iter_mut().for_each(|f| f.repr = Repr::F64);
            c.statics.iter_mut().for_each(|f| f.repr = Repr::F64);
            c.ctor_repr.iter_mut().for_each(|p| *p = Repr::F64);
            for m in c.methods.values_mut() {
                m.ret_repr = Repr::F64;
                m.param_repr.iter_mut().for_each(|p| *p = Repr::F64);
            }
        }
    }
}

// ------------------------------------------------------------ declarations

impl<'a> Infer<'a> {
    /// What a specifier in the file being walked names. The loader already
    /// resolved and reported it, so a miss here is a specifier that failed to
    /// resolve and has an error against it already.
    fn dep_of(&self, spec: &str) -> Option<Dep> {
        self.graph.unit(self.file).dep(spec)
    }

    /// Binds every name an `import` brings into this file. A name that comes
    /// from another source file is bound to the exporting file's declaration,
    /// so the two are one thing rather than two that have to agree.
    fn collect_imports(&mut self, body: &'a [Statement<'a>]) {
        for stmt in crate::loader::top_level(body).iter().filter_map(|t| t.as_stmt()) {
            if let Statement::VariableDeclaration(v) = stmt {
                for d in &v.declarations {
                    let Some(init) = &d.init else { continue };
                    let Some(spec) = crate::loader::module_specifier(init) else { continue };
                    let Some(dep) = self.dep_of(spec) else { continue };
                    self.bind_module_pattern(&d.id, dep);
                }
                continue;
            }
            let Statement::ImportDeclaration(d) = stmt else { continue };
            let spec = d.source.value.as_str();
            let Some(dep) = self.dep_of(spec) else { continue };
            let Some(specs) = &d.specifiers else { continue };
            for sp in specs {
                match sp {
                    ImportDeclarationSpecifier::ImportSpecifier(is) => {
                        let name = export_name(&is.imported);
                        let local = is.local.name.as_str().to_string();
                        self.bind_import(dep, &name, &local, &is.local, is.span);
                    }
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(ds) => {
                        let local = ds.local.name.as_str().to_string();
                        match dep {
                            // A node builtin has no default export; `import fs
                            // from "node:fs"` is what CommonJS interop means
                            // and it names the module itself.
                            Dep::Builtin(_) => {
                                if let Some(sym) = self.binding_sym(&ds.local) {
                                    self.a.namespaces.insert(sym, dep);
                                }
                            }
                            Dep::File(_) => {
                                self.bind_import(dep, "default", &local, &ds.local, ds.span)
                            }
                        }
                    }
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => {
                        if let Some(sym) = self.binding_sym(&ns.local) {
                            self.a.namespaces.insert(sym, dep);
                        }
                    }
                }
            }
        }
    }

    /// `const m = require("./m")` names the module; `const { a } = require(...)`
    /// names what it exports. Either way the binding is resolved here rather
    /// than being a value at run time.
    fn bind_module_pattern(&mut self, pat: &'a BindingPattern<'a>, dep: Dep) {
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                if let Some(sym) = self.binding_sym(id) {
                    self.a.namespaces.insert(sym, dep);
                }
            }
            BindingPattern::ObjectPattern(o) => {
                if o.rest.is_some() {
                    self.err(o.span, "a rest element cannot name part of a module");
                }
                for p in &o.properties {
                    let Some(name) = prop_name(&p.key) else {
                        self.err(p.span, "a computed key cannot name an export");
                        continue;
                    };
                    let BindingPattern::BindingIdentifier(local) = &p.value else {
                        self.err(p.span, "only a plain name can bind an export here");
                        continue;
                    };
                    let l = local.name.as_str().to_string();
                    self.bind_import(dep, &name, &l, local, p.span);
                }
            }
            other => self.err(other.span(), "this form cannot name a module"),
        }
    }

    /// Binds one imported name into the importing file's scopes.
    fn bind_import(
        &mut self,
        dep: Dep,
        name: &str,
        local: &str,
        binding: &BindingIdentifier<'a>,
        span: Span,
    ) {
        let from = match dep {
            Dep::Builtin(module) => {
                // A class is neither a member that is called nor one that is
                // read: `import { Console } from "node:console"` binds a
                // constructor, and the table names it by its prototype
                // surface rather than by an entry on the module.
                let is_class = crate::api::has_surface(&format!("{name}.prototype"));
                if !is_class
                    && crate::api::callable(module, name).is_none()
                    && crate::api::property(module, name).is_none()
                {
                    self.err(span, format!("`{module}.{name}` is not supported"));
                }
                if is_class {
                    return;
                }
                if let Some(sym) = self.binding_sym(binding) {
                    self.a.imports.insert(sym, (module.to_string(), name.to_string()));
                }
                return;
            }
            Dep::File(f) => f,
        };
        let Some(e) = self.exports[from as usize].get(name).cloned() else {
            let what = self.graph.unit(from).display();
            self.err(span, format!("`{name}` is not exported by {what}"));
            return;
        };
        // A declaration file asserts that something exists; it does not carry
        // the code. Trusting it for layout is how this segfaults on someone
        // else's package, so a value that crosses that boundary is an error
        // naming it rather than a call into nothing.
        if e.is_value() && self.graph.unit(from).declaration {
            let what = self.graph.unit(from).display();
            self.err(
                span,
                format!("`{name}` is declared in {what} but its implementation is not compiled"),
            );
            return;
        }
        let file = self.file as usize;
        if let Some(k) = &e.func {
            self.a.fn_scope[file].insert(local.to_string(), k.clone());
        }
        if let Some(k) = &e.class {
            self.a.class_scope[file].insert(local.to_string(), k.clone());
        }
        if let Some(i) = e.shape {
            self.shape_by_name[file].insert(local.to_string(), i);
        }
        if let Some(t) = e.alias {
            self.aliases[file].insert(local.to_string(), t);
        }
        if let Some(k) = &e.enumeration {
            self.a.enum_scope[file].insert(local.to_string(), k.clone());
        }
        if let Some(m) = e.module {
            if let Some(sym) = self.binding_sym(binding) {
                self.a.namespaces.insert(sym, m);
            }
        }
        if let Some(v) = e.var {
            if let Some(sym) = self.binding_sym(binding) {
                self.a.alias.insert(sym, v);
            }
        }
    }

    /// Records what this file exports, for the files that import it. Runs
    /// after its own declarations are collected, and after the files it
    /// re-exports from, which dependency-first order guarantees.
    fn collect_exports(&mut self, body: &'a [Statement<'a>]) {
        let file = self.file as usize;
        for stmt in body {
            match stmt {
                Statement::ExportDeclaration(d) => {
                    for name in declared_names(&d.declaration) {
                        let e = self.local_export(&name);
                        self.record_export(&name, e, d.span, None);
                    }
                }
                Statement::ExportNamedDeclaration(d) => {
                    for sp in &d.specifiers {
                        let local = export_name(&sp.local);
                        let exported = export_name(&sp.exported);
                        let e = self.local_export(&local);
                        self.record_export(&exported, e, sp.span, None);
                    }
                }
                // `export { a } from "./m"` never binds `a` here.
                Statement::ExportFromDeclaration(d) => {
                    let from = match self.dep_of(d.source.value.as_str()) {
                        Some(Dep::File(f)) => f,
                        Some(Dep::Builtin(_)) => {
                            self.err(d.span, "re-exporting a node builtin is not supported");
                            continue;
                        }
                        None => continue,
                    };
                    for sp in &d.specifiers {
                        let local = export_name(&sp.local);
                        let exported = export_name(&sp.exported);
                        let e =
                            self.exports[from as usize].get(&local).cloned().unwrap_or_default();
                        self.record_export(&exported, e, sp.span, Some(from));
                    }
                }
                Statement::ExportAllDeclaration(d) => {
                    let Some(Dep::File(f)) = self.dep_of(d.source.value.as_str()) else {
                        self.err(d.span, "`export *` from a node builtin is not supported");
                        continue;
                    };
                    match &d.exported {
                        Some(n) => {
                            let name = export_name(n);
                            let e = Export { module: Some(Dep::File(f)), ..Default::default() };
                            self.record_export(&name, e, d.span, None);
                        }
                        None => {
                            let all = self.exports[f as usize].clone();
                            for (k, v) in all {
                                // `export *` deliberately does not re-export a
                                // default, which is what the specification says.
                                if k != "default" {
                                    self.exports[file].entry(k).or_insert(v);
                                }
                            }
                        }
                    }
                }
                Statement::ExportDefaultDeclaration(d) => {
                    let name = match &d.declaration {
                        ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                            f.id.as_ref().map(|i| i.name.as_str().to_string())
                        }
                        ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                            c.id.as_ref().map(|i| i.name.as_str().to_string())
                        }
                        ExportDefaultDeclarationKind::Identifier(i) => {
                            Some(i.name.as_str().to_string())
                        }
                        _ => None,
                    };
                    let Some(name) = name else {
                        self.err(
                            d.span,
                            "`export default` needs a name here: declare it and export the name",
                        );
                        continue;
                    };
                    let e = self.local_export(&name);
                    self.record_export("default", e, d.span, None);
                }
                _ => {}
            }
        }
    }

    fn record_export(&mut self, name: &str, e: Export<'a>, span: Span, from: Option<FileId>) {
        if e.is_empty() {
            match from {
                Some(f) => {
                    let what = self.graph.unit(f).display();
                    self.err(span, format!("`{name}` is not exported by {what}"));
                }
                None => self.err(span, format!("`{name}` is not declared in this file")),
            }
            return;
        }
        self.exports[self.file as usize].insert(name.to_string(), e);
    }

    /// True when a declarator is `const m = require(...)` or
    /// `const m = await import(...)`, which binds a module rather than a value.
    pub fn module_binding(&self, d: &VariableDeclarator<'_>) -> bool {
        d.init
            .as_ref()
            .and_then(crate::loader::module_specifier)
            .is_some_and(|s| self.dep_of(s).is_some())
    }

    /// What a name in this file names, gathered from every scope it could be
    /// in. A class is both a value and a type, so this is not a first match.
    fn local_export(&mut self, name: &str) -> Export<'a> {
        let file = self.file as usize;
        let mut e = Export {
            func: self.a.fn_scope[file].get(name).cloned(),
            class: self.a.class_scope[file].get(name).cloned(),
            shape: self.shape_by_name[file].get(name).copied(),
            alias: self.aliases[file].get(name).copied(),
            enumeration: self.a.enum_scope[file].get(name).cloned(),
            var: None,
            module: None,
        };
        if let Some(sym) = self.top_binding(name) {
            e.var = Some(sym);
            // A binding another file reads has to be a module global; nothing
            // else gives that file a way to reach it.
            self.a.captured.insert(sym);
            self.a.is_global.insert(sym);
        }
        e
    }

    /// The top-level binding a name has in the file being walked.
    fn top_binding(&self, name: &str) -> Option<SymbolId> {
        let unit = self.graph.unit(self.file);
        for stmt in crate::loader::top_level(&unit.program.body) {
            let Some(Statement::VariableDeclaration(d)) = stmt.as_stmt() else { continue };
            for decl in &d.declarations {
                if let BindingPattern::BindingIdentifier(id) = &decl.id {
                    if id.name == name {
                        return self.binding_sym(id);
                    }
                }
            }
        }
        None
    }

    /// The class a `new` names, whether written directly or reached through a
    /// namespace import, which resolves at compile time to the same class.
    fn new_target(&mut self, callee: &'a Expression<'a>, span: Span) -> Option<String> {
        match callee {
            Expression::Identifier(id) => {
                let local = id.name.as_str();
                Some(self.class_key(local).cloned().unwrap_or_else(|| local.to_string()))
            }
            Expression::StaticMemberExpression(m) => {
                let dep = self.module_of(&m.object)?;
                let prop = m.property.name.as_str().to_string();
                let Dep::File(f) = dep else {
                    self.err(span, format!("`{prop}` is not a class"));
                    return None;
                };
                let e = self.exported(f, &prop, span)?;
                match e.class {
                    Some(k) => Some(k),
                    None => {
                        self.err(span, format!("`{prop}` is not a class"));
                        None
                    }
                }
            }
            _ => {
                self.err(span, "`new` needs a class name");
                None
            }
        }
    }

    /// The type of `ns.prop` where `ns` names a whole module. A node builtin
    /// answers from its table; a source file answers from its export list, so
    /// reaching through a namespace costs no more than importing by name.
    fn module_member_ty(&mut self, dep: Dep, prop: &str, span: Span) -> Ty {
        match dep {
            Dep::Builtin(m) => match crate::api::property(m, prop) {
                Some(t) => t,
                None => {
                    self.err(span, format!("`{m}.{prop}` is not supported"));
                    Ty::Num
                }
            },
            Dep::File(f) => {
                let Some(e) = self.exported(f, prop, span) else { return Ty::Num };
                if let Some(v) = e.var {
                    return self.a.var_ty.get(&v).cloned().unwrap_or(Ty::Num);
                }
                if let Some(k) = &e.func {
                    let sig = self.a.fns[k].clone();
                    return Ty::Fn(Box::new(crate::ty::FnTy {
                        params: sig.params,
                        ret: sig.ret,
                    }));
                }
                self.err(span, format!("`{prop}` has to be imported by name to be used here"));
                Ty::Num
            }
        }
    }

    fn tc_module_call(
        &mut self,
        dep: Dep,
        prop: &str,
        c: &'a CallExpression<'a>,
        span: Span,
    ) -> Ty {
        let (params, ret, min, variadic) = match dep {
            Dep::Builtin(m) => match crate::api::callable(m, prop) {
                Some(sg) => (sg.params, sg.ret, sg.min, sg.variadic),
                None => {
                    self.err(span, format!("`{m}.{prop}` is not supported"));
                    return Ty::Num;
                }
            },
            Dep::File(f) => {
                let Some(e) = self.exported(f, prop, span) else { return Ty::Num };
                let Some(k) = &e.func else {
                    self.err(span, format!("`{prop}` is not a function"));
                    return Ty::Num;
                };
                let sig = self.a.fns[k].clone();
                let ret = if sig.is_async { Ty::Promise(Box::new(sig.ret)) } else { sig.ret };
                (sig.params, ret, sig.min_args, false)
            }
        };
        let n = c.arguments.len();
        if n < min || (!variadic && n > params.len()) {
            self.err(c.span, format!("`{prop}` takes {min}..{} argument(s)", params.len()));
        }
        for (i, arg) in c.arguments.iter().enumerate() {
            let Some(e) = arg.as_expression() else { continue };
            match params.get(i) {
                Some(want) => {
                    let got = self.tc_expr(e, Some(want));
                    self.check_assign(e.span(), &got, want);
                }
                // Past the declared parameters, which is where a variadic
                // member's arguments live. They still have to be typed:
                // `build.rs` reads the type of each to decide how to write it,
                // and one nobody typed is a literal with no layout.
                None => {
                    self.tc_expr(e, None);
                }
            }
        }
        ret
    }

    fn exported(&mut self, f: FileId, name: &str, span: Span) -> Option<Export<'a>> {
        match self.exports[f as usize].get(name).cloned() {
            Some(e) => Some(e),
            None => {
                let what = self.graph.unit(f).display();
                self.err(span, format!("`{name}` is not exported by {what}"));
                None
            }
        }
    }

    /// The module a member expression is reaching into, if any: either an
    /// imported namespace or the ambient `process` global.
    pub fn module_of(&self, e: &Expression<'_>) -> Option<Dep> {
        let Expression::Identifier(id) = e else { return None };
        match self.sym_of(id) {
            Some(s) => self.a.namespaces.get(&s).copied(),
            None => match id.name.as_str() {
                "process" => Some(Dep::Builtin("process")),
                _ => None,
            },
        }
    }

    /// Registers every `interface` and `type` name before any body is
    /// resolved, so a type may refer to itself or to one declared later.
    fn declare_types(&mut self, body: &'a [Statement<'a>]) {
        let file = self.file as usize;
        for stmt in crate::loader::top_level(body).iter().filter_map(|t| t.as_stmt()) {
            match stmt {
                Statement::TSInterfaceDeclaration(d) => {
                    let name = d.id.name.as_str().to_string();
                    let idx = self.a.shapes.len() as u32;
                    self.a.shapes.push(Shape { name: Some(name.clone()), ..Default::default() });
                    self.shape_by_name[file].insert(name, idx);
                }
                Statement::TSTypeAliasDeclaration(d) => {
                    self.aliases[file]
                        .insert(d.id.name.as_str().to_string(), (self.file, &d.type_annotation));
                }
                _ => {}
            }
        }
    }

    fn define_types(&mut self, body: &'a [Statement<'a>]) {
        let file = self.file as usize;
        for stmt in crate::loader::top_level(body).iter().filter_map(|t| t.as_stmt()) {
            let Statement::TSInterfaceDeclaration(d) = stmt else { continue };
            if !d.extends.is_empty() {
                self.err(d.span, "interface `extends` is not supported");
            }
            let idx = self.shape_by_name[file][d.id.name.as_str()];
            let mut fields = self.signature_fields(&d.body.body);
            let keys = js_key_order(fields.iter().map(|f| f.name.clone()).collect());
            fields.sort_by(layout_cmp);
            let sh = &mut self.a.shapes[idx as usize];
            sh.fields = fields;
            sh.keys = keys;
        }
    }

    fn signature_fields(&mut self, members: &'a [TSSignature<'a>]) -> Vec<Field> {
        let mut fields: Vec<Field> = Vec::new();
        for m in members {
            match m {
                TSSignature::TSPropertySignature(p) => {
                    let Some(name) = prop_name(&p.key) else {
                        self.err(p.span, "computed property names are not supported");
                        continue;
                    };
                    let Some(ann) = &p.type_annotation else {
                        self.err(p.span, "property needs a type annotation");
                        continue;
                    };
                    let mut ty = self.resolve(&ann.type_annotation);
                    if p.optional {
                        ty = ty.opt_with(Nullish::UNDEF);
                    }
                    fields.push(Field { name, ty, repr: Repr::Int });
                }
                TSSignature::TSMethodSignature(m2) => {
                    let Some(name) = prop_name(&m2.key) else { continue };
                    let params = self.param_types(&m2.params);
                    let ret = match &m2.return_type {
                        Some(a) => self.resolve(&a.type_annotation),
                        None => Ty::Void,
                    };
                    fields.push(Field {
                        name,
                        ty: Ty::Fn(Box::new(crate::ty::FnTy { params, ret })),
                        repr: Repr::Int,
                    });
                }
                other => self.err(other.span(), "this member is outside the supported subset"),
            }
        }
        fields
    }

    /// Interns an anonymous object layout, so `{x, y}` and `{y, x}` written in
    /// two places are one type with one field order.
    ///
    /// The fields arrive in the order they were written, which is the order
    /// `Object.keys` has to answer in, and are laid out sorted, which is what
    /// makes a field offset well defined for both spellings.
    /// `{ status: "fulfilled"; value: T } | { status: "rejected"; reason: Error }`,
    /// which is what `Promise.allSettled` answers with. An ordinary
    /// discriminated union, built here rather than written by the program.
    fn settled_union(&mut self, value: Ty) -> Ty {
        let ok = self.intern_shape(vec![
            Field {
                name: "status".into(),
                ty: Ty::StrLit("fulfilled".into()),
                repr: Repr::F64,
            },
            Field { name: "value".into(), ty: value, repr: Repr::F64 },
        ]);
        let bad = self.intern_shape(vec![
            Field {
                name: "status".into(),
                ty: Ty::StrLit("rejected".into()),
                repr: Repr::F64,
            },
            Field { name: "reason".into(), ty: Ty::Class("Error".into()), repr: Repr::F64 },
        ]);
        self.union_of("status", vec![("fulfilled".into(), ok), ("rejected".into(), bad)])
            .expect("two members make a union")
    }

    /// Build a discriminated union from its object members, or say what stopped
    /// it. The discriminant is a field every member has whose type is a string
    /// literal, and whose literal is different in each: that is exactly the
    /// condition under which `x.tag === "..."` decides which member `x` is.
    fn build_union(&mut self, span: Span, members: &[(Span, Ty)]) -> Ty {
        let idx: Vec<u32> = members
            .iter()
            .map(|(_, t)| match t {
                Ty::Shape(i) => *i,
                _ => unreachable!("build_union takes object members only"),
            })
            .collect();

        // A field is a candidate when every member has it with a literal type.
        // `tsc` allows a member to hold a union of literals here; this wants
        // one literal per member, because the tag has to be a single value.
        let first = &self.a.shapes[idx[0] as usize];
        let mut candidates: Vec<String> = first
            .fields
            .iter()
            .filter(|f| matches!(f.ty, Ty::StrLit(_)))
            .map(|f| f.name.clone())
            .collect();
        candidates.retain(|name| {
            idx.iter().all(|i| {
                matches!(
                    self.a.shapes[*i as usize].field(name).map(|(_, f)| &f.ty),
                    Some(Ty::StrLit(_))
                )
            })
        });
        // And the literals it holds must all differ, or the tag does not tell
        // the members apart.
        candidates.retain(|name| {
            let mut seen: Vec<&str> = Vec::new();
            for i in &idx {
                let Some((_, f)) = self.a.shapes[*i as usize].field(name) else {
                    return false;
                };
                let Ty::StrLit(v) = &f.ty else { return false };
                if seen.contains(&v.as_str()) {
                    return false;
                }
                seen.push(v);
            }
            true
        });

        let Some(tag) = candidates.first().cloned() else {
            self.err(
                span,
                r#"a union of object types needs a discriminant: one field every member declares with a different string literal type, as in `{ status: "fulfilled" } | { status: "rejected" }`"#,
            );
            return Ty::Num;
        };
        if candidates.len() > 1 {
            self.err(
                span,
                format!(
                    "this union has more than one field that could be its discriminant \
                     ({}); which one tags it is then ambiguous",
                    candidates.join(", ")
                ),
            );
            return Ty::Num;
        }

        let mut list: Vec<(String, u32)> = Vec::new();
        for i in &idx {
            let Some((_, f)) = self.a.shapes[*i as usize].field(&tag) else { continue };
            let Ty::StrLit(v) = &f.ty else { continue };
            list.push((v.clone(), *i));
        }
        // Two spellings of the same union are one type, so the members are put
        // in a canonical order and an existing entry is reused.
        list.sort();
        if let Some(u) = self.a.unions.iter().position(|u| u.tag == tag && u.members == list) {
            return Ty::Union(u as u32);
        }
        self.a.unions.push(UnionInfo { tag, members: list });
        Ty::Union(self.a.unions.len() as u32 - 1)
    }

    fn intern_shape(&mut self, mut fields: Vec<Field>) -> u32 {
        let keys = js_key_order(fields.iter().map(|f| f.name.clone()).collect());
        fields.sort_by(layout_cmp);
        let key: Vec<(String, Ty)> =
            fields.iter().map(|f| (f.name.clone(), f.ty.clone())).collect();
        if let Some(i) = self.shape_intern.get(&key) {
            let sh = &mut self.a.shapes[*i as usize];
            match merge_keys(&sh.keys, &keys) {
                Some(merged) => sh.keys = merged,
                None => sh.key_conflict = true,
            }
            return *i;
        }
        let idx = self.a.shapes.len() as u32;
        self.a.shapes.push(Shape { name: None, fields, size: 0, keys, key_conflict: false });
        self.shape_intern.insert(key, idx);
        idx
    }

    /// Records that a literal spelled this layout's keys in a given order, so
    /// that a second spelling is caught rather than answered wrongly.
    fn note_key_order(&mut self, shape: u32, names: Vec<String>) {
        let keys = js_key_order(names);
        let sh = &mut self.a.shapes[shape as usize];
        if sh.keys.is_empty() {
            sh.keys = keys;
            return;
        }
        match merge_keys(&sh.keys, &keys) {
            Some(merged) => sh.keys = merged,
            None => sh.key_conflict = true,
        }
    }

    /// Walks every type the program mentions and gives each tuple a layout.
    fn intern_all_tuples(&mut self) {
        let mut seen: Vec<Ty> = Vec::new();
        let collect = |t: &Ty, out: &mut Vec<Ty>| {
            fn walk(t: &Ty, out: &mut Vec<Ty>) {
                match t {
                    Ty::Tuple(es) => {
                        for e in es {
                            walk(e, out);
                        }
                        out.push(t.clone());
                    }
                    Ty::Array(e) | Ty::Iter(e) | Ty::Set(e) | Ty::Promise(e) | Ty::Opt(e, _) => {
                        walk(e, out)
                    }
                    // The pair a `Map` walks as, which is a layout nothing
                    // else registers: `entries()` mentions the tuple in its
                    // own type and `for (const [k, v] of m)` does not, so
                    // without this the second was a layout the builder could
                    // not find.
                    Ty::Map(k, v) => {
                        walk(k, out);
                        walk(v, out);
                        out.push(Ty::Tuple(vec![(**k).clone(), (**v).clone()]));
                    }
                    // The same for a query, whose pairs are always strings.
                    Ty::SearchParams => out.push(Ty::Tuple(vec![Ty::Str, Ty::Str])),
                    Ty::Fn(f) => {
                        for p in &f.params {
                            walk(p, out);
                        }
                        walk(&f.ret, out);
                    }
                    _ => {}
                }
            }
            walk(t, out);
        };
        for t in self.a.ty.values() {
            collect(t, &mut seen);
        }
        for t in self.a.var_ty.values() {
            collect(t, &mut seen);
        }
        for f in self.a.fns.values() {
            for p in &f.params {
                collect(p, &mut seen);
            }
            collect(&f.ret, &mut seen);
        }
        let shape_fields: Vec<Ty> = self
            .a
            .shapes
            .iter()
            .flat_map(|s| s.fields.iter().map(|f| f.ty.clone()))
            .collect();
        for t in &shape_fields {
            collect(t, &mut seen);
        }
        for t in seen {
            if let Ty::Tuple(es) = &t {
                if !self.a.tuple_shape.contains_key(es) {
                    let idx = self.tuple_shape(es);
                    self.a.tuple_shape.insert(es.clone(), idx);
                }
            }
        }
    }

    /// A tuple reuses the structural-layout machinery with positional names,
    /// so field offsets, sizes and `getelementptr` all work unchanged.
    pub fn tuple_shape(&mut self, elems: &[Ty]) -> u32 {
        let fields: Vec<Field> = elems
            .iter()
            .enumerate()
            .map(|(i, t)| Field { name: i.to_string(), ty: t.clone(), repr: Repr::F64 })
            .collect();
        self.intern_shape(fields)
    }

    fn resolve(&mut self, t: &'a TSType<'a>) -> Ty {
        match t {
            TSType::TSNumberKeyword(_) => Ty::Num,
            TSType::TSBooleanKeyword(_) => Ty::Bool,
            TSType::TSStringKeyword(_) => Ty::Str,
            TSType::TSVoidKeyword(_) => Ty::Void,
            TSType::TSNeverKeyword(_) => Ty::Never,
            TSType::TSNullKeyword(_) => Ty::Null,
            TSType::TSUndefinedKeyword(_) => Ty::Undef,
            TSType::TSArrayType(a) => {
                let e = self.resolve(&a.element_type);
                Ty::Array(Box::new(e))
            }
            TSType::TSParenthesizedType(p) => self.resolve(&p.type_annotation),
            TSType::TSTupleType(t) => {
                let mut elems = Vec::new();
                for m in &t.element_types {
                    match m {
                        TSTupleElement::TSOptionalType(o) => {
                            let e = self.resolve(&o.type_annotation);
                            elems.push(e.opt());
                        }
                        other => match other.as_ts_type() {
                            Some(x) => {
                                let e = self.resolve(x);
                                elems.push(e);
                            }
                            None => self.err(t.span, "unsupported tuple element"),
                        },
                    }
                }
                Ty::Tuple(elems)
            }
            TSType::TSTypeLiteral(l) => {
                let fields = self.signature_fields(&l.members);
                Ty::Shape(self.intern_shape(fields))
            }
            TSType::TSFunctionType(f) => {
                let params = self.param_types(&f.params);
                let ret = self.resolve(&f.return_type.type_annotation);
                Ty::Fn(Box::new(crate::ty::FnTy { params, ret }))
            }
            // `T | null` and `T | undefined`, and a union of string literal
            // types. A union of anything else has no single machine layout.
            TSType::TSUnionType(u) => {
                let mut base: Option<Ty> = None;
                let mut n = Nullish { null: false, undef: false };
                // Collected separately because they combine into one type
                // rather than picking a single base: `"a" | "b"` is a set.
                let mut lits: Vec<String> = Vec::new();
                // Object members, held with their spans so a rejection can
                // point at the one that made the union undecidable.
                let mut shapes: Vec<(Span, Ty)> = Vec::new();
                for m in &u.types {
                    let r = self.resolve(m);
                    match r {
                        Ty::Null => n.null = true,
                        Ty::Undef => n.undef = true,
                        Ty::StrLit(v) if base.is_none() => lits.push(v),
                        Ty::StrSet(vs) if base.is_none() => lits.extend(vs),
                        r if base.is_none() && lits.is_empty() => base = Some(r),
                        r if base.as_ref() == Some(&r) => {}
                        // Two object layouts. Collect the rest and decide
                        // once they are all in: a discriminated union needs to
                        // see every member before it can say which field tags
                        // them apart.
                        r @ Ty::Shape(_) if matches!(base, Some(Ty::Shape(_))) => {
                            shapes.push((m.span(), r));
                        }
                        r => {
                            // Name what made it a union this compiler cannot
                            // lay out, rather than the union as a whole: the
                            // member is what has to change.
                            let had = match (&base, lits.first()) {
                                (Some(b), _) => format!("`{b}`"),
                                (None, Some(l)) => format!("`\"{l}\"`"),
                                (None, None) => "the members before it".to_string(),
                            };
                            self.err(
                                m.span(),
                                format!(
                                    "a union of `{r}` with {had} has no single \
                                     representation; only `null`, `undefined`, \
                                     unions of string literal types and \
                                     discriminated unions of object types are \
                                     supported"
                                ),
                            );
                            return Ty::Num;
                        }
                    }
                }
                if !shapes.is_empty() {
                    let mut all = vec![(u.types[0].span(), base.clone().unwrap())];
                    all.extend(shapes);
                    let ty = self.build_union(u.span, &all);
                    return if n.null || n.undef { ty.opt_with(n) } else { ty };
                }
                if !lits.is_empty() {
                    lits.sort();
                    lits.dedup();
                    let set = if lits.len() == 1 {
                        Ty::StrLit(lits.remove(0))
                    } else {
                        Ty::StrSet(lits)
                    };
                    return if n.null || n.undef { set.opt_with(n) } else { set };
                }
                match base {
                    Some(b) if n.null || n.undef => b.opt_with(n),
                    Some(b) => b,
                    None if n.null && !n.undef => Ty::Null,
                    None if n.undef && !n.null => Ty::Undef,
                    None => Ty::Undef,
                }
            }
            TSType::TSTypeReference(r) => {
                let TSTypeName::IdentifierReference(id) = &r.type_name else {
                    self.err(r.span, "qualified type names are not supported");
                    return Ty::Num;
                };
                let n = id.name.as_str().to_string();
                let arg = |me: &mut Self, i: usize| -> Ty {
                    match &r.type_arguments {
                        Some(a) if a.params.len() > i => me.resolve(&a.params[i]),
                        _ => {
                            me.err(r.span, format!("`{n}` needs a type argument"));
                            Ty::Num
                        }
                    }
                };
                // A typed array takes no type argument: its element width is
                // the name.
                if let Some(p) = crate::ty::Prim::from_name(&n) {
                    return Ty::TypedArray(p);
                }
                match n.as_str() {
                    "Array" | "ReadonlyArray" => return Ty::Array(Box::new(arg(self, 0))),
                    // What a template tag is handed. `raw` is not carried, so
                    // reaching for it is an error rather than a wrong answer.
                    "TemplateStringsArray" => return Ty::Array(Box::new(Ty::Str)),
                    "Promise" => return Ty::Promise(Box::new(arg(self, 0))),
                    // `Generator<T, TReturn, TNext>`: only the yielded type is
                    // carried. A `return` with a value and a `next(v)` that
                    // sends one are both compile errors, so the other two
                    // parameters would describe nothing.
                    "Generator" | "IterableIterator" | "Iterable" | "Iterator" => {
                        return Ty::Gen(Box::new(arg(self, 0)))
                    }
                    "AsyncGenerator" | "AsyncIterableIterator" | "AsyncIterable"
                    | "AsyncIterator" => return Ty::AsyncGen(Box::new(arg(self, 0))),
                    "AbortController" => return Ty::Controller,
                    "AbortSignal" => return Ty::Signal,
                    // Both come out of `fs/promises` rather than a
                    // constructor, so naming one in an annotation is all a
                    // program can do with the name.
                    "Stats" | "BigIntStats" => return Ty::Stats,
                    "Date" => return Ty::Date,
                    "WriteStream" | "ReadStream" => return Ty::Stdio,
                    "Console" => return Ty::Console,
                    "FileHandle" => return Ty::FileHandle,
                    // Both come out of `net/promises`, so naming one in an
                    // annotation is all a program can do with the name.
                    "Socket" => return Ty::Socket,
                    "Listener" => return Ty::Listener,
                    "Server" => return Ty::Server,
                    "Request" => return Ty::Request,
                    "Response" => return Ty::Response,
                    "ReadableStream" => return Ty::ReadableStream(Box::new(arg(self, 0))),
                    "ReadableStreamDefaultReader" => {
                        return Ty::StreamReader(Box::new(arg(self, 0)))
                    }
                    "ReadableStreamDefaultController" => {
                        return Ty::StreamController(Box::new(arg(self, 0)))
                    }
                    "WritableStream" => return Ty::WritableStream(Box::new(arg(self, 0))),
                    "WritableStreamDefaultWriter" => {
                        return Ty::StreamWriter(Box::new(arg(self, 0)))
                    }
                    "WritableStreamDefaultController" => return Ty::WritableController,
                    "TransformStream" => {
                        let i = arg(self, 0);
                        let o = arg(self, 1);
                        return Ty::TransformStream(Box::new(i), Box::new(o));
                    }
                    "TransformStreamDefaultController" => {
                        return Ty::TransformController(Box::new(arg(self, 0)))
                    }
                    "TextDecoderStream" => return Ty::TextDecoderStream,
                    "TextEncoderStream" => return Ty::TextEncoderStream,
                    "URL" => return Ty::Url,
                    "URLSearchParams" => return Ty::SearchParams,
                    "Headers" => return Ty::Headers,
                    "TextDecoder" => return Ty::TextDecoder,
                    "TextEncoder" => return Ty::TextEncoder,
                    "TaskGroup" => return Ty::Group(Box::new(arg(self, 0))),
                    "Set" | "ReadonlySet" => return Ty::Set(Box::new(arg(self, 0))),
                    "Map" | "ReadonlyMap" => {
                        let k = arg(self, 0);
                        let v = arg(self, 1);
                        return Ty::Map(Box::new(k), Box::new(v));
                    }
                    "Record" => {
                        let k = arg(self, 0);
                        let v = arg(self, 1);
                        if k != Ty::Str {
                            self.err(r.span, "`Record` keys must be `string` here");
                        }
                        return Ty::Map(Box::new(Ty::Str), Box::new(v));
                    }
                    _ => {}
                }
                let file = self.file as usize;
                if let Some(k) = self.a.enum_scope[file].get(&n) {
                    return self.a.enums[k].ty();
                }
                if let Some(i) = self.shape_by_name[file].get(&n) {
                    return Ty::Shape(*i);
                }
                if let Some(k) = self.class_key(&n) {
                    return Ty::Class(k.clone());
                }
                // An alias written in another file names types in that file's
                // scope, so it is resolved there rather than here.
                if let Some((from, body)) = self.aliases[file].get(&n).copied() {
                    let save = self.file;
                    self.file = from;
                    let t = self.resolve(body);
                    self.file = save;
                    return t;
                }
                self.err(r.span, format!("unknown type `{n}`"));
                Ty::Num
            }
            // `readonly` says who may write, not how it is laid out.
            TSType::TSTypeOperatorType(o)
                if o.operator == TSTypeOperatorOperator::Readonly =>
            {
                self.resolve(&o.type_annotation)
            }
            // `"fulfilled"` as a type. Only string literals: a numeric
            // literal type would need the value to survive into a `number`,
            // which has no spare bit pattern to distinguish it from any other
            // double, and a boolean one buys nothing `true`/`false` does not.
            TSType::TSLiteralType(l) => match &l.literal {
                TSLiteral::StringLiteral(sl) => Ty::StrLit(sl.value.as_str().to_string()),
                TSLiteral::BooleanLiteral(_) => Ty::Bool,
                other => {
                    self.err(
                        other.span(),
                        "only a string literal type is supported; a numeric \
                         literal type has no representation distinct from `number`",
                    );
                    Ty::Num
                }
            },
            TSType::TSAnyKeyword(_) | TSType::TSUnknownKeyword(_) => {
                self.err(
                    t.span(),
                    "`any`/`unknown` have no static layout; this compiler needs a concrete type",
                );
                Ty::Num
            }
            other => {
                self.err(other.span(), "this type is outside the supported subset");
                Ty::Num
            }
        }
    }

    fn param_types(&mut self, params: &'a FormalParameters<'a>) -> Vec<Ty> {
        let mut out: Vec<Ty> = params
            .items
            .iter()
            .map(|p| {
                let t = match &p.type_annotation {
                    Some(a) => self.resolve(&a.type_annotation),
                    None => match &p.initializer {
                        // `function f(n = 1)` gives `n` the initialiser's type.
                        Some(e) => self.tc_expr(e, None),
                        None => {
                            self.err(p.span, "parameter needs a type annotation");
                            Ty::Num
                        }
                    },
                };
                // `x?: T` is `T | undefined`, as it is in TypeScript.
                if p.optional { t.opt() } else { t }
            })
            .collect();
        if let Some(rest) = &params.rest {
            // A rest parameter is filled at the call site, so a default among
            // the fixed ones would leave two variable-length things to agree
            // about how many arguments arrived.
            if out.len() != required_args(params) {
                self.err(params.span, "a rest parameter cannot follow an optional one");
            }
            let t = match &rest.type_annotation {
                Some(a) => self.resolve(&a.type_annotation),
                None => {
                    self.err(rest.span, "a rest parameter needs a type annotation");
                    Ty::Array(Box::new(Ty::Num))
                }
            };
            if !matches!(t, Ty::Array(_)) {
                self.err(rest.span, format!("a rest parameter is an array, not `{t}`"));
            }
            out.push(t);
        }
        out
    }

    /// `Error` exists unless the program declares one, so `throw new
    /// Error("...")` and `e.message` work without a prelude file.
    fn builtin_error(&mut self) {
        let declared = self.graph.units.iter().any(|u| {
            crate::loader::top_level(&u.program.body)
                .iter()
                .filter_map(|t| t.as_class())
                .any(|(_, name)| name == "Error")
        });
        if declared {
            return;
        }
        self.taken.insert("Error".into());
        for s in &mut self.a.class_scope {
            s.insert("Error".into(), "Error".into());
        }
        self.a.class_order.push("Error".into());
        self.a.classes.insert(
            "Error".into(),
            ClassInfo {
                name: "Error".into(),
                base: None,
                vslots: vec![],
                polymorphic: false,
                getters: HashMap::new(),
                setters: HashMap::new(),
                statics: vec![],
                static_methods: HashMap::new(),
                fields: vec![Field { name: "message".into(), ty: Ty::Str, repr: Repr::F64 }],
                methods: HashMap::new(),
                ctor: Some(vec![Ty::Str]),
                has_ctor: true,
                ctor_repr: vec![Repr::F64],
                ctor_min: 1,
                size: 8,
            },
        );
        self.a.builtin_error = true;
    }

    /// `AggregateError`, which is what `Promise.any` rejects with when every
    /// input rejected. An ordinary class extending `Error`, with the reasons in
    /// an `errors` field.
    ///
    /// Synthesised only where the program can reach it. Declaring it makes
    /// `Error` polymorphic, which puts a vtable pointer in front of every
    /// `Error` in the program, and no program should pay that for a class it
    /// never names. The test is textual because it has to run before anything
    /// is collected: a false positive costs one class nothing else refers to.
    fn builtin_aggregate_error(&mut self) {
        if !self.a.builtin_error || self.a.classes.contains_key("AggregateError") {
            return;
        }
        let reaches = self.graph.units.iter().any(|u| {
            u.source.contains("AggregateError") || u.source.contains(".any")
        });
        if !reaches {
            return;
        }
        self.taken.insert("AggregateError".into());
        for s in &mut self.a.class_scope {
            s.insert("AggregateError".into(), "AggregateError".into());
        }
        self.a.class_order.push("AggregateError".into());
        // Extending `Error` makes both ends polymorphic. The pass that does
        // this walks the classes the program declares, and a synthesised one
        // is not among them, so it says so here instead. Without it `Error`
        // keeps `message` at offset zero while `AggregateError` has a vtable
        // in front of it, and the two disagree about where the field is.
        if let Some(b) = self.a.classes.get_mut("Error") {
            b.polymorphic = true;
        }
        self.a.classes.insert(
            "AggregateError".into(),
            ClassInfo {
                name: "AggregateError".into(),
                base: Some("Error".into()),
                vslots: vec![],
                polymorphic: true,
                getters: HashMap::new(),
                setters: HashMap::new(),
                statics: vec![],
                static_methods: HashMap::new(),
                // `message` is inherited from `Error` and prepended by the
                // hierarchy pass, so only the new field is named here.
                fields: vec![Field {
                    name: "errors".into(),
                    ty: Ty::Array(Box::new(Ty::Class("Error".into()))),
                    repr: Repr::F64,
                }],
                methods: HashMap::new(),
                ctor: None,
                has_ctor: false,
                ctor_repr: vec![],
                ctor_min: 0,
                size: 8,
            },
        );
    }

    /// `CancellationError`, which is what a task cancelled with no reason of
    /// its own throws: a group cancelling its children, rather than an
    /// `abort(reason)` that says what to throw.
    ///
    /// Synthesised on the same terms as `AggregateError`, and for the same
    /// reason: extending `Error` makes it polymorphic, which puts a vtable
    /// pointer in front of every `Error` in the program, and no program should
    /// pay that for a class it cannot reach.
    fn builtin_cancellation_error(&mut self) {
        if !self.a.builtin_error || self.a.classes.contains_key("CancellationError") {
            return;
        }
        let reaches = self.graph.units.iter().any(|u| {
            u.source.contains("CancellationError")
                || u.source.contains("AbortController")
                || u.source.contains("AbortSignal")
                // A group cancels what it started when a child fails or the
                // body gives up, and a child cancelled that way has no reason
                // of its own, so this is what it throws.
                || u.source.contains("taskGroup")
        });
        if !reaches {
            return;
        }
        self.taken.insert("CancellationError".into());
        for s in &mut self.a.class_scope {
            s.insert("CancellationError".into(), "CancellationError".into());
        }
        self.a.class_order.push("CancellationError".into());
        if let Some(b) = self.a.classes.get_mut("Error") {
            b.polymorphic = true;
        }
        self.a.classes.insert(
            "CancellationError".into(),
            ClassInfo {
                name: "CancellationError".into(),
                base: Some("Error".into()),
                vslots: vec![],
                polymorphic: true,
                getters: HashMap::new(),
                setters: HashMap::new(),
                statics: vec![],
                static_methods: HashMap::new(),
                // `message` is inherited and prepended by the hierarchy pass.
                fields: vec![],
                methods: HashMap::new(),
                ctor: None,
                has_ctor: false,
                ctor_repr: vec![],
                ctor_min: 0,
                size: 8,
            },
        );
    }

    /// Every `enum`, with each member's value worked out. Nothing about an
    /// enum survives to run time: a member read is a constant, and the reverse
    /// lookup is a constant array.
    fn collect_enums(&mut self, body: &'a [Statement<'a>]) {
        let file = self.file as usize;
        for stmt in crate::loader::top_level(body).iter().filter_map(|t| t.as_stmt()) {
            let Statement::TSEnumDeclaration(d) = stmt else { continue };
            let local = d.id.name.as_str().to_string();
            let key = self.unique(&local);
            self.a.enum_scope[file].insert(local, key.clone());

            let mut members: Vec<(String, EnumVal)> = Vec::new();
            let mut next = 0f64;
            for m in &d.body.members {
                let name = match &m.id {
                    TSEnumMemberName::Identifier(i) => i.name.as_str().to_string(),
                    TSEnumMemberName::String(sl) | TSEnumMemberName::ComputedString(sl) => {
                        sl.value.as_str().to_string()
                    }
                    TSEnumMemberName::ComputedTemplateString(t) => {
                        self.err(m.span, "a computed enum member name is not supported");
                        let _ = t;
                        continue;
                    }
                };
                let val = match &m.initializer {
                    None => {
                        let v = EnumVal::Num(next);
                        next += 1.0;
                        v
                    }
                    Some(e) => match enum_literal(e) {
                        Some(EnumVal::Num(x)) => {
                            next = x + 1.0;
                            EnumVal::Num(x)
                        }
                        Some(other) => other,
                        None => {
                            self.err(
                                m.span,
                                "an enum member needs a literal value; a computed one is not known at compile time",
                            );
                            continue;
                        }
                    },
                };
                members.push((name, val));
            }
            let info = EnumInfo { members };
            if !info.members.is_empty() && !info.numeric()
                && info.members.iter().any(|(_, v)| matches!(v, EnumVal::Num(_))) {
                    self.err(d.span, "an enum here is all numbers or all strings, not both");
                }
            self.a.enums.insert(key, info);
        }
    }

    /// Registers every class name. Names come before members everywhere,
    /// because an interface may hold a class and a class may hold an
    /// interface, and neither has to be written first.
    fn declare_classes(&mut self, body: &'a [Statement<'a>]) {
        let file = self.file as usize;
        let classes: Vec<(&'a Class<'a>, &'a str)> =
            crate::loader::top_level(body).iter().filter_map(|t| t.as_class()).collect();
        for (class, local) in &classes {
            if local.is_empty() {
                self.err(class.span, "anonymous classes are not supported");
                continue;
            }
            let local = (*local).to_string();
            let name = self.unique(&local);
            self.a.class_scope[file].insert(local, name.clone());
            self.a.class_order.push(name.clone());
            self.a.classes.insert(
                name.clone(),
                ClassInfo {
                    name,
                    base: None,
                    vslots: vec![],
                    polymorphic: false,
                    getters: HashMap::new(),
                    setters: HashMap::new(),
                    statics: vec![],
                    static_methods: HashMap::new(),
                    fields: vec![],
                    methods: HashMap::new(),
                    ctor: None,
                    has_ctor: false,
                    ctor_repr: vec![],
                    ctor_min: 0,
                    size: 0,
                },
            );
        }

    }

    fn define_classes(&mut self, body: &'a [Statement<'a>]) {
        let classes: Vec<(&'a Class<'a>, &'a str)> =
            crate::loader::top_level(body).iter().filter_map(|t| t.as_class()).collect();
        // Bases are recorded before members so a subclass may be declared
        // before the class it extends.
        for (class, local) in &classes {
            let Some(h) = &class.heritage else { continue };
            let Some(name) = self.class_key(local).cloned() else { continue };
            let Expression::Identifier(sup) = &h.expression else {
                self.err(class.span, "a base class must be named directly");
                continue;
            };
            let Some(base) = self.class_key(sup.name.as_str()).cloned() else {
                self.err(class.span, format!("unknown base class `{}`", sup.name));
                continue;
            };
            if let Some(c) = self.a.classes.get_mut(&name) {
                c.base = Some(base.clone());
                c.polymorphic = true;
            }
            if let Some(b) = self.a.classes.get_mut(&base) {
                b.polymorphic = true;
            }
        }
        for (class, local) in &classes {
            let Some(name) = self.class_key(local).cloned() else { continue };
            let mut fields: Vec<Field> = Vec::new();
            let mut methods = HashMap::new();
            let mut getters = HashMap::new();
            let mut setters = HashMap::new();
            let mut ctor = None;
            let mut ctor_repr = vec![];
            let mut ctor_min = 0usize;
            let mut statics: Vec<Field> = Vec::new();
            let mut static_methods: HashMap<String, String> = HashMap::new();
            for el in &class.body.body {
                match el {
                    ClassElement::PropertyDefinition(p) => {
                        let Some(fname) = field_name(&p.key) else {
                            self.err(p.span, "computed field names are not supported");
                            continue;
                        };
                        let ty = match &p.type_annotation {
                            Some(a) => self.resolve(&a.type_annotation),
                            None => {
                                self.err(p.span, "field needs a type annotation");
                                Ty::Num
                            }
                        };
                        if p.r#static {
                            statics.push(Field { name: fname, ty, repr: Repr::Int });
                        } else {
                            fields.push(Field { name: fname, ty, repr: Repr::Int });
                        }
                    }
                    ClassElement::MethodDefinition(m) if m.r#static => {
                        let f = &m.value;
                        if m.kind != MethodDefinitionKind::Method {
                            self.err(m.span, "only static methods are supported, not static accessors");
                            continue;
                        }
                        let Some(mname) = prop_name(&m.key) else {
                            self.err(m.span, "computed method names are not supported");
                            continue;
                        };
                        let params = self.param_types(&f.params);
                        let ret = match &f.return_type {
                            Some(a) => self.resolve(&a.type_annotation),
                            None => Ty::Void,
                        };
                        let n = params.len();
                        // A static and an instance method may share a name, so
                        // the two cannot share a symbol. The signature lives in
                        // `fns` like any other function's, which is what makes
                        // the representation fixpoint reach it.
                        let key = format!("{name}.static.{mname}");
                        if f.generator {
                            self.err(
                                m.span,
                                "a generator method is not supported yet: write it as a `function*` or an `async function*` and call that",
                            );
                        }
                        static_methods.insert(mname.clone(), key.clone());
                        let ret = unwrap_async(ret, f.r#async);
                        self.a.fns.insert(
                            key.clone(),
                            FnSig {
                                min_args: required_args(&f.params),
                                rest: f.params.rest.is_some(),
                                is_async: f.r#async,
                                is_generator: false,
                                yields: Ty::Void,
                                ll_name: format!("@ts.{key}"),
                                params,
                                ret,
                                param_repr: vec![Repr::Int; n],
                                ret_repr: Repr::Int,
                            },
                        );
                    }
                    ClassElement::MethodDefinition(m) => {
                        let f = &m.value;
                        let params = self.param_types(&f.params);
                        match m.kind {
                            MethodDefinitionKind::Constructor => {
                                if f.params.rest.is_some() {
                                    self.err(
                                        m.span,
                                        "a constructor cannot take a rest parameter yet",
                                    );
                                }
                                ctor_repr = vec![Repr::Int; params.len()];
                                ctor_min = required_args(&f.params);
                                ctor = Some(params);
                            }
                            MethodDefinitionKind::Method => {
                                let Some(mname) = prop_name(&m.key) else {
                                    self.err(m.span, "computed method names are not supported");
                                    continue;
                                };
                                let ret = match &f.return_type {
                                    Some(a) => self.resolve(&a.type_annotation),
                                    None => Ty::Void,
                                };
                                // The body returns `T`; callers see
                                // `Promise<T>`, exactly as for a function.
                                let ret = unwrap_async(ret, f.r#async);
                                if f.generator {
                                    self.err(
                                        m.span,
                                        "a generator method is not supported yet: write it as a `function*` or an `async function*` and call that",
                                    );
                                }
                                let n = params.len();
                                methods.insert(
                                    mname.clone(),
                                    FnSig {
                                        min_args: required_args(&f.params),
                                        rest: f.params.rest.is_some(),
                                        is_async: f.r#async,
                                        is_generator: false,
                                        yields: Ty::Void,
                                        ll_name: format!("@ts.{name}.{mname}"),
                                        params,
                                        ret,
                                        param_repr: vec![Repr::Int; n],
                                        ret_repr: Repr::Int,
                                    },
                                );
                            }
                            MethodDefinitionKind::Get | MethodDefinitionKind::Set => {
                                let Some(pname) = prop_name(&m.key) else { continue };
                                let is_get = m.kind == MethodDefinitionKind::Get;
                                let ret = match &f.return_type {
                                    Some(a) => self.resolve(&a.type_annotation),
                                    None if is_get => {
                                        self.err(m.span, "a getter needs a return type");
                                        Ty::Num
                                    }
                                    None => Ty::Void,
                                };
                                let n = params.len();
                                let sig = FnSig {
                                    min_args: n,
                                    rest: false,
                                    is_async: false,
                                    is_generator: false,
                                    yields: Ty::Void,
                                    ll_name: format!(
                                        "@ts.{name}.{}{pname}",
                                        if is_get { "get$" } else { "set$" }
                                    ),
                                    params,
                                    ret,
                                    param_repr: vec![Repr::F64; n],
                                    ret_repr: Repr::F64,
                                };
                                if is_get {
                                    getters.insert(pname, sig);
                                } else {
                                    setters.insert(pname, sig);
                                }
                            }
                        }
                    }
                    _ => self.err(el.span(), "unsupported class element"),
                }
            }
            let c = self.a.classes.get_mut(&name).unwrap();
            c.statics = statics;
            c.static_methods = static_methods;
            c.fields = fields;
            c.methods = methods;
            c.getters = getters;
            c.setters = setters;
            c.has_ctor = ctor.is_some() || has_field_inits(class);
            c.ctor = ctor;
            c.ctor_repr = ctor_repr;
            c.ctor_min = ctor_min;
        }
    }

    /// Flattens each class against its base: fields are laid out base-first so
    /// a `Derived*` is also a valid `Base*`, inherited members become visible,
    /// and every method reachable on the class gets a dispatch slot. An
    /// override keeps the slot its base assigned.
    fn resolve_hierarchy(&mut self) {
        let order = self.a.class_order.clone();
        let mut done: HashSet<String> = HashSet::new();
        for name in &order {
            self.flatten_class(name, &mut done, &mut Vec::new());
        }
    }

    fn flatten_class(&mut self, name: &str, done: &mut HashSet<String>, chain: &mut Vec<String>) {
        if done.contains(name) {
            return;
        }
        if chain.iter().any(|c| c == name) {
            let span = Span::default();
            self.err(span, format!("`{name}` inherits from itself"));
            done.insert(name.to_string());
            return;
        }
        let Some(base) = self.a.classes.get(name).and_then(|c| c.base.clone()) else {
            let vslots: Vec<String> = {
                let c = &self.a.classes[name];
                let mut m: Vec<String> = c.methods.keys().cloned().collect();
                m.sort();
                m
            };
            if let Some(c) = self.a.classes.get_mut(name) {
                c.vslots = vslots;
            }
            done.insert(name.to_string());
            return;
        };
        chain.push(name.to_string());
        self.flatten_class(&base, done, chain);
        chain.pop();

        let b = self.a.classes[&base].clone();
        let c = self.a.classes.get_mut(name).unwrap();
        // Base fields come first so the prefix layouts agree.
        let own = std::mem::take(&mut c.fields);
        let mut fields = b.fields.clone();
        for f in own {
            if let Some(existing) = fields.iter_mut().find(|x| x.name == f.name) {
                *existing = f;
            } else {
                fields.push(f);
            }
        }
        c.fields = fields;
        for (k, v) in &b.methods {
            c.methods.entry(k.clone()).or_insert_with(|| v.clone());
        }
        for (k, v) in &b.getters {
            c.getters.entry(k.clone()).or_insert_with(|| v.clone());
        }
        for (k, v) in &b.setters {
            c.setters.entry(k.clone()).or_insert_with(|| v.clone());
        }
        // A base with a constructor gives one to a derived class that declares
        // none, and a base with field initialisers alone gives it a body to
        // call even though there are no parameters to inherit.
        c.has_ctor = c.has_ctor || b.has_ctor;
        if c.ctor.is_none() {
            c.ctor = b.ctor.clone();
            c.ctor_repr = b.ctor_repr.clone();
            c.ctor_min = b.ctor_min;
        }
        let mut slots = b.vslots.clone();
        let mut extra: Vec<String> = c
            .methods
            .keys()
            .filter(|m| !slots.contains(m))
            .cloned()
            .collect();
        extra.sort();
        slots.append(&mut extra);
        c.vslots = slots;
        c.polymorphic = true;
        done.insert(name.to_string());
    }

    /// Whether `sub` is `base` or inherits from it.
    pub fn derives_from(a: &Analysis, sub: &str, base: &str) -> bool {
        let mut cur = Some(sub.to_string());
        while let Some(n) = cur {
            if n == base {
                return true;
            }
            cur = a.classes.get(&n).and_then(|c| c.base.clone());
        }
        false
    }

    /// Struct size depends on field representations, so it is recomputed after
    /// the fixpoint settles.
    pub fn finish_layouts(a: &mut Analysis) {
        for sh in &mut a.shapes {
            // Structural types keep a uniform representation: two shapes that
            // compare equal must also have the same machine layout.
            for f in &mut sh.fields {
                f.repr = Repr::F64;
            }
            let mut size = 0u64;
            let mut al = 1u64;
            for f in &sh.fields {
                let (fs, fa) = f.ty.layout(f.repr);
                size = size.div_ceil(fa) * fa + fs;
                al = al.max(fa);
            }
            sh.size = (size.div_ceil(al) * al).max(1);
        }
        for name in a.class_order.clone() {
            let c = a.classes.get_mut(&name).unwrap();
            let mut size: u64 = if c.polymorphic { 8 } else { 0 };
            let mut max_align: u64 = if c.polymorphic { 8 } else { 1 };
            for f in &c.fields {
                let (s, al) = f.ty.layout(f.repr);
                size = size.div_ceil(al) * al + s;
                max_align = max_align.max(al);
            }
            c.size = (size.div_ceil(max_align) * max_align).max(1);
        }
    }

    fn collect_fns(&mut self, body: &'a [Statement<'a>]) {
        let file = self.file as usize;
        let fns: Vec<&'a Function<'a>> =
            crate::loader::top_level(body).iter().filter_map(|t| t.as_fn()).collect();
        for f in fns {
            let Some(id) = &f.id else {
                self.err(f.span, "function needs a name");
                continue;
            };
            let local = id.name.as_str().to_string();
            let name = self.unique(&local);
            self.a.fn_scope[file].insert(local, name.clone());
            let params = self.param_types(&f.params);
            let declared = match &f.return_type {
                Some(a) => self.resolve(&a.type_annotation),
                None => Ty::Void,
            };
            // The body returns `T`; callers see `Promise<T>`. A generator's
            // body returns nothing at all: what it hands over goes through
            // `yield`, and the declared `Generator<T>` says what that is. An
            // `async function*` is annotated `AsyncGenerator<T>` and is the
            // same state machine, suspending at `await` as well.
            let yields = match (&declared, f.generator, f.r#async) {
                (Ty::Gen(t), true, false) => (**t).clone(),
                (Ty::AsyncGen(t), true, true) => (**t).clone(),
                (_, true, false) => {
                    self.err(f.span, "a generator function needs a `Generator<T>` return type");
                    Ty::Num
                }
                (_, true, true) => {
                    self.err(
                        f.span,
                        "an `async function*` needs an `AsyncGenerator<T>` return type",
                    );
                    Ty::Num
                }
                _ => Ty::Void,
            };
            let ret = if f.generator {
                Ty::Void
            } else {
                unwrap_async(declared, f.r#async)
            };
            let n = params.len();
            self.a.fns.insert(
                name.clone(),
                FnSig {
                    min_args: required_args(&f.params),
                    rest: f.params.rest.is_some(),
                    is_async: f.r#async,
                    is_generator: f.generator,
                    yields,
                    ll_name: format!("@ts.{name}"),
                    params,
                    ret,
                    param_repr: vec![Repr::Int; n],
                    ret_repr: Repr::Int,
                },
            );
        }
    }
}

/// The number an array-index-like key names, if it is one.
fn key_index(s: &str) -> Option<u64> {
    if s.is_empty() || s.len() > 19 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if s.len() > 1 && s.starts_with('0') {
        return None;
    }
    s.parse().ok()
}

/// JavaScript's own property order: an integer-like key comes first and in
/// ascending numeric order, everything else in the order it was written.
/// The three shapes `JSON.stringify` refuses, written out rather than built
/// inline so the wrapping does not change what a program reads.
const RECURSIVE_JSON: &str = "a layout that contains itself is not written yet: the walk is emitted where the call is, so it has nowhere to stop";
const CONFLICTING_JSON: &str = "this layout was written with more than one property order, so it has no single order to write it as JSON in";
const UNDEFINED_JSON: &str = "`JSON.stringify` of `undefined` answers `undefined` rather than a string, which is not a value this can hold";

/// Two spellings of one layout's property order, merged where they agree.
///
/// An annotation names every property and a literal names the ones it wrote,
/// so `{ a: 1 }` against `{ a: number; b?: string }` is `[a]` against `[a, b]`
/// and the two do not conflict: one is the other with an optional left out.
/// What conflicts is two orders that disagree about a property they both have,
/// and that is what has no single answer.
fn merge_keys(a: &[String], b: &[String]) -> Option<Vec<String>> {
    if a == b {
        return Some(a.to_vec());
    }
    if subsequence(b, a) {
        return Some(a.to_vec());
    }
    if subsequence(a, b) {
        return Some(b.to_vec());
    }
    None
}

fn subsequence(small: &[String], big: &[String]) -> bool {
    let mut it = big.iter();
    small.iter().all(|n| it.any(|m| m == n))
}

/// Whether a class body writes a value beside a field, which is a constructor
/// body whether or not one was declared.
pub fn has_field_inits(class: &Class<'_>) -> bool {
    class.body.body.iter().any(|el| {
        matches!(el, ClassElement::PropertyDefinition(pd) if pd.value.is_some())
    })
}

fn js_key_order(names: Vec<String>) -> Vec<String> {
    let mut indices: Vec<String> =
        names.iter().filter(|n| key_index(n).is_some()).cloned().collect();
    indices.sort_by_key(|s| key_index(s).unwrap_or(u64::MAX));
    let rest = names.into_iter().filter(|n| key_index(n).is_none());
    indices.into_iter().chain(rest).collect()
}

/// Layout order, which is canonical rather than written: an integer-like key
/// by its number, everything else alphabetically. Two literals that spell the
/// same properties in different orders therefore share one set of offsets, and
/// a tuple, whose keys are its positions, keeps them in order.
fn layout_cmp(a: &Field, b: &Field) -> std::cmp::Ordering {
    match (key_index(&a.name), key_index(&b.name)) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.name.cmp(&b.name),
    }
}

/// The value of an enum member's initialiser, where it is a literal.
fn enum_literal(e: &Expression<'_>) -> Option<EnumVal> {
    match e {
        Expression::NumericLiteral(n) => Some(EnumVal::Num(n.value)),
        Expression::StringLiteral(s) => Some(EnumVal::Str(s.value.as_str().to_string())),
        Expression::ParenthesizedExpression(p) => enum_literal(&p.expression),
        Expression::UnaryExpression(u) => match (u.operator, enum_literal(&u.argument)) {
            (UnaryOperator::UnaryNegation, Some(EnumVal::Num(x))) => Some(EnumVal::Num(-x)),
            (UnaryOperator::UnaryPlus, v) => v,
            _ => None,
        },
        _ => None,
    }
}

/// The text of a string literal, where the expression is one.
fn string_literal(e: &Expression<'_>) -> Option<String> {
    match e {
        Expression::StringLiteral(s) => Some(s.value.as_str().to_string()),
        Expression::ParenthesizedExpression(p) => string_literal(&p.expression),
        _ => None,
    }
}

fn is_import_meta(e: &Expression<'_>) -> bool {
    matches!(e, Expression::ImportMeta(_))
}

/// One argument of a call after a tuple spread has been written out.
enum Flat<'a> {
    Expr(&'a Expression<'a>),
    /// An element of a spread tuple, which has no expression of its own.
    Spread(Span, Ty),
}

fn export_name(n: &ModuleExportName<'_>) -> String {
    match n {
        ModuleExportName::IdentifierName(i) => i.name.as_str().to_string(),
        ModuleExportName::IdentifierReference(i) => i.name.as_str().to_string(),
        ModuleExportName::StringLiteral(l) => l.value.as_str().to_string(),
    }
}

/// The names one exported declaration introduces.
fn declared_names(d: &Declaration<'_>) -> Vec<String> {
    match d {
        Declaration::FunctionDeclaration(f) => {
            f.id.iter().map(|i| i.name.as_str().to_string()).collect()
        }
        Declaration::ClassDeclaration(c) => {
            c.id.iter().map(|i| i.name.as_str().to_string()).collect()
        }
        Declaration::TSTypeAliasDeclaration(t) => vec![t.id.name.as_str().to_string()],
        Declaration::TSInterfaceDeclaration(t) => vec![t.id.name.as_str().to_string()],
        Declaration::TSEnumDeclaration(t) => vec![t.id.name.as_str().to_string()],
        Declaration::VariableDeclaration(v) => v
            .declarations
            .iter()
            .filter_map(|x| match &x.id {
                BindingPattern::BindingIdentifier(i) => Some(i.name.as_str().to_string()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Parameters that must be supplied: everything before the first default or
/// optional marker.
/// What the body of a function returns, given what its signature says.
///
/// An `async` function's declared type is what the caller sees, and the body
/// returns what is inside it. Writing `Promise<T>` and returning `T` is the
/// only shape the language allows, so the two differ by exactly this.
fn unwrap_async(declared: Ty, is_async: bool) -> Ty {
    match (&declared, is_async) {
        (Ty::Promise(t), true) => (**t).clone(),
        _ => declared,
    }
}

pub fn required_args(params: &FormalParameters<'_>) -> usize {
    params
        .items
        .iter()
        .position(|p| p.initializer.is_some() || p.optional)
        .unwrap_or(params.items.len())
}

/// A field's name, including a `#private` one, which is an ordinary field
/// under a name no ordinary property can collide with.
pub fn field_name(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::PrivateIdentifier(p) => Some(format!("#{}", p.name)),
        other => prop_name(other),
    }
}

pub fn prop_name(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str().to_string()),
        PropertyKey::StringLiteral(s) => Some(s.value.as_str().to_string()),
        _ => None,
    }
}

pub fn is_integral(v: f64) -> bool {
    v.fract() == 0.0 && v.abs() < 9.007_199_254_740_992e15 && v.is_finite()
}

// ------------------------------------------------------- pass A: typecheck

impl<'a> Infer<'a> {
    fn typecheck(&mut self, program: &'a Program<'a>) {
        let tops = crate::loader::top_level(&program.body);
        for stmt in tops.iter().filter_map(|t| t.as_stmt()) {
            if let Statement::VariableDeclaration(d) = stmt {
                for decl in &d.declarations {
                    if let BindingPattern::BindingIdentifier(id) = &decl.id {
                        if let Some(s) = self.binding_sym(id) {
                            self.a.is_global.insert(s);
                        }
                    }
                }
            }
        }
        for top in &tops {
            match top {
                crate::loader::Top::Fn(f) => self.tc_function(f),
                crate::loader::Top::Class(c, name) => self.tc_class(c, name),
                crate::loader::Top::Stmt(other) => self.tc_stmt(other),
            }
        }
    }

    /// What a named function answers, where it did not say.
    ///
    /// A lambda has had this since it was written: the position it is written
    /// in names the type, or the first `return` does. A named function had
    /// neither and was `void` whatever it answered, so
    /// `function row(n: number) { return { n, sq: n * n }; }` could not be
    /// used at all. What that made awkward is exactly the thing this compiler
    /// is best at: an object with no interface declared for it and none
    /// needed, which is what every `JSON.stringify` of a result wants.
    ///
    /// The first `return` decides, which is the rule a lambda already follows.
    /// A second one of a different type is caught where the body is checked,
    /// against the type this settled on.
    fn infer_returns(&mut self, body: &'a [Statement<'a>]) {
        let fns: Vec<&'a Function<'a>> =
            crate::loader::top_level(body).iter().filter_map(|t| t.as_fn()).collect();
        for f in fns {
            // A generator says what it yields in its annotation and answers
            // nothing, so there is nothing here to find.
            if f.return_type.is_some() || f.generator {
                continue;
            }
            let Some(id) = &f.id else { continue };
            let Some(name) = self.fn_key(id.name.as_str()).cloned() else { continue };
            let Some(sig) = self.a.fns.get(&name).cloned() else { continue };
            if sig.ret != Ty::Void {
                continue;
            }
            let Some(fb) = &f.body else { continue };
            let quiet = std::mem::replace(&mut self.quiet, true);
            self.bind_params(&f.params, &sig.params);
            let prev = self.cur_fn.replace(FnKey::Free(name.clone()));
            let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
            let found = self.first_return_ty(&fb.statements);
            self.in_async = prev_async;
            self.cur_fn = prev;
            self.quiet = quiet;
            match found {
                Some(t) if t != Ty::Void && t != Ty::Never => {
                    if let Some(e) = self.a.fns.get_mut(&name) {
                        e.ret = t;
                    }
                }
                _ => {}
            }
        }
    }

    fn tc_function(&mut self, f: &'a Function<'a>) {
        let Some(id) = &f.id else { return };
        let Some(name) = self.fn_key(id.name.as_str()).cloned() else { return };
        let sig = self.a.fns[&name].clone();
        self.bind_params(&f.params, &sig.params);
        let prev = self.cur_fn.replace(FnKey::Free(name));
        let prev_yield = std::mem::replace(
            &mut self.yield_ty,
            sig.is_generator.then(|| sig.yields.clone()),
        );
        let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
        if let Some(body) = &f.body {
            self.tc_seq(&body.statements);
            if sig.ret != Ty::Void && !always_returns(&body.statements) {
                self.err(f.span, "not all code paths return a value");
            }
        } else {
            self.err(f.span, "function needs a body");
        }
        self.yield_ty = prev_yield;
        self.in_async = prev_async;
        self.cur_fn = prev;
    }

    fn tc_class(&mut self, class: &'a Class<'a>, name: &str) {
        let Some(cname) = self.class_key(name).cloned() else { return };
        for el in &class.body.body {
            if let ClassElement::PropertyDefinition(p) = el {
                if let Some(v) = &p.value {
                    let name = field_name(&p.key);
                    // A static initialiser runs with the class as `this`, not
                    // an instance, so nothing here binds one.
                    if p.r#static {
                        let want = name
                            .and_then(|n| self.a.static_field(&cname, &n))
                            .map(|(_, f)| f.ty);
                        let got = self.tc_expr(v, want.as_ref());
                        if let Some(w) = want {
                            self.check(v.span(), &got, &w);
                        }
                        continue;
                    }
                    let want =
                        name.and_then(|n| self.a.classes[&cname].field(&n).map(|(_, f)| f.ty.clone()));
                    self.this_sym.push(Ty::Class(cname.clone()));
                    let got = self.tc_expr(v, want.as_ref());
                    self.this_sym.pop();
                    if let Some(w) = want {
                        self.check(v.span(), &got, &w);
                    }
                }
            }
        }
        for el in &class.body.body {
            let ClassElement::MethodDefinition(m) = el else { continue };
            let f = &m.value;
            if m.r#static {
                let Some(mname) = prop_name(&m.key) else { continue };
                let Some(key) = self.a.static_key(&cname, &mname) else { continue };
                let sig = self.a.fns[&key].clone();
                self.bind_params(&f.params, &sig.params);
                let prev = self.cur_fn.replace(FnKey::Free(key));
                if let Some(b) = &f.body {
                    self.tc_seq(&b.statements);
                    if sig.ret != Ty::Void && !always_returns(&b.statements) {
                        self.err(m.span, "not all code paths return a value");
                    }
                }
                self.cur_fn = prev;
                continue;
            }
            self.this_sym.push(Ty::Class(cname.clone()));
            self.cur_class = Some(cname.clone());
            match m.kind {
                MethodDefinitionKind::Constructor => {
                    let params = self.a.classes[&cname].ctor.clone().unwrap_or_default();
                    self.bind_params(&f.params, &params);
                    let prev = self.cur_fn.replace(FnKey::Ctor(cname.clone()));
                    if let Some(b) = &f.body {
                        self.tc_seq(&b.statements);
                    }
                    self.cur_fn = prev;
                }
                MethodDefinitionKind::Method => {
                    let Some(mname) = prop_name(&m.key) else { continue };
                    let sig = self.a.classes[&cname].methods[&mname].clone();
                    self.bind_params(&f.params, &sig.params);
                    let prev = self.cur_fn.replace(FnKey::Method(cname.clone(), mname.clone()));
                    if let Some(b) = &f.body {
                        self.tc_seq(&b.statements);
                        if sig.ret != Ty::Void && !always_returns(&b.statements) {
                            self.err(m.span, "not all code paths return a value");
                        }
                    }
                    self.cur_fn = prev;
                }
                MethodDefinitionKind::Get | MethodDefinitionKind::Set => {
                    let Some(pname) = prop_name(&m.key) else {
                        self.cur_class = None;
                        self.this_sym.pop();
                        continue;
                    };
                    let table = if m.kind == MethodDefinitionKind::Get {
                        self.a.classes[&cname].getters.get(&pname).cloned()
                    } else {
                        self.a.classes[&cname].setters.get(&pname).cloned()
                    };
                    let Some(sig) = table else {
                        self.cur_class = None;
                        self.this_sym.pop();
                        continue;
                    };
                    self.bind_params(&f.params, &sig.params);
                    let prev = self
                        .cur_fn
                        .replace(FnKey::Method(cname.clone(), format!("$acc.{pname}")));
                    if let Some(b) = &f.body {
                        self.tc_seq(&b.statements);
                    }
                    self.cur_fn = prev;
                }
            }
            self.cur_class = None;
            self.this_sym.pop();
        }
    }

    fn bind_params(&mut self, params: &'a FormalParameters<'a>, tys: &[Ty]) {
        for (p, ty) in params.items.iter().zip(tys) {
            // A default value is an ordinary expression and needs typing, both
            // to check it and so codegen knows its representation.
            if let Some(init) = &p.initializer {
                let want = ty.inner().clone();
                let got = self.tc_expr(init, Some(&want));
                self.check_assign(init.span(), &got, &want);
            }
            self.bind_pattern(&p.pattern, ty.clone(), true);
        }
        // The rest is the last type, and it is an ordinary array binding.
        if let (Some(rest), Some(ty)) = (&params.rest, tys.get(params.items.len())) {
            self.bind_pattern(&rest.rest.argument, ty.clone(), true);
        }
    }

    fn check(&mut self, span: Span, got: &Ty, want: &Ty) {
        self.check_assign(span, got, want);
    }

    /// Structural compatibility. Shapes match when their field lists match,
    /// which is decidable because field order is canonical.
    pub fn compatible(&self, got: &Ty, want: &Ty) -> bool {
        if got.assignable_to(want) {
            return true;
        }
        match (got, want) {
            (Ty::Class(a), Ty::Class(b)) => Self::derives_from(&self.a, a, b),
            // A member of a union is a value of it. Nothing goes the other
            // way: which member a union holds is not known until it narrows.
            (Ty::Shape(i), Ty::Union(u)) => {
                self.a.unions[*u as usize].members.iter().any(|(_, s)| s == i)
            }
            (Ty::Shape(a), Ty::Shape(b)) => {
                let (sa, sb) = (&self.a.shapes[*a as usize], &self.a.shapes[*b as usize]);
                sa.fields.len() == sb.fields.len()
                    && sa.fields.iter().zip(&sb.fields).all(|(x, y)| {
                        x.name == y.name && self.compatible(&x.ty, &y.ty)
                    })
            }
            (g, Ty::Opt(w, _)) => self.compatible(g, w),
            // `never` is the bottom type: nothing ever produces a value of it,
            // so it stands in wherever a value is wanted. `Promise.reject`
            // hands back a `Promise<never>`, and that has to sit in an array
            // of `Promise<number>` the way TypeScript lets it.
            (Ty::Promise(a), Ty::Promise(b)) if **a == Ty::Never || **b == Ty::Never => true,
            (Ty::Promise(a), Ty::Promise(b)) => self.compatible(a, b),
            (Ty::Fn(a), Ty::Fn(b)) => {
                a.params.len() <= b.params.len()
                    && a.params.iter().zip(&b.params).all(|(x, y)| self.compatible(x, y))
                    && (b.ret == Ty::Void || self.compatible(&a.ret, &b.ret))
            }
            _ => false,
        }
    }

    fn check_assign(&mut self, span: Span, got: &Ty, want: &Ty) {
        if !self.compatible(got, want) {
            self.err(span, format!("expected `{want}`, found `{got}`"));
        }
    }

    fn tc_stmt(&mut self, stmt: &'a Statement<'a>) {
        match stmt {
            Statement::VariableDeclaration(decl) => self.tc_var_decl(decl),
            Statement::ExpressionStatement(e) => {
                self.tc_expr(&e.expression, None);
            }
            Statement::ReturnStatement(r) => {
                let want = self.cur_ret();
                match (&r.argument, want) {
                    (None, Ty::Void) => {}
                    (None, t) => self.err(r.span, format!("expected a `{t}` return value")),
                    (Some(e), Ty::Void) => {
                        self.tc_expr(e, None);
                        if self.yield_ty.is_some() {
                            self.err(
                                r.span,
                                "a generator's `return` value needs the second type parameter of `Generator`, which nothing here carries",
                            );
                        } else {
                            self.err(r.span, "this function returns void");
                        }
                    }
                    (Some(e), t) => {
                        let got = self.tc_expr(e, Some(&t));
                        // `return somePromise` inside an `async` function is
                        // an implicit await everywhere else. Here the body
                        // returns the value and the caller is handed the
                        // promise, so the two do not meet and the fix is to
                        // say so rather than to leave the reader with a type
                        // mismatch that reads like a mistake.
                        if self.in_async && matches!(got.inner(), Ty::Promise(inner) if **inner == t) {
                            self.err(
                                r.span,
                                format!("an `async` function here returns a `{t}` rather than a promise of one; write `return await ...`"),
                            );
                        } else {
                            self.check(e.span(), &got, &t);
                        }
                    }
                }
            }
            Statement::BlockStatement(b) => self.tc_seq(&b.body),
            Statement::IfStatement(s) => {
                self.tc_cond(&s.test);
                let saved = self.narrow(&s.test, true);
                self.tc_stmt(&s.consequent);
                self.unnarrow(saved);
                if let Some(a) = &s.alternate {
                    let saved = self.narrow(&s.test, false);
                    self.tc_stmt(a);
                    self.unnarrow(saved);
                }
            }
            Statement::WhileStatement(s) => {
                self.tc_cond(&s.test);
                let saved = self.narrow(&s.test, true);
                self.tc_stmt(&s.body);
                self.unnarrow(saved);
            }
            Statement::DoWhileStatement(s) => {
                self.tc_stmt(&s.body);
                self.tc_cond(&s.test);
            }
            Statement::ForStatement(s) => {
                match &s.init {
                    Some(ForStatementInit::VariableDeclaration(d)) => self.tc_var_decl(d),
                    Some(other) => {
                        if let Some(e) = other.as_expression() {
                            self.tc_expr(e, None);
                        }
                    }
                    None => {}
                }
                if let Some(t) = &s.test {
                    self.tc_cond(t);
                }
                self.tc_stmt(&s.body);
                if let Some(u) = &s.update {
                    self.tc_expr(u, None);
                }
            }
            Statement::ForOfStatement(s) => {
                let arr = self.tc_expr(&s.right, None);
                // Iterating one of these walks a null pointer, and the match
                // below reads through `inner()`, so without this a nullable
                // array is iterated as an array and the program dies at the
                // first element.
                if arr.nullish().is_some() {
                    self.err(
                        s.right.span(),
                        format!("`{arr}` may be null; use `!` or narrow it before iterating"),
                    );
                }
                let elem = match arr.inner() {
                    Ty::Array(e) | Ty::Iter(e) | Ty::Set(e) | Ty::Gen(e) => (**e).clone(),
                    // A typed array's element is a `number` whatever its
                    // width: the width is storage, and the load widens it.
                    Ty::TypedArray(_) => Ty::Num,
                    // An async generator hands over one promise per step, so
                    // it is reachable only through `for await`. Without the
                    // `await` the binding would be the step rather than the
                    // value, which is a wrong answer rather than a missing
                    // feature, so it is named here.
                    // A stream steps the same way and for the same reason:
                    // the next chunk is a promise, so the loop has to await it.
                    Ty::AsyncGen(e) | Ty::ReadableStream(e) => {
                        if !s.r#await {
                            self.err(
                                s.right.span(),
                                format!("`for await...of` is what walks an `{arr}`; a plain `for...of` cannot"),
                            );
                        }
                        (**e).clone()
                    }
                    Ty::Str => Ty::Str,
                    Ty::Map(k, v) => Ty::Tuple(vec![(**k).clone(), (**v).clone()]),
                    // The same pairs a `Map` walks, and for the same reason:
                    // a query is a list of name and value.
                    Ty::SearchParams => Ty::Tuple(vec![Ty::Str, Ty::Str]),
                    other => {
                        self.err(
                            s.right.span(),
                            format!("`for...of` needs an array, typed array, generator, iterator, set or string, got `{other}`"),
                        );
                        Ty::Num
                    }
                };
                // `for await (const v of xs)` waits on each element, so the
                // binding is what the element resolves to rather than the
                // promise itself.
                let elem = if s.r#await {
                    if !self.in_async {
                        self.err(s.span, "`for await` outside an async function");
                    }
                    match elem.inner() {
                        Ty::Promise(t) => (**t).clone(),
                        other => other.clone(),
                    }
                } else {
                    elem
                };
                if let ForStatementLeft::VariableDeclaration(d) = &s.left {
                    let mutable = d.kind != VariableDeclarationKind::Const;
                    self.bind_pattern(&d.declarations[0].id, elem, mutable);
                } else {
                    self.err(s.span, "`for...of` needs a `const`/`let` binding");
                }
                self.tc_stmt(&s.body);
            }
            // `for...in` enumerates property names, which for a layout are
            // the ones it declares and for an array are its indices written
            // out as strings. A `Map` keeps its entries somewhere that is not
            // a property, so enumerating one yields nothing at all, and a
            // program that wrote it meant `keys()`.
            Statement::ForInStatement(s) => {
                let obj = self.tc_expr(&s.right, None);
                match obj.inner() {
                    Ty::Shape(_) | Ty::Class(_) | Ty::Array(_) => {}
                    Ty::Map(..) | Ty::Set(_) => self.err(
                        s.right.span(),
                        format!("`for...in` enumerates properties, and `{}` keeps its entries elsewhere; iterate `keys()`", obj.inner()),
                    ),
                    other => self.err(
                        s.right.span(),
                        format!("`for...in` needs an object or an array, got `{other}`"),
                    ),
                }
                if let ForStatementLeft::VariableDeclaration(d) = &s.left {
                    let mutable = d.kind != VariableDeclarationKind::Const;
                    self.bind_pattern(&d.declarations[0].id, Ty::Str, mutable);
                } else {
                    self.err(s.span, "`for...in` needs a `const`/`let` binding");
                }
                self.tc_stmt(&s.body);
            }
            Statement::ThrowStatement(t) => {
                let ty = self.tc_expr(&t.argument, None);
                if !ty.is_ptr() {
                    self.err(t.span, format!("cannot throw a `{ty}`; throw an object"));
                }
            }
            Statement::TryStatement(t) => {
                self.tc_seq(&t.block.body);
                if let Some(f) = &t.finalizer {
                    self.tc_seq(&f.body);
                }
                if let Some(h) = &t.handler {
                    if let Some(param) = &h.param {
                        let BindingPattern::BindingIdentifier(id) = &param.pattern else {
                            self.err(h.span, "destructuring a catch parameter is not supported");
                            return;
                        };
                        let ty = match &param.type_annotation {
                            Some(a) => self.resolve(&a.type_annotation),
                            None => Ty::Class("Error".into()),
                        };
                        if let Some(sym) = self.binding_sym(id) {
                            self.a.var_ty.insert(sym, ty);
                            self.a.var_mut.insert(sym, false);
                        }
                    }
                    self.tc_seq(&h.body.body);
                }
            }
            Statement::SwitchStatement(s) => {
                let d = self.tc_expr(&s.discriminant, None);
                for case in &s.cases {
                    if let Some(t) = &case.test {
                        let got = self.tc_expr(t, Some(&d));
                        if !self.compatible(&got, &d) && !self.compatible(&d, &got) {
                            self.err(t.span(), format!("cannot compare `{got}` with `{d}`"));
                        }
                    }
                    for st in &case.consequent {
                        self.tc_stmt(st);
                    }
                }
            }
            Statement::LabeledStatement(l) => self.tc_stmt(&l.body),
            Statement::BreakStatement(_)
            | Statement::ContinueStatement(_)
            | Statement::EmptyStatement(_)
            | Statement::TSTypeAliasDeclaration(_)
            | Statement::TSInterfaceDeclaration(_)
            | Statement::TSEnumDeclaration(_)
            | Statement::ImportDeclaration(_)
            | Statement::ExportNamedDeclaration(_)
            | Statement::ExportFromDeclaration(_)
            | Statement::ExportAllDeclaration(_)
            | Statement::ExportDefaultDeclaration(_) => {}
            Statement::FunctionDeclaration(f) => {
                self.err(f.span, "nested functions need closure conversion; declare it at top level")
            }
            other => self.err(other.span(), "this statement is outside the supported subset"),
        }
    }

    fn cur_ret(&self) -> Ty {
        match &self.cur_fn {
            None | Some(FnKey::Ctor(_)) => Ty::Void,
            Some(FnKey::Free(n)) => self.a.fns.get(n).map(|f| f.ret.clone()).unwrap_or(Ty::Void),
            Some(FnKey::Method(c, m)) => {
                let ci = self.a.classes.get(c);
                if let Some(p) = m.strip_prefix("$acc.") {
                    return ci
                        .and_then(|ci| ci.getters.get(p))
                        .map(|s| s.ret.clone())
                        .unwrap_or(Ty::Void);
                }
                ci.and_then(|c| c.methods.get(m))
                    .map(|s| s.ret.clone())
                    .unwrap_or(Ty::Void)
            }
            Some(FnKey::Lambda(n)) => {
                self.a.lambdas.get(n).map(|l| l.ret.clone()).unwrap_or(Ty::Void)
            }
        }
    }

    fn tc_cond(&mut self, e: &'a Expression<'a>) {
        let t = self.tc_expr(e, None);
        if !(matches!(t, Ty::Bool | Ty::Num | Ty::Str) || t.is_opt() || t.is_ptr()) {
            self.err(e.span(), format!("`{t}` is not usable as a condition"));
        }
    }

    /// Binds every name a pattern introduces. Array elements are
    /// `T | undefined` because an array may be shorter than the pattern, which
    /// is what `tsc --noUncheckedIndexedAccess` says too.
    fn bind_pattern(&mut self, pat: &'a BindingPattern<'a>, ty: Ty, mutable: bool) {
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                if let Some(s) = self.binding_sym(id) {
                    self.a.var_ty.insert(s, ty);
                    self.a.var_mut.insert(s, mutable);
                }
            }
            BindingPattern::AssignmentPattern(ap) => {
                // A default removes `undefined` from what the binding can be.
                let inner = match ty.nullish() {
                    Some(n) if n.undef => {
                        let rest = Nullish { null: n.null, undef: false };
                        if rest.null {
                            ty.inner().clone().opt_with(rest)
                        } else {
                            ty.inner().clone()
                        }
                    }
                    _ => ty.clone(),
                };
                let got = self.tc_expr(&ap.right, Some(&inner));
                self.check_assign(ap.right.span(), &got, &inner);
                self.bind_pattern(&ap.left, inner, mutable);
            }
            BindingPattern::ObjectPattern(op) => {
                if op.rest.is_some() {
                    self.err(op.span, "rest properties are not supported");
                }
                for prop in &op.properties {
                    if prop.computed {
                        self.err(prop.span, "computed keys are not supported here");
                        continue;
                    }
                    let Some(name) = prop_name(&prop.key) else { continue };
                    let ft = self.tc_member_of(ty.clone(), &name, prop.span);
                    self.bind_pattern(&prop.value, ft, mutable);
                }
            }
            BindingPattern::ArrayPattern(ap) => {
                // `const [a, ...r] = xs` binds `r` to the rest as an array,
                // which is `xs.slice(n)`. A tuple source would give each of
                // the remaining elements its own type and there is nowhere to
                // put them, so that one is named rather than approximated.
                if let Some(rest) = &ap.rest {
                    match ty.inner() {
                        Ty::Array(e) => {
                            let t = Ty::Array(e.clone());
                            self.bind_pattern(&rest.argument, t, mutable);
                        }
                        other => self.err(
                            rest.span,
                            format!("a rest element of `{other}` is not supported"),
                        ),
                    }
                }
                if let Ty::Tuple(ts) = ty.inner() {
                    let ts = ts.clone();
                    for (i, el) in ap.elements.iter().enumerate() {
                        let Some(el) = el else { continue };
                        let t = ts.get(i).cloned().unwrap_or(Ty::Undef);
                        self.bind_pattern(el, t, mutable);
                    }
                    return;
                }
                let elem = match ty.inner() {
                    Ty::Array(e) => (**e).clone().opt(),
                    other => {
                        self.err(ap.span, format!("cannot destructure a `{other}` as an array"));
                        Ty::Num
                    }
                };
                for el in ap.elements.iter().flatten() {
                    self.bind_pattern(el, elem.clone(), mutable);
                }
            }
        }
    }

    fn tc_var_decl(&mut self, decl: &'a VariableDeclaration<'a>) {
        for d in &decl.declarations {
            // A declarator that names a module was bound when imports were
            // collected. There is no value to check.
            if self.module_binding(d) {
                continue;
            }
            let mutable = decl.kind != VariableDeclarationKind::Const;
            if !matches!(d.id, BindingPattern::BindingIdentifier(_)) {
                let ty = match (&d.type_annotation, &d.init) {
                    (Some(a), Some(e)) => {
                        let want = self.resolve(&a.type_annotation);
                        let got = self.tc_expr(e, Some(&want));
                        self.check_assign(e.span(), &got, &want);
                        want
                    }
                    (Some(a), None) => self.resolve(&a.type_annotation),
                    (None, Some(e)) => self.tc_expr(e, None),
                    (None, None) => {
                        self.err(d.span, "a destructuring declaration needs an initializer");
                        Ty::Num
                    }
                };
                self.bind_pattern(&d.id, ty, mutable);
                continue;
            }
            let BindingPattern::BindingIdentifier(id) = &d.id else { continue };
            let ty = match (&d.type_annotation, &d.init) {
                (Some(a), Some(e)) => {
                    let want = self.resolve(&a.type_annotation);
                    let got = self.tc_expr(e, Some(&want));
                    self.check(e.span(), &got, &want);
                    want
                }
                (Some(a), None) => self.resolve(&a.type_annotation),
                (None, Some(e)) => self.tc_expr(e, None),
                (None, None) => {
                    self.err(d.span, "declaration needs a type or an initializer");
                    Ty::Num
                }
            };
            if ty == Ty::Void {
                self.err(d.span, "cannot declare a variable of type void");
            }
            if let Some(s) = self.binding_sym(id) {
                self.a.var_ty.insert(s, ty);
                self.a
                    .var_mut
                    .insert(s, decl.kind != VariableDeclarationKind::Const);
            }
        }
    }
}

/// Conservative "every path returns" check: enough to catch the common shapes
/// without building a CFG.
fn always_returns(stmts: &[Statement<'_>]) -> bool {
    stmts.iter().any(stmt_returns)
}

fn stmt_returns(s: &Statement<'_>) -> bool {
    match s {
        Statement::ReturnStatement(_) | Statement::ThrowStatement(_) => true,
        Statement::BlockStatement(b) => always_returns(&b.body),
        Statement::IfStatement(i) => {
            i.alternate.as_ref().is_some_and(|a| stmt_returns(&i.consequent) && stmt_returns(a))
        }
        Statement::WhileStatement(w) => {
            matches!(&w.test, Expression::BooleanLiteral(b) if b.value) && !has_break(&w.body)
        }
        Statement::ForStatement(f) => f.test.is_none() && !has_break(&f.body),
        Statement::LabeledStatement(l) => stmt_returns(&l.body),
        // Exhaustive only when a `default` exists and no arm falls out.
        Statement::SwitchStatement(s) => {
            s.cases.iter().any(|c| c.test.is_none())
                && s.cases.iter().all(|c| c.consequent.is_empty() || always_returns(&c.consequent))
        }
        Statement::TryStatement(t) => {
            always_returns(&t.block.body)
                && t.handler.as_ref().is_none_or(|h| always_returns(&h.body.body))
        }
        _ => false,
    }
}

fn has_break(s: &Statement<'_>) -> bool {
    match s {
        Statement::BreakStatement(_) => true,
        Statement::BlockStatement(b) => b.body.iter().any(has_break),
        Statement::IfStatement(i) => {
            has_break(&i.consequent) || i.alternate.as_ref().is_some_and(has_break)
        }
        _ => false,
    }
}

// --------------------------------------------------- pass A: expressions

/// `Math` calls whose result is a whole number when their argument is one.
///
/// Not the same as "always integral", which is what this used to say and what
/// made `Math.floor(NaN)` answer 0 and `Math.floor(Infinity)` answer
/// 9223372036854775807: NaN, the infinities and negative zero are all whole
/// numbers by that reading and none of them fits an i64. An argument already
/// held as an integer is what rules them out, so the argument decides.
/// Whether a type annotation is the `const` of `as const`.
///
/// It is spelled as a type reference named `const`, which is not a type: it
/// asks for the narrowest type the expression can have. Everything this
/// compiler holds already has that type, so the assertion is the identity and
/// the only thing it must not do is look `const` up and fail.
fn is_const_assertion(t: &TSType<'_>) -> bool {
    matches!(t, TSType::TSTypeReference(r)
        if matches!(&r.type_name, TSTypeName::IdentifierReference(i) if i.name == "const"))
}

/// What `delete` was applied to, which decides whether it can mean anything.
enum DeleteTarget {
    /// A declared property whose type admits `undefined`, so a store of
    /// `undefined` is observably the same as removing it.
    Optional,
    /// A declared property that does not, named with its type.
    Fixed(String, Ty),
    /// A `Map` index, which has its own method.
    MapEntry,
    Other,
}

pub const MATH_INTEGRAL: &[&str] = &["floor", "ceil", "trunc", "round", "sign", "abs"];

impl<'a> Infer<'a> {
    fn tc_expr(&mut self, e: &'a Expression<'a>, hint: Option<&Ty>) -> Ty {
        let id = e.node_id();
        let t = self.tc_expr_inner(e, hint);
        self.set_ty(id, t)
    }

    fn tc_expr_inner(&mut self, e: &'a Expression<'a>, hint: Option<&Ty>) -> Ty {
        match e {
            Expression::NullLiteral(_) => Ty::Null,
            Expression::NumericLiteral(_) => Ty::Num,
            Expression::BooleanLiteral(_) => Ty::Bool,
            // A string literal takes a literal type only where one is wanted.
            // Everywhere else it is a `string`, so `let s = "a"` stays widened
            // the way `let` does in TypeScript. Giving it the literal type even
            // when it does not match the hint is deliberate: the error then
            // reads `expected "a", found "b"` rather than naming `string`.
            Expression::StringLiteral(sl) => match hint.map(Ty::inner) {
                Some(Ty::StrLit(_) | Ty::StrSet(_)) => {
                    Ty::StrLit(sl.value.as_str().to_string())
                }
                _ => Ty::Str,
            },
            Expression::TemplateLiteral(t) => {
                for x in &t.expressions {
                    let ty = self.tc_expr(x, None);
                    if matches!(ty, Ty::Array(_) | Ty::TypedArray(_) | Ty::Class(_) | Ty::Void) {
                        self.err(x.span(), format!("cannot interpolate a `{ty}`"));
                    }
                }
                Ty::Str
            }
            Expression::ParenthesizedExpression(p) => self.tc_expr(&p.expression, hint),
            Expression::TSNonNullExpression(p) => {
                let t = self.tc_expr(&p.expression, None);
                t.inner().clone()
            }
            Expression::TSAsExpression(a) => {
                // `as const` is not a type to reinterpret to: it asks for the
                // narrowest type the expression can have, which for everything
                // this compiler holds is the one it already has.
                if is_const_assertion(&a.type_annotation) {
                    return self.tc_expr(&a.expression, hint);
                }
                let want = self.resolve(&a.type_annotation);
                let got = self.tc_expr(&a.expression, Some(&want));
                if got != want && !(got.is_num() && want.is_num()) {
                    self.err(a.span, format!("cannot reinterpret `{got}` as `{want}`"));
                }
                want
            }
            // `satisfies` checks and changes nothing: the expression keeps its
            // own type, which is the whole difference from `as`.
            Expression::TSSatisfiesExpression(a) => {
                let want = self.resolve(&a.type_annotation);
                let got = self.tc_expr(&a.expression, Some(&want));
                self.check(a.expression.span(), &got, &want);
                got
            }
            Expression::Identifier(id) => match self.sym_of(id) {
                Some(s) => {
                    if self.cur_fn.is_some() && self.a.is_global.contains(&s) {
                        self.a.captured.insert(s);
                    }
                    if let Some(t) = self.narrowed.get(&format!("v{}", s.index())) {
                        return t.clone();
                    }
                    if let Some((module, member)) = self.a.imports.get(&s).cloned() {
                        if let Some(t) = crate::api::property(&module, &member) {
                            return t;
                        }
                    }
                    match self.a.var_ty.get(&s) {
                        Some(t) => t.clone(),
                        None => match self.fn_sig(id.name.as_str()) {
                            Some(f) => Ty::Fn(Box::new(crate::ty::FnTy {
                                params: f.params.clone(),
                                ret: f.ret.clone(),
                            })),
                            None => Ty::Num,
                        },
                    }
                }
                None if id.name == "undefined" => Ty::Undef,
                None if id.name == "NaN" => Ty::Num,
                None if id.name == "Infinity" => Ty::Num,
                None => {
                    self.err(id.span, format!("`{}` is not defined", id.name));
                    Ty::Num
                }
            },
            Expression::ThisExpression(t) => match self.this_sym.last() {
                Some(t) => t.clone(),
                None => {
                    self.err(t.span, "`this` outside a method");
                    Ty::Num
                }
            },
            // A chain is a wrapper; each link carries its own `optional`
            // flag. The link's own node needs its type recorded too, because
            // codegen looks the link up directly.
            Expression::ChainExpression(ch) => match &ch.expression {
                ChainElement::CallExpression(c) => {
                    let t = self.tc_call(c);
                    self.set_ty(c.node_id(), t)
                }
                ChainElement::TSNonNullExpression(t) => {
                    let r = self.tc_expr(&t.expression, hint).inner().clone();
                    self.set_ty(t.node_id(), r)
                }
                ChainElement::StaticMemberExpression(m) => {
                    let t = self.tc_static_member(m);
                    self.set_ty(m.node_id(), t)
                }
                ChainElement::ComputedMemberExpression(m) => {
                    let t = self.tc_computed_member(m, m.node_id());
                    self.set_ty(m.node_id(), t)
                }
                ChainElement::PrivateFieldExpression(p) => {
                    self.err(p.span, "private fields are not supported");
                    Ty::Num
                }
            },
            Expression::AwaitExpression(a) => {
                let t = self.tc_expr(&a.argument, None);
                match t.inner() {
                    Ty::Promise(inner) => (**inner).clone(),
                    other => other.clone(),
                }
            }
            // `yield v` hands `v` to whoever called `next()`. What comes back
            // in is always `undefined`, because `next(v)` with an argument is
            // an error: carrying the sent value would need the third parameter
            // of `Generator`, which nothing here reads.
            Expression::YieldExpression(y) => {
                let Some(want) = self.yield_ty.clone() else {
                    self.err(y.span, "`yield` outside a generator function");
                    return Ty::Undef;
                };
                // `yield* inner` hands over everything `inner` hands over.
                // Its own value is `inner`'s `return` value, which is always
                // `undefined` here because a generator that returns one is
                // rejected above.
                if y.delegate {
                    let Some(e) = &y.argument else {
                        self.err(y.span, "`yield*` needs something to delegate to");
                        return Ty::Undef;
                    };
                    let got = self.tc_expr(e, None);
                    let inner = match got.inner() {
                        Ty::Gen(t) | Ty::Array(t) | Ty::Iter(t) | Ty::Set(t) => (**t).clone(),
                        Ty::Str => Ty::Str,
                        // Delegating to an async generator suspends on every
                        // step, which only an `async function*` can do.
                        Ty::AsyncGen(t) => {
                            if !self.in_async {
                                self.err(
                                    e.span(),
                                    format!("`yield* {got}` suspends, so it needs an `async function*`"),
                                );
                            }
                            (**t).clone()
                        }
                        other => {
                            self.err(
                                e.span(),
                                format!("`yield*` needs a generator, array, iterator, set or string, got `{other}`"),
                            );
                            return Ty::Undef;
                        }
                    };
                    self.check_assign(e.span(), &inner, &want);
                    return Ty::Undef;
                }
                match &y.argument {
                    Some(e) => {
                        let got = self.tc_expr(e, Some(&want));
                        self.check_assign(e.span(), &got, &want);
                    }
                    None => {
                        if want != Ty::Undef && want != Ty::Void {
                            self.err(y.span, format!("`yield` here has to hand over a {want}"));
                        }
                    }
                }
                Ty::Undef
            }
            // `this.#x` is an ordinary field under a name no ordinary property
            // can collide with, so the layout carries it like any other.
            Expression::PrivateFieldExpression(p) => {
                let obj = self.tc_expr(&p.object, None);
                let name = format!("#{}", p.field.name);
                self.tc_member_of(obj.inner().clone(), &name, p.span)
            }
            // A tagged template is an ordinary call: the strings are a constant
            // this compiler knows, so the only arguments that survive to run
            // time are the interpolated values.
            Expression::TaggedTemplateExpression(t) => self.tc_tagged(t),
            Expression::SequenceExpression(sq) => {
                let last = sq.expressions.len().saturating_sub(1);
                let mut t = Ty::Undef;
                for (i, e) in sq.expressions.iter().enumerate() {
                    t = self.tc_expr(e, if i == last { hint } else { None });
                }
                t
            }
            Expression::UnaryExpression(u) => {
                let a = self.tc_expr(&u.argument, None);
                match u.operator {
                    UnaryOperator::LogicalNot => Ty::Bool,
                    UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus => {
                        if !a.is_num() {
                            self.err(u.span, format!("expected `number`, found `{a}`"));
                        }
                        Ty::Num
                    }
                    UnaryOperator::BitwiseNot => Ty::Num,
                    // `typeof` reads a tag no value here carries, so it is the
                    // static type spelled out. That is strictly better than an
                    // engine, which has to look.
                    UnaryOperator::Typeof => Ty::Str,
                    UnaryOperator::Void => Ty::Undef,
                    // A declared field has a fixed offset and cannot go away,
                    // so there is nothing to remove. What a program means by
                    // `delete o.a` is that reading it afterwards gives
                    // `undefined`, and where the field's type admits that, a
                    // store says the same thing and is observable the same
                    // way. Where it does not, the property is not optional and
                    // deleting it would leave the layout describing a value
                    // that is not there.
                    //
                    // A `Map` entry goes through `.delete(k)`, which is a
                    // different operation and not this one.
                    UnaryOperator::Delete => {
                        let field = self.delete_target(&u.argument);
                        match field {
                            DeleteTarget::Optional => {}
                            DeleteTarget::MapEntry => self.err(
                                u.span,
                                "`delete` removes a property, not an entry; use `.delete(k)`",
                            ),
                            DeleteTarget::Fixed(name, ty) => self.err(
                                u.span,
                                format!(
                                    "`delete` needs `{name}` to admit `undefined`, and it is `{ty}`"
                                ),
                            ),
                            DeleteTarget::Other => self.err(
                                u.span,
                                "`delete` is only defined on a declared property here",
                            ),
                        }
                        Ty::Bool
                    }
                }
            }
            Expression::BinaryExpression(b) => self.tc_binary(b),
            // `a || b` evaluates to one of its operands, not to a boolean.
            Expression::LogicalExpression(l) => {
                let lt = self.tc_expr(&l.left, hint);
                if !(matches!(lt, Ty::Bool | Ty::Num | Ty::Str) || lt.is_opt() || lt.is_ptr()) {
                    self.err(l.left.span(), format!("`{lt}` is not usable as a condition"));
                }
                // The left operand of `??` and the true branch of `||` have
                // already been tested, so the result cannot be nullish there.
                let narrowed = match l.operator {
                    LogicalOperator::And => lt.clone(),
                    _ => lt.inner().clone(),
                };
                let rt = self.tc_expr(&l.right, Some(&narrowed));
                match l.operator {
                    LogicalOperator::And => {
                        // `a && b` is `b` when `a` is truthy, else `a`.
                        if matches!(lt, Ty::Null | Ty::Undef) {
                            lt
                        } else if self.compatible(&lt, &rt) {
                            rt
                        } else if self.compatible(&rt, &lt) {
                            lt
                        } else {
                            self.err(
                                l.span,
                                format!("`&&` needs compatible operands, found `{lt}` and `{rt}`"),
                            );
                            rt
                        }
                    }
                    _ => {
                        // `null || x` and `undefined ?? x` are always `x`.
                        if matches!(narrowed, Ty::Null | Ty::Undef) {
                            rt
                        } else if self.compatible(&rt, &narrowed) {
                            narrowed
                        } else if self.compatible(&narrowed, &rt) {
                            rt
                        } else {
                            let op = if l.operator == LogicalOperator::Coalesce { "??" } else { "||" };
                            self.err(
                                l.span,
                                format!("`{op}` needs compatible operands, found `{lt}` and `{rt}`"),
                            );
                            rt
                        }
                    }
                }
            }
            Expression::ConditionalExpression(c) => {
                self.tc_cond(&c.test);
                let saved = self.narrow(&c.test, true);
                let a = self.tc_expr(&c.consequent, hint);
                self.unnarrow(saved);
                let saved = self.narrow(&c.test, false);
                // Both arms answer to the same context, so the second is typed
                // against the hint rather than against the first arm wherever
                // literal types are in play. Otherwise the first arm has
                // already narrowed to `"a"` and `cond ? "a" : "b"` cannot type.
                let lit_hint = hint.filter(|h| {
                    matches!(h.inner(), Ty::StrLit(_) | Ty::StrSet(_) | Ty::Union(_))
                });
                let b = self.tc_expr(&c.alternate, lit_hint.or(Some(&a)));
                self.unnarrow(saved);
                if let Some(j) = join_str_lits(&a, &b) {
                    return j;
                }
                // Two members of the same union are that union, not one of
                // them: `cond ? okShape : errShape` under a `Settled` hint
                // answers `Settled`.
                if let Some(h) = hint.map(Ty::inner) {
                    if matches!(h, Ty::Union(_))
                        && self.compatible(&a, h)
                        && self.compatible(&b, h)
                    {
                        return h.clone();
                    }
                }
                self.check(c.alternate.span(), &b, &a);
                a
            }
            Expression::AssignmentExpression(a) => {
                let target = self.tc_target(&a.left);
                match a.operator {
                    AssignmentOperator::Assign => {
                        let got = self.tc_expr(&a.right, Some(&target));
                        self.check(a.right.span(), &got, &target);
                    }
                    // Every arithmetic and bitwise operator the binary form
                    // has, because `x op= y` is `x = x op y`. Seven were
                    // missing here and in the emitter, so `a &= 1` was refused
                    // where `a & 1` was not.
                    AssignmentOperator::Addition
                    | AssignmentOperator::Subtraction
                    | AssignmentOperator::Multiplication
                    | AssignmentOperator::Division
                    | AssignmentOperator::Remainder
                    | AssignmentOperator::Exponential
                    | AssignmentOperator::BitwiseAnd
                    | AssignmentOperator::BitwiseOR
                    | AssignmentOperator::BitwiseXOR
                    | AssignmentOperator::ShiftLeft
                    | AssignmentOperator::ShiftRight
                    | AssignmentOperator::ShiftRightZeroFill => {
                        let got = self.tc_expr(&a.right, Some(&target));
                        let ok = (target.is_num() && got.is_num())
                            || (target == Ty::Str
                                && a.operator == AssignmentOperator::Addition
                                && !matches!(got, Ty::Array(_) | Ty::Class(_) | Ty::Void));
                        if !ok {
                            self.err(
                                a.span,
                                format!("`{}` is not defined for `{target}` and `{got}`",
                                    a.operator.as_str()),
                            );
                        }
                    }
                    // `a ??= b` stores only when the test fails, and the
                    // value it produces is whatever the target holds after.
                    AssignmentOperator::LogicalAnd
                    | AssignmentOperator::LogicalOr
                    | AssignmentOperator::LogicalNullish => {
                        let want = if a.operator == AssignmentOperator::LogicalNullish {
                            target.inner().clone()
                        } else {
                            target.clone()
                        };
                        let got = self.tc_expr(&a.right, Some(&want));
                        self.check(a.right.span(), &got, &want);
                        if a.operator == AssignmentOperator::LogicalNullish && !target.is_opt() {
                            self.err(a.span, format!("`{target}` is never nullish, so `??=` never stores"));
                        }
                        return want;
                    }
                }
                target
            }
            Expression::UpdateExpression(u) => {
                let t = self.tc_simple_target(&u.argument);
                if !t.is_num() {
                    self.err(u.span, format!("`++`/`--` needs a number, found `{t}`"));
                }
                Ty::Num
            }
            Expression::CallExpression(c) => self.tc_call(c),
            Expression::NewExpression(n) => self.tc_new(n),
            Expression::StaticMemberExpression(m) => self.tc_static_member(m),
            Expression::ComputedMemberExpression(m) => {
                self.tc_computed_member(m, e.node_id())
            }
            Expression::ArrayExpression(a) => {
                if let Some(Ty::Tuple(want)) = hint.map(|h| h.inner()) {
                    let want = want.clone();
                    if want.len() != a.elements.len() {
                        self.err(
                            a.span,
                            format!("expected {} tuple element(s), got {}", want.len(), a.elements.len()),
                        );
                    }
                    for (el, w) in a.elements.iter().zip(&want) {
                        if let Some(x) = el.as_expression() {
                            let got = self.tc_expr(x, Some(w));
                            self.check_assign(x.span(), &got, w);
                        }
                    }
                    return Ty::Tuple(want);
                }
                let elem = match hint {
                    Some(Ty::Array(e)) => Some((**e).clone()),
                    _ => None,
                };
                let mut inferred = elem.clone();
                for el in &a.elements {
                    if let ArrayExpressionElement::SpreadElement(sp) = el {
                        let t = self.tc_expr(&sp.argument, None);
                        let e = match t.inner() {
                            Ty::Array(x) | Ty::Iter(x) | Ty::Set(x) => (**x).clone(),
                            Ty::TypedArray(_) => Ty::Num,
                            Ty::Str => Ty::Str,
                            Ty::Map(k, v) => Ty::Tuple(vec![(**k).clone(), (**v).clone()]),
                            other => {
                                self.err(sp.span, format!("cannot spread a `{other}`"));
                                Ty::Num
                            }
                        };
                        match &inferred {
                            Some(w) => self.check(sp.span, &e, w),
                            None => inferred = Some(e),
                        }
                        continue;
                    }
                    let Some(x) = el.as_expression() else {
                        self.err(a.span, "array holes are not supported");
                        continue;
                    };
                    let t = self.tc_expr(x, inferred.as_ref());
                    match &inferred {
                        Some(w) => self.check(x.span(), &t, w),
                        None => inferred = Some(t),
                    }
                }
                match inferred {
                    Some(t) => Ty::Array(Box::new(t)),
                    None => {
                        self.err(a.span, "empty array literal needs a type annotation");
                        Ty::Array(Box::new(Ty::Num))
                    }
                }
            }
            Expression::ArrowFunctionExpression(f) => {
                let body = match &f.body {
                    ArrowFunctionBody::FunctionBody(b) => LamBody::Block(b),
                    other => LamBody::Expr(other.as_expression().unwrap()),
                };
                self.tc_lambda(
                    e.node_id(),
                    &f.params,
                    body,
                    f.return_type.as_deref(),
                    f.r#async,
                    hint,
                )
            }
            Expression::FunctionExpression(f) => {
                let Some(b) = &f.body else {
                    self.err(f.span, "function expression needs a body");
                    return Ty::Num;
                };
                // A generator has a state machine and a frame; a function
                // expression here is a closure over an environment and has
                // neither. Saying so beats the `yield` outside a generator
                // this would otherwise report from inside the body.
                if f.generator {
                    self.err(
                        f.span,
                        "a generator function expression is not supported yet: declare it as a `function*` and name it",
                    );
                    return Ty::Num;
                }
                self.tc_lambda(
                    e.node_id(),
                    &f.params,
                    LamBody::Block(b),
                    f.return_type.as_deref(),
                    f.r#async,
                    hint,
                )
            }
            Expression::ObjectExpression(o) => {
                // Under a union hint the literal answers to one member, and
                // which one is settled by the discriminant it writes. Without
                // this the fields get no hint at all, so `status: "fulfilled"`
                // stays a `string` and the literal matches no member.
                let want_shape = match hint.map(|h| h.inner()) {
                    Some(Ty::Shape(i)) => Some(*i),
                    Some(Ty::Union(u)) => {
                        let info = self.a.unions[*u as usize].clone();
                        let written = object_literal_str(o, &info.tag);
                        match written.as_deref().and_then(|v| info.member_of(v)) {
                            Some(i) => Some(i),
                            None => {
                                self.err(
                                    o.span,
                                    match written {
                                        Some(v) => format!(
                                            "no member of this union has `{}` of \"{v}\"",
                                            info.tag
                                        ),
                                        None => format!(
                                            "an object literal for a union has to write \
                                             its discriminant `{}` as a string literal, \
                                             so which member it is can be decided here",
                                            info.tag
                                        ),
                                    },
                                );
                                None
                            }
                        }
                    }
                    _ => None,
                };
                let want = want_shape.map(|i| self.a.shapes[i as usize].clone());
                let mut fields: Vec<Field> = Vec::new();
                for prop in &o.properties {
                    // `{ ...a, y: 2 }`. Every layout here is known at compile
                    // time, so a spread is the source's fields written out in
                    // place and nothing at run time enumerates anything. A
                    // later property of the same name replaces an earlier one,
                    // which is the order the standard gives.
                    let ObjectPropertyKind::ObjectProperty(pr) = prop else {
                        let ObjectPropertyKind::SpreadProperty(sp) = prop else { continue };
                        let from = self.tc_expr(&sp.argument, None);
                        let Ty::Shape(i) = from.inner() else {
                            self.err(
                                sp.span,
                                format!("spreading `{from}` needs an object with a declared layout"),
                            );
                            continue;
                        };
                        let Some(src) = self.a.shapes.get(*i as usize).cloned() else { continue };
                        for f in src.fields {
                            match fields.iter_mut().find(|g| g.name == f.name) {
                                Some(g) => g.ty = f.ty,
                                None => fields.push(f),
                            }
                        }
                        continue;
                    };
                    if pr.computed {
                        self.err(pr.span, "computed keys are not supported");
                        continue;
                    }
                    let Some(name) = prop_name(&pr.key) else {
                        self.err(pr.span, "unsupported property key");
                        continue;
                    };
                    let fhint = want.as_ref().and_then(|w| w.field(&name)).map(|(_, f)| f.ty.clone());
                    let got = self.tc_expr(&pr.value, fhint.as_ref());
                    let ty = match fhint {
                        Some(w) => {
                            self.check_assign(pr.value.span(), &got, &w);
                            w
                        }
                        None => got,
                    };
                    fields.push(Field { name, ty, repr: Repr::Int });
                }
                let written: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
                // Under a union hint the answer is the member layout, not the
                // union: assignability takes it the rest of the way, and the
                // narrower type is what a `const` should keep.
                let target = want_shape.map(Ty::Shape);
                if let (Some(w), Some(i)) = (&want, target.as_ref().or(hint.map(|h| h.inner()))) {
                    // Missing optional fields default to null, so the literal
                    // still has the declared layout.
                    let mut ok = true;
                    for f in &w.fields {
                        if !fields.iter().any(|g| g.name == f.name) && !f.ty.is_opt() {
                            self.err(o.span, format!("missing property `{}`", f.name));
                            ok = false;
                        }
                    }
                    for g in &fields {
                        if w.field(&g.name).is_none() {
                            self.err(o.span, format!("`{}` is not a declared property here", g.name));
                            ok = false;
                        }
                    }
                    if ok {
                        if let Ty::Shape(idx) = i {
                            self.note_key_order(*idx, written);
                        }
                        return i.clone();
                    }
                }
                Ty::Shape(self.intern_shape(fields))
            }
            other => {
                let what = match other {
                    Expression::ClassExpression(_) => Some(
                        "a class expression needs a name to hang a layout on; assign it to a `const` or declare the class",
                    ),
                    // `new.target` is the class as a value, and a class is not
                    // a value here: it is a layout and a set of functions, with
                    // nothing at run time to name it by.
                    Expression::NewTarget(_) => {
                        Some("`new.target` is the class as a value, and a class is not a value here")
                    }
                    Expression::RegExpLiteral(_) => {
                        Some("regular expressions are not supported")
                    }
                    Expression::BigIntLiteral(_) => Some("`bigint` is not supported"),
                    Expression::YieldExpression(_) => None,
                    _ => None,
                };
                match what {
                    Some(msg) => self.err(other.span(), msg),
                    None => {
                        self.err(other.span(), "this expression is outside the supported subset")
                    }
                }
                Ty::Num
            }
        }
    }

    fn tc_binary(&mut self, b: &'a BinaryExpression<'a>) -> Ty {
        use BinaryOperator as B;
        // The right of `instanceof` names a class, which is not a value here,
        // so it is read before either side is typed as one.
        if b.operator == B::Instanceof {
            let l = self.tc_expr(&b.left, None);
            let Some(target) = self.class_value(&b.right) else {
                self.err(b.span, "`instanceof` needs a class name on the right");
                return Ty::Bool;
            };
            match l.inner() {
                Ty::Class(_) => {}
                other => self.err(
                    b.span,
                    format!("`instanceof` needs an object on the left, found `{other}`"),
                ),
            }
            let _ = target;
            return Ty::Bool;
        }
        let l = self.tc_expr(&b.left, None);
        let r = self.tc_expr(&b.right, Some(&l));
        let printable =
            |t: &Ty| !matches!(t, Ty::Array(_) | Ty::TypedArray(_) | Ty::Class(_) | Ty::Void);
        match b.operator {
            // JS string coercion: `"n=" + 1` is a string. Kept because every
            // benchmark and every console.log in the wild relies on it.
            B::Addition if l == Ty::Str || r == Ty::Str => {
                if !printable(&l) || !printable(&r) {
                    self.err(b.span, format!("cannot concatenate `{l}` and `{r}`"));
                }
                Ty::Str
            }
            B::Addition | B::Subtraction | B::Multiplication | B::Division | B::Remainder
            | B::Exponential => {
                if !l.is_num() || !r.is_num() {
                    self.err(
                        b.span,
                        format!("operator `{}` is not defined for `{l}` and `{r}`", b.operator.as_str()),
                    );
                }
                Ty::Num
            }
            B::BitwiseAnd | B::BitwiseOR | B::BitwiseXOR | B::ShiftLeft | B::ShiftRight
            | B::ShiftRightZeroFill => {
                if !l.is_num() || !r.is_num() {
                    self.err(b.span, format!("bitwise operators need numbers, found `{l}` and `{r}`"));
                }
                Ty::Num
            }
            B::LessThan | B::LessEqualThan | B::GreaterThan | B::GreaterEqualThan => {
                if l != r || !(l.is_num() || l == Ty::Str) {
                    self.err(b.span, format!("cannot compare `{l}` with `{r}`"));
                }
                Ty::Bool
            }
            B::Equality | B::StrictEquality | B::Inequality | B::StrictInequality => {
                let nullish = |t: &Ty| matches!(t, Ty::Null | Ty::Undef);
                let null_cmp = (nullish(&l) && (r.is_opt() || r.is_ptr()))
                    || (nullish(&r) && (l.is_opt() || l.is_ptr()));
                if !null_cmp && !self.compatible(&l, &r) && !self.compatible(&r, &l) {
                    self.err(b.span, format!("cannot compare `{l}` with `{r}`"));
                }
                Ty::Bool
            }
            // `k in m` over a map is a slot lookup. Over an object it is a
            // question the layout already answers, so it folds, and the one
            // case it cannot answer is an optional property, where the type
            // does not say whether the slot was ever written.
            B::In => {
                match r.inner() {
                    // `in` asks whether an object has a property. A `Map` keeps
                    // its entries somewhere else entirely, so `"a" in m` is
                    // false however many times `m.set("a", ...)` was called,
                    // and a program that wrote it meant `has`.
                    Ty::Map(..) | Ty::Set(_) => self.err(
                        b.span,
                        format!("`in` tests properties, and `{}` keeps its entries elsewhere; use `.has(k)`", r.inner()),
                    ),
                    Ty::Shape(_) | Ty::Class(_) => {
                        let Some(name) = string_literal(&b.left) else {
                            self.err(b.span, "`in` over an object needs a literal property name");
                            return Ty::Bool;
                        };
                        let opt = match r.inner() {
                            Ty::Shape(i) => {
                                self.a.shapes[*i as usize].field(&name).map(|(_, f)| f.ty.is_opt())
                            }
                            Ty::Class(c) => {
                                self.a.classes.get(c).and_then(|ci| ci.field(&name)).map(|(_, f)| f.ty.is_opt())
                            }
                            _ => None,
                        };
                        if opt == Some(true) {
                            self.err(
                                b.span,
                                format!("`{name}` is optional here, so whether it is present is not something the layout records"),
                            );
                        }
                    }
                    other => self.err(b.span, format!("`in` is not defined for `{other}`")),
                }
                Ty::Bool
            }
            op => {
                self.err(b.span, format!("operator `{}` is not supported", op.as_str()));
                Ty::Num
            }
        }
    }

    fn tc_target(&mut self, t: &'a AssignmentTarget<'a>) -> Ty {
        match t {
            AssignmentTarget::AssignmentTargetIdentifier(id) => match self.sym_of(id) {
                Some(s) => {
                    if self.a.var_mut.get(&s) == Some(&false) {
                        self.err(id.span, format!("`{}` is a `const`", id.name));
                    }
                    if self.cur_fn.is_some() && self.a.is_global.contains(&s) {
                        self.a.captured.insert(s);
                    }
                    self.narrowed.remove(&format!("v{}", s.index()));
                    self.a.var_ty.get(&s).cloned().unwrap_or(Ty::Num)
                }
                None => {
                    self.err(id.span, format!("`{}` is not defined", id.name));
                    Ty::Num
                }
            },
            AssignmentTarget::StaticMemberExpression(m) => {
                if let Some(k) = self.member_key(m) {
                    self.narrowed.remove(&k);
                }
                if let Some(c) = self.class_value(&m.object) {
                    let prop = m.property.name.as_str();
                    return self.static_member_ty(&c, prop, m.span);
                }
                let obj = self.tc_expr(&m.object, None);
                let prop = m.property.name.as_str();
                if let Ty::Class(c) = obj.inner() {
                    let ci = self.a.classes.get(c);
                    if let Some(st) = ci.and_then(|ci| ci.setters.get(prop)) {
                        return st.params.first().cloned().unwrap_or(Ty::Num);
                    }
                    if ci.is_some_and(|ci| ci.getters.contains_key(prop) && ci.field(prop).is_none())
                    {
                        self.err(m.span, format!("`{prop}` is read-only: it has no setter"));
                        return Ty::Num;
                    }
                }
                // A property the table declares a write half for. `url.hash =
                // "x"` has no field to store into: it is a call, and what it
                // takes is the setter's parameter rather than the getter's
                // answer, which for `URL` happens to be the same type and need
                // not be.
                if let Some(st) = crate::api::setter_on(obj.inner(), prop) {
                    return st.sig(obj.inner()).params.first().cloned().unwrap_or(Ty::Str);
                }
                if crate::api::property_on(obj.inner(), prop).is_some() {
                    self.err(m.span, format!("`{obj}`'s `{prop}` is read-only: it has no setter"));
                    return Ty::Num;
                }
                self.tc_member_of(obj.inner().clone(), prop, m.span)
            }
            AssignmentTarget::PrivateFieldExpression(p) => {
                let obj = self.tc_expr(&p.object, None);
                let name = format!("#{}", p.field.name);
                self.tc_member_of(obj.inner().clone(), &name, p.span)
            }
            AssignmentTarget::ComputedMemberExpression(m) => {
                let obj = self.tc_expr(&m.object, None);
                self.tc_expr(&m.expression, Some(&Ty::Num));
                match obj {
                    Ty::Array(e) => *e,
                    // The store truncates to the element width, which is what
                    // `ToUint8` does, so any `number` is assignable.
                    Ty::TypedArray(_) => Ty::Num,
                    other => {
                        self.err(m.span, format!("cannot index into `{other}`"));
                        Ty::Num
                    }
                }
            }
            other => {
                self.err(other.span(), "unsupported assignment target");
                Ty::Num
            }
        }
    }

    fn tc_simple_target(&mut self, t: &'a SimpleAssignmentTarget<'a>) -> Ty {
        match t {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => match self.sym_of(id) {
                Some(s) => {
                    if self.a.var_mut.get(&s) == Some(&false) {
                        self.err(id.span, format!("`{}` is a `const`", id.name));
                    }
                    if self.cur_fn.is_some() && self.a.is_global.contains(&s) {
                        self.a.captured.insert(s);
                    }
                    self.a.var_ty.get(&s).cloned().unwrap_or(Ty::Num)
                }
                None => {
                    self.err(id.span, format!("`{}` is not defined", id.name));
                    Ty::Num
                }
            },
            SimpleAssignmentTarget::StaticMemberExpression(m) => self.tc_static_member(m),
            SimpleAssignmentTarget::ComputedMemberExpression(m) => {
                let obj = self.tc_expr(&m.object, None);
                self.tc_expr(&m.expression, Some(&Ty::Num));
                match obj {
                    Ty::Array(e) => *e,
                    _ => Ty::Num,
                }
            }
            other => {
                self.err(other.span(), "unsupported assignment target");
                Ty::Num
            }
        }
    }

    fn tc_tagged(&mut self, t: &'a TaggedTemplateExpression<'a>) -> Ty {
        let Expression::Identifier(id) = &t.tag else {
            self.err(t.span, "a template tag has to be a named function");
            return Ty::Str;
        };
        let Some(sig) = self.fn_sig(id.name.as_str()).cloned() else {
            self.err(t.span, format!("`{}` is not a function", id.name));
            return Ty::Str;
        };
        let Some(first) = sig.params.first() else {
            self.err(t.span, format!("`{}` takes no arguments, so it cannot tag a template", id.name));
            return sig.ret;
        };
        if *first != Ty::Array(Box::new(Ty::Str)) {
            self.err(
                t.span,
                format!("a template tag takes `TemplateStringsArray` first, not `{first}`"),
            );
        }
        let rest_elem = match sig.params.last() {
            Some(Ty::Array(e)) if sig.rest => Some((**e).clone()),
            _ => None,
        };
        let fixed = if sig.rest { sig.params.len() - 1 } else { sig.params.len() };
        let n = t.quasi.expressions.len();
        if !sig.rest && n + 1 != sig.params.len() {
            self.err(
                t.span,
                format!(
                    "`{}` takes {} value(s), and this template has {n}",
                    id.name,
                    sig.params.len() - 1
                ),
            );
        }
        for (i, e) in t.quasi.expressions.iter().enumerate() {
            let want = if i + 1 < fixed { sig.params.get(i + 1).cloned() } else { rest_elem.clone() };
            match want {
                Some(w) => {
                    let got = self.tc_expr(e, Some(&w));
                    self.check_assign(e.span(), &got, &w);
                }
                None => {
                    self.tc_expr(e, None);
                }
            }
        }
        sig.ret
    }

    /// The enum an expression names.
    fn enum_value(&self, e: &Expression<'a>) -> Option<String> {
        let Expression::Identifier(id) = e else { return None };
        if self.sym_of(id).is_some_and(|s| self.a.var_ty.contains_key(&s)) {
            return None;
        }
        self.a.enum_scope[self.file as usize].get(id.name.as_str()).cloned()
    }

    /// The class an expression names, when it is the class itself rather than
    /// an instance of one.
    fn class_value(&self, e: &'a Expression<'a>) -> Option<String> {
        let Expression::Identifier(id) = e else { return None };
        if self.sym_of(id).is_some_and(|s| self.a.var_ty.contains_key(&s)) {
            return None;
        }
        self.class_key(id.name.as_str()).cloned()
    }

    fn static_member_ty(&mut self, class: &str, prop: &str, span: Span) -> Ty {
        if let Some((_, f)) = self.a.static_field(class, prop) {
            return f.ty;
        }
        if let Some(sg) = self.a.static_method(class, prop) {
            return Ty::Fn(Box::new(crate::ty::FnTy { params: sg.params, ret: sg.ret }));
        }
        if let Some(entry) = crate::api::find(class, prop) {
            self.err(span, format!("`{class}.{prop}` is declared but not implemented yet"));
            return (entry.ret)(&Ty::Void);
        }
        self.err(span, format!("`{class}` has no static `{prop}`"));
        Ty::Num
    }

    /// `JSON.stringify(value, replacer, space)`, checked at the call.
    ///
    /// The value's type is what decides whether this can be written at all, so
    /// the check is a walk over it rather than an assignability test. A
    /// replacer is a function or a list of names, and neither is built: what
    /// goes there is `null`, which is what a program writes anyway to reach
    /// the third argument.
    fn json_stringify(&mut self, c: &'a CallExpression<'a>, span: Span) -> Ty {
        let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
            self.err(span, "`JSON.stringify` needs a value");
            return Ty::Str;
        };
        let got = self.tc_expr(e, None);
        let mut seen = Vec::new();
        if let Some(why) = self.json_unwritable(&got, &mut seen) {
            self.err(e.span(), why);
        }
        if let Some(r) = c.arguments.get(1).and_then(|a| a.as_expression()) {
            if !matches!(r, Expression::NullLiteral(_)) {
                self.err(
                    r.span(),
                    "a `JSON.stringify` replacer is not built yet; `null` is what goes here",
                );
            }
        }
        if let Some(sp) = c.arguments.get(2).and_then(|a| a.as_expression()) {
            let t = self.tc_expr(sp, None);
            if !matches!(t.inner(), Ty::Num | Ty::Str | Ty::StrLit(_)) {
                self.err(
                    sp.span(),
                    format!("`JSON.stringify`'s spacing is a number or a string; this is a {t}"),
                );
            }
        }
        if c.arguments.len() > 3 {
            self.err(span, "`JSON.stringify` takes a value, a replacer and a spacing");
        }
        Ty::Str
    }

    /// Why this type cannot be written as JSON, or `None`.
    ///
    /// Everything the standard defines and nobody means is refused by name: a
    /// `Map` and a `Set` are `{}` there, a function and `undefined` disappear,
    /// and a promise is its own empty object. Answering those quietly is the
    /// kind of divergence that is discovered in production.
    fn json_unwritable(&self, t: &Ty, seen: &mut Vec<u32>) -> Option<String> {
        match t.inner() {
            Ty::Num | Ty::Bool | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Null
            | Ty::TypedArray(_) => None,
            Ty::Array(e) => self.json_unwritable(e, seen),
            Ty::Tuple(es) => es.iter().find_map(|e| self.json_unwritable(e, seen)),
            Ty::Shape(i) => {
                if seen.contains(i) {
                    return Some(RECURSIVE_JSON.into());
                }
                let sh = self.a.shapes.get(*i as usize)?;
                // Key order is observable and a layout is shared between every
                // spelling of the same fields, so one written two ways has no
                // single order to write it in.
                if sh.key_conflict {
                    return Some(CONFLICTING_JSON.into());
                }
                let fields = sh.fields.clone();
                seen.push(*i);
                let bad = fields.iter().find_map(|f| self.json_unwritable(&f.ty, seen));
                seen.pop();
                bad
            }
            // A class declares its properties once and in one order, and a
            // base's come first because that is the order the constructors
            // assign them in. A `#private` field is not a property.
            Ty::Class(c) => {
                let ci = self.a.classes.get(c)?;
                let fields = ci.fields.clone();
                fields
                    .iter()
                    .filter(|f| !f.name.starts_with('#'))
                    .find_map(|f| self.json_unwritable(&f.ty, seen))
            }
            Ty::Undef => Some(UNDEFINED_JSON.into()),
            other => Some(format!(
                "`JSON.stringify` of a {other} is not written yet; the standard makes it `{{}}` or drops it, which is never what a program meant"
            )),
        }
    }

    fn global_name(&self, e: &'a Expression<'a>) -> Option<String> {
        let Expression::Identifier(id) = e else { return None };
        if self.sym_of(id).is_some() {
            return None;
        }
        Some(id.name.as_str().to_string())
    }

    /// Which of the four shapes `delete x` was written on.
    ///
    /// The object is type-checked here rather than by the caller, so the error
    /// this produces names the property rather than the expression.
    fn delete_target(&mut self, e: &'a Expression<'a>) -> DeleteTarget {
        match e {
            Expression::ComputedMemberExpression(m) => {
                let obj = self.tc_expr(&m.object, None);
                if matches!(obj.inner(), Ty::Map(..)) {
                    return DeleteTarget::MapEntry;
                }
                DeleteTarget::Other
            }
            Expression::StaticMemberExpression(m) => {
                let obj = self.tc_expr(&m.object, None);
                let name = m.property.name.as_str();
                let Ty::Shape(idx) = obj.inner() else {
                    return DeleteTarget::Other;
                };
                let Some(sh) = self.a.shapes.get(*idx as usize) else {
                    return DeleteTarget::Other;
                };
                let Some(f) = sh.fields.iter().find(|f| f.name == name) else {
                    return DeleteTarget::Other;
                };
                if f.ty.nullish().is_some_and(|n| n.undef) {
                    DeleteTarget::Optional
                } else {
                    DeleteTarget::Fixed(name.to_string(), f.ty.clone())
                }
            }
            _ => DeleteTarget::Other,
        }
    }

    fn tc_static_member(&mut self, m: &'a StaticMemberExpression<'a>) -> Ty {
        let prop = m.property.name.as_str().to_string();
        if is_import_meta(&m.object) {
            if self.graph.unit(self.file).meta(&prop).is_none() {
                self.err(m.span, format!("`import.meta.{prop}` is not supported"));
            }
            return Ty::Str;
        }
        if let Some(k) = self.member_key(m) {
            if let Some(t) = self.narrowed.get(&k) {
                return t.clone();
            }
        }
        if let Some(dep) = self.module_of(&m.object) {
            return self.module_member_ty(dep, &prop, m.span);
        }
        if let Some(e) = self.enum_value(&m.object) {
            let info = self.a.enums[&e].clone();
            return match info.value(&prop) {
                Some(EnumVal::Num(_)) => Ty::Num,
                Some(EnumVal::Str(_)) => Ty::Str,
                None => {
                    self.err(m.span, format!("`{e}` has no member `{prop}`"));
                    Ty::Num
                }
            };
        }
        if let Some(c) = self.class_value(&m.object) {
            return self.static_member_ty(&c, &prop, m.span);
        }
        if let Some(g) = self.global_name(&m.object) {
            if g == "Math" {
                return match prop.as_str() {
                    "PI" | "E" | "LN2" | "LN10" | "SQRT2" | "SQRT1_2" | "LOG2E" | "LOG10E" => {
                        Ty::Num
                    }
                    _ => {
                        self.err(m.span, format!("`Math.{prop}` is not supported"));
                        Ty::Num
                    }
                };
            }
            if g == "Number" {
                return match prop.as_str() {
                    "MAX_SAFE_INTEGER" | "MIN_SAFE_INTEGER" | "MAX_VALUE" | "MIN_VALUE"
                    | "EPSILON" | "POSITIVE_INFINITY" | "NEGATIVE_INFINITY" | "NaN" => Ty::Num,
                    _ => {
                        self.err(m.span, format!("`Number.{prop}` is not supported"));
                        Ty::Num
                    }
                };
            }
        }
        let obj = self.tc_expr(&m.object, None);
        if obj.is_opt() && !m.optional {
            self.err(
                m.span,
                format!("`{obj}` may be null; use `?.`, `!`, or narrow it"),
            );
        }
        let chained = m.optional && obj.is_opt();
        let base = self.tc_member_of(obj.inner().clone(), &prop, m.span);
        if chained { base.opt() } else { base }
    }

    fn tc_computed_member(
        &mut self,
        m: &'a ComputedMemberExpression<'a>,
        node: NodeId,
    ) -> Ty {
        if let Some(e) = self.enum_value(&m.object) {
            let info = self.a.enums[&e].clone();
            if let Some(name) = string_literal(&m.expression) {
                return match info.value(&name) {
                    Some(EnumVal::Num(_)) => Ty::Num,
                    Some(EnumVal::Str(_)) => Ty::Str,
                    None => {
                        self.err(m.span, format!("`{e}` has no member `{name}`"));
                        Ty::Num
                    }
                };
            }
            // The reverse lookup, which only a numeric enum whose values run
            // from zero has.
            if info.dense_names().is_none() {
                self.err(
                    m.span,
                    format!("`{e}` has no reverse lookup: its values are not `0..n`"),
                );
                return Ty::Str;
            }
            self.tc_expr(&m.expression, Some(&Ty::Num));
            return Ty::Str;
        }
        let obj = self.tc_expr(&m.object, None);
        if obj.is_opt() && !m.optional {
            self.err(m.span, format!("`{obj}` may be null; use `?.`, `!`, or narrow it"));
        }
        let idx = self.tc_expr(&m.expression, Some(&Ty::Num));
        if !idx.is_num() {
            self.err(
                m.expression.span(),
                format!("array index must be a number, found `{idx}`"),
            );
        }
        let base = match obj.inner() {
            // A tuple index is a compile-time constant, so the element type is
            // exact and the read cannot be missing.
            Ty::Tuple(ts) => {
                let ts = ts.clone();
                match &m.expression {
                    Expression::NumericLiteral(n) if (n.value as usize) < ts.len() => {
                        ts[n.value as usize].clone()
                    }
                    _ => {
                        self.err(m.span, "a tuple index must be a literal in range");
                        Ty::Num
                    }
                }
            }
            // Proven in range by the loop-shape analysis, so the read cannot
            // be missing.
            Ty::Array(e) => {
                if self.unchecked_index || self.a.unchecked.contains(&node) {
                    (**e).clone()
                } else {
                    (**e).clone().opt()
                }
            }
            // A typed array's element is always a `number`; the width is
            // storage rather than type.
            Ty::TypedArray(_) => {
                if self.unchecked_index || self.a.unchecked.contains(&node) {
                    Ty::Num
                } else {
                    Ty::Num.opt()
                }
            }
            other => {
                self.err(m.span, format!("cannot index into `{other}`"));
                Ty::Num
            }
        };
        if m.optional && obj.is_opt() { base.opt() } else { base }
    }

    fn tc_member_of(&mut self, obj: Ty, prop: &str, span: Span) -> Ty {
        let m_span = span;
        // `"one".length` is `string`'s `length`.
        let obj = obj.widen_lits();
        // A property the table declares. `Stats` is the surface this exists
        // for: fourteen numbers that would otherwise be fourteen hand-written
        // arms here and fourteen more in the builder.
        if let Some(m) = crate::api::property_on(obj.inner(), prop) {
            if matches!(m.lower, crate::api::Lower::Todo) {
                self.err(
                    m_span,
                    format!("`{}.{}` is declared but not implemented yet", m.surface, m.name),
                );
            }
            return (m.ret)(obj.inner());
        }
        match (obj.inner(), prop) {
            // A tuple's length is a compile-time constant.
            (Ty::Tuple(_), "length") => Ty::Num,
            // The controller and its signal are one object; `.signal` is a
            // retyping rather than a read.
            (Ty::Controller, "signal") => Ty::Signal,
            (Ty::Signal, "aborted") => Ty::Bool,
            // `tsc` types `reason` as `any`, which accepts this and everything
            // else. What `abort` is given here is an `Error`, so that is what
            // comes back out.
            (Ty::Signal, "reason") => Ty::Class("Error".into()).opt(),
            (Ty::Shape(i), _) => {
                let sh = &self.a.shapes[*i as usize];
                match sh.field(prop) {
                    Some((_, f)) => f.ty.clone(),
                    None => {
                        let n = sh.name.clone().unwrap_or_else(|| "object".into());
                        self.err(m_span, format!("`{n}` has no property `{prop}`"));
                        Ty::Num
                    }
                }
            }
            // Before it narrows, a union offers what every member agrees on:
            // the discriminant, as the set of literals it can hold, and any
            // field they all declare with the same type. Reaching for a field
            // only one member has is the error that narrowing exists to fix.
            (Ty::Union(u), _) => {
                let info = self.a.unions[*u as usize].clone();
                if prop == info.tag {
                    let mut vs: Vec<String> =
                        info.members.iter().map(|(l, _)| l.clone()).collect();
                    vs.sort();
                    vs.dedup();
                    return if vs.len() == 1 { Ty::StrLit(vs.remove(0)) } else { Ty::StrSet(vs) };
                }
                // Everything else waits for narrowing, including a field
                // every member happens to declare. Members are laid out
                // independently, so a shared field is not at a shared offset,
                // and reading one without knowing the member would need the
                // tag to pick an offset at run time. Narrowing settles it at
                // compile time instead, and costs nothing.
                let shared = info
                    .members
                    .iter()
                    .all(|(_, sh)| self.a.shapes[*sh as usize].field(prop).is_some());
                self.err(
                    m_span,
                    if shared {
                        format!(
                            "`{prop}` is on every member of this union, but they are \
                             laid out separately, so it has no single offset; narrow \
                             with `x.{} === \"...\"` first",
                            info.tag
                        )
                    } else {
                        format!(
                            "`{prop}` is not on every member of this union; narrow \
                             with `x.{} === \"...\"` first",
                            info.tag
                        )
                    },
                );
                Ty::Num
            }
            (Ty::Map(..), "size") | (Ty::Set(_), "size") => Ty::Num,
            (Ty::Array(_), "length") | (Ty::TypedArray(_), "length") | (Ty::Str, "length") => {
                Ty::Num
            }
            (Ty::Class(c), _) => {
                if let Some(g) = self.a.classes.get(c).and_then(|ci| ci.getters.get(prop)) {
                    return g.ret.clone();
                }
                match self.a.classes.get(c).and_then(|ci| ci.field(prop)) {
                    Some((_, f)) => f.ty.clone(),
                    None => {
                        self.err(m_span, format!("`{c}` has no property `{prop}`"));
                        Ty::Num
                    }
                }
            }
            (t, _) => {
                self.err(m_span, format!("`{t}` has no property `{prop}`"));
                Ty::Num
            }
        }
    }

    /// A canonical name for an access path, so `r.note` and `this.head.next`
    /// can be narrowed the same way a plain variable is.
    fn path_key(&self, e: &Expression<'_>) -> Option<String> {
        match e {
            Expression::Identifier(id) => self.sym_of(id).map(|s| format!("v{}", s.index())),
            Expression::ThisExpression(_) => Some("this".into()),
            Expression::StaticMemberExpression(m) => self.member_key(m),
            Expression::ParenthesizedExpression(p) => self.path_key(&p.expression),
            _ => None,
        }
    }

    fn member_key(&self, m: &StaticMemberExpression<'_>) -> Option<String> {
        let base = self.path_key(&m.object)?;
        Some(format!("{base}.{}", m.property.name))
    }

    /// A statement list, and the one place flow narrowing outlives the
    /// statement that produced it.
    ///
    /// `if (x === null) return;` proves something about the rest of the list
    /// rather than about the `if`, and that is the shape every nullable member
    /// is reached through: `req.body`, `headers.get`, anything the table
    /// spells `Null<T>`. Without it the early return is the one form that does
    /// not work, and the error even suggests it.
    ///
    /// What makes keeping it safe is that it is kept *here*. The list puts
    /// back everything it narrowed when it ends, so what an early return
    /// proved never escapes the block it was written in, and a list that does
    /// not go through this simply does not get the narrowing rather than
    /// getting it wrongly.
    fn tc_seq(&mut self, stmts: &'a [Statement<'a>]) {
        let saved = self.narrowed.clone();
        for st in stmts {
            self.tc_stmt(st);
            if let Statement::IfStatement(i) = st {
                if i.alternate.is_none() && stmt_returns(&i.consequent) {
                    self.narrow(&i.test, false);
                }
            }
        }
        self.narrowed = saved;
    }

    /// A literal of callbacks at a call site, checked against the names the
    /// standard gives it.
    ///
    /// The object has to be written out here rather than passed in, which is
    /// what lets the names be read now: a field this does not have is an error
    /// naming it, where a runtime lookup would have been a default nobody
    /// asked for. It is one function because a source, a sink and a
    /// transformer are the same shape with different names in them.
    ///
    /// Each callback answers nothing rather than `Awaitable<Void>`, which is
    /// the type `serve`'s handler uses and which works there because both its
    /// arms answer a pointer. `void` and `Promise<void>` do not agree about
    /// even that, so a callback written one way and called the other reads a
    /// return register nobody wrote; an `async` one is refused below rather
    /// than called and hoped about.
    fn callback_literal(
        &mut self,
        e: &'a Expression<'a>,
        what: &str,
        example: &str,
        fields: &[(&str, Ty)],
        unbuilt: &[(&str, &str)],
    ) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                format!("the {what} has to be written out at the call here, as `{example}`"),
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), format!("spreading into a {what} is not supported"));
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), format!("a computed key in a {what} is not supported"));
                continue;
            };
            if let Some((_, why)) = unbuilt.iter().find(|(k, _)| *k == name.as_ref()) {
                self.err(p.value.span(), (*why).to_string());
                continue;
            }
            let Some((_, want)) = fields.iter().find(|(k, _)| *k == name.as_ref()) else {
                self.err(
                    p.value.span(),
                    format!("`{name}` is not a field of a {what}"),
                );
                continue;
            };
            let is_async = match &p.value {
                Expression::ArrowFunctionExpression(a) => a.r#async,
                Expression::FunctionExpression(f) => f.r#async,
                _ => false,
            };
            if is_async {
                self.err(
                    p.value.span(),
                    format!("an `async {name}` is not built yet: a callback that may or may not answer a promise has no one calling convention, so this one answers nothing"),
                );
                continue;
            }
            let got = self.tc_expr(&p.value, Some(want));
            self.check(p.value.span(), &got, want);
        }
    }

    /// A function of no arguments answering nothing, which is what `cancel`,
    /// `close` and `abort` all are here.
    fn takes_nothing(&self) -> Ty {
        Ty::Fn(Box::new(crate::ty::FnTy { params: Vec::new(), ret: Ty::Void }))
    }

    fn takes(&self, params: Vec<Ty>) -> Ty {
        Ty::Fn(Box::new(crate::ty::FnTy { params, ret: Ty::Void }))
    }

    /// What a stream carries, off the type argument where one is written.
    ///
    /// Bytes by default, because that is what a body is. A chunk has to be a
    /// counted pointer, since it travels through a promise and the promise is
    /// given the pair that releases it, so a stream of numbers is refused by
    /// name rather than answered wrongly.
    fn chunk_arg(&mut self, n: &'a NewExpression<'a>, at: usize, what: &str) -> Ty {
        let Some(a) = &n.type_arguments else {
            return Ty::TypedArray(crate::ty::Prim::U8);
        };
        let Some(p) = a.params.get(at) else {
            return Ty::TypedArray(crate::ty::Prim::U8);
        };
        let t = self.resolve(p);
        match t {
            Ty::Str | Ty::TypedArray(_) => t,
            other => {
                self.err(
                    n.span,
                    format!("a `{what}` carries `Uint8Array` or `string` chunks here; this one says {other}"),
                );
                Ty::TypedArray(crate::ty::Prim::U8)
            }
        }
    }

    /// The underlying source of `new ReadableStream`, checked at the call.
    ///
    /// Three functions, each with the signature the standard gives it, and
    /// nothing else: `type: "bytes"` is the BYOB reader, which waits on the
    /// aliasing decision, and it says so by name rather than being taken and
    /// ignored.
    fn stream_source(&mut self, e: &'a Expression<'a>, ctl: &Ty) {
        let takes_ctl = self.takes(vec![ctl.clone()]);
        let none = self.takes_nothing();
        self.callback_literal(
            e,
            "`ReadableStream` source",
            "{ pull(c) { ... } }",
            &[
                ("start", takes_ctl.clone()),
                ("pull", takes_ctl),
                ("cancel", none),
            ],
            &[(
                "type",
                "`type: \"bytes\"` is the BYOB reader, which is not built yet",
            )],
        );
    }

    /// The underlying sink of `new WritableStream`. `write` is handed the chunk
    /// and the controller, which is the writable under a second type.
    fn stream_sink(&mut self, e: &'a Expression<'a>, chunk: &Ty, ctl: &Ty) {
        let takes_ctl = self.takes(vec![ctl.clone()]);
        let takes_chunk = self.takes(vec![chunk.clone(), ctl.clone()]);
        let none = self.takes_nothing();
        self.callback_literal(
            e,
            "`WritableStream` sink",
            "{ write(chunk) { ... } }",
            &[
                ("start", takes_ctl),
                ("write", takes_chunk),
                ("close", none.clone()),
                ("abort", none),
            ],
            &[(
                "type",
                "a `WritableStream` has no `type`; the standard reserves the field and defines no value for it",
            )],
        );
    }

    /// The transformer of `new TransformStream`. `transform` is handed a chunk
    /// and the controller it enqueues the result through.
    fn stream_transformer(&mut self, e: &'a Expression<'a>, chunk: &Ty, ctl: &Ty) {
        let takes_ctl = self.takes(vec![ctl.clone()]);
        let takes_chunk = self.takes(vec![chunk.clone(), ctl.clone()]);
        self.callback_literal(
            e,
            "transformer",
            "{ transform(chunk, c) { ... } }",
            &[
                ("start", takes_ctl.clone()),
                ("transform", takes_chunk),
                ("flush", takes_ctl),
            ],
            &[
                (
                    "readableType",
                    "`readableType` is reserved by the standard and defines no value",
                ),
                (
                    "writableType",
                    "`writableType` is reserved by the standard and defines no value",
                ),
                (
                    "cancel",
                    "a transformer's `cancel` is not built yet; the readable half's own is what a consumer reaches",
                ),
            ],
        );
    }

    /// `{ highWaterMark }`, which is the half of a queuing strategy that means
    /// anything here. A `size` function would let a program count a chunk as
    /// something other than one, and nothing reads that yet, so it is refused
    /// by name rather than accepted and ignored.
    fn queuing_strategy(&mut self, e: &'a Expression<'a>) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                "the strategy has to be written out at the call here, as `{ highWaterMark: 4 }`",
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), "spreading into a strategy is not supported");
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), "a computed key in a strategy is not supported");
                continue;
            };
            match name.as_ref() {
                "highWaterMark" => {
                    let got = self.tc_expr(&p.value, Some(&Ty::Num));
                    self.check(p.value.span(), &got, &Ty::Num);
                }
                "size" => self.err(
                    p.value.span(),
                    "a `size` of a strategy is not built yet: a chunk counts as one, which is the default strategy the standard gives",
                ),
                other => self.err(
                    p.value.span(),
                    format!("`{other}` is not a field of a queuing strategy"),
                ),
            }
        }
    }

    /// `new Response(body, { status, headers })`, checked at the call.
    ///
    /// The object has to be written out here rather than passed in, which is
    /// what lets the names be read now: an option this does not have is an
    /// error naming it, where a runtime read would have been a default nobody
    /// asked for. What the values are is ordinary type checking.
    fn response_init(&mut self, e: &'a Expression<'a>) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                "the init has to be written out at the call here, as `{ status: 404 }`",
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), "spreading into a `Response` init is not supported");
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), "a computed key in a `Response` init is not supported");
                continue;
            };
            match name.as_ref() {
                "status" => {
                    let got = self.tc_expr(&p.value, Some(&Ty::Num));
                    self.check(p.value.span(), &got, &Ty::Num);
                }
                "headers" => self.response_init_headers(&p.value),
                "statusText" => self.err(
                    p.value.span(),
                    "`statusText` is not built yet; the status line's words come from the code",
                ),
                other => self.err(
                    p.value.span(),
                    format!("`{other}` is not an option of a `Response` init"),
                ),
            }
        }
    }

    fn response_init_headers(&mut self, e: &'a Expression<'a>) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                "the headers have to be written out at the call here, as `{ \"content-type\": \"text/html\" }`",
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), "spreading into a header set is not supported");
                continue;
            };
            if p.key.static_name().is_none() {
                self.err(e.span(), "a computed header name is not supported");
                continue;
            }
            let got = self.tc_expr(&p.value, Some(&Ty::Str));
            self.check(p.value.span(), &got, &Ty::Str);
        }
    }

    /// Flow narrowing for the shapes that actually appear in code:
    /// `if (x)`, `if (x !== null)`, and their negations.
    fn narrow(&mut self, test: &'a Expression<'a>, positive: bool) -> Vec<(String, Option<Ty>)> {
        use BinaryOperator as B;
        // `remove` is which nullish members the true branch rules out.
        // `x instanceof C` proves `x` is a `C` on the branch that took it, which
        // is the only way to reach a subclass's own members from a base-typed
        // value.
        if let Expression::BinaryExpression(b) = test {
            if b.operator == B::Instanceof {
                if !positive {
                    return Vec::new();
                }
                let Some(to) = self.class_value(&b.right) else { return Vec::new() };
                let Some(key) = self.path_key(&b.left) else { return Vec::new() };
                let cur = match self.narrowed.get(&key) {
                    Some(t) => t.clone(),
                    None => self.path_ty(&b.left),
                };
                let Ty::Class(from) = cur.inner().clone() else { return Vec::new() };
                // Only a downcast tells us anything the declared type did not.
                if from == to || !Self::derives_from(&self.a, &to, &from) {
                    return Vec::new();
                }
                let prev = self.narrowed.insert(key.clone(), Ty::Class(to));
                return vec![(key, prev)];
            }
            // `r.status === "fulfilled"` is what makes a discriminated union
            // usable: it decides which member `r` is, so `r.value` becomes
            // reachable and `r.reason` becomes an error. This is the whole
            // point of the discriminant.
            if matches!(b.operator, B::StrictEquality | B::StrictInequality) {
                let eq = b.operator == B::StrictEquality;
                let pair = union_tag_test(&b.left, &b.right)
                    .or_else(|| union_tag_test(&b.right, &b.left));
                if let Some((obj, prop, lit)) = pair {
                    if let Some(key) = self.path_key(obj) {
                        let cur = match self.narrowed.get(&key) {
                            Some(t) => t.clone(),
                            None => self.path_ty(obj),
                        };
                        if let Ty::Union(u) = cur.inner() {
                            let info = self.a.unions[*u as usize].clone();
                            if prop == info.tag {
                                // The branch that took the test keeps the one
                                // member; the other branch keeps the rest.
                                let keep: Vec<(String, u32)> = info
                                    .members
                                    .iter()
                                    .filter(|(l, _)| (l == &lit) == (eq == positive))
                                    .cloned()
                                    .collect();
                                if let Some(t) = self.union_of(&info.tag, keep) {
                                    let prev = self.narrowed.insert(key.clone(), t);
                                    return vec![(key, prev)];
                                }
                            }
                        }
                    }
                }
            }
        }
        let (target, want_nonnull, remove) = match test {
            Expression::Identifier(_) | Expression::StaticMemberExpression(_) => {
                (test, true, Nullish::BOTH)
            }
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => {
                return self.narrow(&u.argument, !positive)
            }
            Expression::BinaryExpression(b) => {
                let (nn, strict) = match b.operator {
                    B::StrictInequality => (true, true),
                    B::Inequality => (true, false),
                    B::StrictEquality => (false, true),
                    B::Equality => (false, false),
                    _ => return Vec::new(),
                };
                // `x !== null` rules out only null; `x != null` is loose and
                // rules out undefined as well, exactly as JavaScript does.
                let kind = |e: &Expression<'_>| -> Option<Nullish> {
                    if matches!(e, Expression::NullLiteral(_)) {
                        Some(if strict { Nullish::NULL } else { Nullish::BOTH })
                    } else if matches!(e, Expression::Identifier(i) if i.name == "undefined") {
                        Some(if strict { Nullish::UNDEF } else { Nullish::BOTH })
                    } else {
                        None
                    }
                };
                if let Some(k) = kind(&b.right) {
                    (&b.left, nn, k)
                } else if let Some(k) = kind(&b.left) {
                    (&b.right, nn, k)
                } else {
                    return Vec::new();
                }
            }
            _ => return Vec::new(),
        };
        let Some(key) = self.path_key(target) else { return Vec::new() };
        let cur = match self.narrowed.get(&key) {
            Some(t) => t.clone(),
            None => self.path_ty(target),
        };
        if !cur.is_opt() || matches!(cur, Ty::Null | Ty::Undef) {
            return Vec::new();
        }
        if want_nonnull != positive {
            return Vec::new();
        }
        let Some(have) = cur.nullish() else { return Vec::new() };
        let left = Nullish {
            null: have.null && !remove.null,
            undef: have.undef && !remove.undef,
        };
        let narrowed = if left.null || left.undef {
            cur.inner().clone().opt_with(left)
        } else {
            cur.inner().clone()
        };
        if narrowed == cur {
            return Vec::new();
        }
        let prev = self.narrowed.insert(key.clone(), narrowed);
        vec![(key, prev)]
    }

    /// The type a subset of a union's members makes: one member is that
    /// member's layout, several are a union of them, and none is nothing to
    /// narrow to.
    fn union_of(&mut self, tag: &str, mut members: Vec<(String, u32)>) -> Option<Ty> {
        match members.len() {
            0 => None,
            1 => Some(Ty::Shape(members.remove(0).1)),
            _ => {
                members.sort();
                if let Some(u) =
                    self.a.unions.iter().position(|u| u.tag == tag && u.members == members)
                {
                    return Some(Ty::Union(u as u32));
                }
                self.a.unions.push(UnionInfo { tag: tag.to_string(), members });
                Some(Ty::Union(self.a.unions.len() as u32 - 1))
            }
        }
    }

    /// The function type of a field named `prop` on this receiver, when it has
    /// one. This is what makes `box.callback(x)` a call rather than an error.
    /// A field holding a function, and whether the field itself is optional.
    ///
    /// `o.m?.()` needs the second half: the type is `(() => T) | undefined`,
    /// which matching `Ty::Fn` exactly does not see, so the property looked
    /// like it was not there at all.
    fn callable_field(&self, recv: &Ty, prop: &str) -> Option<(Box<crate::ty::FnTy>, bool)> {
        let ty = match recv {
            Ty::Shape(i) => self.a.shapes.get(*i as usize)?.field(prop).map(|(_, f)| &f.ty),
            Ty::Class(c) => self.a.classes.get(c)?.field(prop).map(|(_, f)| &f.ty),
            _ => None,
        }?;
        match ty.inner() {
            Ty::Fn(f) => Some((f.clone(), ty.is_opt())),
            _ => None,
        }
    }

    /// The declared type of an access path, ignoring any narrowing.
    fn path_ty(&mut self, e: &Expression<'_>) -> Ty {
        match e {
            Expression::Identifier(id) => self
                .sym_of(id)
                .and_then(|s| self.a.var_ty.get(&s).cloned())
                .unwrap_or(Ty::Num),
            Expression::ThisExpression(_) => {
                self.this_sym.last().cloned().unwrap_or(Ty::Num)
            }
            Expression::StaticMemberExpression(m) => {
                let obj = self.path_ty(&m.object);
                let prop = m.property.name.as_str();
                match obj.inner() {
                    Ty::Shape(i) => self.a.shapes[*i as usize]
                        .field(prop)
                        .map(|(_, f)| f.ty.clone())
                        .unwrap_or(Ty::Num),
                    Ty::Class(c) => self
                        .a
                        .classes
                        .get(c)
                        .and_then(|ci| ci.field(prop))
                        .map(|(_, f)| f.ty.clone())
                        .unwrap_or(Ty::Num),
                    _ => Ty::Num,
                }
            }
            Expression::ParenthesizedExpression(p) => self.path_ty(&p.expression),
            _ => Ty::Num,
        }
    }

    fn unnarrow(&mut self, saved: Vec<(String, Option<Ty>)>) {
        for (k, t) in saved {
            match t {
                Some(t) => self.narrowed.insert(k, t),
                None => self.narrowed.remove(&k),
            };
        }
    }

    /// An options object written out at the call, whose fields are all
    /// booleans from a known set.
    ///
    /// The compiler reads these at the call site rather than laying an object
    /// out, so what it accepts has to be exactly what it can read: a literal,
    /// with `true` or `false` against a name the standard has. A misspelled
    /// option that was quietly ignored is how a `fatal` decoder stops being
    /// fatal without anything saying so.
    fn check_flag_options(&mut self, e: &'a Expression<'a>, allowed: &[&str], what: &str) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                format!("`{what}` options have to be written out here, as `{{ fatal: true }}`"),
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), format!("`{what}` options take no spread"));
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), format!("`{what}` options take a plain name"));
                continue;
            };
            if !allowed.contains(&name.as_ref()) {
                self.err(
                    e.span(),
                    format!("`{what}` has no `{name}` option; it takes {}", allowed.join(" and ")),
                );
                continue;
            }
            if !matches!(p.value, Expression::BooleanLiteral(_)) {
                self.err(e.span(), format!("`{name}` has to be written as `true` or `false` here"));
            }
        }
    }

    fn tc_new(&mut self, n: &'a NewExpression<'a>) -> Ty {
        let Some(cname) = self.new_target(&n.callee, n.span) else { return Ty::Num };
        // The synthesised `AggregateError` inherits `Error`'s constructor,
        // which takes a message and would leave `errors` empty. Rather than
        // build one that quietly answers wrongly, say so: `Promise.any` is the
        // only thing that produces one.
        if cname == "AggregateError" && self.a.builtin_error {
            self.err(
                n.span,
                "`AggregateError` is only produced by `Promise.any` here; declare a                  class of your own to construct one directly",
            );
            return Ty::Class("AggregateError".into());
        }
        if cname == "Promise" {
            let t = match &n.type_arguments {
                Some(a) => self.resolve(&a.params[0]),
                None => Ty::Void,
            };
            let resolve = if t == Ty::Void {
                Ty::Fn(Box::new(crate::ty::FnTy { params: vec![], ret: Ty::Void }))
            } else {
                Ty::Fn(Box::new(crate::ty::FnTy { params: vec![t.clone()], ret: Ty::Void }))
            };
            // An executor may take `reject` as well. A lambda that only names
            // `resolve` still satisfies this, because a function of fewer
            // parameters is assignable to one of more; the lowering passes as
            // many arguments as the executor actually declares, since a
            // closure is called through a pointer and handing it one more than
            // it takes is undefined.
            let reject = Ty::Fn(Box::new(crate::ty::FnTy {
                params: vec![Ty::Class("Error".into())],
                ret: Ty::Void,
            }));
            let exec = Ty::Fn(Box::new(crate::ty::FnTy {
                params: vec![resolve, reject],
                ret: Ty::Void,
            }));
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&exec));
                    self.check_assign(e.span(), &got, &exec);
                }
                None => self.err(n.span, "`new Promise` needs an executor"),
            }
            return Ty::Promise(Box::new(t));
        }
        if cname == "AbortController" {
            if !n.arguments.is_empty() {
                self.err(n.span, "`new AbortController` takes no arguments");
            }
            return Ty::Controller;
        }
        // `new TextDecoder(label, { fatal, ignoreBOM })`. The label is checked
        // at run time against the Encoding Standard's own table, because a
        // program may compute one; what is checked here is that it is a string
        // and that the options are the two flags the standard names.
        if cname == "TextDecoder" {
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, Some(&Ty::Str));
                if got.inner() != &Ty::Str {
                    self.err(e.span(), format!("a `TextDecoder` label is a string; this is a {got}"));
                }
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.check_flag_options(e, &["fatal", "ignoreBOM"], "TextDecoder");
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new TextDecoder` takes a label and its options");
            }
            return Ty::TextDecoder;
        }
        // `new Date()` is the clock, `new Date(ms)` an instant, and
        // `new Date(y, mo, ...)` a local civil time. The string form is absent
        // for the reason `Date.parse` is: matching node means V8's own parser,
        // and answering NaN where node answers a number is a divergence.
        if cname == "Date" {
            let n_args = n.arguments.len();
            if n_args == 1 {
                if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                    let got = self.tc_expr(e, Some(&Ty::Num));
                    if got.inner() == &Ty::Str {
                        self.err(
                            e.span(),
                            "`new Date(string)` is not built: parsing a date outside the ISO form is V8's own grammar, and answering NaN where node answers a number would be a divergence",
                        );
                    } else if got.inner() != &Ty::Num {
                        self.err(e.span(), format!("`new Date` takes a number of milliseconds; this is a {got}"));
                    }
                }
            } else {
                for arg in &n.arguments {
                    if let Some(e) = arg.as_expression() {
                        self.tc_expr(e, Some(&Ty::Num));
                    }
                }
                if n_args > 7 {
                    self.err(n.span, "`new Date` takes at most a year through milliseconds");
                }
            }
            return Ty::Date;
        }
        // `new Console(stdout, stderr)`. node also takes an options object;
        // that form needs `inspectOptions`, none of which are honoured, so it
        // is refused rather than accepted and ignored.
        if cname == "Console" {
            let n_args = n.arguments.len();
            if n_args == 0 || n_args > 2 {
                self.err(n.span, "`new Console` takes a stream to write to and optionally one for errors");
            }
            for arg in &n.arguments {
                if let Some(e) = arg.as_expression() {
                    let got = self.tc_expr(e, Some(&Ty::Stdio));
                    if got.inner() != &Ty::Stdio {
                        self.err(
                            e.span(),
                            format!("`new Console` takes a writable stream such as `process.stdout`; this is a {got}"),
                        );
                    }
                }
            }
            return Ty::Console;
        }
        if cname == "TextEncoder" {
            if !n.arguments.is_empty() {
                self.err(n.span, "`new TextEncoder` takes no arguments; it is always UTF-8");
            }
            return Ty::TextEncoder;
        }
        if cname == "Headers" {
            if !n.arguments.is_empty() {
                self.err(
                    n.span,
                    "`new Headers` takes no arguments here; set the fields you want on it",
                );
            }
            return Ty::Headers;
        }
        // `new ReadableStream({ start, pull, cancel })`. The underlying source
        // is an object literal whose fields are functions, written out at the
        // call: the names are read here, so a field this does not have is an
        // error naming it, and each function is checked against the signature
        // the standard gives it.
        //
        // Bytes, because that is what a body is and what `enqueue` takes. A
        // stream of anything else would have to infer its element from the
        // source, which is a different question and not one anything asks yet.
        if cname == "ReadableStream" {
            let elem = self.chunk_arg(n, 0, "ReadableStream");
            let ctl = Ty::StreamController(Box::new(elem.clone()));
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => self.stream_source(e, &ctl),
                None => self.err(
                    n.span,
                    "`new ReadableStream` needs a source here, as `{ pull(c) { ... } }`",
                ),
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.queuing_strategy(e);
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new ReadableStream` takes a source and a strategy, and nothing after them");
            }
            return Ty::ReadableStream(Box::new(elem));
        }
        // The writable half, and the same shape: a literal of callbacks read at
        // the call, and a strategy whose high-water mark is what `desiredSize`
        // answers.
        if cname == "WritableStream" {
            let elem = self.chunk_arg(n, 0, "WritableStream");
            let ctl = Ty::WritableController;
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => self.stream_sink(e, &elem, &ctl),
                None => self.err(
                    n.span,
                    "`new WritableStream` needs a sink here, as `{ write(chunk) { ... } }`",
                ),
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.queuing_strategy(e);
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new WritableStream` takes a sink and a strategy, and nothing after them");
            }
            return Ty::WritableStream(Box::new(elem));
        }
        // Bytes in and bytes out, for the same reason a `ReadableStream` is
        // bytes: a transform of anything else would have to infer both halves
        // from the transformer, which is a different question and not one
        // anything asks yet. The encoding streams are where a transform whose
        // halves differ comes from, and each of those is its own name.
        if cname == "TransformStream" {
            let takes = self.chunk_arg(n, 0, "TransformStream");
            let gives = self.chunk_arg(n, 1, "TransformStream");
            let ctl = Ty::TransformController(Box::new(gives.clone()));
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => self.stream_transformer(e, &takes, &ctl),
                None => self.err(
                    n.span,
                    "`new TransformStream` needs a transformer here, as `{ transform(chunk, c) { ... } }`",
                ),
            }
            for i in 1..3 {
                if let Some(e) = n.arguments.get(i).and_then(|a| a.as_expression()) {
                    self.queuing_strategy(e);
                }
            }
            if n.arguments.len() > 3 {
                self.err(n.span, "`new TransformStream` takes a transformer and two strategies, and nothing after them");
            }
            return Ty::TransformStream(Box::new(takes), Box::new(gives));
        }
        // The decoder already in `runtime/encoding.c` with the chunked path
        // turned on, so the label and the two flags are checked exactly as
        // `new TextDecoder`'s are.
        // `new ReadableStreamDefaultReader(stream)` and its writable twin,
        // which the standard has beside `getReader` and `getWriter` and which
        // are the same call: taking one locks the stream either way.
        if cname == "ReadableStreamDefaultReader" || cname == "WritableStreamDefaultWriter" {
            let readable = cname == "ReadableStreamDefaultReader";
            let what = if readable { "ReadableStream" } else { "WritableStream" };
            let mut elem = Ty::TypedArray(crate::ty::Prim::U8);
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, None);
                    let ok = match (readable, got.inner()) {
                        (true, Ty::ReadableStream(t)) | (false, Ty::WritableStream(t)) => {
                            elem = (**t).clone();
                            true
                        }
                        _ => false,
                    };
                    if !ok {
                        self.err(e.span(), format!("`new {cname}` takes a `{what}`; this is a {got}"));
                    }
                }
                None => self.err(n.span, format!("`new {cname}` needs a `{what}` to lock")),
            }
            if n.arguments.len() > 1 {
                self.err(n.span, format!("`new {cname}` takes a stream and nothing else"));
            }
            return if readable {
                Ty::StreamReader(Box::new(elem))
            } else {
                Ty::StreamWriter(Box::new(elem))
            };
        }
        if cname == "TextDecoderStream" {
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, Some(&Ty::Str));
                self.check(e.span(), &got, &Ty::Str);
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.check_flag_options(e, &["fatal", "ignoreBOM"], "TextDecoderStream");
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new TextDecoderStream` takes a label and its options, and nothing after them");
            }
            return Ty::TextDecoderStream;
        }
        // `new URL(input, base)`, and the free-standing query it carries.
        // Both take strings and nothing else: the record and array-of-pairs
        // forms of a `URLSearchParams` init are arguments the table cannot
        // spell, and each says so by name.
        if cname == "URL" || cname == "URLSearchParams" {
            let most = if cname == "URL" { 2 } else { 1 };
            for i in 0..most {
                if let Some(e) = n.arguments.get(i).and_then(|a| a.as_expression()) {
                    let got = self.tc_expr(e, Some(&Ty::Str));
                    if got.inner() != &Ty::Str {
                        self.err(
                            e.span(),
                            format!("`new {cname}` takes a string here; this is a {got}"),
                        );
                    }
                }
            }
            if cname == "URL" && n.arguments.is_empty() {
                self.err(n.span, "`new URL` needs a URL to parse");
            }
            if n.arguments.len() > most {
                self.err(
                    n.span,
                    format!("`new {cname}` takes {most} argument(s) here and was given {}", n.arguments.len()),
                );
            }
            return if cname == "URL" { Ty::Url } else { Ty::SearchParams };
        }
        if cname == "TextEncoderStream" {
            if !n.arguments.is_empty() {
                self.err(n.span, "`new TextEncoderStream` takes no arguments; it is always UTF-8");
            }
            return Ty::TextEncoderStream;
        }
        if cname == "Response" {
            // A string body or a byte one, which are the two forms the
            // standard's own body extraction produces and the two the runtime
            // can write. The second argument is `{ status, headers }`, which
            // is an object literal the runtime would have to be handed a
            // layout for; `response.headers.set(...)` is how a header is added
            // meanwhile, and it is what the specification's own mutable
            // `Headers` is for.
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, None);
                let ok = matches!(
                    got.inner(),
                    Ty::Str | Ty::TypedArray(_) | Ty::ReadableStream(_)
                );
                if !ok {
                    self.err(
                        e.span(),
                        format!(
                            "`new Response` takes a string, a `Uint8Array` or a `ReadableStream` body here; this is a {got}"
                        ),
                    );
                }
            }
            // `{ status, headers }`, written out at the call. The names are
            // read here rather than at run time, so a misspelling is an error
            // naming it rather than a default nobody asked for; the values are
            // ordinary expressions of the type each option takes.
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.response_init(e);
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new Response` takes a body and an init, and nothing after them");
            }
            return Ty::Response;
        }
        if let Some(p) = crate::ty::Prim::from_name(&cname) {
            // A length, and only a length. The other constructors JavaScript
            // has take a buffer or an array to copy, and neither exists here
            // yet; naming that is better than accepting one and quietly
            // producing an empty array of the wrong size.
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&Ty::Num));
                    if got.inner() != &Ty::Num {
                        self.err(
                            e.span(),
                            format!("`new {}` takes a length; this is a {got}", p.name()),
                        );
                    }
                }
                None => self.err(n.span, format!("`new {}` needs a length", p.name())),
            }
            if n.arguments.len() > 1 {
                self.err(n.span, format!("`new {}` takes one argument here", p.name()));
            }
            return Ty::TypedArray(p);
        }
        if cname == "AbortSignal" {
            self.err(
                n.span,
                "an `AbortSignal` comes from an `AbortController`; `new AbortSignal` is not constructible",
            );
            return Ty::Signal;
        }
        if cname == "Map" || cname == "Set" {
            for arg in &n.arguments {
                if let Some(e) = arg.as_expression() {
                    self.tc_expr(e, None);
                }
            }
            let args: Vec<Ty> = match &n.type_arguments {
                Some(a) => a.params.iter().map(|p| self.resolve(p)).collect(),
                None => Vec::new(),
            };
            if cname == "Set" {
                let t = args.first().cloned().unwrap_or_else(|| {
                    self.err(n.span, "`new Set` needs a type argument here");
                    Ty::Num
                });
                return Ty::Set(Box::new(t));
            }
            if args.len() < 2 {
                self.err(n.span, "`new Map` needs two type arguments here");
                return Ty::Map(Box::new(Ty::Str), Box::new(Ty::Num));
            }
            return Ty::Map(Box::new(args[0].clone()), Box::new(args[1].clone()));
        }
        if cname == "Array" {
            let elem = match &n.type_arguments {
                Some(a) => self.resolve(&a.params[0]),
                None => Ty::Num,
            };
            for arg in &n.arguments {
                if let Some(e) = arg.as_expression() {
                    self.tc_expr(e, Some(&Ty::Num));
                }
            }
            return Ty::Array(Box::new(elem));
        }
        // The rest of the Streams Standard, named rather than unknown. A
        // program reaching for one is told what it is waiting on, which is the
        // difference between a gap and a typo.
        if let Some(why) = stream_not_built(&cname) {
            self.err(n.span, why.to_string());
            return Ty::Num;
        }
        let Some(info) = self.a.classes.get(&cname) else {
            if crate::api::has_surface(&cname) {
                self.err(n.span, format!("`{cname}` is declared but not implemented yet"));
            } else {
                self.err(n.span, format!("unknown class `{cname}`"));
            }
            return Ty::Num;
        };
        let params = info.ctor.clone().unwrap_or_default();
        let min = info.ctor_min;
        if n.arguments.len() < min || n.arguments.len() > params.len() {
            self.err(
                n.span,
                format!(
                    "`new {cname}` expects {}..{} argument(s), got {}",
                    min,
                    params.len(),
                    n.arguments.len()
                ),
            );
        }
        for (arg, want) in n.arguments.iter().zip(&params) {
            if let Some(e) = arg.as_expression() {
                let got = self.tc_expr(e, Some(want));
                self.check(e.span(), &got, want);
            }
        }
        Ty::Class(cname)
    }

    fn tc_call(&mut self, c: &'a CallExpression<'a>) -> Ty {
        if matches!(&c.callee, Expression::Super(_)) {
            // `super(...)` runs the base constructor on the same object.
            let Some(FnKey::Ctor(cls)) = self.cur_fn.clone() else {
                self.err(c.span, "`super()` is only valid in a constructor");
                return Ty::Void;
            };
            let base = self.a.classes.get(&cls).and_then(|ci| ci.base.clone());
            let Some(base) = base else {
                self.err(c.span, format!("`{cls}` has no base class"));
                return Ty::Void;
            };
            let params = self.a.classes[&base].ctor.clone().unwrap_or_default();
            for (arg, want) in c.arguments.iter().zip(&params) {
                if let Some(e) = arg.as_expression() {
                    let got = self.tc_expr(e, Some(want));
                    self.check_assign(e.span(), &got, want);
                }
            }
            return Ty::Void;
        }
        if let Expression::StaticMemberExpression(m) = &c.callee {
            let prop = m.property.name.as_str().to_string();
            if matches!(&m.object, Expression::Super(_)) {
                // `super.m(...)` bypasses the vtable and calls the base body.
                let cls = match self.cur_fn.clone() {
                    Some(FnKey::Method(c, _)) | Some(FnKey::Ctor(c)) => c,
                    _ => {
                        self.err(m.span, "`super` is only valid inside a class");
                        return Ty::Num;
                    }
                };
                let base = self.a.classes.get(&cls).and_then(|ci| ci.base.clone());
                let Some(base) = base else {
                    self.err(m.span, format!("`{cls}` has no base class"));
                    return Ty::Num;
                };
                let Some(sig) = self.a.classes[&base].methods.get(&prop).cloned() else {
                    self.err(m.span, format!("`{base}` has no method `{prop}`"));
                    return Ty::Num;
                };
                for (arg, want) in c.arguments.iter().zip(&sig.params) {
                    if let Some(e) = arg.as_expression() {
                        let got = self.tc_expr(e, Some(want));
                        self.check_assign(e.span(), &got, want);
                    }
                }
                return sig.ret;
            }
            // `util.types.isDate(x)`, whose object is itself a member
            // expression rather than a namespace. The surface is named for the
            // pair, so nothing else has to know it is nested.
            if let Expression::StaticMemberExpression(outer) = &m.object {
                if let Some(Dep::Builtin(base)) = self.module_of(&outer.object) {
                    let nested = format!("{base}.{}", outer.property.name);
                    // `SURFACES` is per-file, so the table itself is what says
                    // whether this pair names one.
                    if crate::api::has_surface(&nested) {
                        let Some(entry) = crate::api::find(&nested, &prop) else {
                            self.err(m.span, format!("`{nested}.{prop}` is not supported"));
                            return Ty::Num;
                        };
                        if matches!(entry.lower, crate::api::Lower::Todo) {
                            self.err(
                                m.span,
                                format!("`{nested}.{prop}` is declared but not implemented yet"),
                            );
                            return Ty::Num;
                        }
                        let sg = entry.sig(&Ty::Void);
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                self.tc_expr(e, None);
                            }
                        }
                        return sg.ret;
                    }
                }
            }
            if let Some(dep) = self.module_of(&m.object) {
                return self.tc_module_call(dep, &prop, c, m.span);
            }
            if let Some(cls) = self.class_value(&m.object) {
                let Some(sg) = self.a.static_method(&cls, &prop) else {
                    return self.static_member_ty(&cls, &prop, m.span);
                };
                let what = format!("`{cls}.{prop}`");
                if c.arguments.len() < sg.min_args || c.arguments.len() > sg.params.len() {
                    self.err(
                        c.span,
                        format!("{what} takes {}..{} argument(s)", sg.min_args, sg.params.len()),
                    );
                }
                return self.tc_call_args(c, &sg.params, sg.ret, &what);
            }
            if let Some(g) = self.global_name(&m.object) {
                // The table is the inventory of the whole surface, including
                // what is declared and not built. Reaching one of those is an
                // error naming it rather than a member that is silently not
                // there, which is the difference between a gap and a mystery.
                if let Some(entry) = crate::api::find(&g, &prop) {
                    if matches!(entry.lower, crate::api::Lower::Todo) {
                        self.err(
                            m.span,
                            format!("`{g}.{prop}` is declared but not implemented yet"),
                        );
                        return (entry.ret)(&Ty::Void);
                    }
                }
                match g.as_str() {
                    // What `stringify` takes is any type at all and what it
                    // answers depends on which, so neither half is a line of
                    // table: this checks the argument is a type the walk can
                    // write, and `build.rs` emits the walk.
                    "JSON" if prop == "stringify" => return self.json_stringify(c, m.span),
                    // The members whose whole job is a counter or a label
                    // table come off the table like any other; only the ones
                    // that print their arguments are checked here, because
                    // what console refuses to print is part of its surface.
                    "console"
                        if crate::api::find("console", &prop).is_some_and(|m| {
                            matches!(m.lower, crate::api::Lower::Rt(..))
                        }) =>
                    {
                        let entry = crate::api::find("console", &prop).expect("checked");
                        let sg = entry.sig(&Ty::Void);
                        let n = c.arguments.len();
                        if !sg.variadic && n > sg.params.len() {
                            self.err(
                                c.span,
                                format!(
                                    "`console.{prop}` takes at most {} argument(s), got {n}",
                                    sg.params.len()
                                ),
                            );
                        }
                        for (arg, want) in c.arguments.iter().zip(&sg.params) {
                            if let Some(e) = arg.as_expression() {
                                self.tc_expr(e, Some(want));
                            }
                        }
                        return sg.ret;
                    }
                    "console"
                        if matches!(
                            prop.as_str(),
                            "log" | "error" | "warn" | "info" | "debug" | "dir"
                                | "group" | "groupCollapsed" | "assert"
                                | "table"
                        ) =>
                    {
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                let t = self.tc_expr(e, None);
                                // An array, an object and a tuple print
                                // through the `util.inspect` walk `build.rs`
                                // emits. What is left here is what has no
                                // written form yet, and each says so by name.
                                if matches!(
                                    t.inner(),
                                    Ty::TypedArray(_) | Ty::Class(_) | Ty::Void
                                ) {
                                    self.err(e.span(), format!("console.log cannot print a `{t}`"));
                                }
                            }
                        }
                        return Ty::Void;
                    }
                    "Array" if prop == "from" => {
                        let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                            self.err(c.span, "`Array.from` needs an argument");
                            return Ty::Num;
                        };
                        let t = self.tc_expr(e, None);
                        return match t.inner() {
                            Ty::Array(x) | Ty::Iter(x) | Ty::Set(x) => Ty::Array(x.clone()),
                            Ty::Str => Ty::Array(Box::new(Ty::Str)),
                            other => {
                                self.err(e.span(), format!("`Array.from` cannot take a `{other}`"));
                                Ty::Num
                            }
                        };
                    }
                    "Number" => {
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                self.tc_expr(e, Some(&Ty::Num));
                            }
                        }
                        return match prop.as_str() {
                            "isInteger" | "isFinite" | "isNaN" | "isSafeInteger" => Ty::Bool,
                            "parseFloat" | "parseInt" => Ty::Num,
                            _ => {
                                self.err(m.span, format!("`Number.{prop}` is not supported"));
                                Ty::Num
                            }
                        };
                    }
                    "Object" => {
                        let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                            self.err(c.span, format!("`Object.{prop}` needs an argument"));
                            return Ty::Num;
                        };
                        let t = self.tc_expr(e, None);
                        let Ty::Shape(i) = t.inner() else {
                            self.err(e.span(), format!("`Object.{prop}` needs an object, got `{t}`"));
                            return Ty::Num;
                        };
                        let sh = self.a.shapes[*i as usize].clone();
                        return match prop.as_str() {
                            "keys" => Ty::Array(Box::new(Ty::Str)),
                            "values" => {
                                let first = sh.fields.first().map(|f| f.ty.clone());
                                match first {
                                    Some(ft) if sh.fields.iter().all(|f| f.ty == ft) => {
                                        Ty::Array(Box::new(ft))
                                    }
                                    _ => {
                                        self.err(
                                            c.span,
                                            "`Object.values` needs every property to have the same type",
                                        );
                                        Ty::Num
                                    }
                                }
                            }
                            "entries" => {
                                let first = sh.fields.first().map(|f| f.ty.clone());
                                match first {
                                    Some(ft) if sh.fields.iter().all(|f| f.ty == ft) => {
                                        Ty::Array(Box::new(Ty::Tuple(vec![Ty::Str, ft])))
                                    }
                                    _ => {
                                        self.err(
                                            c.span,
                                            "`Object.entries` needs every property to have the same type",
                                        );
                                        Ty::Num
                                    }
                                }
                            }
                            _ => {
                                self.err(m.span, format!("`Object.{prop}` is not supported"));
                                Ty::Num
                            }
                        };
                    }
                    // `ReadableStream.from(iterable)` takes an iterable of
                    // anything and answers a stream of it, which is a chunk
                    // type this compiler would have to be given rather than
                    // read off a source.
                    "ReadableStream" if prop == "from" => {
                        self.err(
                            m.span,
                            "`ReadableStream.from` is not built yet; `new ReadableStream({ start(c) { ... } })` is what enqueues a known sequence",
                        );
                        return Ty::ReadableStream(Box::new(Ty::TypedArray(crate::ty::Prim::U8)));
                    }
                    // `URL.canParse` and `URL.parse`, which are the two ways
                    // to ask without a `try`. The second answers `null` rather
                    // than throwing, which is what makes it worth having.
                    "URL" if prop == "canParse" || prop == "parse" => {
                        for i in 0..2 {
                            if let Some(e) = c.arguments.get(i).and_then(|a| a.as_expression()) {
                                let got = self.tc_expr(e, Some(&Ty::Str));
                                self.check(e.span(), &got, &Ty::Str);
                            }
                        }
                        if c.arguments.is_empty() {
                            self.err(m.span, format!("`URL.{prop}` needs a URL"));
                        }
                        if c.arguments.len() > 2 {
                            self.err(m.span, format!("`URL.{prop}` takes a URL and a base"));
                        }
                        return if prop == "canParse" {
                            Ty::Bool
                        } else {
                            Ty::Url.opt_with(crate::ty::Nullish::NULL)
                        };
                    }
                    // Every `Date` static off the table, so adding one is
                    // a line in `src/api/date.rs` and nothing here.
                    "Date" => {
                        let Some(entry) = crate::api::find("Date", &prop) else {
                            self.err(m.span, format!("`Date.{prop}` is not a member of `Date`"));
                            return Ty::Num;
                        };
                        if matches!(entry.lower, crate::api::Lower::Todo) {
                            self.err(
                                m.span,
                                format!("`Date.{prop}` is declared but not implemented yet"),
                            );
                            return Ty::Num;
                        }
                        let sg = entry.sig(&Ty::Void);
                        let n = c.arguments.len();
                        if n < sg.min || (!sg.variadic && n > sg.params.len()) {
                            self.err(
                                c.span,
                                format!(
                                    "`Date.{prop}` takes {}..{} argument(s), got {n}",
                                    sg.min,
                                    sg.params.len()
                                ),
                            );
                        }
                        for (arg, want) in c.arguments.iter().zip(&sg.params) {
                            if let Some(e) = arg.as_expression() {
                                self.tc_expr(e, Some(want));
                            }
                        }
                        return sg.ret;
                    }
                    "Promise" => {
                        let arg = c.arguments.first().and_then(|a| a.as_expression());
                        return match prop.as_str() {
                            "all" => {
                                let t = arg.map(|e| self.tc_expr(e, None)).unwrap_or(Ty::Num);
                                match t {
                                    Ty::Array(inner) => match *inner {
                                        Ty::Promise(v) => Ty::Promise(Box::new(Ty::Array(v))),
                                        other => Ty::Promise(Box::new(Ty::Array(Box::new(other)))),
                                    },
                                    _ => {
                                        self.err(c.span, "`Promise.all` needs an array of promises");
                                        Ty::Num
                                    }
                                }
                            }
                            "resolve" => {
                                let t = arg.map(|e| self.tc_expr(e, None)).unwrap_or(Ty::Void);
                                Ty::Promise(Box::new(t))
                            }
                            // Nothing ever comes back out of a rejection, so
                            // there is no value type to name. `never` is
                            // assignable to whatever the context wanted.
                            "reject" => {
                                if let Some(e) = arg {
                                    self.tc_expr(e, None);
                                }
                                Ty::Promise(Box::new(Ty::Never))
                            }
                            "race" => {
                                let t = arg.map(|e| self.tc_expr(e, None)).unwrap_or(Ty::Num);
                                match t.inner() {
                                    Ty::Array(inner) => match inner.inner() {
                                        Ty::Promise(v) => Ty::Promise(v.clone()),
                                        other => Ty::Promise(Box::new(other.clone())),
                                    },
                                    _ => {
                                        self.err(c.span, "`Promise.race` needs an array of promises");
                                        Ty::Num
                                    }
                                }
                            }
                            "allSettled" => {
                                let t = arg.map(|e| self.tc_expr(e, None)).unwrap_or(Ty::Num);
                                match t.inner() {
                                    Ty::Array(inner) => {
                                        let v = match inner.inner() {
                                            Ty::Promise(v) => (**v).clone(),
                                            other => other.clone(),
                                        };
                                        let u = self.settled_union(v);
                                        Ty::Promise(Box::new(Ty::Array(Box::new(u))))
                                    }
                                    _ => {
                                        self.err(
                                            c.span,
                                            "`Promise.allSettled` needs an array of promises",
                                        );
                                        Ty::Num
                                    }
                                }
                            }
                            "withResolvers" => {
                                let t = match &c.type_arguments {
                                    Some(a) if !a.params.is_empty() => self.resolve(&a.params[0]),
                                    _ => {
                                        self.err(
                                            m.span,
                                            "`Promise.withResolvers` needs its value type \
                                             written out, as in \
                                             `Promise.withResolvers<number>()`: there is no \
                                             argument to infer it from",
                                        );
                                        Ty::Num
                                    }
                                };
                                let resolve = Ty::Fn(Box::new(crate::ty::FnTy {
                                    params: vec![t.clone()],
                                    ret: Ty::Void,
                                }));
                                let reject = Ty::Fn(Box::new(crate::ty::FnTy {
                                    params: vec![Ty::Class("Error".into())],
                                    ret: Ty::Void,
                                }));
                                let fields = vec![
                                    Field {
                                        name: "promise".into(),
                                        ty: Ty::Promise(Box::new(t)),
                                        repr: Repr::F64,
                                    },
                                    Field { name: "reject".into(), ty: reject, repr: Repr::F64 },
                                    Field { name: "resolve".into(), ty: resolve, repr: Repr::F64 },
                                ];
                                Ty::Shape(self.intern_shape(fields))
                            }
                            "any" => {
                                let t = arg.map(|e| self.tc_expr(e, None)).unwrap_or(Ty::Num);
                                if !self.a.classes.contains_key("AggregateError") {
                                    self.err(
                                        m.span,
                                        "`Promise.any` rejects with an `AggregateError`, and \
                                         this program declares an `Error` of its own, so there \
                                         is no `Error` to extend",
                                    );
                                    return Ty::Num;
                                }
                                match t.inner() {
                                    Ty::Array(inner) => match inner.inner() {
                                        Ty::Promise(v) => Ty::Promise(v.clone()),
                                        other => Ty::Promise(Box::new(other.clone())),
                                    },
                                    _ => {
                                        self.err(c.span, "`Promise.any` needs an array of promises");
                                        Ty::Num
                                    }
                                }
                            }
                            _ => {
                                self.err(m.span, format!("`Promise.{prop}` is not supported"));
                                Ty::Num
                            }
                        };
                    }
                    // The table is the whole of what these are, arity and
                    // lowering together. `Math` used to be two lists that did
                    // not agree: `log10` was declared as an intrinsic and
                    // refused here, because this one had never heard of it.
                    // Anything else with a static half joins by being declared,
                    // rather than by growing an arm of its own here.
                    "Math" | "String" => {
                        let surface = g.as_str();
                        let Some(member) = crate::api::find(surface, &prop) else {
                            self.err(m.span, format!("`{surface}.{prop}` is not supported"));
                            return Ty::Num;
                        };
                        if matches!(member.lower, crate::api::Lower::Todo) {
                            self.err(
                                m.span,
                                format!("`{surface}.{prop}` is declared and not built yet"),
                            );
                        }
                        let sig = member.sig(&Ty::Void);
                        let n = c.arguments.len();
                        let ok = if member.is_variadic {
                            n >= sig.min
                        } else {
                            n >= sig.min && n <= sig.params.len()
                        };
                        if !ok {
                            let want = if member.is_variadic {
                                format!("at least {}", sig.min)
                            } else if sig.min == sig.params.len() {
                                format!("{}", sig.min)
                            } else {
                                format!("{} to {}", sig.min, sig.params.len())
                            };
                            self.err(
                                c.span,
                                format!("`{surface}.{prop}` takes {want} argument(s)"),
                            );
                        }
                        // A variadic member repeats its last parameter, which
                        // is what lets one line describe any number of them.
                        for (i, arg) in c.arguments.iter().enumerate() {
                            if let Some(e) = arg.as_expression() {
                                let want = sig
                                    .params
                                    .get(i)
                                    .or_else(|| sig.params.last())
                                    .cloned()
                                    .unwrap_or(Ty::Num);
                                let t = self.tc_expr(e, Some(&want));
                                let fits = match &want {
                                    Ty::Array(_) => matches!(t.inner(), Ty::Array(_)),
                                    _ => t.is_num(),
                                };
                                if !fits {
                                    self.err(e.span(), format!("expected `{want}`, found `{t}`"));
                                }
                            }
                        }
                        return sig.ret;
                    }
                    _ => {}
                }
            }
            let obj = self.tc_expr(&m.object, None);
            let opt_call = m.optional || c.optional;
            if obj.is_opt() && !matches!(obj, Ty::Null | Ty::Undef) && !opt_call {
                self.err(m.span, format!("`{obj}` may be null; use `?.` or narrow it"));
            }
            // `a?.m()` is `undefined` when `a` is nullish.
            let make_opt = opt_call && obj.is_opt();
            let recv = obj.widen_lits().inner().clone();

            // Methods whose result type comes from a callback have to type the
            // callback first, so they are not in the signature table.
            if let Ty::Array(elem) = &recv {
                let e = (**elem).clone();
                match prop.as_str() {
                    "map" => {
                        let hint = Ty::Fn(Box::new(crate::ty::FnTy {
                            params: vec![e, Ty::Num],
                            ret: Ty::Never,
                        }));
                        let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) else {
                            self.err(c.span, "`map` needs a callback");
                            return Ty::Num;
                        };
                        let got = self.tc_expr(cb, Some(&hint));
                        let Ty::Fn(f) = got.inner() else {
                            self.err(cb.span(), "`map` needs a function");
                            return Ty::Num;
                        };
                        return Ty::Array(Box::new(f.ret.clone()));
                    }
                    "reduce" => {
                        let Some(init) = c.arguments.get(1).and_then(|a| a.as_expression()) else {
                            self.err(c.span, "`reduce` needs an initial value here");
                            return Ty::Num;
                        };
                        let acc = self.tc_expr(init, None);
                        let hint = Ty::Fn(Box::new(crate::ty::FnTy {
                            params: vec![acc.clone(), e, Ty::Num],
                            ret: acc.clone(),
                        }));
                        if let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) {
                            let got = self.tc_expr(cb, Some(&hint));
                            self.check_assign(cb.span(), &got, &hint);
                        }
                        return acc;
                    }
                    "find" => {
                        let hint = Ty::Fn(Box::new(crate::ty::FnTy {
                            params: vec![e.clone(), Ty::Num],
                            ret: Ty::Bool,
                        }));
                        if let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) {
                            let got = self.tc_expr(cb, Some(&hint));
                            self.check_assign(cb.span(), &got, &hint);
                        }
                        return e.opt();
                    }
                    _ => {}
                }
            }

            // `p.then(f)` is `await` through a different door: it becomes a
            // task that awaits `p` and calls `f`, so there is one suspension
            // mechanism rather than two. The chained promise is the task's own.
            if let Ty::Promise(v) = &recv {
                let value = (**v).clone();
                if prop == "then" {
                    let cb = Ty::Fn(Box::new(crate::ty::FnTy {
                        params: vec![value.clone()],
                        ret: Ty::Void,
                    }));
                    let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(m.span, "`then` takes a callback");
                        return Ty::Num;
                    };
                    if c.arguments.len() > 1 {
                        self.err(
                            m.span,
                            "`then` with a second callback is not supported; use                              `.catch(...)` after it, which is the same thing and                              reads better",
                        );
                        return Ty::Num;
                    }
                    let got = self.tc_expr(e, Some(&cb));
                    let Ty::Fn(f) = got.inner() else {
                        self.err(e.span(), format!("`then` takes a function, found `{got}`"));
                        return Ty::Num;
                    };
                    if f.params.len() > 1 {
                        self.err(e.span(), "`then`'s callback takes one argument");
                    }
                    if let Some(want) = f.params.first() {
                        if !self.compatible(&value, want) {
                            self.err(
                                e.span(),
                                format!("`then`'s callback takes `{want}`, but the                                          promise settles with `{value}`"),
                            );
                        }
                    }
                    return Ty::Promise(Box::new(f.ret.clone()));
                }
                if prop == "catch" {
                    let cb = Ty::Fn(Box::new(crate::ty::FnTy {
                        params: vec![Ty::Class("Error".into())],
                        ret: value.clone(),
                    }));
                    let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(m.span, "`catch` takes a handler");
                        return Ty::Num;
                    };
                    let got = self.tc_expr(e, Some(&cb));
                    let Ty::Fn(f) = got.inner() else {
                        self.err(e.span(), format!("`catch` takes a function, found `{got}`"));
                        return Ty::Num;
                    };
                    if f.params.len() > 1 {
                        self.err(e.span(), "`catch`'s handler takes one argument");
                    }
                    // TypeScript answers `Promise<T | U>` here. A union of two
                    // unrelated types has no single representation, so the
                    // handler has to answer with something the promise could
                    // already have settled with, and a mismatch is named.
                    //
                    // A handler answering with nothing used to be let through,
                    // which is how `p.catch(() => {})` on a `Promise<number>`
                    // compiled: the reaction then read a double the handler had
                    // never written and trapped on it. Where the promise itself
                    // settles with nothing there is nothing to answer with and
                    // `compatible` says so, so this needs no exception for it.
                    if !self.compatible(&f.ret, &value) {
                        let ret = f.ret.clone();
                        self.err(
                            e.span(),
                            format!(
                                "`catch`'s handler answers with `{ret}`, but the promise settles with `{value}`; a union of the two has no single representation here"
                            ),
                        );
                    }
                    return Ty::Promise(Box::new(value));
                }
                if prop == "finally" {
                    let cb = Ty::Fn(Box::new(crate::ty::FnTy { params: vec![], ret: Ty::Void }));
                    let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(m.span, "`finally` takes a callback");
                        return Ty::Num;
                    };
                    let got = self.tc_expr(e, Some(&cb));
                    let Ty::Fn(f) = got.inner() else {
                        self.err(e.span(), format!("`finally` takes a function, found `{got}`"));
                        return Ty::Num;
                    };
                    if !f.params.is_empty() {
                        self.err(e.span(), "`finally`'s callback takes no arguments");
                    }
                    return Ty::Promise(Box::new(value));
                }
            }

            if recv == Ty::Controller || recv == Ty::Signal {
                return self.tc_abort_method(&recv, &prop, c, m.span);
            }

            if let Ty::Group(t) = &recv {
                let elem = (**t).clone();
                match prop.as_str() {
                    "spawn" => {
                        // A thunk rather than a promise, so the group is what
                        // decides when the work starts. It starts it now,
                        // because calling an async function runs it to its
                        // first suspension point and that is what everything
                        // else here does.
                        let want = Ty::Fn(Box::new(crate::ty::FnTy {
                            params: vec![],
                            ret: Ty::Promise(Box::new(elem)),
                        }));
                        match c.arguments.first().and_then(|a| a.as_expression()) {
                            Some(e) => {
                                let got = self.tc_expr(e, Some(&want));
                                self.check_assign(e.span(), &got, &want);
                            }
                            None => self.err(m.span, "`spawn` needs a function to run"),
                        }
                        return Ty::Void;
                    }
                    "collect" => {
                        if !c.arguments.is_empty() {
                            self.err(m.span, "`collect` takes no arguments");
                        }
                        return Ty::Promise(Box::new(Ty::Array(Box::new(elem))));
                    }
                    _ => {
                        self.err(m.span, format!("`{recv}` has no method `{prop}`"));
                        return Ty::Num;
                    }
                }
            }

            // The same `{ value, done }` an async generator's `next()`
            // answers, because it is the same question: one more or the end.
            if let Ty::StreamReader(t) = &recv {
                if prop == "read" {
                    if !c.arguments.is_empty() {
                        self.err(
                            m.span,
                            "`read` with a view is the BYOB reader, which is not built yet",
                        );
                    }
                    let fields = vec![
                        Field { name: "value".into(), ty: (**t).clone().opt(), repr: Repr::F64 },
                        Field { name: "done".into(), ty: Ty::Bool, repr: Repr::F64 },
                    ];
                    let step = Ty::Shape(self.intern_shape(fields));
                    return Ty::Promise(Box::new(step));
                }
            }

            if let Ty::ReadableStream(t) = &recv {
                if prop == "getReader" && !c.arguments.is_empty() {
                    self.err(
                        m.span,
                        "`getReader({ mode: \"byob\" })` is the BYOB reader, which is not built yet: `read(view)` answers a view over the caller's own buffer, and that is the aliasing question `subarray` also waits on",
                    );
                    return Ty::StreamReader(t.clone());
                }
            }

            // `pipeThrough` is the one member of a stream whose answer depends
            // on its argument rather than on its receiver, so the table cannot
            // spell it: `ReadableStream<In>` through a `TransformStream<In,
            // Out>` is a `ReadableStream<Out>`, and the encoding streams are
            // transforms whose two halves differ.
            if let Ty::ReadableStream(t) = &recv {
                if prop == "pipeThrough" {
                    let elem = (**t).clone();
                    let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(m.span, "`pipeThrough` needs a transform to pipe through");
                        return Ty::ReadableStream(Box::new(elem));
                    };
                    let got = self.tc_expr(e, None);
                    let (takes, gives) = match got.inner() {
                        Ty::TransformStream(..) | Ty::TextDecoderStream | Ty::TextEncoderStream => {
                            (crate::api::in_of(&got), crate::api::out_of(&got))
                        }
                        other => {
                            self.err(
                                e.span(),
                                format!("`pipeThrough` takes a `TransformStream`, a `TextDecoderStream` or a `TextEncoderStream`; this is a {other}"),
                            );
                            return Ty::ReadableStream(Box::new(elem));
                        }
                    };
                    if takes != elem {
                        self.err(
                            e.span(),
                            format!("this transform takes a {takes} and the stream carries a {elem}"),
                        );
                    }
                    if c.arguments.len() > 1 {
                        self.err(m.span, "`pipeThrough` takes a transform and its options, and the options are not built yet");
                    }
                    return Ty::ReadableStream(Box::new(gives));
                }
            }

            // `decode(bytes, { stream: true })`. The option is read off the
            // literal at the call site, exactly as the constructor's two are,
            // so the second argument is an object here rather than the flag it
            // becomes.
            if recv == Ty::TextDecoder && prop == "decode" {
                if let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) {
                    let want = Ty::TypedArray(crate::ty::Prim::U8);
                    let got = self.tc_expr(e, Some(&want));
                    self.check(e.span(), &got, &want);
                }
                if let Some(e) = c.arguments.get(1).and_then(|a| a.as_expression()) {
                    self.check_flag_options(e, &["stream"], "decode");
                }
                if c.arguments.len() > 2 {
                    self.err(m.span, "`decode` takes bytes and its options, and nothing after them");
                }
                return Ty::Str;
            }

            if let Ty::AsyncGen(t) = &recv {
                if prop == "next" {
                    if !c.arguments.is_empty() {
                        self.err(m.span, "`next` with an argument is not supported: nothing here reads what a `yield` is sent");
                    }
                    let fields = vec![
                        Field { name: "value".into(), ty: (**t).clone().opt(), repr: Repr::F64 },
                        Field { name: "done".into(), ty: Ty::Bool, repr: Repr::F64 },
                    ];
                    let step = Ty::Shape(self.intern_shape(fields));
                    return Ty::Promise(Box::new(step));
                }
                self.err(m.span, format!("`{recv}` has no method `{prop}`"));
                return Ty::Num;
            }

            if let Ty::Gen(t) = &recv {
                if prop == "next" {
                    if !c.arguments.is_empty() {
                        self.err(m.span, "`next` with an argument is not supported: nothing here reads what a `yield` is sent");
                    }
                    let fields = vec![
                        Field { name: "value".into(), ty: (**t).clone().opt(), repr: Repr::F64 },
                        Field { name: "done".into(), ty: Ty::Bool, repr: Repr::F64 },
                    ];
                    return Ty::Shape(self.intern_shape(fields));
                }
                self.err(m.span, format!("`{recv}` has no method `{prop}`"));
                return Ty::Num;
            }

            if let Ty::Iter(t) = &recv {
                if prop == "next" {
                    // `{ done: boolean; value: T | undefined }`
                    let fields = vec![
                        Field { name: "value".into(), ty: (**t).clone().opt(), repr: Repr::F64 },
                        Field { name: "done".into(), ty: Ty::Bool, repr: Repr::F64 },
                    ];
                    return Ty::Shape(self.intern_shape(fields));
                }
                self.err(m.span, format!("`{recv}` has no method `{prop}`"));
                return Ty::Num;
            }
            // Every receiver surface is in the table now, so this is the only
            // place a method's signature comes from. A type the table does not
            // name falls through to the arms below, which is where the
            // iterator, generator, promise and group methods still are.
            if let Some(sg) = crate::api::method(&recv, &prop).map(|m| m.sig(&recv)) {
                let n = c.arguments.len();
                if n < sg.min || (!sg.variadic && n > sg.params.len()) {
                    self.err(
                        c.span,
                        format!("`{prop}` takes {}..{} argument(s), got {n}", sg.min, sg.params.len()),
                    );
                }
                for (i, arg) in c.arguments.iter().enumerate() {
                    let Some(e) = arg.as_expression() else { continue };
                    match sg.params.get(i) {
                        Some(want) => {
                            let got = self.tc_expr(e, Some(want));
                            self.check_assign(e.span(), &got, want);
                        }
                        // Past the declared parameters, which is where a
                        // variadic member's arguments live. They still have to
                        // be typed: `build.rs` reads the type of each to decide
                        // how to write it, and one nobody typed is a literal
                        // with no layout.
                        None => {
                            self.tc_expr(e, None);
                        }
                    }
                }
                return if make_opt { sg.ret.opt() } else { sg.ret };
            }

            // A field holding a function is callable through the property that
            // names it. It is not a method: there is no receiver, and the call
            // goes through the closure the field holds.
            if let Some((ft, optional)) = self.callable_field(&recv, &prop) {
                for (arg, want) in c.arguments.iter().zip(&ft.params) {
                    if let Some(e) = arg.as_expression() {
                        let got = self.tc_expr(e, Some(want));
                        self.check_assign(e.span(), &got, want);
                    }
                }
                if c.arguments.len() != ft.params.len() {
                    self.err(
                        c.span,
                        format!(
                            "`{prop}` takes {} argument(s), given {}",
                            ft.params.len(),
                            c.arguments.len()
                        ),
                    );
                }
                // A field that may not hold a function has to be called with
                // `?.()`, and then the answer may be `undefined` too.
                if optional && !c.optional {
                    self.err(c.span, format!("`{prop}` may be undefined; call it with `?.()`"));
                }
                return if optional || make_opt { ft.ret.clone().opt() } else { ft.ret.clone() };
            }

            let Ty::Class(cname) = &recv else {
                self.err(m.span, format!("`{recv}` has no method `{prop}`"));
                return Ty::Num;
            };
            let Some(sig) = self.a.classes.get(cname).and_then(|ci| ci.methods.get(&prop)).cloned()
            else {
                self.err(m.span, format!("`{cname}` has no method `{prop}`"));
                return Ty::Num;
            };
            let what = format!("`{cname}.{prop}`");
            return self.tc_sig_call(c, &sig, &what);
        }

        if let Expression::Identifier(id) = &c.callee {
            let name = id.name.as_str().to_string();
            if let Some(sym) = self.sym_of(id) {
                if let Some((module, member)) = self.a.imports.get(&sym).cloned() {
                    let Some(sg) = crate::api::callable(&module, &member) else {
                        self.err(c.span, format!("`{module}.{member}` is not callable"));
                        return Ty::Num;
                    };
                    let n = c.arguments.len();
                    if n < sg.min || (!sg.variadic && n > sg.params.len()) {
                        self.err(c.span, format!("`{member}` takes {}..{} argument(s)", sg.min, sg.params.len()));
                    }
                    for (arg, want) in c.arguments.iter().zip(&sg.params) {
                        if let Some(e) = arg.as_expression() {
                            let got = self.tc_expr(e, Some(want));
                            self.check_assign(e.span(), &got, want);
                        }
                    }
                    return sg.ret;
                }
            }
            if self.sym_of(id).is_none() && name == "taskGroup" {
                return self.tc_task_group(c);
            }
            if self.sym_of(id).is_none() && name == "Array" {
                self.err(c.span, "call `Array.from(...)` rather than `Array(...)`");
                return Ty::Num;
            }
            if self.sym_of(id).is_none() {
                if let Some(entry) = crate::api::find("", &name) {
                    if matches!(entry.lower, crate::api::Lower::Todo) {
                        self.err(
                            c.span,
                            format!("`{name}` is declared but not implemented yet"),
                        );
                        return (entry.ret)(&Ty::Void);
                    }
                }
                if let Some(sg) = crate::api::callable("", &name) {
                    let n = c.arguments.len();
                    if n < sg.min || (!sg.variadic && n > sg.params.len()) {
                        self.err(c.span, format!("`{name}` takes {}..{} argument(s)", sg.min, sg.params.len()));
                    }
                    for (arg, want) in c.arguments.iter().zip(&sg.params) {
                        if let Some(e) = arg.as_expression() {
                            // `String(x)` accepts anything printable.
                            let hint = if name == "String" { None } else { Some(want) };
                            let got = self.tc_expr(e, hint);
                            if name != "String" {
                                self.check_assign(e.span(), &got, want);
                            }
                        }
                    }
                    return sg.ret;
                }
            }
            let shadowed = self.sym_of(id).is_some_and(|s| self.a.var_ty.contains_key(&s));
            if let Some(sig) = self.fn_sig(&name).cloned().filter(|_| !shadowed) {
                let what = format!("`{name}`");
                return self.tc_sig_call(c, &sig, &what);
            }
        }
        // Anything else must evaluate to a function value.
        let callee = self.tc_expr(&c.callee, None);
        let Ty::Fn(ft) = callee.inner().clone() else {
            self.err(c.span, format!("`{callee}` is not callable"));
            return Ty::Num;
        };
        // `f?.(x)` is the callee itself being the optional link, so a nullish
        // one is the answer rather than an error, and the answer is then
        // `undefined` on that branch.
        if callee.is_opt() && !c.optional {
            self.err(c.span, "this value may be null; narrow it before calling");
        }
        let ret = self.tc_call_args(c, &ft.params, ft.ret.clone(), "this function");
        if c.optional && callee.is_opt() { ret.opt() } else { ret }
    }

    /// Checks a call against a signature. Everything past the fixed parameters
    /// goes to the rest, so `f(a, b, c)` against `f(a, ...more)` checks `b`
    /// and `c` against the element type rather than against nothing.
    fn tc_sig_call(&mut self, c: &'a CallExpression<'a>, sig: &FnSig, what: &str) -> Ty {
        let fixed = if sig.rest { sig.params.len() - 1 } else { sig.params.len() };
        let Some(flat) = self.flat_args(c) else { return sig.ret.clone() };
        let n = flat.len();
        if n < sig.min_args {
            self.err(
                c.span,
                format!("{what} expects at least {} argument(s), got {n}", sig.min_args),
            );
        } else if !sig.rest && n > sig.params.len() {
            self.err(
                c.span,
                format!(
                    "{what} expects {}..{} argument(s), got {n}",
                    sig.min_args,
                    sig.params.len()
                ),
            );
        }
        let rest_elem = match sig.params.last() {
            Some(Ty::Array(e)) if sig.rest => Some((**e).clone()),
            _ => None,
        };
        for (i, arg) in flat.iter().enumerate() {
            let want = if i < fixed { sig.params.get(i).cloned() } else { rest_elem.clone() };
            match arg {
                Flat::Expr(e) => match want {
                    Some(w) => {
                        let got = self.tc_expr(e, Some(&w));
                        self.check_assign(e.span(), &got, &w);
                    }
                    None => {
                        self.tc_expr(e, None);
                    }
                },
                Flat::Spread(span, t) => {
                    if let Some(w) = want {
                        self.check_assign(*span, t, &w);
                    }
                }
            }
        }
        // The body returns `T` and the caller gets `Promise<T>`. Doing it here
        // rather than at each kind of call site is what makes an `async`
        // method behave like an `async` function, which it did not.
        if sig.is_generator {
            return if sig.is_async {
                Ty::AsyncGen(Box::new(sig.yields.clone()))
            } else {
                Ty::Gen(Box::new(sig.yields.clone()))
            };
        }
        if sig.is_async {
            return Ty::Promise(Box::new(sig.ret.clone()));
        }
        sig.ret.clone()
    }

    /// `taskGroup<T>(async (group) => { ... })`.
    ///
    /// One type parameter and a fixed shape. The body answers with the group's
    /// results, which is what `collect` produces, so there is no second type
    /// parameter for a body that answers with something else: that would be a
    /// wrong answer waiting to happen rather than a feature, and it is a
    /// compile error naming itself instead.
    fn tc_task_group(&mut self, c: &'a CallExpression<'a>) -> Ty {
        let elem = match &c.type_arguments {
            Some(a) if !a.params.is_empty() => self.resolve(&a.params[0]),
            _ => {
                self.err(
                    c.span,
                    "`taskGroup` needs its element type written out, as `taskGroup<number>(...)`: nothing here infers it from the body",
                );
                Ty::Num
            }
        };
        let results = Ty::Array(Box::new(elem.clone()));
        let want = Ty::Fn(Box::new(crate::ty::FnTy {
            params: vec![Ty::Group(Box::new(elem))],
            ret: Ty::Promise(Box::new(results.clone())),
        }));
        match c.arguments.first().and_then(|a| a.as_expression()) {
            Some(e) => {
                let got = self.tc_expr(e, Some(&want));
                self.check_assign(e.span(), &got, &want);
            }
            None => self.err(c.span, "`taskGroup` needs a body"),
        }
        if c.arguments.len() > 1 {
            self.err(c.span, "`taskGroup` takes one argument");
        }
        Ty::Promise(Box::new(results))
    }

    /// `controller.abort(reason)` and `signal.throwIfAborted()`.
    ///
    /// `abort` takes its reason rather than defaulting one. Node's default is
    /// a `DOMException` whose message reads "This operation was aborted" and
    /// bun's reads "The operation was aborted." -- there is no default this
    /// compiler could pick that agrees with both engines, and picking a third
    /// would be a divergence from each of them rather than a feature.
    fn tc_abort_method(
        &mut self,
        recv: &Ty,
        prop: &str,
        c: &'a CallExpression<'a>,
        span: Span,
    ) -> Ty {
        match (recv, prop) {
            (Ty::Controller, "abort") => {
                let want = Ty::Class("Error".into());
                match c.arguments.first().and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let got = self.tc_expr(e, Some(&want));
                        self.check_assign(e.span(), &got, &want);
                    }
                    None => self.err(
                        span,
                        "`abort` needs a reason here: node and bun disagree about the default one, so there is no default that matches both",
                    ),
                }
                Ty::Void
            }
            (Ty::Signal, "throwIfAborted") => {
                if !c.arguments.is_empty() {
                    self.err(span, "`throwIfAborted` takes no arguments");
                }
                Ty::Void
            }
            _ => {
                self.err(span, format!("`{recv}` has no method `{prop}`"));
                Ty::Num
            }
        }
    }

    /// The arguments a call passes once a tuple spread is written out. A tuple
    /// has a length this compiler knows, so spreading one keeps the call the
    /// fixed-arity call it was; an array does not, and names itself instead of
    /// becoming a variadic ABI.
    fn flat_args(&mut self, c: &'a CallExpression<'a>) -> Option<Vec<Flat<'a>>> {
        let mut out = Vec::new();
        for arg in &c.arguments {
            match arg {
                Argument::SpreadElement(sp) => {
                    let t = self.tc_expr(&sp.argument, None);
                    match t.inner() {
                        Ty::Tuple(es) => {
                            for e in es {
                                out.push(Flat::Spread(sp.span, e.clone()));
                            }
                        }
                        other => {
                            self.err(
                                sp.span,
                                format!("a spread of `{other}` has no length this compiler knows; spread a tuple or pass the arguments"),
                            );
                            return None;
                        }
                    }
                }
                other => match other.as_expression() {
                    Some(e) => out.push(Flat::Expr(e)),
                    None => {
                        self.err(c.span, "this argument form is outside the supported subset");
                        return None;
                    }
                },
            }
        }
        Some(out)
    }

    fn tc_call_args(
        &mut self,
        c: &'a CallExpression<'a>,
        params: &[Ty],
        ret: Ty,
        what: &str,
    ) -> Ty {
        if c.arguments.len() != params.len() {
            self.err(
                c.span,
                format!("{what} expects {} argument(s), got {}", params.len(), c.arguments.len()),
            );
        }
        for (arg, want) in c.arguments.iter().zip(params) {
            if let Some(e) = arg.as_expression() {
                let got = self.tc_expr(e, Some(want));
                self.check_assign(e.span(), &got, want);
            } else {
                self.err(c.span, "spread arguments are not supported");
            }
        }
        ret
    }


}


// ------------------------------------------------ pass B: repr fixpoint

impl<'a> Infer<'a> {
    /// How an element of `T[]` is held under the current assumptions.
    fn elem_r(&self, elem: &Ty) -> Repr {
        if self.force_f64 { Repr::F64 } else { self.a.elem_repr(elem) }
    }

    /// Give up on holding array elements as integers, for the whole program.
    ///
    /// Called from every site that can put a `number` into an array payload
    /// without proving it integral, and from every site that hands back an
    /// array the compiler did not fill itself. Missing one is a wrong answer
    /// rather than a slow one, which is why `build.rs::elem_convert` refuses
    /// to truncate: a site missed here surfaces as a compile error naming the
    /// expression instead of a silently rounded element.
    fn demote_elem(&mut self) {
        if self.a.num_elem != Repr::F64 {
            self.a.num_elem = Repr::F64;
            self.changed = true;
        }
    }

    /// The element type of `e`'s array type, when it has one.
    fn arr_elem(&self, e: &'a Expression<'a>) -> Option<Ty> {
        match self.a.ty.get(&e.node_id()).map(|t| t.inner()) {
            Some(Ty::Array(el)) => Some((**el).clone()),
            _ => None,
        }
    }

    /// Whether a value of this type is, or resolves to, an array of numbers.
    fn num_array(t: &Ty) -> bool {
        match t.inner() {
            Ty::Array(e) => e.is_num(),
            Ty::Promise(p) => Self::num_array(p),
            _ => false,
        }
    }

    /// Whether this expression hands back an array whose payload some other
    /// site in the program wrote.
    ///
    /// A reference to an existing array is always safe: whichever site built
    /// it is checked in its own right. What is not safe is a fresh array the
    /// runtime filled, because the runtime writes numbers as doubles and knows
    /// nothing of the representation the fixpoint chose.
    fn borrows_payload(&self, e: &'a Expression<'a>) -> bool {
        let c = match e {
            Expression::CallExpression(c) => c,
            // Anything that is not a call is naming an array rather than
            // making one, apart from a literal and a `new`, which their own
            // arms handle.
            Expression::NewExpression(_) => return false,
            _ => return true,
        };
        match &c.callee {
            // A user function, a method, or a value of function type: the
            // array is built inside a body this pass also walks.
            Expression::Identifier(_) => true,
            Expression::StaticMemberExpression(m) => {
                if self.module_of(&m.object).is_some() {
                    return true;
                }
                match self.a.ty.get(&m.object.node_id()).map(|t| t.inner()) {
                    // `filter`, `slice` and friends copy a payload the
                    // compiler laid out. `map` fills a fresh one, and whether
                    // that is safe depends on the callback, which `rp_call`
                    // asks about in its own right.
                    Some(Ty::Array(_)) | Some(Ty::Class(_)) => true,
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// Give up on integer elements because a Map, a Set or an iterator is
    /// about to be snapshotted into an array.
    ///
    /// The runtime holds a map value in a raw eight-byte slot and a set member
    /// as a key, and `ts_map_keys` and `ts_map_values` copy those slots
    /// verbatim. A number in one of them is a double, so the array that comes
    /// back holds doubles whatever the fixpoint decided.
    fn demote_for_snapshot(&mut self, t: &Ty) {
        let holds_num = match t.inner() {
            // A generator carries its values as raw bits read back as a
            // double, exactly as a promise does, so a number that came out of
            // one is a double whatever the rest of the program decided.
            Ty::Set(e) | Ty::Iter(e) | Ty::Gen(e) | Ty::AsyncGen(e) => e.is_num(),
            Ty::Map(k, v) => k.is_num() || v.is_num(),
            _ => false,
        };
        if holds_num {
            self.demote_elem();
        }
    }

    /// Mark an inline callback and say what the loop feeds each parameter.
    ///
    /// The narrowing happens in the callee's prologue, so the only thing that
    /// has to hold is that every value arriving really is integral: a `fptosi`
    /// of anything else rounds. That is why the feed is the payload's own
    /// representation rather than a guess.
    fn feed_callback(&mut self, arg: Option<&'a Expression<'a>>, feeds: &[Repr]) {
        let Some(arg) = arg else { return };
        let params = match arg {
            Expression::ArrowFunctionExpression(f) => &f.params,
            Expression::FunctionExpression(f) => &f.params,
            // A callback named rather than written here has other callers,
            // and they hand it whatever they like.
            _ => return,
        };
        let node = arg.node_id();
        if !self.a.lambdas.contains_key(&node) {
            return;
        }
        self.elem_cb.insert(node);
        for (p, feed) in params.items.iter().zip(feeds) {
            if *feed != Repr::F64 {
                continue;
            }
            let BindingPattern::BindingIdentifier(id) = &p.pattern else { continue };
            if let Some(s) = self.binding_sym(id) {
                if self.a.var_ty.get(&s).is_some_and(|t| t.is_num()) {
                    self.demote_var(s);
                }
            }
        }
    }

    /// The representation a callback's returned value actually has, ignoring
    /// the closure ABI that widens every number to a double on the way out.
    fn callback_nat_ret(&self, arg: Option<&'a Expression<'a>>) -> Repr {
        let Some(arg) = arg else { return Repr::F64 };
        let node = match arg {
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
                arg.node_id()
            }
            // A callback the pass cannot see the body of proves nothing.
            _ => return Repr::F64,
        };
        self.a.lambdas.get(&node).map(|l| l.nat_ret).unwrap_or(Repr::F64)
    }

    fn repr_pass(&mut self, program: &'a Program<'a>) {
        for top in crate::loader::top_level(&program.body) {
            match top {
                crate::loader::Top::Fn(f) => {
                    let Some(id) = &f.id else { continue };
                    let Some(name) = self.fn_key(id.name.as_str()).cloned() else { continue };
                    let sig = self.a.fns[&name].clone();
                    self.bind_param_reprs(&f.params, &sig.params, &sig.param_repr);
                    let prev = self.cur_fn.replace(FnKey::Free(name));
                    if let Some(b) = &f.body {
                        for s in &b.statements {
                            self.rp_stmt(s);
                        }
                    }
                    self.cur_fn = prev;
                }
                crate::loader::Top::Class(c, name) => self.rp_class(c, name),
                crate::loader::Top::Stmt(other) => self.rp_stmt(other),
            }
        }
    }

    fn bind_param_reprs(&mut self, params: &'a FormalParameters<'a>, tys: &[Ty], reprs: &[Repr]) {
        self.bind_param_reprs_at(params, tys, reprs, false)
    }

    /// `abi_free` says the parameters are not pinned to the representation the
    /// signature declares, because the one caller narrows on entry instead.
    fn bind_param_reprs_at(
        &mut self,
        params: &'a FormalParameters<'a>,
        tys: &[Ty],
        reprs: &[Repr],
        abi_free: bool,
    ) {
        for ((p, ty), r) in params.items.iter().zip(tys).zip(reprs) {
            if let Some(init) = &p.initializer {
                let ir = self.rp_expr(init);
                if let BindingPattern::BindingIdentifier(id) = &p.pattern {
                    if let Some(sym) = self.binding_sym(id) {
                        if ir == Repr::F64 && ty.is_num() {
                            self.demote_var(sym);
                        }
                    }
                }
            }
            let BindingPattern::BindingIdentifier(id) = &p.pattern else { continue };
            let Some(s) = self.binding_sym(id) else { continue };
            if ty.is_num() && *r == Repr::F64 && !abi_free {
                self.a.var_repr.insert(s, Repr::F64);
            }
        }
    }

    fn rp_class(&mut self, class: &'a Class<'a>, name: &str) {
        let Some(cname) = self.class_key(name).cloned() else { return };
        for el in &class.body.body {
            if let ClassElement::PropertyDefinition(p) = el {
                if let (Some(v), Some(fname)) = (&p.value, field_name(&p.key)) {
                    let r = self.rp_expr(v);
                    if p.r#static {
                        if r == Repr::F64 {
                            if let Some((owner, _)) = self.a.static_field(&cname, &fname) {
                                if let Some(ci) = self.a.classes.get_mut(&owner) {
                                    if let Some(f) =
                                        ci.statics.iter_mut().find(|f| f.name == fname)
                                    {
                                        if f.repr != Repr::F64 {
                                            f.repr = Repr::F64;
                                            self.changed = true;
                                        }
                                    }
                                }
                            }
                        }
                        continue;
                    }
                    self.demote_field(&cname, &fname, r);
                }
            }
        }
        for el in &class.body.body {
            let ClassElement::MethodDefinition(m) = el else { continue };
            let f = &m.value;
            if m.r#static {
                let Some(mname) = prop_name(&m.key) else { continue };
                let Some(key) = self.a.static_key(&cname, &mname) else { continue };
                let sig = self.a.fns[&key].clone();
                self.bind_param_reprs(&f.params, &sig.params, &sig.param_repr);
                let prev = self.cur_fn.replace(FnKey::Free(key));
                if let Some(b) = &f.body {
                    for st in &b.statements {
                        self.rp_stmt(st);
                    }
                }
                self.cur_fn = prev;
                continue;
            }
            self.this_sym.push(Ty::Class(cname.clone()));
            self.cur_class = Some(cname.clone());
            match m.kind {
                MethodDefinitionKind::Constructor => {
                    let ci = self.a.classes[&cname].clone();
                    self.bind_param_reprs(
                        &f.params,
                        ci.ctor.as_deref().unwrap_or(&[]),
                        &ci.ctor_repr,
                    );
                    let prev = self.cur_fn.replace(FnKey::Ctor(cname.clone()));
                    if let Some(b) = &f.body {
                        for s in &b.statements {
                            self.rp_stmt(s);
                        }
                    }
                    self.cur_fn = prev;
                }
                MethodDefinitionKind::Method => {
                    let Some(mname) = prop_name(&m.key) else { continue };
                    let sig = self.a.classes[&cname].methods[&mname].clone();
                    self.bind_param_reprs(&f.params, &sig.params, &sig.param_repr);
                    let prev = self.cur_fn.replace(FnKey::Method(cname.clone(), mname.clone()));
                    if let Some(b) = &f.body {
                        for s in &b.statements {
                            self.rp_stmt(s);
                        }
                    }
                    self.cur_fn = prev;
                }
                MethodDefinitionKind::Get | MethodDefinitionKind::Set => {
                    let Some(pname) = prop_name(&m.key) else {
                        self.cur_class = None;
                        self.this_sym.pop();
                        continue;
                    };
                    let table = if m.kind == MethodDefinitionKind::Get {
                        self.a.classes[&cname].getters.get(&pname).cloned()
                    } else {
                        self.a.classes[&cname].setters.get(&pname).cloned()
                    };
                    let Some(sig) = table else {
                        self.cur_class = None;
                        self.this_sym.pop();
                        continue;
                    };
                    self.bind_params(&f.params, &sig.params);
                    let prev = self
                        .cur_fn
                        .replace(FnKey::Method(cname.clone(), format!("$acc.{pname}")));
                    if let Some(b) = &f.body {
                        self.tc_seq(&b.statements);
                    }
                    self.cur_fn = prev;
                }
            }
            self.cur_class = None;
            self.this_sym.pop();
        }
    }

    /// Joins the representation of each overridden method across a hierarchy.
    /// Demotion is monotone, so repeating this to a fixed point terminates.
    fn unify_virtual_reprs(&mut self) {
        let names = self.a.class_order.clone();
        for name in &names {
            let c = self.a.classes[name].clone();
            if !c.polymorphic {
                continue;
            }
            for slot in &c.vslots {
                // Collect the join over every class in the hierarchy that has
                // an entry for this slot.
                let mut ret = Repr::Int;
                let mut params: Vec<Repr> = Vec::new();
                let mut holders: Vec<String> = Vec::new();
                for other in &names {
                    let oc = &self.a.classes[other];
                    if !Self::derives_from(&self.a, other, name)
                        && !Self::derives_from(&self.a, name, other)
                    {
                        continue;
                    }
                    let Some(sig) = oc.methods.get(slot) else { continue };
                    ret = ret.join(sig.ret_repr);
                    if params.len() < sig.param_repr.len() {
                        params.resize(sig.param_repr.len(), Repr::Int);
                    }
                    for (i, r) in sig.param_repr.iter().enumerate() {
                        params[i] = params[i].join(*r);
                    }
                    holders.push(other.clone());
                }
                for h in holders {
                    let Some(sig) = self.a.classes.get_mut(&h).and_then(|c| c.methods.get_mut(slot))
                    else {
                        continue;
                    };
                    if sig.ret_repr != ret {
                        sig.ret_repr = ret;
                        self.changed = true;
                    }
                    for (i, r) in sig.param_repr.iter_mut().enumerate() {
                        if let Some(j) = params.get(i) {
                            if *r != *j {
                                *r = *j;
                                self.changed = true;
                            }
                        }
                    }
                }
            }
        }
    }

    fn demote_field(&mut self, class: &str, field: &str, r: Repr) {
        if r != Repr::F64 {
            return;
        }
        let Some(ci) = self.a.classes.get_mut(class) else { return };
        if let Some(i) = ci.fields.iter().position(|f| f.name == field) {
            if ci.fields[i].ty.is_num() && ci.fields[i].repr != Repr::F64 {
                ci.fields[i].repr = Repr::F64;
                self.changed = true;
            }
        }
    }

    /// Two object literals written in different places share one layout when
    /// their fields agree, so `{ n: 1 }` and `{ n: 0.5 }` are one set of
    /// offsets and one field representation: the join over every writer.
    fn demote_shape_field(&mut self, shape: u32, field: &str, r: Repr) {
        if r != Repr::F64 {
            return;
        }
        let Some(sh) = self.a.shapes.get_mut(shape as usize) else { return };
        if let Some(f) = sh.fields.iter_mut().find(|f| f.name == field) {
            if f.ty.is_num() && f.repr != Repr::F64 {
                f.repr = Repr::F64;
                self.changed = true;
            }
        }
    }

    fn shape_field_repr(&self, shape: u32, field: &str) -> Repr {
        self.a
            .shapes
            .get(shape as usize)
            .and_then(|sh| sh.field(field))
            .map(|(_, f)| f.repr)
            .unwrap_or(Repr::F64)
    }

    fn demote_ret(&mut self, r: Repr) {
        if r != Repr::F64 {
            return;
        }
        if let Some(FnKey::Lambda(n)) = self.cur_fn.clone() {
            if let Some(l) = self.a.lambdas.get_mut(&n) {
                if l.ret.is_num() && l.nat_ret != Repr::F64 {
                    l.nat_ret = Repr::F64;
                    self.changed = true;
                }
            }
        }
        let (ret, repr): (&Ty, &mut Repr) = match self.cur_fn.clone() {
            Some(FnKey::Free(n)) => match self.a.fns.get_mut(&n) {
                Some(f) => (&f.ret, &mut f.ret_repr),
                None => return,
            },
            Some(FnKey::Method(c, m)) => {
                let key = m.strip_prefix("$acc.").map(str::to_string);
                let found = match &key {
                    Some(p) => self.a.classes.get_mut(&c).and_then(|ci| ci.getters.get_mut(p)),
                    None => self.a.classes.get_mut(&c).and_then(|ci| ci.methods.get_mut(&m)),
                };
                match found {
                    Some(f) => (&f.ret, &mut f.ret_repr),
                    None => return,
                }
            }
            Some(FnKey::Lambda(n)) => match self.a.lambdas.get_mut(&n) {
                Some(l) => (&l.ret, &mut l.ret_repr),
                None => return,
            },
            _ => return,
        };
        if ret.is_num() && *repr != Repr::F64 {
            *repr = Repr::F64;
            self.changed = true;
        }
    }

    fn rp_stmt(&mut self, stmt: &'a Statement<'a>) {
        match stmt {
            Statement::VariableDeclaration(decl) => self.rp_var_decl(decl),
            Statement::ExpressionStatement(e) => {
                self.rp_expr(&e.expression);
            }
            Statement::ReturnStatement(r) => {
                if let Some(e) = &r.argument {
                    let rr = self.rp_expr(e);
                    self.demote_ret(rr);
                }
            }
            Statement::BlockStatement(b) => {
                for s in &b.body {
                    self.rp_stmt(s);
                }
            }
            Statement::IfStatement(s) => {
                self.rp_expr(&s.test);
                self.rp_stmt(&s.consequent);
                if let Some(a) = &s.alternate {
                    self.rp_stmt(a);
                }
            }
            Statement::WhileStatement(s) => {
                self.rp_expr(&s.test);
                self.rp_stmt(&s.body);
            }
            Statement::DoWhileStatement(s) => {
                self.rp_stmt(&s.body);
                self.rp_expr(&s.test);
            }
            Statement::ForStatement(s) => {
                match &s.init {
                    Some(ForStatementInit::VariableDeclaration(d)) => self.rp_var_decl(d),
                    Some(other) => {
                        if let Some(e) = other.as_expression() {
                            self.rp_expr(e);
                        }
                    }
                    None => {}
                }
                if let Some(t) = &s.test {
                    self.rp_expr(t);
                }
                self.rp_stmt(&s.body);
                if let Some(u) = &s.update {
                    self.rp_expr(u);
                }
            }
            Statement::SwitchStatement(s) => {
                self.rp_expr(&s.discriminant);
                for case in &s.cases {
                    if let Some(t) = &case.test {
                        self.rp_expr(t);
                    }
                    for st in &case.consequent {
                        self.rp_stmt(st);
                    }
                }
            }
            Statement::LabeledStatement(l) => self.rp_stmt(&l.body),
            Statement::ThrowStatement(t) => {
                self.rp_expr(&t.argument);
            }
            Statement::TryStatement(t) => {
                for s in &t.block.body {
                    self.rp_stmt(s);
                }
                if let Some(h) = &t.handler {
                    for s in &h.body.body {
                        self.rp_stmt(s);
                    }
                }
                if let Some(f) = &t.finalizer {
                    for s in &f.body {
                        self.rp_stmt(s);
                    }
                }
            }
            Statement::ForOfStatement(s) => {
                let arr_ty = self.a.ty.get(&s.right.node_id()).cloned();
                self.rp_expr(&s.right);
                // Iterating a Set, a Map or an iterator walks the dense
                // snapshot the runtime builds, and the runtime writes numbers
                // as doubles.
                if let Some(t) = arr_ty.clone() {
                    self.demote_for_snapshot(&t);
                }
                let bound_elem = match arr_ty {
                    Some(Ty::Array(e))
                    | Some(Ty::Gen(e))
                    | Some(Ty::AsyncGen(e))
                    | Some(Ty::ReadableStream(e)) => Some(e),
                    _ => None,
                };
                if let (ForStatementLeft::VariableDeclaration(d), Some(e)) = (&s.left, bound_elem) {
                    if let BindingPattern::BindingIdentifier(id) = &d.declarations[0].id {
                        if let Some(sym) = self.binding_sym(id) {
                            if e.is_num() && self.elem_r(&e) == Repr::F64 {
                                self.demote_var(sym);
                            }
                        }
                    }
                }
                self.rp_stmt(&s.body);
            }
            Statement::ForInStatement(s) => {
                self.rp_expr(&s.right);
                self.rp_stmt(&s.body);
            }
            _ => {}
        }
    }

    fn rp_var_decl(&mut self, decl: &'a VariableDeclaration<'a>) {
        for d in &decl.declarations {
            let BindingPattern::BindingIdentifier(id) = &d.id else { continue };
            let Some(init) = &d.init else { continue };
            let r = self.rp_expr(init);
            if let Some(s) = self.binding_sym(id) {
                if self.a.var_ty.get(&s).is_some_and(|t| t.is_num()) && r == Repr::F64 {
                    self.demote_var(s);
                }
            }
        }
    }

    /// Representation of an expression under the current assumptions.
    fn rp_expr(&mut self, e: &'a Expression<'a>) -> Repr {
        let id = e.node_id();
        let r = self.rp_expr_inner(e);
        self.set_repr(id, r)
    }

    fn rp_expr_inner(&mut self, e: &'a Expression<'a>) -> Repr {
        use BinaryOperator as B;
        match e {
            Expression::NumericLiteral(n) => {
                if is_integral(n.value) { Repr::Int } else { Repr::F64 }
            }
            Expression::Identifier(id) => match self.sym_of(id) {
                Some(s) => self.var_r(s),
                None => Repr::F64,
            },
            Expression::ParenthesizedExpression(p) => self.rp_expr(&p.expression),
            Expression::TSNonNullExpression(p) => self.rp_expr(&p.expression),
            Expression::TSAsExpression(a) => self.rp_expr(&a.expression),
            Expression::TSSatisfiesExpression(a) => self.rp_expr(&a.expression),
            Expression::TemplateLiteral(t) => {
                for x in &t.expressions {
                    self.rp_expr(x);
                }
                Repr::F64
            }
            Expression::SequenceExpression(sq) => {
                let mut r = Repr::F64;
                for e in &sq.expressions {
                    r = self.rp_expr(e);
                }
                r
            }
            Expression::TaggedTemplateExpression(t) => {
                let key = match &t.tag {
                    Expression::Identifier(id) => self.fn_key(id.name.as_str()).cloned(),
                    _ => None,
                };
                let sig = key.map(|k| self.a.fns[&k].clone());
                let fixed = match &sig {
                    Some(s) if s.rest => s.params.len() - 1,
                    Some(s) => s.params.len(),
                    None => 0,
                };
                for (i, e) in t.quasi.expressions.iter().enumerate() {
                    let r = self.rp_expr(e);
                    // The strings are argument zero, so value `i` is
                    // parameter `i + 1`.
                    if let Some(s) = &sig {
                        if r == Repr::F64 && i + 1 < fixed && s.param_repr[i + 1] != Repr::F64 {
                            let k = s.ll_name.trim_start_matches("@ts.").to_string();
                            if let Some(f) = self.a.fns.get_mut(&k) {
                                f.param_repr[i + 1] = Repr::F64;
                                self.changed = true;
                            }
                        }
                    }
                }
                sig.map(|s| s.ret_repr).unwrap_or(Repr::F64)
            }
            Expression::PrivateFieldExpression(p) => {
                let obj_ty = self.a.ty.get(&p.object.node_id()).cloned();
                self.rp_expr(&p.object);
                let name = format!("#{}", p.field.name);
                match obj_ty {
                    Some(Ty::Class(c)) => self
                        .a
                        .classes
                        .get(&c)
                        .and_then(|ci| ci.field(&name))
                        .map(|(_, f)| f.repr)
                        .unwrap_or(Repr::F64),
                    _ => Repr::F64,
                }
            }
            Expression::UnaryExpression(u) => {
                let a = self.rp_expr(&u.argument);
                match u.operator {
                    // `-0` is a distinct double but not a distinct integer, so
                    // negation stays in floating point to preserve the sign of
                    // zero. Negation is rare in hot loops; addition and
                    // multiplication, which are not, keep their integer form.
                    //
                    // A written-out negative integer is the exception, because
                    // there is nothing to preserve: `-2` is an integer and
                    // `-0` is the only literal this excludes. It earns the
                    // exception because `a.indexOf(-2)` otherwise demotes
                    // every array element in the program.
                    UnaryOperator::UnaryNegation => match &u.argument {
                        Expression::NumericLiteral(n)
                            if n.value != 0.0 && is_integral(n.value) =>
                        {
                            Repr::Int
                        }
                        _ => Repr::F64,
                    },
                    UnaryOperator::UnaryPlus => a,
                    UnaryOperator::BitwiseNot => Repr::Int,
                    _ => Repr::F64,
                }
            }
            Expression::BinaryExpression(b) => {
                let l = self.rp_expr(&b.left);
                let r = self.rp_expr(&b.right);
                match b.operator {
                    B::Addition | B::Subtraction | B::Multiplication | B::Remainder => l.join(r),
                    B::BitwiseAnd | B::BitwiseOR | B::BitwiseXOR | B::ShiftLeft
                    | B::ShiftRight | B::ShiftRightZeroFill => Repr::Int,
                    _ => Repr::F64,
                }
            }
            Expression::LogicalExpression(l) => {
                let a = self.rp_expr(&l.left);
                let b = self.rp_expr(&l.right);
                a.join(b)
            }
            Expression::ConditionalExpression(c) => {
                self.rp_expr(&c.test);
                let a = self.rp_expr(&c.consequent);
                let b = self.rp_expr(&c.alternate);
                a.join(b)
            }
            Expression::AssignmentExpression(a) => {
                let rhs = self.rp_expr(&a.right);
                let target_repr = self.target_repr(&a.left);
                let effective = match a.operator {
                    // Division answers a fraction whatever it was given, and
                    // exponentiation goes through `llvm.pow`, which is a
                    // double either way.
                    AssignmentOperator::Division | AssignmentOperator::Exponential => Repr::F64,
                    // A bitwise assignment truncates to 32 bits, so its answer
                    // is an integer however the right hand side was held.
                    AssignmentOperator::BitwiseAnd
                    | AssignmentOperator::BitwiseOR
                    | AssignmentOperator::BitwiseXOR
                    | AssignmentOperator::ShiftLeft
                    | AssignmentOperator::ShiftRight
                    | AssignmentOperator::ShiftRightZeroFill => Repr::Int,
                    _ => rhs,
                };
                self.demote_target(&a.left, effective);
                target_repr.join(effective)
            }
            Expression::UpdateExpression(u) => self.simple_target_repr(&u.argument),
            Expression::CallExpression(c) => {
                let r = self.rp_call(c);
                let t = self.a.ty.get(&e.node_id()).cloned();
                if t.is_some_and(|t| Self::num_array(&t)) && !self.borrows_payload(e) {
                    self.demote_elem();
                }
                r
            }
            Expression::NewExpression(n) => {
                let cname = match &n.callee {
                    Expression::Identifier(id) => {
                        self.class_key(id.name.as_str()).cloned().unwrap_or_default()
                    }
                    Expression::StaticMemberExpression(m) => self
                        .module_of(&m.object)
                        .and_then(|d| match d {
                            Dep::File(f) => self.a.exports[f as usize]
                                .get(m.property.name.as_str())
                                .and_then(|e| e.class.clone()),
                            Dep::Builtin(_) => None,
                        })
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                let ctor_repr = self
                    .a
                    .classes
                    .get(&cname)
                    .map(|c| c.ctor_repr.clone())
                    .unwrap_or_default();
                for (i, arg) in n.arguments.iter().enumerate() {
                    let Some(e) = arg.as_expression() else { continue };
                    let r = self.rp_expr(e);
                    if r == Repr::F64 && i < ctor_repr.len() && ctor_repr[i] != Repr::F64 {
                        if let Some(c) = self.a.classes.get_mut(&cname) {
                            c.ctor_repr[i] = Repr::F64;
                            self.changed = true;
                        }
                    }
                }
                Repr::F64
            }
            Expression::StaticMemberExpression(m) => {
                let prop = m.property.name.as_str().to_string();
                if let Some(c) = self.class_value(&m.object) {
                    return self
                        .a
                        .static_field(&c, &prop)
                        .map(|(_, f)| f.repr)
                        .unwrap_or(Repr::F64);
                }
                if let Some(g) = self.global_name(&m.object) {
                    if g == "Math" {
                        return Repr::F64;
                    }
                }
                let obj_ty = self.a.ty.get(&m.object.node_id()).cloned();
                self.rp_expr(&m.object);
                if prop == "length" {
                    return Repr::Int;
                }
                match obj_ty {
                    Some(Ty::Class(c)) => self
                        .a
                        .classes
                        .get(&c)
                        .and_then(|ci| ci.field(&prop))
                        .map(|(_, f)| f.repr)
                        .unwrap_or(Repr::F64),
                    Some(Ty::Shape(i)) => self.shape_field_repr(i, &prop),
                    _ => Repr::F64,
                }
            }
            Expression::ComputedMemberExpression(m) => {
                self.rp_expr(&m.object);
                self.rp_expr(&m.expression);
                let t = self.a.ty.get(&e.node_id()).cloned().unwrap_or(Ty::Num);
                self.elem_r(&t)
            }
            Expression::ChainExpression(ch) => {
                match &ch.expression {
                    ChainElement::CallExpression(c) => {
                        self.rp_call(c);
                    }
                    ChainElement::TSNonNullExpression(t) => {
                        self.rp_expr(&t.expression);
                    }
                    ChainElement::StaticMemberExpression(m) => {
                        self.rp_expr(&m.object);
                    }
                    ChainElement::ComputedMemberExpression(m) => {
                        self.rp_expr(&m.object);
                        self.rp_expr(&m.expression);
                    }
                    ChainElement::PrivateFieldExpression(_) => {}
                }
                Repr::F64
            }
            Expression::AwaitExpression(a) => {
                self.rp_expr(&a.argument);
                Repr::F64
            }
            Expression::YieldExpression(y) => {
                if let Some(a) = &y.argument {
                    let r = self.rp_expr(a);
                    // A delegated `yield*` reads the inner values back out of
                    // a snapshot or a generator, where a number is a double,
                    // and hands them straight on. So the element repr is
                    // settled by what is being delegated to, not by the
                    // subject expression, which is the container.
                    if y.delegate {
                        if let Some(t) = self.a.ty.get(&a.node_id()).cloned() {
                            self.demote_for_snapshot(&t);
                            if delegated_elem(&t).is_some_and(|e| e.is_num()) {
                                self.demote_elem();
                            }
                        }
                    } else if r == Repr::F64 {
                        self.demote_elem();
                    }
                }
                Repr::F64
            }
            Expression::ObjectExpression(o) => {
                let shape = match self.a.ty.get(&e.node_id()).map(|t| t.inner()) {
                    Some(Ty::Shape(i)) => Some(*i),
                    _ => None,
                };
                for prop in &o.properties {
                    let ObjectPropertyKind::ObjectProperty(pr) = prop else { continue };
                    let r = self.rp_expr(&pr.value);
                    let (Some(shape), Some(name)) = (shape, prop_name(&pr.key)) else {
                        continue;
                    };
                    self.demote_shape_field(shape, &name, r);
                }
                Repr::F64
            }
            Expression::ArrayExpression(a) => {
                let num_elems = self.arr_elem(e).is_some_and(|el| el.is_num());
                for el in &a.elements {
                    if let ArrayExpressionElement::SpreadElement(sp) = el {
                        let r = self.rp_expr(&sp.argument);
                        let _ = r;
                        // Spreading an array copies its payload, so the two
                        // agree by construction. Everything else is a dense
                        // snapshot the runtime built out of doubles.
                        let src = self.a.ty.get(&sp.argument.node_id()).cloned();
                        // A typed array's payload widens to an integer, so
                        // it agrees with an integer element the same way an
                        // array's own payload does.
                        let from_array = matches!(
                            src.as_ref().map(|t| t.inner()),
                            Some(Ty::Array(_) | Ty::TypedArray(_))
                        );
                        if num_elems && !from_array {
                            self.demote_elem();
                        }
                        if let Some(t) = src {
                            self.demote_for_snapshot(&t);
                        }
                        continue;
                    }
                    if let Some(x) = el.as_expression() {
                        let r = self.rp_expr(x);
                        if num_elems && r == Repr::F64 {
                            self.demote_elem();
                        }
                    }
                }
                Repr::F64
            }
            Expression::ArrowFunctionExpression(f) => {
                let node = e.node_id();
                if let Some(l) = self.a.lambdas.get(&node).cloned() {
                    let free = self.elem_cb.contains(&node);
                    self.bind_param_reprs_at(&f.params, &l.params, &l.param_repr, free);
                    let prev = self.cur_fn.replace(FnKey::Lambda(node));
                    match &f.body {
                        ArrowFunctionBody::FunctionBody(b) => {
                            for s in &b.statements {
                                self.rp_stmt(s);
                            }
                        }
                        other => {
                            if let Some(x) = other.as_expression() {
                                let r = self.rp_expr(x);
                                self.demote_ret(r);
                            }
                        }
                    }
                    self.cur_fn = prev;
                }
                Repr::F64
            }
            Expression::FunctionExpression(f) => {
                let node = e.node_id();
                if let Some(l) = self.a.lambdas.get(&node).cloned() {
                    let free = self.elem_cb.contains(&node);
                    self.bind_param_reprs_at(&f.params, &l.params, &l.param_repr, free);
                    let prev = self.cur_fn.replace(FnKey::Lambda(node));
                    if let Some(b) = &f.body {
                        for s in &b.statements {
                            self.rp_stmt(s);
                        }
                    }
                    self.cur_fn = prev;
                }
                Repr::F64
            }
            _ => Repr::F64,
        }
    }

    /// Walk a call's arguments without claiming to know what the call returns.
    ///
    /// Every path out of `rp_call` has to do this. A path that returns without
    /// walking leaves the arguments with no recorded representation, and an
    /// absent entry reads back as `Int`: `isNaN(Number("zz"))` then held the
    /// NaN as an integer, which is 0, and answered false.
    fn rp_args(&mut self, c: &'a CallExpression<'a>) -> Repr {
        for arg in &c.arguments {
            if let Some(e) = arg.as_expression() {
                self.rp_expr(e);
            }
        }
        Repr::F64
    }

    fn rp_call(&mut self, c: &'a CallExpression<'a>) -> Repr {
        if matches!(&c.callee, Expression::Super(_)) {
            for arg in &c.arguments {
                if let Some(e) = arg.as_expression() {
                    self.rp_expr(e);
                }
            }
            return Repr::F64;
        }
        if let Expression::StaticMemberExpression(m) = &c.callee {
            let prop = m.property.name.as_str().to_string();
            if matches!(&m.object, Expression::Super(_)) {
                for arg in &c.arguments {
                    if let Some(e) = arg.as_expression() {
                        self.rp_expr(e);
                    }
                }
                return Repr::F64;
            }
            if let Some(g) = self.global_name(&m.object) {
                match g.as_str() {
                    "console" => {
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                self.rp_expr(e);
                                // Printing a map or a set walks the same dense
                                // snapshot iterating one does, and the runtime
                                // hands those back as doubles whatever the
                                // fixpoint decided about the element.
                                if let Some(t) = self.a.ty.get(&e.node_id()).cloned() {
                                    self.demote_for_snapshot(&t);
                                }
                            }
                        }
                        return Repr::F64;
                    }
                    "Date" => {
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                self.rp_expr(e);
                            }
                        }
                        // `now` is the clock, which the runtime answers as an
                        // i64. Every other static comes back from a helper
                        // whose return type in `src/rt.rs` is a double, and an
                        // epoch millisecond outside the integer range is
                        // exactly what `Date.UTC` can produce.
                        return if prop == "now" { Repr::Int } else { Repr::F64 };
                    }
                    "Math" => {
                        // No arguments at all is not "every argument is an
                        // integer": `Math.min()` is +Infinity, which is the one
                        // answer an i64 cannot hold.
                        let mut all_int = !c.arguments.is_empty();
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                all_int &= self.rp_expr(e) == Repr::Int;
                            }
                        }
                        // A 32-bit multiply is an integer whatever it was
                        // given, because the truncation is part of the answer.
                        if prop == "imul" {
                            return Repr::Int;
                        }
                        return match prop.as_str() {
                            p if all_int
                                && (MATH_INTEGRAL.contains(&p)
                                    || matches!(p, "min" | "max")) =>
                            {
                                Repr::Int
                            }
                            _ => Repr::F64,
                        };
                    }
                    _ => {}
                }
            }
            if let Some(dep) = self.module_of(&m.object) {
                let Dep::File(f) = dep else { return self.rp_args(c) };
                let key = self.a.exports[f as usize].get(&prop).and_then(|e| e.func.clone());
                let Some(key) = key else { return self.rp_args(c) };
                return self.rp_named_call(&key, c);
            }
            let obj_ty = self.a.ty.get(&m.object.node_id()).cloned();
            self.rp_expr(&m.object);
            if let Some(Ty::Array(el)) = &obj_ty {
                let el = el.clone();
                // The loop that runs a callback is one the compiler wrote, and
                // it feeds the element and a counter. Marking happens before
                // the arguments are walked, because walking the lambda is what
                // binds its parameters.
                let er = self.elem_r(&el);
                let first = c.arguments.first().and_then(|a| a.as_expression());
                let mut acc = Repr::F64;
                match prop.as_str() {
                    "map" | "filter" | "forEach" | "some" | "every" | "find"
                    | "findIndex" => self.feed_callback(first, &[er, Repr::Int]),
                    "reduce" | "reduceRight" => {
                        // The accumulator arrives as the seed on the first
                        // turn and as the callback's own result on every one
                        // after, so it is the join of the two. Both start at
                        // `Int` and only demote, so the knot ties.
                        let seed = match c.arguments.get(1).and_then(|a| a.as_expression()) {
                            Some(e) => self.rp_expr(e),
                            None => Repr::F64,
                        };
                        acc = seed.join(self.callback_nat_ret(first));
                        self.feed_callback(first, &[acc, er]);
                    }
                    _ => {}
                }
                let mut args_repr = Vec::new();
                for arg in &c.arguments {
                    if let Some(e) = arg.as_expression() {
                        args_repr.push(self.rp_expr(e));
                    }
                }
                if el.is_num() {
                    match prop.as_str() {
                        // Every one of these puts its argument into the
                        // payload, or compares it against one.
                        "push" | "unshift" | "fill" | "includes" | "indexOf"
                        | "lastIndexOf" => {
                            if args_repr.contains(&Repr::F64) {
                                self.demote_elem();
                            }
                        }
                        // A comparator reads two elements through a closure
                        // whose ABI is doubles, and `ts_array_sort` hands it
                        // the raw payload rather than a widened copy.
                        "sort" if !c.arguments.is_empty() => self.demote_elem(),
                        _ => {}
                    }
                }
                // `map` fills a fresh payload with whatever the callback
                // returns. The closure ABI hands that back as a double, so the
                // element representation survives only where the body is
                // integral anyway.
                if matches!(prop.as_str(), "map" | "flatMap") {
                    let out = self.a.ty.get(&c.node_id()).cloned();
                    if out.is_some_and(|t| Self::num_array(&t)) {
                        let arg = c.arguments.first().and_then(|a| a.as_expression());
                        if self.callback_nat_ret(arg) == Repr::F64 {
                            self.demote_elem();
                        }
                    }
                }
                let el = &el;
                return match prop.as_str() {
                    "push" => Repr::Int,
                    // The methods that hand an element back are the only place
                    // the element representation escapes the payload.
                    "pop" | "shift" | "at" | "find" => self.elem_r(el),
                    "reduce" | "reduceRight" => acc,
                    _ => Repr::F64,
                };
            }
            if matches!(
                obj_ty.as_ref().map(|t| t.inner()),
                Some(Ty::Map(..)) | Some(Ty::Set(_)) | Some(Ty::Iter(_))
            ) && matches!(prop.as_str(), "entries" | "keys" | "values" | "forEach")
            {
                if let Some(t) = obj_ty.clone() {
                    self.demote_for_snapshot(&t);
                }
            }
            let Some(Ty::Class(cname)) = obj_ty else { return self.rp_args(c) };
            let sig = self.a.classes.get(&cname).and_then(|ci| ci.methods.get(&prop)).cloned();
            let Some(sig) = sig else { return self.rp_args(c) };
            for (i, arg) in c.arguments.iter().enumerate() {
                let Some(e) = arg.as_expression() else { continue };
                let r = self.rp_expr(e);
                if r == Repr::F64 && i < sig.param_repr.len() && sig.param_repr[i] != Repr::F64 {
                    if let Some(s) =
                        self.a.classes.get_mut(&cname).and_then(|ci| ci.methods.get_mut(&prop))
                    {
                        s.param_repr[i] = Repr::F64;
                        self.changed = true;
                    }
                }
            }
            return sig.ret_repr;
        }

        let Expression::Identifier(id) = &c.callee else { return self.rp_args(c) };
        let Some(name) = self.fn_key(id.name.as_str()).cloned() else { return self.rp_args(c) };
        self.rp_named_call(&name, c)
    }

    /// A call to a top-level function by its global key. An argument that has
    /// become a double demotes the parameter, which is what carries the
    /// fixpoint across a call.
    fn rp_named_call(&mut self, name: &str, c: &'a CallExpression<'a>) -> Repr {
        let sig = self.a.fns[name].clone();
        // Everything past the fixed parameters goes into the rest array, whose
        // elements are held as doubles whatever the arguments were.
        let fixed = if sig.rest { sig.params.len() - 1 } else { sig.params.len() };
        for (i, arg) in c.arguments.iter().enumerate() {
            let Some(e) = arg.as_expression() else { continue };
            let r = self.rp_expr(e);
            if r == Repr::F64 && i < fixed && sig.param_repr[i] != Repr::F64 {
                if let Some(f) = self.a.fns.get_mut(name) {
                    f.param_repr[i] = Repr::F64;
                    self.changed = true;
                }
            }
        }
        sig.ret_repr
    }

    fn target_repr(&mut self, t: &'a AssignmentTarget<'a>) -> Repr {
        match t {
            AssignmentTarget::AssignmentTargetIdentifier(id) => match self.sym_of(id) {
                Some(s) => self.var_r(s),
                None => Repr::F64,
            },
            AssignmentTarget::PrivateFieldExpression(p) => {
                let obj_ty = self.a.ty.get(&p.object.node_id()).cloned();
                let name = format!("#{}", p.field.name);
                match obj_ty {
                    Some(Ty::Class(c)) => self
                        .a
                        .classes
                        .get(&c)
                        .and_then(|ci| ci.field(&name))
                        .map(|(_, f)| f.repr)
                        .unwrap_or(Repr::F64),
                    _ => Repr::F64,
                }
            }
            AssignmentTarget::StaticMemberExpression(m) => {
                if let Some(c) = self.class_value(&m.object) {
                    return self
                        .a
                        .static_field(&c, m.property.name.as_str())
                        .map(|(_, f)| f.repr)
                        .unwrap_or(Repr::F64);
                }
                let obj_ty = self.a.ty.get(&m.object.node_id()).cloned();
                match obj_ty {
                    Some(Ty::Class(c)) => self
                        .a
                        .classes
                        .get(&c)
                        .and_then(|ci| ci.field(m.property.name.as_str()))
                        .map(|(_, f)| f.repr)
                        .unwrap_or(Repr::F64),
                    Some(Ty::Shape(i)) => {
                        self.shape_field_repr(i, m.property.name.as_str())
                    }
                    _ => Repr::F64,
                }
            }
            _ => Repr::F64,
        }
    }

    fn simple_target_repr(&mut self, t: &'a SimpleAssignmentTarget<'a>) -> Repr {
        match t {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => match self.sym_of(id) {
                Some(s) => self.var_r(s),
                None => Repr::F64,
            },
            SimpleAssignmentTarget::StaticMemberExpression(m) => {
                let obj_ty = self.a.ty.get(&m.object.node_id()).cloned();
                match obj_ty {
                    Some(Ty::Class(c)) => self
                        .a
                        .classes
                        .get(&c)
                        .and_then(|ci| ci.field(m.property.name.as_str()))
                        .map(|(_, f)| f.repr)
                        .unwrap_or(Repr::F64),
                    Some(Ty::Shape(i)) => {
                        self.shape_field_repr(i, m.property.name.as_str())
                    }
                    _ => Repr::F64,
                }
            }
            _ => Repr::F64,
        }
    }

    fn demote_target(&mut self, t: &'a AssignmentTarget<'a>, r: Repr) {
        if r != Repr::F64 {
            return;
        }
        match t {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                if let Some(s) = self.sym_of(id) {
                    if self.a.var_ty.get(&s).is_some_and(|t| t.is_num()) {
                        self.demote_var(s);
                    }
                }
            }
            AssignmentTarget::PrivateFieldExpression(p) => {
                let obj_ty = self.a.ty.get(&p.object.node_id()).cloned();
                if let Some(Ty::Class(c)) = obj_ty {
                    let name = format!("#{}", p.field.name);
                    self.demote_field(&c, &name, Repr::F64);
                }
            }
            AssignmentTarget::StaticMemberExpression(m) => {
                if let Some(c) = self.class_value(&m.object) {
                    let name = m.property.name.as_str().to_string();
                    if let Some((owner, _)) = self.a.static_field(&c, &name) {
                        if let Some(ci) = self.a.classes.get_mut(&owner) {
                            if let Some(f) = ci.statics.iter_mut().find(|f| f.name == name) {
                                if f.repr != Repr::F64 {
                                    f.repr = Repr::F64;
                                    self.changed = true;
                                }
                            }
                        }
                    }
                    return;
                }
                let obj_ty = self.a.ty.get(&m.object.node_id()).cloned();
                match obj_ty {
                    Some(Ty::Class(c)) => {
                        let f = m.property.name.as_str().to_string();
                        self.demote_field(&c, &f, Repr::F64);
                    }
                    Some(Ty::Shape(i)) => {
                        let f = m.property.name.as_str().to_string();
                        self.demote_shape_field(i, &f, Repr::F64);
                    }
                    _ => {}
                }
            }
            AssignmentTarget::ComputedMemberExpression(m) => {
                let obj_ty = self.a.ty.get(&m.object.node_id()).cloned();
                if let Some(Ty::Array(el)) = obj_ty.as_ref().map(|t| t.inner()) {
                    if el.is_num() {
                        self.demote_elem();
                    }
                }
            }
            _ => {}
        }
    }
}

// ------------------------------------------ pass C: bounds-check removal

impl<'a> Infer<'a> {
    /// A call that cannot change an array's length, whoever it is called on.
    ///
    /// Everything in `Math` and `Number` answers from its arguments, and every
    /// string method leaves its receiver alone and hands back a new value. A
    /// call to anything else may reach any array the program holds, including
    /// through a closure, so it has to count as opaque.
    fn harmless_call(&self, c: &'a CallExpression<'a>) -> bool {
        let Expression::StaticMemberExpression(m) = &c.callee else { return false };
        let prop = m.property.name.as_str();
        if let Some(g) = self.global_name(&m.object) {
            return matches!(g.as_str(), "Math" | "Number");
        }
        matches!(self.a.ty.get(&m.object.node_id()).map(|t| t.inner()), Some(Ty::Str))
            && crate::api::find("String.prototype", prop).is_some()
    }

    fn bce_pass(&mut self, program: &'a Program<'a>) {
        for top in crate::loader::top_level(&program.body) {
            match top {
                crate::loader::Top::Fn(f) => {
                    if let Some(b) = &f.body {
                        for s in &b.statements {
                            self.bce_stmt(s);
                        }
                    }
                }
                crate::loader::Top::Class(c, _) => {
                    for el in &c.body.body {
                        if let ClassElement::MethodDefinition(m) = el {
                            if let Some(b) = &m.value.body {
                                for s in &b.statements {
                                    self.bce_stmt(s);
                                }
                            }
                        }
                    }
                }
                crate::loader::Top::Stmt(other) => self.bce_stmt(other),
            }
        }
    }

    /// Recognises `for (let i = <const >= 0>; i < a.length; i++)` where neither
    /// `i` nor `a` is disturbed by the body. Inside such a loop `a[i]` cannot
    /// be out of range, so the check is dropped entirely and the load becomes a
    /// plain `getelementptr` that LLVM is free to vectorise.
    fn loop_fact(&self, s: &'a ForStatement<'a>) -> Option<LoopFact> {
        let Some(ForStatementInit::VariableDeclaration(d)) = &s.init else { return None };
        if d.declarations.len() != 1 {
            return None;
        }
        let decl = &d.declarations[0];
        let BindingPattern::BindingIdentifier(id) = &decl.id else { return None };
        let iv = self.binding_sym(id)?;
        let start_ok = match &decl.init {
            Some(Expression::NumericLiteral(n)) => n.value >= 0.0 && is_integral(n.value),
            _ => false,
        };
        if !start_ok {
            return None;
        }

        let Some(Expression::BinaryExpression(test)) = &s.test else { return None };
        if test.operator != BinaryOperator::LessThan {
            return None;
        }
        let Expression::Identifier(lhs) = &test.left else { return None };
        if self.sym_of(lhs) != Some(iv) {
            return None;
        }
        let Expression::StaticMemberExpression(len) = &test.right else { return None };
        if len.property.name.as_str() != "length" {
            return None;
        }
        let Expression::Identifier(arr_id) = &len.object else { return None };
        let arr = self.sym_of(arr_id)?;

        let Some(Expression::UpdateExpression(u)) = &s.update else { return None };
        let SimpleAssignmentTarget::AssignmentTargetIdentifier(uid) = &u.argument else {
            return None;
        };
        if self.sym_of(uid) != Some(iv) || u.operator != oxc_syntax::operator::UpdateOperator::Increment
        {
            return None;
        }

        // The body must not move the induction variable or resize the array.
        let mut eff = Effects { exempt: Some((iv, arr)), ..Effects::default() };
        self.collect_effects(&s.body, &mut eff);
        if eff.assigned.contains(&iv)
            || eff.assigned.contains(&arr)
            || eff.resized.contains(&arr)
            || eff.opaque_call
        {
            return None;
        }
        // A store at the induction variable into some *other* array cannot
        // grow that array once it is as long as this loop's bound. The array
        // has to be one nothing else in the body resizes, or the guard would
        // stop holding partway through.
        let mut guarded: Vec<SymbolId> = eff
            .at_iv
            .iter()
            .copied()
            .filter(|b| *b != arr && !eff.resized_elsewhere.contains(b) && !eff.assigned.contains(b))
            .collect();
        guarded.sort();
        Some(LoopFact { guarded, iv, bound_array: Some(arr), nonneg: true })
    }

    fn collect_effects(&self, s: &'a Statement<'a>, eff: &mut Effects) {
        match s {
            Statement::ExpressionStatement(e) => self.effects_expr(&e.expression, eff),
            Statement::BlockStatement(b) => {
                for x in &b.body {
                    self.collect_effects(x, eff);
                }
            }
            Statement::IfStatement(i) => {
                self.effects_expr(&i.test, eff);
                self.collect_effects(&i.consequent, eff);
                if let Some(a) = &i.alternate {
                    self.collect_effects(a, eff);
                }
            }
            Statement::WhileStatement(w) => {
                self.effects_expr(&w.test, eff);
                self.collect_effects(&w.body, eff);
            }
            Statement::ForStatement(f) => {
                if let Some(ForStatementInit::VariableDeclaration(d)) = &f.init {
                    for x in &d.declarations {
                        if let Some(i) = &x.init {
                            self.effects_expr(i, eff);
                        }
                    }
                }
                if let Some(t) = &f.test {
                    self.effects_expr(t, eff);
                }
                if let Some(u) = &f.update {
                    self.effects_expr(u, eff);
                }
                self.collect_effects(&f.body, eff);
            }
            Statement::ForOfStatement(f) => {
                self.effects_expr(&f.right, eff);
                self.collect_effects(&f.body, eff);
            }
            Statement::ForInStatement(f) => {
                self.effects_expr(&f.right, eff);
                self.collect_effects(&f.body, eff);
            }
            Statement::VariableDeclaration(d) => {
                for x in &d.declarations {
                    if let Some(i) = &x.init {
                        self.effects_expr(i, eff);
                    }
                }
            }
            Statement::ReturnStatement(r) => {
                if let Some(e) = &r.argument {
                    self.effects_expr(e, eff);
                }
            }
            _ => {}
        }
    }

    fn effects_expr(&self, e: &'a Expression<'a>, eff: &mut Effects) {
        match e {
            Expression::AssignmentExpression(a) => {
                match &a.left {
                    AssignmentTarget::AssignmentTargetIdentifier(id) => {
                        if let Some(s) = self.sym_of(id) {
                            eff.assigned.insert(s);
                        }
                    }
                    AssignmentTarget::ComputedMemberExpression(m) => {
                        // A store can extend the array, which changes `length`.
                        // The one that cannot is the store the fact under test
                        // already bounds: `a[i] = v` inside `i < a.length` is
                        // in range whenever the fact holds, so it leaves the
                        // length alone and the fact holds on the next turn too.
                        if let Expression::Identifier(id) = &m.object {
                            if let Some(s) = self.sym_of(id) {
                                if eff.indexed_at_iv(self, &m.expression) {
                                    eff.at_iv.insert(s);
                                } else {
                                    eff.resized_elsewhere.insert(s);
                                }
                                if !eff.bounded_store(self, s, &m.expression) {
                                    eff.resized.insert(s);
                                }
                            }
                        }
                        self.effects_expr(&m.expression, eff);
                    }
                    _ => {}
                }
                self.effects_expr(&a.right, eff);
            }
            Expression::UpdateExpression(u) => {
                if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &u.argument {
                    if let Some(s) = self.sym_of(id) {
                        eff.assigned.insert(s);
                    }
                }
            }
            Expression::CallExpression(c) => {
                if !self.harmless_call(c) {
                    eff.opaque_call = true;
                }
                if let Expression::StaticMemberExpression(m) = &c.callee {
                    let p = m.property.name.as_str();
                    if p == "push" || p == "pop" {
                        if let Expression::Identifier(id) = &m.object {
                            if let Some(s) = self.sym_of(id) {
                                eff.resized.insert(s);
                                eff.resized_elsewhere.insert(s);
                            }
                        }
                    }
                    self.effects_expr(&m.object, eff);
                }
                for arg in &c.arguments {
                    if let Some(x) = arg.as_expression() {
                        self.effects_expr(x, eff);
                    }
                }
            }
            Expression::BinaryExpression(b) => {
                self.effects_expr(&b.left, eff);
                self.effects_expr(&b.right, eff);
            }
            Expression::LogicalExpression(b) => {
                self.effects_expr(&b.left, eff);
                self.effects_expr(&b.right, eff);
            }
            Expression::ConditionalExpression(c) => {
                self.effects_expr(&c.test, eff);
                self.effects_expr(&c.consequent, eff);
                self.effects_expr(&c.alternate, eff);
            }
            Expression::UnaryExpression(u) => self.effects_expr(&u.argument, eff),
            Expression::ParenthesizedExpression(p) => {
                self.effects_expr(&p.expression, eff)
            }
            Expression::ComputedMemberExpression(m) => {
                self.effects_expr(&m.object, eff);
                self.effects_expr(&m.expression, eff);
            }
            Expression::StaticMemberExpression(m) => {
                self.effects_expr(&m.object, eff)
            }
            Expression::TemplateLiteral(t) => {
                for x in &t.expressions {
                    self.effects_expr(x, eff);
                }
            }
            Expression::NewExpression(n) => {
                for arg in &n.arguments {
                    if let Some(x) = arg.as_expression() {
                        self.effects_expr(x, eff);
                    }
                }
            }
            _ => {}
        }
    }

    fn bce_stmt(&mut self, s: &'a Statement<'a>) {
        match s {
            Statement::ForStatement(f) => {
                let fact = self.loop_fact(f);
                if let Some(t) = &f.test {
                    self.bce_expr(t);
                }
                let pushed = fact.is_some();
                if let Some(fact) = fact {
                    if !fact.guarded.is_empty() {
                        let bound = fact.bound_array.expect("a fact names its bound");
                        self.a.loop_guards.insert(
                            f.node_id(),
                            LoopGuard { bound, guarded: fact.guarded.clone() },
                        );
                    }
                    self.loop_facts.push(fact);
                }
                self.bce_stmt(&f.body);
                if pushed {
                    self.loop_facts.pop();
                }
            }
            Statement::BlockStatement(b) => {
                for x in &b.body {
                    self.bce_stmt(x);
                }
            }
            Statement::IfStatement(i) => {
                self.bce_expr(&i.test);
                self.bce_stmt(&i.consequent);
                if let Some(a) = &i.alternate {
                    self.bce_stmt(a);
                }
            }
            Statement::WhileStatement(w) => {
                self.bce_expr(&w.test);
                self.bce_stmt(&w.body);
            }
            Statement::DoWhileStatement(w) => {
                self.bce_stmt(&w.body);
                self.bce_expr(&w.test);
            }
            Statement::LabeledStatement(l) => self.bce_stmt(&l.body),
            Statement::ForOfStatement(f) => self.bce_stmt(&f.body),
            Statement::ForInStatement(f) => self.bce_stmt(&f.body),
            Statement::ExpressionStatement(e) => self.bce_expr(&e.expression),
            Statement::VariableDeclaration(d) => {
                for x in &d.declarations {
                    if let Some(i) = &x.init {
                        self.bce_expr(i);
                    }
                }
            }
            Statement::ReturnStatement(r) => {
                if let Some(e) = &r.argument {
                    self.bce_expr(e);
                }
            }
            _ => {}
        }
    }

    fn in_bounds(&self, m: &'a ComputedMemberExpression<'a>) -> bool {
        let Expression::Identifier(arr) = &m.object else { return false };
        let Expression::Identifier(idx) = &m.expression else { return false };
        let (Some(a), Some(i)) = (self.sym_of(arr), self.sym_of(idx)) else { return false };
        self.loop_facts
            .iter()
            .any(|f| f.iv == i && f.nonneg && f.bound_array == Some(a))
    }

    fn bce_expr(&mut self, e: &'a Expression<'a>) {
        match e {
            Expression::ComputedMemberExpression(m) => {
                if self.in_bounds(m) {
                    self.a.unchecked.insert(e.node_id());
                }
                self.bce_expr(&m.object);
                self.bce_expr(&m.expression);
            }
            Expression::AssignmentExpression(a) => {
                if let AssignmentTarget::ComputedMemberExpression(m) = &a.left {
                    if self.in_bounds(m) {
                        self.a.unchecked.insert(a.left.node_id());
                    }
                    self.bce_expr(&m.expression);
                }
                self.bce_expr(&a.right);
            }
            Expression::BinaryExpression(b) => {
                self.bce_expr(&b.left);
                self.bce_expr(&b.right);
            }
            Expression::LogicalExpression(b) => {
                self.bce_expr(&b.left);
                self.bce_expr(&b.right);
            }
            Expression::ConditionalExpression(c) => {
                self.bce_expr(&c.test);
                self.bce_expr(&c.consequent);
                self.bce_expr(&c.alternate);
            }
            Expression::UnaryExpression(u) => self.bce_expr(&u.argument),
            Expression::ParenthesizedExpression(p) => self.bce_expr(&p.expression),
            // `a[i]!` and `a[i] as T` are the index read with a wrapper on it,
            // and not walking through them left the read checked. That costs
            // the loop a second exit, which is enough on its own to stop the
            // vectoriser.
            Expression::TSNonNullExpression(t) => self.bce_expr(&t.expression),
            Expression::TSAsExpression(t) => self.bce_expr(&t.expression),
            Expression::TSSatisfiesExpression(t) => self.bce_expr(&t.expression),
            Expression::SequenceExpression(sq) => {
                for x in &sq.expressions {
                    self.bce_expr(x);
                }
            }
            Expression::StaticMemberExpression(m) => self.bce_expr(&m.object),
            Expression::CallExpression(c) => {
                if let Expression::StaticMemberExpression(m) = &c.callee {
                    self.bce_expr(&m.object);
                }
                for arg in &c.arguments {
                    if let Some(x) = arg.as_expression() {
                        self.bce_expr(x);
                    }
                }
            }
            Expression::TemplateLiteral(t) => {
                for x in &t.expressions {
                    self.bce_expr(x);
                }
            }
            _ => {}
        }
    }
}

// ------------------------------------------- pass D: escape analysis

impl<'a> Infer<'a> {
    /// A `const p = new C(...)` whose every use is a field access cannot outlive
    /// its frame, so it becomes an `alloca` and SROA usually deletes it
    /// outright. Nominal class types are what make this cheap: the set of
    /// operations that can be applied to a `C` is closed and known, so
    /// "every use is a field access" is decidable by inspection.
    pub fn escape_pass(&mut self, program: &'a Program<'a>) {
        let mut bodies: Vec<&[Statement<'a>]> = Vec::new();
        let mut top: Vec<&Statement<'a>> = Vec::new();
        for stmt in crate::loader::top_level(&program.body) {
            match stmt {
                crate::loader::Top::Fn(f) => {
                    if let Some(b) = &f.body {
                        bodies.push(&b.statements);
                    }
                }
                crate::loader::Top::Class(c, _) => {
                    for el in &c.body.body {
                        if let ClassElement::MethodDefinition(m) = el {
                            if let Some(b) = &m.value.body {
                                bodies.push(&b.statements);
                            }
                        }
                    }
                }
                crate::loader::Top::Stmt(other) => top.push(other),
            }
        }
        for b in bodies {
            self.escape_body(b);
        }
        let owned: Vec<&Statement<'a>> = top;
        self.escape_slice(&owned);
    }

    fn escape_body(&mut self, stmts: &'a [Statement<'a>]) {
        let refs: Vec<&Statement<'a>> = stmts.iter().collect();
        self.escape_slice(&refs);
    }

    fn escape_slice(&mut self, stmts: &[&Statement<'a>]) {
        let mut cands: HashMap<SymbolId, NodeId> = HashMap::new();
        for s in stmts {
            self.collect_candidates(s, &mut cands);
        }
        if cands.is_empty() {
            return;
        }
        let mut escaped: HashSet<SymbolId> = HashSet::new();
        for s in stmts {
            self.scan_escapes(s, &cands, &mut escaped);
        }
        for (sym, node) in cands {
            if !escaped.contains(&sym) {
                self.a.stack_new.insert(node);
            }
        }
    }

    fn collect_candidates(&self, s: &'a Statement<'a>, out: &mut HashMap<SymbolId, NodeId>) {
        match s {
            Statement::VariableDeclaration(d) => {
                if d.kind != VariableDeclarationKind::Const {
                    return;
                }
                for x in &d.declarations {
                    let BindingPattern::BindingIdentifier(id) = &x.id else { continue };
                    let Some(Expression::NewExpression(n)) = &x.init else { continue };
                    let Expression::Identifier(c) = &n.callee else { continue };
                    if !self.a.classes.contains_key(c.name.as_str()) {
                        continue;
                    }
                    if let Some(sym) = self.binding_sym(id) {
                        out.insert(sym, x.init.as_ref().unwrap().node_id());
                    }
                }
            }
            Statement::BlockStatement(b) => {
                for x in &b.body {
                    self.collect_candidates(x, out);
                }
            }
            Statement::IfStatement(i) => {
                self.collect_candidates(&i.consequent, out);
                if let Some(a) = &i.alternate {
                    self.collect_candidates(a, out);
                }
            }
            Statement::WhileStatement(w) => self.collect_candidates(&w.body, out),
            Statement::ForStatement(f) => self.collect_candidates(&f.body, out),
            Statement::ForOfStatement(f) => self.collect_candidates(&f.body, out),
            Statement::ForInStatement(f) => self.collect_candidates(&f.body, out),
            _ => {}
        }
    }

    fn scan_escapes(
        &self,
        s: &'a Statement<'a>,
        cands: &HashMap<SymbolId, NodeId>,
        out: &mut HashSet<SymbolId>,
    ) {
        match s {
            Statement::VariableDeclaration(d) => {
                for x in &d.declarations {
                    let is_cand_init = matches!(&x.id, BindingPattern::BindingIdentifier(id)
                        if self.binding_sym(id).is_some_and(|s| cands.contains_key(&s)));
                    if let Some(i) = &x.init {
                        if !is_cand_init {
                            self.esc_expr(i, cands, out);
                        } else if let Expression::NewExpression(n) = i {
                            for a in &n.arguments {
                                if let Some(e) = a.as_expression() {
                                    self.esc_expr(e, cands, out);
                                }
                            }
                        }
                    }
                }
            }
            Statement::ExpressionStatement(e) => self.esc_expr(&e.expression, cands, out),
            Statement::ReturnStatement(r) => {
                if let Some(e) = &r.argument {
                    self.esc_expr(e, cands, out);
                }
            }
            Statement::BlockStatement(b) => {
                for x in &b.body {
                    self.scan_escapes(x, cands, out);
                }
            }
            Statement::IfStatement(i) => {
                self.esc_expr(&i.test, cands, out);
                self.scan_escapes(&i.consequent, cands, out);
                if let Some(a) = &i.alternate {
                    self.scan_escapes(a, cands, out);
                }
            }
            Statement::WhileStatement(w) => {
                self.esc_expr(&w.test, cands, out);
                self.scan_escapes(&w.body, cands, out);
            }
            Statement::ForStatement(f) => {
                if let Some(ForStatementInit::VariableDeclaration(d)) = &f.init {
                    for x in &d.declarations {
                        if let Some(i) = &x.init {
                            self.esc_expr(i, cands, out);
                        }
                    }
                }
                if let Some(t) = &f.test {
                    self.esc_expr(t, cands, out);
                }
                if let Some(u) = &f.update {
                    self.esc_expr(u, cands, out);
                }
                self.scan_escapes(&f.body, cands, out);
            }
            Statement::ForOfStatement(f) => {
                self.esc_expr(&f.right, cands, out);
                self.scan_escapes(&f.body, cands, out);
            }
            Statement::ForInStatement(f) => {
                self.esc_expr(&f.right, cands, out);
                self.scan_escapes(&f.body, cands, out);
            }
            _ => {}
        }
    }

    fn esc_expr(
        &self,
        e: &'a Expression<'a>,
        cands: &HashMap<SymbolId, NodeId>,
        out: &mut HashSet<SymbolId>,
    ) {
        match e {
            // `p.x` consumes `p` safely: the value that flows on is the field,
            // not the object.
            Expression::StaticMemberExpression(m) => {
                if let Expression::Identifier(id) = &m.object {
                    if self.sym_of(id).is_some_and(|s| cands.contains_key(&s)) {
                        return;
                    }
                }
                self.esc_expr(&m.object, cands, out);
            }
            Expression::Identifier(id) => {
                if let Some(s) = self.sym_of(id) {
                    if cands.contains_key(&s) {
                        out.insert(s);
                    }
                }
            }
            Expression::AssignmentExpression(a) => {
                match &a.left {
                    AssignmentTarget::StaticMemberExpression(m) => {
                        if let Expression::Identifier(id) = &m.object {
                            if self.sym_of(id).is_some_and(|s| cands.contains_key(&s)) {
                                self.esc_expr(&a.right, cands, out);
                                return;
                            }
                        }
                        self.esc_expr(&m.object, cands, out);
                    }
                    AssignmentTarget::ComputedMemberExpression(m) => {
                        self.esc_expr(&m.object, cands, out);
                        self.esc_expr(&m.expression, cands, out);
                    }
                    _ => {}
                }
                self.esc_expr(&a.right, cands, out);
            }
            Expression::CallExpression(c) => {
                // A method call receives `this`; treat the receiver as escaping
                // unless the callee is known not to keep it.
                if let Expression::StaticMemberExpression(m) = &c.callee {
                    self.esc_expr(&m.object, cands, out);
                }
                for a in &c.arguments {
                    if let Some(x) = a.as_expression() {
                        self.esc_expr(x, cands, out);
                    }
                }
            }
            Expression::BinaryExpression(b) => {
                self.esc_expr(&b.left, cands, out);
                self.esc_expr(&b.right, cands, out);
            }
            Expression::LogicalExpression(b) => {
                self.esc_expr(&b.left, cands, out);
                self.esc_expr(&b.right, cands, out);
            }
            Expression::ConditionalExpression(c) => {
                self.esc_expr(&c.test, cands, out);
                self.esc_expr(&c.consequent, cands, out);
                self.esc_expr(&c.alternate, cands, out);
            }
            Expression::UnaryExpression(u) => self.esc_expr(&u.argument, cands, out),
            Expression::UpdateExpression(_) => {}
            Expression::ParenthesizedExpression(p) => self.esc_expr(&p.expression, cands, out),
            Expression::TSAsExpression(p) => self.esc_expr(&p.expression, cands, out),
            Expression::TSSatisfiesExpression(p) => self.esc_expr(&p.expression, cands, out),
            Expression::TSNonNullExpression(p) => self.esc_expr(&p.expression, cands, out),
            Expression::ComputedMemberExpression(m) => {
                self.esc_expr(&m.object, cands, out);
                self.esc_expr(&m.expression, cands, out);
            }
            Expression::TemplateLiteral(t) => {
                for x in &t.expressions {
                    self.esc_expr(x, cands, out);
                }
            }
            Expression::NewExpression(n) => {
                for a in &n.arguments {
                    if let Some(x) = a.as_expression() {
                        self.esc_expr(x, cands, out);
                    }
                }
            }
            Expression::ArrayExpression(a) => {
                for x in &a.elements {
                    if let Some(x) = x.as_expression() {
                        self.esc_expr(x, cands, out);
                    }
                }
            }
            _ => {}
        }
    }
}

// ----------------------------------------------------------- closures

use oxc_ast_visit::Visit;

/// Collects the symbols a subtree declares and the symbols it references, so
/// the difference is the subtree's free variables.
struct FreeVars<'x, 'a> {
    sem: &'x Semantic<'a>,
    declared: HashSet<SymbolId>,
    referenced: Vec<SymbolId>,
}

impl<'a> Visit<'a> for FreeVars<'_, 'a> {
    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        if let Some(s) = it.symbol_id.get() {
            self.declared.insert(s);
        }
    }
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if let Some(rid) = it.reference_id.get() {
            if let Some(s) = self.sem.scoping().get_reference(rid).symbol_id() {
                self.referenced.push(s);
            }
        }
    }
}

pub enum LamBody<'a> {
    Block(&'a FunctionBody<'a>),
    Expr(&'a Expression<'a>),
}

impl<'a> Infer<'a> {
    /// Free variables of a lambda, in first-reference order so the env layout
    /// is deterministic. Top-level bindings are excluded: they are reachable as
    /// module globals and need no capture.
    fn free_vars(&self, params: &'a FormalParameters<'a>, body: &LamBody<'a>) -> Vec<SymbolId> {
        let mut fv = FreeVars { sem: self.sem(), declared: HashSet::new(), referenced: Vec::new() };
        fv.visit_formal_parameters(params);
        match body {
            LamBody::Block(b) => fv.visit_function_body(b),
            LamBody::Expr(e) => fv.visit_expression(e),
        }
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for s in fv.referenced {
            if fv.declared.contains(&s) || self.a.is_global.contains(&s) {
                continue;
            }
            if !self.a.var_ty.contains_key(&s) {
                continue; // a function or class name, reachable directly
            }
            if seen.insert(s) {
                out.push(s);
            }
        }
        out
    }

    fn first_return_ty(&mut self, stmts: &'a [Statement<'a>]) -> Option<Ty> {
        for s in stmts {
            match s {
                Statement::ReturnStatement(r) => {
                    return Some(match &r.argument {
                        Some(e) => self.tc_expr(e, None),
                        None => Ty::Void,
                    })
                }
                Statement::BlockStatement(b) => {
                    if let Some(t) = self.first_return_ty(&b.body) {
                        return Some(t);
                    }
                }
                Statement::IfStatement(i) => {
                    if let Some(t) = self.first_return_ty(std::slice::from_ref(&i.consequent)) {
                        return Some(t);
                    }
                    if let Some(a) = &i.alternate {
                        if let Some(t) = self.first_return_ty(std::slice::from_ref(a)) {
                            return Some(t);
                        }
                    }
                }
                Statement::ForStatement(f) => {
                    if let Some(t) = self.first_return_ty(std::slice::from_ref(&f.body)) {
                        return Some(t);
                    }
                }
                Statement::ForOfStatement(f) => {
                    if let Some(t) = self.first_return_ty(std::slice::from_ref(&f.body)) {
                        return Some(t);
                    }
                }
                Statement::ForInStatement(f) => {
                    if let Some(t) = self.first_return_ty(std::slice::from_ref(&f.body)) {
                        return Some(t);
                    }
                }
                Statement::WhileStatement(w) => {
                    if let Some(t) = self.first_return_ty(std::slice::from_ref(&w.body)) {
                        return Some(t);
                    }
                }
                Statement::TryStatement(t) => {
                    if let Some(x) = self.first_return_ty(&t.block.body) {
                        return Some(x);
                    }
                }
                _ => {}
            }
        }
        None
    }

    pub fn tc_lambda(
        &mut self,
        node: NodeId,
        params: &'a FormalParameters<'a>,
        body: LamBody<'a>,
        ret_ann: Option<&'a TSTypeAnnotation<'a>>,
        is_async: bool,
        hint: Option<&Ty>,
    ) -> Ty {
        // Contextual typing: `xs.map(x => x * 2)` gets `x: number` from the
        // signature of `map`, so the annotation is optional in the common case.
        let hint_fn = match hint.map(|h| h.inner()) {
            Some(Ty::Fn(f)) => Some((**f).clone()),
            _ => None,
        };
        let mut ptys: Vec<Ty> = Vec::new();
        for (i, p) in params.items.iter().enumerate() {
            let t = match &p.type_annotation {
                Some(a) => self.resolve(&a.type_annotation),
                None => match hint_fn.as_ref().and_then(|f| f.params.get(i)) {
                    Some(t) => t.clone(),
                    None => {
                        self.err(p.span, "cannot infer this parameter's type; annotate it");
                        Ty::Num
                    }
                },
            };
            ptys.push(t);
        }
        // JavaScript callbacks routinely ignore trailing parameters. The
        // lifted function keeps the full arity so the indirect call site and
        // the callee always agree; the extra parameters are simply unnamed.
        if let Some(f) = &hint_fn {
            for extra in f.params.iter().skip(ptys.len()) {
                ptys.push(extra.clone());
            }
        }
        self.bind_params(params, &ptys);

        let declared_ret = match ret_ann {
            Some(a) => Some(self.resolve(&a.type_annotation)),
            // `Never` in a hint means the caller wants the return type
            // inferred, which is how `map` gets its element type. So does
            // `Awaitable`, and for the same reason: the position accepts the
            // value or a promise of it, so which one this body answers is the
            // body's to say. Taking the hint literally would give an
            // unannotated handler a type no expression can have.
            None => hint_fn
                .as_ref()
                .map(|f| f.ret.clone())
                .filter(|t| *t != Ty::Never && !matches!(t, Ty::Awaitable(_))),
        };
        let ret = match declared_ret {
            Some(t) => t,
            None => match &body {
                LamBody::Expr(e) => self.tc_expr(e, None),
                LamBody::Block(b) => self.first_return_ty(&b.statements).unwrap_or(Ty::Void),
            },
        };
        // An `async` function's declared return type is what it resolves to.
        let outer_ret = if is_async {
            match &ret {
                Ty::Promise(_) => ret.clone(),
                other => Ty::Promise(Box::new(other.clone())),
            }
        } else {
            ret.clone()
        };
        let inner_ret = match (&ret, is_async) {
            (Ty::Promise(t), true) => (**t).clone(),
            _ => ret.clone(),
        };
        // The same check a named function gets. Without it a lambda whose
        // return type came from the hint rather than from its own body -- which
        // is every callback -- could fall off the end, and the builder emits an
        // `unreachable` there. `p.catch(() => {})` on a `Promise<number>` is
        // the shape that reaches it: the hint says the handler answers with a
        // number, the body answers with nothing, and the reaction reads a
        // double that was never written.
        if inner_ret != Ty::Void && inner_ret != Ty::Never {
            if let LamBody::Block(b) = &body {
                if !always_returns(&b.statements) {
                    self.err(
                        b.span,
                        format!("not all code paths return a value; this function has to answer with a `{inner_ret}`"),
                    );
                }
            }
        }

        let n = self.lambda_n;
        self.lambda_n += 1;
        let np = ptys.len();
        self.a.lambdas.insert(
            node,
            Lambda {
                ll_name: format!("@lambda.{n}"),
                params: ptys.clone(),
                param_repr: vec![Repr::F64; np],
                ret: inner_ret.clone(),
                ret_repr: Repr::F64,
                nat_ret: Repr::Int,
                captures: Vec::new(),
                is_async,
            },
        );

        let prev = self.cur_fn.replace(FnKey::Lambda(node));
        let prev_async = std::mem::replace(&mut self.in_async, is_async);
        match &body {
            LamBody::Block(b) => self.tc_seq(&b.statements),
            LamBody::Expr(e) => {
                let got = self.tc_expr(e, Some(&inner_ret));
                if inner_ret != Ty::Void {
                    self.check(e.span(), &got, &inner_ret);
                }
            }
        }
        self.cur_fn = prev;
        self.in_async = prev_async;

        let caps = self.free_vars(params, &body);
        // A captured variable that is also assigned must be shared, not copied,
        // so it moves into a heap cell that both frames point at.
        for c in &caps {
            if self.a.var_mut.get(c) == Some(&true) {
                self.a.boxed.insert(*c);
            }
        }
        if let Some(l) = self.a.lambdas.get_mut(&node) {
            l.captures = caps;
        }
        Ty::Fn(Box::new(crate::ty::FnTy { params: ptys, ret: outer_ret }))
    }
}

/// The union of two string literal types, or `None` if either is something
/// else. Two arms of a conditional, or two branches returning different
/// literals, produce the set of what they can be rather than one of them.
fn join_str_lits(a: &Ty, b: &Ty) -> Option<Ty> {
    let mut vs: Vec<String> = Vec::new();
    for t in [a, b] {
        match t {
            Ty::StrLit(v) => vs.push(v.clone()),
            Ty::StrSet(xs) => vs.extend(xs.iter().cloned()),
            _ => return None,
        }
    }
    vs.sort();
    vs.dedup();
    Some(if vs.len() == 1 { Ty::StrLit(vs.remove(0)) } else { Ty::StrSet(vs) })
}

/// What `yield* subject` hands over, one at a time.
fn delegated_elem(t: &Ty) -> Option<Ty> {
    match t.inner() {
        Ty::Gen(e) | Ty::AsyncGen(e) | Ty::Array(e) | Ty::Iter(e) | Ty::Set(e) => {
            Some((**e).clone())
        }
        Ty::Str => Some(Ty::Str),
        _ => None,
    }
}

/// Replace every string literal type with `string`, everywhere the analysis
/// records one. See the call site for why this exists.
fn erase_ty(t: &mut Ty) {
    match t {
        Ty::StrLit(_) | Ty::StrSet(_) => *t = Ty::Str,
        Ty::Array(e)
        | Ty::Set(e)
        | Ty::Promise(e)
        | Ty::Iter(e)
        | Ty::Gen(e)
        | Ty::AsyncGen(e)
        | Ty::Group(e) => erase_ty(e),
        Ty::Opt(e, _) => erase_ty(e),
        Ty::Map(k, v) => {
            erase_ty(k);
            erase_ty(v);
        }
        Ty::Tuple(ts) => ts.iter_mut().for_each(erase_ty),
        Ty::Fn(f) => {
            f.params.iter_mut().for_each(erase_ty);
            erase_ty(&mut f.ret);
        }
        _ => {}
    }
}

fn erase_sig(s: &mut FnSig) {
    s.params.iter_mut().for_each(erase_ty);
    erase_ty(&mut s.ret);
    erase_ty(&mut s.yields);
}

fn erase_fields(fs: &mut [Field]) {
    for f in fs {
        erase_ty(&mut f.ty);
    }
}

fn erase_literal_types(a: &mut Analysis) {
    for t in a.ty.values_mut() {
        erase_ty(t);
    }
    for t in a.var_ty.values_mut() {
        erase_ty(t);
    }
    for s in a.fns.values_mut() {
        erase_sig(s);
    }
    for l in a.lambdas.values_mut() {
        l.params.iter_mut().for_each(erase_ty);
        erase_ty(&mut l.ret);
    }
    for sh in &mut a.shapes {
        erase_fields(&mut sh.fields);
    }
    for c in a.classes.values_mut() {
        erase_fields(&mut c.fields);
        erase_fields(&mut c.statics);
        for s in c.methods.values_mut().chain(c.getters.values_mut()).chain(c.setters.values_mut())
        {
            erase_sig(s);
        }
        if let Some(ps) = &mut c.ctor {
            ps.iter_mut().for_each(erase_ty);
        }
    }
    // Keyed on the type list, so the keys move rather than the values.
    a.tuple_shape = std::mem::take(&mut a.tuple_shape)
        .into_iter()
        .map(|(mut k, v)| {
            k.iter_mut().for_each(erase_ty);
            (k, v)
        })
        .collect();
}

/// The string a literal writes for a given property, when it writes one
/// directly. This is how an object literal says which member of a union it is.
/// The Streams Standard's remaining constructors, each with what it is waiting
/// on rather than a shrug.
///
/// Declaring the whole surface is what makes a gap countable, and the two
/// queuing strategies are the case that would otherwise be silently wrong: a
/// program writing `new CountQueuingStrategy({ highWaterMark: 4 })` and being
/// told the class is unknown learns nothing about `{ highWaterMark: 4 }` being
/// the thing to write instead.
fn stream_not_built(name: &str) -> Option<&'static str> {
    Some(match name {
        "ReadableStreamBYOBReader" | "ReadableByteStreamController"
        | "ReadableStreamBYOBRequest" => {
            "the BYOB reader is not built yet: `read(view)` answers a view over the caller's own buffer, which is the aliasing question `subarray` also waits on"
        }
        "CountQueuingStrategy" => {
            "`CountQueuingStrategy` is not built yet; write the strategy out as `{ highWaterMark: n }`, which is what a chunk counting as one already means here"
        }
        "ByteLengthQueuingStrategy" => {
            "`ByteLengthQueuingStrategy` is not built yet: a chunk counts as one here, and counting its bytes instead is the `size` a strategy would carry"
        }
        "CompressionStream" | "DecompressionStream" => {
            "the compression streams are not built yet; they need a deflate implementation this runtime does not have"
        }
        _ => return None,
    })
}

fn object_literal_str(o: &ObjectExpression<'_>, name: &str) -> Option<String> {
    for prop in &o.properties {
        let ObjectPropertyKind::ObjectProperty(pr) = prop else { continue };
        if pr.computed || prop_name(&pr.key).as_deref() != Some(name) {
            continue;
        }
        if let Expression::StringLiteral(sl) = &pr.value {
            return Some(sl.value.as_str().to_string());
        }
    }
    None
}

/// `x.tag === "lit"` decomposed into the object, the property and the literal.
fn union_tag_test<'a>(
    member: &'a Expression<'a>,
    lit: &Expression<'a>,
) -> Option<(&'a Expression<'a>, String, String)> {
    let Expression::StaticMemberExpression(m) = member else { return None };
    let Expression::StringLiteral(sl) = lit else { return None };
    Some((
        &m.object,
        m.property.name.as_str().to_string(),
        sl.value.as_str().to_string(),
    ))
}
