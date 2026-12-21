//! One wasm module, as the LLVM functions a call to it goes to.
//!
//! Written as IR rather than through the mid-level representation for the
//! reason `src/regex/emit.rs` is: everything here is below what that
//! describes. A wasm value is an `i32`, an `i64`, a `float` or a `double` in a
//! register, a local is an `alloca` that `mem2reg` promotes, and nothing in a
//! linear memory is counted. Going through the MIR would carry every wasm
//! number as this compiler's `number`, which is an `i64` or a `double`, and
//! pay a truncation on every `i32.add` in the module.
//!
//! The stack machine does not survive translation. The operand stack is a
//! compile-time `Vec` of SSA names, so `local.get 0; local.get 1; i32.add` is
//! one `add` with two operands and no stack at run time.
//!
//! Structured control flow does not survive either. `block`, `loop` and `if`
//! open a scope with a label and a set of slots, `br n` stores into the n-th
//! enclosing scope's slots and jumps to its label, and `mem2reg` turns the
//! slots into the phi nodes the shape always was. Building phis here instead
//! would mean knowing a block's predecessors before the scope closes, which
//! one pass over a wasm body does not.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use super::*;

const PAGE: u64 = 65536;

/// The most entries a table may hold, which is node's own limit: V8 refuses
/// to instantiate a table declared larger and answers -1 to a `table.grow`
/// that would pass it, whatever the table's own maximum says.
///
/// A table's initial entries are three arrays in the module's own storage,
/// written out while compiling so an element segment costs nothing at
/// instantiation, and a grow past them moves to the heap, up to this.
const MAX_TABLE: u64 = 10_000_000;

/// What one export gives the TypeScript that imports the module.
#[derive(Clone, Debug)]
pub enum Surface {
    Func { index: u32, ty: FuncTy },
    Memory,
    Global { index: u32, ty: ValTy, mutable: bool },
    Table,
}

/// A module the loader read, and what the rest of the compiler asks of it.
#[derive(Clone, Debug)]
pub struct Instance {
    pub id: u32,
    pub module: Module,
    /// How the file was written in the `import`, for an error naming it.
    pub path: String,
    /// The file and the span of the `import` that reached it, which is where a
    /// refusal is reported: a wasm binary has no lines to point at, so the
    /// message carries the byte offset and the caret goes on the specifier.
    pub from: (u32, u32, u32),
    /// Where this module's exception tags start in the program's numbering.
    pub tag_base: u32,
    /// What each import is bound to, in the module's import order, settled
    /// by `component::link` or `link_module` where the file was read.
    pub binds: Vec<Bind>,
    /// Element segments other instances of the same component write into
    /// this one's tables.
    pub elems_from: Vec<ForeignElem>,
    /// The host functions lowered for the component this instance is the
    /// face of, and its `wasi:cli/run` where it has one.
    pub lowers: Vec<Lowering>,
    pub entry: Option<Entry>,
    /// A linking module of a component, which nothing in the program names.
    pub hidden: bool,
    /// The file whose top level instantiates this module, where one of its
    /// imports is bound to a source module: the earliest importer in module
    /// order, so that every module the imports name has run first. `None`
    /// is instantiated before the program's first statement.
    pub importer: Option<u32>,
}

impl Instance {
    /// The symbol a function of this instance is called through, following
    /// an import to what it was bound to.
    pub fn func_sym(&self, f: u32) -> String {
        let m = &self.module;
        if f < m.imported_funcs {
            return match self.bind_of(ExternKind::Func, f) {
                Some(Bind::Host(h)) => h.symbol.to_string(),
                Some(Bind::Func(sym)) => sym.clone(),
                Some(Bind::Module { .. }) => {
                    format!("ts.wasm.{}.imp{}", self.id, super::component::import_position(m, ExternKind::Func, f))
                }
                _ => format!("ts.wasm.{}.missing{f}", self.id),
            };
        }
        format!("ts.wasm.{}.f{f}", self.id)
    }

    /// The bind of the `index`-th import of `kind`.
    pub fn bind_of(&self, kind: ExternKind, index: u32) -> Option<&Bind> {
        self.binds.get(super::component::import_position(&self.module, kind, index))
    }

    /// The storage of a memory, by its index in the whole space: an
    /// imported one is the owner's.
    pub fn mem_sym(&self, k: u32) -> String {
        if k < self.module.imported_memories
            && let Some(Bind::Memory(s)) = self.bind_of(ExternKind::Memory, k)
        {
            return s.clone();
        }
        format!("ts.wasm.{}.mem{k}", self.id)
    }

    /// The same for a table: the prefix its five arrays hang off.
    pub fn table_sym(&self, k: u32) -> String {
        if k < self.module.imported_tables
            && let Some(Bind::Table(s)) = self.bind_of(ExternKind::Table, k)
        {
            return s.clone();
        }
        format!("ts.wasm.{}.t{k}", self.id)
    }

    /// What `WASI.start` calls for a component: its `run`, checked.
    pub fn run_symbol(&self) -> String {
        format!("ts.wasm.{}.run", self.id)
    }

    /// The symbol `WASI.handle` calls for a component exporting
    /// `wasi:http/handler`: the driver that takes the program's `Request`.
    pub fn handle_symbol(&self) -> String {
        format!("ts.wasm.{}.handle", self.id)
    }

    /// Whether this instance allocates memory `k`: its own, or an imported
    /// one bound to storage of its own, which is what a shared memory the
    /// host hands every thread is. A memory bound to a source module's
    /// export has the storage and not the allocation: the program made it.
    pub fn owns_memory(&self, k: u32) -> bool {
        self.mem_sym(k) == format!("ts.wasm.{}.mem{k}", self.id) && !self.memory_from_module(k)
    }

    pub fn memory_from_module(&self, k: u32) -> bool {
        k < self.module.imported_memories && matches!(self.bind_of(ExternKind::Memory, k), Some(Bind::Module { .. }))
    }

    /// The thunk that hands a memory a source module exported to this
    /// instance's storage.
    pub fn bindmem_symbol(&self, k: u32) -> String {
        format!("ts.wasm.{}.bindmem{k}", self.id)
    }

    /// A module built for the threaded triple: one with a shared memory.
    pub fn is_threaded(&self) -> bool {
        (0..self.module.total_memories()).any(|k| self.module.memory_at(k).is_some_and(|l| l.shared))
    }

    /// The thunk `wasi.thread-spawn` is bound to, where the module imports
    /// it.
    pub fn spawn_symbol(&self) -> Option<String> {
        let sym = format!("ts.wasm.{}.spawn", self.id);
        self.binds.iter().any(|b| matches!(b, Bind::Func(s) if *s == sym)).then_some(sym)
    }

    pub fn surface(&self, name: &str) -> Option<Surface> {
        let e = self.module.export(name)?;
        Some(match e.kind {
            ExternKind::Func => {
                Surface::Func { index: e.index, ty: self.module.func_ty(e.index)?.clone() }
            }
            ExternKind::Memory => Surface::Memory,
            ExternKind::Global => {
                let (ty, mutable) = self.module.global_ty(e.index)?;
                Surface::Global { index: e.index, ty, mutable }
            }
            ExternKind::Table => Surface::Table,
        })
    }

    /// The symbol a call to this export goes to.
    pub fn wrapper(&self, name: &str) -> Option<String> {
        let k = self.module.exports.iter().position(|e| e.name == name)?;
        Some(format!("ts.wasm.{}.x{k}", self.id))
    }

    /// A tag's number across the whole program.
    ///
    /// Two modules that each declare a tag zero declare two tags, and the
    /// unwinder carries one number, so the module's own index is biased by
    /// where the module sits. Nothing else sees every module at once.
    pub fn tag_id(&self, tag: u32) -> u32 {
        self.tag_base + tag
    }

    pub fn init_symbol(&self) -> String {
        format!("ts.wasm.{}.init", self.id)
    }

    pub fn memory_symbol(&self) -> String {
        format!("ts.wasm.{}.mem", self.id)
    }

    pub fn global_symbol(&self, index: u32) -> String {
        if index < self.module.imported_globals
            && let Some(Bind::Global(s)) = self.bind_of(ExternKind::Global, index)
        {
            return s.clone();
        }
        format!("ts.wasm.{}.g{index}", self.id)
    }
}

/// What one module compiles to, and what the emitter around it has to know.
pub struct Emitted {
    pub ir: String,
    /// Wrappers a `Callee::Static` may reach that can throw a trap, so the
    /// unwinding fixpoint has them as seeds. Being wrong the permissive way
    /// deletes the landing pad a `try` around a wasm call needs.
    pub unwinding: Vec<String>,
    pub rt_used: BTreeSet<&'static str>,
    pub intrinsics: BTreeSet<String>,
    /// Whether anything here needs the unwind-table attribute group.
    pub unwinds: bool,
    /// Whether any body has a landing pad, so the module has to declare the
    /// personality routine that selects one.
    pub personality: bool,
}

impl Emitted {
    /// The empty one a program with no wasm in it has, and the accumulator the
    /// modules of a program that does are folded into.
    pub fn empty() -> Emitted {
        Emitted::new()
    }

    /// One more module's output, added to what is already there.
    pub fn absorb(&mut self, other: Emitted) {
        self.ir.push_str(&other.ir);
        self.unwinding.extend(other.unwinding);
        self.rt_used.extend(other.rt_used);
        self.intrinsics.extend(other.intrinsics);
        self.unwinds |= other.unwinds;
        self.personality |= other.personality;
    }

    fn new() -> Emitted {
        Emitted {
            ir: String::new(),
            unwinding: Vec::new(),
            rt_used: BTreeSet::new(),
            intrinsics: BTreeSet::new(),
            unwinds: false,
            personality: false,
        }
    }
}

/// The trap messages, which are node's own words. A program catches a trap
/// with an ordinary `try` and prints what it says, so these are observable and
/// the reference for them is the engine rather than taste.
const TRAPS: &[(&str, &str)] = &[
    ("unreachable", "unreachable"),
    ("oob", "memory access out of bounds"),
    ("divzero", "divide by zero"),
    ("divrange", "divide result unrepresentable"),
    ("badconv", "float unrepresentable in integer range"),
    ("tableoob", "table index is out of bounds"),
    ("elemoob", "element segment out of bounds"),
    ("nullfn", "null function"),
    ("sig", "function signature mismatch"),
    ("uninit", "uninitialized element"),
    ("unaligned", "operation does not support unaligned accesses"),
];

/// The message constants and the layouts, written once for a program however
/// many wasm modules it names.
pub fn preamble() -> String {
    let mut s = String::new();
    s.push_str("\n; --- WebAssembly ---\n");
    for (slug, text) in TRAPS {
        let _ = writeln!(
            s,
            "@ts.wasm.msg.{slug} = private unnamed_addr constant [{} x i8] c\"{}\\00\"",
            text.len() + 1,
            text
        );
    }
    s
}

// ------------------------------------------------------------- compiling

/// What a function import bound to a source module resolves to: the key
/// the module's export is declared under and its signature.
pub type Resolve<'a> = &'a dyn Fn(u32, &str) -> Option<(String, crate::infer::FnSig)>;

/// A table's initial entries as the storage section writes them: the
/// symbol, the function number and the type word of each filled slot.
struct InitialTable {
    k: u32,
    min: u64,
    entries: Vec<Option<(String, i64, u32)>>,
    filled: bool,
}

/// The function types every module of a program has named, numbered once.
///
/// A `call_indirect` compares the entry's type number against its own, and
/// an entry another instance of a component wrote carries that instance's
/// number, so one numbering has to hold across a program: wasm's type
/// equality is structural, and this is the structure in the order it was
/// first met.
#[derive(Default)]
pub struct TypeIds {
    types: Vec<FuncTy>,
}

impl TypeIds {
    pub fn id(&mut self, ty: &FuncTy) -> u32 {
        if let Some(i) = self.types.iter().position(|t| t == ty) {
            return i as u32;
        }
        self.types.push(ty.clone());
        self.types.len() as u32 - 1
    }
}

pub fn module_ir(
    inst: &Instance,
    tags: (&str, &str),
    resolve: Resolve<'_>,
    tuples: Tuples<'_>,
    ids: &mut TypeIds,
) -> WResult<Emitted> {
    let m = &inst.module;
    let mut e = Emitted::new();

    let canon: Vec<u32> = m.types.iter().map(|t| ids.id(t)).collect();

    let mut ir = String::new();
    let _ = writeln!(ir, "\n; {}", inst.path);
    storage(inst, &canon, ids, &mut ir)?;

    for k in 0..m.funcs.len() {
        let index = m.imported_funcs + k as u32;
        let g = Gen::new(inst, &canon, index, tags)?;
        ir.push_str(&g.function(&mut e)?);
    }

    ir.push_str(&init_fn(inst, &mut e)?);
    for k in 0..m.exports.len() {
        ir.push_str(&wrapper(inst, k, tuples, &mut e)?);
    }
    ir.push_str(&super::component::lowering_ir(inst, &mut e));
    ir.push_str(&threads_ir(inst, &mut e)?);
    ir.push_str(&imports_ir(inst, &mut e, resolve)?);

    e.ir = ir;
    Ok(e)
}

/// The memory's initial and maximum size in pages.
pub fn mem_pages(m: &Module, index: u32) -> Option<(u64, u64)> {
    let l = m.memory_at(index)?;
    // No declared maximum is the whole 32-bit space. Nothing is committed for
    // it: the buffer is allocated at its current size and `grow` transfers
    // into a larger one, which is what node does too.
    // No declared maximum is the whole address space. Nothing is committed for
    // it: the buffer is allocated at its current size and `grow` transfers
    // into a larger one, which is what node does too.
    let ceiling = if l.index64 { u64::MAX / PAGE } else { 0x1_0000 };
    let max = l.max.unwrap_or(ceiling);
    Some((l.min, max.max(l.min)))
}

fn storage(inst: &Instance, canon: &[u32], ids: &mut TypeIds, ir: &mut String) -> WResult<()> {
    let m = &inst.module;
    let id = inst.id;
    for k in 0..m.total_memories() {
        if inst.owns_memory(k) || inst.memory_from_module(k) {
            let _ = writeln!(ir, "@ts.wasm.{id}.mem{k} = internal global ptr null");
        }
    }
    // A threaded module's globals are each thread's own, as the proposal
    // gives every instance its own: the second thread runs a second
    // instance over the same memory, and `wasi_thread_start` writes its
    // stack pointer into a global the first must not see.
    let tls = if inst.is_threaded() { "thread_local(localexec) " } else { "" };
    for (k, g) in m.globals.iter().enumerate() {
        let index = m.imported_globals + k as u32;
        let init = match g.init {
            ConstExpr::I32(v) => format!("{v}"),
            ConstExpr::I64(v) => format!("{v}"),
            ConstExpr::F32(b) => float_const(u64::from(b), true),
            ConstExpr::F64(b) => float_const(b, false),
            ConstExpr::NullRef => "-1".to_string(),
            ConstExpr::FuncRef(f) => format!("{f}"),
            // A `global.get` in an initialiser may only name an imported
            // global, whose value is copied over at instantiation, once the
            // instance that owns it has been started.
            ConstExpr::Global(_) => {
                if matches!(g.ty, ValTy::F32 | ValTy::F64) { "0.0".to_string() } else { "0".to_string() }
            }
        };
        let _ = writeln!(ir, "@ts.wasm.{id}.g{index} = internal {tls}global {} {init}", g.ty.ll());
    }

    // Every function's canonical type and address, and after the module's
    // own the functions other instances of a component put in its tables,
    // numbered on from the end. A `funcref` value is a number in that space,
    // so `ref.func` allocates nothing, a table entry is three words this
    // already knows, and an entry read out of a table and written back is
    // the same entry wherever it came from.
    let total = m.total_funcs();
    let mut foreign: Vec<(String, FuncTy)> = Vec::new();
    let mut foreign_index = |sym: &str, ty: &FuncTy| -> u32 {
        let at = match foreign.iter().position(|(s, t)| s == sym && t == ty) {
            Some(i) => i,
            None => {
                foreign.push((sym.to_string(), ty.clone()));
                foreign.len() - 1
            }
        };
        total + at as u32
    };
    let mut tables: Vec<InitialTable> = Vec::new();
    for (own, (_, l)) in m.tables.iter().enumerate() {
        let k = m.imported_tables + own as u32;
        if l.min > MAX_TABLE {
            return Err(Refusal::at(
                0,
                format!("a table of {} entries, past the {MAX_TABLE} node allows a table", l.min),
            ));
        }
        // What the element segments put there, worked out here rather than at
        // instantiation: every offset is a constant and every entry is a
        // function index, so the three arrays are known before the program
        // runs and cost nothing when it does.
        let n = l.min as usize;
        let mut entries: Vec<Option<(String, i64, u32)>> = vec![None; n.max(1)];
        let mut filled = false;
        for e in &m.elems {
            if e.table != k {
                continue;
            }
            let Some(ConstExpr::I32(at)) = e.offset else { continue };
            let at = at as i64;
            if at < 0 || at as usize + e.funcs.len() > n {
                return Err(Refusal::at(
                    0,
                    format!("an element segment filling {}..{} of a table of {n}", at, at as usize + e.funcs.len()),
                ));
            }
            for (j, f) in e.funcs.iter().enumerate() {
                entries[at as usize + j] =
                    if *f == u32::MAX { None } else { Some((inst.func_sym(*f), i64::from(*f), canonical_of(m, canon, *f) + 1)) };
                filled = true;
            }
        }
        for e in &inst.elems_from {
            if e.table != k {
                continue;
            }
            if e.offset < 0 || e.offset as usize + e.entries.len() > n {
                return Err(Refusal::at(
                    0,
                    format!("an element segment filling {}..{} of a table of {n}", e.offset, e.offset as usize + e.entries.len()),
                ));
            }
            for (j, f) in e.entries.iter().enumerate() {
                entries[e.offset as usize + j] =
                    f.as_ref().map(|(sym, ty)| (sym.clone(), i64::from(foreign_index(sym, ty)), ids.id(ty) + 1));
                filled = true;
            }
        }
        tables.push(InitialTable { k, min: l.min, entries, filled });
    }
    let extra = foreign.len() as u32;
    if total + extra > 0 && (!m.elems.is_empty() || uses_funcrefs(m) || extra > 0) {
        let mut tys: Vec<String> = (0..total).map(|f| format!("i32 {}", canonical_of(m, canon, f))).collect();
        let mut ptrs: Vec<String> = (0..total).map(|f| format!("ptr @{}", inst.func_sym(f))).collect();
        for (sym, ty) in &foreign {
            tys.push(format!("i32 {}", ids.id(ty)));
            ptrs.push(format!("ptr @{sym}"));
        }
        let all = total + extra;
        let _ = writeln!(ir, "@ts.wasm.{id}.ftype = internal unnamed_addr constant [{all} x i32] [{}]", tys.join(", "));
        let _ = writeln!(ir, "@ts.wasm.{id}.fptr = internal unnamed_addr constant [{all} x ptr] [{}]", ptrs.join(", "));
    }

    // The initial entries in the module's own storage, and the table over
    // them: a `%TsWasmTable` whose arrays point here until a grow moves them.
    for InitialTable { k, min, entries, filled } in tables {
        let room = entries.len();
        if filled {
            let idx: Vec<String> = entries
                .iter()
                .map(|e| format!("i32 {}", e.as_ref().map_or(-1i64, |x| x.1)))
                .collect();
            let tys: Vec<String> = entries
                .iter()
                .map(|e| format!("i32 {}", e.as_ref().map_or(0, |x| x.2)))
                .collect();
            let fps: Vec<String> = entries
                .iter()
                .map(|e| match e {
                    Some((sym, _, _)) => format!("ptr @{sym}"),
                    None => "ptr null".to_string(),
                })
                .collect();
            let _ = writeln!(ir, "@ts.wasm.{id}.t{k}.idx0 = internal global [{room} x i32] [{}]", idx.join(", "));
            let _ = writeln!(ir, "@ts.wasm.{id}.t{k}.ty0 = internal global [{room} x i32] [{}]", tys.join(", "));
            let _ = writeln!(ir, "@ts.wasm.{id}.t{k}.fp0 = internal global [{room} x ptr] [{}]", fps.join(", "));
        } else {
            let _ = writeln!(ir, "@ts.wasm.{id}.t{k}.idx0 = internal global [{room} x i32] zeroinitializer");
            let _ = writeln!(ir, "@ts.wasm.{id}.t{k}.ty0 = internal global [{room} x i32] zeroinitializer");
            let _ = writeln!(ir, "@ts.wasm.{id}.t{k}.fp0 = internal global [{room} x ptr] zeroinitializer");
        }
        let _ = writeln!(
            ir,
            "@ts.wasm.{id}.t{k} = internal global %TsWasmTable {{ ptr @ts.wasm.{id}.t{k}.idx0, ptr @ts.wasm.{id}.t{k}.ty0, ptr @ts.wasm.{id}.t{k}.fp0, i64 {min}, i64 {room}, i32 0 }}"
        );
    }

    // A global export is the value it held when the module finished
    // instantiating, not a window onto the module's own storage. That is
    // node's ESM integration: a program that reads one after the module has
    // written to it sees what it saw at the start.
    for (k, e) in m.exports.iter().enumerate() {
        if e.kind != ExternKind::Global {
            continue;
        }
        let Some((ty, _)) = m.global_ty(e.index) else { continue };
        let zero = if matches!(ty, ValTy::F32 | ValTy::F64) { "0.0" } else { "zeroinitializer" };
        let _ = writeln!(ir, "@ts.wasm.{id}.gs{k} = internal global {} {zero}", ty.ll());
    }

    for (k, d) in m.datas.iter().enumerate() {
        if !d.bytes.is_empty() {
            let _ = writeln!(
                ir,
                "@ts.wasm.{id}.d{k} = private unnamed_addr constant [{} x i8] c\"{}\"",
                d.bytes.len(),
                escape(&d.bytes)
            );
        }
        // An active segment is copied at instantiation and then behaves as
        // dropped, which is what the specification says it is: `memory.init`
        // over one traps rather than copying it a second time.
        let live = if d.offset.is_none() { d.bytes.len() } else { 0 };
        let _ = writeln!(ir, "@ts.wasm.{id}.dl{k} = internal global i64 {live}");
    }

    // The same for an element segment: the entries `table.init` copies from,
    // as function numbers, and how many of them are still there, which
    // `elem.drop` sets to zero. An active or declarative segment is dropped
    // at instantiation and holds nothing a `table.init` may read.
    for (k, e) in m.elems.iter().enumerate() {
        if e.passive && !e.funcs.is_empty() {
            let list: Vec<String> =
                e.funcs.iter().map(|f| format!("i32 {}", if *f == u32::MAX { -1 } else { i64::from(*f) })).collect();
            let _ = writeln!(
                ir,
                "@ts.wasm.{id}.e{k} = private unnamed_addr constant [{} x i32] [{}]",
                e.funcs.len(),
                list.join(", ")
            );
        }
        let live = if e.passive { e.funcs.len() } else { 0 };
        let _ = writeln!(ir, "@ts.wasm.{id}.el{k} = internal global i64 {live}");
    }
    Ok(())
}

