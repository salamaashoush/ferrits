//! A WebAssembly module, read from disk where the program names one.
//!
//! The bytes are on disk when `ferrits build` runs, so there is nothing here an
//! interpreter would be for: the type section says what every function takes
//! and answers, control flow is structured, and the operand stack is balanced
//! by construction. All three are compile-time facts, so a wasm function
//! becomes an LLVM function and `m.add(1, 2)` becomes a direct call to it.
//!
//! That is the same decision `src/regex/` already made. A pattern written in
//! the source is compiled to a matcher rather than fed to an engine, and a
//! module named by an `import` is compiled to code rather than fed to one.
//! Node and bun both see the module for the first time when the program runs,
//! so they pay a parse, a validation and a JIT warmup that nothing here does.
//!
//! What is not built is a compile error naming the construct and the byte
//! offset it was found at. `Refusal` is that error: a module this compiler
//! cannot translate stops the build rather than running approximately.
//!
//! The decoded module names every field the format has, including the ones no
//! translation reads yet. That is deliberate and is the working loop
//! `AGENTS.md` describes: the gap is countable when the shape is complete.

#![allow(dead_code)]

mod component;
mod emit;
mod parse;
mod simd;
mod text;
pub mod host;

pub use component::import_position;
pub use emit::{module_ir, preamble, Emitted, Instance, Surface, TypeIds};
pub use text::text;
pub use parse::parse;

use std::fmt;

/// A number a wasm value can be. The reference types and `v128` are not here:
/// each is refused by name where it appears, so a type this enum can hold is
/// one the translation handles.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum ValTy {
    I32,
    I64,
    F32,
    F64,
    /// A hundred and twenty-eight bits, read as one of six lane shapes by
    /// whichever instruction touches it. LLVM has vectors of its own, so the
    /// whole proposal is one bitcast and one instruction per operation rather
    /// than a library.
    V128,
    /// A live exception, as the value `catch_ref` binds and `throw_ref`
    /// raises again. Held as a pointer to the object the throw allocated.
    ExnRef,
    /// A function reference, which exists here only so a table can hold one
    /// and `call_indirect` can go through it. It is never a value a wasm
    /// function passes or returns in what this compiles, and it has no
    /// TypeScript type at all.
    FuncRef,
    /// A host reference. Same story, and refused wherever a value of it would
    /// have to cross into TypeScript.
    ExternRef,
}

impl ValTy {
    /// The LLVM type one of these is held in. A reference is an index into the
    /// module's table, so it is a machine integer rather than a pointer.
    pub fn ll(self) -> &'static str {
        match self {
            ValTy::I32 => "i32",
            ValTy::I64 => "i64",
            ValTy::F32 => "float",
            ValTy::F64 => "double",
            // One canonical spelling, so a value moving between two shapes is
            // a `bitcast` at the point that reads it rather than a type the
            // stack has to track.
            ValTy::V128 => "<16 x i8>",
            ValTy::FuncRef | ValTy::ExternRef => "i32",
            ValTy::ExnRef => "ptr",
        }
    }

    /// What the specification calls it, for an error that has to name one.
    pub fn name(self) -> &'static str {
        match self {
            ValTy::I32 => "i32",
            ValTy::I64 => "i64",
            ValTy::F32 => "f32",
            ValTy::F64 => "f64",
            ValTy::V128 => "v128",
            ValTy::FuncRef => "funcref",
            ValTy::ExternRef => "externref",
            ValTy::ExnRef => "exnref",
        }
    }

    pub fn is_ref(self) -> bool {
        matches!(self, ValTy::FuncRef | ValTy::ExternRef)
    }

    /// Whether a value of this type can cross into TypeScript at all.
    pub fn crosses(self) -> bool {
        !self.is_ref() && self != ValTy::V128 && self != ValTy::ExnRef
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Hash, Default)]
pub struct FuncTy {
    pub params: Vec<ValTy>,
    pub results: Vec<ValTy>,
}

/// A memory's or a table's size, in pages or entries.
///
/// `index64` is the memory64 proposal: the addresses into it are `i64` rather
/// than `i32`, which changes the type of every operand a memory instruction
/// takes and makes the bounds check able to wrap where the 32-bit one cannot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub min: u64,
    pub max: Option<u64>,
    pub index64: bool,
    pub shared: bool,
}

