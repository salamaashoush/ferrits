//! A control flow graph with explicit ownership, between `infer` and `lower`.
//!
//! An earlier version walked the AST and emitted LLVM IR directly. That works right
//! up until something has to be inserted at a point the AST does not name: the
//! unwind edge out of a call inside a `try`, the path a `break` takes through
//! two enclosing scopes, the frame of a coroutine parked at an `await` that is
//! never resumed. Reference counting has to place a release on every one of
//! those, so the representation has to have them.
//!
//! The shape is rustc's MIR, because drop elaboration is the problem it was
//! designed for. Locals rather than SSA, so an assignment is an assignment;
//! LLVM's `mem2reg` rebuilds SSA afterwards, which is what the direct walk already
//! relied on. Basic blocks end in a terminator that names its successors,
//! including where control goes when a call unwinds.
//!
//! Ownership lives in `Operand`. A `Move` hands the value over and the source
//! no longer holds it; a `Copy` borrows and leaves the source responsible.
//! Building always produces the conservative choice, and `rc.rs` turns the
//! copies it can prove into moves before emitting anything.

// The consumers land in the commits that follow this one.
#![allow(dead_code)]

use std::collections::HashMap;
use std::fmt::Write as _;

use oxc_span::Span;

use crate::ty::{Repr, Ty};

pub type BlockId = u32;
pub type LocalId = u32;

/// A function body. Methods, lambdas and the module's top level are all one of
/// these; nothing about the CFG cares which it came from.
#[derive(Debug)]
pub struct Body {
    /// The LLVM symbol this becomes.
    pub name: String,
    pub locals: Vec<LocalDecl>,
    /// `locals[params[i]]` is the i-th parameter. Parameters are the first
    /// locals declared, so a parameter's index is its position.
    pub params: Vec<LocalId>,
    pub blocks: Vec<Block>,
    pub ret: (Ty, Repr),
    /// The body runs as a coroutine, so a return resolves a promise instead of
    /// returning, and every parked point is a place a value can be held.
    pub is_async: bool,
    /// Set for a method; `this` is then `locals[0]`.
    pub self_class: Option<String>,
    /// Set for a lifted lambda: the environment is `locals[0]` and holds the
    /// captured variables in the layout named here.
    pub env_shape: Option<u32>,
    /// Set for the body of an async function. The body runs on a coroutine's
    /// own stack, so `await` inside a loop or a `try` needs no rewriting; what
    /// it does need is a frame to read its arguments out of, and a resolve
    /// rather than a return.
    pub coroutine: Option<Coroutine>,
    /// The module's top level. It becomes C's `main`, so it takes argc and
    /// argv, hands them to the runtime, drains the event loop before it
    /// returns, and returns a status rather than nothing.
    pub is_entry: bool,
}

pub const ENTRY: BlockId = 0;

impl Body {
    pub fn new(name: String, ret: (Ty, Repr)) -> Body {
        Body {
            name,
            locals: Vec::new(),
            params: Vec::new(),
            blocks: Vec::new(),
            ret,
            is_async: false,
            self_class: None,
            env_shape: None,
            coroutine: None,
            is_entry: false,
        }
    }

    pub fn new_local(&mut self, ty: Ty, repr: Repr, name: Option<String>) -> LocalId {
        let id = self.locals.len() as LocalId;
        self.locals.push(LocalDecl {
            ty,
            repr,
            name,
            boxed: false,
            is_temp: false,
            borrows: None,
            on_stack: false,
            borrowed: false,
            cell: false,
        });
        id
    }

    /// A local introduced by lowering rather than written by the programmer.
    /// Temporaries are single-assignment by construction, which is what lets
    /// the release pass treat their last read as the end of their life.
    pub fn new_temp(&mut self, ty: Ty, repr: Repr) -> LocalId {
        let id = self.locals.len() as LocalId;
        self.locals.push(LocalDecl {
            ty,
            repr,
            name: None,
            boxed: false,
            is_temp: true,
            borrows: None,
            on_stack: false,
            borrowed: false,
            cell: false,
        });
        id
    }