pub(super) fn uses_funcrefs(m: &Module) -> bool {
    m.code.iter().any(|c| {
        c.body.iter().any(|i| {
            matches!(
                i,
                Instr::RefFunc(_)
                    | Instr::TableSet(_)
                    | Instr::TableGrow(_)
                    | Instr::TableFill(_)
                    | Instr::TableInit { .. }
            )
        })
    })
}

/// The program-wide type id of a function, by its index in the whole space.
fn canonical_of(m: &Module, canon: &[u32], f: u32) -> u32 {
    m.func_type_index(f).and_then(|t| canon.get(t as usize)).copied().unwrap_or(0)
}

fn escape(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if b.is_ascii_graphic() && b != b'"' && b != b'\\' {
            out.push(b as char);
        } else {
            let _ = write!(out, "\\{b:02X}");
        }
    }
    out
}

/// LLVM writes a float constant as the bit pattern of the double it widens to.
/// That is exact for every finite `f32` and keeps the payload of a NaN, which
/// the specification does not pin and an engine does not either.
fn float_const(bits: u64, single: bool) -> String {
    if single {
        let f = f32::from_bits(bits as u32);
        if f.is_nan() {
            // A double whose low bits are zero is what LLVM accepts for a
            // `float`, and the widening of a quiet NaN is one.
            return format!("0x{:016X}", f64::from(f).to_bits());
        }
        return format!("0x{:016X}", f64::from(f).to_bits());
    }
    format!("0x{bits:016X}")
}

// ------------------------------------------------------------- one body

/// A value on the compile-time operand stack.
#[derive(Clone, Debug)]
pub(super) struct Val {
    pub(super) v: String,
    pub(super) t: ValTy,
    /// A value the polymorphic stack supplied after an `unreachable` or a
    /// branch: it has whatever type the instruction reading it wants, and
    /// nothing is ever emitted for it, because nothing reaches the code that
    /// would.
    pub(super) bottom: bool,
}

impl Val {
    fn bottom(t: ValTy) -> Val {
        Val { v: "poison".to_string(), t, bottom: true }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Kind {
    Block,
    Loop,
    If,
    /// A `try_table`, by its clause list and the pad its body unwinds to.
    Try(u32, String),
}

/// One open `block`, `loop` or `if`, and the function's own scope.
#[derive(Clone)]
pub(super) struct Frame {
    kind: Kind,
    /// Where a `br` to this depth goes, and the slots it writes on the way.
    br_label: String,
    br_slots: Vec<String>,
    br_tys: Vec<ValTy>,
    /// Where falling off the end of the scope goes.
    end_label: String,
    end_slots: Vec<String>,
    end_tys: Vec<ValTy>,
    /// The `else` half of an `if`, and the values both halves start with.
    else_label: String,
    entry_params: Vec<Val>,
    saw_else: bool,
    height: usize,
    /// Opened where control could reach it. A scope opened in unreachable code
    /// is never resurrected: nothing branches into it, so its end has no
    /// predecessor and what follows it is unreachable too.
    live: bool,
}

pub(super) struct Gen<'a> {
    pub(super) inst: &'a Instance,
    pub(super) m: &'a Module,
    pub(super) canon: &'a [u32],
    pub(super) index: u32,
    pub(super) ty: FuncTy,
    pub(super) code: &'a Code,
    pub(super) out: String,
    pub(super) allocas: String,
    pub(super) tmp: u32,
    pub(super) lbl: u32,
    pub(super) stack: Vec<Val>,
    pub(super) frames: Vec<Frame>,
    pub(super) reachable: bool,
    pub(super) locals: Vec<(String, ValTy)>,
    pub(super) traps: BTreeSet<&'static str>,
    /// Slots free for reuse, by LLVM type. A scope's slots go back when it
    /// closes, so nesting costs slots and a long function does not.
    pub(super) free: BTreeMap<&'static str, Vec<String>>,
    pub(super) slot_n: u32,
    pub(super) rt: BTreeSet<&'static str>,
    pub(super) intr: BTreeSet<String>,
    /// Instructions that belong in the entry block after the allocas: the one
    /// read of the memory's bytes and length a function that cannot move them
    /// needs.
    pub(super) prologue: String,
    /// Nothing in this body can replace the buffer, so its length and its data
    /// pointer are read once rather than at every access.
    ///
    /// Only `memory.grow` and a call can: a grow transfers into a new buffer,
    /// and a call may reach one, or may reach TypeScript through an import and
    /// be handed a `transfer`. Without this the header loads sit inside every
    /// loop, because LLVM cannot prove a store *into* the memory does not land
    /// on the header describing it.
    pub(super) stable_mem: bool,
    /// The bytes and the length of each memory, read once where nothing here
    /// can replace them.
    pub(super) cached: BTreeMap<u32, (String, String)>,
    /// The alias sets, which the emitter around this owns: the bytes share one
    /// with every typed array, because that is what a program reaches them
    /// with, and the header has one of its own.
    pub(super) tbaa_mem: String,
    pub(super) tbaa_hdr: String,
    /// The `try_table`s open here, innermost last. Every call inside one is an
    /// `invoke` to its pad, which is what lets a handler run at all.
    pub(super) pads: Vec<String>,
    /// Where a `catch_ref` keeps the exception it took, so the frame can drop
    /// it on the way out unless a `throw_ref` took it back. wasm has no way to
    /// release an `exnref`, so the frame is the only scope there is.
    pub(super) held: Option<String>,
    /// The function has a pad, so it needs a personality and cannot claim
    /// `nounwind`.
    pub(super) has_pads: bool,
    /// Whether the instruction being translated can be reached, which is
    /// what `line` and `open` look at: unreachable code is walked for its
    /// checks and nothing of it is written.
    pub(super) emitting: bool,
}

impl<'a> Gen<'a> {
    fn new(
        inst: &'a Instance,
        canon: &'a [u32],
        index: u32,
        tags: (&str, &str),
    ) -> WResult<Gen<'a>> {
        let m = &inst.module;
        let k = (index - m.imported_funcs) as usize;
        let ty = m.func_ty(index).cloned().unwrap_or_default();
        let code = &m.code[k];
        Ok(Gen {
            inst,
            m,
            canon,
            index,
            ty,
            code,
            out: String::new(),
            allocas: String::new(),
            tmp: 0,
            lbl: 0,
            stack: Vec::new(),
            frames: Vec::new(),
            reachable: true,
            locals: Vec::new(),
            traps: BTreeSet::new(),
            free: BTreeMap::new(),
            slot_n: 0,
            rt: BTreeSet::new(),
            intr: BTreeSet::new(),
            prologue: String::new(),
            stable_mem: !code.body.iter().any(|i| {
                matches!(
                    i,
                    Instr::Call(_)
                        | Instr::CallIndirect { .. }
                        | Instr::MemoryGrow(_)
                        | Instr::AtomicWait(..)
                        | Instr::AtomicNotify(_)
                )
            }),
            cached: BTreeMap::new(),
            tbaa_mem: tags.0.to_string(),
            tbaa_hdr: tags.1.to_string(),
            pads: Vec::new(),
            held: None,
            has_pads: false,
            emitting: true,
        })
    }

    pub(super) fn t(&mut self) -> String {
        self.tmp += 1;
        format!("%t{}", self.tmp)
    }

    fn label(&mut self, tag: &str) -> String {
        self.lbl += 1;
        format!("{tag}{}", self.lbl)
    }

    /// A line of the body. Nothing is written while control cannot reach
    /// the instruction being translated: such code is still walked, because
    /// the specification validates it, so every check below still runs over
    /// it, and what it would have emitted is dropped.
    pub(super) fn line(&mut self, s: impl AsRef<str>) {
        if !self.emitting {
            return;
        }
        let _ = writeln!(self.out, "  {}", s.as_ref());
    }

    fn open(&mut self, l: &str) {
        if !self.emitting {
            return;
        }
        let _ = writeln!(self.out, "{l}:");
    }

    pub(super) fn slot(&mut self, ll: &'static str) -> String {
        if let Some(s) = self.free.get_mut(ll).and_then(Vec::pop) {
            return s;
        }
        self.slot_n += 1;
        let name = format!("%s{}", self.slot_n);
        let _ = writeln!(self.allocas, "  {name} = alloca {ll}");
        name
    }

    fn slots_for(&mut self, tys: &[ValTy]) -> Vec<String> {
        tys.iter().map(|t| self.slot(t.ll())).collect()
    }

    fn release(&mut self, slots: &[String], tys: &[ValTy]) {
        for (s, t) in slots.iter().zip(tys) {
            self.free.entry(t.ll()).or_default().push(s.clone());
        }
    }

    pub(super) fn push(&mut self, v: String, t: ValTy) {
        self.stack.push(Val { v, t, bottom: false });
    }

    /// The top of the operand stack, which an instruction may read down to
    /// the height its innermost scope started at and no further. Below that,
    /// where control cannot reach, the stack is polymorphic and answers a
    /// value of whatever type is asked for; where it can, the module is
    /// invalid and is refused.
    pub(super) fn pop(&mut self) -> WResult<Val> {
        let floor = self.frames.last().map_or(0, |f| f.height);
        if self.stack.len() > floor {
            return Ok(self.stack.pop().unwrap_or_else(|| Val::bottom(ValTy::I32)));
        }
        if !self.reachable {
            return Ok(Val::bottom(ValTy::I32));
        }
        Err(Refusal::at(self.code.offset, "an instruction reading past the values its block has"))
    }

    /// Two values of one type, which a bottom takes from the other.
    pub(super) fn pop2(&mut self) -> WResult<(Val, Val)> {
        let mut b = self.pop()?;
        let mut a = self.pop()?;
        if a.bottom && !b.bottom {
            a = Val::bottom(b.t);
        }
        if b.bottom && !a.bottom {
            b = Val::bottom(a.t);
        }
        Ok((a, b))
    }

    /// A value off the stack, where the instruction says what type it wants.
    ///
    /// What it catches is a module whose operand types do not line up, which
    /// would otherwise be translated into IR that names an `i64` where an
    /// `i32` is and miscompiles. An engine refuses such a module; so does
    /// this, in unreachable code as well, since the specification types that
    /// too.
    pub(super) fn pop_t(&mut self, want: ValTy) -> WResult<Val> {
        let v = self.pop()?;
        if v.bottom {
            return Ok(Val::bottom(want));
        }
        self.want(want, v.t)?;
        Ok(v)
    }

    /// The top `tys.len()` values, typed, left where they are: what a
    /// conditional branch carries and keeps.
    fn peek(&mut self, tys: &[ValTy]) -> WResult<Vec<Val>> {
        let mut vals = Vec::with_capacity(tys.len());
        for t in tys.iter().rev() {
            vals.push(self.pop_t(*t)?);
        }
        vals.reverse();
        for v in &vals {
            self.stack.push(v.clone());
        }
        Ok(vals)
    }

    /// The rest of the scope cannot run. What the stack holds above the
    /// scope's floor is discarded, as the specification's validation
    /// discards it: `(block (i32.const 1) (br 0))` is valid, the value being
    /// on the stack the branch leaves behind, and wasm-opt writes it. What
    /// is read from here on is a bottom, and what is pushed still counts.
    fn unreachable_from_here(&mut self) {
        self.reachable = false;
        let floor = self.frames.last().map_or(0, |f| f.height);
        self.stack.truncate(floor);
    }

    /// Nothing may be left on the stack above where a scope started once
    /// its results are taken, which is what makes a block's height the
    /// height every branch into it agrees on.
    fn settled(&self, height: usize) -> WResult<()> {
        if self.stack.len() == height {
            return Ok(());
        }
        Err(Refusal::at(
            self.code.offset,
            format!("{} value(s) left on the stack at the end of a block", self.stack.len() - height),
        ))
    }

    pub(super) fn want(&self, want: ValTy, got: ValTy) -> WResult<()> {
        // A reference is an index into a table here, so the two kinds are one
        // machine value and a table may hold either.
        let same = want == got || (want.is_ref() && got.is_ref());
        if same {
            return Ok(());
        }
        Err(Refusal::at(
            self.code.offset,
            format!(
                "an instruction wanting a `{}` where the stack has a `{}`",
                want.name(),
                got.name()
            ),
        ))
    }

    pub(super) fn pop2_t(&mut self, want: ValTy) -> WResult<(Val, Val)> {
        let b = self.pop_t(want)?;
        let a = self.pop_t(want)?;
        Ok((a, b))
    }

    fn trap_to(&mut self, slug: &'static str) -> String {
        self.traps.insert(slug);
        format!("wtrap.{slug}")
    }

    /// Branch to a trap when `cond` holds, and carry on where it does not.
    pub(super) fn guard(&mut self, cond: &str, slug: &'static str) {
        let t = self.trap_to(slug);
        let ok = self.label("ok");
        let md_cold = crate::mir::MD_COLD;
        self.line(format!("br i1 {cond}, label %{t}, label %{ok}, !prof !{md_cold}"));
        self.open(&ok);
    }

    fn block_ty(&self, b: BlockTy) -> WResult<(Vec<ValTy>, Vec<ValTy>)> {
        Ok(match b {
            BlockTy::Empty => (Vec::new(), Vec::new()),
            BlockTy::Value(v) => (Vec::new(), vec![v]),
            BlockTy::Func(i) => {
                let t = self.m.types.get(i as usize).ok_or_else(|| {
                    Refusal::at(self.code.offset, format!("a block naming type {i}, which the module does not have"))
                })?;
                (t.params.clone(), t.results.clone())
            }
        })
    }
}

/// The LLVM return type of a wasm result list. Multi-value answers a literal
/// struct, which is what LLVM's own multiple-return is.
fn ret_ll(results: &[ValTy]) -> String {
    match results.len() {
        0 => "void".to_string(),
        1 => results[0].ll().to_string(),
        _ => format!("{{ {} }}", results.iter().map(|t| t.ll()).collect::<Vec<_>>().join(", ")),
    }
}

