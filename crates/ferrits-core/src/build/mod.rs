//! AST to MIR.
//!
//! Everything type-directed was decided in `infer.rs`; this file only turns
//! the tree into a graph. The work it does that the old direct-to-LLVM walk
//! did not is make control flow explicit: a `break` becomes a jump to a block,
//! a `try` gives every call inside it an unwind successor, and a `finally`
//! becomes a block that each exit path routes through. Those are the points
//! reference counting has to place a release at, and they only exist once the
//! graph does.
//!
//! No `Dup` or `Drop` is emitted here. Every read is a `Copy`, which is the
//! conservative reading, and `rc.rs` turns the last read of a value into a
//! `Move` and inserts the counting operations.

#![allow(dead_code)]


use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use oxc_ast::ast::*;
use oxc_semantic::Semantic;
use oxc_span::{GetSpan, Span};
use oxc_syntax::node::NodeId;
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator};
use oxc_syntax::symbol::SymbolId;

use crate::infer::{Analysis, Error, FnSig, GenericSyntax, LamBody};
use crate::loader::{Dep, FileId, Graph};
use crate::mir::*;
use crate::ty::type_of_name;
use crate::ty::{Repr, Ty};

type R<T> = Result<T, Error>;

#[track_caller]
fn err<T>(file: FileId, span: Span, msg: impl Into<String>) -> R<T> {
    Err(Error::new(file, span, msg))
}

/// How deep the builder stood when a statement began, which is what it goes
/// back to when the statement is refused part way through.
#[derive(Clone, Copy)]
struct Mark {
    file: FileId,
    scope: u32,
    loops: usize,
    unwind: usize,
    unwind_entry: usize,
    cleanups: usize,
}

/// Builder state parked while a lifted body is built.
struct SavedState<'a> {
    body: Body,
    /// The argument-count parameter of the body being built, reserved with the
    /// declared parameters so it stays among the first locals.
    argc: Option<LocalId>,
    cur: BlockId,
    vars: HashMap<SymbolId, LocalId>,
    loops: Vec<LoopTargets>,
    labels: HashMap<String, LoopTargets>,
    unwind: Vec<BlockId>,
    cleanups: Vec<Cleanup<'a>>,
    this_local: Option<LocalId>,
    detached: bool,
    arguments_local: Option<LocalId>,
    lazy_arguments: Option<lambda::LazyArguments>,
    reachable: HashSet<BlockId>,
    dead: bool,
    guarded: bool,
}

/// Work that has to run on every way out of a `try`, innermost last.
///
/// Leaving by falling off the end is the easy case. A return, a break or a
/// continue also leaves, and each has to run any finally on the way out or it
/// silently does not happen.
pub(in crate::build) use stmt::is_using;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::build) enum FnMatch {
    /// Any boxed function (single-function target).
    Any,
    /// Compatible non-rest functions matching the target's exact positional arity.
    SameArity,
    /// All compatible functions for this target signature.
    Adapt,
}

#[derive(Clone)]
enum Cleanup<'x> {
    Finally { block: &'x BlockStatement<'x>, unwind_depth: usize },
    Iterator { value: Operand, close: &'static str },
    /// An iterator a program wrote by hand, whose `return()` a loop that
    /// leaves before it is done calls where the class has one.
    Return { value: Operand, class: String },
    /// An async generator a `for await` leaves before it is done: its
    /// `return()`, awaited, which runs the generator's own `finally`.
    Generator { value: Operand },
    /// A `using` binding, disposed at every way out of the scope that declared
    /// it. The stack is walked innermost first, which is the reverse
    /// declaration order the specification asks for.
    Dispose { local: LocalId, ty: Ty, unwind_depth: usize },
}

/// One step of the walk `each_key_order` makes over a layout's value.
pub(in crate::build) enum Entry<'k> {
    /// Properties the layout declares, by name, and whether this visit is
    /// the object from its start rather than one step of a loop.
    Declared(&'k [String], bool),
    /// A property the value has and its type does not declare, read out of
    /// a document: its name, and its value as the `unknown` it is.
    Other { key: Operand, value: Operand },
}

/// The functions one body declares that name one another, and the one
/// environment they are closures over: `Analysis::family_refs`.
///
/// The environment starts with `mir::FAMILY_HEAD` words of its own, then a
/// slot a member, the mark that ends those, and then what the members
/// captured between them, each at one index whichever member reads it.
pub(in crate::build) struct Family {
    env_shape: u32,
    members: Vec<FamilyMember>,
    captures: Vec<SymbolId>,
}

pub(in crate::build) struct FamilyMember {
    sym: SymbolId,
    func: String,
    kind: crate::ty::FunctionKind,
}

impl Family {
    /// The slot a member's closure is kept in while one is live.
    fn member_slot(&self, sym: SymbolId) -> Option<u32> {
        let at = self.members.iter().position(|m| m.sym == sym)?;
        Some(crate::mir::FAMILY_HEAD + at as u32)
    }

    /// Where what the members captured starts: past the head, the members'
    /// slots and the mark after them.
    fn captures_at(&self) -> u32 {
        crate::mir::FAMILY_HEAD + self.members.len() as u32 + 1
    }

    fn capture_slot(&self, sym: SymbolId) -> Option<u32> {
        let at = self.captures.iter().position(|c| *c == sym)?;
        Some(self.captures_at() + at as u32)
    }
}

/// The runtime helpers one stepping loop is written against.
///
/// `for await` is one lowering over two surfaces: an async generator and a
/// `ReadableStream` both answer a promise per step and a question about
/// whether that promise ended the sequence, which is the whole of what the
/// loop needs. What a stream adds is the lock the specification requires and
/// the cancel a `break` owes it, and a generator has neither.
#[derive(Clone, Copy)]
pub(in crate::build) struct StepPair {
    next: &'static str,
    done: &'static str,
    lock: Option<&'static str>,
    unlock: Option<&'static str>,
    cancel: Option<&'static str>,
    /// Told on every way out of the loop, a throw and a `return` included,
    /// where the source has something to give back that a `break` would
    /// otherwise strand: a generator behind a `Readable` is owed its
    /// `return()`.
    abandon: Option<&'static str>,
}

impl StepPair {
    const AGEN: StepPair = StepPair {
        next: "ts_agen_step",
        done: "ts_agen_step_done",
        lock: None,
        unlock: None,
        cancel: None,
        abandon: None,
    };
    const STREAM: StepPair = StepPair {
        next: "ts_stream_read",
        done: "ts_stream_read_done",
        lock: Some("ts_stream_lock"),
        unlock: Some("ts_stream_unlock"),
        cancel: Some("ts_stream_cancel"),
        abandon: None,
    };
    /// A readline interface, which is the same pair again: a promise per line
    /// and a question about whether the input ended. There is no lock, one
    /// interface being the only consumer of its descriptor.
    const READLINE: StepPair = StepPair {
        next: "ts_readline_step",
        done: "ts_readline_step_done",
        lock: None,
        unlock: None,
        cancel: None,
        abandon: None,
    };
    /// A directory, which is the same pair again: a promise per entry and a
    /// question about whether the directory ended. There is no lock, one
    /// handle being the only reader of its own descriptor.
    const DIR: StepPair = StepPair {
        next: "ts_dir_step",
        done: "ts_dir_step_done",
        lock: None,
        unlock: None,
        cancel: None,
        abandon: None,
    };
    /// A reader steps its stream through its own lock, so it takes none of its
    /// own: `read()` is one step rather than a loop, and the lock it needs is
    /// the one `getReader` already took.
    const READER: StepPair = StepPair {
        next: "ts_reader_read",
        done: "ts_reader_read_done",
        lock: None,
        unlock: None,
        cancel: None,
        abandon: None,
    };
}