impl Limits {
    /// The type an index into this is, which every address operand a memory
    /// instruction takes has to be.
    pub fn index_ty(self) -> ValTy {
        if self.index64 { ValTy::I64 } else { ValTy::I32 }
    }
}

#[derive(Clone, Debug)]
pub enum ExternTy {
    Func(u32),
    Table(ValTy, Limits),
    Memory(Limits),
    Global(ValTy, bool),
}

#[derive(Clone, Debug)]
pub struct Import {
    pub module: String,
    pub name: String,
    pub ty: ExternTy,
    pub offset: usize,
}

#[derive(Clone, Debug)]
pub struct Export {
    pub name: String,
    pub kind: ExternKind,
    /// The index the descriptor named, in whichever space `kind` is.
    pub index: u32,
    pub offset: usize,
}

/// Which index space an export names. An export descriptor carries a kind and
/// an index and nothing else, so it cannot hold an `ExternTy`: what the thing
/// *is* comes from the module's own lists.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExternKind {
    Func,
    Table,
    Memory,
    Global,
}

/// A global's initialiser, which the specification restricts to a constant
/// expression: a literal, another global, or a reference.
///
/// Held as its own
/// small enum rather than as instructions, because that is the whole of what
/// may appear and evaluating it is then a match rather than an interpreter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ConstExpr {
    I32(i32),
    I64(i64),
    F32(u32),
    F64(u64),
    /// `global.get`, which may only name an imported global.
    Global(u32),
    /// `ref.null`, whose value is the table index no function has.
    NullRef,
    /// `ref.func`, whose value is the function's index in the module.
    FuncRef(u32),
}

#[derive(Clone, Debug)]
pub struct Global {
    pub ty: ValTy,
    pub mutable: bool,
    pub init: ConstExpr,
}

/// An element segment: which table it fills, from where, and with what.
#[derive(Clone, Debug)]
pub struct Elem {
    pub table: u32,
    /// `None` for a passive or declarative segment, which nothing copies until
    /// `table.init` asks.
    pub offset: Option<ConstExpr>,
    /// Whether `table.init` may still read it once the module is running: a
    /// passive segment until `elem.drop`, and never an active or declarative
    /// one, which the specification drops at instantiation.
    pub passive: bool,
    pub funcs: Vec<u32>,
}

#[derive(Clone, Debug)]
pub struct Data {
    pub memory: u32,
    /// `None` for a passive segment, which `memory.init` copies from.
    pub offset: Option<ConstExpr>,
    pub bytes: Vec<u8>,
}

/// One function's local declarations and its instructions.
#[derive(Clone, Debug)]
pub struct Code {
    /// Beyond the parameters, which are locals 0..n and come from the type.
    pub locals: Vec<ValTy>,
    pub body: Vec<Instr>,
    /// Where the body started in the file, so a refusal inside it can say
    /// where rather than only what.
    pub offset: usize,
}

/// What a `block`, `loop` or `if` takes and answers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BlockTy {
    Empty,
    Value(ValTy),
    /// An entry in the type section, which is the multi-value form: the block
    /// takes what that type's parameters are and answers its results.
    Func(u32),
}

/// The static part of a load or a store.
///
/// `memory` is the multi-memory proposal, which the format hides in bit six of
/// the alignment: set, and the memory index follows. A module with one memory
/// writes zero there and this reads the same as it always did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemArg {
    pub align: u32,
    pub offset: u64,
    pub memory: u32,
}