impl Gen<'_> {
    fn function(mut self, e: &mut Emitted) -> WResult<String> {
        let id = self.inst.id;
        let sym = format!("ts.wasm.{id}.f{}", self.index);
        let ty = self.ty.clone();

        let mut params = Vec::new();
        for (i, p) in ty.params.iter().enumerate() {
            let name = format!("%L{i}");
            let _ = writeln!(self.allocas, "  {name} = alloca {}", p.ll());
            let _ = writeln!(self.allocas, "  store {} %p{i}, ptr {name}", p.ll());
            params.push(format!("{} %p{i}", p.ll()));
            self.locals.push((name, *p));
        }
        for (k, l) in self.code.locals.clone().iter().enumerate() {
            let name = format!("%L{}", ty.params.len() + k);
            let zero = match l {
                ValTy::F32 | ValTy::F64 => "0.0",
                ValTy::V128 => "zeroinitializer",
                // A local of exception reference type, which a module built
                // by LLVM keeps for a `throw_ref` past its own cleanup.
                ValTy::ExnRef => "null",
                _ => "0",
            };
            let _ = writeln!(self.allocas, "  {name} = alloca {}", l.ll());
            let _ = writeln!(self.allocas, "  store {} {zero}, ptr {name}", l.ll());
            self.locals.push((name, *l));
        }

        let exit = self.label("exit");
        let ret_slots = self.slots_for(&ty.results);
        self.frames.push(Frame {
            kind: Kind::Block,
            br_label: exit.clone(),
            br_slots: ret_slots.clone(),
            br_tys: ty.results.clone(),
            end_label: exit,
            end_slots: ret_slots,
            end_tys: ty.results.clone(),
            else_label: String::new(),
            entry_params: Vec::new(),
            saw_else: false,
            height: 0,
            live: true,
        });

        let body = self.code.body.clone();
        let start = self.label("b");
        self.line(format!("br label %{start}"));
        self.open(&start);
        for i in &body {
            self.step(i)?;
        }
        if !self.frames.is_empty() {
            return Err(Refusal::at(self.code.offset, "a function body whose scopes are not all closed"));
        }

        // Whatever a `catch_ref` took and no `throw_ref` gave back. Releasing
        // a null pointer is a no-op, so the frames that caught nothing pay a
        // load and a call that the optimiser removes.
        if let Some(slot) = self.held.clone() {
            self.rt.insert("ts_wasm_exn_drop");
            let h = self.t();
            self.line(format!("{h} = load ptr, ptr {slot}"));
            self.line(format!("call void @ts_wasm_exn_drop(ptr {h})"));
        }

        // The last `end` opened the exit block and put the results on the
        // stack, so what is left is the return itself.
        let rt = ret_ll(&ty.results);
        match ty.results.len() {
            0 => self.line("ret void"),
            1 => {
                let v = self.pop()?;
                self.line(format!("ret {} {}", v.t.ll(), v.v));
            }
            n => {
                let mut vals = Vec::new();
                for _ in 0..n {
                    vals.push(self.pop()?);
                }
                vals.reverse();
                let mut acc = "poison".to_string();
                for (k, v) in vals.iter().enumerate() {
                    let t = self.t();
                    self.line(format!("{t} = insertvalue {rt} {acc}, {} {}, {k}", v.t.ll(), v.v));
                    acc = t;
                }
                self.line(format!("ret {rt} {acc}"));
            }
        }

        for slug in self.traps.clone() {
            self.open(&format!("wtrap.{slug}"));
            self.line(format!("call void @ts_wasm_trap(ptr @ts.wasm.msg.{slug})"));
            self.line("unreachable");
        }

        let unwinds = !self.traps.is_empty() || self.calls_out() || self.has_pads;
        e.rt_used.extend(self.rt.iter().copied());
        if !self.traps.is_empty() {
            e.rt_used.insert("ts_wasm_trap");
        }
        e.intrinsics.extend(self.intr.iter().cloned());
        e.unwinds |= unwinds;

        // A wasm loop with no exit is a legal program that has to keep
        // looping, so these carry `nounwind` where they can and never
        // `mustprogress`, which would let the optimiser delete one.
        let attrs = if unwinds { "#3" } else { "#2" };
        // A frame with a landing pad in it needs the personality routine that
        // selects one, which is the same one every TypeScript body uses.
        let eh = if self.has_pads { " personality ptr @tsi_personality" } else { "" };
        e.personality |= self.has_pads;
        let mut out = String::new();
        let _ = writeln!(out, "\ndefine internal {rt} @{sym}({}) {attrs}{eh} {{", params.join(", "));
        let _ = writeln!(out, "entry:");
        out.push_str(&self.allocas);
        out.push_str(&self.prologue);
        out.push_str(&self.out);
        let _ = writeln!(out, "}}");
        Ok(out)
    }

    /// Whether this body can reach something that throws. A call reaches
    /// another function, whose traps are this one's, and a tail call is a
    /// call; `memory.grow` allocates; a `throw` raises outright. A body
    /// missing from this list keeps `nounwind`, and LLVM then deletes the
    /// landing pad of every `try_table` above it: a module built by LLVM
    /// with tail calls on reached its `throw` through a `return_call` and
    /// nothing caught it.
    fn calls_out(&self) -> bool {
        self.code.body.iter().any(|i| {
            matches!(
                i,
                Instr::Call(_)
                    | Instr::CallIndirect { .. }
                    | Instr::ReturnCall(_)
                    | Instr::ReturnCallIndirect { .. }
                    | Instr::MemoryGrow(_)
                    | Instr::Throw(_)
                    | Instr::ThrowRef
                    | Instr::AtomicWait(..)
                    | Instr::AtomicNotify(_)
                    | Instr::AtomicLoad(..)
                    | Instr::AtomicStore(..)
                    | Instr::AtomicRmw { .. }
            )
        })
    }

    // -------------------------------------------------------- one instruction

    fn step(&mut self, i: &Instr) -> WResult<()> {
        self.emitting = self.reachable;
        match *i {
            Instr::Unreachable => {
                let t = self.trap_to("unreachable");
                self.line(format!("br label %{t}"));
                self.unreachable_from_here();
            }
            Instr::Nop => {}
            Instr::Block(bt) => self.begin_block(bt)?,
            Instr::Loop(bt) => self.begin_loop(bt)?,
            Instr::If(bt) => self.begin_if(bt)?,
            Instr::Else => self.do_else()?,
            Instr::End => self.do_end()?,
            Instr::Br(d) => {
                self.branch(d)?;
                self.unreachable_from_here();
            }
            Instr::BrIf(d) => self.branch_if(d)?,
            Instr::BrTable(k) => {
                self.branch_table(k)?;
                self.unreachable_from_here();
            }
            Instr::Return => {
                let d = self.frames.len() as u32 - 1;
                self.branch(d)?;
                self.unreachable_from_here();
            }
            Instr::Call(f) => self.call(f)?,
            Instr::CallIndirect { ty, table } => self.call_indirect(ty, table)?,
            Instr::ReturnCall(f) => {
                self.call_tail(Some(f), 0, 0)?;
                self.unreachable_from_here();
            }
            Instr::ReturnCallIndirect { ty, table } => {
                self.call_tail(None, ty, table)?;
                self.unreachable_from_here();
            }
            Instr::Drop => {
                self.pop()?;
            }
            Instr::Select | Instr::SelectT(_) => {
                let c = self.pop_t(ValTy::I32)?;
                let (a, b) = self.pop2()?;
                self.want(a.t, b.t)?;
                let cond = self.t();
                self.line(format!("{cond} = icmp ne i32 {}, 0", c.v));
                let r = self.t();
                self.line(format!("{r} = select i1 {cond}, {} {}, {} {}", a.t.ll(), a.v, b.t.ll(), b.v));
                self.push(r, a.t);
            }
            Instr::LocalGet(k) => {
                let (slot, t) = self.local(k)?;
                let v = self.t();
                self.line(format!("{v} = load {}, ptr {slot}", t.ll()));
                self.push(v, t);
            }
            Instr::LocalSet(k) => {
                let (_, want) = self.local(k)?;
                let val = self.pop_t(want)?;
                let (slot, t) = self.local(k)?;
                self.line(format!("store {} {}, ptr {slot}", t.ll(), val.v));
            }
            Instr::LocalTee(k) => {
                let (_, want) = self.local(k)?;
                let val = self.pop_t(want)?;
                let (slot, t) = self.local(k)?;
                self.line(format!("store {} {}, ptr {slot}", t.ll(), val.v));
                self.push(val.v, t);
            }
            Instr::GlobalGet(k) => {
                let (t, _) = self.global(k)?;
                let v = self.t();
                self.line(format!("{v} = load {}, ptr @{}", t.ll(), self.inst.global_symbol(k)));
                self.push(v, t);
            }
            Instr::GlobalSet(k) => {
                let (t, _) = self.global(k)?;
                let val = self.pop_t(t)?;
                self.line(format!("store {} {}, ptr @{}", t.ll(), val.v, self.inst.global_symbol(k)));
            }
            Instr::Load(kind, arg) => self.load(kind, arg)?,
            Instr::Store(kind, arg) => self.store(kind, arg)?,
            Instr::MemorySize(k) => {
                let len = self.mem_len(k)?;
                let p = self.t();
                self.line(format!("{p} = lshr i64 {len}, 16"));
                if self.wide(k) {
                    self.push(p, ValTy::I64);
                } else {
                    let r = self.t();
                    self.line(format!("{r} = trunc i64 {p} to i32"));
                    self.push(r, ValTy::I32);
                }
            }
            Instr::MemoryGrow(k) => {
                let d = self.pop_t(self.index_ty(k))?;
                let mem = self.mem_ptr(k)?;
                let n = if self.wide(k) {
                    d.v
                } else {
                    let t = self.t();
                    self.line(format!("{t} = sext i32 {} to i64", d.v));
                    t
                };
                let r = self.t();
                self.rt.insert("ts_wasm_mem_grow");
                self.line(format!("{r} = call i64 @ts_wasm_mem_grow(ptr {mem}, i64 {n})"));
                if self.wide(k) {
                    self.push(r, ValTy::I64);
                } else {
                    let out = self.t();
                    self.line(format!("{out} = trunc i64 {r} to i32"));
                    self.push(out, ValTy::I32);
                }
            }
            Instr::MemoryFill(k) => self.memory_fill(k)?,
            Instr::MemoryCopy { dst, src } => self.memory_copy(dst, src)?,
            Instr::MemoryInit { seg, memory } => self.memory_init(seg, memory)?,
            Instr::DataDrop(seg) => {
                self.line(format!("store i64 0, ptr @ts.wasm.{}.dl{seg}", self.inst.id));
            }
            Instr::I32Const(v) => self.push(format!("{v}"), ValTy::I32),
            Instr::I64Const(v) => self.push(format!("{v}"), ValTy::I64),
            Instr::F32Const(b) => self.push(float_const(u64::from(b), true), ValTy::F32),
            Instr::F64Const(b) => self.push(float_const(b, false), ValTy::F64),
            Instr::Int(op, w) => self.int_op(op, w)?,
            Instr::Float(op, w) => self.float_op(op, w)?,
            Instr::Cvt(op) => self.convert(op)?,
            Instr::RefNull(_) => self.push("-1".to_string(), ValTy::FuncRef),
            Instr::RefIsNull => {
                let v = self.pop()?;
                let c = self.t();
                self.line(format!("{c} = icmp eq i32 {}, -1", v.v));
                let r = self.t();
                self.line(format!("{r} = zext i1 {c} to i32"));
                self.push(r, ValTy::I32);
            }
            Instr::RefFunc(f) => self.push(format!("{f}"), ValTy::FuncRef),
            Instr::TableGet(t) => self.table_get(t)?,
            Instr::TableSet(t) => self.table_set(t)?,
            Instr::TableSize(t) => self.table_size(t)?,
            Instr::TableGrow(t) => self.table_grow(t)?,
            Instr::TableFill(t) => self.table_fill(t)?,
            Instr::TableCopy { dst, src } => self.table_copy(dst, src)?,
            Instr::TableInit { elem, table } => self.table_init(elem, table)?,
            Instr::ElemDrop(seg) => {
                if seg as usize >= self.m.elems.len() {
                    return Err(Refusal::at(self.code.offset, format!("`elem.drop` naming segment {seg}, which this module does not have")));
                }
                self.line(format!("store i64 0, ptr @ts.wasm.{}.el{seg}", self.inst.id));
            }
            Instr::Throw(tag) => {
                self.throw(tag)?;
                self.unreachable_from_here();
            }
            Instr::ThrowRef => {
                let v = self.pop_t(ValTy::ExnRef)?;
                // Raising it hands ownership back to the runtime, so the
                // frame slot must stop naming it.
                if let Some(slot) = self.held.clone() {
                    self.line(format!("store ptr null, ptr {slot}"));
                }
                self.rt.insert("ts_wasm_throw");
                self.call_line("", &format!("void @ts_wasm_throw(ptr {})", v.v));
                self.line("unreachable");
                self.unreachable_from_here();
            }
            Instr::TryTable(bt, k) => self.begin_try(bt, k)?,
            Instr::Simd(op) => self.simd(op)?,
            Instr::AtomicLoad(kind, arg) => self.atomic_load(kind, arg)?,
            Instr::AtomicStore(kind, arg) => self.atomic_store(kind, arg)?,
            Instr::AtomicRmw { op, width, bits, arg } => self.atomic_rmw(op, width, bits, arg)?,
            Instr::AtomicWait(w, arg) => self.atomic_wait(w, arg)?,
            Instr::AtomicNotify(arg) => self.atomic_notify(arg)?,
            Instr::AtomicFence => self.line("fence seq_cst"),
        }
        Ok(())
    }

    fn local(&self, k: u32) -> WResult<(String, ValTy)> {
        self.locals
            .get(k as usize)
            .cloned()
            .ok_or_else(|| Refusal::at(self.code.offset, format!("local {k}, which this function does not have")))
    }

    fn global(&self, k: u32) -> WResult<(ValTy, bool)> {
        self.m
            .global_ty(k)
            .ok_or_else(|| Refusal::at(self.code.offset, format!("global {k}, which this module does not have")))
    }
}

// ------------------------------------------------------- exception handling
//
// A wasm exception travels through the unwinder a TypeScript `throw` uses. A
// `try_table` is then a landing pad and a switch on the tag: what the clause
// list does not name is resumed rather than handled, which is what keeps a
// trap uncatchable, and the pad is `catch ptr null` because the personality
// has no notion of a wasm tag to select on.

impl Gen<'_> {
    /// The payload a tag carries. Refused where a value in it has no
    /// eight-byte form, because the payload is an array of those.
    fn tag_ty(&self, tag: u32) -> WResult<FuncTy> {
        let t = self
            .m
            .tags
            .get(tag as usize)
            .and_then(|i| self.m.types.get(*i as usize))
            .cloned()
            .ok_or_else(|| {
                Refusal::at(self.code.offset, format!("tag {tag}, which this module does not have"))
            })?;
        for v in &t.params {
            if matches!(v, ValTy::V128 | ValTy::ExnRef) {
                return Err(Refusal::at(
                    self.code.offset,
                    format!("a tag carrying a `{}`, which does not fit the eight bytes a payload slot has", v.name()),
                ));
            }
        }
        Ok(t)
    }

    /// One payload value as the sixty-four bits a slot holds.
    fn to_bits(&mut self, v: &Val) -> String {
        match v.t {
            ValTy::I64 => v.v.clone(),
            ValTy::I32 | ValTy::FuncRef | ValTy::ExternRef => {
                let t = self.t();
                self.line(format!("{t} = zext i32 {} to i64", v.v));
                t
            }
            ValTy::F32 => {
                let b = self.t();
                self.line(format!("{b} = bitcast float {} to i32", v.v));
                let t = self.t();
                self.line(format!("{t} = zext i32 {b} to i64"));
                t
            }
            _ => {
                let t = self.t();
                self.line(format!("{t} = bitcast double {} to i64", v.v));
                t
            }
        }
    }

    /// The reverse, at the type the tag declared.
    fn from_bits(&mut self, bits: &str, ty: ValTy) -> String {
        match ty {
            ValTy::I64 => bits.to_string(),
            ValTy::I32 | ValTy::FuncRef | ValTy::ExternRef => {
                let t = self.t();
                self.line(format!("{t} = trunc i64 {bits} to i32"));
                t
            }
            ValTy::F32 => {
                let n = self.t();
                self.line(format!("{n} = trunc i64 {bits} to i32"));
                let t = self.t();
                self.line(format!("{t} = bitcast i32 {n} to float"));
                t
            }
            _ => {
                let t = self.t();
                self.line(format!("{t} = bitcast i64 {bits} to double"));
                t
            }
        }
    }

    fn throw(&mut self, tag: u32) -> WResult<()> {
        let ty = self.tag_ty(tag)?;
        let vals = self.pop_args(&ty.params)?;
        let n = ty.params.len();
        self.rt.insert("ts_wasm_exn_new");
        self.rt.insert("ts_wasm_exn_vals");
        self.rt.insert("ts_wasm_throw");
        let global = self.inst.tag_id(tag);
        let e = self.t();
        self.line(format!("{e} = call ptr @ts_wasm_exn_new(i32 {global}, i32 {n})"));
        if n > 0 {
            let p = self.t();
            self.line(format!("{p} = call ptr @ts_wasm_exn_vals(ptr {e})"));
            for (k, v) in vals.iter().enumerate() {
                let bits = self.to_bits(v);
                let at = self.t();
                self.line(format!("{at} = getelementptr inbounds i64, ptr {p}, i64 {k}"));
                self.line(format!("store i64 {bits}, ptr {at}"));
            }
        }
        self.call_line("", &format!("void @ts_wasm_throw(ptr {e})"));
        self.line("unreachable");
        Ok(())
    }

    /// `try_table`: a scope like a `block`, plus a pad every call inside it
    /// unwinds to.
    fn begin_try(&mut self, bt: BlockTy, k: u32) -> WResult<()> {
        let (params, results) = self.block_ty(bt)?;
        let end = self.label("tryend");
        let pad = self.label("pad");
        let slots = self.slots_for(&results);
        self.peek(&params)?;
        let h = self.stack.len() - params.len();
        self.frames.push(Frame {
            kind: Kind::Try(k, pad.clone()),
            br_label: end.clone(),
            br_slots: slots.clone(),
            br_tys: results.clone(),
            end_label: end,
            end_slots: slots,
            end_tys: results,
            else_label: String::new(),
            entry_params: Vec::new(),
            saw_else: false,
            height: h,
            live: self.reachable,
        });
        self.pads.push(pad);
        self.has_pads |= self.reachable;
        Ok(())
    }

    /// The pad a `try_table` opened, written where its scope closes: by then
    /// every `invoke` that names it has been emitted, and the clause list can
    /// be turned into a switch on what the unwinder actually carried.
    fn end_try(&mut self, k: u32, pad: &str) -> WResult<()> {
        let clauses = self.m.catches[k as usize].clone();
        self.rt.insert("ts_current_exc");
        self.rt.insert("ts_wasm_exn_tag");
        self.rt.insert("ts_exc_release");
        self.rt.insert("ts_discard_exc");
        self.rt.insert("ts_wasm_exn_vals");

        self.open(pad);
        let lp = self.t();
        // Always a catch clause and never a cleanup: the personality has no
        // notion of a wasm tag, so this frame is selected for every exception
        // and the ones the clause list does not name are resumed below.
        self.line(format!("{lp} = landingpad {{ ptr, i32 }} catch ptr null"));
        let v = self.t();
        self.line(format!("{v} = call ptr @ts_current_exc()"));
        let tag = self.t();
        self.line(format!("{tag} = call i32 @ts_wasm_exn_tag(ptr {v})"));

        let pass = self.label("pass");
        let mut arms: Vec<String> = Vec::new();
        let mut bodies: Vec<(String, Catch)> = Vec::new();
        let mut all: Option<(String, Catch)> = None;
        for c in &clauses {
            let label = self.label("catch");
            match *c {
                Catch::Tag { tag: t, .. } => {
                    // A later clause for a tag an earlier one already took is
                    // unreachable, and a `switch` may not repeat a value.
                    let id = self.inst.tag_id(t);
                    if arms.iter().any(|a| a.starts_with(&format!("i32 {id},"))) {
                        continue;
                    }
                    arms.push(format!("i32 {id}, label %{label}"));
                    bodies.push((label, *c));
                }
                Catch::All { .. } => {
                    if all.is_none() {
                        all = Some((label, *c));
                    }
                }
            }
        }
        let default = match &all {
            Some((l, _)) => {
                // `catch_all` takes every wasm exception and nothing else, so
                // the test is whether the unwinder is carrying one at all.
                let pick = self.label("any");
                self.line(format!("switch i32 {tag}, label %{pick} [{}]", arms.join(" ")));
                self.open(&pick);
                let is = self.t();
                self.line(format!("{is} = icmp sge i32 {tag}, 0"));
                self.line(format!("br i1 {is}, label %{l}, label %{pass}"));
                None
            }
            None => Some(pass.clone()),
        };
        if let Some(d) = default {
            self.line(format!("switch i32 {tag}, label %{d} [{}]", arms.join(" ")));
        }

        for (label, c) in bodies.into_iter().chain(all) {
            self.open(&label);
            let hdr = self.t();
            self.line(format!("{hdr} = extractvalue {{ ptr, i32 }} {lp}, 0"));
            self.line(format!("call void @ts_exc_release(ptr {hdr})"));
            // The values the tag declared, then the reference itself where the
            // clause asked for one.
            let payload = match c {
                Catch::Tag { tag: t, .. } => self.tag_ty(t)?.params,
                Catch::All { .. } => Vec::new(),
            };
            let mut vals: Vec<Val> = Vec::new();
            if !payload.is_empty() {
                let p = self.t();
                self.line(format!("{p} = call ptr @ts_wasm_exn_vals(ptr {v})"));
                for (j, ty) in payload.iter().enumerate() {
                    let at = self.t();
                    self.line(format!("{at} = getelementptr inbounds i64, ptr {p}, i64 {j}"));
                    let bits = self.t();
                    self.line(format!("{bits} = load i64, ptr {at}"));
                    let val = self.from_bits(&bits, *ty);
                    vals.push(Val { v: val, t: *ty, bottom: false });
                }
            }
            if c.with_ref() {
                // The handler takes it, and the frame slot is what releases it
                // if no `throw_ref` gives it back.
                self.rt.insert("ts_wasm_exn_take");
                let taken = self.t();
                self.line(format!("{taken} = call ptr @ts_wasm_exn_take()"));
                let slot = self.exn_slot();
                self.line(format!("store ptr {taken}, ptr {slot}"));
                vals.push(Val { v: taken, t: ValTy::ExnRef, bottom: false });
            } else {
                self.line("call void @ts_discard_exc()");
            }
            // The clause names a scope by depth, counted from inside the
            // `try_table` it belongs to, which this pad is outside of.
            let depth = c.label();
            let i = self.target_for_pad(depth)?;
            let (label, slots, tys) = {
                let f = &self.frames[i];
                (f.br_label.clone(), f.br_slots.clone(), f.br_tys.clone())
            };
            if vals.len() != tys.len() {
                return Err(Refusal::at(
                    self.code.offset,
                    format!("a catch clause handing {} value(s) to a scope that takes {}", vals.len(), tys.len()),
                ));
            }
            for (val, s) in vals.iter().zip(&slots) {
                self.line(format!("store {} {}, ptr {s}", val.t.ll(), val.v));
            }
            self.line(format!("br label %{label}"));
        }

        // What the clause list does not name is raised again rather than
        // resumed: the personality routine counts a `catch` clause as a
        // handler in the search phase, so resuming out of one leaves the two
        // phases of the unwind disagreeing about which frame handles it.
        self.open(&pass);
        self.rt.insert("ts_wasm_resume");
        let hdr = self.t();
        self.line(format!("{hdr} = extractvalue {{ ptr, i32 }} {lp}, 0"));
        self.line(format!("call void @ts_exc_release(ptr {hdr})"));
        self.line("call void @ts_wasm_resume()");
        self.line("unreachable");
        Ok(())
    }

    /// The frame's slot for a caught exception, made the first time one is
    /// caught by reference.
    fn exn_slot(&mut self) -> String {
        if let Some(s) = &self.held {
            return s.clone();
        }
        let name = "%exnheld".to_string();
        let _ = writeln!(self.allocas, "  {name} = alloca ptr");
        let _ = writeln!(self.allocas, "  store ptr null, ptr {name}");
        self.held = Some(name.clone());
        name
    }

    /// The frame a catch clause's depth names.
    ///
    /// A clause is written inside its `try_table` and counts outward from
    /// there, but the pad runs with that scope already closed, so the depth is
    /// one less than it would be in the body.
    fn target_for_pad(&self, depth: u32) -> WResult<usize> {
        let n = self.frames.len();
        if depth as usize >= n {
            return Err(Refusal::at(
                self.code.offset,
                format!("a catch clause of depth {depth} with {n} scope(s) open"),
            ));
        }
        Ok(n - 1 - depth as usize)
    }
}