/// Where `break` and `continue` go for one enclosing loop or switch.
#[derive(Clone)]
struct LoopTargets {
    brk: BlockId,
    cont: Option<BlockId>,
    /// How deep the `finally` stack was on entry, so an exit knows how many to
    /// run on the way out.
    finally_depth: usize,
}

/// What a `%` placeholder asks for, and the literal text between them.
#[derive(Clone, Debug)]
enum FmtKind {
    /// `%s`: a string, or the value inspected shallowly if it is not one.
    Str,
    /// `%d`: the value as a number.
    Num,
    /// `%i`: the value truncated to an integer.
    Int,
    /// `%f`: the value as a float.
    Float,
    /// `%j`: the value as JSON.
    Json,
    /// `%O`: the value inspected.
    Inspect,
    /// `%o`: the value inspected with `showHidden` and `depth: 4`.
    InspectHidden,
    /// `%c`: a CSS rule, which has no terminal to apply to and so writes
    /// nothing while still consuming its argument. That is node's behaviour
    /// and not a shortcut.
    Css,
}

#[derive(Clone, Debug)]
enum FmtPiece {
    Text(String),
    Slot(FmtKind),
}

/// What the body carrying one worker's module top level is called.
///
/// By the file rather than by the `new Worker` that names it: two of them
/// naming the same file start the same entry point, which is one function and
/// not two.
pub fn worker_body_name(entry: crate::loader::FileId) -> String {
    format!("worker.{entry}")
}

/// The second body a worker gets: what its module bodies bound, let go.
///
/// Separate from the first because of *when* it runs. A worker's top level
/// registers listeners and returns; the loop it leaves behind is what does the
/// work, and a binding cleared at the end of the body would be freed under the
/// first callback that read it. So `runtime/worker.c` calls this one after the
/// loop has drained, which is the moment the thread is over and nothing on it
/// can read a global again.
pub fn worker_end_name(entry: crate::loader::FileId) -> String {
    format!("worker.{entry}.end")
}

/// A function value's name, length and kind as JavaScript has them.
#[derive(Clone, Debug)]
pub struct FnMeta {
    pub name: u32,
    pub length: u32,
    pub kind: FnKind,
    /// The class a class extends, for `[class B extends A]`.
    pub base: Option<u32>,
}

/// What node's printer calls a function: `[Function: f]`, `[AsyncFunction:
/// f]`, `[GeneratorFunction: f]`, `[AsyncGeneratorFunction: f]`, `[class C]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FnKind {
    Plain = 0,
    Async = 1,
    Generator = 2,
    AsyncGenerator = 3,
    Class = 4,
    /// What a `bind` makes, whose name and length are its target's, read at
    /// run time; its `length` here is how many arguments the `bind` supplied.
    Bound = 5,
}

/// Where an instance method was declared, which is what building a body for
/// it again needs.
#[derive(Clone)]
pub(in crate::build) struct MethodDecl<'a> {
    file: FileId,
    scope: u32,
    class: String,
    member: String,
    def: &'a MethodDefinition<'a>,
}

/// Demand-driven MIR helpers whose bodies switch over `described` types and
/// are therefore deferred until `settle_live_witnesses` proves the helper is
/// reachable from `main` / workers (and knows the live `desc_ids` subset).
#[derive(Clone)]
pub(in crate::build) enum DeferredHelper {
    FnUnbox { name: String, of: Ty, target: crate::ty::FnTy, wr: Repr },
    FnToErased { name: String },
    ViewUnbox { name: String, of: Ty, shape: u32, wr: Repr },
    TaggedConvert { name: String, pair: (Ty, Repr, Ty, Repr, bool, bool) },
    UnknownFnCall { name: String, n_pos: usize },
    DescClassCall { name: String, prop: String },
    AnyMethodCaller { name: String },
    AnyKeyCaller { name: String, prop: String, n_pos: usize },
    AnyMethodPosCaller { name: String, n_pos: usize },
    DescHasField { name: String, prop: String, of: Ty },
    UnknownAsSum { name: String, sum: u32 },
    LayoutReader { name: String, shape: u32, document: bool },
    UnionReader { name: String, union_id: u32 },
    BoxedRecord { name: String, include_instances: bool },
    BoxedFieldsView { name: String },
    ViewOpsGetStr { name: String },
    ViewOpsHasOwnStr { name: String },
    ViewOpsHasInStr { name: String },
    ViewOpsGetSym { name: String },
    ViewOpsHasSym { name: String },
    ViewOpsMaterialize { name: String },
    BoxedInstanceProps { name: String },
    SpreadUnknown { name: String, target: Ty },
    ShapeSpreadById { name: String },
    TaggedStringer { name: String, ty: Ty },
    AddendKind { name: String },
    UnknownSetter { name: String },
    UnknownIdxSetter { name: String },
    UnknownIdxNumSetter { name: String },
    UnknownDeleter { name: String },
    PropertyAdapter { name: String, prototype: Ty, presence: Option<bool> },
    DescMemberGetter { name: String, prop: String, mode: u8, any_rest: bool },
    DescRestGetter { name: String, mode: u8 },
    DescribedReader { name: String, presence: bool },
    ProtoOfUnknown { name: String },
    ObjToString { name: String },
    InspectDescribed { name: String },
    JsonDescribedWriter { name: String, compact: bool },
    JsonLayoutWriter { name: String, shape: u32, compact: bool },
    DynamicProtoSetter { name: String },
    AssignDescribed { name: String },
    OwnSymbols { name: String },
    TaggedNumberer { name: String, ty: Ty },
    BoxedIterator { name: String, elem: Ty },
    DynamicCall { name: String, signature: crate::ty::FnTy },
    BoxedMemberStore { name: String, member: String },
    CtorOfUnknown { name: String },
    UnwrapIfaces { name: String },
    MapProtoGetter { name: String },
    ArrayViewGet { name: String, from: Ty, to: Ty },
    ArrayViewSet { name: String, from: Ty, to: Ty },
    DetachableThunk { name: String, cls: String, member: String, sig: Box<crate::infer::FnSig>, env_shape: u32 },
}

impl DeferredHelper {
    pub(in crate::build) fn is_targeted(&self) -> bool {
        matches!(
            self,
            DeferredHelper::ViewUnbox { .. }
                | DeferredHelper::FnUnbox { .. }
                | DeferredHelper::DescMemberGetter { .. }
                | DeferredHelper::DescHasField { .. }
                | DeferredHelper::DescClassCall { .. }
                | DeferredHelper::UnknownAsSum { .. }
                | DeferredHelper::LayoutReader { .. }
                | DeferredHelper::TaggedConvert { .. }
                | DeferredHelper::PropertyAdapter { .. }
                | DeferredHelper::DetachableThunk { .. }
        )
    }