    pub fn new_block(&mut self) -> BlockId {
        let id = self.blocks.len() as BlockId;
        self.blocks.push(Block {
            stmts: Vec::new(),
            term: Term::Unreachable,
            resume: None,
            span: Span::default(),
        });
        id
    }

    pub fn block(&mut self, b: BlockId) -> &mut Block {
        &mut self.blocks[b as usize]
    }

    pub fn ty_of(&self, l: LocalId) -> &Ty {
        &self.locals[l as usize].ty
    }

    pub fn repr_of(&self, l: LocalId) -> Repr {
        self.locals[l as usize].repr
    }

    /// Successors of a block, unwind edges included. Every dataflow pass walks
    /// the graph through this, so a terminator that forgets an edge here is a
    /// release that never runs.
    pub fn successors(&self, b: BlockId) -> Vec<BlockId> {
        self.blocks[b as usize].term.successors()
    }

    pub fn predecessors(&self) -> HashMap<BlockId, Vec<BlockId>> {
        let mut m: HashMap<BlockId, Vec<BlockId>> = HashMap::new();
        for b in 0..self.blocks.len() as BlockId {
            for s in self.successors(b) {
                m.entry(s).or_default().push(b);
            }
        }
        m
    }

    /// Reverse postorder over the reachable blocks, which is the visit order a
    /// forward dataflow pass wants.
    pub fn rpo(&self) -> Vec<BlockId> {
        let mut seen = vec![false; self.blocks.len()];
        let mut post = Vec::new();
        let mut stack = vec![(ENTRY, 0usize)];
        if self.blocks.is_empty() {
            return post;
        }
        seen[ENTRY as usize] = true;
        while let Some((b, i)) = stack.pop() {
            let succ = self.successors(b);
            if i < succ.len() {
                stack.push((b, i + 1));
                let s = succ[i];
                if !seen[s as usize] {
                    seen[s as usize] = true;
                    stack.push((s, 0));
                }
            } else {
                post.push(b);
            }
        }
        post.reverse();
        post
    }
}

/// The spawner and body pair an async function becomes.
#[derive(Debug, Clone)]
pub struct Coroutine {
    /// Layout index of the heap frame the spawner packs its arguments into.
    pub frame: u32,
    /// Types held in that frame, in parameter order.
    pub param_lls: Vec<&'static str>,
}

#[derive(Debug, Clone)]
pub struct LocalDecl {
    pub ty: Ty,
    pub repr: Repr,
    /// The source name, when there was one. Only for readable IR and errors.
    pub name: Option<String>,
    /// The variable is captured and assigned, so it lives in a heap cell and
    /// every access goes through a load of the cell pointer.
    pub boxed: bool,
    pub is_temp: bool,
    /// The local this one points into, when it holds an interior pointer a
    /// runtime helper handed back: the slot `push` fills, the entry `Map.get`
    /// found. Reading through such a pointer is a read of the container, so
    /// liveness has to treat it as one; without that the container's release
    /// lands between the helper that returned the pointer and the load that
    /// follows it.
    pub borrows: Option<LocalId>,
    /// Every value this local ever holds is an object the escape analysis kept
    /// in the frame. Its count is then pointless: nothing outlives the frame,
    /// so the count can only ever go from one to zero. The fields it holds
    /// still have to be let go where the local dies.
    pub on_stack: bool,
    /// A parameter this function only reads. The caller holds a reference for
    /// the whole call, so the callee needs none of its own: no increment on
    /// entry and no release at the last read.
    pub borrowed: bool,
    /// The local holds a heap cell: a variable a closure captured and something
    /// assigns to, so the frame and every closure share one location. `boxed`
    /// alone does not say this, because a slot a runtime helper handed back is
    /// boxed too and is an interior pointer rather than an allocation.
    pub cell: bool,
}