// ------------------------------------------------------------ control flow

impl Gen<'_> {
    fn begin_block(&mut self, bt: BlockTy) -> WResult<()> {
        let (params, results) = self.block_ty(bt)?;
        let end = self.label("end");
        let slots = self.slots_for(&results);
        self.peek(&params)?;
        let h = self.stack.len() - params.len();
        self.frames.push(Frame {
            kind: Kind::Block,
            br_label: end.clone(),
            br_slots: slots.clone(),
            br_tys: results.clone(),
            end_label: end,
            end_slots: slots,
            end_tys: results,
            else_label: String::new(),
            entry_params: Vec::new(),
            saw_else: false,
            height: h,
            live: self.reachable,
        });
        Ok(())
    }

    fn begin_loop(&mut self, bt: BlockTy) -> WResult<()> {
        let (params, results) = self.block_ty(bt)?;
        let hdr = self.label("loop");
        let end = self.label("end");
        let pslots = self.slots_for(&params);
        let rslots = self.slots_for(&results);
        // The loop's parameters arrive through slots, because a `br` back to
        // the header carries new ones and the header has to read whichever
        // arrival it was.
        let mut vals = Vec::new();
        for t in params.iter().rev() {
            vals.push(self.pop_t(*t)?);
        }
        vals.reverse();
        for (v, s) in vals.iter().zip(&pslots) {
            self.line(format!("store {} {}, ptr {s}", v.t.ll(), v.v));
        }
        let h = self.stack.len();
        self.line(format!("br label %{hdr}"));
        self.open(&hdr);
        for (t, s) in params.iter().zip(&pslots) {
            let v = self.t();
            self.line(format!("{v} = load {}, ptr {s}", t.ll()));
            self.push(v, *t);
        }
        self.frames.push(Frame {
            kind: Kind::Loop,
            br_label: hdr,
            br_slots: pslots,
            br_tys: params,
            end_label: end,
            end_slots: rslots,
            end_tys: results,
            else_label: String::new(),
            entry_params: Vec::new(),
            saw_else: false,
            height: h,
            live: self.reachable,
        });
        Ok(())
    }

    fn begin_if(&mut self, bt: BlockTy) -> WResult<()> {
        let (params, results) = self.block_ty(bt)?;
        let cond = self.pop_t(ValTy::I32)?;
        let then = self.label("then");
        let els = self.label("else");
        let end = self.label("end");
        let slots = self.slots_for(&results);
        // Both halves start with the same values, and those were computed
        // before the branch, so they dominate each half and need no slot.
        let entry_params = self.peek(&params)?;
        let h = self.stack.len() - params.len();
        let c = self.t();
        self.line(format!("{c} = icmp ne i32 {}, 0", cond.v));
        self.line(format!("br i1 {c}, label %{then}, label %{els}"));
        self.open(&then);
        self.frames.push(Frame {
            kind: Kind::If,
            br_label: end.clone(),
            br_slots: slots.clone(),
            br_tys: results.clone(),
            end_label: end,
            end_slots: slots,
            end_tys: results,
            else_label: els,
            entry_params,
            saw_else: false,
            height: h,
            live: self.reachable,
        });
        Ok(())
    }

    fn do_else(&mut self) -> WResult<()> {
        let Some(f) = self.frames.last() else {
            return Err(Refusal::at(self.code.offset, "an `else` outside any `if`"));
        };
        if f.kind != Kind::If {
            return Err(Refusal::at(self.code.offset, "an `else` closing something that is not an `if`"));
        }
        let (els, end, tys, slots, height, params) = (
            f.else_label.clone(),
            f.end_label.clone(),
            f.end_tys.clone(),
            f.end_slots.clone(),
            f.height,
            f.entry_params.clone(),
        );
        let live = f.live;
        self.store_results(&tys, &slots)?;
        self.settled(height)?;
        self.line(format!("br label %{end}"));
        self.emitting = live;
        self.open(&els);
        self.stack.truncate(height);
        for p in params {
            self.stack.push(p);
        }
        self.reachable = live;
        if let Some(f) = self.frames.last_mut() {
            f.saw_else = true;
        }
        Ok(())
    }

    fn do_end(&mut self) -> WResult<()> {
        let Some(f) = self.frames.last().cloned() else {
            return Err(Refusal::at(self.code.offset, "an `end` closing nothing"));
        };
        // The results are taken whether or not control gets here, since the
        // types are checked either way; what is written depends on it. They
        // are taken with the scope still open, so that its height is the
        // floor: with the scope gone, a body that had branched away would
        // read its parent's values as its own.
        self.store_results(&f.end_tys, &f.end_slots)?;
        self.settled(f.height)?;
        self.frames.pop();
        self.line(format!("br label %{}", f.end_label));
        // What follows belongs to the scope rather than to the instruction
        // before it: a scope opened where control could reach it has an end
        // something branches to, however its body finished.
        self.emitting = f.live;
        // The pad goes here, with the scope it belongs to already closed: a
        // catch clause counts its depth from outside the `try_table`, and by
        // now every `invoke` naming the pad has been written.
        if let Kind::Try(k, pad) = f.kind.clone() {
            self.pads.pop();
            if f.live {
                self.end_try(k, &pad)?;
            }
        }
        // An `if` with no `else` falls straight through with the values it
        // started with, which the specification only allows where those are
        // also its results.
        if f.kind == Kind::If && !f.saw_else {
            let entry: Vec<ValTy> = f.entry_params.iter().map(|p| p.t).collect();
            if entry != f.end_tys && !f.entry_params.iter().any(|p| p.bottom) {
                return Err(Refusal::at(
                    self.code.offset,
                    "an `if` with no `else` whose parameters are not its results",
                ));
            }
            self.open(&f.else_label);
            for (p, s) in f.entry_params.iter().zip(&f.end_slots) {
                self.line(format!("store {} {}, ptr {s}", p.t.ll(), p.v));
            }
            self.line(format!("br label %{}", f.end_label));
        }
        self.open(&f.end_label);
        self.stack.truncate(f.height);
        for (t, s) in f.end_tys.iter().zip(&f.end_slots) {
            let v = self.t();
            self.line(format!("{v} = load {}, ptr {s}", t.ll()));
            self.push(v, *t);
        }
        self.reachable = f.live;
        if f.kind == Kind::Loop {
            let (bs, bt) = (f.br_slots.clone(), f.br_tys.clone());
            self.release(&bs, &bt);
        }
        let (es, et) = (f.end_slots.clone(), f.end_tys.clone());
        self.release(&es, &et);
        Ok(())
    }

    fn store_results(&mut self, tys: &[ValTy], slots: &[String]) -> WResult<()> {
        let mut vals = Vec::new();
        for t in tys.iter().rev() {
            vals.push(self.pop_t(*t)?);
        }
        vals.reverse();
        for (v, s) in vals.iter().zip(slots) {
            self.line(format!("store {} {}, ptr {s}", v.t.ll(), v.v));
        }
        Ok(())
    }

    /// The frame a `br` at this depth names.
    fn target(&self, depth: u32) -> WResult<usize> {
        let n = self.frames.len();
        if depth as usize >= n {
            return Err(Refusal::at(self.code.offset, format!("a branch of depth {depth} with {n} scope(s) open")));
        }
        Ok(n - 1 - depth as usize)
    }

    fn branch(&mut self, depth: u32) -> WResult<()> {
        let i = self.target(depth)?;
        let (label, slots, tys) = {
            let f = &self.frames[i];
            (f.br_label.clone(), f.br_slots.clone(), f.br_tys.clone())
        };
        self.store_results(&tys, &slots)?;
        self.line(format!("br label %{label}"));
        Ok(())
    }

    fn branch_if(&mut self, depth: u32) -> WResult<()> {
        let cond = self.pop_t(ValTy::I32)?;
        let i = self.target(depth)?;
        let (label, slots, tys) = {
            let f = &self.frames[i];
            (f.br_label.clone(), f.br_slots.clone(), f.br_tys.clone())
        };
        let taken = self.label("taken");
        let fall = self.label("fall");
        let c = self.t();
        self.line(format!("{c} = icmp ne i32 {}, 0", cond.v));
        self.line(format!("br i1 {c}, label %{taken}, label %{fall}"));
        // The branch carries values off the stack, and the fallthrough keeps
        // them, so the stores go in a block of their own rather than before
        // the test.
        self.open(&taken);
        let vals = self.peek(&tys)?;
        for (v, s) in vals.iter().zip(&slots) {
            self.line(format!("store {} {}, ptr {s}", v.t.ll(), v.v));
        }
        self.line(format!("br label %{label}"));
        self.open(&fall);
        Ok(())
    }

    fn branch_table(&mut self, k: u32) -> WResult<()> {
        let table = self
            .m
            .br_tables
            .get(k as usize)
            .cloned()
            .ok_or_else(|| Refusal::at(self.code.offset, "a branch table the module does not have"))?;
        let idx = self.pop_t(ValTy::I32)?;
        // Every target of one `br_table` carries the same values, which the
        // specification requires, so they are read once here and each landing
        // block stores the ones its own target wants.
        let dflt = self.target(table.default)?;
        let dtys = self.frames[dflt].br_tys.clone();
        for d in &table.targets {
            let i = self.target(*d)?;
            if self.frames[i].br_tys != dtys {
                return Err(Refusal::at(
                    self.code.offset,
                    "a `br_table` whose targets do not all take the values its default does",
                ));
            }
        }
        let vals = self.peek(&dtys)?;

        let mut landings: BTreeMap<u32, String> = BTreeMap::new();
        let mut arms = Vec::new();
        for (case, d) in table.targets.iter().enumerate() {
            let l = match landings.get(d) {
                Some(l) => l.clone(),
                None => {
                    let l = self.label("case");
                    landings.insert(*d, l.clone());
                    l
                }
            };
            arms.push(format!("i32 {case}, label %{l}"));
        }
        let dl = match landings.get(&table.default) {
            Some(l) => l.clone(),
            None => {
                let l = self.label("case");
                landings.insert(table.default, l.clone());
                l
            }
        };
        self.line(format!("switch i32 {}, label %{dl} [{}]", idx.v, arms.join(" ")));
        for (d, l) in landings {
            let i = self.target(d)?;
            let (label, slots, tys) = {
                let f = &self.frames[i];
                (f.br_label.clone(), f.br_slots.clone(), f.br_tys.clone())
            };
            self.open(&l);
            for (v, s) in vals.iter().rev().take(tys.len()).rev().zip(&slots) {
                self.line(format!("store {} {}, ptr {s}", v.t.ll(), v.v));
            }
            self.line(format!("br label %{label}"));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- calls

impl Gen<'_> {
    fn pop_args(&mut self, tys: &[ValTy]) -> WResult<Vec<Val>> {
        let mut vals = Vec::new();
        for t in tys.iter().rev() {
            vals.push(self.pop_t(*t)?);
        }
        vals.reverse();
        Ok(vals)
    }

    /// A call that can carry an exception, as an `invoke` where a `try_table`
    /// is open around it and a plain `call` where none is.
    ///
    /// A trap is not one of these: it is not catchable, so it stays a `call`
    /// and the personality walks straight past this frame.
    pub(super) fn call_line(&mut self, head: &str, tail: &str) {
        match self.pads.last().cloned() {
            None => self.line(format!("{head}call {tail}")),
            Some(pad) => {
                let cont = self.label("cont");
                self.line(format!("{head}invoke {tail} to label %{cont} unwind label %{pad}"));
                self.open(&cont);
            }
        }
    }

    fn push_results(&mut self, call: &str, results: &[ValTy]) {
        let rt = ret_ll(results);
        match results.len() {
            0 => self.call_line("", &format!("void {call}")),
            1 => {
                let v = self.t();
                self.call_line(&format!("{v} = "), &format!("{rt} {call}"));
                self.push(v, results[0]);
            }
            _ => {
                let v = self.t();
                self.call_line(&format!("{v} = "), &format!("{rt} {call}"));
                for (k, t) in results.iter().enumerate() {
                    let e = self.t();
                    self.line(format!("{e} = extractvalue {rt} {v}, {k}"));
                    self.push(e, *t);
                }
            }
        }
    }

    fn call(&mut self, f: u32) -> WResult<()> {
        let ty = self
            .m
            .func_ty(f)
            .cloned()
            .ok_or_else(|| Refusal::at(self.code.offset, format!("a call to function {f}, which this module does not have")))?;
        let vals = self.pop_args(&ty.params)?;
        let args: Vec<String> = vals.iter().map(|v| format!("{} {}", v.t.ll(), v.v)).collect();
        let sym = self.inst.func_sym(f);
        let args = self.host_args(f, args);
        let call = format!("@{sym}({})", args.join(", "));
        self.push_results(&call, &ty.results);
        Ok(())
    }

    /// A preview 1 call is handed the memory it reads and writes through in
    /// front of its arguments, since those are offsets into it and nothing
    /// else says which: the first memory the module has. Every other callee
    /// takes what its type says.
    fn host_args(&mut self, f: u32, args: Vec<String>) -> Vec<String> {
        if f >= self.m.imported_funcs {
            return args;
        }
        let Some(Bind::Host(h)) = self.inst.bind_of(ExternKind::Func, f) else { return args };
        let symbol = h.symbol;
        let mem = self.mem_ptr_or_null(0);
        let mut a = vec![format!("ptr {mem}")];
        a.extend(args);
        self.rt.insert(symbol);
        a
    }

    /// `return_call` and `return_call_indirect`: the frame is replaced rather
    /// than pushed, which is what makes a loop written as recursion run in
    /// constant stack.
    ///
    /// `musttail` is the guarantee, and LLVM gives it only where the caller
    /// and the callee have the same prototype. Where they do not the call is
    /// marked `tail`, which the backend takes when the argument area allows
    /// and ignores when it does not: the answer is the same either way and
    /// only the stack it runs in differs.
    fn call_tail(&mut self, direct: Option<u32>, tyidx: u32, table: u32) -> WResult<()> {
        let (ty, target) = match direct {
            Some(f) => {
                let ty = self.m.func_ty(f).cloned().ok_or_else(|| {
                    Refusal::at(self.code.offset, format!("a tail call to function {f}, which this module does not have"))
                })?;
                (ty, format!("@{}", self.inst.func_sym(f)))
            }
            None => {
                let ty = self.m.types.get(tyidx as usize).cloned().ok_or_else(|| {
                    Refusal::at(self.code.offset, format!("`return_call_indirect` naming type {tyidx}, which this module does not have"))
                })?;
                let f = self.indirect_target(tyidx, table)?;
                (ty, f)
            }
        };
        if ty.results != self.ty.results {
            return Err(Refusal::at(
                self.code.offset,
                "a tail call whose results are not the caller's, which the specification does not allow",
            ));
        }
        let vals = self.pop_args(&ty.params)?;
        if let Some(slot) = self.held.clone() {
            self.rt.insert("ts_wasm_exn_drop");
            let h = self.t();
            self.line(format!("{h} = load ptr, ptr {slot}"));
            self.line(format!("call void @ts_wasm_exn_drop(ptr {h})"));
        }
        let args: Vec<String> = vals.iter().map(|v| format!("{} {}", v.t.ll(), v.v)).collect();
        let args = match direct {
            Some(f) => self.host_args(f, args),
            None => args,
        };
        let rt = ret_ll(&ty.results);
        let exact = ty.params == self.ty.params && args.len() == ty.params.len();
        let kind = if exact { "musttail" } else { "tail" };
        if ty.results.is_empty() {
            self.line(format!("{kind} call void {target}({})", args.join(", ")));
            self.line("ret void");
        } else {
            let v = self.t();
            self.line(format!("{v} = {kind} call {rt} {target}({})", args.join(", ")));
            self.line(format!("ret {rt} {v}"));
        }
        Ok(())
    }

    /// The address `call_indirect` and `return_call_indirect` both go through,
    /// with the bounds and signature checks either of them needs.
    fn indirect_target(&mut self, tyidx: u32, table: u32) -> WResult<String> {
        let want = self.canon[tyidx as usize] + 1;
        let i = self.table_index(table)?;
        self.table_bounds(table, &i);
        let tb = self.table_base(table, 1);
        let tp = self.t();
        self.line(format!("{tp} = getelementptr inbounds i32, ptr {tb}, i64 {i}"));
        let got = self.t();
        self.line(format!("{got} = load i32, ptr {tp}"));
        // A slot that was never filled (or was set to null) holds zero, and
        // every real type is one more than its canonical number. Node 27 / V8
        // distinguishes a null table entry ("null function") from an actual
        // signature mismatch ("function signature mismatch").
        let is_null = self.t();
        self.line(format!("{is_null} = icmp eq i32 {got}, 0"));
        self.guard(&is_null, "nullfn");
        let bad = self.t();
        self.line(format!("{bad} = icmp ne i32 {got}, {want}"));
        self.guard(&bad, "sig");
        let fb = self.table_base(table, 2);
        let fp = self.t();
        self.line(format!("{fp} = getelementptr inbounds ptr, ptr {fb}, i64 {i}"));
        let f = self.t();
        self.line(format!("{f} = load ptr, ptr {fp}"));
        Ok(f)
    }

    fn call_indirect(&mut self, tyidx: u32, table: u32) -> WResult<()> {
        let ty = self
            .m
            .types
            .get(tyidx as usize)
            .cloned()
            .ok_or_else(|| Refusal::at(self.code.offset, format!("`call_indirect` naming type {tyidx}, which this module does not have")))?;
        // The index is on top of the arguments, so the target is worked out
        // first and the arguments come off underneath it.
        let f = self.indirect_target(tyidx, table)?;
        let vals = self.pop_args(&ty.params)?;
        let args: Vec<String> = vals.iter().map(|v| format!("{} {}", v.t.ll(), v.v)).collect();
        let call = format!("{f}({})", args.join(", "));
        self.push_results(&call, &ty.results);
        Ok(())
    }
}

// --------------------------------------------------------------- memory

impl Gen<'_> {
    fn mem_ptr(&mut self, index: u32) -> WResult<String> {
        if self.m.memory_at(index).is_none() {
            return Err(Refusal::at(
                self.code.offset,
                format!("an instruction naming memory {index}, which this module does not have"),
            ));
        }
        Ok(self.mem_ptr_or_null(index))
    }

    fn mem_ptr_or_null(&mut self, index: u32) -> String {
        if self.m.memory_at(index).is_none() {
            return "null".to_string();
        }
        let v = self.t();
        self.line(format!("{v} = load ptr, ptr @{}{}", self.inst.mem_sym(index), self.tbaa_hdr));
        v
    }

    /// The buffer the memory currently holds. `memory.grow` replaces it, and a
    /// program that transferred it away detached it, so this is read rather
    /// than cached: what a stale copy would give is a write into freed bytes.
    fn mem_buf(&mut self, index: u32) -> WResult<String> {
        let m = self.mem_ptr(index)?;
        let p = self.t();
        self.line(format!("{p} = getelementptr inbounds %TsWasmMemory, ptr {m}, i32 0, i32 2"));
        let b = self.t();
        self.line(format!("{b} = load ptr, ptr {p}{}", self.tbaa_hdr));
        Ok(b)
    }

    /// The bytes and the length, read once where nothing here can replace them
    /// and at the access where something can.
    fn mem_pair(&mut self, index: u32) -> WResult<(String, String)> {
        if let Some(p) = self.cached.get(&index).cloned() {
            if !self.m.memory_at(index).is_some_and(|l| l.shared) {
                return Ok(p);
            }
            // A shared memory's bytes never move, so the data pointer holds;
            // its length is another thread's to raise, so that is read again
            // at every access.
            let b = self.mem_buf(index)?;
            let lp = self.t();
            self.line(format!("{lp} = getelementptr inbounds %TsBuffer, ptr {b}, i32 0, i32 2"));
            let len = self.t();
            self.line(format!("{len} = load i64, ptr {lp}{}", self.tbaa_hdr));
            return Ok((p.0, len));
        }
        // Nothing read here is written, so nothing may be remembered either:
        // a name cached from unreachable code would be read by reachable
        // code with no definition behind it.
        if !self.emitting {
            return Ok(("poison".to_string(), "0".to_string()));
        }
        let held = std::mem::take(&mut self.out);
        let b = self.mem_buf(index)?;
        let lp = self.t();
        self.line(format!("{lp} = getelementptr inbounds %TsBuffer, ptr {b}, i32 0, i32 2"));
        let len = self.t();
        self.line(format!("{len} = load i64, ptr {lp}{}", self.tbaa_hdr));
        let dp = self.t();
        self.line(format!("{dp} = getelementptr inbounds %TsBuffer, ptr {b}, i32 0, i32 4"));
        let data = self.t();
        self.line(format!("{data} = load ptr, ptr {dp}{}", self.tbaa_hdr));
        let written = std::mem::replace(&mut self.out, held);
        if self.stable_mem {
            self.prologue.push_str(&written);
            self.cached.insert(index, (data.clone(), len.clone()));
        } else {
            self.out.push_str(&written);
        }
        Ok((data, len))
    }

    fn mem_len(&mut self, index: u32) -> WResult<String> {
        Ok(self.mem_pair(index)?.1)
    }

    fn mem_data(&mut self, index: u32) -> WResult<String> {
        Ok(self.mem_pair(index)?.0)
    }

    /// Whether this memory's addresses are 64 bits.
    fn wide(&self, index: u32) -> bool {
        self.m.memory_at(index).is_some_and(|l| l.index64)
    }

    /// The type an address into this memory has, which is what every operand
    /// naming one is checked against.
    pub(super) fn index_ty(&self, index: u32) -> ValTy {
        if self.wide(index) { ValTy::I64 } else { ValTy::I32 }
    }

    /// An address operand as an `i64`, whichever width the memory names.
    fn as_offset(&mut self, index: u32, v: &str) -> String {
        if self.wide(index) {
            return v.to_string();
        }
        let t = self.t();
        self.line(format!("{t} = zext i32 {v} to i64"));
        t
    }

    /// The address a load or a store reaches, checked against the memory.
    ///
    /// A 32-bit address plus a static offset of at most 32 bits is 33 bits, so
    /// an `i64` holds the sum exactly and one unsigned compare is the whole of
    /// the check. A 64-bit memory has no such room, so the sum is asked for
    /// with its carry and the carry is part of the test.
    pub(super) fn address(&mut self, addr: &Val, arg: MemArg, width: u64) -> WResult<String> {
        let index = arg.memory;
        if !self.wide(index) && arg.offset > u64::from(u32::MAX) {
            let t = self.trap_to("oob");
            self.line(format!("br label %{t}"));
            let dead = self.label("dead");
            self.open(&dead);
            return self.mem_data(index);
        }
        let a = self.as_offset(index, &addr.v);
        let (ea, bad) = if self.wide(index) {
            let span = arg.offset.wrapping_add(width);
            self.intr.insert(
                "declare { i64, i1 } @llvm.uadd.with.overflow.i64(i64, i64)".into(),
            );
            let pair = self.t();
            self.line(format!(
                "{pair} = call {{ i64, i1 }} @llvm.uadd.with.overflow.i64(i64 {a}, i64 {span})"
            ));
            let end = self.t();
            self.line(format!("{end} = extractvalue {{ i64, i1 }} {pair}, 0"));
            let over = self.t();
            self.line(format!("{over} = extractvalue {{ i64, i1 }} {pair}, 1"));
            let len = self.mem_len(index)?;
            let gt = self.t();
            self.line(format!("{gt} = icmp ugt i64 {end}, {len}"));
            let bad = self.t();
            self.line(format!("{bad} = or i1 {over}, {gt}"));
            let ea = if arg.offset == 0 {
                a
            } else {
                let e = self.t();
                self.line(format!("{e} = add i64 {a}, {}", arg.offset));
                e
            };
            (ea, bad)
        } else {
            let ea = if arg.offset == 0 {
                a
            } else {
                let e = self.t();
                self.line(format!("{e} = add nuw nsw i64 {a}, {}", arg.offset));
                e
            };
            let end = self.t();
            self.line(format!("{end} = add nuw nsw i64 {ea}, {width}"));
            let len = self.mem_len(index)?;
            let bad = self.t();
            self.line(format!("{bad} = icmp ugt i64 {end}, {len}"));
            (ea, bad)
        };
        self.guard(&bad, "oob");
        let data = self.mem_data(index)?;
        let p = self.t();
        self.line(format!("{p} = getelementptr inbounds i8, ptr {data}, i64 {ea}"));
        Ok(p)
    }

    fn load(&mut self, kind: LoadKind, arg: MemArg) -> WResult<()> {
        let addr = self.pop_t(self.index_ty(arg.memory))?;
        let (ll, width, out, ext) = match kind {
            LoadKind::I32 => ("i32", 4, ValTy::I32, None),
            LoadKind::I64 => ("i64", 8, ValTy::I64, None),
            LoadKind::F32 => ("float", 4, ValTy::F32, None),
            LoadKind::F64 => ("double", 8, ValTy::F64, None),
            LoadKind::Narrow { bits, signed, to } => {
                let ll = match bits {
                    8 => "i8",
                    16 => "i16",
                    _ => "i32",
                };
                let out = if to == Width::W32 { ValTy::I32 } else { ValTy::I64 };
                (ll, u64::from(bits / 8), out, Some(signed))
            }
        };
        let p = self.address(&addr, arg, width)?;
        let v = self.t();
        // Every access is byte-aligned, because a module may name any
        // alignment it likes and the specification treats what it names as a
        // hint rather than a promise.
        self.line(format!("{v} = load {ll}, ptr {p}, align 1{}", self.tbaa_mem));
        match ext {
            None => self.push(v, out),
            Some(signed) => {
                let w = self.t();
                let op = if signed { "sext" } else { "zext" };
                self.line(format!("{w} = {op} {ll} {v} to {}", out.ll()));
                self.push(w, out);
            }
        }
        Ok(())
    }

    fn store(&mut self, kind: StoreKind, arg: MemArg) -> WResult<()> {
        let held = match kind {
            StoreKind::I32 => ValTy::I32,
            StoreKind::I64 => ValTy::I64,
            StoreKind::F32 => ValTy::F32,
            StoreKind::F64 => ValTy::F64,
            StoreKind::Narrow { from, .. } => {
                if from == Width::W32 { ValTy::I32 } else { ValTy::I64 }
            }
        };
        let val = self.pop_t(held)?;
        let addr = self.pop_t(self.index_ty(arg.memory))?;
        let (ll, width) = match kind {
            StoreKind::I32 => ("i32", 4),
            StoreKind::I64 => ("i64", 8),
            StoreKind::F32 => ("float", 4),
            StoreKind::F64 => ("double", 8),
            StoreKind::Narrow { bits, .. } => (
                match bits {
                    8 => "i8",
                    16 => "i16",
                    _ => "i32",
                },
                u64::from(bits / 8),
            ),
        };
        let p = self.address(&addr, arg, width)?;
        let v = if matches!(kind, StoreKind::Narrow { .. }) {
            let t = self.t();
            self.line(format!("{t} = trunc {} {} to {ll}", val.t.ll(), val.v));
            t
        } else {
            val.v
        };
        self.line(format!("store {ll} {v}, ptr {p}, align 1{}", self.tbaa_mem));
        Ok(())
    }

    /// The address an atomic instruction reaches: bounds-checked as any
    /// access is, and then aligned to the width, which the proposal makes a
    /// trap rather than a hint. The alignment the instruction names has to
    /// be the natural one, which is validation rather than a trap.
    fn atomic_addr(&mut self, arg: MemArg, width: u64) -> WResult<String> {
        if u64::from(1u32 << arg.align) != width {
            return Err(Refusal::at(
                self.code.offset,
                format!("an atomic access aligned to {} where its width is {width}", 1u32 << arg.align),
            ));
        }
        let addr = self.pop_t(self.index_ty(arg.memory))?;
        let p = self.address(&addr, arg, width)?;
        let n = self.t();
        self.line(format!("{n} = ptrtoint ptr {p} to i64"));
        let low = self.t();
        self.line(format!("{low} = and i64 {n}, {}", width - 1));
        let bad = self.t();
        self.line(format!("{bad} = icmp ne i64 {low}, 0"));
        self.guard(&bad, "unaligned");
        Ok(p)
    }

    fn atomic_load(&mut self, kind: LoadKind, arg: MemArg) -> WResult<()> {
        let (ll, width, out) = match kind {
            LoadKind::I32 => ("i32", 4, ValTy::I32),
            LoadKind::I64 => ("i64", 8, ValTy::I64),
            LoadKind::Narrow { bits, to, .. } => {
                let ll = match bits {
                    8 => "i8",
                    16 => "i16",
                    _ => "i32",
                };
                (ll, u64::from(bits / 8), if to == Width::W32 { ValTy::I32 } else { ValTy::I64 })
            }
            _ => return Err(Refusal::at(self.code.offset, "an atomic load of a float")),
        };
        let p = self.atomic_addr(arg, width)?;
        let v = self.t();
        self.line(format!("{v} = load atomic {ll}, ptr {p} seq_cst, align {width}"));
        if ll == out.ll() {
            self.push(v, out);
        } else {
            let w = self.t();
            self.line(format!("{w} = zext {ll} {v} to {}", out.ll()));
            self.push(w, out);
        }
        Ok(())
    }

    fn atomic_store(&mut self, kind: StoreKind, arg: MemArg) -> WResult<()> {
        let (held, ll, width) = match kind {
            StoreKind::I32 => (ValTy::I32, "i32", 4),
            StoreKind::I64 => (ValTy::I64, "i64", 8),
            StoreKind::Narrow { bits, from } => (
                if from == Width::W32 { ValTy::I32 } else { ValTy::I64 },
                match bits {
                    8 => "i8",
                    16 => "i16",
                    _ => "i32",
                },
                u64::from(bits / 8),
            ),
            _ => return Err(Refusal::at(self.code.offset, "an atomic store of a float")),
        };
        let val = self.pop_t(held)?;
        let p = self.atomic_addr(arg, width)?;
        let v = if ll == held.ll() {
            val.v
        } else {
            let t = self.t();
            self.line(format!("{t} = trunc {} {} to {ll}", held.ll(), val.v));
            t
        };
        self.line(format!("store atomic {ll} {v}, ptr {p} seq_cst, align {width}"));
        Ok(())
    }

    /// A read-modify-write, sequentially consistent, answering the value
    /// that was there, zero-extended where the access is narrower than the
    /// result.
    fn atomic_rmw(&mut self, op: RmwOp, width: Width, bits: u32, arg: MemArg) -> WResult<()> {
        let held = if width == Width::W32 { ValTy::I32 } else { ValTy::I64 };
        let ll = match bits {
            8 => "i8",
            16 => "i16",
            32 => "i32",
            _ => "i64",
        };
        let bytes = u64::from(bits / 8);
        let narrow = |g: &mut Self, v: &Val| -> String {
            if ll == held.ll() {
                return v.v.clone();
            }
            let t = g.t();
            g.line(format!("{t} = trunc {} {} to {ll}", held.ll(), v.v));
            t
        };
        let old = match op {
            RmwOp::Cmpxchg => {
                let replacement = self.pop_t(held)?;
                let expected = self.pop_t(held)?;
                let p = self.atomic_addr(arg, bytes)?;
                let e = narrow(self, &expected);
                let r = narrow(self, &replacement);
                let pair = self.t();
                self.line(format!("{pair} = cmpxchg ptr {p}, {ll} {e}, {ll} {r} seq_cst seq_cst"));
                let old = self.t();
                self.line(format!("{old} = extractvalue {{ {ll}, i1 }} {pair}, 0"));
                old
            }
            _ => {
                let operand = self.pop_t(held)?;
                let p = self.atomic_addr(arg, bytes)?;
                let v = narrow(self, &operand);
                let name = match op {
                    RmwOp::Add => "add",
                    RmwOp::Sub => "sub",
                    RmwOp::And => "and",
                    RmwOp::Or => "or",
                    RmwOp::Xor => "xor",
                    _ => "xchg",
                };
                let old = self.t();
                self.line(format!("{old} = atomicrmw {name} ptr {p}, {ll} {v} seq_cst"));
                old
            }
        };
        if ll == held.ll() {
            self.push(old, held);
        } else {
            let w = self.t();
            self.line(format!("{w} = zext {ll} {old} to {}", held.ll()));
            self.push(w, held);
        }
        Ok(())
    }

    /// `memory.atomic.wait32` and `wait64`: the runtime's parking lot over
    /// the address, answering 0, 1 or 2 as the proposal numbers them.
    fn atomic_wait(&mut self, w: Width, arg: MemArg) -> WResult<()> {
        let timeout = self.pop_t(ValTy::I64)?;
        let held = if w == Width::W32 { ValTy::I32 } else { ValTy::I64 };
        let expected = self.pop_t(held)?;
        let bytes = if w == Width::W32 { 4 } else { 8 };
        let p = self.atomic_addr(arg, bytes)?;
        let e = if w == Width::W32 {
            let t = self.t();
            self.line(format!("{t} = sext i32 {} to i64", expected.v));
            t
        } else {
            expected.v
        };
        self.rt.insert("ts_wasm_atomic_wait");
        let r = self.t();
        self.line(format!(
            "{r} = call i32 @ts_wasm_atomic_wait(ptr {p}, i64 {e}, i64 {}, i32 {})",
            timeout.v,
            bytes * 8
        ));
        self.push(r, ValTy::I32);
        Ok(())
    }

    fn atomic_notify(&mut self, arg: MemArg) -> WResult<()> {
        let count = self.pop_t(ValTy::I32)?;
        let p = self.atomic_addr(arg, 4)?;
        self.rt.insert("ts_wasm_atomic_notify");
        let r = self.t();
        self.line(format!("{r} = call i32 @ts_wasm_atomic_notify(ptr {p}, i32 {})", count.v));
        self.push(r, ValTy::I32);
        Ok(())
    }

    /// The range check `memory.fill`, `memory.copy` and `memory.init` share:
    /// `off + n` inside the limit, computed where neither can wrap.
    fn range_ok(&mut self, off: &str, n: &str, limit: &str, slug: &'static str) {
        let end = self.t();
        self.line(format!("{end} = add nuw nsw i64 {off}, {n}"));
        let bad = self.t();
        self.line(format!("{bad} = icmp ugt i64 {end}, {limit}"));
        self.guard(&bad, slug);
    }

    /// The three operands a bulk operation takes, as `i64` whichever width the
    /// memory names. The count is an index-typed value too.
    fn bulk_args(&mut self, k: u32) -> WResult<(String, String, String)> {
        let n = self.pop_t(self.index_ty(k))?;
        let b = self.pop()?;
        let a = self.pop_t(self.index_ty(k))?;
        let nn = self.as_offset(k, &n.v);
        Ok((a.v, b.v, nn))
    }

    fn memory_fill(&mut self, k: u32) -> WResult<()> {
        let (dst, val, n) = self.bulk_args(k)?;
        let off = self.as_offset(k, &dst);
        let len = self.mem_len(k)?;
        self.range_ok(&off, &n, &len, "oob");
        let data = self.mem_data(k)?;
        let p = self.t();
        self.line(format!("{p} = getelementptr inbounds i8, ptr {data}, i64 {off}"));
        let b = self.t();
        self.line(format!("{b} = trunc i32 {val} to i8"));
        self.intr.insert("declare void @llvm.memset.p0.i64(ptr, i8, i64, i1)".into());
        self.line(format!("call void @llvm.memset.p0.i64(ptr align 1 {p}, i8 {b}, i64 {n}, i1 false)"));
        Ok(())
    }

    fn memory_copy(&mut self, dst_mem: u32, src_mem: u32) -> WResult<()> {
        // The count is the narrower of the two index types, which is what a
        // copy between a 64-bit memory and a 32-bit one can actually name: the
        // source cannot hand over more bytes than it has addresses for.
        let narrow = if self.wide(dst_mem) && self.wide(src_mem) { dst_mem } else { u32::MAX };
        let count_ty = if narrow == u32::MAX { ValTy::I32 } else { ValTy::I64 };
        let n0 = self.pop_t(count_ty)?;
        let src0 = self.pop_t(self.index_ty(src_mem))?;
        let dst0 = self.pop_t(self.index_ty(dst_mem))?;
        let n = if count_ty == ValTy::I64 {
            n0.v
        } else {
            let t = self.t();
            self.line(format!("{t} = zext i32 {} to i64", n0.v));
            t
        };
        let (dst, src) = (dst0.v, src0.v);
        let doff = self.as_offset(dst_mem, &dst);
        let soff = self.as_offset(src_mem, &src);
        let dlen = self.mem_len(dst_mem)?;
        self.range_ok(&doff, &n, &dlen, "oob");
        let slen = self.mem_len(src_mem)?;
        self.range_ok(&soff, &n, &slen, "oob");
        let ddata = self.mem_data(dst_mem)?;
        let sdata = self.mem_data(src_mem)?;
        let dp = self.t();
        self.line(format!("{dp} = getelementptr inbounds i8, ptr {ddata}, i64 {doff}"));
        let sp = self.t();
        self.line(format!("{sp} = getelementptr inbounds i8, ptr {sdata}, i64 {soff}"));
        // `memmove` and not `memcpy`: a copy within one memory may overlap,
        // and the specification says it behaves as if the bytes were read
        // before any were written.
        self.intr.insert("declare void @llvm.memmove.p0.p0.i64(ptr, ptr, i64, i1)".into());
        self.line(format!("call void @llvm.memmove.p0.p0.i64(ptr align 1 {dp}, ptr align 1 {sp}, i64 {n}, i1 false)"));
        Ok(())
    }

    fn memory_init(&mut self, seg: u32, k: u32) -> WResult<()> {
        let d = self
            .m
            .datas
            .get(seg as usize)
            .ok_or_else(|| Refusal::at(self.code.offset, format!("`memory.init` naming segment {seg}, which this module does not have")))?;
        let empty = d.bytes.is_empty();
        let n = self.pop_t(ValTy::I32)?;
        let src = self.pop_t(ValTy::I32)?;
        let dst = self.pop_t(self.index_ty(k))?;
        // The source is an offset into the segment, which is 32 bits whatever
        // the memory's addresses are.
        let soff = self.t();
        self.line(format!("{soff} = zext i32 {} to i64", src.v));
        let cnt = self.t();
        self.line(format!("{cnt} = zext i32 {} to i64", n.v));
        let doff = self.as_offset(k, &dst.v);
        let len = self.mem_len(k)?;
        self.range_ok(&doff, &cnt, &len, "oob");
        let id = self.inst.id;
        let dl = self.t();
        self.line(format!("{dl} = load i64, ptr @ts.wasm.{id}.dl{seg}"));
        self.range_ok(&soff, &cnt, &dl, "oob");
        let data = self.mem_data(k)?;
        let dp = self.t();
        self.line(format!("{dp} = getelementptr inbounds i8, ptr {data}, i64 {doff}"));
        let base = if empty { "null".to_string() } else { format!("@ts.wasm.{id}.d{seg}") };
        let sp = self.t();
        self.line(format!("{sp} = getelementptr inbounds i8, ptr {base}, i64 {soff}"));
        self.intr.insert("declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i1)".into());
        self.line(format!("call void @llvm.memcpy.p0.p0.i64(ptr align 1 {dp}, ptr align 1 {sp}, i64 {cnt}, i1 false)"));
        Ok(())
    }
}