/// One instruction, decoded.
///
/// Structured control flow stays structured: `Block`, `Loop` and `If` open a
/// scope that `End` closes, and a branch names a scope by depth. Keeping the
/// nesting rather than flattening to labels is what lets the translation build
/// LLVM blocks in one pass, because the target of a `br` is known the moment
/// the scope is opened.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Instr {
    Unreachable,
    Nop,
    Block(BlockTy),
    Loop(BlockTy),
    If(BlockTy),
    Else,
    End,
    Br(u32),
    BrIf(u32),
    /// The table and its default live in `Module::br_tables`, by index, so
    /// this stays `Copy` and the instruction stream stays a flat vector.
    BrTable(u32),
    Return,
    Call(u32),
    CallIndirect { ty: u32, table: u32 },
    /// The tail-call proposal: the frame is replaced rather than pushed, so a
    /// loop written as recursion runs in constant stack.
    ReturnCall(u32),
    ReturnCallIndirect { ty: u32, table: u32 },
    /// The exception-handling proposal. `TryTable` names its catch clauses by
    /// their index in `Module::catches`, so an `Instr` stays one small value.
    Throw(u32),
    ThrowRef,
    TryTable(BlockTy, u32),

    Drop,
    Select,
    /// `select` with a declared result type, which is the same instruction
    /// once a reference cannot reach it.
    SelectT(ValTy),

    LocalGet(u32),
    LocalSet(u32),
    LocalTee(u32),
    GlobalGet(u32),
    GlobalSet(u32),

    Load(LoadKind, MemArg),
    Store(StoreKind, MemArg),
    MemorySize(u32),
    MemoryGrow(u32),
    MemoryCopy { dst: u32, src: u32 },
    MemoryFill(u32),
    MemoryInit { seg: u32, memory: u32 },
    DataDrop(u32),

    I32Const(i32),
    I64Const(i64),
    F32Const(u32),
    F64Const(u64),

    Int(IntOp, Width),
    Float(FloatOp, Width),
    Cvt(CvtOp),

    RefNull(ValTy),
    RefIsNull,
    RefFunc(u32),

    TableGet(u32),
    TableSet(u32),
    TableSize(u32),
    TableGrow(u32),
    TableFill(u32),
    TableCopy { dst: u32, src: u32 },
    TableInit { elem: u32, table: u32 },
    ElemDrop(u32),

    /// The vector proposal, whose two hundred and thirty-six opcodes are one
    /// variant here because every one of them is a shape and an operation.
    Simd(SimdOp),

    /// The threads proposal: a load or a store with sequential ordering, a
    /// read-modify-write, a wait on an address and the notify that wakes
    /// it. The narrow forms are always zero-extending.
    AtomicLoad(LoadKind, MemArg),
    AtomicStore(StoreKind, MemArg),
    AtomicRmw { op: RmwOp, width: Width, bits: u32, arg: MemArg },
    /// `memory.atomic.wait32` and `wait64`, by the width of what is compared.
    AtomicWait(Width, MemArg),
    AtomicNotify(MemArg),
    AtomicFence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RmwOp {
    Add,
    Sub,
    And,
    Or,
    Xor,
    Xchg,
    Cmpxchg,
}

/// How a `v128` is read: which lane width, and whether the lanes are integers
/// or floats. Every vector instruction names one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    I8x16,
    I16x8,
    I32x4,
    I64x2,
    F32x4,
    F64x2,
}