    pub(in crate::build) fn name(&self) -> &str {
        match self {
            DeferredHelper::FnUnbox { name, .. }
            | DeferredHelper::FnToErased { name, .. }
            | DeferredHelper::ViewUnbox { name, .. }
            | DeferredHelper::TaggedConvert { name, .. }
            | DeferredHelper::UnknownFnCall { name, .. }
            | DeferredHelper::DescClassCall { name, .. }
            | DeferredHelper::AnyMethodCaller { name, .. }
            | DeferredHelper::AnyKeyCaller { name, .. }
            | DeferredHelper::AnyMethodPosCaller { name, .. }
            | DeferredHelper::DescHasField { name, .. }
            | DeferredHelper::UnknownAsSum { name, .. }
            | DeferredHelper::LayoutReader { name, .. }
            | DeferredHelper::UnionReader { name, .. }
            | DeferredHelper::BoxedRecord { name, .. }
            | DeferredHelper::BoxedFieldsView { name }
            | DeferredHelper::ViewOpsGetStr { name }
            | DeferredHelper::ViewOpsHasOwnStr { name }
            | DeferredHelper::ViewOpsHasInStr { name }
            | DeferredHelper::ViewOpsGetSym { name }
            | DeferredHelper::ViewOpsHasSym { name }
            | DeferredHelper::ViewOpsMaterialize { name }
            | DeferredHelper::BoxedInstanceProps { name, .. }
            | DeferredHelper::SpreadUnknown { name, .. }
            | DeferredHelper::ShapeSpreadById { name, .. }
            | DeferredHelper::TaggedStringer { name, .. }
            | DeferredHelper::AddendKind { name, .. }
            | DeferredHelper::UnknownSetter { name, .. }
            | DeferredHelper::UnknownIdxSetter { name, .. }
            | DeferredHelper::UnknownIdxNumSetter { name, .. }
            | DeferredHelper::UnknownDeleter { name, .. }
            | DeferredHelper::PropertyAdapter { name, .. }
            | DeferredHelper::DescMemberGetter { name, .. }
            | DeferredHelper::DescRestGetter { name, .. }
            | DeferredHelper::DescribedReader { name, .. }
            | DeferredHelper::ProtoOfUnknown { name, .. }
            | DeferredHelper::ObjToString { name, .. }
            | DeferredHelper::InspectDescribed { name, .. }
            | DeferredHelper::JsonDescribedWriter { name, .. }
            | DeferredHelper::JsonLayoutWriter { name, .. }
            | DeferredHelper::DynamicProtoSetter { name, .. }
            | DeferredHelper::AssignDescribed { name, .. }
            | DeferredHelper::OwnSymbols { name, .. }
            | DeferredHelper::TaggedNumberer { name, .. }
            | DeferredHelper::BoxedIterator { name, .. }
            | DeferredHelper::DynamicCall { name, .. }
            | DeferredHelper::BoxedMemberStore { name, .. }
            | DeferredHelper::CtorOfUnknown { name, .. }
            | DeferredHelper::UnwrapIfaces { name, .. }
            | DeferredHelper::MapProtoGetter { name, .. }
            | DeferredHelper::ArrayViewGet { name, .. }
            | DeferredHelper::ArrayViewSet { name, .. }
            | DeferredHelper::DetachableThunk { name, .. } => name,
        }
    }
}