// ----------------------------------------------------------- arithmetic

impl Gen<'_> {
    fn bool_to_i32(&mut self, c: &str) {
        let r = self.t();
        self.line(format!("{r} = zext i1 {c} to i32"));
        self.push(r, ValTy::I32);
    }

    fn unary_intr(&mut self, name: &str, ll: &str, x: &str) -> String {
        self.intr.insert(format!("declare {ll} @{name}({ll})"));
        let r = self.t();
        self.line(format!("{r} = call {ll} @{name}({ll} {x})"));
        r
    }

    fn int_op(&mut self, op: IntOp, w: Width) -> WResult<()> {
        let ll = w.ll();
        let ty = if w == Width::W32 { ValTy::I32 } else { ValTy::I64 };
        if op == IntOp::Eqz {
            let a = self.pop_t(ty)?;
            let c = self.t();
            self.line(format!("{c} = icmp eq {ll} {}, 0", a.v));
            self.bool_to_i32(&c);
            return Ok(());
        }
        if let IntOp::Extend(bits) = op {
            let a = self.pop_t(ty)?;
            let n = self.t();
            self.line(format!("{n} = trunc {ll} {} to i{bits}", a.v));
            let r = self.t();
            self.line(format!("{r} = sext i{bits} {n} to {ll}"));
            self.push(r, ty);
            return Ok(());
        }
        if matches!(op, IntOp::Clz | IntOp::Ctz | IntOp::Popcnt) {
            let a = self.pop_t(ty)?;
            let r = match op {
                IntOp::Clz => {
                    self.intr.insert(format!("declare {ll} @llvm.ctlz.{ll}({ll}, i1)"));
                    let r = self.t();
                    self.line(format!("{r} = call {ll} @llvm.ctlz.{ll}({ll} {}, i1 false)", a.v));
                    r
                }
                IntOp::Ctz => {
                    self.intr.insert(format!("declare {ll} @llvm.cttz.{ll}({ll}, i1)"));
                    let r = self.t();
                    self.line(format!("{r} = call {ll} @llvm.cttz.{ll}({ll} {}, i1 false)", a.v));
                    r
                }
                _ => self.unary_intr(&format!("llvm.ctpop.{ll}"), ll, &a.v),
            };
            self.push(r, ty);
            return Ok(());
        }

        let (a, b) = self.pop2_t(ty)?;
        let cmp = |o: &str| Some(o.to_string());
        let pred: Option<String> = match op {
            IntOp::Eq => cmp("eq"),
            IntOp::Ne => cmp("ne"),
            IntOp::LtS => cmp("slt"),
            IntOp::LtU => cmp("ult"),
            IntOp::GtS => cmp("sgt"),
            IntOp::GtU => cmp("ugt"),
            IntOp::LeS => cmp("sle"),
            IntOp::LeU => cmp("ule"),
            IntOp::GeS => cmp("sge"),
            IntOp::GeU => cmp("uge"),
            _ => None,
        };
        if let Some(p) = pred {
            let c = self.t();
            self.line(format!("{c} = icmp {p} {ll} {}, {}", a.v, b.v));
            self.bool_to_i32(&c);
            return Ok(());
        }

        let r = match op {
            IntOp::Add => self.bin("add", ll, &a.v, &b.v),
            IntOp::Sub => self.bin("sub", ll, &a.v, &b.v),
            IntOp::Mul => self.bin("mul", ll, &a.v, &b.v),
            IntOp::And => self.bin("and", ll, &a.v, &b.v),
            IntOp::Or => self.bin("or", ll, &a.v, &b.v),
            IntOp::Xor => self.bin("xor", ll, &a.v, &b.v),
            IntOp::Shl | IntOp::ShrS | IntOp::ShrU => {
                // wasm takes the shift count modulo the width; LLVM makes a
                // count at or past the width poison, so the mask is not an
                // optimisation but the semantics.
                let m = self.t();
                self.line(format!("{m} = and {ll} {}, {}", b.v, w.bits() - 1));
                let o = match op {
                    IntOp::Shl => "shl",
                    IntOp::ShrS => "ashr",
                    _ => "lshr",
                };
                self.bin(o, ll, &a.v, &m)
            }
            IntOp::Rotl | IntOp::Rotr => {
                let name = if op == IntOp::Rotl { "fshl" } else { "fshr" };
                self.intr.insert(format!("declare {ll} @llvm.{name}.{ll}({ll}, {ll}, {ll})"));
                let r = self.t();
                self.line(format!("{r} = call {ll} @llvm.{name}.{ll}({ll} {}, {ll} {}, {ll} {})", a.v, a.v, b.v));
                r
            }
            IntOp::DivS | IntOp::DivU | IntOp::RemS | IntOp::RemU => {
                let z = self.t();
                self.line(format!("{z} = icmp eq {ll} {}, 0", b.v));
                self.guard(&z, "divzero");
                match op {
                    IntOp::DivS => {
                        let min = if w == Width::W32 { i64::from(i32::MIN) } else { i64::MIN };
                        let am = self.t();
                        self.line(format!("{am} = icmp eq {ll} {}, {min}", a.v));
                        let bm = self.t();
                        self.line(format!("{bm} = icmp eq {ll} {}, -1", b.v));
                        let both = self.t();
                        self.line(format!("{both} = and i1 {am}, {bm}"));
                        self.guard(&both, "divrange");
                        self.bin("sdiv", ll, &a.v, &b.v)
                    }
                    IntOp::DivU => self.bin("udiv", ll, &a.v, &b.v),
                    IntOp::RemS => {
                        // The one case wasm answers and LLVM calls undefined:
                        // the smallest value taken modulo -1 is zero, and
                        // `srem` of that pair is poison.
                        let bm = self.t();
                        self.line(format!("{bm} = icmp eq {ll} {}, -1", b.v));
                        let safe = self.t();
                        self.line(format!("{safe} = select i1 {bm}, {ll} 1, {ll} {}", b.v));
                        let r0 = self.bin("srem", ll, &a.v, &safe);
                        let r = self.t();
                        self.line(format!("{r} = select i1 {bm}, {ll} 0, {ll} {r0}"));
                        r
                    }
                    _ => self.bin("urem", ll, &a.v, &b.v),
                }
            }
            _ => return Err(Refusal::at(self.code.offset, format!("an integer operation this compiler does not build: {op:?}"))),
        };
        self.push(r, ty);
        Ok(())
    }

    pub(super) fn bin(&mut self, op: &str, ll: &str, a: &str, b: &str) -> String {
        let r = self.t();
        self.line(format!("{r} = {op} {ll} {a}, {b}"));
        r
    }

    fn float_op(&mut self, op: FloatOp, w: Width) -> WResult<()> {
        let ll = w.float_ll();
        let ty = if w == Width::W32 { ValTy::F32 } else { ValTy::F64 };
        let pred = match op {
            FloatOp::Eq => Some("oeq"),
            // A comparison for inequality is true where either side is a NaN,
            // which is the one predicate here that is unordered.
            FloatOp::Ne => Some("une"),
            FloatOp::Lt => Some("olt"),
            FloatOp::Gt => Some("ogt"),
            FloatOp::Le => Some("ole"),
            FloatOp::Ge => Some("oge"),
            _ => None,
        };
        if let Some(p) = pred {
            let (a, b) = self.pop2_t(ty)?;
            let c = self.t();
            self.line(format!("{c} = fcmp {p} {ll} {}, {}", a.v, b.v));
            self.bool_to_i32(&c);
            return Ok(());
        }
        let unary = matches!(
            op,
            FloatOp::Abs | FloatOp::Neg | FloatOp::Ceil | FloatOp::Floor
                | FloatOp::Trunc | FloatOp::Nearest | FloatOp::Sqrt
        );
        let r = if unary {
            let a = self.pop_t(ty)?;
            match op {
                FloatOp::Neg => {
                    let r = self.t();
                    self.line(format!("{r} = fneg {ll} {}", a.v));
                    r
                }
                FloatOp::Abs => self.unary_intr(&format!("llvm.fabs.{}", suffix(w)), ll, &a.v),
                FloatOp::Ceil => self.unary_intr(&format!("llvm.ceil.{}", suffix(w)), ll, &a.v),
                FloatOp::Floor => self.unary_intr(&format!("llvm.floor.{}", suffix(w)), ll, &a.v),
                FloatOp::Trunc => self.unary_intr(&format!("llvm.trunc.{}", suffix(w)), ll, &a.v),
                // Ties to even, which is what wasm's `nearest` is and what
                // `round` is not.
                FloatOp::Nearest => self.unary_intr(&format!("llvm.roundeven.{}", suffix(w)), ll, &a.v),
                _ => self.unary_intr(&format!("llvm.sqrt.{}", suffix(w)), ll, &a.v),
            }
        } else {
            let (a, b) = self.pop2_t(ty)?;
            match op {
                FloatOp::Add => self.bin("fadd", ll, &a.v, &b.v),
                FloatOp::Sub => self.bin("fsub", ll, &a.v, &b.v),
                FloatOp::Mul => self.bin("fmul", ll, &a.v, &b.v),
                FloatOp::Div => self.bin("fdiv", ll, &a.v, &b.v),
                // `minimum` and `maximum` are the IEEE-754 2019 pair: a NaN
                // wins and -0 is below +0, which is what wasm says and what
                // `minnum` does not.
                FloatOp::Min | FloatOp::Max => {
                    let n = if op == FloatOp::Min { "minimum" } else { "maximum" };
                    let name = format!("llvm.{n}.{}", suffix(w));
                    self.intr.insert(format!("declare {ll} @{name}({ll}, {ll})"));
                    let r = self.t();
                    self.line(format!("{r} = call {ll} @{name}({ll} {}, {ll} {})", a.v, b.v));
                    r
                }
                _ => {
                    let name = format!("llvm.copysign.{}", suffix(w));
                    self.intr.insert(format!("declare {ll} @{name}({ll}, {ll})"));
                    let r = self.t();
                    self.line(format!("{r} = call {ll} @{name}({ll} {}, {ll} {})", a.v, b.v));
                    r
                }
            }
        };
        self.push(r, ty);
        Ok(())
    }
}