/// One slot of a captured environment.
///
/// `cell` says the slot holds a heap cell rather than the value: a captured
/// variable something assigns to is shared through one, so releasing the
/// environment has to let go of the cell and not of what it points at.
#[derive(Debug, Clone)]
pub struct EnvSlot {
    pub ll: &'static str,
    pub ty: Ty,
    pub cell: bool,
}

#[derive(Debug)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub term: Term,
    /// For a block ending in `throw` caught by a `try` in this same function,
    /// the block that installed the handler.
    ///
    /// `longjmp` resumes there, at the point `_setjmp` returns a second time,
    /// and that block's own edge into the handler is what releases whatever
    /// the handler does not want. So the throw itself must release nothing:
    /// counting it as dead here and again on that edge is a double free. It is
    /// not a successor, because control does not branch along it and the
    /// emitter must not emit one.
    pub resume: Option<BlockId>,
    /// Where the terminator came from.
    pub span: Span,
}

/// A statement and the source it came from.
///
/// Every pass after the builder reports against source: the release inserter
/// names the value it could not place a drop for, the cycle check names the
/// field that closes the loop, the thread check names the value that crossed.
/// None of that works if the graph has forgotten where it came from, and
/// retrofitting spans once the builder is large means touching every site.
#[derive(Debug, Clone)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

impl Stmt {
    pub fn new(kind: StmtKind, span: Span) -> Stmt {
        Stmt { kind, span }
    }
}

#[derive(Debug, Clone)]
pub enum StmtKind {
    Assign(Place, RValue),
    /// Increment a reference count. Inserted by `rc.rs`, never by the builder.
    Dup(Operand),
    /// Release a reference. Inserted by `rc.rs`, never by the builder.
    Drop(Operand),
    /// Evaluate for effect and discard the result.
    Eval(RValue),
    /// Marks where a variable's storage begins, so a release inserted for an
    /// earlier path does not run before the variable exists.
    StorageLive(LocalId),
    StorageDead(LocalId),
}

/// Somewhere a value can be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Local(LocalId),
    /// `base.field`, resolved to an index into the class or shape layout.
    Field { base: LocalId, index: u32, owner: FieldOwner },
    /// `base[index]`.
    Index { base: LocalId, index: Box<Operand> },
    /// The contents of a boxed local's cell.
    Cell(LocalId),
    /// A module-level binding.
    Global(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldOwner {
    Class(String),
    Shape(u32),
    Tuple(u32),
    /// A closure's captured environment, by layout index.
    Env(u32),
    /// An async function's argument frame, by layout index.
    Frame(u32),
}

/// A value read, and whether reading it transferred ownership.
///
/// `Copy` leaves the source owning the value, so anything that keeps the
/// result has to increment. `Move` hands ownership over and the source must
/// not be read again. The builder emits `Copy` everywhere and `rc.rs` promotes
/// the ones it can prove are the last read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operand {
    Copy(Place),
    Move(Place),
    Const(Const),
}