pub struct Builder<'a> {
    a: &'a Analysis,
    graph: &'a Graph<'a>,
    /// What the program asks of ICU's locale data, gathered as `Intl` is
    /// lowered. Every option is written at the call, so the set is known
    /// before the program runs and the data can be sliced to it.
    pub icu: crate::icu::Needs,
    /// The file whose statements are being lowered. Symbol resolution and the
    /// name-keyed scopes both read it.
    file: FileId,
    /// Which instantiation of a generic function is being built, or zero for
    /// everything that is not one.
    scope: u32,
    body: Body,
    /// The argument-count parameter of the body being built, reserved with the
    /// declared parameters so it stays among the first locals.
    argc: Option<LocalId>,
    /// Block currently being appended to.
    cur: BlockId,
    vars: HashMap<SymbolId, LocalId>,
    /// Arrays a store in the loop being lowered may index without checking
    /// whether it grows them, because the loop was split on a test that says
    /// they are already long enough. See `for_stmt`.
    no_grow: HashSet<SymbolId>,
    /// The accesses a slice guard proved in range, in the fast copy of a loop
    /// it split. Node ids rather than symbols, because what the guard proves is
    /// `a[i]` for the loop's own variable and not every read of `a`.
    no_check: HashSet<NodeId>,
    loops: Vec<LoopTargets>,
    labels: HashMap<String, LoopTargets>,
    pending_label: Option<String>,
    /// Source position for statements emitted right now.
    span: Span,
    /// Read a variable at the type it was declared with rather than the one
    /// flow analysis narrowed it to.
    ///
    /// Set only around a tag test, where the narrowing would re-tag the value
    /// into another sum's numbering and the tag would then be read straight
    /// back out of it. See `typeof_tag_test`.
    no_narrow: bool,
    /// No edge reaches the current point, so nothing more is written down.
    dead: bool,
    /// Blocks some terminator names. Anything else is unreachable, and a join
    /// both arms left by returning is exactly that.
    reachable: HashSet<BlockId>,
    /// The receiver of the method being built, which is its first local.
    this_local: Option<LocalId>,
    /// The class whose static body is about to be built, where the class
    /// keeps its statics on its constructor value: the body reaches what
    /// that evaluation captured through its receiver.
    static_home: Option<String>,
    /// The body being built is a method's `.detached` variant, which runs
    /// only where it was called with no receiver: every read or write
    /// through `this` throws node's `TypeError` where it is.
    detached: bool,
    /// The arguments of the call at this span that may be `undefined` where
    /// the parameter is optional, each with its test: `args_as` makes them
    /// and `table_args` puts the declared default in where one is absent.
    absent_args: Option<(Span, Vec<(usize, Operand)>)>,
    /// Whether the read out of a tagged value being converted has had its
    /// test made already: `checked_narrow` sets it around the read it
    /// guarded, so `convert` does not guard it twice.
    guarded: bool,
    /// Top-level bindings some function body reads, which live at module scope
    /// rather than in main's frame.
    globals: HashMap<SymbolId, (String, Ty, Repr)>,
    /// A module `const` whose initialiser is a literal, read as the literal
    /// wherever it is named rather than loaded: a read before the declaration
    /// is a temporal dead zone error, so every read that runs sees this value.
    /// Without it a worker program kept each such constant in a thread-local
    /// global, and a byte compared with one went through a double.
    literal_consts: HashMap<SymbolId, &'a Expression<'a>>,
    /// Captured-environment layouts, one per lambda, in assignment order.
    pub envs: Vec<Vec<crate::mir::EnvSlot>>,
    /// The environment layout each class's bound methods share, which is one
    /// slot holding the receiver. Shared so that two `c.m.bind(c)` in one
    /// program are two closures over one layout rather than two layouts.
    bound_envs: HashMap<String, u32>,
    /// Whether the assignment about to be built is a statement, so what it
    /// answers with is thrown away.
    ///
    /// JavaScript says `a[i] = v` answers `v`, and the place is where that
    /// answer is read from. As a statement nobody reads it, and reading it
    /// anyway is a load, a count and a release per store: on
    /// `benchmarks/dispatch/alloc.ts` that was a retain and a release of the
    /// element that had just been stored, with nothing between them.
    discard: bool,
    /// The calls written as statements, whose answer nobody reads. A member
    /// that builds its answer for nothing else asks here and skips it:
    /// `splice` as a statement takes elements out without an array of them.
    discarded_calls: HashSet<NodeId>,
    /// The bound-method thunks already written, so a second `bind` of one
    /// method names the first rather than defining it again.
    bound_thunks: std::collections::BTreeSet<String>,
    /// What each class member's symbol answers, by symbol, made on first use:
    /// `call_with` reads a call to one at the callee's own type and converts.
    method_abis: Option<std::sync::Arc<HashMap<String, crate::infer::FnSig>>>,
    /// Every instance method with a body, by its symbol, for a `.detached`
    /// variant built after the fact: what asks for one is a witness entry,
    /// which is lowered on demand long after the class bodies are built.
    method_decls: HashMap<String, MethodDecl<'a>>,
    /// The `.detached` variants asked for, by the method's symbol, and the
    /// ones already asked for so each is built once.
    detached_wanted: Vec<String>,
    detached_asked: std::collections::BTreeSet<String>,
    /// The adapters written for a function value stored in a slot of another
    /// shape, keyed by the pair they bridge, so two values crossing the same
    /// boundary share one.
    #[expect(clippy::type_complexity)]
    fn_adapters: HashMap<(crate::ty::FnTy, crate::ty::FnTy, usize, usize, Option<Ty>, Option<Ty>), (String, u32)>,
    /// The functions written for a module's member read off an interface the
    /// module stands behind, keyed by the member and the signature the
    /// interface gives it, so two reads of one are one function.
    api_methods: HashMap<(&'static str, &'static str, crate::ty::FnTy), String>,
    dynamic_calls: HashMap<crate::ty::FnTy, String>,
    /// The local holding `arguments` in the body being built, where its own
    /// source names it. There is no symbol to look one up by, `arguments`
    /// being a binding the language makes rather than the program.
    arguments_local: Option<LocalId>,
    /// Deferred `arguments` materialization when all formal parameters are
    /// immutable: `arguments.length` reads `argc` directly without allocating
    /// an array, and the array is only populated on the first read of
    /// `arguments` itself.
    lazy_arguments: Option<lambda::LazyArguments>,
    /// Coroutine frame layouts, one per async function.
    pub frames: Vec<Vec<FrameSlot>>,
    /// Which frame belongs to which async function.
    pub frame_of: HashMap<String, u32>,
    /// Bodies lifted out of expressions, emitted alongside the rest.
    pub extra: Vec<Body>,
    /// The function values whose bodies are already in `extra`. A statement
    /// built more than once, a `finally` on each way out or a loop run once
    /// per member of a union, reaches the same arrow each time, and its body
    /// is still one function.
    lifted: HashSet<String>,
    /// Every body `ferrits:parallel` will run on a pool thread, checked once
    /// every body in the program is built rather than where the call is
    /// lowered: what one touches has to be followed through the calls it
    /// makes, and `main` is built before the functions it calls are in hand.
    pub par_bodies: Vec<crate::build::lower::parallel::ParBody>,
    /// What `convert` could not build, reported once every body is.
    ///
    /// It answers a triple rather than an `R`, being called from several
    /// hundred places, so a case it cannot lower has nowhere to say so. What
    /// it used to do instead was hand the value through unchanged, which for a
    /// union means untagged: the cell reads back as tag zero, the tag reserved
    /// for the values that are not there, and the sum's drop has no arm for
    /// it. That is a leak rather than a message, which is the one shape this
    /// compiler is not allowed to produce.
    pub refusals: Vec<crate::infer::Error>,
    /// Report each refusal as it is written down rather than leaving the
    /// caller to. The command line wants this and a caller that counts them
    /// does not: a builder that kept going past a refusal and then met a bug
    /// of its own has still said what the program was refused for.
    pub announce: bool,
    /// Parameters that have to be moved into a cell once the entry block
    /// exists, because a closure captures and assigns them.
    param_cells: Vec<(LocalId, LocalId)>,
    /// A rest parameter the body may keep or write, which it takes as its own
    /// once the entry block exists (`ts_array_own_rest`).
    owned_rest: Option<LocalId>,
    /// Parameters that a closure captures, and so need a cell. Recorded while
    /// the parameters are declared and turned into locals once they all are.
    param_boxes: Vec<(LocalId, SymbolId, Ty, Repr)>,
    /// Destructured parameters, unpacked once the entry block exists.
    param_patterns: Vec<(&'a BindingPattern<'a>, Option<&'a Expression<'a>>, LocalId, Ty, Repr)>,
    /// Innermost-last stack of blocks a throw unwinds to. Empty means the
    /// throw leaves the function.
    unwind: Vec<BlockId>,
    /// The block that installed each of those handlers, which is where
    /// `longjmp` actually resumes.
    unwind_entry: Vec<BlockId>,
    /// Handler pops and finally blocks owed by the enclosing `try`s.
    cleanups: Vec<Cleanup<'a>>,
    /// The local a `using` declaration just bound, for `scoped` to open its
    /// scope over. Set where the declaration is built and taken there, so the
    /// two halves need no second walk to find each other.
    last_using: Option<(LocalId, Ty)>,
    /// How many elements of an array the emitted inspection walks before it
    /// stops and counts the rest.
    ///
    /// node's `maxArrayLength`, which is 100 for `console.log` and unbounded
    /// for the two sides of an assertion. A field rather than a parameter,
    /// because the walk reads it in one place and
    /// threading it through every recursion would say it at twelve.
    pub(in crate::build) ins_max_array: i64,
    /// Top-level functions used as values, each of which needs a closure
    /// thunk emitted for it.
    pub fn_thunks: std::collections::BTreeSet<String>,
    property_getters: HashMap<(Ty, Option<bool>), String>,
    class_static_hooks: HashMap<String, (String, String)>,
    /// The function that makes a name of the global object read as a record
    /// of each value type, `ts_global_record`'s.
    global_resolvers: HashMap<Ty, String>,
    /// The walk a `JSON.parse` reviver is called from, once there is one.
    json_reviver: Option<String>,
    /// The walk a 3-argument `JSON.parse` reviver (with `{ source?: string }`) uses.
    json_reviver_ctx: Option<String>,
    /// The function that builds each object layout, keyed by whether it reads
    /// an `unknown` or the document `JSON.parse` is given.
    layout_readers: HashMap<(u32, bool), String>,
    /// The function that reads an `unknown` at one discriminated union,
    /// named before its body is written so a union that holds itself calls it.
    union_readers: HashMap<u32, String>,
    /// The function that reads an object of one type into a layout, field by
    /// field, named before its body for the same reason.
    object_readers: HashMap<(Ty, u32), String>,
    /// The function that opens a tagged value of one type as a view: the test
    /// of every type that may be behind the tag, written once rather than at
    /// every read of a view out of an `unknown`.
    view_unboxers: HashMap<(Ty, u32), String>,
    /// The function that opens a tagged value as a function of one signature,
    /// emitted once per `(source_ty, target_sig)` pair instead of inlining a
    /// switch over every described function type at every call site.
    fn_unboxers: HashMap<(Ty, crate::ty::FnTy, Option<Ty>), String>,
    /// Whether each materialized `ts.unbox.fn.*` helper had `has_foreign == true`,
    /// so Step 6 knows whether non-matching functions in the delta can flip it.
    fn_unbox_has_foreign: HashMap<String, bool>,
    fn_to_erased_helper: Option<String>,
    /// Exact `Ty::Fn` sources routed into each `ts.fn.to_erased*` helper by
    /// `unbox_function_tests`, so `build_fn_to_erased_body` only emits adapter
    /// arms for functions that actually reach that helper.
    erased_fn_sources: HashMap<String, HashSet<Ty>>,
    /// `ts.fn.to_erased*` helpers that must fall back to all live erasable
    /// `Ty::Fn`s (e.g. if ever called without a `DescId` pre-switch).
    erased_fn_all: HashSet<String>,
    /// Deferred constructor `ts.unbox.fn.*` bodies settled once all call sites
    /// have registered their `fn_adapters` and `witnesses`.
    deferred_ctor_unboxers: Vec<(String, Ty, crate::ty::FnTy)>,
    /// Outlined closed-world class-method dispatcher for `any[k](...)` calls.
    any_method_caller: Option<String>,
    any_call_fallback: Option<String>,
    /// Outlined constant-key positional dispatchers `ts.any.call_key.<N>.<n_pos>.<js>`
    /// keyed by `(prop, n_pos, js_nullable)`.
    any_key_callers: HashMap<(String, usize, bool), String>,
    class_method_callers: HashMap<String, String>,
    /// Shared overflow-dict fallback helpers for described member reads,
    /// keyed by mode (`0` = already described, `1` = unknown -> undef, `2` = unknown -> runtime).
    desc_rest_getters: HashMap<u8, String>,
    /// Outlined per-property described member getters `ts.desc.get.<N>`,
    /// keyed by `(prop, mode)`.
    desc_member_getters: HashMap<(String, u8), String>,
    /// Shared `Function.prototype.bind` thunks for boxed `any` functions,
    /// keyed by `(has_this_param, has_prefix, partial_count)`.
    any_bind_thunks: HashMap<(bool, bool, usize), (String, u32)>,
    /// Outlined per-property class-method dispatchers `ts.desc.call.<N>`
    /// for multi-arm `described_call`.
    desc_class_callers: HashMap<String, String>,
    /// Pre-evaluated call arguments shared across multi-arm `described_call`
    /// so each argument expression is lowered and executed once.
    pre_eval_args: HashMap<NodeId, (Operand, Ty, Repr)>,
    shape_declared_setters: HashMap<u32, String>,
    class_declared_setters: HashMap<String, String>,
    /// Shared witness-table stub bodies (e.g. `vt.undef.<view>.get.<slot>` for
    /// missing optional properties), emitted once across all receivers.
    shared_vt_stubs: HashSet<String>,
    shared_vt_values: HashMap<Ty, String>,
    shared_vt_walks: HashMap<(Ty, u8), String>,
    shared_vt_methods: HashMap<(Ty, String, crate::ty::FnTy, usize), String>,
    shared_vt_getters: HashMap<(Ty, String, Ty, bool), String>,
    shared_vt_undef_getters: HashMap<Ty, String>,
    shared_vt_setters: HashMap<(Ty, String, Ty, u8), String>,
    shared_vt_prop_reads: HashMap<(Ty, String), String>,
    shared_vt_present: HashMap<(Ty, String), String>,
    shared_vt_delete: HashMap<(Ty, String), String>,
    shared_vt_index_writes: HashMap<Ty, String>,
    shared_vt_index_deletes: HashMap<Ty, String>,
    shared_vt_layouts: HashMap<(Ty, u32), String>,
    shared_vt_absent_entries: HashMap<(String, u8, Ty), String>,
    shared_vt_absent_props: HashMap<(String, u8, u32), String>,
    shared_vt_refusals: HashMap<crate::ty::FnTy, String>,
    shared_vt_prop_refusals: HashMap<(u8, u32), String>,
    /// Outlined `ts.unknown.add` and `ts.to_num.N` helpers so dynamic arithmetic
    /// never inlines a switch over every described type at each operator.
    unknown_adder: Option<String>,
    tagged_numberers: HashMap<Ty, String>,
    /// The function that reads an `unknown` as one array or record type.
    container_readers: HashMap<Ty, String>,
    /// The function that moves a value of one tagged type under another, by
    /// the pair.
    tagged_converters: HashMap<(Ty, Repr, Ty, Repr, bool, bool), String>,
    /// Depth guard on `Builder::convert` to turn any unexpected conversion cycle
    /// into a clear diagnostic naming the types instead of a stack overflow.
    convert_depth: u32,
    /// The async generator over each class that iterates by hand, by the
    /// class and what it hands over: `Builder::protocol_generator`.
    protocol_generators: HashMap<(String, Ty), String>,
    /// True while building a JS-unit tagged narrowing converter that must pass
    /// `null`/`undefined` through to non-optional pointer targets under
    /// `strictNullChecks: false` `.d.ts` declarations.
    js_nullable_narrow: Option<bool>,
    /// `ts.unknown.fields` and its layouts-only twin, by whether instances
    /// are among what they open, once something has asked for each.
    boxed_fields_readers: HashMap<bool, String>,
    /// `ts.unknown.fields_view`: zero-copy COW `TsMap` view wrapper over boxed
    /// shapes and non-native classes, falling back to `ts.unknown.fields`.
    boxed_fields_view_reader: Option<String>,
    /// Whether the 6 `ts.view_ops.*` MIR helpers backing `@ts.shape_view_ops`
    /// have been registered.
    shape_view_ops_built: bool,
    /// Per-layout own-field spread helpers `ts.unknown.spread_own.s<id>`,
    /// emitting a single layout's entries without `each_widened`.
    spread_own_layout_helpers: HashMap<u32, String>,
    /// Shared `ts.shape.spread_by_id` dispatcher switching once on `UnionIndex`
    /// over live described shapes and their widened layouts.
    shape_spread_by_id_helper: Option<String>,
    /// The function that copies a value of one layout into another, by the
    /// pair, which a spread followed by plain properties is made from.
    layout_copiers: HashMap<(u32, u32), String>,
    /// The function that reads a property by name off a described box, under
    /// `None`, and the one that asks whether it has one, under whether an
    /// inherited one counts.
    described_readers: HashMap<Option<bool>, String>,
    /// The tagged types whose string form is being written in place, and
    /// the function each has where it recurs into itself.
    stringing: HashSet<Ty>,
    tagged_stringers: HashMap<Ty, String>,
    /// `ts.unknown.instance_props`, once something has asked for it.
    instance_props_reader: Option<String>,
    /// Outlined `x.constructor` dispatchers per polymorphic base class and result type.
    ctor_of_helpers: HashMap<(String, Ty, Repr), String>,
    /// Outlined `x.constructor.name` dispatchers per polymorphic base class.
    ctor_name_helpers: HashMap<String, String>,
    /// The family the next lambda built is a member of: see `Family`.
    family: Option<std::rc::Rc<Family>>,
    /// The cells made for bindings a closure captured above their
    /// declaration, each until that declaration takes it:
    /// `Analysis::late_bound`.
    early_cells: HashMap<SymbolId, LocalId>,
    /// For a layout that keeps what its type does not declare, the function
    /// that stores a property under a name only the run knows, and the one
    /// that answers a value's record of them, made where it had none.
    layout_setters: HashMap<u32, String>,
    rest_openers: HashMap<u32, String>,
    class_setters: HashMap<String, String>,
    class_rest_openers: HashMap<String, String>,
    unknown_setter: Option<String>,
    unknown_idx_setter: Option<String>,
    unknown_idx_num_setter: Option<String>,
    described_inspector: Option<String>,
    inspect_fn_helper: Option<String>,
    unwrap_ifaces_helper: Option<String>,
    /// The function that prints an instance of each class, by whether the
    /// class is the value's own or one it may derive from and the walk's
    /// own state: emitted once and called from
    /// every place one is printed.
    class_inspectors: HashMap<(String, bool), String>,
    /// The same for a layout's value: a layout inside a layout printed in
    /// place repeated the inner one's whole walk at every place it is held,
    /// and a box that may hold any of them was every walk at every depth.
    layout_inspectors: HashMap<u32, String>,
    layout_own_inspectors: HashMap<u32, String>,
    /// And for every other value made of others, an array, a map, a sum: the
    /// printer is emitted once a type and called from each place.
    /// `value_inspecting` is the type the body being emitted prints, which
    /// that body's own walk prints in place.
    value_inspectors: HashMap<Ty, String>,
    value_inspecting: Option<Ty>,
    /// Where each printer's tests against the depth limit meet the walks they
    /// skip, closed as the printer returns. See `ins_closing`.
    ins_joins: Vec<BlockId>,
    /// The writer `ts_json_unknown` hands a described box to, emitted once.
    json_described: Option<String>,
    /// Why a conversion, which answers no error of its own, cannot be made;
    /// the expression or statement being built reports it.
    refused: Option<(Span, String)>,
    /// For each type a runtime format meets, the function that writes a value
    /// of it by the placeholder it met, so the placeholders' conversions are
    /// emitted once a type rather than once an argument.
    format_writers: HashMap<(Ty, Repr), String>,
    /// What JavaScript knows of each function value's code, by the symbol a
    /// closure's code pointer names: the name, the length and the kind, which
    /// the printer and `f.name` and `f.length` read. Emitted as a table only
    /// where something reads it.
    pub fn_meta: std::collections::BTreeMap<String, FnMeta>,
    pub fn_meta_used: bool,
    boxed_iterators: HashMap<Ty, String>,
    /// The callback a typed cursor over a table builds its element with, one
    /// per table type and view.
    view_callbacks: HashMap<(Ty, crate::api::map::Walk), String>,
    collection_queries: HashMap<Ty, String>,
    prototype_setter: Option<String>,
    map_proto_getter_name: Option<String>,
    assign_described: Option<String>,
    own_symbols_helper: Option<String>,
    shape_own_has: HashMap<u32, String>,
    boxed_member_stores: HashMap<String, String>,
    ctor_of_unknown_helper: Option<String>,
    constructor_thunks: std::collections::BTreeSet<String>,
    class_envs: HashMap<String, u32>,
    /// The witness tables the program needs, by the symbol each is emitted
    /// under. Entries are ordinary MIR adapter bodies; the emitter only
    /// writes their symbols and the receiver release into the table.
    pub witnesses: std::collections::BTreeMap<String, crate::mir::WitnessTable>,
    /// Views whose receiver escapes through an unknown value.
    erased_views: std::collections::BTreeSet<u32>,
    view_entries: std::collections::BTreeMap<u32, std::collections::BTreeSet<u32>>,
    view_tables: std::collections::BTreeMap<u32, std::collections::BTreeSet<String>>,
    view_properties: std::collections::BTreeMap<u32, Vec<(String, witness::PropertyAccess)>>,
    /// Per view, the tables `ts.view.<shape>` switches over: `ensure_views`.
    pub views: std::collections::BTreeMap<u32, Vec<crate::mir::ViewArm>>,
    /// When true, witness slot bodies and `ensure_views` arms are deferred until
    /// `build_all` runs its demand-driven reachability fixpoint, avoiding
    /// generating hundreds of thousands of dead witness adapters in RAM.
    defer_witnesses: bool,
    /// Cached `Analysis::described_ids()` in exact id order, and reverse map
    /// from `Ty` to `desc_id` (`i as i64`).
    cached_described_ids: Vec<Ty>,
    cached_described_index: HashMap<Ty, i64>,
    /// O(1) membership set for `Analysis::described` and whether it holds any shape/class.
    described_set: HashSet<Ty>,
    described_has_obj: bool,
    /// Builder-only described types appended monotonically after `cached_described_ids`.
    ///
    /// `fresh_descs[k]` has runtime `desc_id` equal to `cached_described_ids.len() + k`
    /// and is threaded through `driver.rs` into `emit.rs` so `RValue::DescId` switches
    /// index directly into both prefixes.
    pub fresh_descs: Vec<Ty>,
    pub(in crate::build) fresh_desc_index: HashMap<Ty, i64>,
    /// Helpers queued while `defer_witnesses` is true and materialized in
    /// `settle_live_witnesses` only when their symbol is reachable.
    deferred_helpers: Vec<DeferredHelper>,
    /// When set during `settle_live_witnesses`, `desc_switch` and related
    /// described-type dispatchers emit arms only for `desc_id`s in this set.
    live_descs_filter: Option<HashSet<i64>>,
    /// Pre-filtered, id-sorted `(desc_id, Ty)` cache for the current settle
    /// round, avoiding full scans over `cached_described_ids` + `desc_allowed`.
    live_desc_entries: Option<Vec<(i64, Ty)>>,
    live_shapes_filter: Option<HashSet<u32>>,
    live_classes_filter: Option<HashSet<String>>,
    /// All live classes and their ancestor classes for the current settle round,
    /// allowing O(1) checks of whether a `Ty::Class(base)` has any live subclass.
    live_desc_class_ancestors: HashSet<String>,
    /// Cached name for the outlined `addend_kind` helper.
    addend_kind_helper: Option<String>,
    /// Cached name for the outlined `Object.prototype.toString` helper.
    obj_to_string_helper: Option<String>,
    /// Cached name for `ts.proto_of.unknown`.
    proto_of_unknown_helper: Option<String>,
    /// Outlined `"k" in x` described-box helpers `ts.desc.has_field.<N>`,
    /// keyed by `(prop, of)`.
    desc_has_field_helpers: HashMap<(String, Ty), String>,
    /// Views requested via `ensure_views` while `defer_witnesses` is enabled.
    wanted_views: std::collections::BTreeSet<u32>,
    /// Each view read as another, with the table that reads through the
    /// first view, which is the answer for an object that is not a layout.
    recast_pairs: std::collections::BTreeMap<(u32, u32), String>,
    /// Directed view-to-view value flow edges `(from, to)` created by
    /// `RValue::Recast`, elided `fn_adapter`s, and `ViewOf`.
    pub view_flows: std::collections::BTreeSet<(u32, u32)>,
    /// Subset of `view_flows` with no explicit `RValue::Recast` instruction in
    /// MIR (e.g. elided `fn_adapter`s and `ViewOf`s), kept active whenever view
    /// `from` has any live witness table.
    always_active_flows: std::collections::BTreeSet<(u32, u32)>,
    /// Witness table symbols created solely by transitive `view_flows`
    /// propagation when `!recast_receiver_fits`; missing or incompatible slots
    /// emit runtime refusal stubs instead of compile refusals.
    forgiving_witnesses: HashSet<String>,
    /// What `ts.recast.<from>.<to>` chooses between, settled once every body
    /// is built: each of `from`'s tables over a layout, beside that layout's
    /// table for `to`, and the table for anything else.
    pub recasts: crate::mir::Recasts,
    /// Whether anything indexed a string, so the emitter writes the inline
    /// form of it.
    pub str_index_used: bool,
    /// Interned string literals, shared across every body in the module.
    pub strings: Vec<String>,
    string_index: HashMap<String, u32>,
    /// Runtime helpers this module calls, so only those are declared.
    pub used_rt: std::collections::BTreeSet<&'static str>,
    /// Live coercing array-view helpers `(read_fn, write_fn)`, keyed by `(from, to)`.
    array_views: HashMap<(Ty, Ty), (String, String)>,
    /// Target element types that received a live `TS_ARRAY_VIEW`, so
    /// `mir::ask_adapted_arrays` routes operations on `Array<to>` through `ts_array_view_*`.
    pub adapted_array_targets: HashSet<Ty>,
    taken_globals: HashSet<String>,
    /// Globals a static field lives in, named by the class that declared it,
    /// with how each is held and what it holds.
    static_globals: std::collections::BTreeMap<String, (&'static str, Ty)>,
    /// The module globals of the files a worker evaluates, and how each one
    /// is held.
    ///
    /// Shared-nothing means each worker thread has its own copy of the
    /// bindings its module bodies write, so these are emitted `thread_local`
    /// and a second worker on the same file gets a second `count`. A file
    /// start-up evaluates as well is in here too, the main thread's copy
    /// being one more: `Graph::per_thread` is the set.
    ///
    /// The type and the representation are what a worker body clears them with
    /// as it ends. A module global is never released in `main`, the process
    /// being over; a worker's thread ends while the process runs, so one it
    /// left holding a value would be a leak that grows with the number of
    /// workers started. A `BTreeMap` because the order that clearing is
    /// emitted in has to be the same on every build.
    worker_globals: std::collections::BTreeMap<String, (Ty, Repr)>,
    /// Per-file top-level initialiser bodies built once and shared across
    /// `main` and every `worker.N` that imports the file (`None` if empty).
    file_inits: HashMap<FileId, Option<String>>,
    /// The `JSON.stringify` being lowered writes the compact form, so a
    /// property's separator is decided here rather than by the writer. Set
    /// only where the spacing argument is one the checker settled.
    json_compact: bool,
    /// The name the value `json_write` is writing is held under.
    json_key: crate::build::lower::json::JsonKey,
    /// Whether the writer being emitted keeps the path of what it has open.
    json_tracking: bool,
    /// Whether the body being built is a replacer's, and the expression being
    /// lowered its answer: `Analysis::json_replacers` has why that matters.
    json_answering: bool,
    json_replacer_body: bool,
    /// The recursive type whose own writer is being emitted, until its body
    /// has been reached.
    json_defining: Option<Ty>,
    json_writers: HashMap<(Ty, bool), String>,
    json_own_layout_writers: HashMap<(u32, bool), String>,
    json_layout_writers: HashMap<(u32, bool), String>,
    json_class_writers: HashMap<(String, bool), String>,
    json_value_writers: HashMap<(Ty, bool), String>,
    /// The function that makes each recursive type plain for a replacer, and
    /// whether each of the two replacer walks has been emitted.
    json_plainers: HashMap<Ty, String>,
    json_walks: [bool; 2],
}