fn suffix(w: Width) -> &'static str {
    match w {
        Width::W32 => "f32",
        Width::W64 => "f64",
    }
}

// ---------------------------------------------------------- conversions

/// A float constant, written as the bit pattern LLVM wants. A `float` literal
/// is spelled as the double it widens to, so both go through one function and
/// neither depends on how a decimal string is parsed twice.
fn fconst(w: Width, bits32: u32, bits64: u64) -> String {
    match w {
        Width::W32 => format!("0x{:016X}", f64::from(f32::from_bits(bits32)).to_bits()),
        Width::W64 => format!("0x{bits64:016X}"),
    }
}

/// What a trapping truncation admits, at each of the eight pairs.
///
/// The low bound is written as the trap test rather than the accept test,
/// because whether it is `<` or `<=` differs by whether the source type can
/// hold anything between the bound and the smallest integer: an `f64` holds
/// -2147483648.5, which truncates into range, and an `f32` does not.
fn trunc_bounds(from: Width, to: Width, signed: bool) -> (&'static str, String, String) {
    match (from, to, signed) {
        // f32
        (Width::W32, Width::W32, true) => (
            "ult",
            fconst(from, 0xCF00_0000, 0),
            fconst(from, 0x4F00_0000, 0),
        ),
        (Width::W32, Width::W32, false) => (
            "ule",
            fconst(from, 0xBF80_0000, 0),
            fconst(from, 0x4F80_0000, 0),
        ),
        (Width::W32, Width::W64, true) => (
            "ult",
            fconst(from, 0xDF00_0000, 0),
            fconst(from, 0x5F00_0000, 0),
        ),
        (Width::W32, Width::W64, false) => (
            "ule",
            fconst(from, 0xBF80_0000, 0),
            fconst(from, 0x5F80_0000, 0),
        ),
        // f64
        (Width::W64, Width::W32, true) => (
            "ule",
            fconst(from, 0, 0xC1E0_0000_0020_0000),
            fconst(from, 0, 0x41E0_0000_0000_0000),
        ),
        (Width::W64, Width::W32, false) => (
            "ule",
            fconst(from, 0, 0xBFF0_0000_0000_0000),
            fconst(from, 0, 0x41F0_0000_0000_0000),
        ),
        (Width::W64, Width::W64, true) => (
            "ult",
            fconst(from, 0, 0xC3E0_0000_0000_0000),
            fconst(from, 0, 0x43E0_0000_0000_0000),
        ),
        (Width::W64, Width::W64, false) => (
            "ule",
            fconst(from, 0, 0xBFF0_0000_0000_0000),
            fconst(from, 0, 0x43F0_0000_0000_0000),
        ),
    }
}

impl Gen<'_> {
    fn convert(&mut self, op: CvtOp) -> WResult<()> {
        let want = match op {
            CvtOp::I32WrapI64 | CvtOp::F64ReinterpretI64 => ValTy::I64,
            CvtOp::I64ExtendI32 { .. } | CvtOp::F32ReinterpretI32 => ValTy::I32,
            CvtOp::TruncF { from, .. } | CvtOp::TruncSatF { from, .. } => {
                if from == Width::W32 { ValTy::F32 } else { ValTy::F64 }
            }
            CvtOp::ConvertI { from, .. } => {
                if from == Width::W32 { ValTy::I32 } else { ValTy::I64 }
            }
            CvtOp::F32DemoteF64 => ValTy::F64,
            CvtOp::F64PromoteF32 | CvtOp::I32ReinterpretF32 => ValTy::F32,
            CvtOp::I64ReinterpretF64 => ValTy::F64,
        };
        let a = self.pop_t(want)?;
        match op {
            CvtOp::I32WrapI64 => {
                let r = self.t();
                self.line(format!("{r} = trunc i64 {} to i32", a.v));
                self.push(r, ValTy::I32);
            }
            CvtOp::I64ExtendI32 { signed } => {
                let o = if signed { "sext" } else { "zext" };
                let r = self.t();
                self.line(format!("{r} = {o} i32 {} to i64", a.v));
                self.push(r, ValTy::I64);
            }
            CvtOp::ConvertI { from, to, signed } => {
                let o = if signed { "sitofp" } else { "uitofp" };
                let r = self.t();
                self.line(format!("{r} = {o} {} {} to {}", from.ll(), a.v, to.float_ll()));
                self.push(r, if to == Width::W32 { ValTy::F32 } else { ValTy::F64 });
            }
            CvtOp::F32DemoteF64 => {
                let r = self.t();
                self.line(format!("{r} = fptrunc double {} to float", a.v));
                self.push(r, ValTy::F32);
            }
            CvtOp::F64PromoteF32 => {
                let r = self.t();
                self.line(format!("{r} = fpext float {} to double", a.v));
                self.push(r, ValTy::F64);
            }
            CvtOp::I32ReinterpretF32 => self.bitcast(&a.v, "float", "i32", ValTy::I32),
            CvtOp::I64ReinterpretF64 => self.bitcast(&a.v, "double", "i64", ValTy::I64),
            CvtOp::F32ReinterpretI32 => self.bitcast(&a.v, "i32", "float", ValTy::F32),
            CvtOp::F64ReinterpretI64 => self.bitcast(&a.v, "i64", "double", ValTy::F64),
            CvtOp::TruncF { from, to, signed } => {
                let fll = from.float_ll();
                let (pred, lo, hi) = trunc_bounds(from, to, signed);
                // Both tests are unordered, so a NaN fails each of them and
                // reaches the same trap an out-of-range value does. That is
                // one message in node for both, which is why it is one here.
                let l = self.t();
                self.line(format!("{l} = fcmp {pred} {fll} {}, {lo}", a.v));
                let h = self.t();
                self.line(format!("{h} = fcmp uge {fll} {}, {hi}", a.v));
                let bad = self.t();
                self.line(format!("{bad} = or i1 {l}, {h}"));
                self.guard(&bad, "badconv");
                let o = if signed { "fptosi" } else { "fptoui" };
                let r = self.t();
                self.line(format!("{r} = {o} {fll} {} to {}", a.v, to.ll()));
                self.push(r, if to == Width::W32 { ValTy::I32 } else { ValTy::I64 });
            }
            CvtOp::TruncSatF { from, to, signed } => {
                let name = format!(
                    "llvm.fpto{}.sat.{}.{}",
                    if signed { "si" } else { "ui" },
                    to.ll(),
                    suffix(from)
                );
                self.intr.insert(format!("declare {} @{name}({})", to.ll(), from.float_ll()));
                let r = self.t();
                self.line(format!("{r} = call {} @{name}({} {})", to.ll(), from.float_ll(), a.v));
                self.push(r, if to == Width::W32 { ValTy::I32 } else { ValTy::I64 });
            }
        }
        Ok(())
    }

    fn bitcast(&mut self, v: &str, from: &str, to: &str, ty: ValTy) {
        let r = self.t();
        self.line(format!("{r} = bitcast {from} {v} to {to}"));
        self.push(r, ty);
    }
}

// --------------------------------------------------------------- tables

/// The three arrays a table is, read once for an operation. A grow past the
/// capacity moves all three, so nothing keeps them across one.
struct Bases {
    idx: String,
    ty: String,
    fp: String,
}