impl Shape {
    pub fn ll(self) -> &'static str {
        match self {
            Shape::I8x16 => "<16 x i8>",
            Shape::I16x8 => "<8 x i16>",
            Shape::I32x4 => "<4 x i32>",
            Shape::I64x2 => "<2 x i64>",
            Shape::F32x4 => "<4 x float>",
            Shape::F64x2 => "<2 x double>",
        }
    }
    pub fn lane(self) -> &'static str {
        match self {
            Shape::I8x16 => "i8",
            Shape::I16x8 => "i16",
            Shape::I32x4 => "i32",
            Shape::I64x2 => "i64",
            Shape::F32x4 => "float",
            Shape::F64x2 => "double",
        }
    }
    pub fn lanes(self) -> u32 {
        match self {
            Shape::I8x16 => 16,
            Shape::I16x8 => 8,
            Shape::I32x4 => 4,
            Shape::I64x2 => 2,
            Shape::F32x4 => 4,
            Shape::F64x2 => 2,
        }
    }
    pub fn bits(self) -> u32 {
        128 / self.lanes()
    }
    pub fn is_float(self) -> bool {
        matches!(self, Shape::F32x4 | Shape::F64x2)
    }
    /// The integer shape of the same lane width, which is what a comparison
    /// answers and what a bitmask reads.
    pub fn as_int(self) -> Shape {
        match self {
            Shape::F32x4 => Shape::I32x4,
            Shape::F64x2 => Shape::I64x2,
            other => other,
        }
    }
    /// The shape with half the lane width, which is what an extending or
    /// narrowing operation reads.
    pub fn half(self) -> Option<Shape> {
        match self {
            Shape::I16x8 => Some(Shape::I8x16),
            Shape::I32x4 => Some(Shape::I16x8),
            Shape::I64x2 => Some(Shape::I32x4),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VCmp {
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VUn {
    Abs,
    Neg,
    Popcnt,
    Sqrt,
    Ceil,
    Floor,
    Trunc,
    Nearest,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VBin {
    Add,
    Sub,
    Mul,
    Div,
    AddSatS,
    AddSatU,
    SubSatS,
    SubSatU,
    MinS,
    MinU,
    MaxS,
    MaxU,
    AvgrU,
    /// The IEEE pair, which propagate a NaN and order the zeros.
    FMin,
    FMax,
    /// The "pseudo" pair, which are a comparison and a select and so answer
    /// the second operand where either is a NaN.
    PMin,
    PMax,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VShift {
    Shl,
    ShrS,
    ShrU,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VBit {
    Not,
    And,
    AndNot,
    Or,
    Xor,
    Bitselect,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VCvt {
    /// `i32x4.trunc_sat_f32x4_s` and its unsigned twin.
    TruncSatF32x4(bool),
    /// `f32x4.convert_i32x4_s` and its unsigned twin.
    ConvertI32x4(bool),
    /// `i32x4.trunc_sat_f64x2_s_zero`: two lanes converted, two zeroed.
    TruncSatF64x2Zero(bool),
    /// `f64x2.convert_low_i32x4_s`: the low two lanes widened.
    ConvertLowI32x4(bool),
    F32x4DemoteF64x2Zero,
    F64x2PromoteLowF32x4,
}

/// The vector loads, each of which reads fewer than sixteen bytes and spreads
/// them over the lanes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VLoad {
    /// The whole hundred and twenty-eight bits.
    Full,
    /// Eight bytes widened into eight, four or two lanes.
    Extend { bits: u32, signed: bool },
    /// One lane's worth, copied into every lane.
    Splat { bits: u32 },
    /// One lane's worth into lane zero, the rest zero.
    Zero { bits: u32 },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SimdOp {
    /// A literal, by its index in `Module::v128s`, so an `Instr` stays small.
    Const(u32),
    /// The sixteen lane indices, by their index in `Module::shuffles`.
    Shuffle(u32),
    Swizzle,
    Splat(Shape),
    ExtractLane { shape: Shape, lane: u8, signed: bool },
    ReplaceLane { shape: Shape, lane: u8 },
    Cmp { shape: Shape, op: VCmp, signed: bool },
    Unary { shape: Shape, op: VUn },
    Binary { shape: Shape, op: VBin },
    Shift { shape: Shape, op: VShift },
    Bit(VBit),
    AnyTrue,
    AllTrue(Shape),
    Bitmask(Shape),
    Narrow { to: Shape, signed: bool },
    Extend { to: Shape, high: bool, signed: bool },
    ExtAddPairwise { to: Shape, signed: bool },
    ExtMul { to: Shape, high: bool, signed: bool },
    Dot,
    Q15MulrSat,
    Cvt(VCvt),
    Load(VLoad, MemArg),
    Store(MemArg),
    LoadLane { bits: u32, lane: u8, arg: MemArg },
    StoreLane { bits: u32, lane: u8, arg: MemArg },
}

/// Which of the two integer widths an operation is at. `i32` and `i64` share
/// every opcode name and differ only here, so the translation writes one arm
/// per operation rather than two.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    W32,
    W64,
}

impl Width {
    pub fn ll(self) -> &'static str {
        match self {
            Width::W32 => "i32",
            Width::W64 => "i64",
        }
    }
    pub fn float_ll(self) -> &'static str {
        match self {
            Width::W32 => "float",
            Width::W64 => "double",
        }
    }
    pub fn bits(self) -> u32 {
        match self {
            Width::W32 => 32,
            Width::W64 => 64,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntOp {
    Eqz,
    Eq,
    Ne,
    LtS,
    LtU,
    GtS,
    GtU,
    LeS,
    LeU,
    GeS,
    GeU,
    Clz,
    Ctz,
    Popcnt,
    Add,
    Sub,
    Mul,
    DivS,
    DivU,
    RemS,
    RemU,
    And,
    Or,
    Xor,
    Shl,
    ShrS,
    ShrU,
    Rotl,
    Rotr,
    /// `iNN.extend8_s`, `extend16_s` and `i64.extend32_s`: the sign-extension
    /// proposal, which every engine has had since 2019.
    Extend(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloatOp {
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    Abs,
    Neg,
    Ceil,
    Floor,
    Trunc,
    Nearest,
    Sqrt,
    Add,
    Sub,
    Mul,
    Div,
    Min,
    Max,
    Copysign,
}

/// The conversions between the four value types, which are the only opcodes
/// whose operand width and result width differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CvtOp {
    I32WrapI64,
    /// From a float of this width to an integer of that width, signed or not,
    /// trapping on anything the target cannot hold.
    TruncF { from: Width, to: Width, signed: bool },
    /// The same, saturating instead of trapping. The non-trapping proposal.
    TruncSatF { from: Width, to: Width, signed: bool },
    I64ExtendI32 { signed: bool },
    ConvertI { from: Width, to: Width, signed: bool },
    F32DemoteF64,
    F64PromoteF32,
    I32ReinterpretF32,
    I64ReinterpretF64,
    F32ReinterpretI32,
    F64ReinterpretI64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadKind {
    I32,
    I64,
    F32,
    F64,
    /// A narrow load widened to the named width: `i32.load8_s` is
    /// `Narrow { bits: 8, signed: true, to: W32 }`.
    Narrow { bits: u32, signed: bool, to: Width },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreKind {
    I32,
    I64,
    F32,
    F64,
    /// `i64.store8` and friends: the low bits of a value of `from`'s width.
    Narrow { bits: u32, from: Width },
}

/// One clause of a `try_table`: which exceptions it takes and where it sends
/// them.
///
/// `with_ref` is the `_ref` half of each pair, which hands the handler
/// the exception itself as well as its payload so it can raise it again.
#[derive(Clone, Copy, Debug)]
pub enum Catch {
    Tag { tag: u32, label: u32, with_ref: bool },
    All { label: u32, with_ref: bool },
}

impl Catch {
    pub fn label(self) -> u32 {
        match self {
            Catch::Tag { label, .. } | Catch::All { label, .. } => label,
        }
    }
    pub fn with_ref(self) -> bool {
        match self {
            Catch::Tag { with_ref, .. } | Catch::All { with_ref, .. } => with_ref,
        }
    }
}

/// A `br_table`'s targets, kept out of the instruction stream so an `Instr`
/// stays one word.
#[derive(Clone, Debug)]
pub struct BrTable {
    pub targets: Vec<u32>,
    pub default: u32,
}

/// A whole module, decoded and nothing more.
///
/// Nothing here is validated in the specification's sense. What the translation
/// needs is that every construct it meets is one it builds, and it says so by
/// name where it is not; a module that is malformed enough to decode wrongly
/// fails at the decode with an offset, which is a different message from an
/// unsupported one on purpose.
#[derive(Clone, Debug, Default)]
pub struct Module {
    pub types: Vec<FuncTy>,
    pub imports: Vec<Import>,
    /// Type index per function defined here, not counting imported ones.
    pub funcs: Vec<u32>,
    pub tables: Vec<(ValTy, Limits)>,
    pub memories: Vec<Limits>,
    pub globals: Vec<Global>,
    pub exports: Vec<Export>,
    pub start: Option<u32>,
    pub elems: Vec<Elem>,
    pub datas: Vec<Data>,
    pub code: Vec<Code>,
    pub br_tables: Vec<BrTable>,
    /// The `v128.const` literals and the `i8x16.shuffle` masks, kept out of the
    /// instruction stream so an `Instr` stays one small value.
    pub v128s: Vec<[u8; 16]>,
    pub shuffles: Vec<[u8; 16]>,
    /// The exception tags, each a type index naming what one carries.
    pub tags: Vec<u32>,
    /// One entry per `try_table`, in the order they were decoded.
    pub catches: Vec<Vec<Catch>>,
    /// How many functions, tables, memories and globals arrived by import.
    /// Every index space puts the imported ones first, so these are the biases
    /// between an index and this module's own list.
    pub imported_funcs: u32,
    pub imported_tables: u32,
    pub imported_memories: u32,
    pub imported_globals: u32,
}

impl Module {
    /// The type of a function by its index in the whole space, imports first.
    pub fn func_ty(&self, index: u32) -> Option<&FuncTy> {
        self.types.get(self.func_type_index(index)? as usize)
    }

    /// The type section entry a function has, by its index in the whole
    /// space, imports first.
    pub fn func_type_index(&self, index: u32) -> Option<u32> {
        if index < self.imported_funcs {
            return match self.imports.iter().filter(|i| matches!(i.ty, ExternTy::Func(_))).nth(index as usize) {
                Some(Import { ty: ExternTy::Func(t), .. }) => Some(*t),
                _ => None,
            };
        }
        self.funcs.get((index - self.imported_funcs) as usize).copied()
    }

    pub fn total_funcs(&self) -> u32 {
        self.imported_funcs + self.funcs.len() as u32
    }

    pub fn total_globals(&self) -> u32 {
        self.imported_globals + self.globals.len() as u32
    }

    /// The type of a global by its index in the whole space.
    pub fn global_ty(&self, index: u32) -> Option<(ValTy, bool)> {
        if index < self.imported_globals {
            match self
                .imports
                .iter()
                .filter(|i| matches!(i.ty, ExternTy::Global(..)))
                .nth(index as usize)
            {
                Some(Import { ty: ExternTy::Global(t, m), .. }) => Some((*t, *m)),
                _ => None,
            }
        } else {
            let g = self.globals.get((index - self.imported_globals) as usize)?;
            Some((g.ty, g.mutable))
        }
    }

    pub fn export(&self, name: &str) -> Option<&Export> {
        self.exports.iter().find(|e| e.name == name)
    }

    /// The type of a table by its index in the whole space, imports first.
    pub fn table_at(&self, index: u32) -> Option<(ValTy, Limits)> {
        if index < self.imported_tables {
            return self
                .imports
                .iter()
                .filter_map(|i| match i.ty {
                    ExternTy::Table(t, l) => Some((t, l)),
                    _ => None,
                })
                .nth(index as usize);
        }
        self.tables.get((index - self.imported_tables) as usize).copied()
    }

    /// The limits of a memory by its index in the whole space, imports first.
    pub fn memory_at(&self, index: u32) -> Option<Limits> {
        if index < self.imported_memories {
            return self
                .imports
                .iter()
                .filter_map(|i| match i.ty {
                    ExternTy::Memory(l) => Some(l),
                    _ => None,
                })
                .nth(index as usize);
        }
        self.memories.get((index - self.imported_memories) as usize).copied()
    }

    /// The first memory, which is the only one most modules have.
    pub fn memory(&self) -> Option<Limits> {
        self.memory_at(0)
    }

    pub fn total_memories(&self) -> u32 {
        self.imported_memories + self.memories.len() as u32
    }
}

/// What one import of a module is bound to, settled where the module is
/// compiled.
///
/// A preview 1 call is handed the module's memory in front of its arguments,
/// because a WASI argument is an offset into it; every other function is
/// called as its type says. A memory, a table or a global is the storage
/// symbol of whichever instance defines it, so an instruction naming an
/// imported one reads the owner's storage directly.
#[derive(Clone, Debug)]
pub enum Bind {
    Host(&'static host::Host),
    Func(String),
    Memory(String),
    Table(String),
    Global(String),
    /// An import of a core module whose module name is a specifier: what
    /// `link_module` leaves for the loader to resolve.
    Unbound { module: String, name: String },
    /// An import bound to a source module's export, resolved the way node's
    /// ESM integration resolves it: the module name is a specifier relative
    /// to the `.wasm`, the exported function is called through its value
    /// thunk, and the exported memory is bound where the module is
    /// instantiated, which is the head of the first file that imports it.
    Module { file: u32, name: String },
}

/// An element segment another instance writes into one of this instance's
/// tables, with every entry resolved to a symbol and its type, so the table
/// can still be laid out before the program runs.
#[derive(Clone, Debug)]
pub struct ForeignElem {
    pub table: u32,
    pub offset: i64,
    pub entries: Vec<Option<(String, FuncTy)>>,
}

/// A host function or a canonical built-in lowered into a core function.
///
/// The thunk the module calls, with the core signature it calls it by, and
/// the runtime helper it hands the memory, the realloc and the arguments
/// to, in one of a few shapes.
#[derive(Clone, Debug)]
pub struct Lowering {
    pub sym: String,
    pub params: Vec<ValTy>,
    pub results: Vec<ValTy>,
    pub helper: &'static str,
    pub mem: Option<String>,
    pub realloc: Option<String>,
    pub body: Thunk,
}

/// How a thunk reaches its helper.
#[derive(Clone, Debug)]
pub enum Thunk {
    /// The helper takes the memory, the realloc, these constants and then
    /// the thunk's own arguments, and answers what the thunk answers.
    Direct { immediates: Vec<i32> },
    /// A synchronous lowering of an `async func`: the helper answers a
    /// subtask status, which is waited out before the thunk returns.
    Blocking,
    /// A lowering under the `async` option: the arguments arrive as the
    /// async ABI packs them and the status goes back as the one result.
    Async(AsyncThunk),
    /// `task.return`: the flat results are gathered into one array for the
    /// helper.
    TaskReturn,
}

#[derive(Clone, Debug)]
pub struct AsyncThunk {
    /// The component-level parameter types where they arrive in memory
    /// behind the thunk's first argument, laid out as a record, rather than
    /// as the thunk's own arguments.
    pub spilled: Option<Vec<component::CTy>>,
    /// The parameters as the helper takes them: the synchronous flat form.
    pub helper_params: Vec<ValTy>,
    /// Whether the helper takes the result pointer the thunk was handed.
    pub helper_retptr: bool,
    /// Whether the helper answers a subtask status.
    pub status: bool,
    /// A value the helper answers, and how wide it is stored at the result
    /// pointer.
    pub store: Option<(ValTy, u32)>,
}

/// A component's entry, lifted: its `wasi:cli/run`, which `WASI.start`
/// calls, or its `wasi:http/handler`, which `WASI.handle` calls with a
/// request.
#[derive(Clone, Debug)]
pub struct Entry {
    pub kind: EntryKind,
    pub run: String,
    pub post_return: Option<String>,
    pub lift: Lift,
    /// The memory and the `cabi_realloc` the lift was declared with, which
    /// the host needs to read a result the export wrote to memory and to
    /// allocate what it hands the export.
    pub mem: Option<String>,
    pub realloc: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EntryKind {
    Run,
    Handle,
}

/// How an export was lifted, which is how the host has to call it.
#[derive(Clone, Debug)]
pub enum Lift {
    /// The core function answers its result.
    Sync,
    /// The core function answers through `task.return`, waiting inside its
    /// own calls to the built-ins.
    Stackful,
    /// The core function answers codes, and this callback is called with
    /// each event until it exits.
    Callback(String),
}

/// What a file a program imports turned out to hold: one core module, or a
/// component's instances in the order they are instantiated.
pub struct Loaded {
    pub instances: Vec<component::LinkedInstance>,
    /// Which of them the `import` sees.
    pub primary: usize,
}

/// Reads a `.wasm` of either layer and settles what every import is bound
/// to, with `base` the id the first instance will carry.
pub fn load(bytes: &[u8], base: u32) -> WResult<Loaded> {
    if bytes.len() >= 8 && &bytes[0..4] == b"\0asm" && bytes[6] == 1 {
        let c = component::parse_component(bytes)?;
        let linked = component::link(&c, base)?;
        return Ok(Loaded { instances: linked.instances, primary: linked.primary });
    }
    let module = parse(bytes)?;
    let binds = component::link_module(&module, base)?;
    Ok(Loaded {
        instances: vec![component::LinkedInstance { module, binds, elems_from: Vec::new(), lowers: Vec::new(), entry: None, hidden: false }],
        primary: 0,
    })
}

/// What this compiler will not build, and where it found it.
///
/// The offset is the point in the binary, because a wasm module has no lines
/// and naming the construct without saying where leaves nothing to look at.
#[derive(Debug)]
pub struct Refusal {
    pub offset: usize,
    pub what: String,
}

impl Refusal {
    pub fn at(offset: usize, what: impl Into<String>) -> Refusal {
        Refusal { offset, what: what.into() }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (at byte 0x{:x})", self.what, self.offset)
    }
}

pub type WResult<T> = Result<T, Refusal>;

// ------------------------------------------------------ the boundary types

use crate::ty::{Repr, Ty};

/// The TypeScript type of a wasm value where one crosses the boundary.
///
/// The mapping is fixed by the specification and by node's own boundary:
/// `i32`, `f32` and `f64` are a `number` and `i64` is a `bigint`. An `i32`
/// is held as an integer because that is what it is, which saves the
/// conversion each way around every call whose arguments are indices.
pub fn ts_ty(v: ValTy) -> Option<(Ty, Repr)> {
    match v {
        ValTy::I32 => Some((Ty::Num, Repr::Int)),
        ValTy::I64 => Some((Ty::BigInt, Repr::F64)),
        ValTy::F32 | ValTy::F64 => Some((Ty::Num, Repr::F64)),
        // Neither has a JavaScript value: a `v128` is not a number and a
        // reference is an index into a table this program owns. Both are
        // refused by name where an export would have to answer one.
        ValTy::V128 | ValTy::FuncRef | ValTy::ExternRef | ValTy::ExnRef => None,
    }
}

/// Where a tuple lives in the program's own layouts.
///
/// The shape its `%T.{shape}` type is declared under, the bytes an
/// allocation of it takes and the kind word its header carries, where the
/// program tags one. A multi-value export answers one, and the wasm emitter writes the
/// allocation itself rather than going through the MIR, which never sees a
/// wasm body. The layout is the main emitter's answer, so the two cannot
/// disagree about where a position is.
#[derive(Clone, Copy, Debug)]
pub struct TupleLayout {
    pub shape: u32,
    pub size: u64,
    pub kind: Option<u32>,
}

/// The program's tuple layouts, by element types; `None` for a tuple the
/// program never laid out.
pub type Tuples<'a> = &'a dyn Fn(&[Ty]) -> Option<TupleLayout>;

/// What a call to an exported function takes and answers.
pub struct ExportSig {
    pub params: Vec<Ty>,
    pub param_repr: Vec<Repr>,
    pub ret: Ty,
    pub ret_repr: Repr,
    pub ll_name: String,
}

impl Instance {
    /// The signature of an exported function, or the reason there is none.
    pub fn func_sig(&self, name: &str) -> Result<ExportSig, String> {
        let Some(Surface::Func { ty, .. }) = self.surface(name) else {
            return Err(format!("`{name}` is not a function exported by {}", self.path));
        };
        let mut params = Vec::new();
        let mut param_repr = Vec::new();
        for p in &ty.params {
            let Some((t, r)) = ts_ty(*p) else {
                return Err(format!("`{name}` takes a `{}`, which has no TypeScript type here", p.name()));
            };
            params.push(t);
            param_repr.push(r);
        }
        // More than one result is the array node's integration answers,
        // typed as the tuple it is.
        let mut results = Vec::with_capacity(ty.results.len());
        for r in &ty.results {
            let Some(x) = ts_ty(*r) else {
                return Err(format!("`{name}` answers a `{}`, which has no TypeScript type here", r.name()));
            };
            results.push(x);
        }
        let (ret, ret_repr) = match results.len() {
            0 => (Ty::Void, Repr::F64),
            1 => results.remove(0),
            _ => (Ty::tuple(results.into_iter().map(|(t, _)| t).collect()), Repr::F64),
        };
        Ok(ExportSig {
            params,
            param_repr,
            ret,
            ret_repr,
            ll_name: self.wrapper(name).unwrap_or_default(),
        })
    }

    /// The type of an export that is a value rather than a function, and the
    /// symbol that reads it.
    ///
    /// A getter rather than a global, because both of these answer something
    /// that changes: `memory.grow` replaces the buffer and a mutable global is
    /// written by the module's own code.
    pub fn value_ty(&self, name: &str) -> Result<(Ty, Repr, String), String> {
        let sym = self.wrapper(name).unwrap_or_default();
        match self.surface(name) {
            Some(Surface::Memory) => Ok((Ty::WasmMemory, Repr::F64, sym)),
            Some(Surface::Global { ty, .. }) => match ts_ty(ty) {
                Some((t, r)) => Ok((t, r, sym)),
                None => Err(format!("`{name}` is a `{}`, which has no TypeScript type here", ty.name())),
            },
            Some(Surface::Table) => {
                Err(format!("`{name}` is a table, which has no TypeScript type here"))
            }
            Some(Surface::Func { .. }) => {
                Err(format!("`{name}` is a function; call it rather than reading it"))
            }
            None => Err(format!("`{name}` is not exported by {}", self.path)),
        }
    }

    pub fn is_func(&self, name: &str) -> bool {
        matches!(self.surface(name), Some(Surface::Func { .. }))
    }
}

/// The key an exported function's signature is held under, which is global
/// across the program exactly as a source file's function keys are.
pub fn fn_key(id: u32, name: &str) -> String {
    format!("wasm{id}.{name}")
}