mod assert;
mod assign;
mod body;
mod call;
mod expr;
mod fuse;
mod lambda;
mod lit;
mod member;
mod new;
mod open;
mod options;
mod plumb;
mod statics;
mod stmt;
mod witness;
pub mod lower;

use crate::api::numeric_constant;

/// A source name, made safe for an LLVM symbol.
fn sanitise(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect()
}

/// Whether any field carries an initialiser, which means a constructor has to
/// exist even where the class declared none.
/// Names the construct in a diagnostic, so "not supported yet" says what.
fn expr_kind(e: &Expression<'_>) -> &'static str {
    match e {
        Expression::ArrowFunctionExpression(_) => "an arrow function",
        Expression::FunctionExpression(_) => "a function expression",
        Expression::AwaitExpression(_) => "await",
        Expression::NewExpression(_) => "new",
        Expression::ObjectExpression(_) => "an object literal",
        Expression::ThisExpression(_) => "this",
        Expression::ChainExpression(_) => "optional chaining",
        Expression::Super(_) => "super",
        Expression::TaggedTemplateExpression(_) => "a tagged template",
        Expression::PrivateInExpression(_) => "a private brand check",
        Expression::SequenceExpression(_) => "a comma expression",
        Expression::RegExpLiteral(_) => "a regular expression",
        Expression::BigIntLiteral(_) => "a bigint literal",
        _ => "this expression",
    }
}

fn stmt_kind(s: &Statement<'_>) -> &'static str {
    match s {
        Statement::ForOfStatement(_) => "for-of",
        Statement::ForInStatement(_) => "for-in",
        Statement::SwitchStatement(_) => "switch",
        Statement::TryStatement(_) => "try",
        Statement::ClassDeclaration(_) => "a class declaration",
        Statement::ImportDeclaration(_) => "an import",
        _ => "this statement",
    }
}

/// The all-zero value of a type, used to fill in a parameter the caller left
/// off so the callee can supply its default.
fn zero_of(t: &Ty, r: Repr) -> Operand {
    Operand::Const(match t {
        Ty::Num | Ty::NumSet(_) if r == Repr::Int => Const::Int(0),
        Ty::Num | Ty::NumSet(_) => Const::F64(0),
        Ty::Bool | Ty::BoolLit(_) => Const::Bool(false),
        // An optional number's absence is one of its spare NaNs rather than a
        // null pointer, because the value is a double and not a reference.
        Ty::Opt(inner, n) if inner.is_num() => {
            Const::F64(crate::ty::opt_num_absent(*n))
        }
        _ => Const::Undef,
    })
}

/// Whether a value of this type is an optional number, which is a double whose
/// absence is a NaN rather than a reference that may be null.
fn is_opt_num(t: &Ty) -> bool {
    matches!(t, Ty::Opt(inner, _) if inner.is_num())
}

// oxc exposes node ids through the AST nodes rather than the enum, so these
// pull the id out of whichever variant is in hand.
fn node_id_of(e: &Expression<'_>) -> NodeId {
    e.node_id()
}
fn node_id_of_binary(b: &BinaryExpression<'_>) -> NodeId {
    b.node_id()
}
fn node_id_of_unary(u: &UnaryExpression<'_>) -> NodeId {
    u.node_id()
}
fn node_id_of_logical(l: &LogicalExpression<'_>) -> NodeId {
    l.node_id()
}
fn node_id_of_cond(c: &ConditionalExpression<'_>) -> NodeId {
    c.node_id()
}


/// One link of a fused adapter chain.
enum Adapter<'a> {
    Map { cb: &'a Expression<'a>, out: Ty },
    Filter { cb: &'a Expression<'a> },
    /// `take` and `drop`, which only an iterator has: a count rather than a
    /// callback, and the first of the two is what makes a fused chain stop
    /// the callbacks in front of it.
    Take { n: &'a Expression<'a> },
    Drop { n: &'a Expression<'a> },
}

impl<'a> Adapter<'a> {
    /// The callback, for the links that have one. `take` and `drop` do not,
    /// which is why this is an `Option` rather than the bare expression it
    /// was when `map` and `filter` were the whole set.
    fn cb(&self) -> Option<&'a Expression<'a>> {
        match self {
            Adapter::Map { cb, .. } | Adapter::Filter { cb } => Some(cb),
            Adapter::Take { .. } | Adapter::Drop { .. } => None,
        }
    }
}

/// What a fused chain ends in.
enum Sink<'a> {
    /// The chain produces an array, so the elements that survive are collected.
    Collect,
    Reduce { cb: &'a Expression<'a>, seed: &'a Expression<'a> },
    ForEach { cb: &'a Expression<'a> },
    /// Stops at the first element the callback answers for, so the loop needs
    /// a way out rather than running to the end.
    Search { cb: &'a Expression<'a>, kind: Search },
}