impl Operand {
    pub fn place(&self) -> Option<&Place> {
        match self {
            Operand::Copy(p) | Operand::Move(p) => Some(p),
            Operand::Const(_) => None,
        }
    }
    pub fn local(&self) -> Option<LocalId> {
        match self.place() {
            Some(Place::Local(l)) | Some(Place::Cell(l)) => Some(*l),
            _ => None,
        }
    }
    pub fn is_move(&self) -> bool {
        matches!(self, Operand::Move(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Const {
    Int(i64),
    /// Held as bits so the type stays `Eq`, and so the emitted hex is exactly
    /// the bit pattern the source asked for.
    F64(u64),
    Bool(bool),
    /// Index into the module's interned string table.
    Str(u32),
    Null,
    Undef,
    /// A function referenced as a value, which becomes a closure with no
    /// captures.
    FnRef(String),
    /// A named constant in the runtime, referenced by address.
    Global(&'static str),
    /// The pair of counting operations for this type, as an array's payload
    /// walker. The emitter resolves it, because for a class or an object the
    /// release is a function it emits itself.
    ElemOps(Ty),
}

#[derive(Debug, Clone)]
pub enum RValue {
    Use(Operand),
    Binary(BinOp, Operand, Operand),
    Unary(UnOp, Operand),
    /// A cast between machine representations of `number`.
    Cast { op: CastOp, val: Operand },
    /// `new C(args)`. `on_stack` is set when escape analysis proved the object
    /// does not outlive the frame, in which case there is nothing to release.
    New { class: String, args: Vec<Operand>, on_stack: bool },
    /// An array literal or a `new Array`-shaped construction.
    Array { elem: Ty, elem_repr: Repr, items: Vec<Operand> },
    Object { shape: u32, fields: Vec<Operand> },
    Tuple { shape: u32, items: Vec<Operand> },
    /// Reading a field, an index, or a length.
    Load(Place),
    Len(Operand),
    /// Allocating a closure: the environment plus the code pointer.
    Closure { func: String, env: Vec<Operand>, env_shape: u32 },
    /// A cell for a captured, assigned variable.
    NewCell(Operand),
    /// Widening a number or a boolean into `T | null`. There is no spare bit
    /// pattern in a double, so the value goes on the heap and the option is the
    /// pointer to it. The box always holds the double form, so that boxing and
    /// unboxing agree however the source was represented.
    Box(Operand),
    /// Reading a boxed option back. Only valid where the null case has already
    /// been excluded.
    Unbox(Operand),
    /// A value as raw bits. Map slots are one machine word whatever they hold,
    /// so a value goes in as its bit pattern and comes back out by the type the
    /// map was declared with.
    ToBits(Operand),
    FromBits(Operand, Ty),
    /// `x instanceof C` where the static type does not settle it. The object's
    /// vtable names its class exactly and every class is compiled at once, so
    /// this is an identity test against the vtables of `C` and everything
    /// deriving from it, not a walk up a chain.
    IsInstance { value: Operand, base: String, class: String },
    /// A call that cannot throw, so it does not need to end its block. Most
    /// runtime helpers are in this class; anything that can unwind is a
    /// `Term::Call` instead, because a release has to be able to run on the
    /// path where it does.
    Call { func: Callee, args: Vec<Operand> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    /// String concatenation, which allocates and so is not `Add`.
    Concat,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    UShr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
    /// Wrap to 32 bits and sign-extend back, which is what the bitwise
    /// operators and Math.imul do in JavaScript.
    Trunc32,
    /// Wrap to 32 bits and zero-extend, which is what `>>>` produces: an
    /// unsigned quantity that can exceed what a signed 32-bit value holds.
    ToUint32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CastOp {
    IntToF64,
    F64ToInt,
}

/// What a call is calling.
#[derive(Debug, Clone)]
pub enum Callee {
    /// A direct call to a known function.
    Static(String),
    /// A virtual call through a vtable slot.
    Virtual { recv: Operand, class: String, slot: u32 },
    /// A call through a closure value.
    Closure(Operand),
    /// A call through a closure whose function turned out to be known. The
    /// environment still comes out of the object, because the closure may have
    /// travelled through a local since it was built, but the call is direct and
    /// so the body can inline into the caller.
    Lambda { func: String, closure: Operand },
    /// A runtime helper. These never unwind unless marked, and never take
    /// ownership of their arguments.
    Runtime(&'static str),
    /// An LLVM intrinsic, with the type it returns. These fold for constant
    /// arguments and become one instruction otherwise.
    Intrinsic(String, &'static str),
}

#[derive(Debug)]
pub enum Term {
    Goto(BlockId),
    If {
        cond: Operand,
        then: BlockId,
        else_: BlockId,
    },
    /// A dense or sparse switch, used for `switch` statements.
    Switch {
        scrutinee: Operand,
        arms: Vec<(Const, BlockId)>,
        default: BlockId,
    },
    /// A call is a terminator because it can unwind. `unwind` is the block that
    /// runs when it throws, which is where the releases for everything live at
    /// the call site have to go.
    Call {
        func: Callee,
        args: Vec<Operand>,
        dest: Option<Place>,
        ret: BlockId,
        unwind: Option<BlockId>,
    },
    /// Parking a coroutine. Like a call, it can resume or unwind, and anything
    /// live across it stays live.
    Await {
        promise: Operand,
        dest: Option<Place>,
        ret: BlockId,
        unwind: Option<BlockId>,
    },
    Return(Option<Operand>),
    Throw(Operand),
    /// Rethrow on an unwind path once the local releases have run.
    Resume,
    Unreachable,
}

impl Term {
    pub fn successors(&self) -> Vec<BlockId> {
        match self {
            Term::Goto(b) => vec![*b],
            Term::If { then, else_, .. } => vec![*then, *else_],
            Term::Switch { arms, default, .. } => {
                let mut v: Vec<BlockId> = arms.iter().map(|(_, b)| *b).collect();
                v.push(*default);
                v
            }
            Term::Call { ret, unwind, .. } | Term::Await { ret, unwind, .. } => match unwind {
                Some(u) => vec![*ret, *u],
                None => vec![*ret],
            },
            Term::Return(_) | Term::Throw(_) | Term::Resume | Term::Unreachable => Vec::new(),
        }
    }
}

/// Whether values of this type are managed by reference counting.
///
/// Numbers and booleans are not pointers. `null` and `undefined` are a
/// singleton address and the null pointer, neither of which is allocated. What
/// is left is everything the allocator hands out.
pub fn rc_managed(ty: &Ty) -> bool {
    match ty {
        Ty::Str
        | Ty::Array(_)
        | Ty::Class(_)
        | Ty::Shape(_)
        | Ty::Fn(_)
        | Ty::Map(..)
        | Ty::Set(_)
        | Ty::Promise(_)
        | Ty::Iter(_)
        | Ty::Tuple(_) => true,
        // `number | undefined` is a pointer to a boxed double, so it is
        // allocated even though a bare `number` is not.
        Ty::Opt(inner, _) => rc_managed(inner) || !inner.is_ptr(),
        Ty::Num | Ty::Bool | Ty::Void | Ty::Never | Ty::Null | Ty::Undef => false,
    }
}

// ------------------------------------------------------------ printing
//
// `tsllvm --emit-mir` prints this. Reading the release placement is the only
// practical way to tell a correct insertion from a plausible one.

impl std::fmt::Display for Body {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "fn {}() -> {} {{", self.name, self.ret.0)?;
        for (i, l) in self.locals.iter().enumerate() {
            let n = l.name.clone().unwrap_or_else(|| format!("_{i}"));
            let role = if self.params.contains(&(i as LocalId)) { "arg" } else { "let" };
            let cell = if l.boxed { " cell" } else { "" };
            writeln!(f, "  {role} _{i}: {}{cell}   // {n}", l.ty)?;
        }
        for (i, b) in self.blocks.iter().enumerate() {
            writeln!(f, "\nbb{i}:")?;
            for s in &b.stmts {
                writeln!(f, "    {s}")?;
            }
            writeln!(f, "    {}", b.term)?;
        }
        writeln!(f, "}}")
    }
}

impl std::fmt::Display for Stmt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.kind)
    }
}

impl std::fmt::Display for StmtKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StmtKind::Assign(p, r) => write!(f, "{p} = {r}"),
            StmtKind::Dup(o) => write!(f, "dup {o}"),
            StmtKind::Drop(o) => write!(f, "drop {o}"),
            StmtKind::Eval(r) => write!(f, "{r}"),
            StmtKind::StorageLive(l) => write!(f, "live _{l}"),
            StmtKind::StorageDead(l) => write!(f, "dead _{l}"),
        }
    }
}

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Place::Local(l) => write!(f, "_{l}"),
            Place::Field { base, index, .. } => write!(f, "_{base}.{index}"),
            Place::Index { base, index } => write!(f, "_{base}[{index}]"),
            Place::Cell(l) => write!(f, "*_{l}"),
            Place::Global(g) => write!(f, "@{g}"),
        }
    }
}