impl Gen<'_> {
    /// The type an index into a table is, which every operand naming one is
    /// checked against: `i64` for a 64-bit table.
    fn table_index_ty(&self, table: u32) -> ValTy {
        if self.m.table_at(table).is_some_and(|(_, l)| l.index64) { ValTy::I64 } else { ValTy::I32 }
    }

    fn table_named(&self, table: u32) -> WResult<(ValTy, Limits)> {
        self.m.table_at(table).ok_or_else(|| {
            Refusal::at(self.code.offset, format!("an instruction naming table {table}, which this module does not have"))
        })
    }

    /// A popped index into the table, as an `i64` whichever width it names.
    fn table_index(&mut self, table: u32) -> WResult<String> {
        self.table_named(table)?;
        let v = self.pop_t(self.table_index_ty(table))?;
        Ok(self.table_wide(table, &v.v))
    }

    fn table_wide(&mut self, table: u32, v: &str) -> String {
        if self.table_index_ty(table) == ValTy::I64 {
            return v.to_string();
        }
        let t = self.t();
        self.line(format!("{t} = zext i32 {v} to i64"));
        t
    }

    /// An `i64` answered at the table's own index width.
    fn table_narrow(&mut self, table: u32, v: &str) -> (String, ValTy) {
        if self.table_index_ty(table) == ValTy::I64 {
            return (v.to_string(), ValTy::I64);
        }
        let t = self.t();
        self.line(format!("{t} = trunc i64 {v} to i32"));
        (t, ValTy::I32)
    }

    /// The most entries the table may hold: its own maximum where that is
    /// under node's limit, and node's limit otherwise.
    fn table_limit(&self, table: u32) -> i64 {
        let Some((_, l)) = self.m.table_at(table) else { return 0 };
        l.max.map_or(MAX_TABLE, |m| m.min(MAX_TABLE)) as i64
    }

    fn table_field(&mut self, table: u32, field: u32) -> String {
        let ts = self.inst.table_sym(table);
        let p = self.t();
        self.line(format!("{p} = getelementptr inbounds %TsWasmTable, ptr @{ts}, i32 0, i32 {field}"));
        p
    }

    fn table_len(&mut self, table: u32) -> String {
        let p = self.table_field(table, 3);
        let n = self.t();
        self.line(format!("{n} = load i64, ptr {p}"));
        n
    }

    fn table_base(&mut self, table: u32, field: u32) -> String {
        let p = self.table_field(table, field);
        let b = self.t();
        self.line(format!("{b} = load ptr, ptr {p}"));
        b
    }

    fn table_bases(&mut self, table: u32) -> Bases {
        Bases { idx: self.table_base(table, 0), ty: self.table_base(table, 1), fp: self.table_base(table, 2) }
    }

    /// An index checked against the table's current size.
    fn table_bounds(&mut self, table: u32, i: &str) {
        let n = self.table_len(table);
        let bad = self.t();
        self.line(format!("{bad} = icmp uge i64 {i}, {n}"));
        self.guard(&bad, "tableoob");
    }

    /// `[at, at + n)` checked against a size, without forming the sum, which
    /// two 64-bit operands could carry past what an `i64` holds.
    fn table_range(&mut self, at: &str, n: &str, len: &str) {
        self.range_within(at, n, len, "tableoob");
    }

    fn range_within(&mut self, at: &str, n: &str, len: &str, slug: &'static str) {
        let past = self.t();
        self.line(format!("{past} = icmp ugt i64 {at}, {len}"));
        let room = self.t();
        self.line(format!("{room} = sub i64 {len}, {at}"));
        let over = self.t();
        self.line(format!("{over} = icmp ugt i64 {n}, {room}"));
        let bad = self.t();
        self.line(format!("{bad} = or i1 {past}, {over}"));
        self.guard(&bad, slug);
    }

    fn table_get(&mut self, table: u32) -> WResult<()> {
        let i = self.table_index(table)?;
        self.table_bounds(table, &i);
        let base = self.table_base(table, 0);
        let p = self.t();
        self.line(format!("{p} = getelementptr inbounds i32, ptr {base}, i64 {i}"));
        let v = self.t();
        self.line(format!("{v} = load i32, ptr {p}"));
        self.push(v, ValTy::FuncRef);
        Ok(())
    }

    /// Writing one entry: the function's number, its canonical type and its
    /// address, all read out of the module's own constant tables so a
    /// `funcref` value stays the number and nothing is allocated for one.
    fn write_entry(&mut self, b: &Bases, at: &str, f: &str) {
        let id = self.inst.id;
        let null = self.t();
        self.line(format!("{null} = icmp eq i32 {f}, -1"));
        let safe = self.t();
        self.line(format!("{safe} = select i1 {null}, i32 0, i32 {f}"));
        let fi = self.t();
        self.line(format!("{fi} = zext i32 {safe} to i64"));

        let typ = self.t();
        self.line(format!("{typ} = getelementptr inbounds i32, ptr @ts.wasm.{id}.ftype, i64 {fi}"));
        let tv = self.t();
        self.line(format!("{tv} = load i32, ptr {typ}"));
        let tv1 = self.t();
        self.line(format!("{tv1} = add i32 {tv}, 1"));
        let tw = self.t();
        self.line(format!("{tw} = select i1 {null}, i32 0, i32 {tv1}"));

        let fpp = self.t();
        self.line(format!("{fpp} = getelementptr inbounds ptr, ptr @ts.wasm.{id}.fptr, i64 {fi}"));
        let fv = self.t();
        self.line(format!("{fv} = load ptr, ptr {fpp}"));

        let a = self.t();
        self.line(format!("{a} = getelementptr inbounds i32, ptr {}, i64 {at}", b.idx));
        self.line(format!("store i32 {f}, ptr {a}"));
        let c = self.t();
        self.line(format!("{c} = getelementptr inbounds i32, ptr {}, i64 {at}", b.ty));
        self.line(format!("store i32 {tw}, ptr {c}"));
        let d = self.t();
        self.line(format!("{d} = getelementptr inbounds ptr, ptr {}, i64 {at}", b.fp));
        self.line(format!("store ptr {fv}, ptr {d}"));
    }

    /// One entry moved between two tables as its three words, which is what
    /// keeps an entry another instance wrote the same entry.
    fn copy_entry(&mut self, from: &Bases, at: &str, to: &Bases, dst: &str) {
        for (ll, src, dest) in [("i32", &from.idx, &to.idx), ("i32", &from.ty, &to.ty), ("ptr", &from.fp, &to.fp)] {
            let p = self.t();
            self.line(format!("{p} = getelementptr inbounds {ll}, ptr {src}, i64 {at}"));
            let v = self.t();
            self.line(format!("{v} = load {ll}, ptr {p}"));
            let q = self.t();
            self.line(format!("{q} = getelementptr inbounds {ll}, ptr {dest}, i64 {dst}"));
            self.line(format!("store {ll} {v}, ptr {q}"));
        }
    }

    fn table_set(&mut self, table: u32) -> WResult<()> {
        let val = self.pop_t(ValTy::FuncRef)?;
        let i = self.table_index(table)?;
        self.table_bounds(table, &i);
        let b = self.table_bases(table);
        self.write_entry(&b, &i, &val.v);
        Ok(())
    }

    fn table_size(&mut self, table: u32) -> WResult<()> {
        self.table_named(table)?;
        let n = self.table_len(table);
        let (v, t) = self.table_narrow(table, &n);
        self.push(v, t);
        Ok(())
    }

    fn table_grow(&mut self, table: u32) -> WResult<()> {
        let d = self.table_index(table)?;
        let val = self.pop_t(ValTy::FuncRef)?;
        let limit = self.table_limit(table);
        let old = self.table_len(table);
        let room = self.t();
        self.line(format!("{room} = sub i64 {limit}, {old}"));
        let over = self.t();
        self.line(format!("{over} = icmp ugt i64 {d}, {room}"));
        let no = self.label("nogrow");
        let check = self.label("growcap");
        let more = self.label("growmore");
        let yes = self.label("grow");
        let done = self.label("grown");
        let slot = self.slot("i64");
        self.line(format!("br i1 {over}, label %{no}, label %{check}"));
        self.open(&check);
        let want = self.t();
        self.line(format!("{want} = add nuw i64 {old}, {d}"));
        let capp = self.table_field(table, 4);
        let cap = self.t();
        self.line(format!("{cap} = load i64, ptr {capp}"));
        let fits = self.t();
        self.line(format!("{fits} = icmp ule i64 {want}, {cap}"));
        self.line(format!("br i1 {fits}, label %{yes}, label %{more}"));
        // Twice the capacity, at least what is wanted and at most the
        // limit, so a table grown an entry at a time is moved a logarithmic
        // number of times rather than once per entry.
        self.open(&more);
        let twice = self.t();
        self.line(format!("{twice} = shl i64 {cap}, 1"));
        let enough = self.t();
        self.line(format!("{enough} = icmp ugt i64 {twice}, {want}"));
        let big = self.t();
        self.line(format!("{big} = select i1 {enough}, i64 {twice}, i64 {want}"));
        let capped = self.t();
        self.line(format!("{capped} = icmp ugt i64 {big}, {limit}"));
        let next = self.t();
        self.line(format!("{next} = select i1 {capped}, i64 {limit}, i64 {big}"));
        let ts = self.inst.table_sym(table);
        self.rt.insert("ts_wasm_table_reserve");
        let ok = self.t();
        self.line(format!("{ok} = call i32 @ts_wasm_table_reserve(ptr @{ts}, i64 {next})"));
        let got = self.t();
        self.line(format!("{got} = icmp ne i32 {ok}, 0"));
        self.line(format!("br i1 {got}, label %{yes}, label %{no}"));
        self.open(&no);
        self.line(format!("store i64 -1, ptr {slot}"));
        self.line(format!("br label %{done}"));
        self.open(&yes);
        let np = self.table_field(table, 3);
        self.line(format!("store i64 {want}, ptr {np}"));
        self.line(format!("store i64 {old}, ptr {slot}"));
        // The new entries hold the value the instruction was given, through
        // the arrays as they are after the move.
        let b = self.table_bases(table);
        self.loop_over(&old, &want, |g, cur| g.write_entry(&b, cur, &val.v));
        self.line(format!("br label %{done}"));
        self.open(&done);
        let r = self.t();
        self.line(format!("{r} = load i64, ptr {slot}"));
        let (v, t) = self.table_narrow(table, &r);
        self.push(v, t);
        Ok(())
    }

    fn table_fill(&mut self, table: u32) -> WResult<()> {
        let n = self.table_index(table)?;
        let val = self.pop_t(ValTy::FuncRef)?;
        let at = self.table_index(table)?;
        let len = self.table_len(table);
        self.table_range(&at, &n, &len);
        let end = self.t();
        self.line(format!("{end} = add nuw i64 {at}, {n}"));
        let b = self.table_bases(table);
        self.loop_over(&at, &end, |g, cur| g.write_entry(&b, cur, &val.v));
        Ok(())
    }

    fn table_copy(&mut self, dst: u32, src: u32) -> WResult<()> {
        // The count is at the narrower of the two widths.
        let n = if self.table_index_ty(dst) == ValTy::I64 && self.table_index_ty(src) == ValTy::I64 {
            self.table_index(dst)?
        } else {
            self.table_named(dst)?;
            self.table_named(src)?;
            let v = self.pop_t(ValTy::I32)?;
            let t = self.t();
            self.line(format!("{t} = zext i32 {} to i64", v.v));
            t
        };
        let s = self.table_index(src)?;
        let d = self.table_index(dst)?;
        let dl = self.table_len(dst);
        self.table_range(&d, &n, &dl);
        let sl = self.table_len(src);
        self.table_range(&s, &n, &sl);
        let from = self.table_bases(src);
        let to = self.table_bases(dst);
        // Forwards where the destination is below the source and backwards
        // otherwise, so two ranges of one table that overlap read every
        // entry before it is written, which is what the specification asks
        // and what a `memmove` does.
        let fwd = self.label("cpyf");
        let bwd = self.label("cpyb");
        let done = self.label("cpyd");
        let below = self.t();
        self.line(format!("{below} = icmp ule i64 {d}, {s}"));
        self.line(format!("br i1 {below}, label %{fwd}, label %{bwd}"));
        self.open(&fwd);
        self.loop_over("0", &n, |g, k| {
            let si = g.t();
            g.line(format!("{si} = add nuw i64 {s}, {k}"));
            let di = g.t();
            g.line(format!("{di} = add nuw i64 {d}, {k}"));
            g.copy_entry(&from, &si, &to, &di);
        });
        self.line(format!("br label %{done}"));
        self.open(&bwd);
        let last = self.t();
        self.line(format!("{last} = sub i64 {n}, 1"));
        self.loop_over("0", &n, |g, k| {
            let j = g.t();
            g.line(format!("{j} = sub i64 {last}, {k}"));
            let si = g.t();
            g.line(format!("{si} = add nuw i64 {s}, {j}"));
            let di = g.t();
            g.line(format!("{di} = add nuw i64 {d}, {j}"));
            g.copy_entry(&from, &si, &to, &di);
        });
        self.line(format!("br label %{done}"));
        self.open(&done);
        Ok(())
    }

    fn table_init(&mut self, seg: u32, table: u32) -> WResult<()> {
        let Some(e) = self.m.elems.get(seg as usize) else {
            return Err(Refusal::at(self.code.offset, format!("`table.init` naming segment {seg}, which this module does not have")));
        };
        let has = e.passive && !e.funcs.is_empty();
        let n = self.pop_t(ValTy::I32)?;
        let s = self.pop_t(ValTy::I32)?;
        let d = self.table_index(table)?;
        // The source is an offset into the segment, which is 32 bits
        // whatever the table's indices are.
        let cnt = self.t();
        self.line(format!("{cnt} = zext i32 {} to i64", n.v));
        let soff = self.t();
        self.line(format!("{soff} = zext i32 {} to i64", s.v));
        let len = self.table_len(table);
        self.table_range(&d, &cnt, &len);
        let id = self.inst.id;
        let el = self.t();
        self.line(format!("{el} = load i64, ptr @ts.wasm.{id}.el{seg}"));
        self.range_within(&soff, &cnt, &el, "elemoob");
        let base = if has { format!("@ts.wasm.{id}.e{seg}") } else { "null".to_string() };
        let b = self.table_bases(table);
        self.loop_over("0", &cnt, |g, k| {
            let si = g.t();
            g.line(format!("{si} = add nuw i64 {soff}, {k}"));
            let p = g.t();
            g.line(format!("{p} = getelementptr inbounds i32, ptr {base}, i64 {si}"));
            let v = g.t();
            g.line(format!("{v} = load i32, ptr {p}"));
            let di = g.t();
            g.line(format!("{di} = add nuw i64 {d}, {k}"));
            g.write_entry(&b, &di, &v);
        });
        Ok(())
    }

    /// A counted loop over `[from, to)`, for the table operations that have to
    /// walk entries one at a time because each carries three words.
    fn loop_over(&mut self, from: &str, to: &str, mut body: impl FnMut(&mut Self, &str)) {
        let head = self.label("lh");
        let inner = self.label("lb");
        let done = self.label("ld");
        let iv = self.slot("i64");
        self.line(format!("store i64 {from}, ptr {iv}"));
        self.line(format!("br label %{head}"));
        self.open(&head);
        let cur = self.t();
        self.line(format!("{cur} = load i64, ptr {iv}"));
        let more = self.t();
        self.line(format!("{more} = icmp ult i64 {cur}, {to}"));
        self.line(format!("br i1 {more}, label %{inner}, label %{done}"));
        self.open(&inner);
        body(self, &cur);
        let nx = self.t();
        self.line(format!("{nx} = add nuw nsw i64 {cur}, 1"));
        self.line(format!("store i64 {nx}, ptr {iv}"));
        self.line(format!("br label %{head}"));
        self.open(&done);
        self.free.entry("i64").or_default().push(iv);
    }
}

// -------------------------------------------------- instantiation and exports

/// The function that builds the module's state, run before the program's own
/// first statement in the order the imports were resolved.
fn init_fn(inst: &Instance, e: &mut Emitted) -> WResult<String> {
    let m = &inst.module;
    let id = inst.id;
    let mut b = String::new();
    let mut n = 0u32;
    let mut t = || {
        n += 1;
        format!("%i{n}")
    };
    let mut unwinds = false;

    for k in 0..m.total_memories() {
        if !inst.owns_memory(k) {
            continue;
        }
        let Some((min, max)) = mem_pages(m, k) else { continue };
        let shared = m.memory_at(k).is_some_and(|l| l.shared);
        let ctor = if shared { "ts_wasm_mem_new_shared" } else { "ts_wasm_mem_new" };
        e.rt_used.insert(ctor);
        let v = t();
        let _ = writeln!(b, "  {v} = call ptr @{ctor}(i64 {min}, i64 {max})");
        let _ = writeln!(b, "  store ptr {v}, ptr @ts.wasm.{id}.mem{k}");
    }
    // An imported global's value, copied from its owner, which was started
    // first.
    for (k, g) in m.globals.iter().enumerate() {
        let ConstExpr::Global(src) = g.init else { continue };
        let index = m.imported_globals + k as u32;
        let v = t();
        let _ = writeln!(b, "  {v} = load {}, ptr @{}", g.ty.ll(), inst.global_symbol(src));
        let _ = writeln!(b, "  store {} {v}, ptr @{}", g.ty.ll(), inst.global_symbol(index));
    }
    for k in 0..m.total_memories() {
        let Some((min, _)) = mem_pages(m, k) else { continue };
        if !m.datas.iter().any(|d| d.memory == k && d.offset.is_some()) {
            continue;
        }
        let v = t();
        let _ = writeln!(b, "  {v} = load ptr, ptr @{}", inst.mem_sym(k));
        let bytes = min.saturating_mul(PAGE);
        let bp = t();
        let _ = writeln!(b, "  {bp} = getelementptr inbounds %TsWasmMemory, ptr {v}, i32 0, i32 2");
        let buf = t();
        let _ = writeln!(b, "  {buf} = load ptr, ptr {bp}");
        let dp = t();
        let _ = writeln!(b, "  {dp} = getelementptr inbounds %TsBuffer, ptr {buf}, i32 0, i32 4");
        let data = t();
        let _ = writeln!(b, "  {data} = load ptr, ptr {dp}");
        for (j, d) in m.datas.iter().enumerate() {
            if d.memory != k {
                continue;
            }
            let Some(off) = d.offset else { continue };
            let at = match off {
                ConstExpr::I32(v) => i64::from(v),
                ConstExpr::I64(v) => v,
                _ => return Err(Refusal::at(0, "a data segment whose offset is not a constant")),
            };
            // The offsets and the initial size are both known here, so a
            // segment that does not fit is a compile error rather than a trap
            // the program finds at startup.
            if at < 0 || (at as u64).saturating_add(d.bytes.len() as u64) > bytes {
                return Err(Refusal::at(
                    0,
                    format!(
                        "a data segment writing {at}..{} of a memory of {bytes} bytes",
                        (at as u64).saturating_add(d.bytes.len() as u64)
                    ),
                ));
            }
            if d.bytes.is_empty() {
                continue;
            }
            let p = t();
            let _ = writeln!(b, "  {p} = getelementptr inbounds i8, ptr {data}, i64 {at}");
            e.intrinsics.insert("declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i1)".into());
            let _ = writeln!(
                b,
                "  call void @llvm.memcpy.p0.p0.i64(ptr align 1 {p}, ptr align 1 @ts.wasm.{id}.d{j}, i64 {}, i1 false)",
                d.bytes.len()
            );
        }
    }
    if m.total_memories() == 0 && m.datas.iter().any(|d| d.offset.is_some()) {
        return Err(Refusal::at(0, "a data segment in a module with no memory"));
    }

    if let Some(s) = m.start {
        let ty = m
            .func_ty(s)
            .ok_or_else(|| Refusal::at(0, format!("a start function {s}, which this module does not have")))?;
        if !ty.params.is_empty() || !ty.results.is_empty() {
            return Err(Refusal::at(0, "a start function that takes or answers a value"));
        }
        let _ = writeln!(b, "  call void @{}()", inst.func_sym(s));
        unwinds = true;
    }
    // The snapshot every global export answers, taken once the module has
    // finished starting.
    for (k, ex) in m.exports.iter().enumerate() {
        if ex.kind != ExternKind::Global {
            continue;
        }
        let Some((ty, _)) = m.global_ty(ex.index) else { continue };
        let v = t();
        let _ = writeln!(b, "  {v} = load {}, ptr @{}", ty.ll(), inst.global_symbol(ex.index));
        let _ = writeln!(b, "  store {} {v}, ptr @ts.wasm.{id}.gs{k}", ty.ll());
    }
    e.unwinds |= unwinds;
    if unwinds {
        e.unwinding.push(inst.init_symbol());
    }
    let attrs = if unwinds { "#3" } else { "#2" };
    Ok(format!(
        "\ndefine internal void @{}() {attrs} {{\nentry:\n{b}  ret void\n}}\n",
        inst.init_symbol()
    ))
}