/// The four searching sinks, which differ only in what a hit and a miss
/// answer with.
#[derive(Clone, Copy, PartialEq)]
enum Search {
    Some,
    Every,
    Find,
    FindIndex,
}

impl Search {
    /// What the sink answers when nothing matched, which is also what the
    /// accumulator starts at.
    fn miss(self) -> Const {
        match self {
            Search::Some => Const::Bool(false),
            Search::Every => Const::Bool(true),
            Search::Find => Const::Undef,
            Search::FindIndex => Const::Int(-1),
        }
    }

    /// `every` stops on the first callback that says no; the rest stop on the
    /// first that says yes.
    fn stops_on(self) -> bool {
        self != Search::Every
    }
}

struct Chain<'a> {
    source: &'a Expression<'a>,
    adapters: Vec<Adapter<'a>>,
    sink: Sink<'a>,
    /// The source is an iterator rather than an array.
    ///
    /// Two things follow. The walk is over the dense snapshot the iterator
    /// hands back rather than over a payload the program already holds, and
    /// the chain fuses whatever its callbacks do: laziness is what the
    /// specification says an iterator helper is, so the fused loop is the
    /// semantics and not an optimisation over them.
    over_iter: bool,
}

/// A body that is nothing but `return e`, which is the one block shape a
/// fused callback is built from rather than called.
fn single_return<'a>(stmts: &'a [Statement<'a>]) -> Option<&'a Expression<'a>> {
    match stmts {
        [Statement::ReturnStatement(r)] => r.argument.as_ref(),
        _ => None,
    }
}