impl std::fmt::Display for Operand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Operand::Copy(p) => write!(f, "{p}"),
            Operand::Move(p) => write!(f, "move {p}"),
            Operand::Const(c) => write!(f, "{c}"),
        }
    }
}

impl std::fmt::Display for Const {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Const::Int(i) => write!(f, "{i}"),
            Const::F64(b) => write!(f, "{}", f64::from_bits(*b)),
            Const::Bool(b) => write!(f, "{b}"),
            Const::Str(i) => write!(f, "str#{i}"),
            Const::Null => write!(f, "null"),
            Const::Undef => write!(f, "undefined"),
            Const::FnRef(n) => write!(f, "fn {n}"),
            Const::Global(n) => write!(f, "@{n}"),
            Const::ElemOps(t) => write!(f, "@eops({t})"),
        }
    }
}

impl std::fmt::Display for RValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RValue::Use(o) => write!(f, "{o}"),
            RValue::Binary(op, a, b) => write!(f, "{a} {op:?} {b}"),
            RValue::Unary(op, a) => write!(f, "{op:?} {a}"),
            RValue::Cast { op, val } => write!(f, "{op:?}({val})"),
            RValue::New { class, args, on_stack } => {
                let where_ = if *on_stack { "stack " } else { "" };
                write!(f, "{where_}new {class}({})", join(args))
            }
            RValue::Array { items, .. } => write!(f, "[{}]", join(items)),
            RValue::Object { shape, fields } => write!(f, "shape#{shape} {{{}}}", join(fields)),
            RValue::Tuple { items, .. } => write!(f, "({})", join(items)),
            RValue::Load(p) => write!(f, "{p}"),
            RValue::Len(o) => write!(f, "len {o}"),
            RValue::IsInstance { value, class, .. } => write!(f, "{value} instanceof {class}"),
            RValue::Closure { func, env, .. } => write!(f, "closure {func}[{}]", join(env)),
            RValue::NewCell(o) => write!(f, "cell {o}"),
            RValue::Box(o) => write!(f, "box {o}"),
            RValue::Unbox(o) => write!(f, "unbox {o}"),
            RValue::ToBits(o) => write!(f, "bits {o}"),
            RValue::FromBits(o, t) => write!(f, "{t}::from_bits({o})"),
            RValue::Call { func, args } => write!(f, "call {func:?}({})", join(args)),
        }
    }
}