/// A threaded module's two entry points for the host: the thunk its
/// `wasi.thread-spawn` import is bound to, and the function a new thread
/// runs, which is the module's start function and then `wasi_thread_start`,
/// exactly what a fresh instance over the same memory would run. A trap or
/// a throw nothing in the thread catches is reported the way the main
/// thread reports one, and ends the program.
fn threads_ir(inst: &Instance, e: &mut Emitted) -> WResult<String> {
    let m = &inst.module;
    let Some(spawn) = inst.spawn_symbol() else { return Ok(String::new()) };
    let id = inst.id;
    let Some(entry) = m.export("wasi_thread_start") else {
        return Err(Refusal::at(0, "a module importing `wasi.thread-spawn` and exporting no `wasi_thread_start`"));
    };
    let want = FuncTy { params: vec![ValTy::I32, ValTy::I32], results: Vec::new() };
    if entry.kind != ExternKind::Func || m.func_ty(entry.index) != Some(&want) {
        return Err(Refusal::at(entry.offset, "a `wasi_thread_start` that does not take a thread id and an argument"));
    }
    let mem = inst.mem_sym(0);
    let thread = format!("ts.wasm.{id}.thread");
    let mut out = String::new();
    e.rt_used.insert("ts_wasi_thread_spawn");
    e.rt_used.insert("ts_exc_uncaught");
    e.personality = true;
    e.unwinds = true;
    let _ = writeln!(out, "
define internal i32 @{spawn}(i32 %arg) #3 {{
entry:");
    let _ = writeln!(out, "  %m = load ptr, ptr @{mem}");
    let _ = writeln!(out, "  %r = call i32 @ts_wasi_thread_spawn(ptr %m, ptr @{thread}, i32 %arg)");
    let _ = writeln!(out, "  ret i32 %r
}}");
    let _ = writeln!(out, "
define internal void @{thread}(i32 %tid, i32 %arg) #3 personality ptr @tsi_personality {{
entry:");
    let mut next = "run".to_string();
    if let Some(s) = m.start {
        let _ = writeln!(out, "  invoke void @{}() to label %run unwind label %pad", inst.func_sym(s));
        let _ = writeln!(out, "run:");
        next = "done".to_string();
    }
    let _ = writeln!(out, "  invoke void @{}(i32 %tid, i32 %arg) to label %{next} unwind label %pad", inst.func_sym(entry.index));
    let _ = writeln!(out, "{next}:
  ret void");
    let _ = writeln!(out, "pad:
  %lp = landingpad {{ ptr, i32 }} catch ptr null");
    let _ = writeln!(out, "  %eh = extractvalue {{ ptr, i32 }} %lp, 0");
    let _ = writeln!(out, "  call void @ts_exc_uncaught(ptr %eh)
  unreachable
}}");
    e.unwinding.push(spawn);
    Ok(out)
}

/// The two things an import bound to a source module needs written: a thunk
/// per imported function, calling the export through the value thunk every
/// named function has, so the numbers cross as doubles and whichever
/// representation the function keeps its parameters in is its own affair;
/// and a binder per imported memory, which checks the memory the program
/// made against the limits the module declared and puts it in the storage
/// every access reads.
fn imports_ir(inst: &Instance, e: &mut Emitted, resolve: Resolve<'_>) -> WResult<String> {
    let m = &inst.module;
    let id = inst.id;
    let mut out = String::new();
    let mut funcs = 0u32;
    let mut mems = 0u32;
    for (k, imp) in m.imports.iter().enumerate() {
        let bind = inst.binds.get(k);
        match imp.ty {
            ExternTy::Func(t) => {
                let f = funcs;
                funcs += 1;
                let Some(Bind::Module { file, name }) = bind else { continue };
                let Some((key, sig)) = resolve(*file, name) else {
                    return Err(Refusal::at(imp.offset, format!("`{}.{}` is not a function that module exports", imp.module, imp.name)));
                };
                let ty = m.types.get(t as usize).cloned().unwrap_or_default();
                let sym = format!("ts.wasm.{id}.imp{k}");
                let params: Vec<String> = ty.params.iter().enumerate().map(|(i, p)| format!("{} %a{i}", p.ll())).collect();
                let _ = writeln!(out, "
define internal {} @{sym}({}) #3 {{
entry:", ret_ll(&ty.results), params.join(", "));
                let mut args = vec!["ptr null".to_string()];
                for (i, p) in ty.params.iter().enumerate() {
                    let v = match p {
                        ValTy::I32 => {
                            let _ = writeln!(out, "  %d{i} = sitofp i32 %a{i} to double");
                            format!("double %d{i}")
                        }
                        ValTy::I64 => {
                            e.rt_used.insert("ts_bigint_from_i64");
                            let _ = writeln!(out, "  %d{i} = call ptr @ts_bigint_from_i64(i64 %a{i})");
                            format!("ptr %d{i}")
                        }
                        ValTy::F32 => {
                            let _ = writeln!(out, "  %d{i} = fpext float %a{i} to double");
                            format!("double %d{i}")
                        }
                        ValTy::F64 => format!("double %a{i}"),
                        other => {
                            return Err(Refusal::at(imp.offset, format!("`{}.{}` takes a `{}`, which has no TypeScript type here", imp.module, imp.name, other.name())))
                        }
                    };
                    args.push(v);
                }
                args.push(format!("i64 {}", ty.params.len()));
                let thunk = format!("ts.{key}.thunk");
                let ret = sig.call_result();
                let outer = if ret.is_num() { "double" } else { ret.ll_ret() };
                match ty.results.first() {
                    None => {
                        if ret == crate::ty::Ty::Void {
                            let _ = writeln!(out, "  call void @{thunk}({})", args.join(", "));
                        } else {
                            let _ = writeln!(out, "  %r = call {outer} @{thunk}({})", args.join(", "));
                        }
                        let _ = writeln!(out, "  ret void");
                    }
                    Some(r) => {
                        let _ = writeln!(out, "  %r = call {outer} @{thunk}({})", args.join(", "));
                        match r {
                            ValTy::I32 => {
                                e.intrinsics.insert("declare i64 @llvm.fptosi.sat.i64.f64(double)".into());
                                let _ = writeln!(out, "  %w = call i64 @llvm.fptosi.sat.i64.f64(double %r)
  %v = trunc i64 %w to i32
  ret i32 %v");
                            }
                            ValTy::I64 => {
                                e.rt_used.insert("ts_bigint_to_i64_wrap");
                                let _ = writeln!(out, "  %v = call i64 @ts_bigint_to_i64_wrap(ptr %r)
  ret i64 %v");
                            }
                            ValTy::F32 => {
                                let _ = writeln!(out, "  %v = fptrunc double %r to float
  ret float %v");
                            }
                            ValTy::F64 => {
                                let _ = writeln!(out, "  ret double %r");
                            }
                            other => {
                                return Err(Refusal::at(imp.offset, format!("`{}.{}` answers a `{}`, which has no TypeScript type here", imp.module, imp.name, other.name())))
                            }
                        }
                    }
                }
                let _ = writeln!(out, "}}");
                e.unwinding.push(sym);
                e.unwinds = true;
                let _ = f;
            }
            ExternTy::Memory(_) => {
                let index = mems;
                mems += 1;
                let Some(Bind::Module { .. }) = bind else { continue };
                let Some((min, max)) = mem_pages(m, index) else { continue };
                let sym = inst.bindmem_symbol(index);
                e.rt_used.insert("ts_wasm_mem_bind");
                let _ = writeln!(out, "
define internal void @{sym}(ptr %m) #3 {{
entry:");
                let _ = writeln!(out, "  call void @ts_wasm_mem_bind(ptr %m, i64 {min}, i64 {max})");
                let _ = writeln!(out, "  store ptr %m, ptr @ts.wasm.{id}.mem{index}
  ret void
}}");
                e.unwinding.push(sym);
                e.unwinds = true;
            }
            _ => {}
        }
    }
    Ok(out)
}

/// How a wasm value crosses into TypeScript.
///
/// The mapping is the specification's and node's boundary both: `i32`, `f32`
/// and `f64` are a `number` and `i64` is a `bigint`. Mapping an `i64` to a
/// double would lose every value above 2^53 without saying so.
pub fn js_ll(v: ValTy) -> &'static str {
    match v {
        ValTy::I32 => "i64",
        ValTy::I64 => "ptr",
        ValTy::F32 | ValTy::F64 => "double",
        // Neither crosses the boundary: a `v128` has no JavaScript value at
        // all and a reference has none here. Both are refused by name where an
        // export would have to answer one.
        ValTy::V128 | ValTy::FuncRef | ValTy::ExternRef | ValTy::ExnRef => "ptr",
    }
}

fn wrapper(inst: &Instance, k: usize, tuples: Tuples<'_>, e: &mut Emitted) -> WResult<String> {
    let m = &inst.module;
    let id = inst.id;
    let ex = &m.exports[k];
    let sym = format!("ts.wasm.{id}.x{k}");
    let mut b = String::new();
    let mut n = 0u32;
    let mut t = |b: &mut String, line: String| {
        n += 1;
        let v = format!("%w{n}");
        let _ = writeln!(b, "  {v} = {line}");
        v
    };
    match ex.kind {
        ExternKind::Func => {
            let ty = m
                .func_ty(ex.index)
                .cloned()
                .ok_or_else(|| Refusal::at(ex.offset, format!("`{}` names function {}, which this module does not have", ex.name, ex.index)))?;
            let params: Vec<String> = ty
                .params
                .iter()
                .enumerate()
                .map(|(i, p)| format!("{} %a{i}", js_ll(*p)))
                .collect();
            let mut args = Vec::new();
            for (i, p) in ty.params.iter().enumerate() {
                let v = match p {
                    ValTy::I32 => t(&mut b, format!("trunc i64 %a{i} to i32")),
                    ValTy::I64 => {
                        e.rt_used.insert("ts_bigint_to_i64_wrap");
                        t(&mut b, format!("call i64 @ts_bigint_to_i64_wrap(ptr %a{i})"))
                    }
                    ValTy::F32 => t(&mut b, format!("fptrunc double %a{i} to float")),
                    ValTy::F64 => format!("%a{i}"),
                    ValTy::V128 | ValTy::FuncRef | ValTy::ExternRef | ValTy::ExnRef => {
                        return Err(Refusal::at(ex.offset, format!("`{}` takes a `{}`, which has no TypeScript type here", ex.name, p.name())))
                    }
                };
                args.push(format!("{} {v}", p.ll()));
            }
            let inner = inst.func_sym(ex.index);
            // A module that can throw needs the boundary: an exception nothing
            // in it caught would otherwise cross into TypeScript as a
            // `TsWasmExn` and be read at an `Error`'s offsets.
            let pad = if m.tags.is_empty() {
                String::new()
            } else {
                e.rt_used.insert("ts_current_exc");
                e.rt_used.insert("ts_wasm_exn_tag");
                e.rt_used.insert("ts_exc_release");
                e.rt_used.insert("ts_wasm_exn_escape");
                e.rt_used.insert("ts_wasm_resume");
                e.personality = true;
                e.unwinds = true;
                format!("x{k}pad")
            };
            let call_to = |b: &mut String, head: &str, tail: &str| {
                if pad.is_empty() {
                    let _ = writeln!(b, "  {head}call {tail}");
                } else {
                    let _ = writeln!(b, "  {head}invoke {tail} to label %x{k}ok unwind label %{pad}");
                    let _ = writeln!(b, "x{k}ok:");
                }
            };
            let no_type = |r: ValTy| {
                Refusal::at(ex.offset, format!("`{}` answers a `{}`, which has no TypeScript type here", ex.name, r.name()))
            };
            // Named apart from the `%w` sequence the conversions use, because
            // the closure that hands those out is borrowed for the whole of
            // each arm.
            let v = "%wret".to_string();
            let out = match ty.results.as_slice() {
                [] => {
                    call_to(&mut b, "", &format!("void @{inner}({})", args.join(", ")));
                    "void".to_string()
                }
                [r] => {
                    call_to(&mut b, &format!("{v} = "), &format!("{} @{inner}({})", r.ll(), args.join(", ")));
                    let w = match r {
                        ValTy::I32 => t(&mut b, format!("sext i32 {v} to i64")),
                        ValTy::I64 => {
                            e.rt_used.insert("ts_bigint_from_i64");
                            t(&mut b, format!("call ptr @ts_bigint_from_i64(i64 {v})"))
                        }
                        ValTy::F32 => t(&mut b, format!("fpext float {v} to double")),
                        ValTy::F64 => v,
                        ValTy::V128 | ValTy::FuncRef | ValTy::ExternRef | ValTy::ExnRef => return Err(no_type(*r)),
                    };
                    let _ = writeln!(b, "  ret {} {w}", js_ll(*r));
                    js_ll(*r).to_string()
                }
                // More than one value is the array node's integration answers,
                // built here as the tuple the program typed it as: the
                // layout is the main emitter's, so a position is where the
                // program reads it. Every position is a double or a bigint,
                // which is how a tuple holds a number.
                results => {
                    let mut tys = Vec::with_capacity(results.len());
                    for r in results {
                        let Some((ty, _)) = ts_ty(*r) else { return Err(no_type(*r)) };
                        tys.push(ty);
                    }
                    let Some(layout) = tuples(&tys) else {
                        return Err(Refusal::at(
                            ex.offset,
                            format!("`{}` answers {} values, and the program laid out no tuple for them", ex.name, results.len()),
                        ));
                    };
                    let shape = layout.shape;
                    let rt = ret_ll(results);
                    call_to(&mut b, &format!("{v} = "), &format!("{rt} @{inner}({})", args.join(", ")));
                    e.rt_used.insert("ts_alloc");
                    let obj = t(&mut b, format!("call ptr @ts_alloc(i64 {})", layout.size));
                    if let Some(kind) = layout.kind {
                        let kp = t(&mut b, format!("getelementptr inbounds i8, ptr {obj}, i64 -4"));
                        let _ = writeln!(b, "  store i32 {kind}, ptr {kp}");
                    }
                    for (i, r) in results.iter().enumerate() {
                        let raw = t(&mut b, format!("extractvalue {rt} {v}, {i}"));
                        let (w, ll) = match r {
                            ValTy::I32 => (t(&mut b, format!("sitofp i32 {raw} to double")), "double"),
                            ValTy::I64 => {
                                e.rt_used.insert("ts_bigint_from_i64");
                                (t(&mut b, format!("call ptr @ts_bigint_from_i64(i64 {raw})")), "ptr")
                            }
                            ValTy::F32 => (t(&mut b, format!("fpext float {raw} to double")), "double"),
                            ValTy::F64 => (raw, "double"),
                            ValTy::V128 | ValTy::FuncRef | ValTy::ExternRef | ValTy::ExnRef => return Err(no_type(*r)),
                        };
                        let p = t(&mut b, format!("getelementptr inbounds %T.{shape}, ptr {obj}, i32 0, i32 {i}"));
                        let _ = writeln!(b, "  store {ll} {w}, ptr {p}");
                    }
                    let lp = t(&mut b, format!("getelementptr inbounds %T.{shape}, ptr {obj}, i32 0, i32 {}", results.len()));
                    let _ = writeln!(b, "  store i64 {}, ptr {lp}", results.len());
                    let _ = writeln!(b, "  ret ptr {obj}");
                    "ptr".to_string()
                }
            };
            if out == "void" {
                let _ = writeln!(b, "  ret void");
            }
            if !pad.is_empty() {
                let _ = writeln!(b, "{pad}:");
                let _ = writeln!(b, "  %lp = landingpad {{ ptr, i32 }} catch ptr null");
                let _ = writeln!(b, "  %ev = call ptr @ts_current_exc()");
                let _ = writeln!(b, "  %et = call i32 @ts_wasm_exn_tag(ptr %ev)");
                let _ = writeln!(b, "  %ei = icmp sge i32 %et, 0");
                let _ = writeln!(b, "  br i1 %ei, label %x{k}conv, label %x{k}pass");
                let _ = writeln!(b, "x{k}conv:");
                let _ = writeln!(b, "  %eh = extractvalue {{ ptr, i32 }} %lp, 0");
                let _ = writeln!(b, "  call void @ts_exc_release(ptr %eh)");
                let _ = writeln!(b, "  call void @ts_wasm_exn_escape()");
                let _ = writeln!(b, "  unreachable");
                let _ = writeln!(b, "x{k}pass:");
                let _ = writeln!(b, "  %eh2 = extractvalue {{ ptr, i32 }} %lp, 0");
                let _ = writeln!(b, "  call void @ts_exc_release(ptr %eh2)");
                let _ = writeln!(b, "  call void @ts_wasm_resume()");
                let _ = writeln!(b, "  unreachable");
            }
            // Every wasm function may trap, and a trap is an exception the
            // caller's `try` can take, so the wrapper says it unwinds.
            e.unwinding.push(sym.clone());
            e.unwinds = true;
            let eh = if pad.is_empty() { "" } else { " personality ptr @tsi_personality" };
            Ok(format!("\ndefine internal {out} @{sym}({}) #3{eh} {{\nentry:\n{b}}}\n", params.join(", ")))
        }
        ExternKind::Memory => {
            e.rt_used.insert("ts_wasm_mem_dup");
            let _ = writeln!(b, "  %m = load ptr, ptr @{}", inst.mem_sym(ex.index));
            let _ = writeln!(b, "  call void @ts_wasm_mem_dup(ptr %m)");
            let _ = writeln!(b, "  ret ptr %m");
            Ok(format!("\ndefine internal ptr @{sym}() #2 {{\nentry:\n{b}}}\n"))
        }
        ExternKind::Global => {
            let (ty, _) = m
                .global_ty(ex.index)
                .ok_or_else(|| Refusal::at(ex.offset, format!("`{}` names global {}, which this module does not have", ex.name, ex.index)))?;
            let v = t(&mut b, format!("load {}, ptr @ts.wasm.{id}.gs{k}", ty.ll()));
            let w = match ty {
                ValTy::I32 => t(&mut b, format!("sext i32 {v} to i64")),
                ValTy::I64 => {
                    e.rt_used.insert("ts_bigint_from_i64");
                    t(&mut b, format!("call ptr @ts_bigint_from_i64(i64 {v})"))
                }
                ValTy::F32 => t(&mut b, format!("fpext float {v} to double")),
                ValTy::F64 => v,
                ValTy::V128 | ValTy::FuncRef | ValTy::ExternRef | ValTy::ExnRef => {
                    return Err(Refusal::at(ex.offset, format!("`{}` is a `{}`, which has no TypeScript type here", ex.name, ty.name())))
                }
            };
            let _ = writeln!(b, "  ret {} {w}", js_ll(ty));
            Ok(format!("\ndefine internal {} @{sym}() #2 {{\nentry:\n{b}}}\n", js_ll(ty)))
        }
        // Nothing reaches this: a table export has no TypeScript type, and the
        // type checker refuses the name before the emitter sees it.
        ExternKind::Table => Ok(String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One function, as node's `WebAssembly.Module` was asked about it: node
    /// is the reference for which modules are refused, and every module
    /// below was put to it.
    fn translate(bytes: &[u8]) -> Result<(), String> {
        let module = super::super::parse(bytes).map_err(|r| r.to_string())?;
        let binds = super::super::component::link_module(&module, 0).map_err(|r| r.to_string())?;
        let inst = Instance {
            id: 0,
            module,
            path: "test.wasm".to_string(),
            from: (0, 0, 0),
            tag_base: 0,
            binds,
            elems_from: Vec::new(),
            lowers: Vec::new(),
            entry: None,
            hidden: false,
            importer: None,
        };
        module_ir(&inst, ("", ""), &|_, _| None, &|_| None, &mut TypeIds::default()).map(|_| ()).map_err(|r| r.what)
    }

    const HEAD: [u8; 8] = [0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];

    /// A module of one function of the given type with the given body.
    fn one(params: &[u8], results: &[u8], body: &[u8]) -> Vec<u8> {
        let mut m = HEAD.to_vec();
        let mut ty = vec![0x01, 0x60, params.len() as u8];
        ty.extend_from_slice(params);
        ty.push(results.len() as u8);
        ty.extend_from_slice(results);
        m.push(0x01);
        m.push(ty.len() as u8);
        m.extend_from_slice(&ty);
        m.extend_from_slice(&[0x03, 0x02, 0x01, 0x00]);
        let mut code = vec![0x00];
        code.extend_from_slice(body);
        code.push(0x0b);
        m.push(0x0a);
        m.push(code.len() as u8 + 2);
        m.push(0x01);
        m.push(code.len() as u8);
        m.extend_from_slice(&code);
        m
    }

    #[test]
    fn a_value_left_at_the_end_of_a_block_is_refused() {
        // (block (result i32) (i32.const 1) (i32.const 2))
        let e = translate(&one(&[], &[0x7f], &[0x02, 0x7f, 0x41, 0x01, 0x41, 0x02, 0x0b])).unwrap_err();
        assert!(e.contains("left on the stack"), "{e}");
    }

    #[test]
    fn reading_past_a_blocks_values_is_refused() {
        // (i32.const 1) (block (drop) (i32.const 2))
        let e = translate(&one(&[], &[0x7f], &[0x41, 0x01, 0x02, 0x40, 0x1a, 0x41, 0x02, 0x0b])).unwrap_err();
        assert!(e.contains("reading past"), "{e}");
    }

    #[test]
    fn a_one_armed_if_whose_arity_changes_is_refused() {
        // (local.get 0) (if (result i32) (then (i32.const 1)))
        let e = translate(&one(&[0x7f], &[0x7f], &[0x20, 0x00, 0x04, 0x7f, 0x41, 0x01, 0x0b])).unwrap_err();
        assert!(e.contains("no `else`"), "{e}");
    }

    #[test]
    fn unreachable_code_is_still_typed() {
        // unreachable (i64.const 1) (i32.add)
        let e = translate(&one(&[], &[0x7f], &[0x00, 0x42, 0x01, 0x6a])).unwrap_err();
        assert!(e.contains("wanting a `i32` where the stack has a `i64`"), "{e}");
    }

    #[test]
    fn a_branch_table_with_uneven_targets_is_refused() {
        // (block (result i32) (i32.const 1) (block (local.get 0) (br_table 0 1 0)) (i32.const 2))
        let body = [0x02, 0x7f, 0x41, 0x01, 0x02, 0x40, 0x20, 0x00, 0x0e, 0x02, 0x00, 0x01, 0x00, 0x0b, 0x41, 0x02, 0x0b];
        let e = translate(&one(&[0x7f], &[0x7f], &body)).unwrap_err();
        assert!(e.contains("`br_table`"), "{e}");
    }

    #[test]
    fn values_pushed_after_a_branch_still_count() {
        // (block (result i32) (i32.const 1) (br 0) (i32.const 2) (i32.const 3))
        let body = [0x02, 0x7f, 0x41, 0x01, 0x0c, 0x00, 0x41, 0x02, 0x41, 0x03, 0x0b];
        let e = translate(&one(&[], &[0x7f], &body)).unwrap_err();
        assert!(e.contains("left on the stack"), "{e}");
    }

    #[test]
    fn a_conditional_branch_keeps_its_values() {
        // (block (result i32) (i32.const 1) (i32.const 2) (br_if 0 (i32.const 1)) (drop))
        let body = [0x02, 0x7f, 0x41, 0x01, 0x41, 0x02, 0x41, 0x01, 0x0d, 0x00, 0x1a, 0x0b];
        translate(&one(&[], &[0x7f], &body)).unwrap();
    }

    #[test]
    fn a_block_takes_its_parameters_from_the_stack() {
        // (i32.const 1) (block (param i32) (result i32))
        let mut m = HEAD.to_vec();
        m.extend_from_slice(&[0x01, 0x0a, 0x02, 0x60, 0x00, 0x01, 0x7f, 0x60, 0x01, 0x7f, 0x01, 0x7f]);
        m.extend_from_slice(&[0x03, 0x02, 0x01, 0x00]);
        m.extend_from_slice(&[0x0a, 0x09, 0x01, 0x07, 0x00, 0x41, 0x01, 0x02, 0x01, 0x0b, 0x0b]);
        translate(&m).unwrap();
    }

    #[test]
    fn a_branch_discards_what_lies_above_its_scope() {
        // (block (i32.const 1) (br 0)): the value is on the stack the branch
        // leaves behind, which is what wasm-opt writes and node accepts.
        let body = [0x02, 0x40, 0x41, 0x01, 0x0c, 0x00, 0x0b];
        translate(&one(&[], &[], &body)).unwrap();
        // (block (result i32) (i32.const 1) (i32.const 2) (br 0)): the branch
        // takes the result, and the value under it is discarded.
        let body = [0x02, 0x7f, 0x41, 0x01, 0x41, 0x02, 0x0c, 0x00, 0x0b];
        translate(&one(&[], &[0x7f], &body)).unwrap();
    }

    #[test]
    fn code_after_a_branch_is_dropped_rather_than_written() {
        // (block (result i32) (i32.const 1) (br 0) (i32.const 2))
        let body = [0x02, 0x7f, 0x41, 0x01, 0x0c, 0x00, 0x41, 0x02, 0x0b];
        translate(&one(&[], &[0x7f], &body)).unwrap();
    }
}