/// The element operations an array of this type walks its payload with, as the
/// third argument to `ts_array_new`. The emitter resolves it to a constant, or
/// to null where the elements are not counted, which is also where nothing
/// retained them.
/// The order a layout's properties were written in, which is what JSON key
/// order is and what the layout itself does not hold: two literals spelling
/// the same fields differently share one set of offsets. `keys` is what the
/// checker recorded per spelling, and a layout written more than one way is
/// refused rather than answered in whichever order the offsets came out.
/// The operators that work on 32-bit integers rather than on doubles.
fn is_bitwise(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr | BinOp::UShr
    )
}

use crate::ty::json_quoted;

pub fn json_key_order(sh: &crate::infer::Shape) -> Vec<String> {
    if sh.keys.is_empty() {
        return sh.fields.iter().map(|f| f.name.clone()).collect();
    }
    sh.keys.clone()
}

impl<'a> Builder<'a> {
    /// Runtime `desc_id` of `ty` across both `cached_described_ids` and `fresh_descs`.
    pub(in crate::build) fn known_desc_id(&self, ty: &Ty) -> Option<i64> {
        self.cached_described_index
            .get(ty)
            .or_else(|| self.fresh_desc_index.get(ty))
            .copied()
    }

    /// All described `(desc_id, &Ty)` known to the builder in exact id order.
    pub(in crate::build) fn all_described_ids(&self) -> impl Iterator<Item = (i64, &Ty)> {
        let cached_len = self.cached_described_ids.len();
        self.cached_described_ids
            .iter()
            .enumerate()
            .map(|(i, ty)| (i as i64, ty))
            .chain(
                self.fresh_descs
                    .iter()
                    .enumerate()
                    .map(move |(k, ty)| ((cached_len + k) as i64, ty)),
            )
    }