impl std::fmt::Display for Term {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Term::Goto(b) => write!(f, "goto bb{b}"),
            Term::If { cond, then, else_ } => write!(f, "if {cond} -> bb{then} else bb{else_}"),
            Term::Switch { scrutinee, arms, default } => {
                let a: Vec<String> = arms.iter().map(|(c, b)| format!("{c} -> bb{b}")).collect();
                write!(f, "switch {scrutinee} [{}] else bb{default}", a.join(", "))
            }
            Term::Call { func, args, dest, ret, unwind } => {
                let d = dest.as_ref().map(|p| format!("{p} = ")).unwrap_or_default();
                write!(f, "{d}call {func:?}({}) -> bb{ret}", join(args))?;
                if let Some(u) = unwind {
                    write!(f, " unwind bb{u}")?;
                }
                Ok(())
            }
            Term::Await { promise, dest, ret, unwind } => {
                let d = dest.as_ref().map(|p| format!("{p} = ")).unwrap_or_default();
                write!(f, "{d}await {promise} -> bb{ret}")?;
                if let Some(u) = unwind {
                    write!(f, " unwind bb{u}")?;
                }
                Ok(())
            }
            Term::Return(Some(o)) => write!(f, "return {o}"),
            Term::Return(None) => write!(f, "return"),
            Term::Throw(o) => write!(f, "throw {o}"),
            Term::Resume => write!(f, "resume"),
            Term::Unreachable => write!(f, "unreachable"),
        }
    }
}

fn join<T: std::fmt::Display>(xs: &[T]) -> String {
    let mut s = String::new();
    for (i, x) in xs.iter().enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        let _ = write!(s, "{x}");
    }
    s
}