    /// Live `(desc_id, &Ty)` entries in exact id order, reading directly from
    /// the per-round `live_desc_entries` cache during `settle_live_witnesses`
    /// (falling back to `all_described_ids()` filtered by `desc_allowed`).
    pub(in crate::build) fn live_described_ids(&self) -> LiveDescIter<'_, 'a> {
        match &self.live_desc_entries {
            Some(entries) => LiveDescIter::Cached(entries.iter()),
            None => LiveDescIter::All { builder: self, idx: 0 },
        }
    }

    /// Number of currently allowed `Ty::Fn` sources recorded for a
    /// `ts.fn.to_erased*` helper.
    pub(in crate::build) fn erased_fn_allowed_count(&self, name: &str) -> usize {
        self.erased_fn_sources
            .get(name)
            .map_or(0, |set| set.iter().filter(|ty| self.desc_allowed(ty)).count())
    }
}

pub(in crate::build) enum LiveDescIter<'b, 'a> {
    Cached(std::slice::Iter<'b, (i64, Ty)>),
    All { builder: &'b Builder<'a>, idx: usize },
}

impl<'b, 'a> Iterator for LiveDescIter<'b, 'a> {
    type Item = (i64, &'b Ty);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            LiveDescIter::Cached(it) => it.next().map(|(id, ty)| (*id, ty)),
            LiveDescIter::All { builder, idx } => {
                let cached_len = builder.cached_described_ids.len();
                let total = cached_len + builder.fresh_descs.len();
                while *idx < total {
                    let i = *idx;
                    *idx += 1;
                    let ty = if i < cached_len {
                        &builder.cached_described_ids[i]
                    } else {
                        &builder.fresh_descs[i - cached_len]
                    };
                    if builder.desc_allowed(ty) {
                        return Some((i as i64, ty));
                    }
                }
                None
            }
        }
    }
}

pub(in crate::build) fn elem_ops_operand(elem: &Ty) -> Operand {
    Operand::Const(Const::AnyOps(elem.clone()))
}

/// Which of `then`, `catch`, `finally` and node's callback shape a reaction is.
/// All four are the same task awaiting the same promise; they differ only in
/// which settlement runs the callback and what the chained promise answers
/// with.
///
/// `Callback` is node's `(err, value)`: one callback for both settlements
/// rather than one each, `null` in the first parameter where nothing went
/// wrong and `undefined` in the second where something did. Every callback
/// form in `fs` is this and nothing else, which is why they are a `Reaction`
/// rather than thirty lowerings.
///
/// `CallbackFields` is the same over a call that answers a record, where node
/// hands the callback the record's fields rather than the record:
/// `dns.lookup`'s `(err, address, family)` over `{ address, family }`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reaction {
    Then,
    Catch,
    Finally,
    Callback,
    CallbackFields(&'static [&'static str]),
}

impl Reaction {
    fn tag(self) -> &'static str {
        match self {
            Reaction::Then => "then",
            Reaction::Catch => "catch",
            Reaction::Finally => "finally",
            Reaction::Callback | Reaction::CallbackFields(_) => "cb",
        }
    }
}
