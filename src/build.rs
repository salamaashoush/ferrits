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

use std::collections::HashMap;

use oxc_ast::ast::*;
use oxc_semantic::Semantic;
use oxc_span::{GetSpan, Span};
use oxc_syntax::node::NodeId;
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator};
use oxc_syntax::symbol::SymbolId;

use crate::infer::{Analysis, Error, FnSig};
use crate::loader::{Dep, FileId, Graph};
use crate::mir::*;
use crate::ty::{Repr, Ty};

type R<T> = Result<T, Error>;

fn err<T>(file: FileId, span: Span, msg: impl Into<String>) -> R<T> {
    Err(Error { file, span, msg: msg.into() })
}

/// What a lambda's body is written as.
enum LamBody<'x> {
    Block(&'x FunctionBody<'x>),
    Arrow(&'x ArrowFunctionExpression<'x>),
}

/// Builder state parked while a lifted body is built.
struct SavedState<'a> {
    body: Body,
    cur: BlockId,
    vars: HashMap<SymbolId, LocalId>,
    loops: Vec<LoopTargets>,
    labels: HashMap<String, LoopTargets>,
    unwind: Vec<BlockId>,
    cleanups: Vec<Cleanup<'a>>,
    this_local: Option<LocalId>,
    reachable: std::collections::HashSet<BlockId>,
    dead: bool,
}

/// Work that has to run on every way out of a `try`, innermost last.
///
/// Leaving by falling off the end is the easy case. A return, a break or a
/// continue also leaves, and each has to run any finally on the way out or it
/// silently does not happen.
#[derive(Clone, Copy)]
enum Cleanup<'x> {
    Finally(&'x BlockStatement<'x>),
}

/// The runtime helpers one stepping loop is written against.
///
/// `for await` is one lowering over two surfaces: an async generator and a
/// `ReadableStream` both answer a promise per step and a question about
/// whether that promise ended the sequence, which is the whole of what the
/// loop needs. What a stream adds is the lock the specification requires and
/// the cancel a `break` owes it, and a generator has neither.
#[derive(Clone, Copy)]
struct StepPair {
    next: &'static str,
    done: &'static str,
    lock: Option<&'static str>,
    unlock: Option<&'static str>,
    cancel: Option<&'static str>,
}

impl StepPair {
    const AGEN: StepPair = StepPair {
        next: "ts_agen_step",
        done: "ts_agen_step_done",
        lock: None,
        unlock: None,
        cancel: None,
    };
    const STREAM: StepPair = StepPair {
        next: "ts_stream_read",
        done: "ts_stream_read_done",
        lock: Some("ts_stream_lock"),
        unlock: Some("ts_stream_unlock"),
        cancel: Some("ts_stream_cancel"),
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
    /// `%o` and `%O`: the value inspected.
    Inspect,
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

pub struct Builder<'a> {
    a: &'a Analysis,
    graph: &'a Graph<'a>,
    /// The file whose statements are being lowered. Symbol resolution and the
    /// name-keyed scopes both read it.
    file: FileId,
    body: Body,
    /// Block currently being appended to.
    cur: BlockId,
    vars: HashMap<SymbolId, LocalId>,
    /// Arrays a store in the loop being lowered may index without checking
    /// whether it grows them, because the loop was split on a test that says
    /// they are already long enough. See `for_stmt`.
    no_grow: std::collections::HashSet<SymbolId>,
    loops: Vec<LoopTargets>,
    labels: HashMap<String, LoopTargets>,
    pending_label: Option<String>,
    /// Source position for statements emitted right now.
    span: Span,
    /// No edge reaches the current point, so nothing more is written down.
    dead: bool,
    /// Blocks some terminator names. Anything else is unreachable, and a join
    /// both arms left by returning is exactly that.
    reachable: std::collections::HashSet<BlockId>,
    /// The receiver of the method being built, which is its first local.
    this_local: Option<LocalId>,
    /// Top-level bindings some function body reads, which live at module scope
    /// rather than in main's frame.
    globals: HashMap<SymbolId, (String, Ty, Repr)>,
    /// Captured-environment layouts, one per lambda, in assignment order.
    pub envs: Vec<Vec<crate::mir::EnvSlot>>,
    /// Coroutine frame layouts, one per async function.
    pub frames: Vec<Vec<FrameSlot>>,
    /// Which frame belongs to which async function.
    pub frame_of: HashMap<String, u32>,
    /// Bodies lifted out of expressions, emitted alongside the rest.
    pub extra: Vec<Body>,
    /// Parameters that have to be moved into a cell once the entry block
    /// exists, because a closure captures and assigns them.
    param_cells: Vec<(LocalId, LocalId)>,
    /// Parameters that a closure captures, and so need a cell. Recorded while
    /// the parameters are declared and turned into locals once they all are.
    param_boxes: Vec<(LocalId, SymbolId, Ty, Repr)>,
    /// Destructured parameters, unpacked once the entry block exists.
    param_patterns: Vec<(&'a BindingPattern<'a>, LocalId, Ty, Repr)>,
    /// Innermost-last stack of blocks a throw unwinds to. Empty means the
    /// throw leaves the function.
    unwind: Vec<BlockId>,
    /// The block that installed each of those handlers, which is where
    /// `longjmp` actually resumes.
    unwind_entry: Vec<BlockId>,
    /// Handler pops and finally blocks owed by the enclosing `try`s.
    cleanups: Vec<Cleanup<'a>>,
    /// Top-level functions used as values, each of which needs a closure
    /// thunk emitted for it.
    pub fn_thunks: std::collections::BTreeSet<String>,
    /// Interned string literals, shared across every body in the module.
    pub strings: Vec<String>,
    string_index: HashMap<String, u32>,
    /// Runtime helpers this module calls, so only those are declared.
    pub used_rt: std::collections::BTreeSet<&'static str>,
    taken_globals: std::collections::HashSet<String>,
    /// Globals a static field lives in, named by the class that declared it.
    static_globals: std::collections::BTreeMap<String, &'static str>,
    /// The `JSON.stringify` being lowered writes the compact form, so a
    /// property's separator is decided here rather than by the writer. Set
    /// only where the spacing argument is one the checker settled.
    json_compact: bool,
}

impl<'a> Builder<'a> {
    pub fn new(a: &'a Analysis, graph: &'a Graph<'a>) -> Builder<'a> {
        Builder {
            a,
            graph,
            file: 0,
            body: Body::new(String::new(), (Ty::Void, Repr::Int)),
            cur: 0,
            vars: HashMap::new(),
            no_grow: std::collections::HashSet::new(),
            loops: Vec::new(),
            labels: HashMap::new(),
            pending_label: None,
            span: Span::default(),
            dead: false,
            reachable: std::collections::HashSet::new(),
            this_local: None,
            unwind: Vec::new(),
            unwind_entry: Vec::new(),
            fn_thunks: std::collections::BTreeSet::new(),
            cleanups: Vec::new(),
            strings: Vec::new(),
            string_index: HashMap::new(),
            used_rt: std::collections::BTreeSet::new(),
            globals: HashMap::new(),
            envs: Vec::new(),
            frames: Vec::new(),
            frame_of: HashMap::new(),
            extra: Vec::new(),
            param_cells: Vec::new(),
            param_boxes: Vec::new(),
            param_patterns: Vec::new(),
            taken_globals: std::collections::HashSet::new(),
            static_globals: std::collections::BTreeMap::new(),
            json_compact: false,
        }
    }

    // ----------------------------------------------------------- plumbing

    fn emit(&mut self, k: StmtKind) {
        // Nothing after a return, a break or a throw can run, so it is not
        // written down. Emitting it anyway leaves statements in a block no edge
        // reaches, which the verifier rejects and the backend would emit for
        // nothing.
        if self.dead {
            return;
        }
        let b = self.cur;
        let span = self.span;
        self.body.block(b).stmts.push(Stmt::new(k, span));
    }

    fn terminate(&mut self, t: Term) {
        if self.dead {
            return;
        }
        let b = self.cur;
        let span = self.span;
        if matches!(self.body.blocks[b as usize].term, Term::Unreachable) {
            // Naming a block as a successor is what makes it reachable, and a
            // block nothing named is one no statement should be written into.
            for succ in t.successors() {
                self.reachable.insert(succ);
            }
            let blk = self.body.block(b);
            blk.term = t;
            blk.span = span;
        }
    }

    fn start(&mut self, b: BlockId) {
        self.cur = b;
        self.dead = !self.reachable.contains(&b);
    }

    /// Begin a body at a block nothing jumps to, because control arrives from
    /// outside the graph.
    fn start_entry(&mut self, b: BlockId) {
        self.reachable.insert(b);
        self.start(b);
    }

    /// Everything from here to the next block start is unreachable.
    fn stop(&mut self) {
        let dead = self.fresh();
        self.start(dead);
        self.dead = true;
    }

    fn fresh(&mut self) -> BlockId {
        self.body.new_block()
    }

    fn temp(&mut self, ty: Ty, repr: Repr) -> LocalId {
        self.body.new_temp(ty, repr)
    }

    fn intern(&mut self, s: &str) -> u32 {
        if let Some(i) = self.string_index.get(s) {
            return *i;
        }
        let i = self.strings.len() as u32;
        self.strings.push(s.to_string());
        self.string_index.insert(s.to_string(), i);
        i
    }

    fn node_ty(&self, id: NodeId) -> Ty {
        self.a.ty.get(&id).cloned().unwrap_or(Ty::Void)
    }

    /// How a variable is held. One place decides, because a caller defaulting
    /// to an integer while a lambda defaults to a double stores i64 into a
    /// slot the other reads as a double.
    ///
    /// The default is Int, which is where the demotion fixpoint starts: a
    /// symbol with no entry was never forced to a double. Defaulting the other
    /// way is not just slower, it stops an integer loop folding to its closed
    /// form and turns a benchmark that finished instantly into a hundred
    /// million float iterations.
    fn var_repr(&self, sym: SymbolId) -> Repr {
        self.a.var_repr.get(&sym).copied().unwrap_or(Repr::Int)
    }

    fn var_ty(&self, sym: SymbolId) -> Ty {
        self.a.var_ty.get(&sym).cloned().unwrap_or(Ty::Void)
    }

    fn node_repr(&self, id: NodeId) -> Repr {
        self.a.repr.get(&id).copied().unwrap_or(Repr::Int)
    }

    fn sem(&self) -> &'a Semantic<'a> {
        &self.graph.units[self.file as usize].semantic
    }

    fn global_sym(&self, s: SymbolId) -> SymbolId {
        SymbolId::from_usize(s.index() + self.graph.unit(self.file).sym_base)
    }

    fn sym_of(&self, id: &BindingIdentifier) -> Option<SymbolId> {
        Some(self.global_sym(id.symbol_id.get()?))
    }

    /// The binding a reference names, with an imported one resolved to the
    /// binding it was exported from.
    fn sym_of_ref(&self, id: &IdentifierReference) -> Option<SymbolId> {
        let s = self.sem().scoping().get_reference(id.reference_id()).symbol_id()?;
        let g = self.global_sym(s);
        Some(self.a.alias.get(&g).copied().unwrap_or(g))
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

    /// The enum an expression names.
    fn enum_value(&self, e: &Expression<'_>) -> Option<String> {
        let Expression::Identifier(id) = e else { return None };
        if self.sym_of_ref(id).is_some_and(|s| self.a.var_ty.contains_key(&s)) {
            return None;
        }
        self.a.enum_scope[self.file as usize].get(id.name.as_str()).cloned()
    }

    /// A member's value as a constant, which is all an enum ever becomes.
    fn enum_const(&mut self, val: &crate::infer::EnumVal) -> (RValue, Ty, Repr) {
        match val {
            crate::infer::EnumVal::Num(x) => {
                if crate::infer::is_integral(*x) {
                    (
                        RValue::Use(Operand::Const(Const::Int(*x as i64))),
                        Ty::Num,
                        Repr::Int,
                    )
                } else {
                    (
                        RValue::Use(Operand::Const(Const::F64(x.to_bits()))),
                        Ty::Num,
                        Repr::F64,
                    )
                }
            }
            crate::infer::EnumVal::Str(t) => {
                let i = self.intern(t);
                (RValue::Use(Operand::Const(Const::Str(i))), Ty::Str, Repr::F64)
            }
        }
    }

    /// The class an expression names, when it is the class itself rather than
    /// an instance of one.
    fn class_value(&self, e: &Expression<'_>) -> Option<String> {
        let Expression::Identifier(id) = e else { return None };
        if self.sym_of_ref(id).is_some_and(|s| self.a.var_ty.contains_key(&s)) {
            return None;
        }
        self.class_key(id.name.as_str()).cloned()
    }

    fn module_binding(&self, d: &VariableDeclarator<'_>) -> bool {
        d.init
            .as_ref()
            .and_then(crate::loader::module_specifier)
            .is_some_and(|s| self.graph.unit(self.file).dep(s).is_some())
    }

    /// The files with code in them, in the order their bodies run. A `.d.ts`
    /// has no code, only signatures, so nothing here visits one.
    fn code_files(&self) -> Vec<FileId> {
        self.graph
            .order
            .iter()
            .copied()
            .filter(|f| !self.graph.unit(*f).declaration)
            .collect()
    }

    /// Runs over every file with code in it, in dependency order, with `file`
    /// set.
    fn each_file<T>(
        &mut self,
        mut pass: impl FnMut(&mut Self, &'a [Statement<'a>]) -> R<Vec<T>>,
    ) -> R<Vec<T>> {
        let mut out = Vec::new();
        for f in self.code_files() {
            self.file = f;
            let body = &self.graph.unit(f).program.body;
            out.extend(pass(self, body)?);
        }
        Ok(out)
    }

    /// Assign an rvalue into a fresh temporary and return it as an operand.
    fn into_temp(&mut self, rv: RValue, ty: Ty, repr: Repr) -> Operand {
        let t = self.temp(ty, repr);
        self.emit(StmtKind::Assign(Place::Local(t), rv));
        Operand::Copy(Place::Local(t))
    }

    /// Every module global, with what it holds. A store into one replaces a
    /// value nothing else is holding, so the release pass needs the type.
    pub fn global_types(&self) -> Vec<(String, Ty)> {
        self.globals.values().map(|(n, t, _)| (n.clone(), t.clone())).collect()
    }

    /// The pad in this function that a `throw` at the current point is caught
    /// by, which is only ever an enclosing `try`.
    fn catch_target(&mut self) -> Option<BlockId> {
        if let Some(b) = self.unwind.last() {
            return Some(*b);
        }
        // A coroutine's stack came from `makecontext` and does not chain back
        // to the scheduler, so an exception with no pad in this body would
        // unwind off the end of it. The catch-all turns it into a rejection.
        if self.body.coroutine.is_some() {
            return Some(self.fallback_pad());
        }
        None
    }

    /// The block a call at the current point unwinds to.
    ///
    /// Inside a `try` that is the handler. Outside one it is this body's
    /// fallback pad, because the frame may still own counted values that an
    /// exception passing through would otherwise strand: that is the whole of
    /// the leak in `examples/leaks/throw_across_frames.ts`. Whether the pad is
    /// worth emitting is decided in `rc.rs` once it is known what actually
    /// dies on the edge, so recording it here costs nothing when the answer is
    /// nothing.
    fn unwind_target(&mut self) -> Option<BlockId> {
        if let Some(b) = self.unwind.last() {
            return Some(*b);
        }
        Some(self.fallback_pad())
    }

    /// This body's fallback pad, made on first use. A coroutine's is a
    /// catch-all rather than a `Resume`: its stack came from `makecontext` and
    /// does not chain back to the scheduler, so an exception that walked out of
    /// the body would have nowhere to go. `finish_coroutine_pad` fills it in.
    fn fallback_pad(&mut self) -> BlockId {
        if let Some(b) = self.body.fallback_pad {
            return b;
        }
        let b = self.body.new_block();
        if self.body.coroutine.is_some() {
            self.used_rt.insert("ts_task_reject_current");
            let rv = RValue::Call {
                func: Callee::Runtime("ts_task_reject_current"),
                args: Vec::new(),
            };
            let blk = &mut self.body.blocks[b as usize];
            blk.catches = true;
            blk.stmts.push(Stmt::new(StmtKind::Eval(rv), Span::default()));
            // The promise is already settled by the line above, and settling
            // twice is a no-op, so this is only how the body returns.
            blk.term = Term::Return(None);
        } else {
            self.body.blocks[b as usize].term = Term::Resume;
        }
        self.body.fallback_pad = Some(b);
        b
    }

    // ------------------------------------------------------------ bodies

    /// Build the module's top level as a body named `main`.
    /// A top-level binding that no function reads can live in main's frame,
    /// where it stays in a register. One that a function does read has to be a
    /// module global, because the function has no other way to reach it.
    pub fn declare_globals(&mut self) {
        for f in self.code_files() {
            self.file = f;
            let body = &self.graph.unit(f).program.body;
            for stmt in crate::loader::top_level(body) {
                let Some(Statement::VariableDeclaration(decl)) = stmt.as_stmt() else { continue };
                for d in &decl.declarations {
                    let BindingPattern::BindingIdentifier(id) = &d.id else { continue };
                    let Some(sym) = self.sym_of(id) else { continue };
                    if !self.a.captured.contains(&sym) || self.globals.contains_key(&sym) {
                        continue;
                    }
                    let ty = self.var_ty(sym);
                    let repr = self.var_repr(sym);
                    let name = self.unique_global(id.name.as_str());
                    self.globals.insert(sym, (name, ty, repr));
                }
            }
        }
    }

    /// A static field's initialiser runs where the class declaration sits,
    /// which is when JavaScript evaluates the class body.
    fn static_inits(&mut self, class: &'a Class<'a>, name: &str) -> R<()> {
        let Some(cname) = self.class_key(name).cloned() else { return Ok(()) };
        for el in &class.body.body {
            let ClassElement::PropertyDefinition(p) = el else { continue };
            if !p.r#static {
                continue;
            }
            let Some(name) = crate::infer::field_name(&p.key) else { continue };
            let Some((owner, f)) = self.a.static_field(&cname, &name) else { continue };
            let g = Analysis::static_global(&owner, &name);
            let rv = match &p.value {
                Some(e) => self.expr_as(e, &f.ty, f.repr)?.0,
                None => RValue::Use(zero_of(&f.ty, f.repr)),
            };
            self.emit(StmtKind::Assign(Place::Global(g), rv));
        }
        Ok(())
    }

    /// Every static field, as a module global. A static is one variable the
    /// class owns, so a subclass reading it reads the same one.
    pub fn declare_statics(&mut self) {
        for name in &self.a.class_order {
            let Some(ci) = self.a.classes.get(name) else { continue };
            for f in &ci.statics {
                let g = Analysis::static_global(name, &f.name);
                self.static_globals.insert(g.clone(), f.ty.ll_repr(f.repr));
            }
        }
    }

    /// Two files may each have a top-level `count`, and they are two
    /// variables. The first keeps the plain name so a program of one file
    /// names its globals exactly as it always did.
    fn unique_global(&mut self, name: &str) -> String {
        let base = format!("g.{}", sanitise(name));
        if self.taken_globals.insert(base.clone()) {
            return base;
        }
        let mut n = 2;
        loop {
            let k = format!("{base}.{n}");
            if self.taken_globals.insert(k.clone()) {
                return k;
            }
            n += 1;
        }
    }

    /// Every module global, for the emitter to define.
    pub fn global_defs(&self) -> Vec<(String, &'static str)> {
        let mut out: Vec<(String, &'static str)> = self
            .globals
            .values()
            .map(|(n, t, r)| (n.clone(), t.ll_repr(*r)))
            .collect();
        out.extend(self.static_globals.iter().map(|(n, t)| (n.clone(), *t)));
        out.sort();
        out.dedup();
        out
    }

    /// Every module's top level, in dependency order, as one body. A module
    /// that another one imports has to have run before the statement that
    /// reads what it produced, and that order is the only thing that makes a
    /// top-level binding readable across the boundary without a global.
    pub fn build_main(&mut self) -> R<Body> {
        self.body = Body::new("main".into(), (Ty::Void, Repr::Int));
        self.body.is_entry = true;
        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);
        for f in self.code_files() {
            self.file = f;
            let body = &self.graph.unit(f).program.body;
            for top in crate::loader::top_level(body) {
                // A class body is evaluated where it is written, and what that
                // runs is its static initialisers.
                if let Some((class, name)) = top.as_class() {
                    self.static_inits(class, name)?;
                    continue;
                }
                // Declarations are emitted as their own bodies elsewhere.
                let Some(stmt) = top.as_stmt() else { continue };
                if matches!(
                    stmt,
                    Statement::ImportDeclaration(_)
                        | Statement::ExportNamedDeclaration(_)
                        | Statement::ExportFromDeclaration(_)
                        | Statement::ExportAllDeclaration(_)
                        | Statement::ExportDefaultDeclaration(_)
                        | Statement::TSTypeAliasDeclaration(_)
                        | Statement::TSInterfaceDeclaration(_)
                        | Statement::TSEnumDeclaration(_)
                ) {
                    continue;
                }
                self.stmt(stmt)?;
            }
        }
        self.terminate(Term::Return(None));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// Every function declaration in the module, as its own body. Nested
    /// declarations are reached the same way, since a function body is just
    /// more statements.
    pub fn build_functions(&mut self) -> R<Vec<Body>> {
        self.each_file(|me, body| {
            let mut out = Vec::new();
            for f in crate::loader::top_level(body).iter().filter_map(|t| t.as_fn()) {
                let Some(id) = &f.id else { continue };
                let Some(sig) = me.fn_sig(id.name.as_str()).cloned() else { continue };
                let Some(fbody) = &f.body else { continue };
                out.push(me.build_one(&sig, &f.params, fbody, f.span)?);
            }
            Ok(out)
        })
    }

    /// Constructors and methods, one body each. A method's receiver is its
    /// first local, which is what makes `this` an ordinary place rather than
    /// something the emitter has to special-case.
    pub fn build_classes(&mut self) -> R<Vec<Body>> {
        self.each_file(Self::classes_of)
    }

    fn classes_of(&mut self, body: &'a [Statement<'a>]) -> R<Vec<Body>> {
        let mut out = Vec::new();
        for (class, name) in crate::loader::top_level(body).iter().filter_map(|t| t.as_class()) {
            let Some(cname) = self.class_key(name).cloned() else { continue };
            let Some(info) = self.a.classes.get(&cname).cloned() else { continue };

            let mut declared_ctor = None;
            for el in &class.body.body {
                let ClassElement::MethodDefinition(m) = el else { continue };
                if m.r#static {
                    continue;
                }
                let Some(fbody) = &m.value.body else { continue };
                match m.kind {
                    MethodDefinitionKind::Constructor => declared_ctor = Some((&**m, &**fbody)),
                    MethodDefinitionKind::Method => {
                        let Some(mname) = crate::infer::prop_name(&m.key) else { continue };
                        let Some(sig) = info.methods.get(&mname).cloned() else { continue };
                        // An inherited method belongs to the class that declared
                        // it; only that class emits a body.
                        if sig.ll_name != format!("@ts.{cname}.{mname}") {
                            continue;
                        }
                        out.push(self.build_method(
                            &cname,
                            &sig,
                            &m.value.params,
                            fbody,
                            m.span,
                        )?);
                    }
                    // An accessor is an ordinary method under a mangled name.
                    // Reading or writing the property becomes a call to it.
                    MethodDefinitionKind::Get | MethodDefinitionKind::Set => {
                        let Some(pname) = crate::infer::prop_name(&m.key) else { continue };
                        let is_get = m.kind == MethodDefinitionKind::Get;
                        let table = if is_get {
                            info.getters.get(&pname).cloned()
                        } else {
                            info.setters.get(&pname).cloned()
                        };
                        let Some(sig) = table else { continue };
                        let want = format!(
                            "@ts.{cname}.{}{pname}",
                            if is_get { "get$" } else { "set$" }
                        );
                        if sig.ll_name != want {
                            continue;
                        }
                        out.push(self.build_method(
                            &cname,
                            &sig,
                            &m.value.params,
                            fbody,
                            m.span,
                        )?);
                    }
                }
            }

            for el in &class.body.body {
                let ClassElement::MethodDefinition(m) = el else { continue };
                if !m.r#static {
                    continue;
                }
                let Some(fbody) = &m.value.body else { continue };
                let Some(mname) = crate::infer::prop_name(&m.key) else { continue };
                let Some(sig) = self.a.static_method(&cname, &mname) else { continue };
                // A static method has no receiver, so it is an ordinary
                // function under a name only the class can reach.
                out.push(self.build_one(&sig, &m.value.params, fbody, m.span)?);
            }

            if info.has_ctor {
                out.push(self.build_ctor(&cname, class, declared_ctor)?);
            }
        }
        Ok(out)
    }

    fn build_ctor(
        &mut self,
        cname: &str,
        class: &'a Class<'a>,
        declared: Option<(&'a MethodDefinition<'a>, &'a FunctionBody<'a>)>,
    ) -> R<Body> {
        let info = self.a.classes[cname].clone();
        self.body = Body::new(format!("ts.{cname}.ctor"), (Ty::Void, Repr::Int));
        self.body.self_class = Some(cname.to_string());
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();

        let this = self.body.new_local(
            Ty::Class(cname.to_string()),
            Repr::F64,
            Some("this".into()),
        );
        self.body.params.push(this);
        self.this_local = Some(this);

        if let Some((m, _)) = declared {
            let params = info.ctor.clone().unwrap_or_default();
            for (i, p) in m.value.params.items.iter().enumerate() {
                let ty = params.get(i).cloned().unwrap_or(Ty::Void);
                let repr = info.ctor_repr.get(i).copied().unwrap_or(Repr::F64);
                self.bind_param(&p.pattern, ty, repr);
            }
        }

        // A derived class with no constructor of its own gets the implicit
        // `constructor(...args) { super(...args); }`. `ClassInfo::ctor` is
        // inherited from the base, so every call site already passes the
        // base's arguments; without this the body took none of them, dropped
        // them on the floor and never ran the base at all.
        //
        // What decides it is whether the base has a body to run rather than
        // whether it takes parameters. A base whose only constructor is its
        // field initialisers has one and takes none, and asking the second
        // question left those fields at the zero the allocation gave them.
        let base_has_ctor = info
            .base
            .as_ref()
            .and_then(|b| self.a.classes.get(b))
            .is_some_and(|b| b.has_ctor);
        let forwards = declared.is_none() && base_has_ctor;
        let mut forwarded: Vec<LocalId> = Vec::new();
        if forwards {
            let params = info.ctor.clone().unwrap_or_default();
            for (i, ty) in params.iter().enumerate() {
                let repr = info.ctor_repr.get(i).copied().unwrap_or(Repr::F64);
                let l = self.body.new_local(ty.clone(), repr, Some(format!("arg{i}")));
                self.body.params.push(l);
                forwarded.push(l);
            }
            // The trailing count an optional parameter needs travels with them.
            if params.len() > info.ctor_min {
                let argc = self.body.new_local(Ty::Num, Repr::Int, Some("argc".into()));
                self.body.params.push(argc);
                forwarded.push(argc);
            }
        }

        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);
        // A constructor's parameters can be captured too, and the cells they
        // need are owed here rather than left for whichever body is built
        // next.
        self.create_param_cells();
        self.flush_param_cells();
        self.unpack_params()?;
        if let Some((m, _)) = declared {
            let params = info.ctor.clone().unwrap_or_default();
            self.bind_defaults(&m.value.params, &params, &info.ctor_repr, info.ctor_min)?;
        }
        // `super(...)` comes first, so the base has built its half of the
        // object before a field initialiser can read it.
        if forwards {
            let base = info.base.clone().expect("a forwarding ctor has a base");
            let mut args = vec![Operand::Copy(Place::Local(this))];
            args.extend(forwarded.iter().map(|l| Operand::Copy(Place::Local(*l))));
            let rv = self.user_call(format!("ts.{base}.ctor"), args, Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
        }
        // Field initialisers run before the constructor body, as they do in
        // JavaScript.
        for el in &class.body.body {
            let ClassElement::PropertyDefinition(pd) = el else { continue };
            let Some(init) = &pd.value else { continue };
            let Some(fname) = crate::infer::prop_name(&pd.key) else { continue };
            let Some(index) = info.fields.iter().position(|f| f.name == fname) else {
                continue;
            };
            let f = &info.fields[index];
            let (rv, _, _) = self.expr_as(init, &f.ty.clone(), f.repr)?;
            self.emit(StmtKind::Assign(
                Place::Field {
                    base: this,
                    index: index as u32,
                    owner: FieldOwner::Class(cname.to_string()),
                },
                rv,
            ));
        }
        if let Some((_, fbody)) = declared {
            for st in &fbody.statements {
                self.stmt(st)?;
            }
        }
        self.terminate(Term::Return(None));
        self.this_local = None;
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    fn build_method(
        &mut self,
        cname: &str,
        sig: &FnSig,
        params: &'a FormalParameters<'a>,
        fbody: &'a FunctionBody<'a>,
        span: Span,
    ) -> R<Body> {
        let name = sig.ll_name.trim_start_matches('@').to_string();
        if sig.is_async {
            return self.build_coroutine(sig, &name, params, fbody, span, Some(cname));
        }
        self.body = Body::new(name, (sig.ret.clone(), sig.ret_repr));
        self.body.self_class = Some(cname.to_string());
        self.body.is_async = sig.is_async;
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();

        let this = self.body.new_local(
            Ty::Class(cname.to_string()),
            Repr::F64,
            Some("this".into()),
        );
        self.body.params.push(this);
        self.this_local = Some(this);

        for (i, p) in params.items.iter().enumerate() {
            let ty = sig.params.get(i).cloned().unwrap_or(Ty::Void);
            let repr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
            self.bind_param(&p.pattern, ty, repr);
        }
        if let Some(rest) = &params.rest {
            let i = params.items.len();
            let ty = sig.params.get(i).cloned().unwrap_or(Ty::Void);
            let repr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
            self.bind_param(&rest.rest.argument, ty, repr);
        }

        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);
        self.create_param_cells();
        self.flush_param_cells();
        self.unpack_params()?;
        self.bind_defaults(params, &sig.params, &sig.param_repr, sig.min_args)?;
        for st in &fbody.statements {
            self.stmt(st)?;
        }
        if sig.ret == Ty::Void {
            self.terminate(Term::Return(None));
        } else {
            self.terminate(Term::Unreachable);
        }
        self.this_local = None;
        let _ = span;
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// Defaults are evaluated in the callee, so a default may name an earlier
    /// parameter. The caller passes a slot for every parameter plus the count
    /// it actually supplied, and each defaulted parameter is overwritten when
    /// the count says it was not given.
    fn bind_defaults(
        &mut self,
        params: &'a FormalParameters<'a>,
        tys: &[Ty],
        reprs: &[Repr],
        min_args: usize,
    ) -> R<()> {
        if min_args >= tys.len() {
            return Ok(());
        }
        let argc = self.body.new_local(Ty::Num, Repr::Int, Some("argc".into()));
        self.body.params.push(argc);

        for (i, p) in params.items.iter().enumerate() {
            if i < min_args {
                continue;
            }
            let BindingPattern::BindingIdentifier(id) = &p.pattern else { continue };
            let Some(sym) = self.sym_of(id) else { continue };
            let Some(&l) = self.vars.get(&sym) else { continue };
            let ty = tys.get(i).cloned().unwrap_or(Ty::Void);
            let repr = reprs.get(i).copied().unwrap_or(Repr::F64);

            let missing = self.into_temp(
                RValue::Binary(
                    BinOp::Le,
                    Operand::Copy(Place::Local(argc)),
                    Operand::Const(Const::Int(i as i64)),
                ),
                Ty::Bool,
                Repr::Int,
            );
            let use_default = self.fresh();
            let done = self.fresh();
            self.terminate(Term::If { cond: missing, then: use_default, else_: done });
            self.start(use_default);
            let rv = match &p.initializer {
                Some(init) => self.expr_as(init, &ty, repr)?.0,
                // `x?: T` with no initialiser is undefined when omitted.
                None => RValue::Use(Operand::Const(Const::Undef)),
            };
            self.emit(StmtKind::Assign(Place::Local(l), rv));
            self.terminate(Term::Goto(done));
            self.start(done);
        }
        Ok(())
    }

    fn build_one(
        &mut self,
        sig: &FnSig,
        params: &'a FormalParameters<'a>,
        fbody: &'a FunctionBody<'a>,
        span: Span,
    ) -> R<Body> {
        let name = sig.ll_name.trim_start_matches('@').to_string();
        if sig.is_async || sig.is_generator {
            return self.build_coroutine(sig, &name, params, fbody, span, None);
        }
        self.body = Body::new(name, (sig.ret.clone(), sig.ret_repr));
        self.body.is_async = sig.is_async;
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();

        for (i, p) in params.items.iter().enumerate() {
            let ty = sig.params.get(i).cloned().unwrap_or(Ty::Void);
            let repr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
            self.bind_param(&p.pattern, ty, repr);
        }
        // The rest is the last parameter, and the call site already packed it.
        if let Some(rest) = &params.rest {
            let i = params.items.len();
            let ty = sig.params.get(i).cloned().unwrap_or(Ty::Void);
            let repr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
            self.bind_param(&rest.rest.argument, ty, repr);
        }

        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);
        self.create_param_cells();
        self.flush_param_cells();
        self.unpack_params()?;
        self.bind_defaults(params, &sig.params, &sig.param_repr, sig.min_args)?;
        for st in &fbody.statements {
            self.stmt(st)?;
        }
        // Falling off the end is only legal when nothing was promised.
        if sig.ret == Ty::Void {
            self.terminate(Term::Return(None));
        } else {
            self.terminate(Term::Unreachable);
        }
        let _ = span;
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    // -------------------------------------------------------- statements

    fn stmt(&mut self, stmt: &'a Statement<'a>) -> R<()> {
        self.span = stmt.span();
        match stmt {
            Statement::VariableDeclaration(d) => self.var_decl(d),
            Statement::ExpressionStatement(e) => {
                let (rv, ty, repr) = self.expr(&e.expression)?;
                // A discarded value is still a value, and a counted one has to
                // be released. A call that can unwind is already a terminator
                // with a destination, so it lands in a local and the release
                // pass sees it die; one that cannot unwind stays an rvalue, and
                // evaluating it in place gave the reference it produced nowhere
                // to go. `b.fill(0);` as a statement leaked the array it
                // answers, once per call, and `b.slice(0, 2);` leaked the one
                // it built.
                if crate::mir::rc_managed(&ty) {
                    let o = self.into_temp(rv, ty, repr);
                    self.emit(StmtKind::Eval(RValue::Use(o)));
                } else {
                    self.emit(StmtKind::Eval(rv));
                }
                Ok(())
            }
            Statement::BlockStatement(b) => {
                for s in &b.body {
                    self.stmt(s)?;
                }
                Ok(())
            }
            Statement::EmptyStatement(_) => Ok(()),
            Statement::IfStatement(s) => self.if_stmt(s),
            Statement::WhileStatement(s) => self.while_stmt(s),
            Statement::DoWhileStatement(s) => self.do_while(s),
            Statement::ForStatement(s) => self.for_stmt(s),
            Statement::ReturnStatement(s) => self.return_stmt(s),
            Statement::BreakStatement(s) => self.break_stmt(s),
            Statement::ContinueStatement(s) => self.continue_stmt(s),
            Statement::ThrowStatement(s) => {
                let (rv, ty, repr) = self.expr(&s.argument)?;
                let o = self.owned(rv, ty, repr);
                self.used_rt.insert("ts_throw");
                // A throw caught by a `try` in this same function reaches that
                // handler's pad, so it is an edge like any other and liveness
                // follows it. Outside a `try` there is nothing left in this
                // frame to release: everything it owned is dead by the throw
                // and `rc.rs` has already placed those releases above it.
                let unwind = self.catch_target();
                self.terminate(Term::Throw { value: o, unwind });
                self.stop();
                Ok(())
            }
            Statement::TryStatement(s) => self.try_stmt(s),
            Statement::ForOfStatement(s) => self.for_of(s),
            Statement::ForInStatement(s) => self.for_in(s),
            Statement::SwitchStatement(s) => self.switch_stmt(s),
            Statement::LabeledStatement(s) => {
                self.pending_label = Some(s.label.name.to_string());
                self.stmt(&s.body)
            }
            other => err(self.file, 
                other.span(),
                format!("{} is not supported yet in the MIR builder", stmt_kind(other)),
            ),
        }
    }

    fn var_decl(&mut self, decl: &'a VariableDeclaration<'a>) -> R<()> {
        self.var_decl_boxed(decl)?;
        Ok(())
    }

    /// Declares, and reports which of the new bindings live in a heap cell.
    fn var_decl_boxed(&mut self, decl: &'a VariableDeclaration<'a>) -> R<Vec<LocalId>> {
        let mut boxed_locals = Vec::new();
        for d in &decl.declarations {
            // A declarator that names a module was resolved at compile time
            // and has nothing to store.
            if self.module_binding(d) {
                continue;
            }
            let BindingPattern::BindingIdentifier(id) = &d.id else {
                // A destructuring binding evaluates its source once and then
                // pulls each name out of it.
                let Some(init) = &d.init else {
                    return err(self.file, d.span, "a destructuring binding needs an initialiser");
                };
                let (rv, t, r) = self.expr(init)?;
                let src = self.materialise(rv, t.clone(), r);
                self.bind_pattern(&d.id, src, &t, r)?;
                continue;
            };
            let Some(sym) = self.sym_of(id) else { continue };
            if let Some((name, ty, repr)) = self.globals.get(&sym).cloned() {
                if let Some(init) = &d.init {
                    let (rv, _, _) = self.expr_as(init, &ty, repr)?;
                    self.emit(StmtKind::Assign(Place::Global(name), rv));
                }
                continue;
            }
            let ty = self.var_ty(sym);
            let repr = self.var_repr(sym);
            let l = self.body.new_local(ty.clone(), repr, Some(id.name.to_string()));
            let boxed = self.a.boxed.contains(&sym);
            self.body.locals[l as usize].boxed = boxed;
            self.body.locals[l as usize].cell = boxed;
            self.vars.insert(sym, l);
            self.emit(StmtKind::StorageLive(l));
            let init_val = match &d.init {
                Some(init) => {
                    let (rv, t, r) = self.expr_as(init, &ty, repr)?;
                    Some(self.materialise(rv, t, r))
                }
                None => None,
            };
            if boxed {
                // The cell exists whether or not there was an initialiser, so
                // a closure taking the variable before it is assigned still
                // shares the same storage.
                let seed = init_val.clone().unwrap_or_else(|| zero_of(&ty, repr));
                self.emit(StmtKind::Assign(Place::Local(l), RValue::NewCell(seed)));
            } else if let Some(v) = init_val {
                self.emit(StmtKind::Assign(Place::Local(l), RValue::Use(v)));
            }
            if boxed {
                boxed_locals.push(l);
            }
        }
        Ok(boxed_locals)
    }

    /// `for (let i = ...)` gives every iteration its own `i`, so a closure made
    /// in one turn keeps the value it saw rather than following the counter.
    ///
    /// The copy goes after the body and before the update, which is the order
    /// the specification uses. Copying at the top of the body instead would
    /// hand the closure a cell the update then walks on, and three closures
    /// over `i` would read 1, 2, 3 rather than 0, 1, 2.
    fn fresh_iteration_cells(&mut self, cells: &[LocalId]) {
        for &l in cells {
            let ty = self.body.ty_of(l).clone();
            let repr = self.body.repr_of(l);
            let cur = self.into_temp(RValue::Load(Place::Cell(l)), ty, repr);
            self.emit(StmtKind::Assign(Place::Local(l), RValue::NewCell(cur)));
        }
    }

    /// Bind every name in a pattern to the matching part of `src`.
    ///
    /// The source is read once and each name is a field or an index into it,
    /// so `const { x, y } = p` costs two loads rather than two evaluations of
    /// p. Nested patterns recurse, which is what makes `[{ a }, b]` work.
    fn bind_pattern(
        &mut self,
        pattern: &'a BindingPattern<'a>,
        src: Operand,
        src_ty: &Ty,
        src_repr: Repr,
    ) -> R<()> {
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                let Some(sym) = self.sym_of(id) else { return Ok(()) };
                let ty = self.var_ty(sym);
                let repr = self.var_repr(sym);
                let l = self.body.new_local(ty.clone(), repr, Some(id.name.to_string()));
                let boxed = self.a.boxed.contains(&sym);
                self.body.locals[l as usize].boxed = boxed;
                self.body.locals[l as usize].cell = boxed;
            self.body.locals[l as usize].cell = boxed;
                self.vars.insert(sym, l);
                let (conv, _, _) =
                    self.convert(RValue::Use(src), src_ty.clone(), src_repr, &ty, repr);
                let rv = if boxed {
                    let v = self.materialise(conv, ty.clone(), repr);
                    RValue::NewCell(v)
                } else {
                    conv
                };
                self.emit(StmtKind::Assign(Place::Local(l), rv));
                Ok(())
            }
            BindingPattern::ObjectPattern(o) => {
                for prop in &o.properties {
                    let Some(name) = crate::infer::prop_name(&prop.key) else {
                        return err(self.file, o.span, "a computed key is not supported yet in the MIR builder");
                    };
                    let (rv, fty, fr) =
                        self.member_of(src.clone(), src_ty, &name, o.span)?;
                    let v = self.materialise(rv, fty.clone(), fr);
                    self.bind_pattern(&prop.value, v, &fty, fr)?;
                }
                if o.rest.is_some() {
                    return err(self.file, o.span, "a rest binding is not supported yet in the MIR builder");
                }
                Ok(())
            }
            BindingPattern::ArrayPattern(a) => {
                for (i, el) in a.elements.iter().enumerate() {
                    let Some(el) = el else { continue };
                    let (rv, ety, er) = self.element_of(src.clone(), src_ty, i, a.span)?;
                    let v = self.materialise(rv, ety.clone(), er);
                    self.bind_pattern(el, v, &ety, er)?;
                }
                // The rest is what `slice` answers from where the named
                // elements stopped, which is one call rather than a loop.
                if let Some(rest) = &a.rest {
                    let Ty::Array(elem) = src_ty.inner().clone() else {
                        return err(self.file, rest.span, format!("a rest element of `{src_ty}` is not supported"));
                    };
                    let from = Operand::Const(Const::F64((a.elements.len() as f64).to_bits()));
                    let arr_ty = Ty::Array(elem);
                    let rv = self.rt_call(
                        "ts_array_slice",
                        vec![src, from, Operand::Const(Const::F64(0f64.to_bits())), Operand::Const(Const::Bool(false))],
                        arr_ty.clone(),
                        Repr::F64,
                    );
                    let v = self.into_temp(rv, arr_ty.clone(), Repr::F64);
                    self.bind_pattern(&rest.argument, v, &arr_ty, Repr::F64)?;
                }
                Ok(())
            }
            BindingPattern::AssignmentPattern(p) => {
                // `{ x = 1 }` takes the default when the field is undefined.
                let is_missing = self.is_nullish(src.clone(), src_ty);
                let out = self.temp(src_ty.clone(), src_repr);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(src)));
                let use_default = self.fresh();
                let done = self.fresh();
                self.terminate(Term::If { cond: is_missing, then: use_default, else_: done });
                self.start(use_default);
                let (rv, _, _) = self.expr_as(&p.right, src_ty, src_repr)?;
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(done));
                self.start(done);
                self.bind_pattern(
                    &p.left,
                    Operand::Copy(Place::Local(out)),
                    src_ty,
                    src_repr,
                )
            }
        }
    }

    /// One named field of a value, for a destructuring binding.
    fn member_of(
        &mut self,
        src: Operand,
        src_ty: &Ty,
        name: &str,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(base) = src.local() else {
            return err(self.file, span, "this destructuring source is not supported yet in the MIR builder");
        };
        match src_ty.inner() {
            Ty::Shape(idx) => {
                let Some(shape) = self.a.shapes.get(*idx as usize).cloned() else {
                    return err(self.file, span, "unknown object layout");
                };
                let Some(at) = shape.fields.iter().position(|f| f.name == name) else {
                    return err(self.file, span, format!("this object has no field `{name}`"));
                };
                let f = shape.fields[at].clone();
                Ok((
                    RValue::Load(Place::Field {
                        base,
                        index: at as u32,
                        owner: FieldOwner::Shape(*idx),
                    }),
                    f.ty,
                    f.repr,
                ))
            }
            Ty::Class(cname) => {
                let Some(info) = self.a.classes.get(cname).cloned() else {
                    return err(self.file, span, format!("unknown class `{cname}`"));
                };
                let Some(at) = info.fields.iter().position(|f| f.name == name) else {
                    return err(self.file, span, format!("`{cname}` has no field `{name}`"));
                };
                let f = info.fields[at].clone();
                Ok((
                    RValue::Load(Place::Field {
                        base,
                        index: at as u32,
                        owner: FieldOwner::Class(cname.clone()),
                    }),
                    f.ty,
                    f.repr,
                ))
            }
            other => err(self.file, 
                span,
                format!("destructuring {other} is not supported yet in the MIR builder"),
            ),
        }
    }

    /// One positional element, for an array or tuple destructuring binding.
    fn element_of(
        &mut self,
        src: Operand,
        src_ty: &Ty,
        at: usize,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(base) = src.local() else {
            return err(self.file, span, "this destructuring source is not supported yet in the MIR builder");
        };
        match src_ty.inner() {
            // A tuple has a fixed layout, so each position is a field.
            Ty::Tuple(items) => {
                let Some(ety) = items.get(at).cloned() else {
                    return err(self.file, span, format!("this tuple has no element {at}"));
                };
                let Some(&shape) = self.a.tuple_shape.get(items) else {
                    return err(self.file, span, "unknown tuple layout");
                };
                Ok((
                    RValue::Load(Place::Field {
                        base,
                        index: at as u32,
                        owner: FieldOwner::Tuple(shape),
                    }),
                    ety,
                    Repr::F64,
                ))
            }
            Ty::Array(elem) => {
                // Reading past the end gives undefined, as an ordinary index
                // read does.
                let e = (**elem).clone();
                let elem_ty = if e.is_num() { Ty::Num } else { e };
                let want = elem_ty.clone().opt();
                let out = self.temp(want.clone(), Repr::F64);
                let len = self.into_temp(RValue::Len(src.clone()), Ty::Num, Repr::Int);
                let in_range = self.into_temp(
                    RValue::Binary(BinOp::Lt, Operand::Const(Const::Int(at as i64)), len),
                    Ty::Bool,
                    Repr::Int,
                );
                let have = self.fresh();
                let miss = self.fresh();
                let join = self.fresh();
                self.terminate(Term::If { cond: in_range, then: have, else_: miss });
                self.start(have);
                let load = RValue::Load(Place::Index {
                    base,
                    index: Box::new(Operand::Const(Const::Int(at as i64))),
                });
                let er = self.elem_r(&elem_ty);
                let (conv, _, _) = self.convert(load, elem_ty, er, &want, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), conv));
                self.terminate(Term::Goto(join));
                self.start(miss);
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Undef)),
                ));
                self.terminate(Term::Goto(join));
                self.start(join);
                Ok((RValue::Use(Operand::Copy(Place::Local(out))), want, Repr::F64))
            }
            other => err(self.file, 
                span,
                format!("destructuring {other} is not supported yet in the MIR builder"),
            ),
        }
    }

    fn if_stmt(&mut self, s: &'a IfStatement<'a>) -> R<()> {
        let (rv, ty, repr) = self.expr(&s.test)?;
        let cond = self.materialise(rv, ty, repr);
        let then_b = self.fresh();
        let else_b = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond, then: then_b, else_: else_b });

        self.start(then_b);
        self.stmt(&s.consequent)?;
        self.terminate(Term::Goto(join));

        self.start(else_b);
        if let Some(alt) = &s.alternate {
            self.stmt(alt)?;
        }
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok(())
    }

    fn while_stmt(&mut self, s: &'a WhileStatement<'a>) -> R<()> {
        let head = self.fresh();
        let body_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let (rv, ty, repr) = self.expr(&s.test)?;
        let cond = self.materialise(rv, ty, repr);
        self.terminate(Term::If { cond, then: body_b, else_: exit });

        self.push_loop(head, exit);
        self.start(body_b);
        self.stmt(&s.body)?;
        self.terminate(Term::Goto(head));
        self.pop_loop();

        self.start(exit);
        Ok(())
    }

    fn do_while(&mut self, s: &'a DoWhileStatement<'a>) -> R<()> {
        let body_b = self.fresh();
        let test_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(body_b));

        self.push_loop(test_b, exit);
        self.start(body_b);
        self.stmt(&s.body)?;
        self.terminate(Term::Goto(test_b));
        self.pop_loop();

        self.start(test_b);
        let (rv, ty, repr) = self.expr(&s.test)?;
        let cond = self.materialise(rv, ty, repr);
        self.terminate(Term::If { cond, then: body_b, else_: exit });

        self.start(exit);
        Ok(())
    }

    /// A `for` loop whose stores can be freed from growing their arrays is
    /// emitted twice, once behind a length test and once as it always was.
    ///
    /// `a[i] = v` calls `ts_array_ensure` on every turn. The call is opaque and
    /// it moves the payload, so LLVM reloads the length and the data pointer
    /// after it and can hoist neither out of the loop. Where the index is the
    /// loop's own variable, the store cannot grow an array that is already as
    /// long as the loop's bound, and that is a question one test outside the
    /// loop answers.
    ///
    /// Splitting rather than growing up front is what keeps this exact. Growing
    /// `b` in the preheader would leave it longer than JavaScript would on any
    /// path that breaks, throws, or never runs; the test does not touch it, and
    /// the slow copy is the program as it was.
    fn for_stmt(&mut self, s: &'a ForStatement<'a>) -> R<()> {
        let guard = self.a.loop_guards.get(&s.node_id()).cloned();
        let Some(guard) = guard else { return self.for_loop(s, &[]) };
        let Some(cond) = self.long_enough(&guard)? else { return self.for_loop(s, &[]) };

        let fast = self.fresh();
        let slow = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond, then: fast, else_: slow });

        self.start(fast);
        self.for_loop(s, &guard.guarded)?;
        self.terminate(Term::Goto(join));

        self.start(slow);
        self.for_loop(s, &[])?;
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok(())
    }

    /// `every guarded array is at least as long as the loop's bound`, or
    /// `None` where one of them is not a local this frame can name.
    fn long_enough(&mut self, guard: &crate::infer::LoopGuard) -> R<Option<Operand>> {
        let Some(bound) = self.array_by_symbol(guard.bound) else { return Ok(None) };
        let bound_len = self.into_temp(RValue::Len(bound), Ty::Num, Repr::Int);
        let mut cond: Option<Operand> = None;
        for g in &guard.guarded {
            let Some(arr) = self.array_by_symbol(*g) else { return Ok(None) };
            let len = self.into_temp(RValue::Len(arr), Ty::Num, Repr::Int);
            let ok = self.into_temp(
                RValue::Binary(BinOp::Ge, len, bound_len.clone()),
                Ty::Bool,
                Repr::Int,
            );
            cond = Some(match cond {
                None => ok,
                Some(prev) => {
                    self.into_temp(RValue::Binary(BinOp::BitAnd, prev, ok), Ty::Bool, Repr::Int)
                }
            });
        }
        Ok(cond)
    }

    /// The value of an array-typed variable, named by its symbol rather than
    /// by an expression, because the loop guard is not written in the program.
    fn array_by_symbol(&mut self, sym: SymbolId) -> Option<Operand> {
        if let Some((name, ty, repr)) = self.globals.get(&sym).cloned() {
            return Some(self.into_temp(RValue::Load(Place::Global(name)), ty, repr));
        }
        let l = *self.vars.get(&sym)?;
        if self.body.locals[l as usize].boxed {
            return None;
        }
        Some(Operand::Copy(Place::Local(l)))
    }

    fn for_loop(&mut self, s: &'a ForStatement<'a>, no_grow: &[SymbolId]) -> R<()> {
        let saved = std::mem::replace(&mut self.no_grow, no_grow.iter().copied().collect());
        let r = self.for_loop_inner(s);
        self.no_grow = saved;
        r
    }

    fn for_loop_inner(&mut self, s: &'a ForStatement<'a>) -> R<()> {
        let mut per_iter: Vec<LocalId> = Vec::new();
        match &s.init {
            Some(ForStatementInit::VariableDeclaration(d)) => {
                let boxed = self.var_decl_boxed(d)?;
                // Only `let` and `const` are re-bound each turn; `var` has one
                // binding for the whole function.
                if d.kind != VariableDeclarationKind::Var {
                    per_iter = boxed;
                }
            }
            Some(e) => {
                let ex = e.as_expression().expect("for-init is an expression");
                let (rv, _, _) = self.expr(ex)?;
                self.emit(StmtKind::Eval(rv));
            }
            None => {}
        }
        // The first iteration gets its own binding too, before the first test.
        self.fresh_iteration_cells(&per_iter);
        let head = self.fresh();
        let body_b = self.fresh();
        let step_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        match &s.test {
            Some(t) => {
                let (rv, ty, repr) = self.expr(t)?;
                let cond = self.materialise(rv, ty, repr);
                self.terminate(Term::If { cond, then: body_b, else_: exit });
            }
            None => self.terminate(Term::Goto(body_b)),
        }

        self.push_loop(step_b, exit);
        self.start(body_b);
        self.stmt(&s.body)?;
        self.terminate(Term::Goto(step_b));
        self.pop_loop();

        self.start(step_b);
        self.fresh_iteration_cells(&per_iter);
        if let Some(u) = &s.update {
            let (rv, _, _) = self.expr(u)?;
            self.emit(StmtKind::Eval(rv));
        }
        self.terminate(Term::Goto(head));

        self.start(exit);
        Ok(())
    }

    /// `try` / `catch` / `finally`.
    ///
    /// The handler block is a landing pad: every call in the body carries an
    /// unwind edge to it, the unwinder walks DWARF CFI to find it, and nothing
    /// at all is written on the way in. A `try` that does not throw therefore
    /// costs exactly what the same code without it costs.
    fn try_stmt(&mut self, t: &'a TryStatement<'a>) -> R<()> {
        let body_b = self.fresh();
        let catch_b = self.fresh();
        let end_b = self.fresh();

        // Whether this pad stops the exception is not simply whether this `try`
        // has a `catch`. A bare `finally` nested inside one that does catch is
        // still in a frame that handles the exception, and the unwinder decides
        // per frame, in a first pass, whether to unwind to it at all: a pad
        // that says only `cleanup` is passed over, and the outer `catch` in
        // this same function is then never reached. So the answer is
        // inherited, and it has to be settled before the body is built because
        // a `try` inside that body asks the same question of this one.
        let enclosing_catches = self
            .unwind
            .last()
            .is_some_and(|b| self.body.blocks[*b as usize].catches);
        self.body.blocks[catch_b as usize].catches = t.handler.is_some() || enclosing_catches;

        self.terminate(Term::Goto(body_b));

        // Inside the block, a call that throws lands in the handler.
        self.start(body_b);
        self.unwind.push(catch_b);
        let depth = self.cleanups.len();
        if let Some(f) = &t.finalizer {
            self.cleanups.push(Cleanup::Finally(f));
        }
        for st in &t.block.body {
            self.stmt(st)?;
        }
        // Falling off the end owes the same work every other exit does.
        self.run_cleanups(depth)?;
        self.cleanups.truncate(depth);
        self.unwind.pop();
        self.terminate(Term::Goto(end_b));

        // Reached with the frame intact, which is what lets the handler read
        // what the body still held.
        self.start(catch_b);
        let catch_depth = self.cleanups.len();
        if let Some(f) = &t.finalizer {
            self.cleanups.push(Cleanup::Finally(f));
        }
        if let Some(handler) = &t.handler {
            if let Some(param) = &handler.param {
                let BindingPattern::BindingIdentifier(id) = &param.pattern else {
                    return err(self.file, t.span, "a destructured catch binding is not supported yet");
                };
                if let Some(sym) = self.sym_of(id) {
                    let ty = self.var_ty(sym);
                    let repr = self.var_repr(sym);
                    let l = self.body.new_local(ty.clone(), repr, Some(id.name.to_string()));
                    self.vars.insert(sym, l);
                    let exc = self.rt_call("ts_current_exc", vec![], ty, repr);
                    self.emit(StmtKind::Assign(Place::Local(l), exc));
                }
            }
            for st in &handler.body.body {
                self.stmt(st)?;
            }
        }
        self.run_cleanups(catch_depth)?;
        self.cleanups.truncate(catch_depth);
        // With no catch clause the exception carries on after the finally has
        // run: to the next handler out in this function where there is one,
        // and out of the frame entirely where there is not.
        if t.handler.is_none() {
            match self.unwind.last().copied() {
                Some(outer) => self.terminate(Term::Goto(outer)),
                None => self.terminate(Term::Resume),
            }
        } else {
            self.terminate(Term::Goto(end_b));
        }

        self.start(end_b);
        Ok(())
    }

    /// A runtime call with no arguments that cannot throw.
    fn rt_call_pure(&self, name: &'static str) -> RValue {
        RValue::Call { func: Callee::Runtime(name), args: vec![] }
    }

    /// `for (const x of xs)`. Over an array this is an index loop rather than
    /// an iterator: the length is read once per turn and the element is loaded
    /// directly, which is what lets the bounds check fall away.
    /// `for (const v of gen())`, one `next()` per turn.
    fn for_of_generator(
        &mut self,
        s: &'a ForOfStatement<'a>,
        d: &'a VariableDeclarator<'a>,
        subject: Operand,
        elem: Ty,
    ) -> R<()> {
        let head = self.fresh();
        let body_b = self.fresh();
        let end = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let call = self.rt_call("ts_gen_next", vec![subject.clone()], Ty::Bool, Repr::Int);
        let got = self.into_temp(call, Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond: got, then: body_b, else_: end });

        self.start(body_b);
        let bits = self.into_temp(
            self.rt_call_args("ts_gen_value", vec![subject]),
            Ty::Num,
            Repr::Int,
        );
        self.used_rt.insert("ts_gen_value");
        let er = self.elem_r(&elem);
        let raw = self.into_temp(RValue::FromBits(bits, elem.clone()), elem.clone(), Repr::F64);
        let v = self.convert(RValue::Use(raw), elem.clone(), Repr::F64, &elem, er);
        let v = self.materialise(v.0, elem.clone(), er);
        self.bind_pattern(&d.id, v, &elem, er)?;

        self.loops.push(LoopTargets { brk: end, cont: Some(head), finally_depth: self.cleanups.len() });
        self.stmt(&s.body)?;
        self.loops.pop();
        self.terminate(Term::Goto(head));

        self.start(end);
        Ok(())
    }

    /// `for await (const v of asyncGen())`, one step per turn.
    ///
    /// A step is a promise rather than a value, because the body may `await`
    /// between two yields. The `await` is inside the loop, so the enclosing
    /// body parks here like anywhere else and the index, the generator and the
    /// step promise all land in its frame.
    fn for_of_async_generator(
        &mut self,
        s: &'a ForOfStatement<'a>,
        d: &'a VariableDeclarator<'a>,
        subject: Operand,
        elem: Ty,
        step: StepPair,
    ) -> R<()> {
        let head = self.fresh();
        let body_b = self.fresh();
        let end = self.fresh();
        // The lock the specification requires, held for the length of the
        // loop. Two consumers reading alternate chunks is a wrong answer
        // rather than a missing feature, and a second one is refused by name.
        if let Some(lock) = step.lock {
            let rv = self.rt_call_args(lock, vec![subject.clone()]);
            self.emit(StmtKind::Eval(rv));
            self.used_rt.insert(lock);
        }
        self.terminate(Term::Goto(head));

        self.start(head);
        let (p, bits) = self.agen_step(subject.clone(), &elem, s.span, step.next)?;
        let done = self.into_temp(
            self.rt_call_args(step.done, vec![p]),
            Ty::Bool,
            Repr::Int,
        );
        self.used_rt.insert(step.done);
        self.terminate(Term::If { cond: done, then: end, else_: body_b });

        self.start(body_b);
        let er = self.elem_r(&elem);
        let raw = self.into_temp(RValue::FromBits(bits, elem.clone()), elem.clone(), Repr::F64);
        let v = self.convert(RValue::Use(raw), elem.clone(), Repr::F64, &elem, er);
        let v = self.materialise(v.0, elem.clone(), er);
        self.bind_pattern(&d.id, v, &elem, er)?;

        self.loops.push(LoopTargets {
            brk: end,
            cont: Some(head),
            finally_depth: self.cleanups.len(),
        });
        self.stmt(&s.body)?;
        self.loops.pop();
        self.terminate(Term::Goto(head));

        self.start(end);
        // Both ways out of the loop land here, which is what makes one pair of
        // calls enough. Unlocking is unconditional; cancelling is not, and it
        // does not have to be tested for: a loop that ran to the end left the
        // stream closed and cancelling one of those does nothing, while a
        // `break` left it open and this is what stops the source.
        if let Some(unlock) = step.unlock {
            let rv = self.rt_call_args(unlock, vec![subject.clone()]);
            self.emit(StmtKind::Eval(rv));
            self.used_rt.insert(unlock);
        }
        if let Some(cancel) = step.cancel {
            let rv = self.rt_call(cancel, vec![subject], Ty::Promise(Box::new(Ty::Void)), Repr::F64);
            let _ = self.into_temp(rv, Ty::Promise(Box::new(Ty::Void)), Repr::F64);
            self.used_rt.insert(cancel);
        }
        Ok(())
    }

    /// Ask an async generator for one more value and wait for it.
    ///
    /// Answers with the step promise, still live, and the raw bits the await
    /// produced. The promise is what says whether the step ended the body, so
    /// it is read again after the `await` and stays live across it.
    fn agen_step(
        &mut self,
        subject: Operand,
        elem: &Ty,
        span: Span,
        next: &'static str,
    ) -> R<(Operand, Operand)> {
        let pty = Ty::Promise(Box::new(elem.clone()));
        let rv = self.rt_call(next, vec![subject], pty.clone(), Repr::F64);
        let p = self.into_temp(rv, pty, Repr::F64);
        self.used_rt.insert(next);
        let Some(p_l) = p.local() else {
            return err(self.file, span, "an async generator step needs its promise in a local");
        };
        let dest = self.temp(Ty::Num, Repr::Int);
        let next = self.fresh();
        let unwind = self.unwind_target();
        self.terminate(Term::Await {
            promise: Operand::Copy(Place::Local(p_l)),
            dest: Some(Place::Local(dest)),
            ret: next,
            unwind,
        });
        self.start(next);
        Ok((Operand::Copy(Place::Local(p_l)), Operand::Copy(Place::Local(dest))))
    }

    /// `yield* inner`: hand over everything `inner` hands over, one at a time.
    ///
    /// A loop around the inner generator rather than a transfer of control,
    /// which is all the difference there is here: `return` out of a generator
    /// and `next(v)` into one are both compile errors, and a generator has no
    /// `throw` or `return` method to pass through, so there is nothing a
    /// transfer would carry that this loop drops.
    fn yield_delegate(&mut self, inner: &'a Expression<'a>, span: Span) -> R<()> {
        let (rv, ity, ir) = self.expr(inner)?;
        let subject = self.materialise(rv, ity.clone(), ir);
        match ity.inner().clone() {
            Ty::Gen(e) => self.delegate_generator(subject, *e),
            Ty::AsyncGen(e) => self.delegate_async_generator(subject, *e, span),
            _ => self.delegate_snapshot(subject, ity, span),
        }
    }

    /// Whatever a `for...of` would walk by index: an array, and the dense
    /// snapshot the runtime builds for the rest.
    fn delegate_snapshot(&mut self, subject: Operand, ity: Ty, span: Span) -> R<()> {
        let (subject, elem) = match ity.inner().clone() {
            Ty::Array(e) => (subject, *e),
            Ty::Iter(e) => {
                self.runtime_array(&e, "iterating", span)?;
                let arr = Ty::Array(e.clone());
                let rv = self.rt_call("ts_iter_rest", vec![subject], arr.clone(), Repr::F64);
                (self.materialise(rv, arr, Repr::F64), *e)
            }
            Ty::Set(e) => {
                self.runtime_array(&e, "iterating", span)?;
                let arr = Ty::Array(e.clone());
                let rv = self.rt_call("ts_map_keys", vec![subject], arr.clone(), Repr::F64);
                (self.materialise(rv, arr, Repr::F64), *e)
            }
            Ty::Str => {
                let arr = Ty::Array(Box::new(Ty::Str));
                let rv = self.rt_call("ts_str_chars", vec![subject], arr.clone(), Repr::F64);
                (self.materialise(rv, arr, Repr::F64), Ty::Str)
            }
            other => {
                return err(self.file, span, format!("`yield* {other}` is not supported yet in the MIR builder"));
            }
        };
        let Some(base) = subject.local() else {
            return err(self.file, span, "`yield*` needs its subject in a local");
        };
        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(Operand::Const(Const::Int(0)))));

        let head = self.fresh();
        let body_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let len = self.into_temp(RValue::Len(subject.clone()), Ty::Num, Repr::Int);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.start(body_b);
        let er = self.elem_r(&elem);
        let load = RValue::Load(Place::Index {
            base,
            index: Box::new(Operand::Copy(Place::Local(idx))),
        });
        let v = self.into_temp(load, elem.clone(), er);
        self.hand_over(v, elem, er);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(idx)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));

        self.start(exit);
        Ok(())
    }

    fn delegate_generator(&mut self, subject: Operand, elem: Ty) -> R<()> {
        let head = self.fresh();
        let body_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let call = self.rt_call("ts_gen_next", vec![subject.clone()], Ty::Bool, Repr::Int);
        let got = self.into_temp(call, Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond: got, then: body_b, else_: exit });

        self.start(body_b);
        let bits = self.into_temp(
            self.rt_call_args("ts_gen_value", vec![subject]),
            Ty::Num,
            Repr::Int,
        );
        self.used_rt.insert("ts_gen_value");
        let v = self.into_temp(RValue::FromBits(bits, elem.clone()), elem.clone(), Repr::F64);
        self.hand_over(v, elem, Repr::F64);
        self.terminate(Term::Goto(head));

        self.start(exit);
        Ok(())
    }

    fn delegate_async_generator(&mut self, subject: Operand, elem: Ty, span: Span) -> R<()> {
        let head = self.fresh();
        let body_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let (p, bits) = self.agen_step(subject, &elem, span, "ts_agen_step")?;
        let done = self.into_temp(
            self.rt_call_args("ts_agen_step_done", vec![p]),
            Ty::Bool,
            Repr::Int,
        );
        self.used_rt.insert("ts_agen_step_done");
        self.terminate(Term::If { cond: done, then: exit, else_: body_b });

        self.start(body_b);
        let v = self.into_temp(RValue::FromBits(bits, elem.clone()), elem.clone(), Repr::F64);
        self.hand_over(v, elem, Repr::F64);
        self.terminate(Term::Goto(head));

        self.start(exit);
        Ok(())
    }

    /// One `yield` of an already-evaluated value, as the delegation loops need
    /// it. The value widens to a double first, because that is how a generator
    /// carries what it hands over.
    fn hand_over(&mut self, v: Operand, ty: Ty, repr: Repr) {
        let value = self.coerce(v, ty, repr, Repr::F64);
        let next = self.fresh();
        self.terminate(Term::Yield { value, ret: next });
        self.start(next);
    }

    fn for_of(&mut self, s: &'a ForOfStatement<'a>) -> R<()> {
        let ForStatementLeft::VariableDeclaration(decl) = &s.left else {
            return err(self.file, s.span, "this for-of binding is not supported yet in the MIR builder");
        };
        let Some(d) = decl.declarations.first() else {
            return err(self.file, s.span, "for-of without a binding");
        };
        let (rv, subject_ty, sr) = self.expr(&s.right)?;
        let subject = self.materialise(rv, subject_ty.clone(), sr);
        // An iterator is drained into an array once, rather than resumed per
        // turn: the runtime already builds the backing array, and walking it by
        // index keeps the loop the same shape as any other for-of.
        // A generator is walked lazily: it may be endless, and running it to
        // the end to build an array would not terminate. Every other subject
        // here is a snapshot the runtime already has.
        if let Ty::Gen(e) = subject_ty.inner().clone() {
            return self.for_of_generator(s, d, subject, *e);
        }
        if let Ty::AsyncGen(e) = subject_ty.inner().clone() {
            return self.for_of_async_generator(s, d, subject, *e, StepPair::AGEN);
        }
        // The same loop, against a different pair of helpers. From the loop's
        // side an async generator and a stream are the same thing: a promise
        // per step and a question about whether it was the last.
        if let Ty::ReadableStream(e) = subject_ty.inner().clone() {
            return self.for_of_async_generator(s, d, subject, *e, StepPair::STREAM);
        }
        let (subject, subject_ty) = match subject_ty.inner().clone() {
            Ty::Iter(e) => {
                self.runtime_array(&e, "iterating", s.span)?;
                let arr_ty = Ty::Array(e);
                let rv = self.rt_call("ts_iter_rest", vec![subject], arr_ty.clone(), Repr::F64);
                let v = self.materialise(rv, arr_ty.clone(), Repr::F64);
                (v, arr_ty)
            }
            Ty::Str => {
                let arr_ty = Ty::Array(Box::new(Ty::Str));
                let rv = self.rt_call("ts_str_chars", vec![subject], arr_ty.clone(), Repr::F64);
                let v = self.materialise(rv, arr_ty.clone(), Repr::F64);
                (v, arr_ty)
            }
            // Iterating a Set yields its elements and a Map its entries, which
            // is the same dense snapshot `values()` and `entries()` build.
            Ty::Set(e) => {
                self.runtime_array(&e, "iterating", s.span)?;
                let arr_ty = Ty::Array(e);
                let rv = self.rt_call("ts_map_keys", vec![subject], arr_ty.clone(), Repr::F64);
                let v = self.materialise(rv, arr_ty.clone(), Repr::F64);
                (v, arr_ty)
            }
            Ty::Map(k, v) => {
                let pair = Ty::Tuple(vec![(*k).clone(), (*v).clone()]);
                let arr_ty = Ty::Array(Box::new(pair));
                let rv = self.map_entries(subject, &k, &v, s.span)?;
                let val = self.materialise(rv, arr_ty.clone(), Repr::F64);
                (val, arr_ty)
            }
            // A query walks as its pairs, which is the same zip a `Map` gets
            // over a different pair of helpers.
            Ty::SearchParams => {
                let pair = Ty::Tuple(vec![Ty::Str, Ty::Str]);
                let arr_ty = Ty::Array(Box::new(pair));
                let rv = self.zip_entries(
                    subject,
                    "ts_params_keys",
                    "ts_params_values",
                    &Ty::Str,
                    &Ty::Str,
                    s.span,
                )?;
                let val = self.materialise(rv, arr_ty.clone(), Repr::F64);
                (val, arr_ty)
            }
            _ => (subject, subject_ty),
        };
        let elem = match subject_ty.inner().clone() {
            Ty::Array(elem) => (*elem).clone(),
            Ty::TypedArray(_) => Ty::Num,
            other => {
                return err(self.file, 
                    s.span,
                    format!("iterating {other} is not supported yet in the MIR builder"),
                )
            }
        };
        self.iterate_array(subject, elem, &d.id, &s.body, s.span, s.r#await)
    }

    /// `for...in` enumerates property names. A layout's are known at compile
    /// time, so the loop walks a constant array of strings; an array's are its
    /// indices, which JavaScript hands out as strings rather than numbers.
    fn for_in(&mut self, s: &'a ForInStatement<'a>) -> R<()> {
        let ForStatementLeft::VariableDeclaration(decl) = &s.left else {
            return err(self.file, s.span, "this for-in binding is not supported yet in the MIR builder");
        };
        let Some(d) = decl.declarations.first() else {
            return err(self.file, s.span, "for-in without a binding");
        };
        let (rv, ot, or_) = self.expr(&s.right)?;
        let subject = self.materialise(rv, ot.clone(), or_);

        if let Ty::Array(_) = ot.inner() {
            return self.for_in_array(subject, &d.id, &s.body, s.span);
        }
        let names = self.enum_names(ot.inner(), s.span)?;
        let _ = subject;
        let items: Vec<Operand> = names
            .iter()
            .map(|n| {
                let i = self.intern(n);
                Operand::Const(Const::Str(i))
            })
            .collect();
        let arr_ty = Ty::Array(Box::new(Ty::Str));
        let keys = self.into_temp(
            RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items },
            arr_ty,
            Repr::F64,
        );
        self.iterate_array(keys, Ty::Str, &d.id, &s.body, s.span, false)
    }

    /// The property names of a layout, in the order JavaScript enumerates
    /// them, or why that order is not something the layout decides.
    fn enum_names(&self, ty: &Ty, span: Span) -> R<Vec<String>> {
        let (fields, keys, conflict) = match ty {
            Ty::Shape(i) => {
                let Some(sh) = self.a.shapes.get(*i as usize) else {
                    return err(self.file, span, "unknown object layout");
                };
                (&sh.fields, sh.keys.clone(), sh.key_conflict)
            }
            // A class declares its properties once and in one order, and a
            // base class's come first because that is the order the
            // constructors assign them in.
            Ty::Class(c) => {
                let Some(ci) = self.a.classes.get(c) else {
                    return err(self.file, span, format!("unknown class `{c}`"));
                };
                // A `#private` field is not a property, so nothing enumerates
                // it. The mangled name is what keeps the two apart.
                let keys: Vec<String> = ci
                    .fields
                    .iter()
                    .map(|f| f.name.clone())
                    .filter(|n| !n.starts_with('#'))
                    .collect();
                (&ci.fields, keys, false)
            }
            other => {
                return err(self.file, span, format!("`{other}` has no property names to enumerate"))
            }
        };
        if conflict {
            return err(
                self.file,
                span,
                "this layout was written with more than one property order, so it has no single one to enumerate",
            );
        }
        // An optional property is in the layout whether or not it was ever
        // written, and JavaScript only lists the ones that were.
        if let Some(f) = fields.iter().find(|f| f.ty.nullish().is_some_and(|n| n.undef)) {
            return err(
                self.file,
                span,
                format!(
                    "`{}` is optional, so whether it is a property is not something the layout records",
                    f.name
                ),
            );
        }
        Ok(keys)
    }

    /// `for (const k in a)` over an array hands out `"0"`, `"1"`, and so on.
    fn for_in_array(
        &mut self,
        subject: Operand,
        binding: &'a BindingPattern<'a>,
        body: &'a Statement<'a>,
        span: Span,
    ) -> R<()> {
        let BindingPattern::BindingIdentifier(id) = binding else {
            return err(self.file, span, "this for-in binding is not supported yet in the MIR builder");
        };
        let Some(sym) = self.sym_of(id) else { return Ok(()) };
        let item = self.body.new_local(Ty::Str, Repr::F64, Some(id.name.to_string()));
        self.vars.insert(sym, item);

        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        let head = self.fresh();
        let body_b = self.fresh();
        let step_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let len = self.into_temp(RValue::Len(subject.clone()), Ty::Num, Repr::Int);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.push_loop(step_b, exit);
        self.start(body_b);
        let text =
            self.to_string_op(Operand::Copy(Place::Local(idx)), &Ty::Num, Repr::Int, span)?;
        self.emit(StmtKind::Assign(Place::Local(item), RValue::Use(text)));
        self.stmt(body)?;
        self.terminate(Term::Goto(step_b));
        self.pop_loop();

        self.start(step_b);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(idx)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));
        self.start(exit);
        Ok(())
    }

    /// The loop both `for...of` and `for...in` reduce to: walk a dense array
    /// by index, binding one element per turn.
    fn iterate_array(
        &mut self,
        subject: Operand,
        elem: Ty,
        binding: &'a BindingPattern<'a>,
        loop_body: &'a Statement<'a>,
        span: Span,
        awaited: bool,
    ) -> R<()> {
        let s_span = span;
        // A plain name is bound once and reassigned each turn; a pattern is
        // taken apart inside the body, where the element it destructures has
        // already been read.
        let bound = match binding {
            BindingPattern::BindingIdentifier(id) => {
                let Some(sym) = self.sym_of(id) else { return Ok(()) };
                let var_ty = self.a.var_ty.get(&sym).cloned().unwrap_or(elem.clone());
                let var_repr = self.var_repr(sym);
                let l = self.body.new_local(var_ty.clone(), var_repr, Some(id.name.to_string()));
                self.vars.insert(sym, l);
                Some((l, var_ty, var_repr))
            }
            _ => None,
        };

        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));

        let head = self.fresh();
        let body_b = self.fresh();
        let step_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let len = self.into_temp(RValue::Len(subject.clone()), Ty::Num, Repr::Int);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.push_loop(step_b, exit);
        self.start(body_b);
        let Some(base) = subject.local() else {
            return err(self.file, s_span, "iterating this expression is not supported yet in the MIR builder");
        };
        let load = RValue::Load(Place::Index {
            base,
            index: Box::new(Operand::Copy(Place::Local(idx))),
        });
        let (load, got, er) = if awaited {
            // `for await` waits on each element in turn. The suspension is
            // inside the loop, so a body that parks here comes back to the
            // same turn, with the index in the frame like any other local
            // live across an `await`.
            let inner = match elem.inner() {
                Ty::Promise(t) => (**t).clone(),
                other => other.clone(),
            };
            let p = self.into_temp(load, elem.clone(), Repr::F64);
            let ir = self.elem_r(&inner);
            let (rv, t, r) = self.await_value(p, inner, ir)?;
            (rv, t, r)
        } else {
            let got = if elem.is_num() { Ty::Num } else { elem.clone() };
            // A typed array holds bytes and the load widens them, so its
            // element arrives as an integer whatever the whole program settled
            // on for a `number` element elsewhere.
            let er = match self.body.locals[base as usize].ty.inner() {
                Ty::TypedArray(_) => Repr::Int,
                _ => self.elem_r(&got),
            };
            (load, got, er)
        };
        match &bound {
            Some((item, var_ty, var_repr)) => {
                let (conv, _, _) = self.convert(load, got, er, var_ty, *var_repr);
                self.emit(StmtKind::Assign(Place::Local(*item), conv));
            }
            None => {
                let v = self.into_temp(load, got.clone(), er);
                self.bind_pattern(binding, v, &got, er)?;
            }
        }
        self.stmt(loop_body)?;
        self.terminate(Term::Goto(step_b));
        self.pop_loop();

        self.start(step_b);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(idx)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));

        self.start(exit);
        Ok(())
    }

    /// `switch` falls through, so each clause's body flows into the next
    /// unless it breaks. The tests run first, in source order, and the bodies
    /// are chained afterwards.
    fn switch_stmt(&mut self, s: &'a SwitchStatement<'a>) -> R<()> {
        let (rv, dty, dr) = self.expr(&s.discriminant)?;
        let subject = self.materialise(rv, dty.clone(), dr);

        let exit = self.fresh();
        let bodies: Vec<BlockId> = s.cases.iter().map(|_| self.fresh()).collect();
        let mut default_target = exit;

        // Tests first: a chain of comparisons ending at the default.
        for (i, case) in s.cases.iter().enumerate() {
            let Some(test) = &case.test else {
                default_target = bodies[i];
                continue;
            };
            let (trv, tt, tr) = self.expr_as(test, &dty, dr)?;
            let tv = self.materialise(trv, tt, tr);
            let hit = self.into_temp(
                RValue::Binary(BinOp::Eq, subject.clone(), tv),
                Ty::Bool,
                Repr::Int,
            );
            let next = self.fresh();
            self.terminate(Term::If { cond: hit, then: bodies[i], else_: next });
            self.start(next);
        }
        self.terminate(Term::Goto(default_target));

        // Bodies second, each falling into the one after it.
        self.loops.push(LoopTargets { brk: exit, cont: None, finally_depth: self.cleanups.len() });
        for (i, case) in s.cases.iter().enumerate() {
            self.start(bodies[i]);
            for st in &case.consequent {
                self.stmt(st)?;
            }
            let fallthrough = bodies.get(i + 1).copied().unwrap_or(exit);
            self.terminate(Term::Goto(fallthrough));
        }
        self.loops.pop();

        self.start(exit);
        Ok(())
    }

    fn return_stmt(&mut self, s: &'a ReturnStatement<'a>) -> R<()> {
        // The value is computed before the cleanups run, because a finally can
        // see and change the state the expression read.
        let val = match &s.argument {
            None => None,
            Some(e) => {
                let (ty, repr) = self.body.ret.clone();
                let (rv, t, r) = self.expr_as(e, &ty, repr)?;
                Some(self.owned(rv, t, r))
            }
        };
        self.run_cleanups(0)?;
        self.terminate(Term::Return(val));
        self.stop();
        Ok(())
    }

    fn break_stmt(&mut self, s: &'a BreakStatement<'a>) -> R<()> {
        let target = match &s.label {
            Some(l) => self.labels.get(l.name.as_str()).cloned(),
            None => self.loops.last().cloned(),
        };
        let Some(t) = target else {
            return err(self.file, s.span, "break outside a loop or switch");
        };
        self.run_cleanups(t.finally_depth)?;
        self.terminate(Term::Goto(t.brk));
        self.stop();
        Ok(())
    }

    fn continue_stmt(&mut self, s: &'a ContinueStatement<'a>) -> R<()> {
        let target = match &s.label {
            Some(l) => self.labels.get(l.name.as_str()).cloned(),
            None => self.loops.last().cloned(),
        };
        let Some(t) = target.and_then(|t| t.cont.map(|c| (c, t.finally_depth))) else {
            return err(self.file, s.span, "continue outside a loop");
        };
        self.run_cleanups(t.1)?;
        self.terminate(Term::Goto(t.0));
        self.stop();
        Ok(())
    }

    /// Run everything owed above `depth`, innermost first.
    fn run_cleanups(&mut self, depth: usize) -> R<()> {
        for i in (depth..self.cleanups.len()).rev() {
            match self.cleanups[i] {
                Cleanup::Finally(block) => {
                    for st in &block.body {
                        self.stmt(st)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn push_loop(&mut self, cont: BlockId, brk: BlockId) {
        let t = LoopTargets { brk, cont: Some(cont), finally_depth: self.cleanups.len() };
        if let Some(name) = self.pending_label.take() {
            self.labels.insert(name, t.clone());
        }
        self.loops.push(t);
    }

    fn pop_loop(&mut self) {
        self.loops.pop();
    }

    // ------------------------------------------------------- expressions

    /// Lower an expression, returning its rvalue and the type it produced.
    fn expr(&mut self, e: &'a Expression<'a>) -> R<(RValue, Ty, Repr)> {
        self.span = e.span();
        match e {
            Expression::NumericLiteral(n) => {
                let ty = Ty::Num;
                let repr = self.node_repr(node_id_of(e));
                let c = match repr {
                    Repr::Int => Const::Int(n.value as i64),
                    Repr::F64 => Const::F64(n.value.to_bits()),
                };
                Ok((RValue::Use(Operand::Const(c)), ty, repr))
            }
            Expression::BooleanLiteral(b) => {
                Ok((RValue::Use(Operand::Const(Const::Bool(b.value))), Ty::Bool, Repr::Int))
            }
            Expression::StringLiteral(s) => {
                let i = self.intern(s.value.as_str());
                Ok((RValue::Use(Operand::Const(Const::Str(i))), Ty::Str, Repr::Int))
            }
            Expression::NullLiteral(_) => {
                Ok((RValue::Use(Operand::Const(Const::Null)), Ty::Null, Repr::Int))
            }
            Expression::ParenthesizedExpression(p) => self.expr(&p.expression),
            // `as`, `as const` and `satisfies` are all checks: what they lower
            // to is what they were applied to.
            Expression::TSAsExpression(t) => self.expr(&t.expression),
            Expression::TSSatisfiesExpression(t) => self.expr(&t.expression),
            // `x!` strips the nullish part, which for a payload that is not a
            // pointer means reading the value back out of its box. Forwarding
            // the inner expression unchanged left the box in hand and used it
            // as the number.
            Expression::TSNonNullExpression(t) => {
                let node = e.node_id();
                let want = self.node_ty(node);
                let wr = self.node_repr(node);
                let (rv, ty, repr) = self.expr(&t.expression)?;
                Ok(self.convert(rv, ty, repr, &want, wr))
            }
            Expression::Identifier(id)
                if matches!(id.name.as_str(), "NaN" | "Infinity")
                    && self
                        .sem()
                        .scoping()
                        .get_reference(id.reference_id())
                        .symbol_id()
                        .is_none() =>
            {
                let v = if id.name == "NaN" { f64::NAN } else { f64::INFINITY };
                Ok((
                    RValue::Use(Operand::Const(Const::F64(v.to_bits()))),
                    Ty::Num,
                    Repr::F64,
                ))
            }
            Expression::Identifier(id)
                if id.name == "undefined"
                    && self
                        .sem()
                        .scoping()
                        .get_reference(id.reference_id())
                        .symbol_id()
                        .is_none() =>
            {
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64))
            }
            Expression::Identifier(id) => self.ident(id),
            Expression::BinaryExpression(b) => self.binary(b),
            Expression::LogicalExpression(l) => self.logical(l),
            Expression::PrivateFieldExpression(p) => {
                let (orv, ot, or_) = self.expr(&p.object)?;
                let o = self.materialise(orv, ot.clone(), or_);
                let name = format!("#{}", p.field.name);
                self.member_on((o, ot, or_), &name, p.node_id(), p.span)
            }
            // A tagged template is a call whose first argument is a constant:
            // the cooked strings are known here, so nothing builds them at run
            // time.
            Expression::TaggedTemplateExpression(t) => self.tagged(t),
            // A comma expression evaluates each operand and is the last one.
            // The rest land in temporaries nothing reads, which is where the
            // release pass lets them go.
            Expression::SequenceExpression(sq) => {
                let Some((last, rest)) = sq.expressions.split_last() else {
                    return err(self.file, sq.span, "an empty comma expression has no value");
                };
                for e in rest {
                    let (rv, t, r) = self.expr(e)?;
                    let _ = self.materialise(rv, t, r);
                }
                self.expr(last)
            }
            Expression::UnaryExpression(u) => self.unary(u),
            Expression::AssignmentExpression(a) => self.assign(a),
            Expression::ConditionalExpression(c) => self.conditional(c),
            Expression::UpdateExpression(u) => self.update(u),
            Expression::CallExpression(c) => self.call(c),
            Expression::StaticMemberExpression(m) => self.static_member(m),
            Expression::ComputedMemberExpression(m) => self.computed_member(m),
            Expression::ArrayExpression(a) => self.array_lit(a),
            Expression::TemplateLiteral(t) => self.template(t),
            Expression::NewExpression(n) => self.new_expr(n),
            Expression::ObjectExpression(o) => self.object_lit(o),
            Expression::ChainExpression(c) => self.chain(c),
            Expression::YieldExpression(y) => {
                // A `yield` always suspends, so it is a terminator like an
                // `await` and `coro.rs` splits the body here. What comes back
                // in is `undefined`: `next()` takes no argument.
                let ty = self.node_ty(y.node_id());
                if y.delegate {
                    let Some(inner) = &y.argument else {
                        return err(self.file, y.span, "`yield*` needs something to delegate to");
                    };
                    self.yield_delegate(inner, y.span)?;
                    return Ok((RValue::Use(Operand::Const(Const::Undef)), ty, Repr::F64));
                }
                // A generator carries its value as raw bits and reads them
                // back as a double, so an integer widens before it is packed.
                // Without that, `yield i * 10` handed over its own bit
                // pattern and 10 came out as 5e-323.
                let value = match &y.argument {
                    Some(e) => {
                        let (rv, t, r) = self.expr(e)?;
                        let o = self.owned(rv, t.clone(), r);
                        self.coerce(o, t, r, Repr::F64)
                    }
                    None => Operand::Const(Const::Undef),
                };
                let next = self.fresh();
                self.terminate(Term::Yield { value, ret: next });
                self.start(next);
                Ok((RValue::Use(Operand::Const(Const::Undef)), ty, Repr::F64))
            }
            Expression::AwaitExpression(aw) => {
                // The body has a real stack, so awaiting is a call that parks
                // it and resumes where it left off. The promise carries its
                // value as raw bits.
                let node = aw.node_id();
                let ty = self.node_ty(node);
                let repr = self.node_repr(node);
                let (rv, pt, pr) = self.expr(&aw.argument)?;
                let p = self.materialise(rv, pt.clone(), pr);
                // `await` of something that is not a promise still suspends.
                // JavaScript wraps it in a resolved one, so a body that awaits
                // a plain value comes back on the next turn rather than
                // running straight through, and `console.log` between the two
                // lands where node puts it. Handing the value to `ts_await`
                // unwrapped produced IR that did not verify.
                let p = if matches!(pt.inner(), Ty::Promise(_)) {
                    p
                } else {
                    let held = Ty::Promise(Box::new(pt.clone()));
                    let rv =
                        self.resolved_promise(p, pt.clone(), pr, held.clone(), Repr::F64);
                    self.materialise(rv, held, Repr::F64)
                };
                // A terminator, because `coro.rs` splits the body here: the
                // half after the `await` becomes a resume target. Awaiting a
                // rejected promise throws, so it carries an unwind edge like
                // any other call that can.
                let dest = self.temp(Ty::Num, Repr::Int);
                let next = self.fresh();
                let unwind = self.unwind_target();
                self.terminate(Term::Await {
                    promise: p,
                    dest: Some(Place::Local(dest)),
                    ret: next,
                    unwind,
                });
                self.start(next);
                let bits = Operand::Copy(Place::Local(dest));
                // `await Promise.reject(e)` has no value type: it throws.
                // There is nothing to unpack and no slot to unpack it into.
                if matches!(ty, Ty::Void | Ty::Never) {
                    return Ok((RValue::Use(Operand::Const(Const::Undef)), ty, repr));
                }
                let v = self.into_temp(RValue::FromBits(bits, ty.clone()), ty.clone(), Repr::F64);
                Ok(self.convert(RValue::Use(v), ty.clone(), Repr::F64, &ty, repr))
            }
            Expression::ArrowFunctionExpression(f) => {
                self.lambda(f.node_id(), &f.params, LamBody::Arrow(f), f.span)
            }
            Expression::FunctionExpression(f) => match &f.body {
                Some(fb) => self.lambda(f.node_id(), &f.params, LamBody::Block(fb), f.span),
                None => err(self.file, f.span, "a function expression needs a body"),
            },
            Expression::ThisExpression(t) => match self.this_local {
                Some(l) => {
                    let ty = self.body.ty_of(l).clone();
                    let repr = self.body.repr_of(l);
                    Ok((RValue::Use(Operand::Copy(Place::Local(l))), ty, repr))
                }
                None => err(self.file, t.span, "`this` outside a method"),
            },
            other => err(self.file, 
                other.span(),
                format!("{} is not supported yet in the MIR builder", expr_kind(other)),
            ),
        }
    }

    /// Lower an expression and convert it to the wanted type and machine
    /// representation.
    fn expr_as(&mut self, e: &'a Expression<'a>, want: &Ty, wr: Repr) -> R<(RValue, Ty, Repr)> {
        let (rv, ty, repr) = self.expr(e)?;
        Ok(self.convert(rv, ty, repr, want, wr))
    }

    /// The one place a value changes type. Widening into an option boxes when
    /// the payload is not already a pointer, narrowing out of one reads the box
    /// back, and anything else is a representation change.
    fn convert(
        &mut self,
        rv: RValue,
        ty: Ty,
        repr: Repr,
        want: &Ty,
        wr: Repr,
    ) -> (RValue, Ty, Repr) {
        if matches!(want, Ty::Void | Ty::Never) || (ty == *want && repr == wr) {
            return (rv, ty, repr);
        }
        // A literal null or undefined flowing into a slot that cannot hold one
        // only happens on a branch the condition already excluded, but the
        // value still has to be well typed.
        match ty {
            Ty::Null if !want.is_opt() && !want.is_ptr() => {
                return (RValue::Use(zero_of(want, wr)), want.clone(), wr)
            }
            Ty::Undef if !want.is_opt() && !want.is_ptr() => {
                return (RValue::Use(zero_of(want, wr)), want.clone(), wr)
            }
            Ty::Null | Ty::Undef => return (rv, want.clone(), wr),
            _ => {}
        }
        match (want, &ty) {
            // Fields are laid out base first, so a `Derived*` is a valid
            // `Base*` and, once a test has proved which it is, back again.
            (Ty::Class(_), Ty::Class(_)) => (rv, want.clone(), wr),
            // A union and one of its members are the same pointer. Narrowing
            // has decided which layout it is and widening back forgets it
            // again; neither moves anything. Falling through instead kept the
            // original type, so a narrowed read went on looking like a union.
            (Ty::Shape(_), Ty::Union(_)) | (Ty::Union(_), Ty::Shape(_)) => {
                (rv, want.clone(), wr)
            }
            (Ty::Opt(inner, _), got) if !got.is_opt() => {
                if inner.is_ptr() {
                    (rv, want.clone(), wr)
                } else {
                    let o = self.materialise(rv, ty.clone(), repr);
                    let o = self.coerce(o, ty, repr, Repr::F64);
                    (RValue::Box(o), want.clone(), wr)
                }
            }
            (w, Ty::Opt(inner, _)) if !w.is_opt() => {
                if inner.is_ptr() {
                    (rv, w.clone(), wr)
                } else {
                    let o = self.materialise(rv, ty.clone(), repr);
                    let unboxed = self.into_temp(RValue::Unbox(o), Ty::Num, Repr::F64);
                    let out = self.coerce(unboxed, Ty::Num, Repr::F64, wr);
                    (RValue::Use(out), w.clone(), wr)
                }
            }
            _ => {
                if ty.is_num() && want.is_num() && repr != wr {
                    let o = self.materialise(rv, ty, repr);
                    let op = if wr == Repr::F64 { CastOp::IntToF64 } else { CastOp::F64ToInt };
                    (RValue::Cast { op, val: o }, want.clone(), wr)
                } else {
                    (rv, ty, repr)
                }
            }
        }
    }

    /// How an element of `T[]` is held. Only `number` has a choice, and it is
    /// a whole-program one: see `Analysis::num_elem`.
    fn elem_r(&self, elem: &Ty) -> Repr {
        self.a.elem_repr(elem)
    }

    /// `convert` for a value on its way into an array's payload.
    ///
    /// The element representation is what `infer.rs` demotes on the first
    /// store it cannot prove integral, so a double arriving at an `i64`
    /// element means that fixpoint missed this site. Truncating it here would
    /// answer `a[0] = 0.5; a[0]` with `0`, so it names the expression instead.
    fn elem_convert(
        &mut self,
        rv: RValue,
        ty: Ty,
        repr: Repr,
        elem: &Ty,
        elem_repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        if elem_repr == Repr::Int && ty.is_num() && repr == Repr::F64 {
            return err(
                self.file,
                span,
                "this value is a double, but the array holds its numbers as \
                 integers: the element representation fixpoint missed this write",
            );
        }
        Ok(self.convert(rv, ty, repr, elem, elem_repr))
    }

    /// An array the runtime built rather than the compiler.
    ///
    /// `ts_map_values` and friends copy raw eight-byte slots, and a number in
    /// one of those slots is a double: the runtime knows nothing of the
    /// representation the fixpoint chose. Reading such a payload back as
    /// `i64` would print the bit pattern, so `infer.rs` has to have demoted
    /// the element representation before any of them is reached.
    /// `Promise.allSettled`, as a loop this emits rather than a helper it calls.
    ///
    /// The runtime cannot build the result: an outcome is
    /// `{ status: "fulfilled"; value: T }` or `{ status: "rejected"; reason:
    /// Error }`, and those are layouts only the compiler knows. So the waiting
    /// is three runtime calls that never throw, and everything else is here.
    ///
    /// Unlike `all`, this settles every input. A rejection becomes an object
    /// rather than an exception, which is the whole difference between them.
    /// `resolve` for a promise: a closure whose environment is the promise and
    /// whose code is the runtime function that settles it. Which thunk depends
    /// only on how the value is passed.
    fn resolve_closure(&mut self, promise: &Operand, inner: &Ty) -> Operand {
        let thunk: &'static str = if *inner == Ty::Void {
            "ts_resolve_void"
        } else if inner.is_ptr() {
            "ts_resolve_ptr"
        } else {
            "ts_resolve_f64"
        };
        self.used_rt.insert(thunk);
        let fnty = Ty::Fn(Box::new(crate::ty::FnTy {
            params: vec![inner.clone()],
            ret: Ty::Void,
        }));
        let rv = self.rt_call(
            "ts_promise_closure",
            vec![Operand::Const(Const::Global(thunk)), promise.clone()],
            fnty.clone(),
            Repr::F64,
        );
        self.materialise(rv, fnty, Repr::F64)
    }

    /// `reject` for a promise: a closure whose environment is the promise and
    /// whose code is the runtime function that settles it as rejected. The
    /// same shape `resolve` has, over a different thunk.
    fn reject_closure(&mut self, promise: &Operand) -> Operand {
        self.used_rt.insert("ts_reject_error");
        let fnty = Ty::Fn(Box::new(crate::ty::FnTy {
            params: vec![Ty::Class("Error".into())],
            ret: Ty::Void,
        }));
        let rv = self.rt_call(
            "ts_promise_closure",
            vec![Operand::Const(Const::Global("ts_reject_error")), promise.clone()],
            fnty.clone(),
            Repr::F64,
        );
        self.materialise(rv, fnty, Repr::F64)
    }

    /// `Promise.any`, as a loop this emits rather than a helper it calls.
    ///
    /// The runtime says which input fulfilled first, or that none did. What it
    /// cannot do is build the `AggregateError` for the second case: that is a
    /// class with a layout, and the runtime has no way to lay one out.
    /// `p.then(f)`, as a task that awaits `p` and calls `f`.
    ///
    /// This is deliberately not a second suspension mechanism. The reaction is
    /// a coroutine whose only `await` is of `p`, so parking, resuming and
    /// turning a throw into a rejected promise are all the machinery `await`
    /// already has. What `then` adds is that the task is queued rather than
    /// entered, because a reaction never runs in the turn that registered it.
    ///
    /// A rejected `p` needs no handling here either: awaiting one throws, and
    /// the catch-all every coroutine body carries turns that into a rejection
    /// of the chained promise, which is what `then` with one callback does.
    fn promise_then(
        &mut self,
        recv: Operand,
        value: &Ty,
        cb: &'a Expression<'a>,
        ty: &Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        self.promise_reaction(recv, value, cb, ty, repr, span, Reaction::Then)
    }

    fn promise_reaction(
        &mut self,
        recv: Operand,
        value: &Ty,
        cb: &'a Expression<'a>,
        ty: &Ty,
        repr: Repr,
        span: Span,
        kind: Reaction,
    ) -> R<(RValue, Ty, Repr)> {
        let Ty::Promise(result) = ty.inner().clone() else {
            return err(self.file, span, "`then` answers with a promise");
        };
        let result = *result;
        let cb_ty = Ty::Fn(Box::new(match kind {
            Reaction::Then => crate::ty::FnTy {
                params: vec![value.clone()],
                ret: result.clone(),
            },
            Reaction::Catch => crate::ty::FnTy {
                params: vec![Ty::Class("Error".into())],
                ret: result.clone(),
            },
            Reaction::Finally => crate::ty::FnTy { params: vec![], ret: Ty::Void },
        }));
        let (crv, ct, cr) = self.expr(cb)?;
        let callback = self.materialise(crv, ct, cr);

        // The frame carries what the reaction needs: the promise to await and
        // the callback to call. Both are counted, so the frame owns them and
        // its release is what lets them go.
        let frame_idx = self.frames.len() as u32;
        let src_ty = Ty::Promise(Box::new(value.clone()));
        self.frames.push(vec![
            FrameSlot { ll: "ptr", ty: src_ty.clone(), cell: false },
            FrameSlot { ll: "ptr", ty: cb_ty.clone(), cell: false },
        ]);
        let name = format!("ts.{}.{frame_idx}", kind.tag());

        let saved = self.swap_out();
        let built = self.reaction_body(&name, frame_idx, &src_ty, &cb_ty, &result, kind);
        self.swap_in(saved);
        self.extra.push(built?);

        // Fill the frame in and queue the reaction.
        let fr = self.into_temp(
            RValue::Call {
                func: Callee::Runtime("ts_alloc"),
                args: vec![Operand::Const(Const::FrameSize(frame_idx))],
            },
            Ty::Undef,
            Repr::F64,
        );
        self.used_rt.insert("ts_alloc");
        let Some(fr_l) = fr.local() else {
            return err(self.file, span, "the reaction frame needs a local");
        };
        self.emit(StmtKind::Assign(
            Place::Field { base: fr_l, index: 0, owner: FieldOwner::Frame(frame_idx) },
            RValue::Use(recv),
        ));
        self.emit(StmtKind::Assign(
            Place::Field { base: fr_l, index: 1, owner: FieldOwner::Frame(frame_idx) },
            RValue::Use(callback),
        ));
        self.used_rt.insert("ts_spawn_reaction");
        let src = self.into_temp(
            RValue::Load(Place::Field {
                base: fr_l,
                index: 0,
                owner: FieldOwner::Frame(frame_idx),
            }),
            src_ty.clone(),
            Repr::F64,
        );
        let call = self.rt_call(
            "ts_spawn_reaction",
            vec![
                Operand::Const(Const::FnRef(format!("{name}.body"))),
                fr.clone(),
                Operand::Const(Const::FnRef(format!("ts.drop.Frame.{frame_idx}"))),
                Operand::Const(Const::ElemOps(result)),
                src,
            ],
            ty.clone(),
            Repr::F64,
        );
        Ok((call, ty.clone(), repr))
    }

    /// The reaction's body: `await` the source, call the callback, return.
    /// Hand-built rather than compiled from a source function, because there is
    /// no source for it; everything after this is the ordinary coroutine
    /// pipeline, so `coro::split` turns the `await` into a state machine and
    /// `rc` places the releases.
    fn reaction_body(
        &mut self,
        name: &str,
        frame: u32,
        src_ty: &Ty,
        cb_ty: &Ty,
        result: &Ty,
        kind: Reaction,
    ) -> R<Body> {
        let param_lls = vec!["ptr", "ptr"];
        self.body = Body::new(format!("{name}.body"), (result.clone(), Repr::F64));
        self.body.is_async = true;
        self.body.coroutine = Some(Coroutine { frame, param_lls, state_slot: None });
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();
        self.cleanups.clear();

        let fr = self.body.new_local(Ty::Undef, Repr::F64, Some("frame".into()));
        self.body.params.push(fr);
        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);

        let src = self.body.new_local(src_ty.clone(), Repr::F64, Some("src".into()));
        self.emit(StmtKind::Assign(
            Place::Local(src),
            RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(frame) }),
        ));
        let cb = self.body.new_local(cb_ty.clone(), Repr::F64, Some("cb".into()));
        self.emit(StmtKind::Assign(
            Place::Local(cb),
            RValue::Load(Place::Field { base: fr, index: 1, owner: FieldOwner::Frame(frame) }),
        ));

        // Where a rejection goes. `then` has no handler, so it goes to the
        // catch-all every coroutine carries, which rejects this task's promise
        // and is exactly what `then` should do. The other two handle it, so
        // they get a pad of their own that stops the exception.
        let handler = match kind {
            Reaction::Then => None,
            Reaction::Catch | Reaction::Finally => {
                let b = self.body.new_block();
                self.body.blocks[b as usize].catches = true;
                Some(b)
            }
        };
        let bits = self.body.new_temp(Ty::Num, Repr::Int);
        let after = self.fresh();
        let unwind = match handler {
            Some(b) => Some(b),
            None => self.unwind_target(),
        };
        self.terminate(Term::Await {
            promise: Operand::Copy(Place::Local(src)),
            dest: Some(Place::Local(bits)),
            ret: after,
            unwind,
        });

        // The source settled. `then` and `catch` answer with the value they
        // were given; `finally` runs its callback first and answers with the
        // value either way.
        self.start(after);
        let value = match src_ty.inner() {
            Ty::Promise(v) => (**v).clone(),
            other => other.clone(),
        };
        let raw = self.into_temp(
            RValue::FromBits(Operand::Copy(Place::Local(bits)), value.clone()),
            value.clone(),
            Repr::F64,
        );
        match kind {
            Reaction::Then => {
                let out = self.indirect_call(
                    Callee::Closure(Operand::Copy(Place::Local(cb))),
                    vec![raw],
                    result.clone(),
                    Repr::F64,
                );
                let answer = self.materialise(out, result.clone(), Repr::F64);
                self.terminate(Term::Return(Some(answer)));
            }
            Reaction::Catch => {
                self.terminate(Term::Return(Some(raw)));
            }
            Reaction::Finally => {
                let call = self.indirect_call(
                    Callee::Closure(Operand::Copy(Place::Local(cb))),
                    Vec::new(),
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(call));
                self.terminate(Term::Return(Some(raw)));
            }
        }

        // The rejected path, for the two that handle one. `catch` answers with
        // what its handler returns; `finally` runs its callback and rethrows,
        // so the chained promise rejects with the reason the source had.
        if let Some(pad) = handler {
            self.start(pad);
            let err_ty = Ty::Class("Error".into());
            let exc = self.rt_call("ts_current_exc", vec![], err_ty.clone(), Repr::F64);
            let e = self.into_temp(exc, err_ty.clone(), Repr::F64);
            match kind {
                Reaction::Catch => {
                    let out = self.indirect_call(
                        Callee::Closure(Operand::Copy(Place::Local(cb))),
                        vec![e],
                        result.clone(),
                        Repr::F64,
                    );
                    let answer = self.materialise(out, result.clone(), Repr::F64);
                    self.terminate(Term::Return(Some(answer)));
                }
                _ => {
                    let call = self.indirect_call(
                        Callee::Closure(Operand::Copy(Place::Local(cb))),
                        Vec::new(),
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(call));
                    let unwind = self.unwind_target();
                    self.terminate(Term::Throw { value: e, unwind });
                }
            }
        }
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    fn promise_any(
        &mut self,
        arg: &'a Expression<'a>,
        ty: &Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Ty::Promise(value) = ty.inner().clone() else {
            return err(self.file, span, "`Promise.any` answers with a promise");
        };
        let value = *value;
        let (arv, at, ar) = self.expr(arg)?;
        let ps = self.materialise(arv, at, ar);
        let Some(ps_l) = ps.local() else {
            return err(self.file, span, "`Promise.any` needs its array in a local");
        };

        let won = self.into_temp(
            self.rt_call_args("ts_promise_any_wait", vec![ps.clone()]),
            Ty::Num,
            Repr::Int,
        );
        self.used_rt.insert("ts_promise_any_wait");
        let fulfilled = self.into_temp(
            RValue::Binary(BinOp::Ge, won.clone(), Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );

        // One local for the answer, so the two paths join without a phi.
        let out = self.body.new_local(ty.clone(), Repr::F64, Some("any".into()));
        let ok_b = self.fresh();
        let none_b = self.fresh();
        let done_b = self.fresh();
        self.terminate(Term::If { cond: fulfilled, then: ok_b, else_: none_b });

        // Something fulfilled: hand its value over, with the reference the
        // runtime already took.
        self.start(ok_b);
        let winner = self.into_temp(
            RValue::Load(Place::Index { base: ps_l, index: Box::new(won.clone()) }),
            Ty::Promise(Box::new(value.clone())),
            Repr::F64,
        );
        let bits = self.into_temp(
            self.rt_call_args("ts_promise_take_value", vec![winner.clone()]),
            Ty::Num,
            Repr::Int,
        );
        self.used_rt.insert("ts_promise_take_value");
        // The bits come back with a reference already taken, so they are
        // handed straight over rather than read out and packed again. Reading
        // them out would need converting back, and that conversion is where a
        // value stops carrying its liveness.
        let rv = self.rt_call(
            "ts_promise_resolved_owned",
            vec![bits.clone(), Operand::Const(Const::ElemOps(value.clone()))],
            ty.clone(),
            Repr::F64,
        );
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(done_b));

        // Every one rejected: collect the reasons and reject with an
        // `AggregateError` over them, which is what node does.
        self.start(none_b);
        let errs_ty = Ty::Array(Box::new(Ty::Class("Error".into())));
        let n = self.into_temp(RValue::Len(ps.clone()), Ty::Num, Repr::Int);
        let errs_rv = self.rt_call(
            "ts_array_new",
            vec![
                Operand::Const(Const::Int(8)),
                n.clone(),
                Operand::Const(Const::ElemOps(Ty::Class("Error".into()))),
            ],
            errs_ty.clone(),
            Repr::F64,
        );
        let errs = self.materialise(errs_rv, errs_ty.clone(), Repr::F64);
        let Some(errs_l) = errs.local() else {
            return err(self.file, span, "the reasons array needs a local");
        };
        let i = self.body.new_local(Ty::Num, Repr::Int, Some("i".into()));
        self.emit(StmtKind::Assign(
            Place::Local(i),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        let head = self.fresh();
        let body_b = self.fresh();
        let built = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), n.clone()),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: built });

        self.start(body_b);
        let p = self.into_temp(
            RValue::Load(Place::Index {
                base: ps_l,
                index: Box::new(Operand::Copy(Place::Local(i))),
            }),
            Ty::Promise(Box::new(value.clone())),
            Repr::F64,
        );
        let reason = self.into_temp(
            self.rt_call_args("ts_promise_take_error", vec![p.clone()]),
            Ty::Class("Error".into()),
            Repr::F64,
        );
        self.used_rt.insert("ts_promise_take_error");
        self.emit(StmtKind::Assign(
            Place::Index {
                base: errs_l,
                index: Box::new(Operand::Copy(Place::Local(i))),
            },
            RValue::Use(reason),
        ));
        self.emit(StmtKind::Assign(
            Place::Local(i),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(i)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));

        // The `AggregateError` itself: allocated zeroed and filled in, rather
        // than through a constructor. A hand-written constructor for a
        // synthesised class is what made `class MyError extends Error` a
        // segfault, and there is no reason to have a second one.
        self.start(built);
        let agg_ty = Ty::Class("AggregateError".into());
        let agg = self.into_temp(
            RValue::New {
                class: "AggregateError".into(),
                args: Vec::new(),
                on_stack: false,
                ctor: false,
            },
            agg_ty.clone(),
            Repr::F64,
        );
        let Some(agg_l) = agg.local() else {
            return err(self.file, span, "the aggregate error needs a local");
        };
        let msg = self.intern("All promises were rejected");
        let info = self.a.classes["AggregateError"].clone();
        let (mi, _) = info.field("message").expect("an inherited message field");
        let (ei, _) = info.field("errors").expect("an errors field");
        self.emit(StmtKind::Assign(
            Place::Field {
                base: agg_l,
                index: mi as u32,
                owner: FieldOwner::Class("AggregateError".into()),
            },
            RValue::Use(Operand::Const(Const::Str(msg))),
        ));
        self.emit(StmtKind::Assign(
            Place::Field {
                base: agg_l,
                index: ei as u32,
                owner: FieldOwner::Class("AggregateError".into()),
            },
            RValue::Use(errs),
        ));
        let rv = self.rt_call(
            "ts_promise_rejected",
            vec![agg.clone(), Operand::Const(Const::ElemOps(agg_ty))],
            ty.clone(),
            Repr::F64,
        );
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(done_b));

        self.start(done_b);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty.clone(), repr))
    }

    fn all_settled(
        &mut self,
        arg: &'a Expression<'a>,
        ty: &Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Ty::Promise(inner) = ty.inner() else {
            return err(self.file, span, "`Promise.allSettled` answers with a promise");
        };
        let Ty::Array(elem) = inner.inner().clone() else {
            return err(self.file, span, "`Promise.allSettled` answers with an array");
        };
        let elem = *elem;
        let Ty::Union(u) = elem.inner().clone() else {
            return err(self.file, span, "`Promise.allSettled` answers with a union");
        };
        let info = self.a.unions[u as usize].clone();
        let (ok_shape, bad_shape) = (
            info.member_of("fulfilled").expect("a fulfilled member"),
            info.member_of("rejected").expect("a rejected member"),
        );
        let field = |me: &Self, shape: u32, name: &str| -> (u32, Ty, Repr) {
            let sh = &me.a.shapes[shape as usize];
            let (i, f) = sh.field(name).expect("a member field");
            (i as u32, f.ty.clone(), f.repr)
        };
        let (ok_status_i, _, _) = field(self, ok_shape, "status");
        let (ok_value_i, ok_value_ty, ok_value_r) = field(self, ok_shape, "value");
        let (bad_status_i, _, _) = field(self, bad_shape, "status");
        let (bad_reason_i, bad_reason_ty, bad_reason_r) = field(self, bad_shape, "reason");
        let ok_lit = self.intern("fulfilled");
        let bad_lit = self.intern("rejected");

        let (arv, at, ar) = self.expr(arg)?;
        let ps = self.materialise(arv, at, ar);
        let Some(ps_l) = ps.local() else {
            return err(self.file, span, "`Promise.allSettled` needs its array in a local");
        };

        // The output is as long as the input and its payload starts zeroed, so
        // the store into each slot releases nothing.
        let n = self.into_temp(RValue::Len(ps.clone()), Ty::Num, Repr::Int);
        let arr_ty = Ty::Array(Box::new(elem.clone()));
        // `ts_array_new` takes the element size first, not a capacity. Every
        // element here is a pointer to a member layout, so eight bytes.
        let out_rv = self.rt_call(
            "ts_array_new",
            vec![
                Operand::Const(Const::Int(8)),
                n.clone(),
                Operand::Const(Const::ElemOps(elem.clone())),
            ],
            arr_ty.clone(),
            Repr::F64,
        );
        let out = self.materialise(out_rv, arr_ty.clone(), Repr::F64);
        let Some(out_l) = out.local() else {
            return err(self.file, span, "the result array needs a local");
        };

        let i = self.body.new_local(Ty::Num, Repr::Int, Some("i".into()));
        self.emit(StmtKind::Assign(
            Place::Local(i),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        // One local for the object either arm builds, so the two paths join
        // without needing a phi the MIR does not have.
        let obj = self.body.new_local(elem.clone(), Repr::F64, Some("settled".into()));

        let head = self.fresh();
        let body_b = self.fresh();
        let ok_b = self.fresh();
        let bad_b = self.fresh();
        let store_b = self.fresh();
        let end = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let more_o = self.into_temp(
            RValue::Binary(
                BinOp::Lt,
                Operand::Copy(Place::Local(i)),
                n.clone(),
            ),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more_o, then: body_b, else_: end });

        self.start(body_b);
        let p = self.into_temp(
            RValue::Load(Place::Index {
                base: ps_l,
                index: Box::new(Operand::Copy(Place::Local(i))),
            }),
            Ty::Promise(Box::new(ok_value_ty.clone())),
            Repr::F64,
        );
        let state = self.into_temp(
            self.rt_call_args("ts_promise_await_settled", vec![p.clone()]),
            Ty::Num,
            Repr::Int,
        );
        self.used_rt.insert("ts_promise_await_settled");
        let settled_o = self.into_temp(
            RValue::Binary(
                BinOp::Eq,
                state.clone(),
                Operand::Const(Const::Int(1)),
            ),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: settled_o, then: ok_b, else_: bad_b });

        // Fulfilled: the value arrives as raw bits with a reference already
        // taken, exactly as an `await` of the same promise would hand it over.
        self.start(ok_b);
        let bits = self.into_temp(
            self.rt_call_args("ts_promise_take_value", vec![p.clone()]),
            Ty::Num,
            Repr::Int,
        );
        self.used_rt.insert("ts_promise_take_value");
        let raw = self.into_temp(
            RValue::FromBits(bits.clone(), ok_value_ty.clone()),
            ok_value_ty.clone(),
            Repr::F64,
        );
        let (vrv, _, _) = self.convert(
            RValue::Use(raw.clone()),
            ok_value_ty.clone(),
            Repr::F64,
            &ok_value_ty,
            ok_value_r,
        );
        let v = self.materialise(vrv, ok_value_ty.clone(), ok_value_r);
        let mut ok_fields: Vec<(u32, Operand)> =
            vec![(ok_status_i, Operand::Const(Const::Str(ok_lit))), (ok_value_i, v)];
        ok_fields.sort_by_key(|(i, _)| *i);
        let built = RValue::Object {
            shape: ok_shape,
            fields: ok_fields.into_iter().map(|(_, o)| o).collect(),
        };
        let made = self.into_temp(built, Ty::Shape(ok_shape), Repr::F64);
        self.emit(StmtKind::Assign(
            Place::Local(obj),
            RValue::Use(made.clone()),
        ));
        self.terminate(Term::Goto(store_b));

        // Rejected: the error likewise, and it is an object rather than a
        // throw, which is what separates this from `Promise.all`.
        self.start(bad_b);
        let e = self.into_temp(
            self.rt_call_args("ts_promise_take_error", vec![p.clone()]),
            bad_reason_ty.clone(),
            bad_reason_r,
        );
        self.used_rt.insert("ts_promise_take_error");
        let mut bad_fields: Vec<(u32, Operand)> = vec![
            (bad_status_i, Operand::Const(Const::Str(bad_lit))),
            (bad_reason_i, e.clone()),
        ];
        bad_fields.sort_by_key(|(i, _)| *i);
        let built = RValue::Object {
            shape: bad_shape,
            fields: bad_fields.into_iter().map(|(_, o)| o).collect(),
        };
        let made = self.into_temp(built, Ty::Shape(bad_shape), Repr::F64);
        self.emit(StmtKind::Assign(
            Place::Local(obj),
            RValue::Use(made.clone()),
        ));
        self.terminate(Term::Goto(store_b));

        self.start(store_b);
        self.emit(StmtKind::Assign(
            Place::Index {
                base: out_l,
                index: Box::new(Operand::Copy(Place::Local(i))),
            },
            RValue::Use(Operand::Copy(Place::Local(obj))),
        ));
        self.emit(StmtKind::Assign(
            Place::Local(i),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(i)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));

        self.start(end);
        // The array goes over as a pointer rather than as bits. Converting it
        // first would make the conversion its last read, so the release pass
        // would put the release there, before the promise had taken its own
        // reference. Passing it to the call means it dies at the call, which
        // is a place the pass already knows to release after.
        let rv = self.rt_call(
            "ts_promise_resolved_obj",
            vec![out.clone(), Operand::Const(Const::ElemOps(arr_ty))],
            ty.clone(),
            repr,
        );
        Ok((rv, ty.clone(), repr))
    }

    fn runtime_array(&self, elem: &Ty, what: &str, span: Span) -> R<()> {
        if elem.is_num() && self.a.elem_repr(elem) == Repr::Int {
            return err(
                self.file,
                span,
                format!(
                    "`{what}` hands back an array of doubles, but the program \
                     holds array numbers as integers: the element representation \
                     fixpoint missed this snapshot"
                ),
            );
        }
        Ok(())
    }

    /// `expr_as` for a value on its way into an array's payload.
    fn elem_as(
        &mut self,
        e: &'a Expression<'a>,
        elem: &Ty,
        elem_repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let (rv, ty, repr) = self.expr(e)?;
        self.elem_convert(rv, ty, repr, elem, elem_repr, e.span())
    }

    /// Force an rvalue into an operand, introducing a temporary when it is not
    /// already one.
    /// A promise already resolved with `value`.
    ///
    /// A pointer goes over as a pointer rather than as bits, and that is the
    /// whole of it. `RValue::ToBits` makes the conversion the value's last
    /// read, so the release pass puts the release *there*, before the promise
    /// it was on its way to has taken its own reference: `await
    /// Promise.resolve("a" + b)` freed the string and then resolved with it,
    /// and only a heap one showed it, because a literal's count is zero and a
    /// release of one does nothing. Passing the pointer means the value dies at
    /// the call, which is a place the pass knows to release after.
    ///
    /// A number or a boolean is not counted and has no such problem, and has to
    /// go over as bits because that is the only way a double fits.
    fn resolved_promise(
        &mut self,
        o: Operand,
        vt: Ty,
        vr: Repr,
        ty: Ty,
        repr: Repr,
    ) -> RValue {
        let ops = Operand::Const(Const::ElemOps(vt.clone()));
        if vt.ll() == "ptr" {
            self.used_rt.insert("ts_promise_resolved_obj");
            return self.rt_call("ts_promise_resolved_obj", vec![o, ops], ty, repr);
        }
        let o = self.coerce(o, vt, vr, Repr::F64);
        let bits = self.into_temp(RValue::ToBits(o), Ty::Num, Repr::Int);
        self.used_rt.insert("ts_promise_resolved");
        self.rt_call("ts_promise_resolved", vec![bits, ops], ty, repr)
    }

    /// Awaiting a promise, wherever the `await` came from.
    ///
    /// A terminator, because `coro.rs` splits the body here: the half after it
    /// becomes a resume target. Awaiting a rejected promise throws, so it
    /// carries an unwind edge like any other call that can. The promise
    /// carries its value as raw bits.
    fn await_value(&mut self, p: Operand, ty: Ty, repr: Repr) -> R<(RValue, Ty, Repr)> {
        let dest = self.temp(Ty::Num, Repr::Int);
        let next = self.fresh();
        let unwind = self.unwind_target();
        self.terminate(Term::Await {
            promise: p,
            dest: Some(Place::Local(dest)),
            ret: next,
            unwind,
        });
        self.start(next);
        let bits = Operand::Copy(Place::Local(dest));
        self.used_rt.insert("ts_await");
        // `await Promise.reject(e)` has no value type: it throws. There is
        // nothing to unpack and no slot to unpack it into.
        if matches!(ty, Ty::Void | Ty::Never) {
            return Ok((RValue::Use(Operand::Const(Const::Undef)), ty, repr));
        }
        let v = self.into_temp(RValue::FromBits(bits, ty.clone()), ty.clone(), Repr::F64);
        Ok(self.convert(RValue::Use(v), ty.clone(), Repr::F64, &ty, repr))
    }

    fn materialise(&mut self, rv: RValue, ty: Ty, repr: Repr) -> Operand {
        match rv {
            RValue::Use(o) => o,
            other => self.into_temp(other, ty, repr),
        }
    }

    /// A place read taken now rather than where it is used.
    ///
    /// JavaScript evaluates a list left to right, so `f(i++, i)` passes 5 and
    /// 6. A bare local reads through its place, and the place is read where the
    /// call is rather than where the source wrote it, so both arguments saw the
    /// same value: `f(i++, i, ++i)` answered "5,7,7" against node's "5,6,7".
    ///
    /// Only a list with something impure still to come pays for the temporary.
    /// Everywhere else nothing can move the read, which is every argument list
    /// in the benchmarks.
    fn snapshot(&mut self, o: Operand, ty: &Ty, repr: Repr, rest_impure: bool) -> Operand {
        if !rest_impure || o.place().is_none() {
            return o;
        }
        self.into_temp(RValue::Use(o), ty.clone(), repr)
    }

    /// Whether anything left in a list can write to a place an earlier element
    /// read.
    fn rest_impure(&self, rest: impl Iterator<Item = Option<&'a Expression<'a>>>) -> bool {
        for e in rest {
            match e {
                Some(e) if self.pure_expr(e) => {}
                _ => return true,
            }
        }
        false
    }

    /// An operand for a position that takes ownership of what it is given: a
    /// `return`, or a `throw`.
    ///
    /// A read through a cell borrows, because the cell goes on holding what it
    /// holds. Handing that straight to a caller gives away a reference nobody
    /// gave up, and the caller releases it: the next read of the captured
    /// variable is then a read of freed memory. Every other kind of place read
    /// already arrives through a temporary, where the ordinary rules take a
    /// reference for it; this makes the cell read do the same.
    fn owned(&mut self, rv: RValue, ty: Ty, repr: Repr) -> Operand {
        if let RValue::Use(o) = &rv {
            if matches!(o.place(), Some(Place::Cell(_))) {
                return self.into_temp(RValue::Load(o.place().expect("just matched").clone()), ty, repr);
            }
        }
        self.materialise(rv, ty, repr)
    }

    fn ident(&mut self, id: &'a IdentifierReference<'a>) -> R<(RValue, Ty, Repr)> {
        let Some(sym) = self.sym_of_ref(id) else {
            return err(self.file, 
                id.span,
                format!("`{}` is not supported yet in the MIR builder", id.name),
            );
        };
        if let Some((name, ty, repr)) = self.globals.get(&sym).cloned() {
            return Ok((RValue::Load(Place::Global(name)), ty, repr));
        }
        let Some(&l) = self.vars.get(&sym) else {
            // A named function used as a value. A closure's ABI takes an
            // environment pointer and passes every number as a double, which a
            // function with integer parameters does not, so it is reached
            // through a thunk rather than directly.
            if let Some(sig) = self.fn_sig(id.name.as_str()).cloned() {
                let name = self.fn_key(id.name.as_str()).cloned().unwrap_or_default();
                return Ok(self.fn_as_value(&name, &sig));
            }
            return err(self.file, 
                id.span,
                format!("`{}` is not supported yet in the MIR builder", id.name),
            );
        };
        let ty = self.body.ty_of(l).clone();
        let repr = self.body.repr_of(l);
        let place =
            if self.body.locals[l as usize].boxed { Place::Cell(l) } else { Place::Local(l) };
        let rv = RValue::Use(Operand::Copy(place));

        // A control flow narrowing gives this use a tighter type than the
        // declaration has. Reading `number | undefined` as `number` after the
        // undefined case is excluded has to read the box, so the narrowed type
        // is what the read produces.
        let node = id.node_id();
        match self.a.ty.get(&node).cloned() {
            Some(narrowed) if narrowed != ty => {
                let wr = self.a.repr.get(&node).copied().unwrap_or(repr);
                Ok(self.convert(rv, ty, repr, &narrowed, wr))
            }
            _ => Ok((rv, ty, repr)),
        }
    }

    fn binary(&mut self, b: &'a BinaryExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = node_id_of_binary(b);
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);

        // `+` on strings concatenates and allocates; it is not the same
        // operation as numeric addition and the release pass has to see that.
        // Either side may be a number or a boolean, which has to become a
        // string before the concatenation, by what it is rather than by what
        // the result type says. A chain of them is one concatenation rather
        // than one per operator, which is what `concat_parts` gathers.
        if b.operator == BinaryOperator::Addition && ty == Ty::Str {
            let mut leaves = Vec::new();
            self.concat_leaves(&b.left, &mut leaves);
            self.concat_leaves(&b.right, &mut leaves);
            let parts = self.concat_operands(&leaves)?;
            return Ok(self.join_parts(parts));
        }

        // `x instanceof C`. The hierarchy answers most of these outright: a
        // value already typed as a `C` is one, and a value of an unrelated
        // class can never become one.
        if b.operator == BinaryOperator::Instanceof {
            let Some(target) = self.class_value(&b.right) else {
                return err(self.file, b.span, "`instanceof` needs a class name on the right");
            };
            let (lrv, lt, lr) = self.expr(&b.left)?;
            let v = self.materialise(lrv, lt.clone(), lr);
            let Ty::Class(base) = lt.inner().clone() else {
                return Ok((RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int));
            };
            let settled = if crate::infer::Infer::derives_from(self.a, &base, &target) {
                Some(true)
            } else if !crate::infer::Infer::derives_from(self.a, &target, &base) {
                Some(false)
            } else {
                None
            };
            // Null is not an instance of anything, so a type that admits it
            // keeps a test even where the hierarchy settled the rest.
            let nullish = self.is_nullish(v.clone(), &lt);
            if let Some(answer) = settled {
                if !answer || !lt.is_opt() {
                    return Ok((
                        RValue::Use(Operand::Const(Const::Bool(answer))),
                        Ty::Bool,
                        Repr::Int,
                    ));
                }
                return Ok((RValue::Unary(UnOp::Not, nullish), Ty::Bool, Repr::Int));
            }
            let test = RValue::IsInstance { value: v, base, class: target };
            if !lt.is_opt() {
                return Ok((test, Ty::Bool, Repr::Int));
            }
            // A null pointer has no vtable to read, so the test only runs on
            // the branch where there is an object.
            let out = self.temp(Ty::Bool, Repr::Int);
            let empty = self.fresh();
            let probe = self.fresh();
            let join = self.fresh();
            self.terminate(Term::If { cond: nullish, then: empty, else_: probe });
            self.start(empty);
            self.emit(StmtKind::Assign(
                Place::Local(out),
                RValue::Use(Operand::Const(Const::Bool(false))),
            ));
            self.terminate(Term::Goto(join));
            self.start(probe);
            self.emit(StmtKind::Assign(Place::Local(out), test));
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok((
                RValue::Use(Operand::Copy(Place::Local(out))),
                Ty::Bool,
                Repr::Int,
            ));
        }

        // `k in m` is a slot lookup on a map and a constant on a layout, where
        // the property either has an offset or does not exist at all.
        if b.operator == BinaryOperator::In {
            let (orv, ot, or_) = self.expr(&b.right)?;
            let _ = self.materialise(orv, ot.clone(), or_);
            let name = match &b.left {
                Expression::StringLiteral(s) => s.value.as_str().to_string(),
                _ => return err(self.file, b.span, "`in` over an object needs a literal property name"),
            };
            let present = match ot.inner() {
                Ty::Shape(i) => self
                    .a
                    .shapes
                    .get(*i as usize)
                    .is_some_and(|sh| sh.field(&name).is_some()),
                Ty::Class(c) => {
                    self.a.classes.get(c).is_some_and(|ci| ci.field(&name).is_some())
                }
                _ => return err(self.file, b.span, format!("`in` is not defined for `{ot}`")),
            };
            return Ok((
                RValue::Use(Operand::Const(Const::Bool(present))),
                Ty::Bool,
                Repr::Int,
            ));
        }

        // `x == null` is a nullish test, not an identity test: it is true for
        // undefined as well. `===` stays strict and keeps the two apart.
        let loose = matches!(
            b.operator,
            BinaryOperator::Equality | BinaryOperator::Inequality
        );
        if loose {
            let against_nullish = |e: &Expression<'_>| {
                matches!(e, Expression::NullLiteral(_))
                    || matches!(e, Expression::Identifier(id) if id.name == "undefined")
            };
            let other = if against_nullish(&b.right) {
                Some(&b.left)
            } else if against_nullish(&b.left) {
                Some(&b.right)
            } else {
                None
            };
            if let Some(e) = other {
                let (rv, t, r) = self.expr(e)?;
                let o = self.materialise(rv, t.clone(), r);
                let test = self.is_nullish(o, &t);
                return Ok(match b.operator {
                    BinaryOperator::Equality => (RValue::Use(test), Ty::Bool, Repr::Int),
                    _ => (RValue::Unary(UnOp::Not, test), Ty::Bool, Repr::Int),
                });
            }
        }

        let op = match b.operator {
            BinaryOperator::Addition => BinOp::Add,
            BinaryOperator::Subtraction => BinOp::Sub,
            BinaryOperator::Multiplication => BinOp::Mul,
            BinaryOperator::Division => BinOp::Div,
            BinaryOperator::Remainder => BinOp::Rem,
            BinaryOperator::Exponential => {
                let (lrv, lt, lr) = self.expr(&b.left)?;
                let l = self.materialise(lrv, lt, lr);
                let (rrv, rt, rr) = self.expr(&b.right)?;
                let r = self.materialise(rrv, rt, rr);
                return Ok((
                    RValue::Call {
                        func: Callee::Intrinsic("llvm.pow.f64".into(), "double"),
                        args: vec![l, r],
                    },
                    ty,
                    Repr::F64,
                ));
            }
            BinaryOperator::LessThan => BinOp::Lt,
            BinaryOperator::LessEqualThan => BinOp::Le,
            BinaryOperator::GreaterThan => BinOp::Gt,
            BinaryOperator::GreaterEqualThan => BinOp::Ge,
            BinaryOperator::StrictEquality | BinaryOperator::Equality => BinOp::Eq,
            BinaryOperator::StrictInequality | BinaryOperator::Inequality => BinOp::Ne,
            BinaryOperator::BitwiseAnd => BinOp::BitAnd,
            BinaryOperator::BitwiseOR => BinOp::BitOr,
            BinaryOperator::BitwiseXOR => BinOp::BitXor,
            BinaryOperator::ShiftLeft => BinOp::Shl,
            BinaryOperator::ShiftRight => BinOp::Shr,
            BinaryOperator::ShiftRightZeroFill => BinOp::UShr,
            other => {
                return err(self.file, b.span, format!("`{}` is not supported yet in the MIR builder", other.as_str()));
            }
        };

        // Comparisons take their operand representation from the operands, not
        // from the boolean they produce.
        let want_repr = if matches!(
            op,
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne
        ) {
            self.node_repr(node_id_of(&b.left)).join(self.node_repr(node_id_of(&b.right)))
        } else {
            repr
        };

        let (lrv, lt, lr) = self.expr(&b.left)?;
        let l = self.materialise(lrv, lt.clone(), lr);
        let (rrv, rt, rr) = self.expr(&b.right)?;
        let r = self.materialise(rrv, rt.clone(), rr);

        // Strings order by content. Comparing the pointers would order them by
        // where they happen to sit in memory.
        if lt.inner() == &Ty::Str && rt.inner() == &Ty::Str {
            if matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge) {
                let c = self.rt_call("ts_str_cmp", vec![l, r], Ty::Num, Repr::Int);
                let c = self.materialise(c, Ty::Num, Repr::Int);
                return Ok((
                    RValue::Binary(op, c, Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                ));
            }
            if matches!(op, BinOp::Eq | BinOp::Ne) {
                let e = self.rt_call("ts_str_eq", vec![l, r], Ty::Bool, Repr::Int);
                return Ok(match op {
                    BinOp::Eq => (e, Ty::Bool, Repr::Int),
                    _ => {
                        let v = self.materialise(e, Ty::Bool, Repr::Int);
                        (RValue::Unary(UnOp::Not, v), Ty::Bool, Repr::Int)
                    }
                });
            }
        }

        if is_bitwise(op) {
            return Ok(self.bitwise(op, (l, lt, lr), (r, rt, rr), ty, repr));
        }

        let l = self.coerce(l, lt, lr, want_repr);
        let r = self.coerce(r, rt, rr, want_repr);
        Ok((RValue::Binary(op, l, r), ty, repr))
    }

    /// The bitwise operators, which work on 32-bit integers whatever the
    /// operands were. `>>>` produces an unsigned one, which is why `-1 >>> 0`
    /// is 4294967295 rather than -1.
    ///
    /// `a &= b` needs every bit of this and had none of it: it was emitted as
    /// a plain `BinOp` and `c >>>= 2` on -16 answered 4611686018427387900
    /// where the same expression written out answered 1073741820.
    fn bitwise(
        &mut self,
        op: BinOp,
        left: (Operand, Ty, Repr),
        right: (Operand, Ty, Repr),
        ty: Ty,
        repr: Repr,
    ) -> (RValue, Ty, Repr) {
        let (l, lt, lr) = left;
        let (r, rt, rr) = right;
        let li = self.coerce(l, lt, lr, Repr::Int);
        let ri = self.coerce(r, rt, rr, Repr::Int);
        let wrap = if op == BinOp::UShr { UnOp::ToUint32 } else { UnOp::Trunc32 };
        let a = self.into_temp(RValue::Unary(wrap, li), Ty::Num, Repr::Int);
        // Only the low five bits of a shift count are used.
        let b_op = if matches!(op, BinOp::Shl | BinOp::Shr | BinOp::UShr) {
            self.into_temp(
                RValue::Binary(BinOp::BitAnd, ri, Operand::Const(Const::Int(31))),
                Ty::Num,
                Repr::Int,
            )
        } else {
            self.into_temp(RValue::Unary(UnOp::Trunc32, ri), Ty::Num, Repr::Int)
        };
        let raw = self.into_temp(RValue::Binary(op, a, b_op), Ty::Num, Repr::Int);
        let out = if op == BinOp::UShr {
            RValue::Unary(UnOp::ToUint32, raw)
        } else {
            RValue::Unary(UnOp::Trunc32, raw)
        };
        self.convert(out, Ty::Num, Repr::Int, &ty, repr)
    }

    /// An index is an integer regardless of how the expression that produced
    /// it was represented, but converting one that is already an integer would
    /// emit an fptosi over an i64.
    fn to_int(&mut self, o: Operand) -> Operand {
        if self.operand_repr(&o) == Repr::Int {
            return o;
        }
        self.into_temp(RValue::Cast { op: CastOp::F64ToInt, val: o }, Ty::Num, Repr::Int)
    }

    /// How an operand is actually held. A constant carries its own answer; a
    /// place takes it from the local it names.
    fn operand_repr(&self, o: &Operand) -> Repr {
        match o {
            Operand::Const(Const::Int(_)) | Operand::Const(Const::Bool(_)) => Repr::Int,
            Operand::Const(_) => Repr::F64,
            _ => match o.place() {
                Some(Place::Local(l)) | Some(Place::Cell(l)) => self.body.repr_of(*l),
                Some(Place::Index { base, .. }) => {
                    match self.body.locals[*base as usize].ty.inner() {
                        Ty::Array(e) => self.a.elem_repr(e),
                        _ => Repr::F64,
                    }
                }
                Some(Place::Field { owner: FieldOwner::Class(c), index, .. }) => self
                    .a
                    .classes
                    .get(c)
                    .and_then(|i| i.fields.get(*index as usize))
                    .map(|f| f.repr)
                    .unwrap_or(Repr::F64),
                _ => Repr::F64,
            },
        }
    }

    fn coerce(&mut self, o: Operand, ty: Ty, from: Repr, to: Repr) -> Operand {
        if !ty.is_num() || from == to {
            return o;
        }
        let op = if to == Repr::F64 { CastOp::IntToF64 } else { CastOp::F64ToInt };
        self.into_temp(RValue::Cast { op, val: o }, Ty::Num, to)
    }

    fn unary(&mut self, u: &'a UnaryExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = node_id_of_unary(u);
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        let op = match u.operator {
            UnaryOperator::UnaryNegation => UnOp::Neg,
            UnaryOperator::LogicalNot => UnOp::Not,
            UnaryOperator::BitwiseNot => UnOp::BitNot,
            UnaryOperator::UnaryPlus => return self.expr(&u.argument),
            UnaryOperator::Typeof => {
                let (rv, t, r) = self.expr(&u.argument)?;
                return self.type_of(rv, t, r);
            }
            // `void e` evaluates `e` for its effects and is `undefined`. The
            // value lands in a temporary nothing reads, which is what tells the
            // release pass to let it go here.
            UnaryOperator::Void => {
                let (rv, t, r) = self.expr(&u.argument)?;
                let _ = self.materialise(rv, t, r);
                return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64));
            }
            // The checker has already established that the property admits
            // `undefined`, so this is the store that says so. `delete` answers
            // true for a property it removed, and every one that reaches here
            // is one.
            UnaryOperator::Delete => {
                let Expression::StaticMemberExpression(m) = &u.argument else {
                    return err(self.file, u.span, "`delete` is only defined on a declared property here");
                };
                let (place, fty, frepr) = self.member_place(m)?;
                let undef = self.convert(
                    RValue::Use(Operand::Const(Const::Undef)),
                    Ty::Undef,
                    Repr::F64,
                    &fty,
                    frepr,
                );
                self.emit(StmtKind::Assign(place, undef.0));
                return Ok(self.convert(
                    RValue::Use(Operand::Const(Const::Bool(true))),
                    Ty::Bool,
                    Repr::Int,
                    &ty,
                    repr,
                ));
            }
        };
        let (rv, t, r) = self.expr(&u.argument)?;
        let v = self.materialise(rv, t.clone(), r);
        if matches!(op, UnOp::BitNot) {
            // Like the binary bitwise operators, complement is 32-bit.
            let i = self.coerce(v, t, r, Repr::Int);
            let w = self.into_temp(RValue::Unary(UnOp::Trunc32, i), Ty::Num, Repr::Int);
            let n = self.into_temp(RValue::Unary(UnOp::BitNot, w), Ty::Num, Repr::Int);
            return Ok(self.convert(
                RValue::Unary(UnOp::Trunc32, n),
                Ty::Num,
                Repr::Int,
                &ty,
                repr,
            ));
        }
        // `!x` is the negation of what `x` is worth as a condition, not of
        // its bits: a number, a string and a reference are each falsy in their
        // own way. Complementing the operand directly emitted an `xor i1` over
        // a double, which the verifier rejects.
        if matches!(op, UnOp::Not) {
            let b = self.truthy(v, &t);
            return Ok(self.convert(RValue::Unary(UnOp::Not, b), Ty::Bool, Repr::Int, &ty, repr));
        }
        // Negation keeps the operand's representation, so the operand has to be
        // brought to the one the result is held in first.
        let v = if matches!(op, UnOp::Neg) { self.coerce(v, t, r, repr) } else { v };
        Ok((RValue::Unary(op, v), ty, repr))
    }

    /// What `typeof` answers.
    ///
    /// The static type decides it, so the usual case is a constant and the
    /// operand is evaluated only for its effects. A nullish type is the one
    /// case with two answers: `undefined` is its own word, and `null` reports
    /// `object` as it does in JavaScript.
    fn type_of(&mut self, rv: RValue, t: Ty, r: Repr) -> R<(RValue, Ty, Repr)> {
        let base = type_of_name(t.inner());
        let n = t.nullish();
        let test_undef = n.is_some_and(|n| n.undef) && base != "undefined";
        let test_null = n.is_some_and(|n| n.null) && base != "object";

        let v = self.materialise(rv, t.clone(), r);
        if !test_undef && !test_null {
            let i = self.intern(base);
            return Ok((RValue::Use(Operand::Const(Const::Str(i))), Ty::Str, Repr::F64));
        }
        let out = self.temp(Ty::Str, Repr::F64);
        let join = self.fresh();
        for (probe, answer) in [(Const::Undef, "undefined"), (Const::Null, "object")] {
            let wanted = match probe {
                Const::Undef => test_undef,
                _ => test_null,
            };
            if !wanted {
                continue;
            }
            let cond = self.into_temp(
                RValue::Binary(BinOp::Eq, v.clone(), Operand::Const(probe)),
                Ty::Bool,
                Repr::Int,
            );
            let yes = self.fresh();
            let no = self.fresh();
            self.terminate(Term::If { cond, then: yes, else_: no });
            self.start(yes);
            let i = self.intern(answer);
            self.emit(StmtKind::Assign(
                Place::Local(out),
                RValue::Use(Operand::Const(Const::Str(i))),
            ));
            self.terminate(Term::Goto(join));
            self.start(no);
        }
        let i = self.intern(base);
        self.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::Str(i))),
        ));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Str, Repr::F64))
    }

    /// `&&`, `||` and `??` short-circuit, so each side lands in its own block
    /// and the result is a local both sides write.
    ///
    /// `??` is not `||`. It tests only for null and undefined, so `0 ?? 7` is
    /// 0 and `"" ?? "x"` is the empty string. That also means the left operand
    /// has to be evaluated at its own type rather than at the result type: the
    /// whole point of the test is that the left is the wider one.
    fn logical(&mut self, l: &'a LogicalExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = node_id_of_logical(l);
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        let out = self.temp(ty.clone(), repr);

        let rhs = self.fresh();
        let take_left = self.fresh();
        let join = self.fresh();

        if l.operator == LogicalOperator::Coalesce {
            let (lrv, lt, lr) = self.expr(&l.left)?;
            let lv = self.materialise(lrv, lt.clone(), lr);
            let cond = self.is_nullish(lv.clone(), &lt);
            self.terminate(Term::If { cond, then: rhs, else_: take_left });

            self.start(take_left);
            // The left is the wider type, so keeping it means narrowing out of
            // the option, which for a number reads the box. A representation
            // change alone would store the pointer.
            let (kept, _, _) = self.convert(RValue::Use(lv), lt, lr, &ty, repr);
            self.emit(StmtKind::Assign(Place::Local(out), kept));
            self.terminate(Term::Goto(join));
        } else {
            let (lrv, lt, lr) = self.expr_as(&l.left, &ty, repr)?;
            let lv = self.materialise(lrv, lt.clone(), lr);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(lv.clone())));
            let cond = self.truthy(lv, &lt);
            match l.operator {
                LogicalOperator::And => {
                    self.terminate(Term::If { cond, then: rhs, else_: join })
                }
                _ => self.terminate(Term::If { cond, then: join, else_: rhs }),
            }
        }

        self.start(rhs);
        let (rrv, _, _) = self.expr_as(&l.right, &ty, repr)?;
        self.emit(StmtKind::Assign(Place::Local(out), rrv));
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }

    /// True when a value is null or undefined. `undefined` is the null pointer
    /// and `null` is a distinct singleton address, so a type that can be either
    /// has to be tested against both.
    fn is_nullish(&mut self, o: Operand, ty: &Ty) -> Operand {
        let Some(n) = ty.nullish() else {
            // Nothing about this type can be nullish, so the test is constant.
            return Operand::Const(Const::Bool(false));
        };
        let undef = if n.undef {
            Some(self.into_temp(
                RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            ))
        } else {
            None
        };
        let null = if n.null {
            Some(self.into_temp(
                RValue::Binary(BinOp::Eq, o, Operand::Const(Const::Null)),
                Ty::Bool,
                Repr::Int,
            ))
        } else {
            None
        };
        match (undef, null) {
            (Some(u), Some(nl)) => {
                self.into_temp(RValue::Binary(BinOp::BitOr, u, nl), Ty::Bool, Repr::Int)
            }
            (Some(u), None) => u,
            (None, Some(nl)) => nl,
            (None, None) => Operand::Const(Const::Bool(false)),
        }
    }

    fn truthy(&mut self, o: Operand, ty: &Ty) -> Operand {
        if *ty == Ty::Bool {
            return o;
        }
        // An empty string is falsy even though its pointer is not null, so the
        // test is on the length rather than on the reference.
        if ty.inner() == &Ty::Str && !ty.is_opt() {
            let len = self.rt_call("ts_str_u16_len", vec![o], Ty::Num, Repr::Int);
            let len = self.materialise(len, Ty::Num, Repr::Int);
            return self.into_temp(
                RValue::Binary(BinOp::Ne, len, Operand::Const(Const::Int(0))),
                Ty::Bool,
                Repr::Int,
            );
        }
        // Everything else compares against its own zero, which for a pointer is
        // null and for a number is the zero of whichever representation it is
        // held in.
        let zero = if ty.is_ptr() || ty.is_opt() {
            Const::Undef
        } else if self.operand_repr(&o) == Repr::Int {
            Const::Int(0)
        } else {
            Const::F64(0)
        };
        self.into_temp(
            RValue::Binary(BinOp::Ne, o, Operand::Const(zero)),
            Ty::Bool,
            Repr::Int,
        )
    }

    fn conditional(&mut self, c: &'a ConditionalExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = node_id_of_cond(c);
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        let out = self.temp(ty.clone(), repr);

        let (trv, tt, tr) = self.expr(&c.test)?;
        let tv = self.materialise(trv, tt.clone(), tr);
        let cond = self.truthy(tv, &tt);
        let a = self.fresh();
        let b = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond, then: a, else_: b });

        self.start(a);
        let (arv, _, _) = self.expr_as(&c.consequent, &ty, repr)?;
        self.emit(StmtKind::Assign(Place::Local(out), arv));
        self.terminate(Term::Goto(join));

        self.start(b);
        let (brv, _, _) = self.expr_as(&c.alternate, &ty, repr)?;
        self.emit(StmtKind::Assign(Place::Local(out), brv));
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }

    /// Where a name written on the left of an assignment lives.
    ///
    /// A module-level binding is a global rather than a local of the function
    /// touching it, so the global table has to be asked first; a function's own
    /// binding is a local, and one a lambda captured is a cell. `n++` used to
    /// ask only about locals and answered "`n` is not in scope" for a
    /// module-level `let` that `n = n + 1` assigned to perfectly well. The two
    /// paths share this now, which is what stops them disagreeing again.
    fn ident_place(&mut self, id: &IdentifierReference<'a>) -> R<(Place, Ty, Repr)> {
        let Some(sym) = self.sym_of_ref(id) else {
            return err(self.file, id.span, format!("`{}` is not a value", id.name));
        };
        if let Some((name, ty, repr)) = self.globals.get(&sym).cloned() {
            return Ok((Place::Global(name), ty, repr));
        }
        let Some(&l) = self.vars.get(&sym) else {
            return err(
                self.file,
                id.span,
                format!("`{}` is not supported yet in the MIR builder", id.name),
            );
        };
        let ty = self.body.ty_of(l).clone();
        let repr = self.body.repr_of(l);
        let place =
            if self.body.locals[l as usize].boxed { Place::Cell(l) } else { Place::Local(l) };
        Ok((place, ty, repr))
    }

    /// `x++` and `--x`. The prefix form yields the new value and the postfix
    /// form the old, so the old one is kept in a temporary when it is wanted.
    fn update(&mut self, u: &'a UpdateExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &u.argument else {
            return err(self.file, u.span, "this update target is not supported yet in the MIR builder");
        };
        let (place, ty, repr) = self.ident_place(id)?;

        let old = if u.prefix {
            None
        } else {
            Some(self.into_temp(RValue::Use(Operand::Copy(place.clone())), ty.clone(), repr))
        };
        let one = match repr {
            Repr::Int => Const::Int(1),
            Repr::F64 => Const::F64(1.0f64.to_bits()),
        };
        let op = if u.operator == oxc_syntax::operator::UpdateOperator::Increment {
            BinOp::Add
        } else {
            BinOp::Sub
        };
        self.emit(StmtKind::Assign(
            place.clone(),
            RValue::Binary(op, Operand::Copy(place.clone()), Operand::Const(one)),
        ));
        let result = match old {
            Some(o) => o,
            None => Operand::Copy(place),
        };
        Ok((RValue::Use(result), ty, repr))
    }

    // ------------------------------------------------------- calls

    /// A call to a runtime helper. The table says whether it can throw, which
    /// decides whether it stays inside the block or ends it with an unwind
    /// edge, so a release placed on that edge actually runs.
    fn rt_call(&mut self, name: &'static str, args: Vec<Operand>, ty: Ty, repr: Repr) -> RValue {
        self.used_rt.insert(name);
        let unwinds = crate::rt::find(name).is_some_and(|r| r.unwinds());
        if !unwinds {
            return RValue::Call { func: Callee::Runtime(name), args };
        }
        let next = self.fresh();
        let unwind = self.unwind_target();
        let dest = self.call_dest(&ty, repr);
        self.terminate(Term::Call {
            func: Callee::Runtime(name),
            args,
            dest: dest.clone(),
            ret: next,
            unwind,
        });
        self.start(next);
        self.call_result(dest)
    }

    /// Where a call that ends its block puts its result, which is nowhere when
    /// it returns nothing. A void local has no slot to load back out of.
    fn call_dest(&mut self, ty: &Ty, repr: Repr) -> Option<Place> {
        if matches!(ty, Ty::Void | Ty::Never) {
            return None;
        }
        Some(Place::Local(self.temp(ty.clone(), repr)))
    }

    fn call_result(&self, dest: Option<Place>) -> RValue {
        match dest {
            Some(p) => RValue::Use(Operand::Copy(p)),
            None => RValue::Use(Operand::Const(Const::Undef)),
        }
    }

    /// A call through a closure value, which like a direct call can throw.
    fn indirect_call(&mut self, f: Callee, args: Vec<Operand>, ty: Ty, repr: Repr) -> RValue {
        match self.unwind_target() {
            None => RValue::Call { func: f, args },
            Some(unwind) => {
                let next = self.fresh();
                let dest = self.call_dest(&ty, repr);
                self.terminate(Term::Call {
                    func: f,
                    args,
                    dest: dest.clone(),
                    ret: next,
                    unwind: Some(unwind),
                });
                self.start(next);
                self.call_result(dest)
            }
        }
    }

    /// A call to a function the program declared. These can throw, so inside a
    /// `try` they end their block.
    fn user_call(&mut self, ll: String, args: Vec<Operand>, ty: Ty, repr: Repr) -> RValue {
        self.call_with(Callee::Static(ll), args, ty, repr)
    }

    /// The vtable slot a method call on this class goes through, or `None`
    /// where the call is exact.
    ///
    /// A class with no subclass anywhere in the program is called directly
    /// however many `virtual`-looking methods it declares, which is what makes
    /// the common case free.
    fn virtual_slot(&self, class: &str, prop: &str) -> Option<u32> {
        let ci = self.a.classes.get(class)?;
        if !ci.polymorphic {
            return None;
        }
        let derived = self
            .a
            .class_order
            .iter()
            .any(|n| n != class && crate::infer::Infer::derives_from(self.a, n, class));
        if !derived {
            return None;
        }
        // Slot zero is the class's release, so declared methods start at one.
        ci.vslots.iter().position(|s| s == prop).map(|i| i as u32 + 1)
    }

    fn call_with(&mut self, func: Callee, args: Vec<Operand>, ty: Ty, repr: Repr) -> RValue {
        match self.unwind_target() {
            None => RValue::Call { func, args },
            Some(unwind) => {
                let next = self.fresh();
                let dest = self.call_dest(&ty, repr);
                self.terminate(Term::Call {
                    func,
                    args,
                    dest: dest.clone(),
                    ret: next,
                    unwind: Some(unwind),
                });
                self.start(next);
                self.call_result(dest)
            }
        }
    }

    /// Lower each argument to the parameter type the callee declared.
    /// The operands a call passes. Everything past the fixed parameters is
    /// packed into the rest array, which is the same array JavaScript builds
    /// for a rest parameter.
    fn args_for(&mut self, c: &'a CallExpression<'a>, sig: &FnSig) -> R<Vec<Operand>> {
        let flat = self.flat_args(c)?;
        let fixed = if sig.rest { sig.params.len() - 1 } else { sig.params.len() };
        // An argument list is evaluated left to right, so a bare local read
        // early has to be taken before anything later can write to it.
        let impure_from = arg_impure_from(&flat, |e| self.pure_expr(e));
        let mut out = Vec::new();
        for (i, src) in flat.iter().enumerate().take(fixed) {
            let want = sig.params[i].clone();
            let wr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
            out.push(self.arg_value(src, &want, wr, i + 1 < impure_from)?);
        }
        if !sig.rest {
            return Ok(out);
        }
        let Some(Ty::Array(elem)) = sig.params.last().cloned() else {
            return err(self.file, c.span, "a rest parameter should be an array");
        };
        let elem = (*elem).clone();
        let elem_repr = self.elem_r(&elem);
        let mut items = Vec::new();
        for (i, src) in flat.iter().enumerate().skip(fixed) {
            items.push(self.arg_value(src, &elem, elem_repr, i + 1 < impure_from)?);
        }
        let arr_ty = Ty::Array(Box::new(elem.clone()));
        let arr = self.into_temp(
            RValue::Array { elem, elem_repr, items },
            arr_ty,
            Repr::F64,
        );
        out.push(arr);
        Ok(out)
    }

    /// The arguments a call passes, with a tuple spread written out. The tuple
    /// is evaluated once and each element read from it, which is what keeps a
    /// spread the same fixed-arity call as writing the arguments out.
    fn flat_args(&mut self, c: &'a CallExpression<'a>) -> R<Vec<ArgSrc<'a>>> {
        let mut out = Vec::new();
        for arg in &c.arguments {
            match arg {
                Argument::SpreadElement(sp) => {
                    let (rv, t, r) = self.expr(&sp.argument)?;
                    let o = self.materialise(rv, t.clone(), r);
                    let Ty::Tuple(parts) = t.inner().clone() else {
                        return err(self.file, sp.span, format!("a spread of `{t}` is not supported yet in the MIR builder"));
                    };
                    let Some(&shape) = self.a.tuple_shape.get(&parts) else {
                        return err(self.file, sp.span, "this tuple type has no layout");
                    };
                    let Some(base) = o.local() else {
                        return err(self.file, sp.span, "this spread is not supported yet in the MIR builder");
                    };
                    for (i, p) in parts.iter().enumerate() {
                        out.push(ArgSrc::Field(base, i as u32, shape, p.clone()));
                    }
                }
                other => match other.as_expression() {
                    Some(e) => out.push(ArgSrc::Expr(e)),
                    None => {
                        return err(self.file, c.span, "this argument form is not supported yet in the MIR builder")
                    }
                },
            }
        }
        Ok(out)
    }

    fn arg_value(&mut self, src: &ArgSrc<'a>, want: &Ty, wr: Repr, later: bool) -> R<Operand> {
        match src {
            ArgSrc::Expr(e) => {
                let (rv, t, r) = self.expr_as(e, want, wr)?;
                let o = self.materialise(rv, t.clone(), r);
                Ok(self.snapshot(o, &t, r, later))
            }
            // A spread reads out of a tuple already built, so nothing later
            // in the list can move it.
            ArgSrc::Field(base, index, shape, ty) => {
                let load = RValue::Load(Place::Field {
                    base: *base,
                    index: *index,
                    owner: FieldOwner::Tuple(*shape),
                });
                let (rv, t, r) = self.convert(load, ty.clone(), Repr::F64, want, wr);
                Ok(self.materialise(rv, t, r))
            }
        }
    }

    fn args_as(
        &mut self,
        c: &'a CallExpression<'a>,
        params: &[Ty],
        reprs: &[Repr],
    ) -> R<Vec<Operand>> {
        let mut out = Vec::new();
        for (i, arg) in c.arguments.iter().enumerate() {
            let Some(e) = arg.as_expression() else {
                return err(self.file, c.span, "spread arguments are not supported yet in the MIR builder");
            };
            let want = params.get(i).cloned().unwrap_or(Ty::Void);
            let wr = reprs.get(i).copied().unwrap_or(Repr::F64);
            let (rv, t, r) = self.expr_as(e, &want, wr)?;
            let o = self.materialise(rv, t.clone(), r);
            let later = self.rest_impure(c.arguments[i + 1..].iter().map(|a| a.as_expression()));
            let o = self.snapshot(o, &t, r, later);
            out.push(o);
        }
        Ok(out)
    }

    /// `args_as` for arguments that are compared against, or written into, an
    /// array's payload.
    fn elem_args(
        &mut self,
        c: &'a CallExpression<'a>,
        elem: &Ty,
        elem_repr: Repr,
    ) -> R<Vec<Operand>> {
        let mut out = Vec::new();
        for arg in &c.arguments {
            let Some(e) = arg.as_expression() else {
                return err(self.file, c.span, "spread arguments are not supported yet in the MIR builder");
            };
            let (rv, t, r) = self.elem_as(e, elem, elem_repr)?;
            out.push(self.materialise(rv, t, r));
        }
        Ok(out)
    }

    fn call(&mut self, c: &'a CallExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = c.node_id();
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);

        if let Expression::StaticMemberExpression(m) = &c.callee {
            let prop = m.property.name.as_str().to_string();
            if matches!(&m.object, Expression::Super(_)) {
                // Calling through `super` names the implementation directly, so
                // it never goes through the vtable.
                let Some(cls) = self.body.self_class.clone() else {
                    return err(self.file, m.span, "`super` outside a class");
                };
                let Some(base) = self.a.classes.get(&cls).and_then(|i| i.base.clone()) else {
                    return err(self.file, m.span, format!("`{cls}` has no base class"));
                };
                let Some(sig) = self.a.classes[&base].methods.get(&prop).cloned() else {
                    return err(self.file, m.span, format!("`{base}` has no method `{prop}`"));
                };
                let Some(this) = self.this_local else {
                    return err(self.file, m.span, "`super` outside a method");
                };
                let mut args = vec![Operand::Copy(Place::Local(this))];
                args.extend(self.args_for(c, &sig)?);
                let rv = self.user_call(sig.ll_name.clone(), args, ty.clone(), repr);
                return Ok((rv, ty, repr));
            }
            // `util.types.isDate(x)`. Every one of these is decided by the
            // checker, so the call is a constant here and there is nothing left
            // of it at run time.
            if let Expression::StaticMemberExpression(outer) = &m.object {
                if let Some(Dep::Builtin(base)) = self.module_of(&outer.object) {
                    let nested = format!("{base}.{}", outer.property.name);
                    if crate::api::has_surface(&nested) {
                        if crate::api::find(&nested, &prop).is_none() {
                            return err(self.file, m.span, format!("`{nested}.{prop}` is not supported"));
                        }
                        let at = match c.arguments.first().and_then(|a| a.as_expression()) {
                            Some(e) => {
                                let (rv, t, r) = self.expr(e)?;
                                let _ = self.materialise(rv, t.clone(), r);
                                t
                            }
                            None => Ty::Undef,
                        };
                        let answer = Self::util_type_is(&prop, &at);
                        return Ok((
                            RValue::Use(Operand::Const(Const::Bool(answer))),
                            Ty::Bool,
                            Repr::Int,
                        ));
                    }
                }
            }
            if let Some(module) = self.module_of(&m.object) {
                return self.module_call(module, &prop, c, ty.clone(), repr);
            }
            if let Some(cls) = self.class_value(&m.object) {
                let Some(sig) = self.a.static_method(&cls, &prop) else {
                    return err(self.file, m.span, format!("`{cls}` has no static `{prop}`"));
                };
                return self.call_free(&sig, c, ty.clone(), repr);
            }
            if let Expression::Identifier(obj) = &m.object {
                if self.sym_of_ref(obj).is_none() {
                    match obj.name.as_str() {
                        // Every `console` member, reached the same way whether
                        // it came from the global or from `node:console`.
                        "console" if crate::api::find("console", &prop).is_some() => {
                            return self.console_member(&prop, c, m.span);
                        }
                        // `now` is the clock read straight, and every
                        // other `Date` static is whatever the table says.
                        "Date" if prop == "now" => {
                            let rv = self.rt_call("ts_now_ms", vec![], Ty::Num, Repr::Int);
                            return Ok((rv, Ty::Num, Repr::Int));
                        }
                        "Date" => {
                            let Some(entry) = crate::api::find("Date", &prop) else {
                                return err(self.file, m.span, format!("`Date.{prop}` is not a member of `Date`"));
                            };
                            let crate::api::Lower::Rt(helper, spec) = entry.lower else {
                                return err(self.file, m.span, format!("`Date.{prop}` is declared but not implemented yet"));
                            };
                            let Some(rt) = crate::rt::find(helper) else {
                                return err(self.file, m.span, format!("the runtime has no `{helper}`"));
                            };
                            let sig = entry.sig(&Ty::Void);
                            let given = c.arguments.len();
                            let supplied = self.args_as(
                                c,
                                &sig.params,
                                &vec![Repr::F64; sig.params.len()],
                            )?;
                            let what = format!("Date.{prop}");
                            let args = self.table_args(
                                spec, &supplied, given, None, None, c.span, &what,
                            )?;
                            let ret = sig.ret.clone();
                            let rv = self.rt_call(rt.name, args, ret.clone(), Repr::F64);
                            return Ok((rv, ret, Repr::F64));
                        }
                        // The two ways to ask a URL without a `try`. Both take
                        // the same pair of arguments the constructor does, and
                        // `parse` answers the program's own null rather than
                        // throwing.
                        "URL" if prop == "canParse" || prop == "parse" => {
                            let mut args = Vec::new();
                            for i in 0..2 {
                                args.push(
                                    match c.arguments.get(i).and_then(|a| a.as_expression()) {
                                        Some(e) => {
                                            let (rv, at, ar) = self.expr(e)?;
                                            self.materialise(rv, at, ar)
                                        }
                                        None => Operand::Const(Const::Undef),
                                    },
                                );
                            }
                            let helper = if prop == "canParse" {
                                "ts_url_can_parse"
                            } else {
                                "ts_url_parse"
                            };
                            let rv = self.rt_call(helper, args, ty.clone(), repr);
                            return Ok((rv, ty, repr));
                        }
                        // The layout is the compiler's, so what this lowers
                        // to is a flat sequence of appends: no enumeration, no
                        // document built first, and no dispatch per value.
                        "JSON" if prop == "stringify" => return self.json_stringify(c, m.span),
                        // Both read the table for arity and lowering, so a
                        // member joins by being declared rather than by
                        // growing a case here.
                        "Math" | "String" => {
                            return self.static_table_call(c, obj.name.as_str(), &prop, ty, repr)
                        }
                        "Number" => return self.number_static(c, &prop, ty, repr),
                        "Array" if prop == "from" => {
                            let Some(e) = c.arguments.first().and_then(|a| a.as_expression())
                            else {
                                return err(self.file, m.span, "`Array.from` takes one argument");
                            };
                            let (rv, at, ar) = self.expr(e)?;
                            let o = self.materialise(rv, at.clone(), ar);
                            let rv = match at.inner() {
                                Ty::Str => self.rt_call("ts_str_chars", vec![o], ty.clone(), repr),
                                Ty::Array(_) => RValue::Use(o),
                                Ty::Iter(el) => {
                                    self.runtime_array(el, "Array.from", m.span)?;
                                    self.rt_call("ts_iter_rest", vec![o], ty.clone(), repr)
                                }
                                other => {
                                    return err(self.file, 
                                        m.span,
                                        format!("`Array.from` over {other} is not supported yet in the MIR builder"),
                                    )
                                }
                            };
                            return Ok((rv, ty, repr));
                        }
                        "Object" => return self.object_static(c, &prop, ty, repr),
                        "Promise" => {
                            let rv = match prop.as_str() {
                                "all" => {
                                    let Some(e) =
                                        c.arguments.first().and_then(|a| a.as_expression())
                                    else {
                                        return err(self.file, m.span, "`Promise.all` takes an array");
                                    };
                                    let (arv, at, ar) = self.expr(e)?;
                                    let arr = self.materialise(arv, at, ar);
                                    if let Ty::Promise(inner) = ty.inner() {
                                        if let Ty::Array(el) = inner.inner() {
                                            self.runtime_array(el, "Promise.all", m.span)?;
                                        }
                                    }
                                    self.rt_call("ts_promise_all", vec![arr], ty.clone(), repr)
                                }
                                "withResolvers" => {
                                    // The promise and the two closures over
                                    // it, packed into the object the caller
                                    // destructures. Nothing here is new: this
                                    // is `new Promise`'s pieces without the
                                    // executor to hand them to.
                                    let Ty::Shape(shape) = ty.inner().clone() else {
                                        return err(
                                            self.file,
                                            m.span,
                                            "`Promise.withResolvers` answers with an object",
                                        );
                                    };
                                    let sh = self.a.shapes[shape as usize].clone();
                                    let (_, pf) =
                                        sh.field("promise").expect("a promise field");
                                    let pty = pf.ty.clone();
                                    let inner = match pty.inner() {
                                        Ty::Promise(t) => (**t).clone(),
                                        _ => Ty::Void,
                                    };
                                    let prv = self.rt_call(
                                        "ts_promise_new_of",
                                        vec![Operand::Const(Const::ElemOps(inner.clone()))],
                                        pty.clone(),
                                        Repr::F64,
                                    );
                                    let p = self.materialise(prv, pty.clone(), Repr::F64);
                                    let resolve = self.resolve_closure(&p, &inner);
                                    let reject = self.reject_closure(&p);
                                    let mut fields: Vec<(usize, Operand)> = vec![
                                        (sh.field("promise").expect("promise").0, p),
                                        (sh.field("reject").expect("reject").0, reject),
                                        (sh.field("resolve").expect("resolve").0, resolve),
                                    ];
                                    fields.sort_by_key(|(i, _)| *i);
                                    RValue::Object {
                                        shape,
                                        fields: fields.into_iter().map(|(_, o)| o).collect(),
                                    }
                                }
                                "any" => {
                                    let Some(e) =
                                        c.arguments.first().and_then(|a| a.as_expression())
                                    else {
                                        return err(
                                            self.file,
                                            m.span,
                                            "`Promise.any` takes an array",
                                        );
                                    };
                                    return self.promise_any(e, &ty, repr, m.span);
                                }
                                "allSettled" => {
                                    let Some(e) =
                                        c.arguments.first().and_then(|a| a.as_expression())
                                    else {
                                        return err(
                                            self.file,
                                            m.span,
                                            "`Promise.allSettled` takes an array",
                                        );
                                    };
                                    return self.all_settled(e, &ty, repr, m.span);
                                }
                                "resolve" => {
                                    let held = match ty.inner() {
                                        Ty::Promise(t) => (**t).clone(),
                                        _ => Ty::Void,
                                    };
                                    match c.arguments.first().and_then(|a| a.as_expression())
                                    {
                                        Some(e) => {
                                            let (rv, t, r) = self.expr(e)?;
                                            let o = self.materialise(rv, t.clone(), r);
                                            self.resolved_promise(o, t, r, ty.clone(), repr)
                                        }
                                        None => self.rt_call(
                                            "ts_promise_resolved",
                                            vec![
                                                Operand::Const(Const::Int(0)),
                                                Operand::Const(Const::ElemOps(held)),
                                            ],
                                            ty.clone(),
                                            repr,
                                        ),
                                    }
                                }
                                "reject" => {
                                    let Some(e) =
                                        c.arguments.first().and_then(|a| a.as_expression())
                                    else {
                                        return err(self.file, m.span, "`Promise.reject` takes a value");
                                    };
                                    let (rv, t, r) = self.expr(e)?;
                                    let o = self.materialise(rv, t.clone(), r);
                                    self.rt_call(
                                        "ts_promise_rejected",
                                        vec![o, Operand::Const(Const::ElemOps(t))],
                                        ty.clone(),
                                        repr,
                                    )
                                }
                                "race" => {
                                    let Some(e) =
                                        c.arguments.first().and_then(|a| a.as_expression())
                                    else {
                                        return err(self.file, m.span, "`Promise.race` takes an array");
                                    };
                                    let (arv, at, ar) = self.expr(e)?;
                                    let arr = self.materialise(arv, at, ar);
                                    let held = match ty.inner() {
                                        Ty::Promise(t) => (**t).clone(),
                                        _ => Ty::Void,
                                    };
                                    self.rt_call(
                                        "ts_promise_race",
                                        vec![arr, Operand::Const(Const::ElemOps(held))],
                                        ty.clone(),
                                        repr,
                                    )
                                }
                                other => {
                                    return err(self.file, 
                                        m.span,
                                        format!("`Promise.{other}` is not supported yet in the MIR builder"),
                                    )
                                }
                            };
                            return Ok((rv, ty, repr));
                        }
                        other => {
                            return err(self.file, 
                                m.span,
                                format!("`{other}.{prop}` is not supported yet in the MIR builder"),
                            )
                        }
                    }
                }
            }
            return self.method_call(c, m, ty, repr);
        }

        if matches!(&c.callee, Expression::Super(_)) {
            return self.super_ctor(c);
        }

        if let Expression::Identifier(id) = &c.callee {
            let sym = self.sym_of_ref(id);
            if sym.is_none() && id.name.as_str() == "taskGroup" {
                return self.task_group(c, ty, repr);
            }
            if sym.is_none() {
                if let Some(v) = self.global_fn(id.name.as_str(), c, ty.clone(), repr)? {
                    return Ok(v);
                }
            }
            if let Some((module, member)) = sym.and_then(|s| self.a.imports.get(&s)).cloned() {
                if let Some(m) = crate::api::normalise(&module) {
                    return self.module_call(Dep::Builtin(m), &member, c, ty.clone(), repr);
                }
            }
            // A local of function type shadows a declaration of the same name,
            // and is called through its closure rather than directly.
            let shadowed = sym.is_some_and(|s| self.vars.contains_key(&s));
            if shadowed {
                let l = self.vars[&sym.unwrap()];
                if matches!(self.body.ty_of(l).inner(), Ty::Fn(_)) {
                    let Ty::Fn(f) = self.body.ty_of(l).inner().clone() else { unreachable!() };
                    let args =
                        self.args_as(c, &f.params, &vec![Repr::F64; f.params.len()])?;
                    // A captured local lives in a cell, and the closure is
                    // what the cell holds rather than the cell itself.
                    // Calling the cell read its one word as the code pointer
                    // and jumped into the environment.
                    let place = if self.body.locals[l as usize].boxed {
                        Place::Cell(l)
                    } else {
                        Place::Local(l)
                    };
                    let callee = Callee::Closure(Operand::Copy(place));
                    let rv = self.indirect_call(callee, args, f.ret.clone(), Repr::F64);
                    return Ok((rv, f.ret.clone(), Repr::F64));
                }
            }
            if !shadowed {
                if let Some(sig) = self.fn_sig(id.name.as_str()).cloned() {
                    return self.call_free(&sig, c, ty.clone(), repr);
                }
            }
        }
        err(self.file, c.span, "this call form is not supported yet in the MIR builder")
    }

    /// `console.log(a, b)` becomes a begin, one call per argument typed by what
    /// it is, and an end. The runtime owns the separator and the newline.
    /// `super(...)` runs the base constructor on the object being built. It is
    /// not a call through a vtable: the class is known at the call site.
    fn super_ctor(&mut self, c: &'a CallExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let Some(cls) = self.body.self_class.clone() else {
            return err(self.file, c.span, "`super()` outside a constructor");
        };
        let Some(base) = self.a.classes.get(&cls).and_then(|i| i.base.clone()) else {
            return err(self.file, c.span, format!("`{cls}` has no base class"));
        };
        let Some(this) = self.this_local else {
            return err(self.file, c.span, "`super()` outside a constructor");
        };
        let info = self.a.classes[&base].clone();
        let params = info.ctor.clone().unwrap_or_default();
        let mut args = vec![Operand::Copy(Place::Local(this))];
        args.extend(self.args_as(c, &params, &info.ctor_repr)?);
        if params.len() > info.ctor_min {
            let given = c.arguments.len();
            for (t, r) in params.iter().zip(&info.ctor_repr).skip(given) {
                args.push(zero_of(t, *r));
            }
            args.push(Operand::Const(Const::Int(given as i64)));
        }
        let rv = self.user_call(format!("ts.{base}.ctor"), args, Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }

    /// `taskGroup<T>(async (group) => { ... })`.
    ///
    /// A scope that owns the tasks started inside it. Built as a coroutine of
    /// its own rather than lowered in place, because leaving the scope has to
    /// wait and there is nowhere in the caller to wait: the caller has an
    /// `await` in front of this and expects a promise back.
    ///
    /// The body is hand-built the way `then`'s is, and everything after that is
    /// the ordinary pipeline.
    fn task_group(&mut self, c: &'a CallExpression<'a>, ty: Ty, repr: Repr) -> R<(RValue, Ty, Repr)> {
        let Ty::Promise(results) = ty.inner().clone() else {
            return err(self.file, c.span, "`taskGroup` answers with a promise");
        };
        let results = *results;
        let Ty::Array(elem) = results.inner().clone() else {
            return err(self.file, c.span, "`taskGroup` answers with an array of results");
        };
        let cb_ty = Ty::Fn(Box::new(crate::ty::FnTy {
            params: vec![Ty::Group(elem.clone())],
            ret: Ty::Promise(Box::new(results.clone())),
        }));
        let Some(cb_e) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, c.span, "`taskGroup` needs a body");
        };
        let (crv, ct, cr) = self.expr(cb_e)?;
        let callback = self.materialise(crv, ct, cr);

        let frame_idx = self.frames.len() as u32;
        self.frames.push(vec![FrameSlot { ll: "ptr", ty: cb_ty.clone(), cell: false }]);
        let name = format!("ts.taskgroup.{frame_idx}");

        let saved = self.swap_out();
        let built = self.task_group_body(&name, frame_idx, &cb_ty, &elem, &results);
        self.swap_in(saved);
        self.extra.push(built?);

        let fr = self.into_temp(
            RValue::Call {
                func: Callee::Runtime("ts_alloc"),
                args: vec![Operand::Const(Const::FrameSize(frame_idx))],
            },
            Ty::Undef,
            Repr::F64,
        );
        self.used_rt.insert("ts_alloc");
        let Some(fr_l) = fr.local() else {
            return err(self.file, c.span, "the task group frame needs a local");
        };
        self.emit(StmtKind::Assign(
            Place::Field { base: fr_l, index: 0, owner: FieldOwner::Frame(frame_idx) },
            RValue::Use(callback),
        ));
        self.used_rt.insert("ts_spawn");
        let call = self.rt_call(
            "ts_spawn",
            vec![
                Operand::Const(Const::FnRef(format!("{name}.body"))),
                fr,
                Operand::Const(Const::FnRef(format!("ts.drop.Frame.{frame_idx}"))),
                Operand::Const(Const::ElemOps(results)),
            ],
            ty.clone(),
            Repr::F64,
        );
        Ok((call, ty, repr))
    }

    /// Make the group, run the body, wait for what it started.
    ///
    /// The group is a local, so it is live across the `await` and `coro::split`
    /// spills it into the frame like anything else. That is what makes the
    /// frame's release the thing that cancels an abandoned group: a task that
    /// is never resumed still releases what it was holding.
    fn task_group_body(
        &mut self,
        name: &str,
        frame: u32,
        cb_ty: &Ty,
        elem: &Ty,
        results: &Ty,
    ) -> R<Body> {
        self.body = Body::new(format!("{name}.body"), (results.clone(), Repr::F64));
        self.body.is_async = true;
        self.body.coroutine = Some(Coroutine { frame, param_lls: vec!["ptr"], state_slot: None });
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();
        self.cleanups.clear();

        let fr = self.body.new_local(Ty::Undef, Repr::F64, Some("frame".into()));
        self.body.params.push(fr);
        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);

        let cb = self.body.new_local(cb_ty.clone(), Repr::F64, Some("body".into()));
        self.emit(StmtKind::Assign(
            Place::Local(cb),
            RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(frame) }),
        ));

        let gty = Ty::Group(Box::new(elem.clone()));
        let gnew = self.rt_call(
            "ts_group_new",
            vec![Operand::Const(Const::ElemOps(elem.clone()))],
            gty.clone(),
            Repr::F64,
        );
        let g = self.body.new_local(gty.clone(), Repr::F64, Some("group".into()));
        self.emit(StmtKind::Assign(Place::Local(g), gnew));

        // Where an exception leaving the body goes: cancel what the group
        // started, wait for it, and carry on outwards with the exception that
        // got here rather than whatever a cancelled child threw.
        let pad = self.body.new_block();
        self.body.blocks[pad as usize].catches = true;
        self.unwind.push(pad);

        let pty = Ty::Promise(Box::new(results.clone()));
        let ran = self.indirect_call(
            Callee::Closure(Operand::Copy(Place::Local(cb))),
            vec![Operand::Copy(Place::Local(g))],
            pty.clone(),
            Repr::F64,
        );
        let p = self.materialise(ran, pty, Repr::F64);
        let pr = self.elem_r(results);
        let (rv, rt, rr) = self.await_value(p, results.clone(), pr)?;
        let answer = self.materialise(rv, rt, rr);
        // Leaving the scope waits, and raises the first child that failed.
        let join = self.rt_call("ts_group_join", vec![Operand::Copy(Place::Local(g))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(join));
        self.unwind.pop();
        self.terminate(Term::Return(Some(answer)));

        self.start(pad);
        let err_ty = Ty::Class("Error".into());
        let exc = self.rt_call("ts_current_exc", vec![], err_ty.clone(), Repr::F64);
        let e = self.into_temp(exc, err_ty.clone(), Repr::F64);
        let abandon =
            self.rt_call("ts_group_abandon", vec![Operand::Copy(Place::Local(g))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(abandon));
        let unwind = self.unwind_target();
        self.terminate(Term::Throw { value: e, unwind });

        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// The conversion functions that are not attached to anything: String(x),
    /// Number(s), parseInt and friends.
    fn global_fn(
        &mut self,
        name: &str,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let Some(entry) = crate::api::find("", name) else { return Ok(None) };
        if matches!(entry.lower, crate::api::Lower::Todo) {
            return err(
                self.file,
                c.span,
                format!("`{name}` is declared but not implemented yet"),
            );
        }
        let sig = entry.sig(&Ty::Void);
        // A global whose lowering is a runtime call needs nothing from here.
        // The signature says what to coerce the arguments to and the lowering
        // says how they line up, which is how the module half has always
        // worked; without this every free function had to be a case below,
        // and the four that are, are the four whose lowering is control flow
        // rather than a call.
        if let crate::api::Lower::Rt(helper, spec) = entry.lower {
            let Some(rt) = crate::rt::find(helper) else {
                return err(self.file, c.span, format!("the runtime has no `{helper}`"));
            };
            let given = c.arguments.len();
            let supplied =
                self.args_as(c, &sig.params, &vec![Repr::F64; sig.params.len()])?;
            let args =
                self.table_args(spec, &supplied, given, None, None, c.span, name)?;
            let ret = sig.ret.clone();
            let rv = self.rt_call(rt.name, args, ret.clone(), Repr::F64);
            return Ok(Some((rv, ret, Repr::F64)));
        }
        // A local binding of the same name wins, and the caller already ruled
        // that out before reaching here.
        match name {
            "String" => {
                let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, c.span, "`String` takes one argument");
                };
                let (rv, t, r) = self.expr(e)?;
                let o = self.materialise(rv, t.clone(), r);
                let out = self.to_string_op(o, &t, r, e.span())?;
                Ok(Some((RValue::Use(out), Ty::Str, Repr::F64)))
            }
            "Number" => {
                let args = self.args_as(c, &sig.params, &[Repr::F64])?;
                let rv = self.rt_call("ts_str_to_num", args, ty.clone(), repr);
                Ok(Some((rv, ty, repr)))
            }
            "parseFloat" => {
                let args = self.args_as(c, &sig.params, &[Repr::F64])?;
                let rv = self.rt_call("ts_parse_float", args, ty.clone(), repr);
                Ok(Some((rv, ty, repr)))
            }
            "parseInt" => {
                let args = self.args_as(c, &sig.params, &[Repr::F64, Repr::F64])?;
                // An omitted radix means "work it out", which the runtime
                // spells as zero: a leading 0x is then hexadecimal. Passing ten
                // instead would read "0x1f" as nothing at all.
                let radix = args
                    .get(1)
                    .cloned()
                    .unwrap_or(Operand::Const(Const::F64(0f64.to_bits())));
                let rv = self.rt_call(
                    "ts_parse_int",
                    vec![args[0].clone(), radix],
                    ty.clone(),
                    repr,
                );
                Ok(Some((rv, ty, repr)))
            }
            "setTimeout" | "queueMicrotask" => {
                let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, c.span, format!("`{name}` needs a callback"));
                };
                let (crv, ct, cr) = self.expr(e)?;
                let cb = self.materialise(crv, ct, cr);
                let ms = match c.arguments.get(1).and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let (rv, t, r) = self.expr_as(e, &Ty::Num, Repr::F64)?;
                        self.materialise(rv, t, r)
                    }
                    None => Operand::Const(Const::F64(0f64.to_bits())),
                };
                let rv = self.rt_call("ts_set_timeout", vec![cb, ms], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                Ok(Some((
                    RValue::Use(Operand::Const(Const::Undef)),
                    Ty::Void,
                    Repr::Int,
                )))
            }
            "isNaN" | "isFinite" => {
                let args = self.args_as(c, &sig.params, &[Repr::F64])?;
                let v = args[0].clone();
                if name == "isNaN" {
                    return Ok(Some((
                        RValue::Binary(BinOp::Ne, v.clone(), v),
                        Ty::Bool,
                        Repr::Int,
                    )));
                }
                let abs = self.into_temp(
                    RValue::Call {
                        func: Callee::Intrinsic("llvm.fabs.f64".into(), "double"),
                        args: vec![v],
                    },
                    Ty::Num,
                    Repr::F64,
                );
                let inf = Operand::Const(Const::F64(f64::INFINITY.to_bits()));
                Ok(Some((RValue::Binary(BinOp::Lt, abs, inf), Ty::Bool, Repr::Int)))
            }
            _ => Ok(None),
        }
    }

    /// A call into one of the `node:` modules. The table in `modules.rs` says
    /// which helper it becomes and how the arguments line up, so nothing about
    /// the shape of a built-in is written down twice.
    fn tagged(&mut self, t: &'a TaggedTemplateExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let Expression::Identifier(id) = &t.tag else {
            return err(self.file, t.span, "a template tag has to be a named function");
        };
        let Some(sig) = self.fn_sig(id.name.as_str()).cloned() else {
            return err(self.file, t.span, format!("`{}` is not a function", id.name));
        };
        let mut items = Vec::new();
        for q in &t.quasi.quasis {
            let text = match &q.value.cooked {
                Some(c) => c.as_str().to_string(),
                None => {
                    return err(self.file, t.span, "this template has an escape with no cooked form")
                }
            };
            let i = self.intern(&text);
            items.push(Operand::Const(Const::Str(i)));
        }
        let arr_ty = Ty::Array(Box::new(Ty::Str));
        let strings = self.into_temp(
            RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items },
            arr_ty,
            Repr::F64,
        );
        let mut args = vec![strings];

        let fixed = if sig.rest { sig.params.len() - 1 } else { sig.params.len() };
        let rest_elem = match sig.params.last() {
            Some(Ty::Array(e)) if sig.rest => Some((**e).clone()),
            _ => None,
        };
        let mut packed = Vec::new();
        for (i, e) in t.quasi.expressions.iter().enumerate() {
            let slot = i + 1;
            if slot < fixed {
                let want = sig.params[slot].clone();
                let wr = sig.param_repr.get(slot).copied().unwrap_or(Repr::F64);
                let (rv, ty, r) = self.expr_as(e, &want, wr)?;
                args.push(self.materialise(rv, ty, r));
            } else {
                let Some(want) = rest_elem.clone() else {
                    return err(self.file, t.span, "this template has more values than the tag takes");
                };
                let er = self.elem_r(&want);
                let (rv, ty, r) = self.elem_as(e, &want, er)?;
                packed.push(self.materialise(rv, ty, r));
            }
        }
        if let Some(elem) = rest_elem {
            let elem_repr = self.elem_r(&elem);
            let arr_ty = Ty::Array(Box::new(elem.clone()));
            let rest = self.into_temp(
                RValue::Array { elem, elem_repr, items: packed },
                arr_ty,
                Repr::F64,
            );
            args.push(rest);
        }
        let node = t.node_id();
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        let rv = self.user_call(sig.ll_name.clone(), args, ty.clone(), repr);
        Ok((rv, ty, repr))
    }

    /// A call to a top-level function: arguments coerced to the
    /// representation it was compiled with, and the count appended when it has
    /// defaults for the callee to fill in.
    fn call_free(
        &mut self,
        sig: &FnSig,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let mut args = self.args_for(c, sig)?;
        if !sig.rest && sig.params.len() > sig.min_args {
            let given = c.arguments.len();
            for (t, r) in sig.params.iter().zip(&sig.param_repr).skip(given) {
                args.push(zero_of(t, *r));
            }
            args.push(Operand::Const(Const::Int(given as i64)));
        }
        // An async generator is the exception: what the call answers with is
        // the state machine, not a promise of the body's return type, and the
        // analysis already recorded that.
        let ret = if sig.is_async && !sig.is_generator {
            Ty::Promise(Box::new(sig.ret.clone()))
        } else {
            ty
        };
        let rv = self.user_call(sig.ll_name.clone(), args, ret.clone(), repr);
        Ok((rv, ret, repr))
    }

    /// A named function used as a value. A closure's ABI takes an environment
    /// pointer and passes every number as a double, which a function with
    /// integer parameters does not, so it is reached through a thunk rather
    /// than directly.
    fn fn_as_value(&mut self, key: &str, sig: &FnSig) -> (RValue, Ty, Repr) {
        self.fn_thunks.insert(key.to_string());
        let ty = Ty::Fn(Box::new(crate::ty::FnTy {
            params: sig.params.clone(),
            ret: sig.ret.clone(),
        }));
        (
            RValue::Closure { func: format!("ts.{key}.thunk"), env: Vec::new(), env_shape: 0 },
            ty,
            Repr::F64,
        )
    }

    fn module_call(
        &mut self,
        dep: Dep,
        member: &str,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let module = match dep {
            Dep::Builtin(m) => m,
            // A namespace import of a source file is resolved at compile time,
            // so `m.parse(s)` is the same direct call `parse(s)` would be.
            Dep::File(f) => {
                let e = self.a.exports[f as usize].get(member).cloned().unwrap_or_default();
                let Some(k) = e.func else {
                    return err(
                        self.file,
                        c.span,
                        format!("`{member}` is not a function exported by that module"),
                    );
                };
                let sig = self.a.fns[&k].clone();
                return self.call_free(&sig, c, ty, repr);
            }
        };
        let Some(m) = crate::api::find(module, member) else {
            return err(self.file, 
                c.span,
                format!("`{module}.{member}` is not supported yet in the MIR builder"),
            );
        };
        // `node:console` is the same object as the global, so an import of it
        // runs the same code rather than a second dispatch beside it.
        if module == "console" {
            return self.console_member(member, c, c.span);
        }
        // `util.format` and `util.inspect` want the arguments unevaluated: the
        // format string is read at compile time and the walk over a value is
        // emitted from its type, so neither can take them already materialised.
        if module == "util" && matches!(member, "format" | "inspect") {
            return self.util_text(member, c);
        }
        let sig = m.sig(&Ty::Void);
        let ret = sig.ret.clone();
        // A runtime helper hands every number back as a double.
        let ret_repr = Repr::F64;
        let given = c.arguments.len();
        let supplied = self.args_as(c, &sig.params, &vec![Repr::F64; sig.params.len()])?;

        match m.lower {
            crate::api::Lower::Rt(name, spec) => {
                let Some(rt) = crate::rt::find(name) else {
                    return err(self.file, c.span, format!("the runtime has no `{name}`"));
                };
                let what = format!("{module}.{member}");
                let args =
                    self.table_args(spec, &supplied, given, None, None, c.span, &what)?;
                let rv = self.rt_call(rt.name, args, ret.clone(), ret_repr);
                Ok((rv, ret, ret_repr))
            }
            crate::api::Lower::Value(name) => {
                let Some(rt) = crate::rt::find(name) else {
                    return err(self.file, c.span, format!("the runtime has no `{name}`"));
                };
                let rv = self.rt_call(rt.name, vec![], ret.clone(), ret_repr);
                Ok((rv, ret, ret_repr))
            }
            crate::api::Lower::Custom => {
                self.module_custom(module, member, supplied, ret, ret_repr, c.span)
            }
            crate::api::Lower::Intrinsic(name) => {
                let args = self.args_as(c, &sig.params, &vec![Repr::F64; sig.params.len()])?;
                let call = RValue::Call {
                    func: Callee::Intrinsic(format!("llvm.{name}.f64"), "double"),
                    args,
                };
                Ok(self.convert(call, Ty::Num, Repr::F64, &ret, ret_repr))
            }
            crate::api::Lower::Todo => err(
                self.file,
                c.span,
                format!("`{module}.{member}` is declared but not implemented yet"),
            ),
        }
    }

    /// The arguments a table entry hands its helper.
    ///
    /// Shared by the module half and the method half, which differ only in
    /// whether there is a receiver: `Recv` and the two length forms are what a
    /// method needs and a module function never asks for.
    fn table_args(
        &mut self,
        spec: &[crate::api::Arg],
        supplied: &[Operand],
        given: usize,
        recv: Option<&Operand>,
        recv_ty: Option<&Ty>,
        span: Span,
        what: &str,
    ) -> R<Vec<Operand>> {
        let mut out = Vec::new();
        for a in spec {
            out.push(match a {
                crate::api::Arg::At(i) => match supplied.get(*i) {
                    Some(o) => o.clone(),
                    None => {
                        return err(self.file, span, format!("`{what}` needs {} arguments", i + 1))
                    }
                },
                crate::api::Arg::AtOr(i, lit) => match supplied.get(*i) {
                    Some(o) => o.clone(),
                    None => Operand::Const(self.lit(*lit)),
                },
                crate::api::Arg::Const(lit) => Operand::Const(self.lit(*lit)),
                crate::api::Arg::Given => Operand::Const(Const::Int(given as i64)),
                // A variadic helper takes the lot as an array, which is the
                // one thing every one of them wants and none of them should
                // spell out at its call site.
                crate::api::Arg::RestFrom(i) => {
                    let items: Vec<Operand> = supplied.iter().skip(*i).cloned().collect();
                    self.into_temp(
                        RValue::Array { elem: Ty::Num, elem_repr: Repr::F64, items },
                        Ty::Array(Box::new(Ty::Num)),
                        Repr::F64,
                    )
                }
                crate::api::Arg::Have(i) => Operand::Const(Const::Bool(*i < given)),
                crate::api::Arg::Recv => {
                    let Some(o) = recv else {
                        return err(self.file, span, format!("`{what}` has no receiver"));
                    };
                    // A pointer receiver arrives as one. A `number` may be held
                    // as an integer, and every helper takes it as a double, so
                    // the widening happens here rather than in each entry.
                    match recv_ty {
                        Some(Ty::Num) => {
                            let r = self.operand_repr(o);
                            self.coerce(o.clone(), Ty::Num, r, Repr::F64)
                        }
                        _ => o.clone(),
                    }
                }
                crate::api::Arg::RecvLen | crate::api::Arg::AtOrLen(_) => {
                    if let crate::api::Arg::AtOrLen(i) = a {
                        if let Some(o) = supplied.get(*i) {
                            out.push(o.clone());
                            continue;
                        }
                    }
                    let Some(o) = recv else {
                        return err(self.file, span, format!("`{what}` has no receiver"));
                    };
                    self.into_temp(RValue::Len(o.clone()), Ty::Num, Repr::Int)
                }
            });
        }
        Ok(out)
    }

    /// A method the table declares, lowered the way a module member is.
    fn table_method(
        &mut self,
        m: &'static crate::api::Member,
        recv: Operand,
        recv_ty: &Ty,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let sig = m.sig(recv_ty);
        let given = c.arguments.len();
        let supplied = self.args_as(c, &sig.params, &vec![Repr::F64; sig.params.len()])?;
        let what = format!("{}.{}", m.surface, m.name);
        match m.lower {
            crate::api::Lower::Rt(name, spec) => {
                let Some(rt) = crate::rt::find(name) else {
                    return err(self.file, span, format!("the runtime has no `{name}`"));
                };
                let args = self.table_args(
                    spec,
                    &supplied,
                    given,
                    Some(&recv),
                    Some(recv_ty),
                    span,
                    &what,
                )?;
                // The declared return type in `rt.rs` is the one source for how
                // the answer is held, so a helper answering an integer is not
                // widened and narrowed again on the way out.
                let out_repr = if rt.ret == "i64" { Repr::Int } else { Repr::F64 };
                let out = sig.ret.clone();
                let rv = self.rt_call(rt.name, args, out.clone(), out_repr);
                Ok(self.convert(rv, out, out_repr, &ty, repr))
            }
            crate::api::Lower::Intrinsic(name) => {
                let args = self.args_as(c, &sig.params, &vec![Repr::F64; sig.params.len()])?;
                let call = RValue::Call {
                    func: Callee::Intrinsic(format!("llvm.{name}.f64"), "double"),
                    args,
                };
                let out = sig.ret.clone();
                Ok(self.convert(call, out, Repr::F64, &ty, repr))
            }
            crate::api::Lower::Todo => err(
                self.file,
                span,
                format!("`{what}` is declared but not implemented yet"),
            ),
            _ => err(self.file, span, format!("`{what}` needs a lowering the table cannot spell")),
        }
    }

    /// The few members whose lowering is not a call with rearranged arguments.
    fn module_custom(
        &mut self,
        module: &str,
        member: &str,
        args: Vec<Operand>,
        ret: Ty,
        ret_repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        match (module, member) {
            // path.join takes any number of segments, so they are packed into
            // an array the runtime walks.
            ("path", "join") | ("path", "resolve") => {
                let arr = self.into_temp(
                    RValue::Array {
                        elem: Ty::Str,
                        elem_repr: Repr::F64,
                        items: args,
                    },
                    Ty::Array(Box::new(Ty::Str)),
                    Repr::F64,
                );
                let rv = self.rt_call("ts_path_join", vec![arr], ret.clone(), ret_repr);
                Ok((rv, ret, ret_repr))
            }
            _ => err(self.file, 
                span,
                format!("`{module}.{member}` is not supported yet in the MIR builder"),
            ),
        }
    }

    /// A boolean field of an options object written out at the call site.
    ///
    /// Every one of these in the standard is a small record of flags, and the
    /// call always writes it as a literal, so reading it here rather than
    /// building an object costs nothing at run time and hands the runtime the
    /// flags it actually wants. Anything else is refused: an options object
    /// computed elsewhere would have to be laid out and read at run time, and
    /// silently ignoring it is how a `fatal` decoder stops being fatal.
    /// `{ status, headers }` at the call site, applied to the response.
    ///
    /// The names were read by `infer.rs` and are read again here rather than
    /// carried, because the two halves of a member are meant to be able to
    /// disagree about nothing: what this walks is the same literal. The values
    /// are ordinary expressions, so a status computed at run time works and a
    /// misspelled option still cannot.
    fn response_init(&mut self, res: &Operand, init: &'a Expression<'a>) -> R<()> {
        let Expression::ObjectExpression(o) = init else { return Ok(()) };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            let Some(name) = p.key.static_name() else { continue };
            match name.as_ref() {
                "status" => {
                    let (rv, ty, repr) = self.expr(&p.value)?;
                    let v = self.convert(rv, ty, repr, &Ty::Num, Repr::F64);
                    let v = self.materialise(v.0, Ty::Num, Repr::F64);
                    let call =
                        self.rt_call("ts_msg_set_status", vec![res.clone(), v], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(call));
                }
                "headers" => self.response_init_headers(res, &p.value)?,
                _ => {}
            }
        }
        Ok(())
    }

    /// The header set of an init, as one `set` per name. That is the same
    /// call `response.headers.set` makes, so there is one place the ownership
    /// of a header's bytes is decided rather than two.
    fn response_init_headers(&mut self, res: &Operand, init: &'a Expression<'a>) -> R<()> {
        let Expression::ObjectExpression(o) = init else { return Ok(()) };
        if o.properties.is_empty() {
            return Ok(());
        }
        let rv = self.rt_call("ts_msg_headers", vec![res.clone()], Ty::Headers, Repr::F64);
        let hs = self.into_temp(rv, Ty::Headers, Repr::F64);
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            let Some(name) = p.key.static_name() else { continue };
            let key = Operand::Const(Const::Str(self.intern(&name)));
            let (rv, ty, repr) = self.expr(&p.value)?;
            let v = self.materialise(rv, ty, repr);
            let call = self.rt_call(
                "ts_headers_set",
                vec![hs.clone(), key, v],
                Ty::Void,
                Repr::Int,
            );
            self.emit(StmtKind::Eval(call));
        }
        Ok(())
    }

    /// A literal of callbacks at a call site, lowered to one closure per name
    /// in the order the runtime helper takes them.
    ///
    /// The names were read by `infer.rs` and are read again here rather than
    /// carried, because the two halves of a member are meant to be able to
    /// disagree about nothing: what this walks is the same literal. A field
    /// this does not have was already an error there, so it is skipped here.
    fn callback_literal(
        &mut self,
        arg: Option<&'a Argument<'a>>,
        names: &[&str],
    ) -> R<Vec<Operand>> {
        let mut parts = vec![Operand::Const(Const::Undef); names.len()];
        let Some(Expression::ObjectExpression(o)) = arg.and_then(|a| a.as_expression()) else {
            return Ok(parts);
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            let Some(name) = p.key.static_name() else { continue };
            let Some(at) = names.iter().position(|n| *n == name.as_ref()) else { continue };
            let (rv, fty, repr) = self.expr(&p.value)?;
            parts[at] = self.materialise(rv, fty, repr);
        }
        Ok(parts)
    }

    /// One number off an options literal, or zero where it was not written.
    /// The runtime is what turns zero into the standard's default of one, so
    /// there is one place that decides it rather than two.
    fn literal_num(&mut self, arg: Option<&'a Argument<'a>>, key: &str) -> R<Operand> {
        let zero = Operand::Const(Const::F64(0f64.to_bits()));
        let Some(Expression::ObjectExpression(o)) = arg.and_then(|a| a.as_expression()) else {
            return Ok(zero);
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            let Some(name) = p.key.static_name() else { continue };
            if name != key {
                continue;
            }
            let (rv, ty, repr) = self.expr(&p.value)?;
            let (rv, _, _) = self.convert(rv, ty, repr, &Ty::Num, Repr::F64);
            return Ok(self.materialise(rv, Ty::Num, Repr::F64));
        }
        Ok(zero)
    }

    /// `JSON.stringify(value, null, space)`, as the walk over the value's type.
    ///
    /// The writer is the only thing the runtime holds. Everything about what
    /// goes into it is decided here, where the layout is known, which is the
    /// whole of what the type information buys: a field name is a constant, an
    /// order is the layout's, and nothing at run time asks a value what it is.
    fn json_stringify(
        &mut self,
        c: &'a CallExpression<'a>,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, span, "`JSON.stringify` needs a value");
        };
        let (rv, vty, vrepr) = self.expr(e)?;
        let v = self.materialise(rv, vty.clone(), vrepr);
        // The spacing, which is a number or a string and goes over as both so
        // the runtime needs no tag for which it was.
        let (num, text) = match c.arguments.get(2).and_then(|a| a.as_expression()) {
            Some(sp) => {
                let (srv, sty, srepr) = self.expr(sp)?;
                let s = self.materialise(srv, sty.clone(), srepr);
                match sty.inner() {
                    Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                        (Operand::Const(Const::F64(0f64.to_bits())), s)
                    }
                    _ => {
                        let n = self.coerce(s, Ty::Num, srepr, Repr::F64);
                        (n, Operand::Const(Const::Undef))
                    }
                }
            }
            None => (
                Operand::Const(Const::F64(0f64.to_bits())),
                Operand::Const(Const::Undef),
            ),
        };
        // Which of the two strategies the walk uses. Indentation is what makes
        // a separator depend on the run, so a call that cannot indent has one
        // the compiler can write down: see `ts_json_lit_key` in `json.c`. A
        // spacing argument the checker did not settle keeps the dynamic path.
        let compact = match c.arguments.get(2).and_then(|a| a.as_expression()) {
            None => true,
            Some(sp) => matches!(
                self.a.ty.get(&sp.node_id()),
                Some(Ty::Undef | Ty::Null)
            ) || matches!(sp, Expression::NumericLiteral(n) if n.value < 1.0),
        };
        let w = self.rt_call("ts_json_begin", vec![num, text], Ty::Undef, Repr::F64);
        let w = self.into_temp(w, Ty::Undef, Repr::F64);
        let outer = std::mem::replace(&mut self.json_compact, compact);
        let written = self.json_write(&w, v, &vty, vrepr, span);
        self.json_compact = outer;
        written?;
        let out = self.rt_call("ts_json_end", vec![w], Ty::Str, Repr::F64);
        Ok((out, Ty::Str, Repr::F64))
    }

    /// One value, in whatever shape its type says.
    fn json_write(
        &mut self,
        w: &Operand,
        v: Operand,
        ty: &Ty,
        repr: Repr,
        span: Span,
    ) -> R<()> {
        // Nullish is one answer whichever of the two it is: JSON writes `null`
        // for both in a value position, and the difference only matters for a
        // property, where `undefined` is what makes the name disappear.
        if let Ty::Opt(inner, _) = ty {
            let nullish = self.json_is_nullish(&v);
            let (as_null, as_value, after) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: nullish, then: as_null, else_: as_value });
            self.start(as_null);
            let call = self.rt_call("ts_json_null", vec![w.clone()], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Goto(after));
            self.start(as_value);
            let inner = (**inner).clone();
            // A number or a boolean under an option is a box rather than the
            // value, so the branch that has one reads through it.
            let held = if inner.is_ptr() {
                v
            } else {
                self.into_temp(RValue::Unbox(v), inner.clone(), Repr::F64)
            };
            self.json_write(w, held, &inner, Repr::F64, span)?;
            self.terminate(Term::Goto(after));
            self.start(after);
            return Ok(());
        }
        let call = match ty {
            Ty::Num => {
                let d = self.coerce(v, Ty::Num, repr, Repr::F64);
                self.rt_call("ts_json_num", vec![w.clone(), d], Ty::Void, Repr::Int)
            }
            Ty::Bool => self.rt_call("ts_json_bool", vec![w.clone(), v], Ty::Void, Repr::Int),
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                self.rt_call("ts_json_str", vec![w.clone(), v], Ty::Void, Repr::Int)
            }
            Ty::Null => self.rt_call("ts_json_null", vec![w.clone()], Ty::Void, Repr::Int),
            // An array of scalars goes over whole: the runtime writes the
            // open, every element and the close with one reservation, which is
            // what knowing the element type is worth.
            Ty::Array(elem) => {
                let whole = match elem.as_ref() {
                    Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Some("ts_json_arr_str"),
                    Ty::Num => Some(if self.elem_r(elem) == Repr::Int {
                        "ts_json_arr_i64"
                    } else {
                        "ts_json_arr_f64"
                    }),
                    _ => None,
                };
                if let Some(helper) = whole {
                    let call =
                        self.rt_call(helper, vec![w.clone(), v], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(call));
                    return Ok(());
                }
                return self.json_list(w, v, elem, false, span);
            }
            // An object with the indices as names, which surprises people and
            // is what both engines print.
            Ty::TypedArray(_) => return self.json_list(w, v, &Ty::Num, true, span),
            Ty::Tuple(items) => {
                let items = items.clone();
                let Some(&shape) = self.a.tuple_shape.get(&items) else {
                    return err(self.file, span, "this tuple type has no layout");
                };
                let Some(base) = v.local() else {
                    return err(self.file, span, "writing this tuple is not supported yet in the MIR builder");
                };
                let open =
                    self.rt_call("ts_json_arr_open", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(open));
                for (i, it) in items.iter().enumerate() {
                    let load = RValue::Load(Place::Field {
                        base,
                        index: i as u32,
                        owner: FieldOwner::Tuple(shape),
                    });
                    let f = self.borrow_temp(load, it.clone(), Repr::F64, base);
                    self.json_write(w, f, it, Repr::F64, span)?;
                }
                self.rt_call("ts_json_arr_close", vec![w.clone()], Ty::Void, Repr::Int)
            }
            // The order is the one the literal was written in rather than the
            // one the layout holds. Those differ because a layout is shared
            // between every spelling of the same fields, and JSON key order is
            // observable, so `sh.keys` is what this reads and a layout written
            // two ways is refused by name.
            Ty::Shape(idx) => {
                let Some(sh) = self.a.shapes.get(*idx as usize).cloned() else {
                    return err(self.file, span, "unknown object layout");
                };
                let Some(base) = v.local() else {
                    return err(self.file, span, "writing this object is not supported yet in the MIR builder");
                };
                let open =
                    self.rt_call("ts_json_obj_open", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(open));
                // A property can say what it owes in front of its name only
                // while every property before it is certain to have been
                // written. The first optional one ends that, because whether
                // the next is the first in the object then depends on the run.
                let mut lead = self.json_compact.then_some("");
                for name in json_key_order(&sh) {
                    let Some(i) = sh.fields.iter().position(|f| f.name == name) else { continue };
                    let f = sh.fields[i].clone();
                    let skips = f.ty.nullish().is_some_and(|n| n.undef);
                    self.json_field(w, base, i as u32, FieldOwner::Shape(*idx), &f, lead, span)?;
                    lead = if skips { None } else { lead.map(|_| ",") };
                }
                self.rt_call("ts_json_obj_close", vec![w.clone()], Ty::Void, Repr::Int)
            }
            // A class declares its properties once and in one order, and a
            // base's come first because that is the order the constructors
            // assign them in. A `#private` field is not a property, so nothing
            // writes it.
            Ty::Class(cname) => {
                let Some(ci) = self.a.classes.get(cname).cloned() else {
                    return err(self.file, span, format!("unknown class `{cname}`"));
                };
                let Some(base) = v.local() else {
                    return err(self.file, span, "writing this object is not supported yet in the MIR builder");
                };
                let open =
                    self.rt_call("ts_json_obj_open", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(open));
                let mut lead = self.json_compact.then_some("");
                for (i, f) in ci.fields.iter().enumerate() {
                    if f.name.starts_with('#') {
                        continue;
                    }
                    let f = f.clone();
                    let skips = f.ty.nullish().is_some_and(|n| n.undef);
                    self.json_field(
                        w,
                        base,
                        i as u32,
                        FieldOwner::Class(cname.clone()),
                        &f,
                        lead,
                        span,
                    )?;
                    lead = if skips { None } else { lead.map(|_| ",") };
                }
                self.rt_call("ts_json_obj_close", vec![w.clone()], Ty::Void, Repr::Int)
            }
            other => {
                return err(
                    self.file,
                    span,
                    format!("writing a {other} as JSON is not supported yet in the MIR builder"),
                )
            }
        };
        self.emit(StmtKind::Eval(call));
        Ok(())
    }

    /// A value the walk only reads.
    ///
    /// Nothing in the walk keeps a reference past the call it hands one to,
    /// and nothing in it can mutate the object a value came out of: the calls
    /// are all `ts_json_*` and a replacer, which is the only way a program's
    /// own code could run in the middle, is refused. So counting these is an
    /// increment and a release per value that buys nothing, and on a list of
    /// rows it was four of them per row.
    ///
    /// `rc.rs` elides the same thing for a straight run with no call in it,
    /// which this is the opposite of. What makes it sound here is that the
    /// walk is emitted rather than written: the container is a local that
    /// outlives every use of what came out of it, and this is the code that
    /// knows so.
    fn borrow_temp(&mut self, rv: RValue, ty: Ty, repr: Repr, from: LocalId) -> Operand {
        let o = self.into_temp(rv, ty, repr);
        if let Some(l) = o.local() {
            self.body.locals[l as usize].borrowed = true;
            self.body.locals[l as usize].borrows = Some(from);
        }
        o
    }

    /// Whether a value is `null` or `undefined`, which JSON does not tell
    /// apart in a value position.
    fn json_is_nullish(&mut self, v: &Operand) -> Operand {
        let a = self.into_temp(
            RValue::Binary(BinOp::Eq, v.clone(), Operand::Const(Const::Undef)),
            Ty::Bool,
            Repr::Int,
        );
        let b = self.into_temp(
            RValue::Binary(BinOp::Eq, v.clone(), Operand::Const(Const::Null)),
            Ty::Bool,
            Repr::Int,
        );
        self.into_temp(RValue::Binary(BinOp::BitOr, a, b), Ty::Bool, Repr::Int)
    }

    /// One property of a layout. A field holding `undefined` takes its name
    /// with it, which is the one place the two nullish values differ.
    fn json_field(
        &mut self,
        w: &Operand,
        base: LocalId,
        index: u32,
        owner: FieldOwner,
        f: &crate::infer::Field,
        // What this property owes in front of its name, where that is known
        // here: `None` leaves the writer to work it out. An optional field
        // that might not be written is what makes the fields after it unable
        // to say whether they are the first, so they go back to asking.
        lead: Option<&str>,
        span: Span,
    ) -> R<()> {
        let load = RValue::Load(Place::Field { base, index, owner });
        let v = self.borrow_temp(load, f.ty.clone(), f.repr, base);
        let skips = f.ty.nullish().is_some_and(|n| n.undef);
        let after = if skips {
            let missing = self.into_temp(
                RValue::Binary(BinOp::Eq, v.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let (skip, write) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: missing, then: skip, else_: write });
            self.start(write);
            Some(skip)
        } else {
            None
        };
        // Quoted and escaped here rather than at run time. A layout's names
        // are constants the compiler wrote, so the escape scan over `"id"` on
        // every object of every document is work that never has to happen.
        //
        // Where the separator is known too, the whole of the punctuation is
        // one literal and the writer decides nothing about it.
        let name = match lead {
            Some(sep) => self.intern(&format!("{sep}{}:", json_quoted(&f.name))),
            None => self.intern(&json_quoted(&f.name)),
        };
        let key = Operand::Const(Const::Str(name));
        // A name and a scalar go over together. That is most of a document and
        // it is the one thing the runtime cannot work out for itself: it sees
        // one call where it used to see two, each computing a separator and
        // reserving room for one property.
        let flat = lead.is_some();
        let together = match &f.ty {
            Ty::Num => Some(if flat { "ts_json_lit_num" } else { "ts_json_field_num" }),
            Ty::Bool => Some(if flat { "ts_json_lit_bool" } else { "ts_json_field_bool" }),
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                Some(if flat { "ts_json_lit_str" } else { "ts_json_field_str" })
            }
            _ => None,
        };
        if let Some(helper) = together {
            let value = if f.ty == Ty::Num {
                self.coerce(v, Ty::Num, f.repr, Repr::F64)
            } else {
                v
            };
            let call = self.rt_call(helper, vec![w.clone(), key, value], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
        } else {
            let helper = if flat { "ts_json_lit_key" } else { "ts_json_key" };
            let call = self.rt_call(helper, vec![w.clone(), key], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.json_write(w, v, &f.ty, f.repr, span)?;
        }
        if let Some(skip) = after {
            self.terminate(Term::Goto(skip));
            self.start(skip);
        }
        Ok(())
    }

    /// Every element of an array, as a list or as an object keyed by index.
    fn json_list(
        &mut self,
        w: &Operand,
        v: Operand,
        elem: &Ty,
        keyed: bool,
        span: Span,
    ) -> R<()> {
        let Some(base) = v.local() else {
            return err(self.file, span, "writing this array is not supported yet in the MIR builder");
        };
        let open = if keyed { "ts_json_obj_open" } else { "ts_json_arr_open" };
        let call = self.rt_call(open, vec![w.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));

        let len = self.into_temp(RValue::Len(v.clone()), Ty::Num, Repr::Int);
        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        let (head, body_b, exit) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::Goto(head));
        self.start(head);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });
        self.start(body_b);
        if keyed {
            let at = self.coerce(
                Operand::Copy(Place::Local(idx)),
                Ty::Num,
                Repr::Int,
                Repr::F64,
            );
            let key = self.rt_call("ts_json_index", vec![w.clone(), at], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(key));
        }
        let er = self.elem_r(elem);
        let load = RValue::Load(Place::Index {
            base,
            index: Box::new(Operand::Copy(Place::Local(idx))),
        });
        let item = self.borrow_temp(load, elem.clone(), er, base);
        self.json_write(w, item, elem, er, span)?;
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(idx)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));
        self.start(exit);
        let close = if keyed { "ts_json_obj_close" } else { "ts_json_arr_close" };
        let call = self.rt_call(close, vec![w.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        Ok(())
    }

    fn literal_flag(
        &mut self,
        arg: Option<&'a Expression<'a>>,
        key: &str,
        span: Span,
    ) -> R<bool> {
        let Some(e) = arg else { return Ok(false) };
        let Expression::ObjectExpression(o) = e else {
            return err(
                self.file,
                span,
                "the options have to be written out at the call here, as `{ fatal: true }`",
            );
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            let Some(name) = p.key.static_name() else { continue };
            if name != key {
                continue;
            }
            return match &p.value {
                Expression::BooleanLiteral(b) => Ok(b.value),
                _ => err(
                    self.file,
                    span,
                    format!("`{key}` has to be written as `true` or `false` here"),
                ),
            };
        }
        Ok(false)
    }

    fn lit(&mut self, l: crate::api::Lit) -> Const {
        match l {
            crate::api::Lit::Int(i) => Const::Int(i),
            crate::api::Lit::F64(f) => Const::F64(f.to_bits()),
            crate::api::Lit::Bool(b) => Const::Bool(b),
            crate::api::Lit::Str(s) => {
                let i = self.intern(s);
                Const::Str(i)
            }
            crate::api::Lit::Undef => Const::Undef,
        }
    }

    /// Reading a property off a module, such as `process.argv`.
    fn module_property(
        &mut self,
        dep: Dep,
        name: &str,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let module = match dep {
            Dep::Builtin(m) => m,
            Dep::File(f) => {
                let e = self.a.exports[f as usize].get(name).cloned().unwrap_or_default();
                if let Some(sym) = e.var {
                    if let Some((g, ty, repr)) = self.globals.get(&sym).cloned() {
                        return Ok((RValue::Load(Place::Global(g)), ty, repr));
                    }
                    if let Some(&l) = self.vars.get(&sym) {
                        let ty = self.body.ty_of(l).clone();
                        let repr = self.body.repr_of(l);
                        let place = if self.body.locals[l as usize].boxed {
                            Place::Cell(l)
                        } else {
                            Place::Local(l)
                        };
                        return Ok((RValue::Use(Operand::Copy(place)), ty, repr));
                    }
                }
                if let Some(k) = e.func {
                    let sig = self.a.fns[&k].clone();
                    return Ok(self.fn_as_value(&k, &sig));
                }
                return err(
                    self.file,
                    span,
                    format!("`{name}` has to be imported by name to be used here"),
                );
            }
        };
        let Some(m) = crate::api::find(module, name) else {
            return err(self.file, span, format!("`{module}.{name}` is not supported yet in the MIR builder"));
        };
        let ret = (m.ret)(&Ty::Void);
        match m.lower {
            crate::api::Lower::Value(helper) => {
                let rv = self.rt_call(helper, vec![], ret.clone(), Repr::F64);
                Ok((rv, ret, Repr::F64))
            }
            // A property whose helper takes arguments, which until
            // `process.stdout` there were none of: the spec was matched
            // alongside `Value` and then thrown away, so the helper was called
            // with nothing and answered whatever was in the register.
            crate::api::Lower::Rt(helper, spec) => {
                let what = format!("{module}.{name}");
                let args = self.table_args(spec, &[], 0, None, None, span, &what)?;
                let rv = self.rt_call(helper, args, ret.clone(), Repr::F64);
                Ok((rv, ret, Repr::F64))
            }
            crate::api::Lower::Todo => err(
                self.file,
                span,
                format!("`{module}.{name}` is declared but not implemented yet"),
            ),
            crate::api::Lower::Custom | crate::api::Lower::Intrinsic(_) => {
                err(self.file, span, format!("`{module}.{name}` is not supported yet in the MIR builder"))
            }
        }
    }

    /// The module an expression names, whether through a namespace import or
    /// the bare global.
    fn module_of(&self, e: &'a Expression<'a>) -> Option<Dep> {
        let Expression::Identifier(id) = e else { return None };
        match self.sym_of_ref(id) {
            Some(sym) => self.a.namespaces.get(&sym).copied(),
            None => crate::api::normalise(id.name.as_str()).map(Dep::Builtin),
        }
    }

    fn console_log(&mut self, c: &'a CallExpression<'a>, to_err: bool) -> R<(RValue, Ty, Repr)> {
        let begin = if to_err { "ts_err_begin" } else { "ts_log_begin" };
        let end = if to_err { "ts_err_end" } else { "ts_log_end" };

        // A literal first argument holding placeholders is a format string, and
        // the plan for it is made here rather than at run time.
        let plan = match c.arguments.first().and_then(|a| a.as_expression()) {
            Some(Expression::StringLiteral(sl)) => {
                Self::format_plan(sl.value.as_str(), c.arguments.len() - 1)
            }
            _ => None,
        };
        if let Some((pieces, used)) = plan {
            return self.console_format(c, to_err, &pieces, used);
        }

        // Every argument is evaluated before the line is opened. That is the
        // order JavaScript uses, and it is what keeps a console.log inside an
        // argument from printing in the middle of this one.
        let mut values = Vec::new();
        for arg in &c.arguments {
            let Some(e) = arg.as_expression() else {
                return err(self.file, c.span, "spread arguments are not supported yet in the MIR builder");
            };
            let (rv, t, r) = self.expr(e)?;
            let o = self.materialise(rv, t.clone(), r);
            let seen = values.len();
            let later =
                self.rest_impure(c.arguments[seen + 1..].iter().map(|a| a.as_expression()));
            let o = self.snapshot(o, &t, r, later);
            values.push((o, t, r));
        }

        let rv = self.rt_call(begin, vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        for (o, t, r) in values {
            self.log_one(o, &t, r)?;
        }
        let rv = self.rt_call(end, vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }

    /// `Math` maps onto LLVM intrinsics, which fold at compile time for
    /// constant arguments and become a single instruction otherwise.
    /// A static surface, from the table rather than from a list beside it.
    ///
    /// `Math` used to be two lists that disagreed: `log10` was declared as an
    /// intrinsic here and refused by the checker, and `sign` was the other way
    /// round. What a member lowers to is one line in `src/api/` now, and a
    /// surface joins this by being declared rather than by growing a case.
    fn static_table_call(
        &mut self,
        c: &'a CallExpression<'a>,
        surface: &str,
        prop: &str,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(m) = crate::api::find(surface, prop) else {
            return err(self.file, c.span, format!("`{surface}.{prop}` is not supported"));
        };
        let sig = m.sig(&Ty::Void);
        // A variadic member repeats its last parameter; a fixed one takes what
        // the table says, which for `sumPrecise` is an array.
        let last = sig.params.last().cloned().unwrap_or(Ty::Num);
        let params: Vec<Ty> = if m.is_variadic {
            vec![last; c.arguments.len()]
        } else {
            sig.params.clone()
        };
        let reprs = vec![Repr::F64; params.len()];
        let args = self.args_as(c, &params, &reprs)?;
        let given = c.arguments.len();

        match m.lower {
            crate::api::Lower::Intrinsic(name) => Ok(self.convert(
                RValue::Call {
                    func: Callee::Intrinsic(format!("llvm.{name}.f64"), "double"),
                    args,
                },
                Ty::Num,
                Repr::F64,
                &ty,
                repr,
            )),
            crate::api::Lower::Rt(name, spec) => {
                let Some(rt) = crate::rt::find(name) else {
                    return err(self.file, c.span, format!("the runtime has no `{name}`"));
                };
                let what = format!("{surface}.{prop}");
                let args =
                    self.table_args(spec, &args, given, None, None, c.span, &what)?;
                let ret = sig.ret.clone();
                let rv = self.rt_call(rt.name, args, ret.clone(), Repr::F64);
                Ok(self.convert(rv, ret, Repr::F64, &ty, repr))
            }
            crate::api::Lower::Custom => self.math_custom(c, prop, args, ty, repr),
            crate::api::Lower::Value(_) | crate::api::Lower::Todo => err(
                self.file,
                c.span,
                format!("`{surface}.{prop}` is declared and not built yet"),
            ),
        }
    }

    /// The members whose lowering is not a call: an ordering, a fold, or
    /// arithmetic that would be wrong as one.
    fn math_custom(
        &mut self,
        c: &'a CallExpression<'a>,
        prop: &str,
        args: Vec<Operand>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let f64c = |v: f64| Operand::Const(Const::F64(v.to_bits()));
        match prop {
            // `llvm.minimum` and `llvm.maximum` are IEEE 754-2019's, which is
            // what JavaScript asks for: a NaN operand wins, and -0 is below
            // +0. `minnum` and `maxnum`, which were here, do neither, so
            // `Math.min(0, -0)` answered +0 where node answers -0.
            "min" | "max" => {
                let intr = if prop == "min" { "minimum" } else { "maximum" };
                let empty = if prop == "min" { f64::INFINITY } else { f64::NEG_INFINITY };
                let mut it = args.into_iter();
                let Some(first) = it.next() else {
                    return Ok(self.convert(
                        RValue::Use(f64c(empty)),
                        Ty::Num,
                        Repr::F64,
                        &ty,
                        repr,
                    ));
                };
                let mut acc = first;
                for next in it {
                    acc = self.into_temp(
                        RValue::Call {
                            func: Callee::Intrinsic(format!("llvm.{intr}.f64"), "double"),
                            args: vec![acc, next],
                        },
                        Ty::Num,
                        Repr::F64,
                    );
                }
                Ok(self.convert(RValue::Use(acc), Ty::Num, Repr::F64, &ty, repr))
            }
            // node does not call anything for a squaring: `Math.pow(x, 2)` is
            // lowered to `x * x`, and for a value like 24.000000000000004 that
            // is a different answer from this machine's `pow`. Every other
            // exponent agreed with node over three hundred values, so the
            // intrinsic stands for them.
            "pow" => {
                if args.len() != 2 {
                    return err(self.file, c.span, "`Math.pow` takes two arguments");
                }
                let squares = matches!(
                    c.arguments.get(1).and_then(|a| a.as_expression()),
                    Some(Expression::NumericLiteral(n)) if n.value == 2.0
                );
                let call = if squares {
                    RValue::Binary(BinOp::Mul, args[0].clone(), args[0].clone())
                } else {
                    RValue::Call {
                        func: Callee::Intrinsic("llvm.pow.f64".into(), "double"),
                        args,
                    }
                };
                Ok(self.convert(call, Ty::Num, Repr::F64, &ty, repr))
            }
            // The arity decides the answer and not only the work: V8 has one
            // reduction for up to three arguments and a compensated sum for
            // more, and the two do not agree to the last bit.
            "hypot" => {
                let rv = match args.len() {
                    0 => RValue::Use(f64c(0.0)),
                    1 => RValue::Call {
                        func: Callee::Intrinsic("llvm.fabs.f64".into(), "double"),
                        args,
                    },
                    2 => self.rt_call("ts_math_hypot2", args, Ty::Num, Repr::F64),
                    3 => self.rt_call("ts_math_hypot3", args, Ty::Num, Repr::F64),
                    _ => {
                        let arr = self.into_temp(
                            RValue::Array {
                                elem: Ty::Num,
                                elem_repr: Repr::F64,
                                items: args,
                            },
                            Ty::Array(Box::new(Ty::Num)),
                            Repr::F64,
                        );
                        self.rt_call("ts_math_hypot", vec![arr], Ty::Num, Repr::F64)
                    }
                };
                Ok(self.convert(rv, Ty::Num, Repr::F64, &ty, repr))
            }
            // NaN and both zeros answer themselves, so the sign of the result
            // is the sign of the argument and only the magnitude changes.
            "sign" => {
                if args.len() != 1 {
                    return err(self.file, c.span, "`Math.sign` takes one argument");
                }
                let x = args[0].clone();
                let one = self.into_temp(
                    RValue::Call {
                        func: Callee::Intrinsic("llvm.copysign.f64".into(), "double"),
                        args: vec![f64c(1.0), x.clone()],
                    },
                    Ty::Num,
                    Repr::F64,
                );
                // `x != x` is NaN and `x == 0` is either zero; both keep `x`.
                let is_nan = self.into_temp(
                    RValue::Binary(BinOp::Ne, x.clone(), x.clone()),
                    Ty::Bool,
                    Repr::Int,
                );
                let is_zero = self.into_temp(
                    RValue::Binary(BinOp::Eq, x.clone(), f64c(0.0)),
                    Ty::Bool,
                    Repr::Int,
                );
                let keep = self.into_temp(
                    RValue::Binary(BinOp::BitOr, is_nan, is_zero),
                    Ty::Bool,
                    Repr::Int,
                );
                let out = self.temp(Ty::Num, Repr::F64);
                let (as_is, scaled, join) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::If { cond: keep, then: as_is, else_: scaled });
                self.start(as_is);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(x)));
                self.terminate(Term::Goto(join));
                self.start(scaled);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(one)));
                self.terminate(Term::Goto(join));
                self.start(join);
                Ok(self.convert(
                    RValue::Use(Operand::Copy(Place::Local(out))),
                    Ty::Num,
                    Repr::F64,
                    &ty,
                    repr,
                ))
            }
            // A 32-bit multiply, which is a truncate, a multiply and a sign
            // extension rather than anything floating point.
            "imul" => {
                if args.len() != 2 {
                    return err(self.file, c.span, "`Math.imul` takes two arguments");
                }
                let a = self.coerce(args[0].clone(), Ty::Num, Repr::F64, Repr::Int);
                let b = self.coerce(args[1].clone(), Ty::Num, Repr::F64, Repr::Int);
                let prod = self.into_temp(RValue::Binary(BinOp::Mul, a, b), Ty::Num, Repr::Int);
                let wrapped =
                    self.into_temp(RValue::Unary(UnOp::Trunc32, prod), Ty::Num, Repr::Int);
                Ok(self.convert(RValue::Use(wrapped), Ty::Num, Repr::Int, &ty, repr))
            }
            "random" => {
                let rv = self.rt_call("ts_math_random", vec![], Ty::Num, Repr::F64);
                Ok(self.convert(rv, Ty::Num, Repr::F64, &ty, repr))
            }
            _ => err(self.file, c.span, format!("`Math.{prop}` is declared and not built yet")),
        }
    }

    /// Print one value by what it is. An option is a branch: undefined and
    /// null print as themselves, and anything else is read out of the option
    /// first, which for a number means reading the box.
    fn log_one(&mut self, o: Operand, ty: &Ty, repr: Repr) -> R<()> {
        if *ty == Ty::Undef {
            return self.log_word("undefined");
        }
        if *ty == Ty::Null {
            return self.log_word("null");
        }
        if let Ty::Opt(inner, n) = ty {
            let inner = (**inner).clone();
            let done = self.fresh();
            let present = self.fresh();

            if n.undef {
                let is_undef = self.into_temp(
                    RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                let undef_b = self.fresh();
                let next = self.fresh();
                self.terminate(Term::If { cond: is_undef, then: undef_b, else_: next });
                self.start(undef_b);
                self.log_word("undefined")?;
                self.terminate(Term::Goto(done));
                self.start(next);
            }
            if n.null {
                let is_null = self.into_temp(
                    RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Null)),
                    Ty::Bool,
                    Repr::Int,
                );
                let null_b = self.fresh();
                self.terminate(Term::If { cond: is_null, then: null_b, else_: present });
                self.start(null_b);
                self.log_word("null")?;
                self.terminate(Term::Goto(done));
            } else {
                self.terminate(Term::Goto(present));
            }

            self.start(present);
            let (urv, ut, ur) =
                self.convert(RValue::Use(o), ty.clone(), repr, &inner, Repr::F64);
            let uo = self.materialise(urv, ut.clone(), ur);
            self.log_one(uo, &ut, ur)?;
            self.terminate(Term::Goto(done));

            self.start(done);
            return Ok(());
        }
        // A composite goes through the formatter, which measures the widths
        // and decides the line breaks, and comes back as one string. A string
        // at the top level is written raw; the same string inside a container
        // is quoted, which is the one place the two disagree.
        if !Self::is_scalar_log(ty) {
            self.ins_one(o, ty, repr, 0)?;
            let built = self.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
            let sv = self.materialise(built, Ty::Str, Repr::F64);
            let rv = self.rt_call("ts_log_str", vec![sv], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            return Ok(());
        }
        let helper: &'static str = match (ty, repr) {
            (Ty::Str, _) => "ts_log_str",
            (Ty::Bool, _) => "ts_log_bool",
            (Ty::Num, Repr::Int) => "ts_log_int",
            (Ty::Num, Repr::F64) => "ts_log_num",
            _ => "ts_log_str",
        };
        let rv = self.rt_call(helper, vec![o], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok(())
    }

    /// Whether `console.log` can print this without a formatter frame.
    fn is_scalar_log(ty: &Ty) -> bool {
        matches!(ty.inner(), Ty::Str | Ty::Bool | Ty::Num | Ty::Undef | Ty::Null)
    }

    /// The `util.inspect` walk, emitted from the static type.
    ///
    /// node discovers a value's shape as it goes and counts depth at run time;
    /// here the shape is known, so the `[Object]` at the depth limit is a
    /// constant and the field names are constants too. What the runtime is
    /// left with is the part nothing static can answer, which is how wide each
    /// rendered child came out.
    fn ins_one(&mut self, o: Operand, ty: &Ty, repr: Repr, depth: u32) -> R<()> {
        let call0 = |b: &mut Self, name: &'static str| {
            let rv = b.rt_call(name, vec![], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(rv));
        };
        let word = |b: &mut Self, w: &str| {
            let i = b.intern(w);
            let rv = b.rt_call(
                "ts_ins_word",
                vec![Operand::Const(Const::Str(i))],
                Ty::Void,
                Repr::Int,
            );
            b.emit(StmtKind::Eval(rv));
        };

        if *ty == Ty::Undef {
            word(self, "undefined");
            return Ok(());
        }
        if *ty == Ty::Null {
            word(self, "null");
            return Ok(());
        }
        // `T | null` inside a container branches exactly as it does at the top
        // level; only what is emitted on each arm differs.
        if let Ty::Opt(inner, n) = ty {
            let inner = (**inner).clone();
            let done = self.fresh();
            let present = self.fresh();
            if n.undef {
                let is_undef = self.into_temp(
                    RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                let b1 = self.fresh();
                let next = self.fresh();
                self.terminate(Term::If { cond: is_undef, then: b1, else_: next });
                self.start(b1);
                word(self, "undefined");
                self.terminate(Term::Goto(done));
                self.start(next);
            }
            if n.null {
                let is_null = self.into_temp(
                    RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Null)),
                    Ty::Bool,
                    Repr::Int,
                );
                let b2 = self.fresh();
                self.terminate(Term::If { cond: is_null, then: b2, else_: present });
                self.start(b2);
                word(self, "null");
                self.terminate(Term::Goto(done));
            } else {
                self.terminate(Term::Goto(present));
            }
            self.start(present);
            let (urv, ut, ur) =
                self.convert(RValue::Use(o), ty.clone(), repr, &inner, Repr::F64);
            let uo = self.materialise(urv, ut.clone(), ur);
            self.ins_one(uo, &ut, ur, depth)?;
            self.terminate(Term::Goto(done));
            self.start(done);
            return Ok(());
        }

        match ty.inner().clone() {
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                let rv = self.rt_call("ts_ins_str", vec![o], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
            }
            Ty::Bool => {
                let rv = self.rt_call("ts_ins_bool", vec![o], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
            }
            Ty::Num => {
                let helper = if repr == Repr::Int { "ts_ins_int" } else { "ts_ins_num" };
                let rv = self.rt_call(helper, vec![o], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
            }
            Ty::Array(elem) => {
                // node stops at `depth: 2` and writes the kind in brackets.
                if depth > 2 {
                    word(self, "[Array]");
                    return Ok(());
                }
                let elem_repr = self.a.elem_repr(&elem);
                let begin = self.rt_call(
                    "ts_ins_begin",
                    vec![Operand::Const(Const::Int(1))],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(begin));
                let len = self.into_temp(RValue::Len(o.clone()), Ty::Num, Repr::Int);
                // `maxArrayLength: 100`, and the count of what was left out.
                let cap = Operand::Const(Const::Int(100));
                let over = self.into_temp(
                    RValue::Binary(BinOp::Gt, len.clone(), cap.clone()),
                    Ty::Bool,
                    Repr::Int,
                );
                let stop = self.temp(Ty::Num, Repr::Int);
                let more = self.temp(Ty::Num, Repr::Int);
                let big = self.fresh();
                let small = self.fresh();
                let after = self.fresh();
                self.terminate(Term::If { cond: over, then: big, else_: small });
                self.start(big);
                self.emit(StmtKind::Assign(Place::Local(stop), RValue::Use(cap.clone())));
                self.emit(StmtKind::Assign(
                    Place::Local(more),
                    RValue::Binary(BinOp::Sub, len.clone(), cap),
                ));
                self.terminate(Term::Goto(after));
                self.start(small);
                self.emit(StmtKind::Assign(Place::Local(stop), RValue::Use(len.clone())));
                self.emit(StmtKind::Assign(
                    Place::Local(more),
                    RValue::Use(Operand::Const(Const::Int(0))),
                ));
                self.terminate(Term::Goto(after));
                self.start(after);

                let Some(base) = o.local() else {
                    return err(self.file, Span::default(), "this array cannot be printed yet");
                };
                let idx = self.body.new_temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(
                    Place::Local(idx),
                    RValue::Use(Operand::Const(Const::Int(0))),
                ));
                let head = self.fresh();
                let body_b = self.fresh();
                let exit = self.fresh();
                self.terminate(Term::Goto(head));
                self.start(head);
                let cond = self.into_temp(
                    RValue::Binary(
                        BinOp::Lt,
                        Operand::Copy(Place::Local(idx)),
                        Operand::Copy(Place::Local(stop)),
                    ),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::If { cond, then: body_b, else_: exit });
                self.start(body_b);
                let ev = self.into_temp(
                    RValue::Load(Place::Index {
                        base,
                        index: Box::new(Operand::Copy(Place::Local(idx))),
                    }),
                    (*elem).clone(),
                    elem_repr,
                );
                self.ins_one(ev, &elem, elem_repr, depth + 1)?;
                self.emit(StmtKind::Assign(
                    Place::Local(idx),
                    RValue::Binary(
                        BinOp::Add,
                        Operand::Copy(Place::Local(idx)),
                        Operand::Const(Const::Int(1)),
                    ),
                ));
                self.terminate(Term::Goto(head));
                self.start(exit);
                let rv = self.rt_call(
                    "ts_ins_more",
                    vec![Operand::Copy(Place::Local(more))],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(rv));
                call0(self, "ts_ins_end");
            }
            Ty::Tuple(items) => {
                if depth > 2 {
                    word(self, "[Array]");
                    return Ok(());
                }
                let Ty::Tuple(_) = ty.inner() else { unreachable!() };
                let begin = self.rt_call(
                    "ts_ins_begin",
                    vec![Operand::Const(Const::Int(1))],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(begin));
                let Some(base) = o.local() else {
                    return err(self.file, Span::default(), "this tuple cannot be printed yet");
                };
                let Ty::Tuple(inner) = ty.inner().clone() else { unreachable!() };
                let Some(&shape) = self.a.tuple_shape.get(&inner) else {
                    return err(self.file, Span::default(), "this tuple type has no layout");
                };
                for (i, it) in items.iter().enumerate() {
                    let r = self.a.elem_repr(it);
                    let fv = self.into_temp(
                        RValue::Load(Place::Field {
                            base,
                            index: i as u32,
                            owner: FieldOwner::Shape(shape),
                        }),
                        it.clone(),
                        r,
                    );
                    self.ins_one(fv, it, r, depth + 1)?;
                }
                call0(self, "ts_ins_end");
            }
            Ty::Shape(sh) => {
                if depth > 2 {
                    word(self, "[Object]");
                    return Ok(());
                }
                let shape = match self.a.shapes.get(sh as usize) {
                    Some(s) => s.clone(),
                    None => return err(self.file, Span::default(), "unknown object layout"),
                };
                let begin = self.rt_call(
                    "ts_ins_begin",
                    vec![Operand::Const(Const::Int(0))],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(begin));
                let Some(base) = o.local() else {
                    return err(self.file, Span::default(), "this object cannot be printed yet");
                };
                // The order is the one `Object.keys` answers in, which is the
                // order the keys were written and not the layout order.
                let order: Vec<String> = if shape.keys.is_empty() {
                    shape.fields.iter().map(|f| f.name.clone()).collect()
                } else {
                    shape.keys.clone()
                };
                for name in order {
                    let Some((i, f)) = shape.field(&name) else { continue };
                    let (fty, frepr) = (f.ty.clone(), f.repr);
                    let key = self.intern(&name);
                    let rv = self.rt_call(
                        "ts_ins_key",
                        vec![Operand::Const(Const::Str(key))],
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(rv));
                    let fv = self.into_temp(
                        RValue::Load(Place::Field {
                            base,
                            index: i as u32,
                            owner: FieldOwner::Shape(sh),
                        }),
                        fty.clone(),
                        frepr,
                    );
                    self.ins_one(fv, &fty, frepr, depth + 1)?;
                }
                call0(self, "ts_ins_end");
            }
            Ty::Map(kt, vt) => {
                if depth > 2 {
                    word(self, "[Object]");
                    return Ok(());
                }
                let (kt, vt) = ((*kt).clone(), (*vt).clone());
                let begin = self.rt_call(
                    "ts_ins_begin",
                    vec![Operand::Const(Const::Int(0))],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(begin));
                self.ins_sized_base(o.clone(), "Map")?;
                let ka = self.ins_snapshot(o.clone(), "ts_map_keys", &kt)?;
                let va = self.ins_snapshot(o, "ts_map_values", &vt)?;
                let kr = self.a.elem_repr(&kt);
                let vr = self.a.elem_repr(&vt);
                self.ins_pairs(ka, va, &kt, kr, &vt, vr, depth)?;
                call0(self, "ts_ins_end");
            }
            Ty::Set(et) => {
                if depth > 2 {
                    word(self, "[Object]");
                    return Ok(());
                }
                let et = (*et).clone();
                let begin = self.rt_call(
                    "ts_ins_begin",
                    vec![Operand::Const(Const::Int(0))],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(begin));
                self.ins_sized_base(o.clone(), "Set")?;
                // A set's snapshot is its keys, the payload being a map whose
                // values nothing reads.
                let ea = self.ins_snapshot(o, "ts_map_keys", &et)?;
                let er = self.a.elem_repr(&et);
                self.ins_pairs(ea, None, &et, er, &et, er, depth)?;
                call0(self, "ts_ins_end");
            }
            other => {
                return err(
                    self.file,
                    Span::default(),
                    format!("console.log cannot print a `{other}`"),
                );
            }
        }
        Ok(())
    }

    /// `Map(2)` and `Set(3)`, whose count is only known at run time.
    fn ins_sized_base(&mut self, recv: Operand, name: &str) -> R<()> {
        let i = self.intern(name);
        let n = self.rt_call("ts_map_size", vec![recv], Ty::Num, Repr::F64);
        let no = self.materialise(n, Ty::Num, Repr::F64);
        let rv = self.rt_call(
            "ts_ins_base",
            vec![Operand::Const(Const::Str(i)), no],
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(rv));
        Ok(())
    }

    /// One of the dense snapshots a map keeps, as an array to walk.
    fn ins_snapshot(
        &mut self,
        recv: Operand,
        helper: &'static str,
        elem: &Ty,
    ) -> R<Option<LocalId>> {
        self.runtime_array(elem, "printing", Span::default())?;
        let ty = Ty::Array(Box::new(elem.clone()));
        let rv = self.rt_call(helper, vec![recv], ty.clone(), Repr::F64);
        let arr = self.materialise(rv, ty, Repr::F64);
        Ok(arr.local())
    }

    /// The entries of a map or a set. With a value array the entries are
    /// `key => value`; without one they are the elements themselves.
    #[allow(clippy::too_many_arguments)]
    fn ins_pairs(
        &mut self,
        keys: Option<LocalId>,
        values: Option<LocalId>,
        kt: &Ty,
        kr: Repr,
        vt: &Ty,
        vr: Repr,
        depth: u32,
    ) -> R<()> {
        let Some(kbase) = keys else {
            return err(self.file, Span::default(), "this map cannot be printed yet");
        };
        let len = self.into_temp(
            RValue::Len(Operand::Copy(Place::Local(kbase))),
            Ty::Num,
            Repr::Int,
        );
        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        let head = self.fresh();
        let body_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));
        self.start(head);
        let cond = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond, then: body_b, else_: exit });
        self.start(body_b);
        let kv = self.into_temp(
            RValue::Load(Place::Index {
                base: kbase,
                index: Box::new(Operand::Copy(Place::Local(idx))),
            }),
            kt.clone(),
            kr,
        );
        self.ins_one(kv, kt, kr, depth + 1)?;
        if let Some(vbase) = values {
            let arrow = self.rt_call("ts_ins_arrow", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(arrow));
            let vv = self.into_temp(
                RValue::Load(Place::Index {
                    base: vbase,
                    index: Box::new(Operand::Copy(Place::Local(idx))),
                }),
                vt.clone(),
                vr,
            );
            self.ins_one(vv, vt, vr, depth + 1)?;
        }
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(idx)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));
        self.start(exit);
        Ok(())
    }

    /// Every `console` member, reached the same way whether the call came from
    /// the global or from an import of `node:console`. The two are the same
    /// object in node and the same table here, so they run the same code.
    fn console_member(
        &mut self,
        prop: &str,
        c: &'a CallExpression<'a>,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
                        // `debug` is `log` under another name and `dir`
                        // prints one value, which is the same walk with the
                        // argument list cut to its first.
        if matches!(prop, "log" | "error" | "warn" | "info" | "debug") {
                            return self.console_log(c, prop == "error" || prop == "warn");
                        }
        if prop == "dir" {
                            return self.console_dir(c);
                        }
                        // The arguments print first and the indent moves after,
                        // so the label of a group is not itself indented by it.
        if prop == "group" || prop == "groupCollapsed" {
                            if !c.arguments.is_empty() {
                                self.console_log(c, false)?;
                            }
                            let rv =
                                self.rt_call("ts_console_group", vec![], Ty::Void, Repr::Int);
                            self.emit(StmtKind::Eval(rv));
                            return Ok((
                                RValue::Use(Operand::Const(Const::Undef)),
                                Ty::Void,
                                Repr::Int,
                            ));
                        }
        if prop == "assert" {
                            return self.console_assert(c);
                        }
        if prop == "table" {
            return self.console_table(c);
        }
        // Everything else `console` has is a line of table.
        let entry = crate::api::find("console", prop).expect("checked by the caller");
        let crate::api::Lower::Rt(helper, spec) = entry.lower else {
            return err(
                self.file,
                span,
                format!("`console.{prop}` is declared but not implemented yet"),
            );
        };
        let Some(rt) = crate::rt::find(helper) else {
            return err(self.file, span, format!("the runtime has no `{helper}`"));
        };
        let sig = entry.sig(&Ty::Void);
        let given = c.arguments.len();
        let supplied = self.args_as(c, &sig.params, &vec![Repr::F64; sig.params.len()])?;
        let what = format!("console.{prop}");
        let args = self.table_args(spec, &supplied, given, None, None, c.span, &what)?;
        let rv = self.rt_call(rt.name, args, Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }

    /// `console.table(rows)`.
    ///
    /// node walks every row to find the union of their keys. Here the rows have
    /// a type, so the header is a list of constants and the walk is a loop with
    /// a fixed body: an array of a shape has that shape's columns, an array of
    /// anything else has one `Values` column, and a map has `Key` and `Values`.
    fn console_table(&mut self, c: &'a CallExpression<'a>) -> R<(RValue, Ty, Repr)> {
        if c.arguments.len() > 1 {
            return err(
                self.file,
                c.span,
                "`console.table` with a column list is not supported yet; the columns come from the type of the rows",
            );
        }
        let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, c.span, "`console.table` needs a value");
        };
        let (rv, ty, repr) = self.expr(e)?;
        let o = self.materialise(rv, ty.clone(), repr);
        // Anything that is not a collection prints as `console.log` prints it,
        // which is what node does before it looks at any keys.
        let inner = ty.inner().clone();
        if !matches!(inner, Ty::Array(_) | Ty::Map(..) | Ty::Set(_)) {
            let rvb = self.rt_call("ts_log_begin", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rvb));
            self.log_one(o, &ty, repr)?;
            let rve = self.rt_call("ts_log_end", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rve));
            return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
        }

        let begin = self.rt_call("ts_table_begin", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(begin));
        let col = |b: &mut Self, name: &str| {
            let i = b.intern(name);
            let rv = b.rt_call(
                "ts_table_col",
                vec![Operand::Const(Const::Str(i))],
                Ty::Void,
                Repr::Int,
            );
            b.emit(StmtKind::Eval(rv));
        };
        // An iterated collection numbers its rows differently from an indexed
        // one, and says so in the header.
        let indexed = matches!(inner, Ty::Array(_));
        col(self, if indexed { "(index)" } else { "(iteration index)" });

        // What each row contributes past the index.
        enum Row {
            Fields(u32, Vec<String>),
            Value,
            Pair,
        }
        let plan = match &inner {
            Ty::Array(elem) => match elem.inner() {
                Ty::Shape(sh) => {
                    let shape = match self.a.shapes.get(*sh as usize) {
                        Some(s) => s.clone(),
                        None => return err(self.file, c.span, "unknown object layout"),
                    };
                    let order: Vec<String> = if shape.keys.is_empty() {
                        shape.fields.iter().map(|f| f.name.clone()).collect()
                    } else {
                        shape.keys.clone()
                    };
                    Row::Fields(*sh, order)
                }
                _ => Row::Value,
            },
            Ty::Map(..) => Row::Pair,
            _ => Row::Value,
        };

        // A cell is inspected with no line-break budget, which is node's
        // `breakLength: Infinity` for this call and what keeps a row one line.
        let flat = |b: &mut Self, on: bool| {
            let rv = b.rt_call(
                "ts_ins_flat",
                vec![Operand::Const(Const::Bool(on))],
                Ty::Void,
                Repr::Int,
            );
            b.emit(StmtKind::Eval(rv));
        };
        flat(self, true);

        // The values to walk: an array is itself, and a map or set is the dense
        // snapshot iterating one takes.
        let (kbase, vbase, kt, vt) = match &inner {
            Ty::Array(elem) => {
                let et = (**elem).clone();
                (o.local(), None, et.clone(), et)
            }
            Ty::Map(k, v) => {
                let (kt, vt) = ((**k).clone(), (**v).clone());
                let ka = self.ins_snapshot(o.clone(), "ts_map_keys", &kt)?;
                let va = self.ins_snapshot(o, "ts_map_values", &vt)?;
                (ka, va, kt, vt)
            }
            Ty::Set(elem) => {
                let et = (**elem).clone();
                let ea = self.ins_snapshot(o, "ts_map_keys", &et)?;
                (ea, None, et.clone(), et)
            }
            _ => unreachable!(),
        };
        let Some(base) = kbase else {
            return err(self.file, c.span, "this collection cannot be tabulated yet");
        };
        let kr = self.a.elem_repr(&kt);
        let vr = self.a.elem_repr(&vt);

        let len = self.into_temp(
            RValue::Len(Operand::Copy(Place::Local(base))),
            Ty::Num,
            Repr::Int,
        );
        // node derives the columns from the rows, so an empty collection has
        // none past the index: `console.table([])` is one column wide.
        let any = self.into_temp(
            RValue::Binary(BinOp::Gt, len.clone(), Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );
        let with_cols = self.fresh();
        let after_cols = self.fresh();
        self.terminate(Term::If { cond: any, then: with_cols, else_: after_cols });
        self.start(with_cols);
        match &plan {
            Row::Fields(_, order) => {
                for name in order.clone() {
                    col(self, &name);
                }
            }
            Row::Value => col(self, "Values"),
            Row::Pair => {
                col(self, "Key");
                col(self, "Values");
            }
        }
        self.terminate(Term::Goto(after_cols));
        self.start(after_cols);

        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        let head = self.fresh();
        let body_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));
        self.start(head);
        let cond = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond, then: body_b, else_: exit });
        self.start(body_b);
        let rowc = self.rt_call("ts_table_row", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rowc));
        let ic = self.rt_call(
            "ts_table_index",
            vec![Operand::Copy(Place::Local(idx))],
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(ic));

        let elem = self.into_temp(
            RValue::Load(Place::Index {
                base,
                index: Box::new(Operand::Copy(Place::Local(idx))),
            }),
            kt.clone(),
            kr,
        );
        match &plan {
            Row::Fields(sh, order) => {
                let shape = self.a.shapes[*sh as usize].clone();
                for name in order {
                    let Some((i, f)) = shape.field(name) else { continue };
                    let (fty, frepr) = (f.ty.clone(), f.repr);
                    let Some(eb) = elem.local() else {
                        return err(self.file, c.span, "this row cannot be tabulated yet");
                    };
                    let fv = self.into_temp(
                        RValue::Load(Place::Field {
                            base: eb,
                            index: i as u32,
                            owner: FieldOwner::Shape(*sh),
                        }),
                        fty.clone(),
                        frepr,
                    );
                    self.table_cell(fv, &fty, frepr)?;
                }
            }
            Row::Value => self.table_cell(elem, &kt, kr)?,
            Row::Pair => {
                self.table_cell(elem, &kt, kr)?;
                let Some(vb) = vbase else {
                    return err(self.file, c.span, "this map cannot be tabulated yet");
                };
                let vv = self.into_temp(
                    RValue::Load(Place::Index {
                        base: vb,
                        index: Box::new(Operand::Copy(Place::Local(idx))),
                    }),
                    vt.clone(),
                    vr,
                );
                self.table_cell(vv, &vt, vr)?;
            }
        }
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(idx)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));
        self.start(exit);
        flat(self, false);
        let built = self.rt_call("ts_table_end", vec![], Ty::Str, Repr::F64);
        let sv = self.materialise(built, Ty::Str, Repr::F64);
        let rvb = self.rt_call("ts_log_begin", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rvb));
        let rv = self.rt_call("ts_log_str", vec![sv], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        let rve = self.rt_call("ts_log_end", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rve));
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }

    /// One cell, inspected at the depth node uses for a table: the value shows
    /// one level and anything inside it is the kind in brackets.
    fn table_cell(&mut self, o: Operand, ty: &Ty, repr: Repr) -> R<()> {
        self.ins_one(o, ty, repr, 2)?;
        let built = self.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
        let sv = self.materialise(built, Ty::Str, Repr::F64);
        let rv = self.rt_call("ts_table_cell", vec![sv], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok(())
    }

    /// `console.dir(value)`, which prints one value and ignores the rest.
    ///
    /// Unlike `log` it never treats its first argument as a format string, so
    /// `console.dir("%s")` prints the two characters.
    /// What `util.types` answers for a value of this type.
    ///
    /// Every one is decided here rather than at run time, which is what having
    /// the type ahead of time buys: node reads a hidden class and this reads
    /// the checker. A predicate about something this compiler has no type for
    /// is false, which is the right answer and not a gap: a program cannot
    /// hold a `SharedArrayBuffer` here, so nothing it holds is one.
    fn util_type_is(pred: &str, ty: &Ty) -> bool {
        use crate::ty::Ty as T;
        match pred {
            "isDate" => matches!(ty.inner(), T::Date),
            "isMap" => matches!(ty.inner(), T::Map(..)),
            "isSet" => matches!(ty.inner(), T::Set(_)),
            "isPromise" => matches!(ty.inner(), T::Promise(_)),
            // The only typed array here is `Uint8Array`, so the three
            // questions about one have the same answer.
            "isTypedArray" | "isUint8Array" | "isArrayBufferView" => {
                matches!(ty.inner(), T::TypedArray(_))
            }
            // `Map.keys()` and `Set.values()` both answer this snapshot, and
            // neither of the two questions can tell them apart.
            "isMapIterator" | "isSetIterator" => matches!(ty.inner(), T::Iter(_)),
            "isGeneratorObject" => matches!(ty.inner(), T::Gen(_) | T::AsyncGen(_)),
            "isRegExp" | "isProxy" | "isWeakMap" | "isWeakSet" => false,
            _ => false,
        }
    }

    /// `util.format` and `util.inspect`, which answer a string rather than
    /// printing one.
    ///
    /// `format` is the console walk with the sink swapped, because that is what
    /// node's console *is*: `console.log` is defined as this plus a write, and
    /// running one over the other is what stops the two disagreeing about how
    /// a value comes out.
    fn util_text(
        &mut self,
        member: &str,
        c: &'a CallExpression<'a>,
    ) -> R<(RValue, Ty, Repr)> {
        let begin = self.rt_call("ts_fmt_begin", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(begin));
        if member == "format" {
            self.console_log(c, false)?;
        } else {
            // `inspect` writes one value as it appears inside a container, so
            // a string comes back quoted where `format("%s", s)` would not.
            if let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) {
                let (rv, t, r) = self.expr(e)?;
                let o = self.materialise(rv, t.clone(), r);
                self.ins_one(o, &t, r, 0)?;
                let built = self.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
                let sv = self.materialise(built, Ty::Str, Repr::F64);
                let rv = self.rt_call("ts_log_raw", vec![sv], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
            }
        }
        let out = self.rt_call("ts_fmt_end", vec![], Ty::Str, Repr::F64);
        Ok((out, Ty::Str, Repr::F64))
    }

    /// A `console.log` whose first argument was a format string.
    ///
    /// The substituted pieces make one run of output with no spaces between
    /// them, and whatever arguments the placeholders did not consume follow
    /// separated by spaces, exactly as an ordinary call prints them.
    fn console_format(
        &mut self,
        c: &'a CallExpression<'a>,
        to_err: bool,
        pieces: &[FmtPiece],
        used: usize,
    ) -> R<(RValue, Ty, Repr)> {
        let begin = if to_err { "ts_err_begin" } else { "ts_log_begin" };
        let end = if to_err { "ts_err_end" } else { "ts_log_end" };
        // The arguments are evaluated before anything is written, which is the
        // order JavaScript uses and what keeps a nested log out of this line.
        let mut vals: Vec<(Operand, Ty, Repr)> = Vec::new();
        for a in &c.arguments[1..] {
            let Some(e) = a.as_expression() else {
                return err(self.file, c.span, "spread arguments are not supported yet in the MIR builder");
            };
            let (rv, t, r) = self.expr(e)?;
            let o = self.materialise(rv, t.clone(), r);
            vals.push((o, t, r));
        }
        let rv = self.rt_call(begin, vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));

        let mut next = 0usize;
        for p in pieces {
            match p {
                FmtPiece::Text(t) if !t.is_empty() => {
                    let i = self.intern(t);
                    let rv = self.rt_call(
                        "ts_log_raw",
                        vec![Operand::Const(Const::Str(i))],
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(rv));
                }
                FmtPiece::Text(_) => {}
                FmtPiece::Slot(kind) => {
                    let Some((o, t, r)) = vals.get(next).cloned() else { continue };
                    next += 1;
                    self.log_formatted(o, &t, r, kind)?;
                }
            }
        }
        // Whatever the placeholders did not take prints as it would have on
        // its own, which is what makes `console.log("%s", a, b)` two pieces.
        for (o, t, r) in vals.into_iter().skip(used.max(next)) {
            self.log_one(o, &t, r)?;
        }
        let rv = self.rt_call(end, vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }

    /// One substituted value, converted the way its placeholder asks.
    ///
    /// Every one of these is decided from the static type, so the conversion
    /// is chosen during compilation rather than by asking the value what it is.
    fn log_formatted(
        &mut self,
        o: Operand,
        ty: &Ty,
        repr: Repr,
        kind: &FmtKind,
    ) -> R<()> {
        match kind {
            // `%c` takes its argument and writes nothing.
            FmtKind::Css => Ok(()),
            FmtKind::Str => {
                // A string goes through unquoted; anything else is inspected,
                // which for a scalar is the same text `log` would write.
                if matches!(ty.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
                    let rv = self.rt_call("ts_log_raw", vec![o], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(rv));
                    return Ok(());
                }
                self.log_raw_one(o, ty, repr)
            }
            FmtKind::Num | FmtKind::Float => {
                let (rv, t, r) =
                    self.convert(RValue::Use(o), ty.clone(), repr, &Ty::Num, Repr::F64);
                let n = self.materialise(rv, t, r);
                let rv = self.rt_call("ts_log_raw_num", vec![n], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                Ok(())
            }
            FmtKind::Int => {
                let (rv, t, r) =
                    self.convert(RValue::Use(o), ty.clone(), repr, &Ty::Num, Repr::F64);
                let n = self.materialise(rv, t, r);
                let rv = self.rt_call("ts_log_raw_int", vec![n], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                Ok(())
            }
            FmtKind::Json => {
                // The same writer `JSON.stringify` drives, so `%j` and
                // `JSON.stringify` cannot disagree about a value.
                let num = Operand::Const(Const::F64(0f64.to_bits()));
                let text = Operand::Const(Const::Undef);
                let w = self.rt_call("ts_json_begin", vec![num, text], Ty::Undef, Repr::F64);
                let w = self.into_temp(w, Ty::Undef, Repr::F64);
                let outer = std::mem::replace(&mut self.json_compact, true);
                let written = self.json_write(&w, o, ty, repr, Span::default());
                self.json_compact = outer;
                written?;
                let out = self.rt_call("ts_json_end", vec![w], Ty::Str, Repr::F64);
                let sv = self.materialise(out, Ty::Str, Repr::F64);
                let rv = self.rt_call("ts_log_raw", vec![sv], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                Ok(())
            }
            FmtKind::Inspect => {
                self.ins_one(o, ty, repr, 0)?;
                let built = self.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
                let sv = self.materialise(built, Ty::Str, Repr::F64);
                let rv = self.rt_call("ts_log_raw", vec![sv], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                Ok(())
            }
        }
    }

    /// A value written with no separator before it, which is what a
    /// substitution is: `%s` glues to the text either side of it.
    fn log_raw_one(&mut self, o: Operand, ty: &Ty, repr: Repr) -> R<()> {
        if !Self::is_scalar_log(ty) {
            self.ins_one(o, ty, repr, 0)?;
            let built = self.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
            let sv = self.materialise(built, Ty::Str, Repr::F64);
            let rv = self.rt_call("ts_log_raw", vec![sv], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            return Ok(());
        }
        let helper: &'static str = match (ty.inner(), repr) {
            (Ty::Bool, _) => "ts_log_raw_bool",
            (Ty::Num, Repr::Int) => "ts_log_raw_i64",
            (Ty::Num, Repr::F64) => "ts_log_raw_num",
            _ => "ts_log_raw",
        };
        let rv = self.rt_call(helper, vec![o], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok(())
    }

    /// One piece of a format string: literal text, or a placeholder and which
    /// conversion it asks for.
    ///
    /// The plan is made at compile time because the format string is almost
    /// always a literal, and then nothing at run time looks at it: node walks
    /// the string on every call and this walks it once, during compilation.
    fn format_plan(fmt: &str, argc: usize) -> Option<(Vec<FmtPiece>, usize)> {
        if !fmt.contains('%') || argc == 0 {
            return None;
        }
        let b = fmt.as_bytes();
        let mut out: Vec<FmtPiece> = Vec::new();
        let mut last = 0usize;
        let mut used = 0usize;
        let mut i = 0usize;
        // node stops one short of the end: a trailing `%` is not a placeholder.
        while i + 1 < b.len() {
            if b[i] != b'%' {
                i += 1;
                continue;
            }
            let next = b[i + 1];
            if next == b'%' {
                out.push(FmtPiece::Text(fmt[last..=i].to_string()));
                last = i + 2;
                i += 2;
                continue;
            }
            // Once the arguments run out the rest of the string is literal.
            if used + 1 > argc.saturating_sub(1) + 1 || used >= argc {
                i += 1;
                continue;
            }
            let kind = match next {
                b's' => FmtKind::Str,
                b'd' => FmtKind::Num,
                b'i' => FmtKind::Int,
                b'f' => FmtKind::Float,
                b'j' => FmtKind::Json,
                b'o' | b'O' => FmtKind::Inspect,
                b'c' => FmtKind::Css,
                _ => {
                    i += 1;
                    continue;
                }
            };
            if last != i {
                out.push(FmtPiece::Text(fmt[last..i].to_string()));
            }
            out.push(FmtPiece::Slot(kind));
            used += 1;
            last = i + 2;
            i += 2;
        }
        if out.is_empty() {
            return None;
        }
        if last < fmt.len() {
            out.push(FmtPiece::Text(fmt[last..].to_string()));
        }
        Some((out, used))
    }

    fn console_dir(&mut self, c: &'a CallExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let rv = self.rt_call("ts_log_begin", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        if let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) {
            let (rv, t, r) = self.expr(e)?;
            let o = self.materialise(rv, t.clone(), r);
            // `dir` quotes a bare string, which is where it differs from `log`
            // handing the same string straight through.
            self.ins_one(o, &t, r, 0)?;
            let built = self.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
            let sv = self.materialise(built, Ty::Str, Repr::F64);
            let rv = self.rt_call("ts_log_str", vec![sv], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
        }
        let rv = self.rt_call("ts_log_end", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }

    /// `console.assert(cond, ...rest)`, which prints nothing when the
    /// condition holds and writes node's prefix to stderr when it does not.
    ///
    /// Whether the prefix ends in a colon depends on whether the first of the
    /// remaining arguments is a string, and that is a static question here.
    fn console_assert(&mut self, c: &'a CallExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let Some(cond) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, c.span, "`console.assert` needs a condition");
        };
        let (crv, ct, cr) = self.expr(cond)?;
        let co = self.materialise(crv, ct, cr);
        let fail = self.fresh();
        let done = self.fresh();
        self.terminate(Term::If { cond: co, then: done, else_: fail });
        self.start(fail);

        let rest: Vec<&'a Expression<'a>> =
            c.arguments[1..].iter().filter_map(|a| a.as_expression()).collect();
        let first_is_str = match rest.first() {
            Some(e) => matches!(
                self.a.ty.get(&e.node_id()).map(crate::ty::Ty::inner),
                Some(Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
            ),
            None => false,
        };
        let rv = self.rt_call("ts_err_begin", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        let head = if first_is_str { "Assertion failed:" } else { "Assertion failed" };
        self.log_word(head)?;
        for e in rest {
            let (rv, t, r) = self.expr(e)?;
            let o = self.materialise(rv, t.clone(), r);
            self.log_one(o, &t, r)?;
        }
        let rv = self.rt_call("ts_err_end", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        self.terminate(Term::Goto(done));
        self.start(done);
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }

    fn log_word(&mut self, word: &str) -> R<()> {
        let i = self.intern(word);
        let rv =
            self.rt_call("ts_log_str", vec![Operand::Const(Const::Str(i))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok(())
    }

    /// `map.entries()` and `for...of` over a Map both want an array of `[K, V]`
    /// pairs. The runtime builds the two snapshots but knows nothing of tuple
    /// layouts, so the pairs are zipped here.
    fn map_entries(&mut self, map: Operand, k: &Ty, v: &Ty, span: Span) -> R<RValue> {
        self.zip_entries(map, "ts_map_keys", "ts_map_values", k, v, span)
    }

    /// The same, over whichever pair of helpers answers the two halves. A
    /// `URLSearchParams` is the second caller: its keys and values are two
    /// dense snapshots too, and what it takes to make pairs of them is the
    /// tuple layout, which only the compiler has.
    fn zip_entries(
        &mut self,
        map: Operand,
        keys_of: &'static str,
        values_of: &'static str,
        k: &Ty,
        v: &Ty,
        span: Span,
    ) -> R<RValue> {
        let items = vec![k.clone(), v.clone()];
        let Some(&shape) = self.a.tuple_shape.get(&items) else {
            return err(self.file, span, "this tuple type has no layout");
        };
        let pair = Ty::Tuple(items.clone());
        let kt = Ty::Array(Box::new(k.clone()));
        let vt = Ty::Array(Box::new(v.clone()));
        let arr_ty = Ty::Array(Box::new(pair.clone()));

        self.runtime_array(k, "iterating a Map", span)?;
        self.runtime_array(v, "iterating a Map", span)?;
        let krv = self.rt_call(keys_of, vec![map.clone()], kt.clone(), Repr::F64);
        let keys = self.materialise(krv, kt, Repr::F64);
        let vrv = self.rt_call(values_of, vec![map], vt.clone(), Repr::F64);
        let vals = self.materialise(vrv, vt, Repr::F64);
        let (Some(kbase), Some(vbase)) = (keys.local(), vals.local()) else {
            return err(self.file, span, "this map is not supported yet in the MIR builder");
        };

        let len = self.into_temp(RValue::Len(keys.clone()), Ty::Num, Repr::Int);
        let out = self.temp(arr_ty.clone(), Repr::F64);
        let seed = self.rt_call(
            "ts_array_new",
            vec![
                Operand::Const(Const::Int(8)),
                len.clone(),
                elem_ops_operand(&pair),
            ],
            arr_ty.clone(),
            Repr::F64,
        );
        self.emit(StmtKind::Assign(Place::Local(out), seed));

        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        let head = self.fresh();
        let body_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.start(body_b);
        let at = || Box::new(Operand::Copy(Place::Local(idx)));
        let kv = self.into_temp(
            RValue::Load(Place::Index { base: kbase, index: at() }),
            k.clone(),
            Repr::F64,
        );
        let vv = self.into_temp(
            RValue::Load(Place::Index { base: vbase, index: at() }),
            v.clone(),
            Repr::F64,
        );
        let tup = self.into_temp(
            RValue::Tuple { shape, items: vec![kv, vv] },
            pair,
            Repr::F64,
        );
        self.emit(StmtKind::Assign(
            Place::Index { base: out, index: at() },
            RValue::Use(tup),
        ));
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(idx)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));

        self.start(exit);
        Ok(RValue::Use(Operand::Copy(Place::Local(out))))
    }

    /// Append every element of `src` to `dst`.
    fn append_all(
        &mut self,
        dst: LocalId,
        src: Operand,
        elem: &Ty,
        elem_repr: Repr,
        span: Span,
    ) -> R<()> {
        let Some(base) = src.local() else {
            return err(self.file, span, "spreading this expression is not supported yet in the MIR builder");
        };
        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        let head = self.fresh();
        let body_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let len = self.into_temp(RValue::Len(src.clone()), Ty::Num, Repr::Int);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.start(body_b);
        let item = self.into_temp(
            RValue::Load(Place::Index {
                base,
                index: Box::new(Operand::Copy(Place::Local(idx))),
            }),
            elem.clone(),
            elem_repr,
        );
        let slot = self.slot_temp(elem.clone(), elem_repr, &Operand::Copy(Place::Local(dst)));
        let call = self.rt_call(
            "ts_array_push_slot",
            vec![Operand::Copy(Place::Local(dst))],
            elem.clone(),
            elem_repr,
        );
        self.emit(StmtKind::Assign(Place::Local(slot), call));
        self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(item)));
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(idx)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));

        self.start(exit);
        Ok(())
    }

    /// A temporary whose slot holds a pointer to a value rather than the value.
    /// The runtime hands back a slot to write into for push and friends, and
    /// this is how the graph names "the thing that pointer points at".
    fn boxed_temp(&mut self, ty: Ty, repr: Repr) -> LocalId {
        let l = self.body.new_temp(ty, repr);
        self.body.locals[l as usize].boxed = true;
        l
    }

    /// A boxed temporary holding an interior pointer into `base`, which is what
    /// every runtime helper that hands back a slot returns. The container has
    /// to outlive the load or store that goes through it.
    fn slot_temp(&mut self, ty: Ty, repr: Repr, base: &Operand) -> LocalId {
        let l = self.boxed_temp(ty, repr);
        self.body.locals[l as usize].borrows = base.local();
        l
    }

    /// The typed-array methods whose lowering is control flow rather than a
    /// call. Everything else on `Uint8Array` is a `memset`, a `memcpy` or a
    /// `memchr` and is a line of `src/api/bytes.rs`.
    fn bytes_method(
        &mut self,
        prop: &str,
        recv: Operand,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        if prop != "at" {
            return err(self.file, span, format!("`Uint8Array` has no method `{prop}`"));
        }
        let Some(base) = recv.local() else {
            return err(self.file, span, "this receiver is not supported yet in the MIR builder");
        };
        let args = self.args_as(c, &[Ty::Num], &[Repr::Int])?;
        let Some(idx) = args.into_iter().next() else {
            return err(self.file, span, "`at` needs an index");
        };
        let idx = self.to_int(idx);
        let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);

        // `at(-1)` is the last element, so a negative index is folded back
        // before the range test rather than failing it. That fold is the whole
        // difference from `b[i]`, which treats a negative index as outside.
        let at = self.temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(at), RValue::Use(idx.clone())));
        let neg = self.into_temp(
            RValue::Binary(BinOp::Lt, idx, Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );
        let wrap = self.fresh();
        let test = self.fresh();
        self.terminate(Term::If { cond: neg, then: wrap, else_: test });

        self.start(wrap);
        self.emit(StmtKind::Assign(
            Place::Local(at),
            RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(at)), len.clone()),
        ));
        self.terminate(Term::Goto(test));

        self.start(test);
        let nonneg = self.into_temp(
            RValue::Binary(BinOp::Ge, Operand::Copy(Place::Local(at)), Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );
        let below = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(at)), len),
            Ty::Bool,
            Repr::Int,
        );
        let in_range =
            self.into_temp(RValue::Binary(BinOp::BitAnd, nonneg, below), Ty::Bool, Repr::Int);
        let have = self.fresh();
        let missing = self.fresh();
        let join = self.fresh();
        let out = self.temp(ty.clone(), repr);
        self.terminate(Term::If { cond: in_range, then: have, else_: missing });

        self.start(have);
        // The payload holds bytes and the load widens them, so the element
        // arrives as an integer whatever the whole program decided a `number`
        // element is; `convert` is what boxes it into the option.
        let load = RValue::Load(Place::Index {
            base,
            index: Box::new(Operand::Copy(Place::Local(at))),
        });
        let (boxed, _, _) = self.convert(load, Ty::Num, Repr::Int, &ty, repr);
        self.emit(StmtKind::Assign(Place::Local(out), boxed));
        self.terminate(Term::Goto(join));

        self.start(missing);
        self.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::Undef)),
        ));
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }

    fn array_method(
        &mut self,
        prop: &str,
        recv: Operand,
        elem: &Ty,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let elem_repr = self.elem_r(elem);
        if matches!(
            prop,
            "map" | "filter" | "reduce" | "forEach" | "some" | "every" | "findIndex" | "find"
        ) {
            return self.array_iter(prop, recv, elem, c, ty, repr, span);
        }
        match prop {
            "push" => {
                // The runtime grows the array and returns the slot to fill, so
                // the value is written through that pointer.
                let mut last = None;
                for arg in &c.arguments {
                    let Some(e) = arg.as_expression() else {
                        return err(self.file, span, "spread arguments are not supported yet in the MIR builder");
                    };
                    let (rv, t, r) = self.elem_as(e, elem, elem_repr)?;
                    let v = self.materialise(rv, t, r);
                    let slot = self.slot_temp(elem.clone(), elem_repr, &recv);
                    let call =
                        self.rt_call("ts_array_push_slot", vec![recv.clone()], elem.clone(), elem_repr);
                    self.emit(StmtKind::Assign(Place::Local(slot), call));
                    self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(v)));
                    last = Some(());
                }
                let _ = last;
                Ok((RValue::Len(recv), Ty::Num, Repr::Int))
            }
            // The same shape as `push`, at the other end. The runtime moves
            // the payload up and hands back the slot that opened at the front.
            "unshift" => {
                let mut n = 0;
                for arg in c.arguments.iter().rev() {
                    let Some(e) = arg.as_expression() else {
                        return err(self.file, span, "spread arguments are not supported yet in the MIR builder");
                    };
                    let (rv, t, r) = self.elem_as(e, elem, elem_repr)?;
                    let v = self.materialise(rv, t, r);
                    let slot = self.slot_temp(elem.clone(), elem_repr, &recv);
                    let call = self.rt_call(
                        "ts_array_unshift_slot",
                        vec![recv.clone()],
                        elem.clone(),
                        elem_repr,
                    );
                    self.emit(StmtKind::Assign(Place::Local(slot), call));
                    self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(v)));
                    n += 1;
                }
                let _ = n;
                Ok((RValue::Len(recv), Ty::Num, Repr::Int))
            }
            "pop" | "shift" => {
                // The runtime hands back the payload pointer for an empty
                // array rather than null, and expects the length to have been
                // checked first. That check is what makes the result
                // `T | undefined`, so it happens before the call and not after.
                let helper: &'static str =
                    if prop == "pop" { "ts_array_pop_slot" } else { "ts_array_shift_slot" };
                let out = self.temp(ty.clone(), repr);
                let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
                let have = self.into_temp(
                    RValue::Binary(BinOp::Gt, len, Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                );
                let hit = self.fresh();
                let miss = self.fresh();
                let join = self.fresh();
                self.terminate(Term::If { cond: have, then: hit, else_: miss });

                self.start(hit);
                let slot = self.slot_temp(elem.clone(), elem_repr, &recv);
                let call = self.rt_call(helper, vec![recv], elem.clone(), elem_repr);
                self.emit(StmtKind::Assign(Place::Local(slot), call));
                let got = RValue::Use(Operand::Move(Place::Cell(slot)));
                let (conv, _, _) = self.convert(got, elem.clone(), elem_repr, &ty, repr);
                self.emit(StmtKind::Assign(Place::Local(out), conv));
                self.terminate(Term::Goto(join));

                self.start(miss);
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Undef)),
                ));
                self.terminate(Term::Goto(join));

                self.start(join);
                Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
            }
            "join" => {
                let sep = match c.arguments.first().and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let (rv, t, r) = self.expr_as(e, &Ty::Str, Repr::F64)?;
                        self.materialise(rv, t, r)
                    }
                    None => {
                        let i = self.intern(",");
                        Operand::Const(Const::Str(i))
                    }
                };
                let kind = crate::rt::elem_kind(elem, elem_repr == Repr::Int);
                let rv = self.rt_call(
                    "ts_array_join",
                    vec![recv, sep, Operand::Const(Const::Int(kind as i64))],
                    ty.clone(),
                    repr,
                );
                Ok((rv, ty, repr))
            }
            "reverse" => {
                let rv = self.rt_call("ts_array_reverse", vec![recv.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                Ok((RValue::Use(recv), ty, repr))
            }
            "slice" => {
                let zero = Operand::Const(Const::F64(0f64.to_bits()));
                let got = c.arguments.len();
                let params = vec![Ty::Num; got];
                let args = self.args_as(c, &params, &vec![Repr::F64; got])?;
                let from = args.first().cloned().unwrap_or(zero.clone());
                let to = args.get(1).cloned().unwrap_or(zero);
                let rv = self.rt_call(
                    "ts_array_slice",
                    vec![recv, from, to, Operand::Const(Const::Bool(got > 1))],
                    ty.clone(),
                    repr,
                );
                Ok((rv, ty, repr))
            }
            "indexOf" | "lastIndexOf" | "includes" => {
                // A linear scan, inlined: the comparison depends on the element
                // type, which a generic runtime helper would have to branch on.
                let args = self.elem_args(c, elem, elem_repr)?;
                let Some(needle) = args.first().cloned() else {
                    return err(self.file, span, format!("`{prop}` needs a value"));
                };
                let want_index = prop != "includes";
                let out = self.temp(ty.clone(), repr);
                let seed = if want_index {
                    Operand::Const(Const::Int(-1))
                } else {
                    Operand::Const(Const::Bool(false))
                };
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(seed)));

                let idx = self.body.new_temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(
                    Place::Local(idx),
                    RValue::Use(Operand::Const(Const::Int(0))),
                ));
                let head = self.fresh();
                let body_b = self.fresh();
                let step_b = self.fresh();
                let exit = self.fresh();
                self.terminate(Term::Goto(head));

                self.start(head);
                let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
                let more = self.into_temp(
                    RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::If { cond: more, then: body_b, else_: exit });

                self.start(body_b);
                let Some(base) = recv.local() else {
                    return err(self.file, span, format!("`{prop}` on this expression is not supported yet"));
                };
                let item = self.into_temp(
                    RValue::Load(Place::Index {
                        base,
                        index: Box::new(Operand::Copy(Place::Local(idx))),
                    }),
                    elem.clone(),
                    elem_repr,
                );
                // Strings compare by content, everything else by value.
                let same = if *elem == Ty::Str {
                    self.rt_call(
                        "ts_str_eq",
                        vec![item, needle.clone()],
                        Ty::Bool,
                        Repr::Int,
                    )
                } else {
                    RValue::Binary(BinOp::Eq, item, needle.clone())
                };
                let hit_c = self.materialise(same, Ty::Bool, Repr::Int);
                let hit = self.fresh();
                let after = self.fresh();
                self.terminate(Term::If { cond: hit_c, then: hit, else_: after });

                self.start(hit);
                let found = if want_index {
                    Operand::Copy(Place::Local(idx))
                } else {
                    Operand::Const(Const::Bool(true))
                };
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(found)));
                // lastIndexOf keeps looking; the others stop at the first hit.
                if prop == "lastIndexOf" {
                    self.terminate(Term::Goto(after));
                } else {
                    self.terminate(Term::Goto(exit));
                }
                self.start(after);
                self.terminate(Term::Goto(step_b));

                self.start(step_b);
                self.emit(StmtKind::Assign(
                    Place::Local(idx),
                    RValue::Binary(
                        BinOp::Add,
                        Operand::Copy(Place::Local(idx)),
                        Operand::Const(Const::Int(1)),
                    ),
                ));
                self.terminate(Term::Goto(head));

                self.start(exit);
                Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
            }
            "sort" => {
                // With no comparator the runtime uses its own ordering for the
                // element kind, which is why the kind is passed either way.
                let cmp = match c.arguments.first().and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let (rv, t, r) = self.expr(e)?;
                        self.materialise(rv, t, r)
                    }
                    None => Operand::Const(Const::Undef),
                };
                let kind = crate::rt::elem_kind(elem, elem_repr == Repr::Int);
                let rv = self.rt_call(
                    "ts_array_sort",
                    vec![recv.clone(), cmp, Operand::Const(Const::Int(kind as i64))],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(rv));
                Ok((RValue::Use(recv), ty, repr))
            }
            "fill" => {
                let args = self.elem_args(c, elem, elem_repr)?;
                let Some(v) = args.first().cloned() else {
                    return err(self.file, span, "`fill` needs a value");
                };
                let idx = self.body.new_temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(
                    Place::Local(idx),
                    RValue::Use(Operand::Const(Const::Int(0))),
                ));
                let head = self.fresh();
                let body_b = self.fresh();
                let exit = self.fresh();
                self.terminate(Term::Goto(head));
                self.start(head);
                let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
                let more = self.into_temp(
                    RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::If { cond: more, then: body_b, else_: exit });
                self.start(body_b);
                let Some(base) = recv.local() else {
                    return err(self.file, span, "`fill` on this expression is not supported yet");
                };
                self.emit(StmtKind::Assign(
                    Place::Index {
                        base,
                        index: Box::new(Operand::Copy(Place::Local(idx))),
                    },
                    RValue::Use(v.clone()),
                ));
                self.emit(StmtKind::Assign(
                    Place::Local(idx),
                    RValue::Binary(
                        BinOp::Add,
                        Operand::Copy(Place::Local(idx)),
                        Operand::Const(Const::Int(1)),
                    ),
                ));
                self.terminate(Term::Goto(head));
                self.start(exit);
                Ok((RValue::Use(recv), ty, repr))
            }
            "concat" => {
                let args = self.args_as(c, std::slice::from_ref(&ty), &[Repr::F64])?;
                let rv = self.rt_call(
                    "ts_array_concat",
                    vec![recv, args[0].clone()],
                    ty.clone(),
                    repr,
                );
                Ok((rv, ty, repr))
            }
            other => err(self.file, 
                span,
                format!("`Array.{other}` is not supported yet in the MIR builder"),
            ),
        }
    }

    /// Map and Set share one hash table in the runtime; a Set is a Map whose
    /// values are never read. A key arrives as a number and a string, only one
    /// of which is live, because the table hashes whichever the map was made
    /// for.
    fn collection_method(
        &mut self,
        prop: &str,
        recv: Operand,
        base: &Ty,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let (kty, vty) = match base {
            Ty::Map(k, v) => ((**k).clone(), (**v).clone()),
            Ty::Set(t) => ((**t).clone(), (**t).clone()),
            _ => return err(self.file, span, "not a collection"),
        };
        let is_set = matches!(base, Ty::Set(_));

        let key = match c.arguments.first().and_then(|a| a.as_expression()) {
            Some(e) => {
                let (rv, t, r) = self.expr_as(e, &kty, Repr::F64)?;
                let o = self.materialise(rv, t, r);
                Some(self.map_key(o, &kty))
            }
            None => None,
        };

        match prop {
            "set" | "add" => {
                let Some((kn, ks)) = key else {
                    return err(self.file, span, format!("`{prop}` needs a key"));
                };
                let held = !is_set && crate::rc::runtime_counts(&vty);
                let (slot_ty, slot_repr) =
                    if held { (vty.clone(), Repr::F64) } else { (Ty::Num, Repr::Int) };
                let slot = self.slot_temp(slot_ty, slot_repr, &recv);
                let call = self.rt_call(
                    "ts_map_insert",
                    vec![recv.clone(), kn, ks],
                    Ty::Num,
                    Repr::Int,
                );
                self.emit(StmtKind::Assign(Place::Local(slot), call));
                let stored = if is_set {
                    Operand::Const(Const::Int(0))
                } else {
                    let Some(e) = c.arguments.get(1).and_then(|a| a.as_expression()) else {
                        return err(self.file, span, "`set` needs a value");
                    };
                    let (rv, t, r) = self.expr_as(e, &vty, Repr::F64)?;
                    let v = self.materialise(rv, t, r);
                    if held {
                        v
                    } else {
                        self.into_temp(RValue::ToBits(v), Ty::Num, Repr::Int)
                    }
                };
                self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(stored)));
                Ok((RValue::Use(recv), ty, repr))
            }
            "has" => {
                let Some((kn, ks)) = key else {
                    return err(self.file, span, "`has` needs a key");
                };
                let slot = self.into_temp(
                    self.rt_call_args("ts_map_slot", vec![recv, kn, ks]),
                    Ty::Undef,
                    Repr::F64,
                );
                self.used_rt.insert("ts_map_slot");
                Ok((
                    RValue::Binary(BinOp::Ne, slot, Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                ))
            }
            "get" => {
                let Some((kn, ks)) = key else {
                    return err(self.file, span, "`get` needs a key");
                };
                let held = crate::rc::runtime_counts(&vty);
                let (slot_ty, slot_repr) =
                    if held { (vty.clone(), Repr::F64) } else { (Ty::Num, Repr::Int) };
                let slot = self.slot_temp(slot_ty, slot_repr, &recv);
                let call =
                    self.rt_call("ts_map_slot", vec![recv, kn, ks], Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(slot), call));
                // A missing key gives a null slot, which reads as undefined.
                let out = self.temp(ty.clone(), repr);
                let found = self.into_temp(
                    RValue::Binary(
                        BinOp::Ne,
                        Operand::Copy(Place::Local(slot)),
                        Operand::Const(Const::Undef),
                    ),
                    Ty::Bool,
                    Repr::Int,
                );
                let hit = self.fresh();
                let miss = self.fresh();
                let join = self.fresh();
                self.terminate(Term::If { cond: found, then: hit, else_: miss });
                self.start(hit);
                let v = if held {
                    self.into_temp(RValue::Load(Place::Cell(slot)), vty.clone(), Repr::F64)
                } else {
                    let bits =
                        self.into_temp(RValue::Load(Place::Cell(slot)), Ty::Num, Repr::Int);
                    self.into_temp(RValue::FromBits(bits, vty.clone()), vty.clone(), Repr::F64)
                };
                let (conv, _, _) = self.convert(RValue::Use(v), vty, Repr::F64, &ty, repr);
                self.emit(StmtKind::Assign(Place::Local(out), conv));
                self.terminate(Term::Goto(join));
                self.start(miss);
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Undef)),
                ));
                self.terminate(Term::Goto(join));
                self.start(join);
                Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
            }
            "delete" => {
                let Some((kn, ks)) = key else {
                    return err(self.file, span, "`delete` needs a key");
                };
                let rv = self.rt_call("ts_map_delete", vec![recv, kn, ks], Ty::Bool, Repr::Int);
                Ok((rv, Ty::Bool, Repr::Int))
            }
            "clear" => {
                let rv = self.rt_call("ts_map_clear", vec![recv], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
            }
            "entries" => {
                let (kt, vt) = match base.inner() {
                    Ty::Map(k, v) => ((**k).clone(), (**v).clone()),
                    Ty::Set(t) => ((**t).clone(), (**t).clone()),
                    _ => return err(self.file, span, "`entries` needs a collection"),
                };
                let pair = Ty::Tuple(vec![kt.clone(), vt.clone()]);
                let arr_ty = Ty::Array(Box::new(pair));
                let rv = self.map_entries(recv, &kt, &vt, span)?;
                let arr = self.materialise(rv, arr_ty, Repr::F64);
                let rv = self.rt_call("ts_iter_new", vec![arr], ty.clone(), repr);
                Ok((rv, ty, repr))
            }
            "keys" | "values" => {
                let helper: &'static str = if prop == "keys" || is_set {
                    "ts_map_keys"
                } else {
                    "ts_map_values"
                };
                self.runtime_array(&kty, prop, span)?;
                let arr = self.into_temp(
                    self.rt_call_args(helper, vec![recv]),
                    Ty::Array(Box::new(kty)),
                    Repr::F64,
                );
                self.used_rt.insert(helper);
                let rv = self.rt_call("ts_iter_new", vec![arr], ty.clone(), repr);
                Ok((rv, ty, repr))
            }
            other => err(self.file, 
                span,
                format!("`{other}` on a collection is not supported yet in the MIR builder"),
            ),
        }
    }

    /// A key travels as a number and a string; the table reads whichever it was
    /// made for and ignores the other.
    fn map_key(&mut self, o: Operand, kty: &Ty) -> (Operand, Operand) {
        if *kty == Ty::Str {
            (Operand::Const(Const::F64(0)), o)
        } else {
            let held = self.operand_repr(&o);
            let n = self.coerce(o, Ty::Num, held, Repr::F64);
            (n, Operand::Const(Const::Undef))
        }
    }

    fn rt_call_args(&self, name: &'static str, args: Vec<Operand>) -> RValue {
        RValue::Call { func: Callee::Runtime(name), args }
    }

    /// The callback-taking array methods are inlined loops rather than runtime
    /// calls. The callback is still an indirect call, but the traversal, the
    /// element load and the accumulation are ordinary blocks, which is what
    /// lets the optimiser see through the whole thing.
    fn array_iter(
        &mut self,
        prop: &str,
        recv: Operand,
        elem: &Ty,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(arg) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, span, format!("`Array.{prop}` needs a callback"));
        };
        // reduce takes its seed second, and it is evaluated before the loop.
        let seed = match prop {
            "reduce" => match c.arguments.get(1).and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, t, r) = self.expr_as(e, &ty, repr)?;
                    Some(self.materialise(rv, t, r))
                }
                None => return err(self.file, span, "`Array.reduce` without a seed is not supported yet"),
            },
            _ => None,
        };
        let (frv, fty, fr) = self.expr(arg)?;
        let cb = self.materialise(frv, fty, fr);

        let elem_ty = if elem.is_num() { Ty::Num } else { elem.clone() };
        let elem_repr = self.elem_r(&elem_ty);
        let out_elem = ty.inner().clone().into_elem().unwrap_or(Ty::Num);
        let out_repr = self.elem_r(&out_elem);
        let Some(base) = recv.local() else {
            return err(self.file, span, format!("`Array.{prop}` on this expression is not supported yet"));
        };

        // The result, seeded by what the method produces.
        let out = self.temp(ty.clone(), repr);
        match prop {
            "map" | "filter" => {
                let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
                let cap = if prop == "map" { len } else { Operand::Const(Const::Int(0)) };
                let (size, _) = out_elem.layout(out_repr);
                let rv = self.rt_call(
                    "ts_array_new",
                    vec![
                        Operand::Const(Const::Int(size as i64)),
                        cap,
                        elem_ops_operand(&out_elem),
                    ],
                    ty.clone(),
                    repr,
                );
                self.emit(StmtKind::Assign(Place::Local(out), rv));
            }
            "reduce" => {
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(seed.clone().expect("reduce has a seed")),
                ));
            }
            "some" | "every" => {
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Bool(prop == "every"))),
                ));
            }
            "findIndex" => {
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Int(-1))),
                ));
            }
            "find" => {
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Undef)),
                ));
            }
            "forEach" => {}
            other => {
                return err(self.file, 
                    span,
                    format!("`Array.{other}` is not supported yet in the MIR builder"),
                )
            }
        }

        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(Operand::Const(Const::Int(0)))));
        let head = self.fresh();
        let body_b = self.fresh();
        let step_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.start(body_b);
        let load = RValue::Load(Place::Index {
            base,
            index: Box::new(Operand::Copy(Place::Local(idx))),
        });
        let item = self.into_temp(load, elem_ty.clone(), elem_repr);
        let arg_item = self.coerce(item.clone(), elem_ty.clone(), elem_repr, Repr::F64);
        let index_arg = self.coerce(
            Operand::Copy(Place::Local(idx)),
            Ty::Num,
            Repr::Int,
            Repr::F64,
        );

        let call_args = match prop {
            "reduce" => vec![Operand::Copy(Place::Local(out)), arg_item.clone()],
            _ => vec![arg_item.clone(), index_arg],
        };
        let cb_ret = match prop {
            "map" => ty.inner().clone().into_elem().unwrap_or(Ty::Num),
            "reduce" => ty.clone(),
            "forEach" => Ty::Void,
            _ => Ty::Bool,
        };
        let _ = &cb_ret;
        let callee = Callee::Closure(cb.clone());
        let rv = self.indirect_call(callee, call_args, cb_ret.clone(), Repr::F64);

        match prop {
            "map" => {
                let (conv, ct, cr) = self.convert(rv, cb_ret, Repr::F64, &out_elem, out_repr);
                let v = self.materialise(conv, ct, cr);
                self.emit(StmtKind::Assign(
                    Place::Index {
                        base: out,
                        index: Box::new(Operand::Copy(Place::Local(idx))),
                    },
                    RValue::Use(v),
                ));
            }
            "reduce" => {
                self.emit(StmtKind::Assign(Place::Local(out), rv));
            }
            "forEach" => {
                self.emit(StmtKind::Eval(rv));
            }
            _ => {
                let keep = self.materialise(rv, Ty::Bool, Repr::Int);
                let hit = self.fresh();
                let after = self.fresh();
                match prop {
                    "every" => self.terminate(Term::If { cond: keep, then: after, else_: hit }),
                    _ => self.terminate(Term::If { cond: keep, then: hit, else_: after }),
                }
                self.start(hit);
                match prop {
                    "filter" => {
                        let slot = self.slot_temp(
                            elem_ty.clone(),
                            elem_repr,
                            &Operand::Copy(Place::Local(out)),
                        );
                        let call = self.rt_call(
                            "ts_array_push_slot",
                            vec![Operand::Copy(Place::Local(out))],
                            elem_ty.clone(),
                            elem_repr,
                        );
                        self.emit(StmtKind::Assign(Place::Local(slot), call));
                        self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(item)));
                        self.terminate(Term::Goto(after));
                    }
                    "some" | "every" => {
                        self.emit(StmtKind::Assign(
                            Place::Local(out),
                            RValue::Use(Operand::Const(Const::Bool(prop == "some"))),
                        ));
                        self.terminate(Term::Goto(exit));
                    }
                    "find" => {
                        // find stops at the first hit and yields the element.
                        let (widened, _, _) = self.convert(
                            RValue::Use(item.clone()),
                            elem_ty.clone(),
                            elem_repr,
                            &ty,
                            repr,
                        );
                        self.emit(StmtKind::Assign(Place::Local(out), widened));
                        self.terminate(Term::Goto(exit));
                    }
                    _ => {
                        // findIndex stops at the first hit.
                        self.emit(StmtKind::Assign(
                            Place::Local(out),
                            RValue::Use(Operand::Copy(Place::Local(idx))),
                        ));
                        self.terminate(Term::Goto(exit));
                    }
                }
                self.start(after);
            }
        }
        self.terminate(Term::Goto(step_b));

        self.start(step_b);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(idx)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));

        self.start(exit);
        if ty == Ty::Void {
            // `forEach` produces nothing, and the accumulator was never
            // written. Reading it back emits a load of void, which the LLVM
            // verifier rejects.
            return Ok((RValue::Use(Operand::Const(Const::Undef)), ty, repr));
        }
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }

    /// `Object.keys`, `Object.values` and `Object.entries` over a structural
    /// object are settled at compile time: the layout is fixed, so the answer
    /// is the fields in layout order. Over a Map they are the runtime's
    /// snapshots.
    fn object_static(
        &mut self,
        c: &'a CallExpression<'a>,
        prop: &str,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(arg) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, c.span, format!("`Object.{prop}` takes one argument"));
        };
        let (rv, at, ar) = self.expr(arg)?;
        let o = self.materialise(rv, at.clone(), ar);
        if let Ty::Map(k, v) = at.inner() {
            let rv = match prop {
                "keys" | "values" => {
                    let e = match ty.inner() {
                        Ty::Iter(e) | Ty::Array(e) => (**e).clone(),
                        _ => Ty::Void,
                    };
                    self.runtime_array(&e, prop, c.span)?;
                    let helper =
                        if prop == "keys" { "ts_map_keys" } else { "ts_map_values" };
                    self.rt_call(helper, vec![o], ty.clone(), repr)
                }
                "entries" => {
                    let (k, v) = ((**k).clone(), (**v).clone());
                    self.map_entries(o, &k, &v, c.span)?
                }
                other => {
                    return err(self.file, 
                        c.span,
                        format!("`Object.{other}` is not supported yet in the MIR builder"),
                    )
                }
            };
            return Ok((rv, ty, repr));
        }
        let Ty::Shape(idx) = at.inner().clone() else {
            return err(self.file, 
                c.span,
                format!("`Object.{prop}` over {at} is not supported yet in the MIR builder"),
            );
        };
        let Some(shape) = self.a.shapes.get(idx as usize).cloned() else {
            return err(self.file, c.span, "unknown object layout");
        };
        // `Object.keys` answers in JavaScript's enumeration order, not in the
        // order the fields are laid out. One layout can only carry one such
        // order, so a program that wrote this object's keys two ways has no
        // single right answer here.
        if shape.key_conflict {
            return err(
                self.file,
                c.span,
                format!(
                    "`Object.{prop}` needs one property order, and this layout was written with more than one"
                ),
            );
        }
        let order: Vec<usize> = shape
            .keys
            .iter()
            .filter_map(|k| shape.fields.iter().position(|f| &f.name == k))
            .collect();
        if prop == "keys" {
            let mut items = Vec::new();
            for &i in &order {
                let s = self.intern(&shape.fields[i].name);
                items.push(Operand::Const(Const::Str(s)));
            }
            return Ok((
                RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items },
                ty,
                Repr::F64,
            ));
        }
        let Some(base) = o.local() else {
            return err(self.file, c.span, "this object is not supported yet in the MIR builder");
        };
        let Ty::Array(elem) = ty.inner().clone() else {
            return err(self.file, c.span, format!("`Object.{prop}` should produce an array"));
        };
        let elem = (*elem).clone();
        match prop {
            "values" => {
                let mut items = Vec::new();
                for &i in &order {
                    let f = &shape.fields[i].clone();
                    let load = RValue::Load(Place::Field {
                        base,
                        index: i as u32,
                        owner: FieldOwner::Shape(idx),
                    });
                    let (conv, _, _) =
                        self.convert(load, f.ty.clone(), f.repr, &elem, Repr::F64);
                    items.push(self.materialise(conv, elem.clone(), Repr::F64));
                }
                Ok((RValue::Array { elem, elem_repr: Repr::F64, items }, ty, Repr::F64))
            }
            "entries" => {
                let Ty::Tuple(parts) = elem.inner().clone() else {
                    return err(self.file, c.span, "`Object.entries` should produce pairs");
                };
                let Some(&tshape) = self.a.tuple_shape.get(&parts) else {
                    return err(self.file, c.span, "this tuple type has no layout");
                };
                let vty = parts.get(1).cloned().unwrap_or(Ty::Num);
                let mut items = Vec::new();
                for &i in &order {
                    let f = &shape.fields[i].clone();
                    let name = self.intern(&f.name);
                    let load = RValue::Load(Place::Field {
                        base,
                        index: i as u32,
                        owner: FieldOwner::Shape(idx),
                    });
                    let (conv, _, _) = self.convert(load, f.ty.clone(), f.repr, &vty, Repr::F64);
                    let v = self.materialise(conv, vty.clone(), Repr::F64);
                    let pair = self.into_temp(
                        RValue::Tuple {
                            shape: tshape,
                            items: vec![Operand::Const(Const::Str(name)), v],
                        },
                        elem.clone(),
                        Repr::F64,
                    );
                    items.push(pair);
                }
                Ok((RValue::Array { elem, elem_repr: Repr::F64, items }, ty, Repr::F64))
            }
            other => err(self.file, 
                c.span,
                format!("`Object.{other}` is not supported yet in the MIR builder"),
            ),
        }
    }

    /// `Number.isInteger` and friends, which are tests rather than calls into
    /// the runtime.
    fn number_static(
        &mut self,
        c: &'a CallExpression<'a>,
        prop: &str,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let args = self.args_as(c, &[Ty::Num], &[Repr::F64])?;
        let Some(v) = args.first().cloned() else {
            return err(self.file, c.span, format!("`Number.{prop}` takes one argument"));
        };
        match prop {
            // x is an integer when truncating it changes nothing, and NaN and
            // the infinities fail that test on their own.
            //
            // `isSafeInteger` asks one more thing, and sharing this without it
            // answered true for 2^53: an integer is safe when it is the only
            // one a double spells, which stops at 2^53 - 1. The two shared an
            // arm the way `at` and `charAt` shared a helper.
            "isInteger" | "isSafeInteger" => {
                let t = self.into_temp(
                    RValue::Call {
                        func: Callee::Intrinsic("llvm.trunc.f64".into(), "double"),
                        args: vec![v.clone()],
                    },
                    Ty::Num,
                    Repr::F64,
                );
                let whole = self.into_temp(
                    RValue::Binary(BinOp::Eq, v.clone(), t),
                    Ty::Bool,
                    Repr::Int,
                );
                if prop == "isInteger" {
                    return Ok((RValue::Use(whole), Ty::Bool, Repr::Int));
                }
                let mag = self.into_temp(
                    RValue::Call {
                        func: Callee::Intrinsic("llvm.fabs.f64".into(), "double"),
                        args: vec![v],
                    },
                    Ty::Num,
                    Repr::F64,
                );
                let limit = Operand::Const(Const::F64(9007199254740991f64.to_bits()));
                let small = self.into_temp(
                    RValue::Binary(BinOp::Le, mag, limit),
                    Ty::Bool,
                    Repr::Int,
                );
                Ok((RValue::Binary(BinOp::BitAnd, whole, small), Ty::Bool, Repr::Int))
            }
            // NaN is the only value that differs from itself.
            "isNaN" => Ok((RValue::Binary(BinOp::Ne, v.clone(), v), Ty::Bool, Repr::Int)),
            "isFinite" => {
                let abs = self.into_temp(
                    RValue::Call {
                        func: Callee::Intrinsic("llvm.fabs.f64".into(), "double"),
                        args: vec![v],
                    },
                    Ty::Num,
                    Repr::F64,
                );
                let inf = Operand::Const(Const::F64(f64::INFINITY.to_bits()));
                Ok((RValue::Binary(BinOp::Lt, abs, inf), Ty::Bool, Repr::Int))
            }
            "parseFloat" => {
                let rv = self.rt_call("ts_parse_float", vec![v], ty.clone(), repr);
                Ok((rv, ty, repr))
            }
            "parseInt" => {
                let radix = args
                    .get(1)
                    .cloned()
                    .unwrap_or(Operand::Const(Const::F64(0f64.to_bits())));
                let rv = self.rt_call("ts_parse_int", vec![v, radix], ty.clone(), repr);
                Ok((rv, ty, repr))
            }
            other => err(self.file, 
                c.span,
                format!("`Number.{other}` is not supported yet in the MIR builder"),
            ),
        }
    }

    fn method_call(
        &mut self,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let prop = m.property.name.as_str().to_string();
        // A chain of adapters is one loop, not one per link, when nothing can
        // observe the arrays in between. This has to be decided before the
        // receiver is lowered, because lowering it is what emits the first
        // loop.
        if let Some(plan) = self.fusable(c, m) {
            return self.fused_chain(plan, ty, repr, m.span);
        }
        let (orv, ot, or_) = self.expr(&m.object)?;
        let recv = self.materialise(orv, ot.clone(), or_);
        self.method_on((recv, ot, or_), &prop, c, ty, repr, m.span)
    }

    /// One loop for the whole chain.
    ///
    /// Each adapter is a step inside the body rather than a loop of its own,
    /// and a `filter` that rejects jumps to the increment. No intermediate
    /// array is built, so a chain over ten million elements allocates once
    /// instead of three times.
    ///
    /// Each adapter's callback is handed the index within *its own* input,
    /// which is not the source index once a `filter` has dropped something, so
    /// every link past the first carries its own counter.
    fn fused_chain(
        &mut self,
        chain: Chain<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Chain { source, adapters, sink } = chain;
        let (srv, sty, sr) = self.expr(source)?;
        let recv = self.materialise(srv, sty.clone(), sr);
        let Some(base) = recv.local() else {
            return err(self.file, span, "fusing over this expression is not supported yet");
        };
        let Some(src_elem) = sty.inner().clone().into_elem() else {
            return err(self.file, span, "fusing needs an array");
        };
        let src_repr = self.elem_r(&src_elem);

        // Callbacks are evaluated once, before the loop, in source order. One
        // that is built in place has no closure to evaluate, and an arrow
        // expression has nothing observable about evaluating it anyway.
        let mut cbs: Vec<Option<Operand>> = Vec::new();
        for a in &adapters {
            cbs.push(self.callback_value(a.cb())?);
        }
        let sink_cb = match &sink {
            Sink::Reduce { cb, .. } | Sink::ForEach { cb } | Sink::Search { cb, .. } => {
                self.callback_value(cb)?
            }
            Sink::Collect => None,
        };

        // The state the sink accumulates into.
        let out = self.temp(ty.clone(), repr);
        match &sink {
            Sink::Collect => {
                let out_elem = ty.inner().clone().into_elem().unwrap_or(Ty::Num);
                let (size, _) = out_elem.layout(self.elem_r(&out_elem));
                let rv = self.rt_call(
                    "ts_array_new",
                    vec![
                        Operand::Const(Const::Int(size as i64)),
                        Operand::Const(Const::Int(0)),
                        elem_ops_operand(&out_elem),
                    ],
                    ty.clone(),
                    repr,
                );
                self.emit(StmtKind::Assign(Place::Local(out), rv));
            }
            Sink::Reduce { seed, .. } => {
                let (rv, t, r) = self.expr_as(seed, &ty, repr)?;
                let v = self.materialise(rv, t, r);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(v)));
            }
            // A search starts at the answer it gives when nothing matched, so
            // running off the end needs no separate arm.
            Sink::Search { kind, .. } => {
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(kind.miss())),
                ));
            }
            Sink::ForEach { .. } => {}
        }

        // The source index doubles as the first adapter's, because every
        // element reaches it. The rest count for themselves.
        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        let mut counters: Vec<LocalId> = Vec::new();
        for _ in 1..adapters.len() {
            let c = self.body.new_temp(Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(
                Place::Local(c),
                RValue::Use(Operand::Const(Const::Int(0))),
            ));
            counters.push(c);
        }
        let sink_counter = match &sink {
            Sink::ForEach { .. } | Sink::Search { .. } => {
                let c = self.body.new_temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(
                    Place::Local(c),
                    RValue::Use(Operand::Const(Const::Int(0))),
                ));
                Some(c)
            }
            _ => None,
        };

        let head = self.fresh();
        let body_b = self.fresh();
        let step = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.start(body_b);
        let mut val = self.into_temp(
            RValue::Load(Place::Index {
                base,
                index: Box::new(Operand::Copy(Place::Local(idx))),
            }),
            src_elem.clone(),
            src_repr,
        );
        let mut vty = if src_elem.is_num() { Ty::Num } else { src_elem };
        let mut vr = src_repr;

        for (k, a) in adapters.iter().enumerate() {
            let at = match k {
                0 => Operand::Copy(Place::Local(idx)),
                _ => {
                    let c = counters[k - 1];
                    let cur = self.into_temp(
                        RValue::Use(Operand::Copy(Place::Local(c))),
                        Ty::Num,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Assign(
                        Place::Local(c),
                        RValue::Binary(
                            BinOp::Add,
                            Operand::Copy(Place::Local(c)),
                            Operand::Const(Const::Int(1)),
                        ),
                    ));
                    cur
                }
            };
            let feed = [
                (val.clone(), vty.clone(), vr),
                (at.clone(), Ty::Num, Repr::Int),
            ];
            match a {
                Adapter::Map { out: o, .. } => {
                    let (rv, rt, rr) = match cbs[k].clone() {
                        None => self
                            .inline_callback(a.cb(), &feed, o, None)?
                            .expect("a callback with no closure is built in place"),
                        Some(cb) => {
                            let arg = self.coerce(val.clone(), vty.clone(), vr, Repr::F64);
                            let at = self.coerce(at, Ty::Num, Repr::Int, Repr::F64);
                            let rv = self.indirect_call(
                                Callee::Closure(cb),
                                vec![arg, at],
                                o.clone(),
                                Repr::F64,
                            );
                            (rv, o.clone(), Repr::F64)
                        }
                    };
                    val = self.materialise(rv, rt, rr);
                    vty = o.clone();
                    vr = rr;
                }
                Adapter::Filter { .. } => {
                    let rv = match cbs[k].clone() {
                        None => {
                            self.inline_callback(a.cb(), &feed, &Ty::Bool, Some(Repr::Int))?
                                .expect("a callback with no closure is built in place")
                                .0
                        }
                        Some(cb) => {
                            let arg = self.coerce(val.clone(), vty.clone(), vr, Repr::F64);
                            let at = self.coerce(at, Ty::Num, Repr::Int, Repr::F64);
                            self.indirect_call(
                                Callee::Closure(cb),
                                vec![arg, at],
                                Ty::Bool,
                                Repr::Int,
                            )
                        }
                    };
                    let keep = self.materialise(rv, Ty::Bool, Repr::Int);
                    let go = self.fresh();
                    self.terminate(Term::If { cond: keep, then: go, else_: step });
                    self.start(go);
                }
            }
        }

        match (&sink, sink_cb) {
            (Sink::Collect, _) => {
                let er = self.elem_r(&vty);
                let (conv, ct, cr) = self.convert(RValue::Use(val), vty.clone(), vr, &vty, er);
                let v = self.materialise(conv, ct, cr);
                let slot = self.slot_temp(vty.clone(), er, &Operand::Copy(Place::Local(out)));
                let call = self.rt_call(
                    "ts_array_push_slot",
                    vec![Operand::Copy(Place::Local(out))],
                    vty.clone(),
                    er,
                );
                self.emit(StmtKind::Assign(Place::Local(slot), call));
                self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(v)));
            }
            (Sink::Reduce { cb, .. }, closure) => {
                let acc = (Operand::Copy(Place::Local(out)), ty.clone(), repr);
                let rv = match closure {
                    None => {
                        let feed = [acc, (val, vty.clone(), vr)];
                        self.inline_callback(cb, &feed, &ty, Some(repr))?
                            .expect("a callback with no closure is built in place")
                            .0
                    }
                    Some(f) => {
                        let arg = self.coerce(val, vty.clone(), vr, Repr::F64);
                        self.indirect_call(
                            Callee::Closure(f),
                            vec![acc.0, arg],
                            ty.clone(),
                            repr,
                        )
                    }
                };
                self.emit(StmtKind::Assign(Place::Local(out), rv));
            }
            (Sink::Search { cb, kind }, closure) => {
                let c = sink_counter.expect("a search counts");
                let at =
                    self.into_temp(RValue::Use(Operand::Copy(Place::Local(c))), Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(
                    Place::Local(c),
                    RValue::Binary(
                        BinOp::Add,
                        Operand::Copy(Place::Local(c)),
                        Operand::Const(Const::Int(1)),
                    ),
                ));
                let rv = match closure {
                    None => {
                        let feed = [(val.clone(), vty.clone(), vr), (at.clone(), Ty::Num, Repr::Int)];
                        self.inline_callback(cb, &feed, &Ty::Bool, Some(Repr::Int))?
                            .expect("a callback with no closure is built in place")
                            .0
                    }
                    Some(f) => {
                        let idx = self.coerce(at.clone(), Ty::Num, Repr::Int, Repr::F64);
                        let arg = self.coerce(val.clone(), vty.clone(), vr, Repr::F64);
                        self.indirect_call(
                            Callee::Closure(f),
                            vec![arg, idx],
                            Ty::Bool,
                            Repr::Int,
                        )
                    }
                };
                let answer = self.materialise(rv, Ty::Bool, Repr::Int);
                let hit = self.fresh();
                let miss = self.fresh();
                // `every` stops on the callback that says no, so its two arms
                // are the other way round.
                if kind.stops_on() {
                    self.terminate(Term::If { cond: answer, then: hit, else_: miss });
                } else {
                    self.terminate(Term::If { cond: answer, then: miss, else_: hit });
                }
                self.start(hit);
                let found = match kind {
                    Search::Some => (RValue::Use(Operand::Const(Const::Bool(true))), Ty::Bool, Repr::Int),
                    Search::Every => (RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int),
                    Search::FindIndex => (RValue::Use(at), Ty::Num, Repr::Int),
                    Search::Find => (RValue::Use(val), vty.clone(), vr),
                };
                let (conv, _, _) = self.convert(found.0, found.1, found.2, &ty, repr);
                self.emit(StmtKind::Assign(Place::Local(out), conv));
                self.terminate(Term::Goto(exit));
                self.start(miss);
            }
            (Sink::ForEach { cb }, closure) => {
                let c = sink_counter.expect("forEach counts");
                let cur =
                    self.into_temp(RValue::Use(Operand::Copy(Place::Local(c))), Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(
                    Place::Local(c),
                    RValue::Binary(
                        BinOp::Add,
                        Operand::Copy(Place::Local(c)),
                        Operand::Const(Const::Int(1)),
                    ),
                ));
                let rv = match closure {
                    None => {
                        let feed = [(val, vty.clone(), vr), (cur, Ty::Num, Repr::Int)];
                        self.inline_callback(cb, &feed, &Ty::Void, Some(Repr::Int))?
                            .expect("a callback with no closure is built in place")
                            .0
                    }
                    Some(f) => {
                        let cur = self.coerce(cur, Ty::Num, Repr::Int, Repr::F64);
                        let arg = self.coerce(val, vty.clone(), vr, Repr::F64);
                        self.indirect_call(
                            Callee::Closure(f),
                            vec![arg, cur],
                            Ty::Void,
                            Repr::Int,
                        )
                    }
                };
                self.emit(StmtKind::Eval(rv));
            }
        }
        self.terminate(Term::Goto(step));

        self.start(step);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(idx)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));

        self.start(exit);
        if matches!(sink, Sink::ForEach { .. }) {
            return Ok((RValue::Use(Operand::Const(Const::Undef)), ty, repr));
        }
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }

    /// The closure a fused chain has to build for a callback, or `None` where
    /// the body is built in place instead and there is nothing to allocate.
    fn callback_value(&mut self, cb: &'a Expression<'a>) -> R<Option<Operand>> {
        if self.inlinable_callback(cb) {
            return Ok(None);
        }
        let (rv, t, r) = self.expr(cb)?;
        Ok(Some(self.materialise(rv, t, r)))
    }

    /// Build a fusable callback's body where the call would have gone.
    ///
    /// `pure_lambda` has already restricted these to an inline arrow or
    /// function whose body contains no call and no assignment, so the body is
    /// an expression over its parameters and whatever the enclosing frame
    /// already holds. Binding the parameters to the loop's own locals and
    /// building that expression removes the closure, the call, and the
    /// widening the closure ABI would otherwise impose on every element: a
    /// number crosses that boundary as a double, so an integer payload would
    /// pay a conversion each way per element per link.
    ///
    /// `None` means the callback is not one of the shapes this handles and the
    /// caller should fall back to calling it.
    fn inline_callback(
        &mut self,
        cb: &'a Expression<'a>,
        args: &[(Operand, Ty, Repr)],
        want: &Ty,
        wr: Option<Repr>,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let Some((params, body)) = self.inlinable_shape(cb) else { return Ok(None) };
        for (p, (val, ty, repr)) in params.items.iter().zip(args) {
            let BindingPattern::BindingIdentifier(id) = &p.pattern else { unreachable!() };
            let Some(sym) = self.sym_of(id) else { unreachable!() };
            let pty = self.var_ty(sym);
            let prepr = self.var_repr(sym);
            let l = self.body.new_local(pty.clone(), prepr, Some(id.name.to_string()));
            let (rv, _, _) =
                self.convert(RValue::Use(val.clone()), ty.clone(), *repr, &pty, prepr);
            self.emit(StmtKind::Assign(Place::Local(l), rv));
            self.vars.insert(sym, l);
        }
        let (rv, t, r) = self.expr(body)?;
        let wr = wr.unwrap_or(r);
        Ok(Some(self.convert(rv, t, r, want, wr)))
    }

    fn inlinable_callback(&self, cb: &'a Expression<'a>) -> bool {
        self.inlinable_shape(cb).is_some()
    }

    /// The parameters and single body expression of a callback that can be
    /// built in place, or `None` where one of the shapes rules it out.
    fn inlinable_shape(
        &self,
        cb: &'a Expression<'a>,
    ) -> Option<(&'a FormalParameters<'a>, &'a Expression<'a>)> {
        let (params, body) = match cb.without_parentheses() {
            Expression::ArrowFunctionExpression(f) if !f.r#async => {
                let body = match &f.body {
                    ArrowFunctionBody::FunctionBody(b) => single_return(&b.statements),
                    other => other.as_expression(),
                };
                (&f.params, body?)
            }
            Expression::FunctionExpression(f) if !f.r#async && !f.generator => {
                let body = f.body.as_ref().and_then(|b| single_return(&b.statements))?;
                (&f.params, body)
            }
            _ => return None,
        };
        // A parameter the callback shares with a closure of its own lives in a
        // cell, and there is no cell here to share.
        for p in params.items.iter() {
            let BindingPattern::BindingIdentifier(id) = &p.pattern else { return None };
            match self.sym_of(id) {
                Some(s) if !self.a.boxed.contains(&s) => {}
                _ => return None,
            }
        }
        Some((params, body))
    }

    /// Whether this call is the end of a chain of array adapters worth fusing,
    /// and if so what the chain is.
    ///
    /// `a.map(f).filter(g).reduce(h, 0)` is three loops and two arrays nobody
    /// ever sees. Fusing them is only sound if the callbacks cannot observe one
    /// another, because unfused runs every `f` before any `g` and fused
    /// interleaves them. `pure_lambda` is what decides that, conservatively.
    fn fusable(
        &self,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
    ) -> Option<Chain<'a>> {
        let sink = match m.property.name.as_str() {
            "map" | "filter" => Sink::Collect,
            "reduce" => Sink::Reduce {
                cb: c.arguments.first()?.as_expression()?,
                seed: c.arguments.get(1)?.as_expression()?,
            },
            "forEach" => Sink::ForEach { cb: c.arguments.first()?.as_expression()? },
            prop @ ("some" | "every" | "find" | "findIndex") => Sink::Search {
                cb: c.arguments.first()?.as_expression()?,
                kind: match prop {
                    "some" => Search::Some,
                    "every" => Search::Every,
                    "find" => Search::Find,
                    _ => Search::FindIndex,
                },
            },
            _ => return None,
        };
        // For `map` and `filter` the outermost call is itself an adapter.
        let mut adapters: Vec<Adapter<'a>> = Vec::new();
        let mut cur: &'a Expression<'a> = &m.object;
        if matches!(sink, Sink::Collect) {
            adapters.push(self.adapter_of(c, m)?);
        }
        while let Expression::CallExpression(inner) = cur.without_parentheses() {
            let Expression::StaticMemberExpression(im) = &inner.callee else { break };
            if !matches!(im.property.name.as_str(), "map" | "filter") {
                break;
            }
            let Some(a) = self.adapter_of(inner, im) else { break };
            adapters.push(a);
            cur = &im.object;
        }
        // One adapter and a collecting sink is already one loop.
        let loops = adapters.len() + usize::from(!matches!(sink, Sink::Collect));
        if loops < 2 {
            return None;
        }
        if !matches!(self.node_ty(cur.node_id()).inner(), Ty::Array(_)) {
            return None;
        }
        let ok = adapters.iter().all(|a| self.pure_lambda(a.cb()))
            && match &sink {
                Sink::Collect => true,
                Sink::Reduce { cb, .. } | Sink::ForEach { cb } | Sink::Search { cb, .. } => {
                    self.pure_lambda(cb)
                }
            };
        if !ok {
            return None;
        }
        adapters.reverse();
        Some(Chain { source: cur, adapters, sink })
    }

    fn adapter_of(
        &self,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
    ) -> Option<Adapter<'a>> {
        let cb = c.arguments.first()?.as_expression()?;
        if !matches!(self.node_ty(m.object.node_id()).inner(), Ty::Array(_)) {
            return None;
        }
        match m.property.name.as_str() {
            "map" => {
                let out = self.node_ty(c.node_id()).inner().clone().into_elem()?;
                Some(Adapter::Map { cb, out })
            }
            "filter" => Some(Adapter::Filter { cb }),
            _ => None,
        }
    }

    /// A callback nothing else can notice running.
    ///
    /// Deliberately narrow: an inline arrow or function whose body only reads
    /// and computes. A call inside it could do anything, and an assignment
    /// could be seen by the next adapter, so both rule it out. That still
    /// covers what a chain is normally written with.
    fn pure_lambda(&self, e: &Expression<'a>) -> bool {
        let pure_expr = |e: &Expression<'a>| self.pure_expr(e);
        fn pure_stmt_of<'x>(
            pure_expr: &impl Fn(&Expression<'x>) -> bool,
            s: &Statement<'x>,
        ) -> bool {
            match s {
                Statement::ReturnStatement(r) => {
                    r.argument.as_ref().map(pure_expr).unwrap_or(true)
                }
                Statement::IfStatement(i) => {
                    pure_expr(&i.test)
                        && pure_stmt_of(pure_expr, &i.consequent)
                        && i.alternate.as_ref().map(|a| pure_stmt_of(pure_expr, a)).unwrap_or(true)
                }
                Statement::BlockStatement(b) => {
                    b.body.iter().all(|x| pure_stmt_of(pure_expr, x))
                }
                Statement::EmptyStatement(_) => true,
                _ => false,
            }
        }
        match e.without_parentheses() {
            Expression::ArrowFunctionExpression(f) => {
                if f.r#async {
                    return false;
                }
                match &f.body {
                    ArrowFunctionBody::FunctionBody(b) => {
                        b.statements.iter().all(|s| pure_stmt_of(&pure_expr, s))
                    }
                    other => other.as_expression().map(&pure_expr).unwrap_or(false),
                }
            }
            Expression::FunctionExpression(f) => match &f.body {
                Some(b) if !f.r#async && !f.generator => {
                    b.statements.iter().all(|s| pure_stmt_of(&pure_expr, s))
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// An expression a fused callback may contain: one that computes a value
    /// and leaves nothing behind for another callback to notice.
    ///
    /// Allocating is not an effect here, because no callback can observe
    /// another's allocation. Reading the clock or the random source is, since
    /// interleaving changes which value each callback is handed.
    fn pure_expr(&self, e: &Expression<'a>) -> bool {
        self.pure_expr_inner(e)
    }

    fn pure_expr_inner(&self, e: &Expression<'a>) -> bool {
        {
            let pure_expr = |x: &Expression<'a>| self.pure_expr_inner(x);
            match e.without_parentheses() {
                Expression::NumericLiteral(_)
                | Expression::StringLiteral(_)
                | Expression::BooleanLiteral(_)
                | Expression::NullLiteral(_)
                | Expression::Identifier(_)
                | Expression::ThisExpression(_) => true,
                Expression::TemplateLiteral(t) => t.expressions.iter().all(pure_expr),
                Expression::BinaryExpression(b) => pure_expr(&b.left) && pure_expr(&b.right),
                Expression::LogicalExpression(l) => pure_expr(&l.left) && pure_expr(&l.right),
                Expression::UnaryExpression(u) => {
                    u.operator != UnaryOperator::Delete && pure_expr(&u.argument)
                }
                Expression::ConditionalExpression(c) => {
                    pure_expr(&c.test) && pure_expr(&c.consequent) && pure_expr(&c.alternate)
                }
                Expression::StaticMemberExpression(m) => pure_expr(&m.object),
                Expression::ComputedMemberExpression(m) => {
                    pure_expr(&m.object) && pure_expr(&m.expression)
                }
                Expression::TSAsExpression(a) => pure_expr(&a.expression),
                Expression::TSSatisfiesExpression(a) => pure_expr(&a.expression),
                Expression::TSNonNullExpression(a) => pure_expr(&a.expression),
                Expression::CallExpression(c) => {
                    self.pure_call(c) && c.arguments.iter().all(|a| {
                        a.as_expression().map(&pure_expr).unwrap_or(false)
                    })
                }
                _ => false,
            }
        }
    }

    /// A call that computes its answer from its arguments and does nothing
    /// else. The receiver's type is what decides it, because the name alone
    /// says nothing: `push` on an array mutates and `padStart` on a string
    /// does not.
    fn pure_call(&self, c: &CallExpression<'a>) -> bool {
        let Expression::StaticMemberExpression(m) = &c.callee else { return false };
        let prop = m.property.name.as_str();
        // `Math` and `Number` are names nothing in the program bound.
        if let Expression::Identifier(obj) = &m.object {
            if self.sym_of_ref(obj).is_none() {
                return match obj.name.as_str() {
                    // Every other `Math` entry is a function of its arguments.
                    // `random` is the one that is not, and interleaving would
                    // change which value each callback is handed.
                    "Math" => prop != "random",
                    "Number" => true,
                    _ => false,
                };
            }
        }
        if !self.pure_expr_inner(&m.object) {
            return false;
        }
        match self.node_ty(m.object.node_id()).inner() {
            // Every entry in these two tables answers from its arguments and
            // leaves the receiver alone.
            Ty::Str => crate::api::find("String.prototype", prop).is_some(),
            Ty::Num => crate::api::find("Number.prototype", prop).is_some(),
            _ => false,
        }
    }

    /// Call a method on a receiver that has already been evaluated.
    fn method_on(
        &mut self,
        receiver: (Operand, Ty, Repr),
        prop: &str,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let (recv, ot, _) = receiver;
        let prop = prop.to_string();
        let base = ot.inner().clone();
        let m_span = span;

        // A `Custom` member is in the table for its signature, which is where
        // the arity bug lives, and falls through to the arm below for its
        // lowering, which is control flow rather than a call.
        if let Some(m) = crate::api::method(&base, &prop) {
            if !matches!(m.lower, crate::api::Lower::Custom) {
                return self.table_method(m, recv, &base, c, ty, repr, m_span);
            }
        }

        // A method on a `Console` is the global's, run against that object's
        // own streams: bind it, run the same walk `console` runs, and put the
        // previous one back. One implementation, which is what node has too.
        if matches!(base, Ty::Console) {
            let was = self.rt_call("ts_console_bind", vec![recv], Ty::Undef, Repr::F64);
            let was = self.into_temp(was, Ty::Undef, Repr::F64);
            let out = self.console_member(&prop, c, m_span)?;
            let back = self.rt_call("ts_console_unbind", vec![was], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(back));
            return Ok(out);
        }

        match &base {
            Ty::Array(elem) => {
                let e = (**elem).clone();
                return self.array_method(&prop, recv, &e, c, ty, repr, m_span);
            }
            Ty::TypedArray(_) => {
                return self.bytes_method(&prop, recv, c, ty, repr, m_span);
            }
            Ty::Map(..) | Ty::Set(_) => {
                return self.collection_method(&prop, recv, &base, c, ty, repr, m_span)
            }
            Ty::Iter(elem) => {
                if prop != "next" {
                    return err(self.file, m_span, format!("`{base}` has no method `{prop}`"));
                }
                let e = (**elem).clone();
                return self.iter_next(recv, e, ty, m_span);
            }
            Ty::Gen(elem) => {
                if prop != "next" {
                    return err(self.file, m_span, format!("`{base}` has no method `{prop}`"));
                }
                let e = (**elem).clone();
                return self.gen_next(recv, e, ty, m_span);
            }
            Ty::Group(elem) => {
                let e = (**elem).clone();
                match prop.as_str() {
                    "spawn" => {
                        let want = Ty::Fn(Box::new(crate::ty::FnTy {
                            params: vec![],
                            ret: Ty::Promise(Box::new(e.clone())),
                        }));
                        let args = self.args_as(c, std::slice::from_ref(&want), &[Repr::F64])?;
                        let Some(f) = args.into_iter().next() else {
                            return err(self.file, m_span, "`spawn` needs a function to run");
                        };
                        // Armed before the call and taken down by `ts_group_add`
                        // either way: the task the closure starts is adopted by
                        // the group rather than by whoever called `spawn`, so it
                        // outlives the body that spawned it and is still
                        // reachable when the group is joined.
                        let arm = self.rt_call(
                            "ts_group_spawning",
                            vec![recv.clone()],
                            Ty::Void,
                            Repr::Int,
                        );
                        self.emit(StmtKind::Eval(arm));
                        let pty = Ty::Promise(Box::new(e));
                        let call = self.indirect_call(Callee::Closure(f), Vec::new(), pty.clone(), Repr::F64);
                        let p = self.materialise(call, pty, Repr::F64);
                        let rv = self.rt_call("ts_group_add", vec![recv, p], Ty::Void, Repr::Int);
                        return Ok((rv, Ty::Void, Repr::Int));
                    }
                    "collect" => {
                        let arr = Ty::Array(Box::new(e));
                        let got = self.rt_call("ts_group_collect", vec![recv], arr.clone(), Repr::F64);
                        let v = self.materialise(got, arr.clone(), Repr::F64);
                        // The results are in hand and the signature says a
                        // promise, so one is made around them. The promise
                        // takes a reference of its own and the local dies here,
                        // which is the ordinary shape rather than a hand-over.
                        let pty = Ty::Promise(Box::new(arr.clone()));
                        let rv = self.rt_call(
                            "ts_promise_resolved_obj",
                            vec![v, Operand::Const(Const::ElemOps(arr))],
                            pty.clone(),
                            Repr::F64,
                        );
                        return Ok((rv, pty, Repr::F64));
                    }
                    _ => {
                        return err(self.file, m_span, format!("`{base}` has no method `{prop}`"))
                    }
                }
            }
            Ty::Controller | Ty::Signal => {
                match prop.as_str() {
                    "abort" => {
                        let want = Ty::Class("Error".into());
                        let args = self.args_as(c, std::slice::from_ref(&want), &[Repr::F64])?;
                        let Some(reason) = args.into_iter().next() else {
                            return err(self.file, m_span, "`abort` needs a reason");
                        };
                        let rv = self.rt_call(
                            "ts_signal_abort",
                            vec![recv, reason, Operand::Const(Const::ElemOps(want))],
                            Ty::Void,
                            Repr::Int,
                        );
                        return Ok((rv, Ty::Void, Repr::Int));
                    }
                    // Standard where it throws, and the point at which the
                    // running task says this signal governs it. See the
                    // runtime's cancellation section for why that is here
                    // rather than at every `await` in a function that happens
                    // to take a signal.
                    "throwIfAborted" => {
                        let rv = self.rt_call("ts_signal_check", vec![recv], Ty::Void, Repr::Int);
                        return Ok((rv, Ty::Void, Repr::Int));
                    }
                    _ => {
                        return err(self.file, m_span, format!("`{base}` has no method `{prop}`"))
                    }
                }
            }
            // The value and the name of every pair, in order, which is the
            // two snapshots walked together. The callback takes them that way
            // round, which is the standard's order and the opposite of the
            // one a reader expects.
            Ty::SearchParams if prop == "forEach" => {
                let Some(arg) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, m_span, "`forEach` needs a callback");
                };
                let (frv, fty, fr) = self.expr(arg)?;
                let cb = self.materialise(frv, fty, fr);
                let arr_ty = Ty::Array(Box::new(Ty::Str));
                let krv =
                    self.rt_call("ts_params_keys", vec![recv.clone()], arr_ty.clone(), Repr::F64);
                let keys = self.materialise(krv, arr_ty.clone(), Repr::F64);
                let vrv = self.rt_call("ts_params_values", vec![recv], arr_ty.clone(), Repr::F64);
                let vals = self.materialise(vrv, arr_ty, Repr::F64);
                let (Some(kbase), Some(vbase)) = (keys.local(), vals.local()) else {
                    return err(self.file, m_span, "`forEach` on this expression is not supported yet in the MIR builder");
                };
                let len = self.into_temp(RValue::Len(keys.clone()), Ty::Num, Repr::Int);
                let idx = self.body.new_temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(
                    Place::Local(idx),
                    RValue::Use(Operand::Const(Const::Int(0))),
                ));
                let head = self.fresh();
                let body_b = self.fresh();
                let exit = self.fresh();
                self.terminate(Term::Goto(head));
                self.start(head);
                let more = self.into_temp(
                    RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::If { cond: more, then: body_b, else_: exit });
                self.start(body_b);
                let at = || Box::new(Operand::Copy(Place::Local(idx)));
                let kv = self.into_temp(
                    RValue::Load(Place::Index { base: kbase, index: at() }),
                    Ty::Str,
                    Repr::F64,
                );
                let vv = self.into_temp(
                    RValue::Load(Place::Index { base: vbase, index: at() }),
                    Ty::Str,
                    Repr::F64,
                );
                let call = self.indirect_call(
                    Callee::Closure(cb.clone()),
                    vec![vv, kv],
                    Ty::Void,
                    Repr::F64,
                );
                self.emit(StmtKind::Eval(call));
                self.emit(StmtKind::Assign(
                    Place::Local(idx),
                    RValue::Binary(
                        BinOp::Add,
                        Operand::Copy(Place::Local(idx)),
                        Operand::Const(Const::Int(1)),
                    ),
                ));
                self.terminate(Term::Goto(head));
                self.start(exit);
                return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
            }
            // The three snapshots of a query, which are two arrays and the
            // zip of them: `entries` needs the tuple layout and the other two
            // are the arrays behind an iterator.
            Ty::SearchParams
                if matches!(prop.as_str(), "keys" | "values" | "entries") =>
            {
                let arr = if prop == "entries" {
                    let pair = Ty::Tuple(vec![Ty::Str, Ty::Str]);
                    let arr_ty = Ty::Array(Box::new(pair));
                    let rv = self.zip_entries(
                        recv,
                        "ts_params_keys",
                        "ts_params_values",
                        &Ty::Str,
                        &Ty::Str,
                        m_span,
                    )?;
                    self.materialise(rv, arr_ty, Repr::F64)
                } else {
                    let helper =
                        if prop == "keys" { "ts_params_keys" } else { "ts_params_values" };
                    let arr_ty = Ty::Array(Box::new(Ty::Str));
                    let rv = self.rt_call(helper, vec![recv], arr_ty.clone(), Repr::F64);
                    self.materialise(rv, arr_ty, Repr::F64)
                };
                let rv = self.rt_call("ts_iter_new", vec![arr], ty.clone(), repr);
                return Ok((rv, ty, repr));
            }
            Ty::StreamReader(elem) if prop == "read" => {
                let e = (**elem).clone();
                return self.agen_next(recv, e, ty, repr, m_span, StepPair::READER);
            }
            // Two branches over one source. The runtime answers an array of
            // two because a tuple is a layout the compiler lays out and it
            // knows nothing about; the pair the signature promises is built
            // here, out of that array.
            Ty::ReadableStream(elem) if prop == "tee" => {
                let branch = Ty::ReadableStream(elem.clone());
                let arr_ty = Ty::Array(Box::new(branch.clone()));
                let rv = self.rt_call("ts_stream_tee", vec![recv], arr_ty.clone(), Repr::F64);
                let arr = self.into_temp(rv, arr_ty, Repr::F64);
                let Some(base) = arr.local() else {
                    return err(self.file, m_span, "teeing this expression is not supported yet in the MIR builder");
                };
                let items = vec![branch.clone(), branch.clone()];
                let Some(&shape) = self.a.tuple_shape.get(&items) else {
                    return err(self.file, m_span, "this tuple type has no layout");
                };
                let mut fields = Vec::new();
                for i in 0..2 {
                    let load = RValue::Load(Place::Index {
                        base,
                        index: Box::new(Operand::Const(Const::Int(i))),
                    });
                    fields.push(self.into_temp(load, branch.clone(), Repr::F64));
                }
                let pair = Ty::Tuple(items);
                return Ok((RValue::Tuple { shape, items: fields }, pair, Repr::F64));
            }
            // What this answers depends on its argument rather than on its
            // receiver, so `infer.rs` decided the type and this only makes the
            // call.
            Ty::ReadableStream(_) if prop == "pipeThrough" => {
                let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, m_span, "`pipeThrough` needs a transform");
                };
                let (rv, aty, arepr) = self.expr(e)?;
                let t = self.materialise(rv, aty, arepr);
                let rv = self.rt_call("ts_stream_pipe_through", vec![recv, t], ty.clone(), Repr::F64);
                return Ok((rv, ty, repr));
            }
            // `decode(bytes, { stream: true })`. The option is read off the
            // literal here, which is what makes a misspelling an error naming
            // it rather than a default nobody asked for.
            Ty::TextDecoder if prop == "decode" => {
                let bytes = match c.arguments.first().and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let (rv, bty, brepr) = self.expr(e)?;
                        self.materialise(rv, bty, brepr)
                    }
                    None => Operand::Const(Const::Undef),
                };
                let opts = c.arguments.get(1).and_then(|a| a.as_expression());
                let stream = self.literal_flag(opts, "stream", m_span)?;
                let rv = self.rt_call(
                    "ts_decoder_decode",
                    vec![recv, bytes, Operand::Const(Const::Bool(stream))],
                    Ty::Str,
                    Repr::F64,
                );
                return Ok((rv, Ty::Str, Repr::F64));
            }
            Ty::AsyncGen(elem) => {
                if prop != "next" {
                    return err(self.file, m_span, format!("`{base}` has no method `{prop}`"));
                }
                let e = (**elem).clone();
                return self.agen_next(recv, e, ty, repr, m_span, StepPair::AGEN);
            }
            Ty::Promise(v) if matches!(prop.as_str(), "then" | "catch" | "finally") => {
                let value = (**v).clone();
                let kind = match prop.as_str() {
                    "then" => Reaction::Then,
                    "catch" => Reaction::Catch,
                    _ => Reaction::Finally,
                };
                let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, m_span, format!("`{prop}` takes a callback"));
                };
                return self.promise_reaction(recv, &value, e, &ty, repr, m_span, kind);
            }
            // A string is already itself. These two are in the table for their
            // signatures and lower to the receiver, because a helper that took
            // a reference and handed the same one back would be a call for
            // nothing.
            Ty::Str if matches!(prop.as_str(), "valueOf" | "toString") => {
                return Ok(self.convert(RValue::Use(recv), Ty::Str, Repr::F64, &ty, repr));
            }
            Ty::Num if prop == "valueOf" => {
                let r = self.operand_repr(&recv);
                return Ok(self.convert(RValue::Use(recv), Ty::Num, r, &ty, repr));
            }
            Ty::Class(name) => {
                // A field holding a function is reached through the property
                // and called through the closure it holds, with no receiver.
                if let Some(rv) = self.call_field(&recv, base.clone(), &prop, c, &ty, repr)? {
                    return Ok((rv, ty, repr));
                }
                let Some(sig) = self.a.classes.get(name).and_then(|c| c.methods.get(&prop)).cloned()
                else {
                    return err(self.file, m_span, format!("`{name}` has no method `{prop}`"));
                };
                let mut args = vec![recv.clone()];
                args.extend(self.args_for(c, &sig)?);
                let func = match self.virtual_slot(name, &prop) {
                    Some(slot) => {
                        Callee::Virtual { recv, class: name.clone(), slot }
                    }
                    None => Callee::Static(sig.ll_name.clone()),
                };
                let rv = self.call_with(func, args, ty.clone(), repr);
                return Ok((rv, ty, repr));
            }
            _ => {}
        }
        if let Some(rv) = self.call_field(&recv, base.clone(), &prop, c, &ty, repr)? {
            return Ok((rv, ty, repr));
        }
        err(self.file, m_span, format!("calling `{prop}` on {base} is not supported yet in the MIR builder"))
    }

    /// Call a function held in a field, as `withResolvers().resolve(v)` does.
    /// Answers `None` when the property is not a field of function type, which
    /// leaves the caller to report whatever it was expecting instead.
    fn call_field(
        &mut self,
        recv: &Operand,
        base: Ty,
        prop: &str,
        c: &'a CallExpression<'a>,
        ty: &Ty,
        repr: Repr,
    ) -> R<Option<RValue>> {
        // A field the checker has established holds a function. It may be
        // optional, in which case the call arrived as `o.m?.()` and the chain
        // above has already tested it; what is left here is the call.
        let callable = |t: &Ty| matches!(t.inner(), Ty::Fn(_));
        let (index, owner, fty) = match &base {
            Ty::Shape(i) => {
                let sh = &self.a.shapes[*i as usize];
                match sh.field(prop) {
                    Some((n, f)) if callable(&f.ty) => {
                        (n, FieldOwner::Shape(*i), f.ty.inner().clone())
                    }
                    _ => return Ok(None),
                }
            }
            Ty::Class(name) => {
                let Some(info) = self.a.classes.get(name) else { return Ok(None) };
                match info.field(prop) {
                    Some((n, f)) if callable(&f.ty) => {
                        (n, FieldOwner::Class(name.clone()), f.ty.inner().clone())
                    }
                    _ => return Ok(None),
                }
            }
            _ => return Ok(None),
        };
        let Some(l) = recv.local() else {
            return err(self.file, c.span, "this call needs its receiver in a local");
        };
        let held = self.into_temp(
            RValue::Load(Place::Field { base: l, index: index as u32, owner }),
            fty.clone(),
            Repr::F64,
        );
        let Ty::Fn(sig) = fty else { return Ok(None) };
        let mut args = Vec::new();
        for (arg, want) in c.arguments.iter().zip(&sig.params) {
            let Some(e) = arg.as_expression() else {
                return err(self.file, c.span, "spread into a field call is not supported");
            };
            // A closure's ABI passes every number as a double, so the
            // argument is produced as one whatever the callee holds it as.
            let (rv, t, r) = self.expr_as(e, want, Repr::F64)?;
            args.push(self.materialise(rv, t, r));
        }
        Ok(Some(self.indirect_call(Callee::Closure(held), args, ty.clone(), repr)))
    }

    /// `it.next()` yields `{ done, value }`. The runtime hands back the slot
    /// the cursor sits on, or null once it has run out, so which of the two it
    /// is decides both fields.
    /// One step of a generator, as the `{ value, done }` object JavaScript
    /// hands back.
    ///
    /// Unlike an iterator, which walks a snapshot the runtime already built,
    /// this runs the program's own code up to the next `yield`. The value
    /// comes back as raw bits because one helper serves every yielded type.
    fn gen_next(&mut self, recv: Operand, elem: Ty, ty: Ty, span: Span) -> R<(RValue, Ty, Repr)> {
        let Ty::Shape(idx) = ty.inner().clone() else {
            return err(self.file, span, "a generator result needs an object type");
        };
        let Some(shape) = self.a.shapes.get(idx as usize).cloned() else {
            return err(self.file, span, "unknown object layout");
        };
        let call = self.rt_call("ts_gen_next", vec![recv.clone()], Ty::Bool, Repr::Int);
        let got = self.into_temp(call, Ty::Bool, Repr::Int);
        let done = self.into_temp(
            RValue::Unary(UnOp::Not, got.clone()),
            Ty::Bool,
            Repr::Int,
        );

        let vty = elem.clone().opt();
        let value = self.temp(vty.clone(), Repr::F64);
        let some = self.fresh();
        let fin = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond: got, then: some, else_: fin });

        self.start(some);
        let bits = self.into_temp(
            self.rt_call_args("ts_gen_value", vec![recv]),
            Ty::Num,
            Repr::Int,
        );
        self.used_rt.insert("ts_gen_value");
        let raw = self.into_temp(RValue::FromBits(bits, elem.clone()), elem.clone(), Repr::F64);
        let (conv, _, _) = self.convert(RValue::Use(raw), elem, Repr::F64, &vty, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(value), conv));
        self.terminate(Term::Goto(join));

        self.start(fin);
        self.emit(StmtKind::Assign(
            Place::Local(value),
            RValue::Use(Operand::Const(Const::Undef)),
        ));
        self.terminate(Term::Goto(join));

        self.start(join);
        let fields: Vec<Operand> = shape
            .fields
            .iter()
            .map(|f| {
                if f.name == "done" {
                    done.clone()
                } else {
                    Operand::Copy(Place::Local(value))
                }
            })
            .collect();
        Ok((RValue::Object { shape: idx, fields }, ty, Repr::F64))
    }

    /// `it.next()` on an async generator: `Promise<{ value, done }>`.
    ///
    /// The step itself is a promise, and the `{ value, done }` object cannot
    /// be built until it settles, which may be several turns away. So this is
    /// a reaction on the step promise, hand-built the way `then` is: there is
    /// no source for it, and everything after it is the ordinary coroutine
    /// pipeline.
    fn agen_next(
        &mut self,
        recv: Operand,
        elem: Ty,
        ty: Ty,
        repr: Repr,
        span: Span,
        step: StepPair,
    ) -> R<(RValue, Ty, Repr)> {
        let Ty::Promise(result) = ty.inner().clone() else {
            return err(self.file, span, "`next` on an async generator answers with a promise");
        };
        let result = *result;
        let Ty::Shape(idx) = result.inner().clone() else {
            return err(self.file, span, "an async generator result needs an object type");
        };
        let step_ty = Ty::Promise(Box::new(elem.clone()));
        let next = self.rt_call(step.next, vec![recv], step_ty.clone(), Repr::F64);
        let next = self.materialise(next, step_ty.clone(), Repr::F64);
        self.used_rt.insert(step.next);

        let frame_idx = self.frames.len() as u32;
        self.frames.push(vec![FrameSlot { ll: "ptr", ty: step_ty.clone(), cell: false }]);
        let name = format!("ts.agen.step.{frame_idx}");

        let saved = self.swap_out();
        let built = self.agen_next_body(&name, frame_idx, &step_ty, &elem, &result, idx, step);
        self.swap_in(saved);
        self.extra.push(built?);

        let fr = self.into_temp(
            RValue::Call {
                func: Callee::Runtime("ts_alloc"),
                args: vec![Operand::Const(Const::FrameSize(frame_idx))],
            },
            Ty::Undef,
            Repr::F64,
        );
        self.used_rt.insert("ts_alloc");
        let Some(fr_l) = fr.local() else {
            return err(self.file, span, "the step frame needs a local");
        };
        self.emit(StmtKind::Assign(
            Place::Field { base: fr_l, index: 0, owner: FieldOwner::Frame(frame_idx) },
            RValue::Use(next),
        ));
        let src = self.into_temp(
            RValue::Load(Place::Field { base: fr_l, index: 0, owner: FieldOwner::Frame(frame_idx) }),
            step_ty,
            Repr::F64,
        );
        self.used_rt.insert("ts_spawn_reaction");
        let call = self.rt_call(
            "ts_spawn_reaction",
            vec![
                Operand::Const(Const::FnRef(format!("{name}.body"))),
                fr,
                Operand::Const(Const::FnRef(format!("ts.drop.Frame.{frame_idx}"))),
                Operand::Const(Const::ElemOps(result)),
                src,
            ],
            ty.clone(),
            Repr::F64,
        );
        Ok((call, ty.clone(), repr))
    }

    /// Await the step, then build what `next()` answers with.
    fn agen_next_body(
        &mut self,
        name: &str,
        frame: u32,
        step_ty: &Ty,
        elem: &Ty,
        result: &Ty,
        shape_idx: u32,
        step: StepPair,
    ) -> R<Body> {
        let Some(shape) = self.a.shapes.get(shape_idx as usize).cloned() else {
            return err(self.file, Span::default(), "unknown object layout");
        };
        self.body = Body::new(format!("{name}.body"), (result.clone(), Repr::F64));
        self.body.is_async = true;
        self.body.coroutine = Some(Coroutine { frame, param_lls: vec!["ptr"], state_slot: None });
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();
        self.cleanups.clear();

        let fr = self.body.new_local(Ty::Undef, Repr::F64, Some("frame".into()));
        self.body.params.push(fr);
        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);

        let p = self.body.new_local(step_ty.clone(), Repr::F64, Some("step".into()));
        self.emit(StmtKind::Assign(
            Place::Local(p),
            RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(frame) }),
        ));

        let bits = self.body.new_temp(Ty::Num, Repr::Int);
        let after = self.fresh();
        let unwind = self.unwind_target();
        self.terminate(Term::Await {
            promise: Operand::Copy(Place::Local(p)),
            dest: Some(Place::Local(bits)),
            ret: after,
            unwind,
        });

        self.start(after);
        let done = self.into_temp(
            self.rt_call_args(step.done, vec![Operand::Copy(Place::Local(p))]),
            Ty::Bool,
            Repr::Int,
        );
        self.used_rt.insert(step.done);
        let vty = elem.clone().opt();
        let value = self.temp(vty.clone(), Repr::F64);
        let some = self.fresh();
        let fin = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond: done.clone(), then: fin, else_: some });

        self.start(some);
        let raw = self.into_temp(
            RValue::FromBits(Operand::Copy(Place::Local(bits)), elem.clone()),
            elem.clone(),
            Repr::F64,
        );
        let (conv, _, _) = self.convert(RValue::Use(raw), elem.clone(), Repr::F64, &vty, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(value), conv));
        self.terminate(Term::Goto(join));

        self.start(fin);
        self.emit(StmtKind::Assign(
            Place::Local(value),
            RValue::Use(Operand::Const(Const::Undef)),
        ));
        self.terminate(Term::Goto(join));

        self.start(join);
        let fields: Vec<Operand> = shape
            .fields
            .iter()
            .map(|f| {
                if f.name == "done" {
                    done.clone()
                } else {
                    Operand::Copy(Place::Local(value))
                }
            })
            .collect();
        let obj = self.into_temp(RValue::Object { shape: shape_idx, fields }, result.clone(), Repr::F64);
        self.terminate(Term::Return(Some(obj)));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    fn iter_next(&mut self, recv: Operand, elem: Ty, ty: Ty, span: Span) -> R<(RValue, Ty, Repr)> {
        let Ty::Shape(idx) = ty.inner().clone() else {
            return err(self.file, span, "an iterator result needs an object type");
        };
        let Some(shape) = self.a.shapes.get(idx as usize).cloned() else {
            return err(self.file, span, "unknown object layout");
        };
        // The payload is one eight-byte slot whatever it holds, which is what
        // lets one helper serve every element type.
        let slot = self.slot_temp(elem.clone(), Repr::F64, &recv);
        let call = self.rt_call("ts_iter_next_slot", vec![recv], elem.clone(), Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(slot), call));
        let done = self.into_temp(
            RValue::Binary(
                BinOp::Eq,
                Operand::Copy(Place::Local(slot)),
                Operand::Const(Const::Undef),
            ),
            Ty::Bool,
            Repr::Int,
        );

        let vty = elem.clone().opt();
        let value = self.temp(vty.clone(), Repr::F64);
        let some = self.fresh();
        let fin = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond: done.clone(), then: fin, else_: some });

        self.start(some);
        let raw = self.into_temp(RValue::Load(Place::Cell(slot)), elem.clone(), Repr::F64);
        let (conv, _, _) = self.convert(RValue::Use(raw), elem, Repr::F64, &vty, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(value), conv));
        self.terminate(Term::Goto(join));

        self.start(fin);
        self.emit(StmtKind::Assign(
            Place::Local(value),
            RValue::Use(Operand::Const(Const::Undef)),
        ));
        self.terminate(Term::Goto(join));

        self.start(join);
        let fields: Vec<Operand> = shape
            .fields
            .iter()
            .map(|f| {
                if f.name == "done" {
                    done.clone()
                } else {
                    Operand::Copy(Place::Local(value))
                }
            })
            .collect();
        Ok((RValue::Object { shape: idx, fields }, ty, Repr::F64))
    }

    // ------------------------------------------------ member access

    /// `a?.b.c` stops at the first nullish link and yields undefined for the
    /// whole chain, rather than for that one step. The bail block is shared by
    /// every link, so a chain of any length is one branch per link and one
    /// join at the end.
    fn chain(&mut self, c: &'a ChainExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = c.node_id();
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        let out = self.temp(ty.clone(), repr);
        let bail = self.fresh();
        let join = self.fresh();

        let inner = self.chain_element(&c.expression, bail)?;
        let (irv, ity, ir) = inner;
        let (conv, _, _) = self.convert(irv, ity, ir, &ty, repr);
        self.emit(StmtKind::Assign(Place::Local(out), conv));
        self.terminate(Term::Goto(join));

        self.start(bail);
        self.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::Undef)),
        ));
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }

    fn chain_element(
        &mut self,
        e: &'a ChainElement<'a>,
        bail: BlockId,
    ) -> R<(RValue, Ty, Repr)> {
        match e {
            ChainElement::StaticMemberExpression(m) => {
                let base = self.chain_base(&m.object, m.optional, bail)?;
                self.member_on(base, m.property.name.as_str(), m.node_id(), m.span)
            }
            ChainElement::ComputedMemberExpression(m) => {
                let base = self.chain_base(&m.object, m.optional, bail)?;
                self.index_on(base, &m.expression, m.node_id(), m.span)
            }
            ChainElement::CallExpression(call) => {
                if let Expression::StaticMemberExpression(m) = &call.callee {
                    let base = self.chain_base(&m.object, m.optional, bail)?;
                    // `o.m?.()` puts the link on the property rather than on
                    // the object in front of it, so what is tested is the
                    // function the field holds and not `o`.
                    if call.optional {
                        if let Some(r) = self.optional_field_call(&base, m, call, bail)? {
                            return Ok(r);
                        }
                    }
                    let node = call.node_id();
                    let ty = self.node_ty(node);
                    let repr = self.node_repr(node);
                    return self.method_on(base, m.property.name.as_str(), call, ty, repr, m.span);
                }
                // `f?.(x)`, where the callee is the optional link rather than
                // an object in front of it. The value is tested and the call
                // is on the branch where it is there.
                if call.optional {
                    let (callee, cty, _) = self.chain_base(&call.callee, true, bail)?;
                    let Ty::Fn(f) = cty.inner().clone() else {
                        return err(self.file, call.span, format!("`{cty}` is not callable"));
                    };
                    let args = self.args_as(call, &f.params, &vec![Repr::F64; f.params.len()])?;
                    let Some(place) = callee.place().cloned() else {
                        return err(self.file, call.span, "this call form is not supported yet in the MIR builder");
                    };
                    let rv = self.indirect_call(
                        Callee::Closure(Operand::Copy(place)),
                        args,
                        f.ret.clone(),
                        Repr::F64,
                    );
                    return Ok((rv, f.ret.clone(), Repr::F64));
                }
                self.call(call)
            }
            other => err(self.file, other.span(), "this optional chain is not supported yet in the MIR builder"),
        }
    }

    /// `o.m?.()`, where the property holds a function that may be absent.
    ///
    /// Answers `None` where the property is not an optional function, which is
    /// every other shape of optional call and leaves them to the paths that
    /// already handle them.
    fn optional_field_call(
        &mut self,
        base: &(Operand, Ty, Repr),
        m: &'a StaticMemberExpression<'a>,
        call: &'a CallExpression<'a>,
        bail: BlockId,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let (recv, bty, _) = base;
        let prop = m.property.name.as_str();
        let field = match bty.inner() {
            Ty::Shape(i) => self
                .a
                .shapes
                .get(*i as usize)
                .and_then(|sh| sh.field(prop))
                .map(|(n, f)| (n as u32, FieldOwner::Shape(*i), f.ty.clone())),
            Ty::Class(name) => self
                .a
                .classes
                .get(name)
                .and_then(|ci| ci.field(prop))
                .map(|(n, f)| (n as u32, FieldOwner::Class(name.clone()), f.ty.clone())),
            _ => None,
        };
        let Some((index, owner, fty)) = field else { return Ok(None) };
        if !fty.is_opt() || !matches!(fty.inner(), Ty::Fn(_)) {
            return Ok(None);
        }
        let Some(l) = recv.local() else {
            return err(self.file, m.span, "this optional call is not supported yet in the MIR builder");
        };
        let held = self.into_temp(
            RValue::Load(Place::Field { base: l, index, owner }),
            fty.clone(),
            Repr::F64,
        );
        let nullish = self.is_nullish(held.clone(), &fty);
        let present = self.fresh();
        self.terminate(Term::If { cond: nullish, then: bail, else_: present });
        self.start(present);
        let Ty::Fn(f) = fty.inner().clone() else {
            return err(self.file, m.span, "an optional call needs a function");
        };
        let args = self.args_as(call, &f.params, &vec![Repr::F64; f.params.len()])?;
        let rv = self.indirect_call(Callee::Closure(held), args, f.ret.clone(), Repr::F64);
        Ok(Some((rv, f.ret.clone(), Repr::F64)))
    }

    /// Evaluate the object a link is applied to, jumping to `bail` when the
    /// link is optional and the object is nullish.
    fn chain_base(
        &mut self,
        object: &'a Expression<'a>,
        optional: bool,
        bail: BlockId,
    ) -> R<(Operand, Ty, Repr)> {
        let (rv, ty, repr) = match object {
            Expression::ChainExpression(c) => self.chain_element(&c.expression, bail)?,
            other => self.expr(other)?,
        };
        let o = self.materialise(rv, ty.clone(), repr);
        if !optional {
            return Ok((o, ty, repr));
        }
        let nullish = self.is_nullish(o.clone(), &ty);
        let present = self.fresh();
        self.terminate(Term::If { cond: nullish, then: bail, else_: present });
        self.start(present);
        // Past the test the value cannot be nullish, so the rest of the chain
        // sees the narrowed type.
        Ok((o, ty.inner().clone(), repr))
    }

    fn static_member(&mut self, m: &'a StaticMemberExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = m.node_id();
        let _ty = self.node_ty(node);
        let _repr = self.node_repr(node);
        let prop = m.property.name.as_str();
        if let Some(e) = self.enum_value(&m.object) {
            let Some(v) = self.a.enums[&e].value(prop).cloned() else {
                return err(self.file, m.span, format!("`{e}` has no member `{prop}`"));
            };
            let (rv, t, r) = self.enum_const(&v);
            let node = m.node_id();
            let want = self.node_ty(node);
            let wr = self.node_repr(node);
            return Ok(self.convert(rv, t, r, &want, wr));
        }
        if let Some(c) = self.class_value(&m.object) {
            if let Some((owner, f)) = self.a.static_field(&c, prop) {
                let g = Analysis::static_global(&owner, prop);
                return Ok((RValue::Load(Place::Global(g)), f.ty, f.repr));
            }
            if let Some(sig) = self.a.static_method(&c, prop) {
                let key = sig.ll_name.trim_start_matches('@').to_string();
                return Ok(self.fn_as_value(&key, &sig));
            }
            return err(self.file, m.span, format!("`{c}` has no static `{prop}`"));
        }
        if matches!(&m.object, Expression::ImportMeta(_)) {
            let Some(text) = self.graph.unit(self.file).meta(prop) else {
                return err(self.file, m.span, format!("`import.meta.{prop}` is not supported"));
            };
            let i = self.intern(&text);
            return Ok((RValue::Use(Operand::Const(Const::Str(i))), Ty::Str, Repr::F64));
        }
        if let Some(module) = self.module_of(&m.object) {
            return self.module_property(module, prop, m.span);
        }
        // Math.PI and friends are constants read as properties, not calls.
        if let Expression::Identifier(obj) = &m.object {
            if self.sym_of_ref(obj).is_none() {
                if let Some(k) = numeric_constant(obj.name.as_str(), prop) {
                    let node = m.node_id();
                    let repr = self.node_repr(node);
                    let c = if repr == Repr::Int && k.fract() == 0.0 {
                        Const::Int(k as i64)
                    } else {
                        Const::F64(k.to_bits())
                    };
                    return Ok((RValue::Use(Operand::Const(c)), Ty::Num, repr));
                }
            }
        }
        let (orv, ot, or_) = self.expr(&m.object)?;
        let o = self.materialise(orv, ot.clone(), or_);
        self.member_on((o, ot, or_), prop, node, m.span)
    }

    /// Read a property off a receiver that has already been evaluated. Shared
    /// with the optional-chain lowering, which has to evaluate the object
    /// itself so it can test it first.
    fn member_on(
        &mut self,
        recv: (Operand, Ty, Repr),
        prop: &str,
        node: NodeId,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let (o, ot, _or) = recv;
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        let base = ot.inner().clone();

        // A property the table declares, which is how a `Stats` answers its
        // fourteen numbers and a `FileHandle` its descriptor. The same table
        // the methods come from, so the two halves of a type cannot disagree
        // about which surface they belong to.
        if let Some(m) = crate::api::property_on(&base, prop) {
            let what = format!("{}.{}", m.surface, m.name);
            match m.lower {
                crate::api::Lower::Rt(name, spec) => {
                    let Some(rt) = crate::rt::find(name) else {
                        return err(self.file, span, format!("the runtime has no `{name}`"));
                    };
                    let args =
                        self.table_args(spec, &[], 0, Some(&o), Some(&base), span, &what)?;
                    let out_repr = if rt.ret == "i64" { Repr::Int } else { Repr::F64 };
                    let out = (m.ret)(&base);
                    let rv = self.rt_call(rt.name, args, out.clone(), out_repr);
                    return Ok(self.convert(rv, out, out_repr, &ty, repr));
                }
                crate::api::Lower::Todo => {
                    return err(
                        self.file,
                        span,
                        format!("`{what}` is declared but not implemented yet"),
                    )
                }
                _ => {
                    return err(
                        self.file,
                        span,
                        format!("`{what}` needs a lowering the table cannot spell"),
                    )
                }
            }
        }

        if matches!(base, Ty::Controller | Ty::Signal) {
            match prop {
                // One object, two types: reading `.signal` off a controller is
                // the identity, and the only thing it changes is what the type
                // checker will accept next.
                "signal" => return Ok((RValue::Use(o), Ty::Signal, Repr::F64)),
                "aborted" => {
                    let rv = self.rt_call("ts_signal_aborted", vec![o], Ty::Bool, Repr::Int);
                    return Ok(self.convert(rv, Ty::Bool, Repr::Int, &ty, repr));
                }
                "reason" => {
                    let t = Ty::Class("Error".into()).opt();
                    let rv = self.rt_call("ts_signal_reason", vec![o], t.clone(), Repr::F64);
                    return Ok(self.convert(rv, t, Repr::F64, &ty, repr));
                }
                _ => return err(self.file, span, format!("`{base}` has no property `{prop}`")),
            }
        }

        if prop == "size" && matches!(base, Ty::Map(..) | Ty::Set(_)) {
            let rv = self.rt_call("ts_map_size", vec![o], Ty::Num, Repr::F64);
            return Ok(self.convert(rv, Ty::Num, Repr::F64, &ty, repr));
        }

        if prop == "length" {
            // A length is a plain integer whatever the surrounding expression
            // wants it as, so it is produced as one and widened after. Claiming
            // the wanted type here would hand a raw i64 to something expecting
            // a pointer.
            let rv = match base {
                // A string's length is in UTF-16 code units, which is only the
                // byte count when it is all ASCII, so the runtime decides.
                Ty::Str => self.rt_call("ts_str_u16_len", vec![o], Ty::Num, Repr::Int),
                Ty::Array(_) | Ty::TypedArray(_) => RValue::Len(o),
                // A tuple's arity is fixed by its type.
                Ty::Tuple(items) => {
                    RValue::Use(Operand::Const(Const::Int(items.len() as i64)))
                }
                other => {
                    return err(self.file, 
                        span,
                        format!("`{other}.length` is not supported yet in the MIR builder"),
                    )
                }
            };
            return Ok(self.convert(rv, Ty::Num, Repr::Int, &ty, repr));
        }

        // Before it narrows, the only thing readable off a union is its
        // discriminant, and that comes from the tag rather than from a field:
        // the members are laid out separately, so the field has no shared
        // offset. Interning the literals here is what puts them in the string
        // table for the constant the emitter indexes.
        if let Ty::Union(u) = &base {
            let info = self.a.unions[*u as usize].clone();
            if prop != info.tag {
                return err(
                    self.file,
                    span,
                    format!(
                        "`{prop}` needs `{}` narrowed to one member first",
                        info.tag
                    ),
                );
            }
            for (lit, _) in &info.members {
                self.intern(lit);
            }
            let rv = RValue::UnionTag { value: o, union: *u };
            return Ok(self.convert(rv, Ty::Str, Repr::F64, &ty, repr));
        }

        if let Ty::Shape(idx) = &base {
            let Some(shape) = self.a.shapes.get(*idx as usize).cloned() else {
                return err(self.file, span, "unknown object layout");
            };
            let Some(index) = shape.fields.iter().position(|f| f.name == prop) else {
                return err(self.file, span, format!("this object has no field `{prop}`"));
            };
            let Some(l) = o.local() else {
                return err(self.file, span, "this field access is not supported yet in the MIR builder");
            };
            let place =
                Place::Field { base: l, index: index as u32, owner: FieldOwner::Shape(*idx) };
            let f = shape.fields[index].clone();
            return Ok(self.convert(RValue::Load(place), f.ty, f.repr, &ty, repr));
        }
        if let Ty::Class(name) = &base {
            let Some(info) = self.a.classes.get(name) else {
                return err(self.file, span, format!("unknown class `{name}`"));
            };
            if let Some(g) = info.getters.get(prop).cloned() {
                let rv = self.user_call(g.ll_name.clone(), vec![o], g.ret.clone(), g.ret_repr);
                return Ok(self.convert(rv, g.ret, g.ret_repr, &ty, repr));
            }
            let Some(index) = info.fields.iter().position(|f| f.name == prop) else {
                return err(self.file, span, format!("`{name}` has no field `{prop}`"));
            };
            let Some(l) = o.local() else {
                return err(self.file, span, "this field access is not supported yet in the MIR builder");
            };
            let place = Place::Field {
                base: l,
                index: index as u32,
                owner: FieldOwner::Class(name.clone()),
            };
            let f = info.fields[index].clone();
            return Ok(self.convert(RValue::Load(place), f.ty, f.repr, &ty, repr));
        }
        err(self.file, span, format!("reading `{prop}` off {base} is not supported yet in the MIR builder"))
    }

    fn computed_member(&mut self, m: &'a ComputedMemberExpression<'a>) -> R<(RValue, Ty, Repr)> {
        if let Some(e) = self.enum_value(&m.object) {
            let info = self.a.enums[&e].clone();
            if let Expression::StringLiteral(name) = &m.expression {
                let Some(v) = info.value(name.value.as_str()).cloned() else {
                    return err(self.file, m.span, format!("`{e}` has no member `{}`", name.value));
                };
                return Ok(self.enum_const(&v));
            }
            // `E[n]` is the reverse lookup, which is a constant array of the
            // member names indexed by their values.
            let Some(names) = info.dense_names() else {
                return err(self.file, m.span, format!("`{e}` has no reverse lookup"));
            };
            let items: Vec<Operand> = names
                .iter()
                .map(|n| {
                    let i = self.intern(n);
                    Operand::Const(Const::Str(i))
                })
                .collect();
            let arr_ty = Ty::Array(Box::new(Ty::Str));
            let table = self.into_temp(
                RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items },
                arr_ty.clone(),
                Repr::F64,
            );
            return self.index_on(
                (table, arr_ty, Repr::F64),
                &m.expression,
                m.node_id(),
                m.span,
            );
        }
        let (orv, ot, or_) = self.expr(&m.object)?;
        let o = self.materialise(orv, ot.clone(), or_);
        self.index_on((o, ot, or_), &m.expression, m.node_id(), m.span)
    }

    fn index_on(
        &mut self,
        recv: (Operand, Ty, Repr),
        index: &'a Expression<'a>,
        node: NodeId,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let (o, ot, _or) = recv;
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        let (irv, it, ir) = self.expr(index)?;
        let idx = self.materialise(irv, it, ir);
        let Some(l) = o.local() else {
            return err(self.file, span, "this index expression is not supported yet in the MIR builder");
        };
        let m_span = span;
        match ot.inner() {
            Ty::Array(_) | Ty::TypedArray(_) => {
                let (elem_ty, er) = match ot.inner() {
                    Ty::Array(elem) => {
                        let e = (**elem).clone();
                        let e = if e.is_num() { Ty::Num } else { e };
                        let r = self.elem_r(&e);
                        (e, r)
                    }
                    // A typed array's element is a `number` held as an
                    // integer whatever its width in the payload, and the
                    // load is what widens it.
                    _ => (Ty::Num, Repr::Int),
                };
                let idx = self.to_int(idx);

                // Two different readings of the same syntax. Where the index
                // was proved in range, or where the program asked for
                // TypeScript's default typing, the read is a plain element and
                // going outside traps. Under noUncheckedIndexedAccess it is
                // `T | undefined` and going outside yields undefined, which
                // means the read itself is a branch.
                if !ty.is_opt() || self.a.unchecked.contains(&node) {
                    self.bounds_check(o.clone(), idx.clone(), node);
                    let load = RValue::Load(Place::Index { base: l, index: Box::new(idx) });
                    return Ok(self.convert(load, elem_ty, er, &ty, repr));
                }

                let out = self.temp(ty.clone(), repr);
                let len = self.into_temp(RValue::Len(o.clone()), Ty::Num, Repr::Int);
                let below = self.into_temp(
                    RValue::Binary(BinOp::Ge, idx.clone(), Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                );
                let above = self.into_temp(
                    RValue::Binary(BinOp::Lt, idx.clone(), len),
                    Ty::Bool,
                    Repr::Int,
                );
                let in_range =
                    self.into_temp(RValue::Binary(BinOp::BitAnd, below, above), Ty::Bool, Repr::Int);
                let have = self.fresh();
                let missing = self.fresh();
                let join = self.fresh();
                self.terminate(Term::If { cond: in_range, then: have, else_: missing });

                self.start(have);
                let load = RValue::Load(Place::Index { base: l, index: Box::new(idx) });
                let (widened, _, _) = self.convert(load, elem_ty, er, &ty, repr);
                self.emit(StmtKind::Assign(Place::Local(out), widened));
                self.terminate(Term::Goto(join));

                self.start(missing);
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Undef)),
                ));
                self.terminate(Term::Goto(join));

                self.start(join);
                Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
            }
            // A tuple's positions have different types, so the index has to be
            // known here. TypeScript says the same: `t[i]` for a variable `i`
            // is not a tuple element read.
            Ty::Tuple(items) => {
                let Expression::NumericLiteral(n) = index else {
                    return err(self.file, 
                        m_span,
                        "a tuple index has to be a literal in the MIR builder",
                    );
                };
                let at = n.value as usize;
                let Some(ety) = items.get(at).cloned() else {
                    return err(self.file, m_span, format!("this tuple has no element {at}"));
                };
                let Some(&shape) = self.a.tuple_shape.get(items) else {
                    return err(self.file, m_span, "this tuple type has no layout");
                };
                let Some(l) = o.local() else {
                    return err(self.file, m_span, "this tuple is not supported yet in the MIR builder");
                };
                let load = RValue::Load(Place::Field {
                    base: l,
                    index: at as u32,
                    owner: FieldOwner::Tuple(shape),
                });
                Ok(self.convert(load, ety, Repr::F64, &ty, repr))
            }
            other => err(self.file, m_span, format!("indexing {other} is not supported yet in the MIR builder")),
        }
    }

    /// Assigning at or past the end of an array extends it, so the payload has
    /// to be grown before the store. The branch is built here rather than in
    /// the emitter because it is control flow, and control flow belongs in the
    /// graph: it is what lets a later pass remove the check when the index is
    /// provably in range.
    fn ensure_capacity(&mut self, arr: Operand, index: Operand) {
        let len = self.into_temp(RValue::Len(arr.clone()), Ty::Num, Repr::Int);
        let in_range =
            self.into_temp(RValue::Binary(BinOp::Lt, index.clone(), len), Ty::Bool, Repr::Int);
        let grow = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond: in_range, then: join, else_: grow });
        self.start(grow);
        let rv = self.rt_call("ts_array_ensure", vec![arr, index], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        self.terminate(Term::Goto(join));
        self.start(join);
    }

    /// A read outside the array traps. `infer.rs` marks the accesses it proved
    /// in range, and those skip the check entirely.
    fn bounds_check(&mut self, arr: Operand, index: Operand, node: NodeId) {
        if self.a.unchecked.contains(&node) {
            return;
        }
        let len = self.into_temp(RValue::Len(arr), Ty::Num, Repr::Int);
        let in_range = self.into_temp(
            RValue::Binary(BinOp::Lt, index.clone(), len.clone()),
            Ty::Bool,
            Repr::Int,
        );
        let nonneg = self.into_temp(
            RValue::Binary(BinOp::Ge, index.clone(), Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );
        let ok = self.fresh();
        let oob = self.fresh();
        let lower_ok = self.fresh();
        self.terminate(Term::If { cond: nonneg, then: lower_ok, else_: oob });
        self.start(lower_ok);
        self.terminate(Term::If { cond: in_range, then: ok, else_: oob });
        self.start(oob);
        let rv = self.rt_call("ts_oob", vec![index, len], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        self.terminate(Term::Unreachable);
        self.start(ok);
    }

    fn new_expr(&mut self, n: &'a NewExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let cname = match &n.callee {
            Expression::Identifier(id) => {
                let local = id.name.as_str();
                self.class_key(local).cloned().unwrap_or_else(|| local.to_string())
            }
            Expression::StaticMemberExpression(m) => {
                let key = match self.module_of(&m.object) {
                    Some(Dep::File(f)) => self.a.exports[f as usize]
                        .get(m.property.name.as_str())
                        .and_then(|e| e.class.clone()),
                    _ => None,
                };
                match key {
                    Some(k) => k,
                    None => {
                        return err(
                            self.file,
                            n.span,
                            "this `new` form is not supported yet in the MIR builder",
                        )
                    }
                }
            }
            _ => {
                return err(
                    self.file,
                    n.span,
                    "this `new` form is not supported yet in the MIR builder",
                )
            }
        };
        if cname == "AbortController" {
            let rv = self.rt_call_pure("ts_signal_new");
            self.used_rt.insert("ts_signal_new");
            return Ok((rv, Ty::Controller, Repr::F64));
        }
        // `new TextDecoder(label, { fatal, ignoreBOM })`. The options are read
        // off the literal here and passed as the two flags they are, so the
        // runtime is never handed an object whose layout it would have to be
        // told. A non-literal options argument is refused rather than ignored.
        if cname == "TextDecoder" {
            let label = match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, ty, repr) = self.expr(e)?;
                    self.materialise(rv, ty, repr)
                }
                None => {
                    let i = self.intern("utf-8");
                    Operand::Const(Const::Str(i))
                }
            };
            let opts = n.arguments.get(1).and_then(|a| a.as_expression());
            let fatal = self.literal_flag(opts, "fatal", n.span)?;
            let ignore = self.literal_flag(opts, "ignoreBOM", n.span)?;
            let rv = self.rt_call(
                "ts_decoder_new",
                vec![label, Operand::Const(Const::Bool(fatal)),
                     Operand::Const(Const::Bool(ignore))],
                Ty::TextDecoder,
                Repr::F64,
            );
            return Ok((rv, Ty::TextDecoder, Repr::F64));
        }
        // No arguments reads the clock; one is an instant in milliseconds;
        // more is a local civil time, which the runtime turns into an instant
        // by taking the zone off after the fact.
        if cname == "Date" {
            let n_args = n.arguments.len();
            if n_args == 0 {
                let rv = self.rt_call_pure("ts_date_now");
                self.used_rt.insert("ts_date_now");
                return Ok((rv, Ty::Date, Repr::F64));
            }
            let mut parts: Vec<Operand> = Vec::new();
            for a in &n.arguments {
                let Some(e) = a.as_expression() else {
                    return err(self.file, n.span, "`new Date` takes numbers");
                };
                let (rv, t, r) = self.expr_as(e, &Ty::Num, Repr::F64)?;
                parts.push(self.materialise(rv, t, r));
            }
            let ms = if n_args == 1 {
                parts[0].clone()
            } else {
                // The defaults the specification gives: the day of the month
                // is one and everything else is zero.
                let d = |i: usize, fallback: f64| -> Operand {
                    parts.get(i).cloned().unwrap_or(Operand::Const(Const::F64(fallback.to_bits())))
                };
                let args = vec![
                    d(0, 0.0), d(1, 0.0), d(2, 1.0), d(3, 0.0),
                    d(4, 0.0), d(5, 0.0), d(6, 0.0),
                ];
                let rv = self.rt_call("ts_date_local", args, Ty::Num, Repr::F64);
                self.materialise(rv, Ty::Num, Repr::F64)
            };
            let rv = self.rt_call("ts_date_new", vec![ms], Ty::Date, Repr::F64);
            return Ok((rv, Ty::Date, Repr::F64));
        }
        if cname == "Console" {
            let mut args: Vec<Operand> = Vec::new();
            for a in &n.arguments {
                let Some(e) = a.as_expression() else {
                    return err(self.file, n.span, "`new Console` takes streams");
                };
                let (rv, t, r) = self.expr(e)?;
                args.push(self.materialise(rv, t, r));
            }
            // With one stream both halves go to it, which is what node does
            // when only `stdout` is given.
            let out = args.first().cloned().unwrap_or(Operand::Const(Const::Undef));
            let errs = args.get(1).cloned().unwrap_or_else(|| out.clone());
            let indent = Operand::Const(Const::F64(2f64.to_bits()));
            let rv = self.rt_call(
                "ts_console_new",
                vec![out, errs, indent],
                Ty::Console,
                Repr::F64,
            );
            return Ok((rv, Ty::Console, Repr::F64));
        }
        if cname == "TextEncoder" {
            let rv = self.rt_call_pure("ts_encoder_new");
            self.used_rt.insert("ts_encoder_new");
            return Ok((rv, Ty::TextEncoder, Repr::F64));
        }
        if cname == "Headers" {
            let rv = self.rt_call_pure("ts_headers_new");
            self.used_rt.insert("ts_headers_new");
            return Ok((rv, Ty::Headers, Repr::F64));
        }
        // `new ReadableStream({ start, pull, cancel })`. Each field is lowered
        // to a closure here and handed over by position, so nothing at run
        // time looks anything up by name: the literal is read where it was
        // written, which is the same rule the response init follows.
        // The three constructors that take a literal of callbacks. What each
        // stream carries came off the type argument in `infer.rs`, and the
        // element operations for it go over as a constant: the promise a read
        // answers is given the pair that releases a chunk, so a stream of
        // strings and a stream of bytes differ by nothing else.
        if cname == "ReadableStream" {
            let ty = self.node_ty(n.node_id()).inner().clone();
            let elem = crate::api::elem_of(&ty);
            let mut parts =
                self.callback_literal(n.arguments.first(), &["start", "pull", "cancel"])?;
            parts.push(self.literal_num(n.arguments.get(1), "highWaterMark")?);
            parts.push(Operand::Const(Const::ElemOps(elem)));
            let rv = self.rt_call("ts_stream_new_from", parts, ty.clone(), Repr::F64);
            return Ok((rv, ty, Repr::F64));
        }
        if cname == "WritableStream" {
            let ty = self.node_ty(n.node_id()).inner().clone();
            let elem = crate::api::elem_of(&ty);
            let mut parts = self
                .callback_literal(n.arguments.first(), &["start", "write", "close", "abort"])?;
            parts.push(self.literal_num(n.arguments.get(1), "highWaterMark")?);
            parts.push(Operand::Const(Const::ElemOps(elem)));
            let rv = self.rt_call("ts_writable_new_from", parts, ty.clone(), Repr::F64);
            return Ok((rv, ty, Repr::F64));
        }
        if cname == "TransformStream" {
            let ty = self.node_ty(n.node_id()).inner().clone();
            let mut parts =
                self.callback_literal(n.arguments.first(), &["start", "transform", "flush"])?;
            // The readable half's mark, which is what the writable half's
            // backpressure is read off: the second strategy the standard takes
            // is the writable's, and a synchronous sink never queues.
            parts.push(self.literal_num(n.arguments.get(1), "highWaterMark")?);
            parts.push(Operand::Const(Const::ElemOps(crate::api::in_of(&ty))));
            parts.push(Operand::Const(Const::ElemOps(crate::api::out_of(&ty))));
            let rv = self.rt_call("ts_transform_new_from", parts, ty.clone(), Repr::F64);
            return Ok((rv, ty, Repr::F64));
        }
        if cname == "ReadableStreamDefaultReader" || cname == "WritableStreamDefaultWriter" {
            let ty = self.node_ty(n.node_id()).inner().clone();
            let readable = matches!(ty, Ty::StreamReader(_));
            let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) else {
                return err(self.file, n.span, format!("`new {cname}` needs a stream"));
            };
            let (rv, sty, srepr) = self.expr(e)?;
            let s = self.materialise(rv, sty, srepr);
            let helper =
                if readable { "ts_stream_get_reader" } else { "ts_writable_get_writer" };
            let rv = self.rt_call(helper, vec![s], ty.clone(), Repr::F64);
            return Ok((rv, ty, Repr::F64));
        }
        if cname == "TextDecoderStream" {
            let label = match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, ty, repr) = self.expr(e)?;
                    self.materialise(rv, ty, repr)
                }
                None => Operand::Const(Const::Undef),
            };
            let opts = n.arguments.get(1).and_then(|a| a.as_expression());
            let fatal = self.literal_flag(opts, "fatal", n.span)?;
            let ignore = self.literal_flag(opts, "ignoreBOM", n.span)?;
            let rv = self.rt_call(
                "ts_decoder_stream_new",
                vec![label, Operand::Const(Const::Bool(fatal)),
                     Operand::Const(Const::Bool(ignore))],
                Ty::TextDecoderStream,
                Repr::F64,
            );
            return Ok((rv, Ty::TextDecoderStream, Repr::F64));
        }
        if cname == "URL" || cname == "URLSearchParams" {
            let ty = if cname == "URL" { Ty::Url } else { Ty::SearchParams };
            let most = if cname == "URL" { 2 } else { 1 };
            let mut args = Vec::new();
            for i in 0..most {
                args.push(match n.arguments.get(i).and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let (rv, aty, arepr) = self.expr(e)?;
                        self.materialise(rv, aty, arepr)
                    }
                    None => Operand::Const(Const::Undef),
                });
            }
            let helper = if cname == "URL" { "ts_url_new" } else { "ts_params_new" };
            let rv = self.rt_call(helper, args, ty.clone(), Repr::F64);
            return Ok((rv, ty, Repr::F64));
        }
        if cname == "TextEncoderStream" {
            let rv = self.rt_call_pure("ts_encoder_stream_new");
            self.used_rt.insert("ts_encoder_stream_new");
            return Ok((rv, Ty::TextEncoderStream, Repr::F64));
        }
        // `new Response(body)`. The status is the specification's default and
        // the serialiser supplies it, so nothing is passed for it. Which of
        // the two helpers is called is what decides the media type: a string
        // body gets `text/plain;charset=UTF-8` and a byte body gets none,
        // which is the same rule the standard's body extraction states.
        if cname == "Response" {
            let mut which = "ts_response_new";
            let body = match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, ty, repr) = self.expr(e)?;
                    which = match ty.inner() {
                        Ty::TypedArray(_) => "ts_response_new_bytes",
                        // A body with no length to declare, so it goes out
                        // chunked and a chunk at a time. That is what makes a
                        // large answer not a large allocation.
                        Ty::ReadableStream(_) => "ts_response_new_stream",
                        _ => "ts_response_new",
                    };
                    self.materialise(rv, ty, repr)
                }
                None => Operand::Const(Const::Undef),
            };
            let f = which;
            let rv = self.rt_call(f, vec![body], Ty::Response, Repr::F64);
            let Some(init) = n.arguments.get(1).and_then(|a| a.as_expression()) else {
                return Ok((rv, Ty::Response, Repr::F64));
            };
            // An init, so the response lands in a local and the options are
            // applied to it. Nothing here runs for a response built without
            // one, which is what keeps the answer that reads nothing free.
            let res = self.into_temp(rv, Ty::Response, Repr::F64);
            self.response_init(&res, init)?;
            return Ok((RValue::Use(res), Ty::Response, Repr::F64));
        }
        // A typed array is an ordinary `TsArray` with a one-byte element and
        // no element operations, so it allocates through the same helper. The
        // payload arrives zeroed, which is what `new Uint8Array(n)` promises.
        if let Some(p) = crate::ty::Prim::from_name(&cname) {
            let ty = Ty::TypedArray(p);
            let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) else {
                return err(self.file, n.span, "a typed array needs a length");
            };
            let (lrv, lty, lrepr) = self.expr(e)?;
            let len = self.materialise(lrv, lty, lrepr);
            let len = self.to_int(len);
            let rv = self.rt_call(
                "ts_array_new",
                vec![
                    Operand::Const(Const::Int(p.size())),
                    len,
                    Operand::Const(Const::ElemOps(Ty::Num)),
                ],
                ty.clone(),
                Repr::F64,
            );
            return Ok((rv, ty, Repr::F64));
        }
        if cname == "Promise" {
            let node = n.node_id();
            let ty = self.node_ty(node);
            let inner = match ty.inner() {
                Ty::Promise(t) => (**t).clone(),
                _ => Ty::Void,
            };
            let rv = self.rt_call(
                "ts_promise_new_of",
                vec![Operand::Const(Const::ElemOps(inner.clone()))],
                ty.clone(),
                Repr::F64,
            );
            let p = self.materialise(rv, ty.clone(), Repr::F64);
            // `resolve` is a closure whose environment is the promise itself,
            // and whose code is the runtime function that stores into it.
            let thunk: &'static str = if inner == Ty::Void {
                "ts_resolve_void"
            } else if inner.is_ptr() {
                "ts_resolve_ptr"
            } else {
                "ts_resolve_f64"
            };
            self.used_rt.insert(thunk);
            let fnty = Ty::Fn(Box::new(crate::ty::FnTy {
                params: vec![inner.clone()],
                ret: Ty::Void,
            }));
            let rv = self.rt_call(
                "ts_promise_closure",
                vec![Operand::Const(Const::Global(thunk)), p.clone()],
                fnty.clone(),
                Repr::F64,
            );
            let resolve = self.materialise(rv, fnty, Repr::F64);
            let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) else {
                return err(self.file, n.span, "`new Promise` takes an executor");
            };
            let (erv, et, er) = self.expr(e)?;
            // How many arguments the executor actually declares. A closure is
            // called through a pointer with the arguments built at the site,
            // so handing one more than it takes is undefined rather than
            // ignored: an executor naming only `resolve` gets only `resolve`.
            let wants_reject = match et.inner() {
                Ty::Fn(f) => f.params.len() >= 2,
                _ => false,
            };
            let exec = self.materialise(erv, et, er);
            let mut args = vec![resolve];
            if wants_reject {
                args.push(self.reject_closure(&p));
            }
            let call =
                self.indirect_call(Callee::Closure(exec), args, Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            return Ok((RValue::Use(p), ty, Repr::F64));
        }
        if cname == "Map" || cname == "Set" {
            let node = n.node_id();
            let ty = self.node_ty(node);
            // An initialiser argument was accepted and then dropped, so
            // `new Set([1, 2])` built an empty set and every later question
            // about it answered as if the program had never written it.
            if !n.arguments.is_empty() {
                return err(
                    self.file,
                    n.span,
                    format!(
                        "`new {cname}` with an initial collection is not supported yet in the \
                         MIR builder; build it empty and add the entries"
                    ),
                );
            }
            // The runtime keeps string keys and numeric keys apart, because
            // hashing and comparing them are different operations.
            let key_is_string = matches!(
                ty.inner(),
                Ty::Map(k, _) if **k == Ty::Str
            ) || matches!(ty.inner(), Ty::Set(t) if **t == Ty::Str);
            let vty = match ty.inner() {
                Ty::Map(_, v) => (**v).clone(),
                _ => Ty::Void,
            };
            let rv = self.rt_call(
                "ts_map_new",
                vec![
                    Operand::Const(Const::Bool(key_is_string)),
                    elem_ops_operand(&vty),
                ],
                ty.clone(),
                Repr::F64,
            );
            return Ok((rv, ty, Repr::F64));
        }
        let Some(info) = self.a.classes.get(&cname).cloned() else {
            return err(self.file, n.span, format!("`new {cname}` is not supported yet in the MIR builder"));
        };
        let params = info.ctor.clone().unwrap_or_default();
        let mut args = Vec::new();
        for (i, arg) in n.arguments.iter().enumerate() {
            let Some(e) = arg.as_expression() else {
                return err(self.file, n.span, "spread arguments are not supported yet in the MIR builder");
            };
            let want = params.get(i).cloned().unwrap_or(Ty::Void);
            let wr = info.ctor_repr.get(i).copied().unwrap_or(Repr::F64);
            let (rv, t, r) = self.expr_as(e, &want, wr)?;
            let o = self.materialise(rv, t, r);
            args.push(o);
        }
        // A caller that left optional arguments off still has to pass slots for
        // them, plus the count, so the constructor can apply its defaults.
        if params.len() > info.ctor_min {
            let given = n.arguments.len();
            for (t, r) in params.iter().zip(&info.ctor_repr).skip(given) {
                args.push(zero_of(t, *r));
            }
            args.push(Operand::Const(Const::Int(given as i64)));
        }
        let on_stack = self.a.stack_new.contains(&n.node_id());
        let ty = Ty::Class(cname.clone());
        if !info.has_ctor {
            return Ok((
                RValue::New { class: cname, args, on_stack, ctor: true },
                ty,
                Repr::F64,
            ));
        }
        // A constructor runs the program's own code, so it can throw, and a
        // `new` inside a `try` has to be caught by it. That needs the call to
        // be a terminator with an unwind edge, which it cannot be while it is
        // buried inside the allocation. The object is allocated zeroed, so a
        // pad reached part way through releases null fields.
        let obj = self.into_temp(
            RValue::New { class: cname.clone(), args: Vec::new(), on_stack, ctor: false },
            ty.clone(),
            Repr::F64,
        );
        let mut cargs = vec![obj.clone()];
        cargs.extend(args);
        let call = self.call_with(
            Callee::Static(format!("ts.{cname}.ctor")),
            cargs,
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(call));
        Ok((RValue::Use(obj), ty, Repr::F64))
    }

    /// An object literal takes the layout `infer.rs` assigned it. Two literals
    /// with the same field list share a layout, which is what makes a
    /// structural type have a fixed offset at all.
    /// An arrow function or function expression becomes a lifted body plus a
    /// closure pair: the code pointer and an environment holding the free
    /// variables. The body is built here and now, with the builder's state
    /// saved around it, so a lambda inside a lambda works without a queue.
    fn lambda(
        &mut self,
        node: NodeId,
        params: &'a FormalParameters<'a>,
        body: LamBody<'a>,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(lam) = self.a.lambdas.get(&node).cloned() else {
            return err(self.file, span, "this function value is not supported yet in the MIR builder");
        };

        // The environment layout is one slot per capture, each held in the
        // widest form so the lambda's view does not depend on the frame's.
        let env_shape = self.envs.len() as u32;
        self.envs.push(
            lam.captures
                .iter()
                .map(|sym| {
                    let ty = self.var_ty(*sym);
                    if self.a.boxed.contains(sym) {
                        // The slot holds the cell, not the value: the lambda
                        // and the frame both write through it.
                        crate::mir::EnvSlot { ll: "ptr", ty, cell: true }
                    } else if ty.is_num() {
                        crate::mir::EnvSlot { ll: "double", ty: Ty::Num, cell: false }
                    } else {
                        crate::mir::EnvSlot { ll: ty.ll_repr(Repr::F64), ty, cell: false }
                    }
                })
                .collect(),
        );

        // Read each capture out of the enclosing frame before the state swap.
        let mut env_values = Vec::new();
        for sym in &lam.captures {
            if let Some((name, ty, repr)) = self.globals.get(sym).cloned() {
                let v = self.into_temp(RValue::Load(Place::Global(name)), ty.clone(), repr);
                let widened = self.coerce(v, ty, repr, Repr::F64);
                env_values.push(widened);
                continue;
            }
            let Some(&l) = self.vars.get(sym) else {
                return err(self.file, span, "a capture from an enclosing scope is not supported yet in the MIR builder");
            };
            let ty = self.body.ty_of(l).clone();
            let repr = self.body.repr_of(l);
            // A captured, assigned variable lives in a heap cell shared with
            // the frame, so what travels is the cell and not a copy.
            let o = if self.body.locals[l as usize].boxed {
                Operand::Copy(Place::Local(l))
            } else {
                let v = Operand::Copy(Place::Local(l));
                self.coerce(v, ty, repr, Repr::F64)
            };
            env_values.push(o);
        }

        // An `async` lambda is a coroutine like an `async function`: the body
        // is a state machine over a heap frame and the name a caller reaches is
        // a spawner that fills that frame in and hands back the promise. Its
        // frame carries the environment in slot zero and the parameters after
        // it, so the body reads all of them the same way.
        let frame = lam.is_async.then(|| {
            let f = self.frames.len() as u32;
            let mut slots = vec![FrameSlot { ll: "ptr", ty: Ty::Undef, cell: false }];
            for (i, t) in lam.params.iter().enumerate() {
                let r = lam.param_repr.get(i).copied().unwrap_or(Repr::F64);
                slots.push(FrameSlot { ll: t.ll_repr(r), ty: t.clone(), cell: false });
            }
            self.frames.push(slots);
            f
        });

        let saved = self.swap_out();
        let built = self.build_lambda_body(&lam, env_shape, params, body, frame);
        self.swap_in(saved);
        let lifted = built?;
        self.extra.push(lifted);

        let ret = if let Some(frame) = frame {
            let saved = self.swap_out();
            let spawner = self.build_lambda_spawner(&lam, frame);
            self.swap_in(saved);
            self.extra.push(spawner?);
            Ty::Promise(Box::new(lam.ret.clone()))
        } else {
            lam.ret.clone()
        };

        let ty = Ty::Fn(Box::new(crate::ty::FnTy {
            params: lam.params.clone(),
            ret,
        }));
        Ok((
            RValue::Closure {
                func: lam.ll_name.trim_start_matches('@').to_string(),
                env: env_values,
                env_shape,
            },
            ty,
            Repr::F64,
        ))
    }

    /// The spawner half of an `async` lambda: the name a caller reaches.
    ///
    /// The same shape `spawner_for` builds for a named `async function`, with
    /// the environment taking slot zero the way a method's receiver does.
    fn build_lambda_spawner(&mut self, lam: &crate::infer::Lambda, frame: u32) -> R<Body> {
        let out = Ty::Promise(Box::new(lam.ret.clone()));
        self.body = Body::new(
            lam.ll_name.trim_start_matches('@').to_string(),
            (out.clone(), Repr::F64),
        );
        self.vars.clear();
        let env = self.body.new_local(Ty::Undef, Repr::F64, Some("env".into()));
        self.body.params.push(env);
        let mut args = vec![env];
        for (i, t) in lam.params.iter().enumerate() {
            let r = lam.param_repr.get(i).copied().unwrap_or(Repr::F64);
            let l = self.body.new_local(t.clone(), r, None);
            self.body.params.push(l);
            args.push(l);
        }
        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);

        let fr = self.into_temp(
            RValue::Call {
                func: Callee::Runtime("ts_alloc"),
                args: vec![Operand::Const(Const::FrameSize(frame))],
            },
            Ty::Undef,
            Repr::F64,
        );
        self.used_rt.insert("ts_alloc");
        let Some(frl) = fr.local() else {
            return err(self.file, Span::default(), "the lambda frame needs a local");
        };
        for (i, &a) in args.iter().enumerate() {
            self.emit(StmtKind::Assign(
                Place::Field { base: frl, index: i as u32, owner: FieldOwner::Frame(frame) },
                RValue::Use(Operand::Copy(Place::Local(a))),
            ));
        }
        self.used_rt.insert("ts_spawn");
        let call = self.rt_call(
            "ts_spawn",
            vec![
                Operand::Const(Const::FnRef(format!(
                    "{}.body",
                    lam.ll_name.trim_start_matches('@')
                ))),
                fr,
                Operand::Const(Const::FnRef(format!("ts.drop.Frame.{frame}"))),
                Operand::Const(Const::ElemOps(lam.ret.clone())),
            ],
            out.clone(),
            Repr::F64,
        );
        let promise = self.into_temp(call, out, Repr::F64);
        self.terminate(Term::Return(Some(promise)));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    fn build_lambda_body(
        &mut self,
        lam: &crate::infer::Lambda,
        env_shape: u32,
        params: &'a FormalParameters<'a>,
        body: LamBody<'a>,
        frame: Option<u32>,
    ) -> R<Body> {
        let name = lam.ll_name.trim_start_matches('@').to_string();
        let env;
        match frame {
            // A coroutine takes its frame and reads everything out of it.
            Some(f) => {
                let mut param_lls = vec!["ptr"];
                for (i, t) in lam.params.iter().enumerate() {
                    param_lls.push(t.ll_repr(lam.param_repr.get(i).copied().unwrap_or(Repr::F64)));
                }
                self.body = Body::new(format!("{name}.body"), (lam.ret.clone(), lam.ret_repr));
                self.body.is_async = true;
                self.body.coroutine = Some(Coroutine { frame: f, param_lls, state_slot: None });
                self.body.env_shape = Some(env_shape);
                let fr = self.body.new_local(Ty::Undef, Repr::F64, Some("frame".into()));
                self.body.params.push(fr);
                let entry = self.fresh();
                self.reachable.clear();
                self.start_entry(entry);
                env = self.body.new_local(Ty::Undef, Repr::F64, Some("env".into()));
                self.emit(StmtKind::Assign(
                    Place::Local(env),
                    RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(f) }),
                ));
                for (i, p) in params.items.iter().enumerate() {
                    let ty = lam.params.get(i).cloned().unwrap_or(Ty::Void);
                    let repr = lam.param_repr.get(i).copied().unwrap_or(Repr::F64);
                    let read = RValue::Load(Place::Field {
                        base: fr,
                        index: (i + 1) as u32,
                        owner: FieldOwner::Frame(f),
                    });
                    let v = self.into_temp(read, ty.clone(), repr);
                    self.bind_pattern(&p.pattern, v, &ty, repr)?;
                }
            }
            None => {
                self.body = Body::new(name, (lam.ret.clone(), lam.ret_repr));
                self.body.env_shape = Some(env_shape);

                // The environment is an opaque pointer as far as the body is
                // concerned; only the field reads know its layout.
                env = self.body.new_local(Ty::Undef, Repr::F64, Some("env".into()));
                self.body.params.push(env);

                for (i, p) in params.items.iter().enumerate() {
                    let ty = lam.params.get(i).cloned().unwrap_or(Ty::Void);
                    let repr = lam.param_repr.get(i).copied().unwrap_or(Repr::F64);
                    self.bind_param(&p.pattern, ty, repr);
                }
                // A callback routinely ignores trailing parameters and the
                // type it was checked against keeps them, so the lifted
                // function takes them too and gives them no name. The caller
                // and the callee have to agree about the signature, and here
                // the caller is often the runtime, which cannot look at what
                // the source wrote: `write(chunk)` against a sink whose
                // `write` is handed a chunk and a controller is the shape that
                // walks it. The coroutine half was already right, because a
                // spawner's arity comes from the same list this now reads.
                for i in params.items.len()..lam.params.len() {
                    let ty = lam.params[i].clone();
                    let repr = lam.param_repr.get(i).copied().unwrap_or(Repr::F64);
                    let l = self.body.new_local(ty, repr, Some(format!("unnamed{i}")));
                    self.body.params.push(l);
                }

                let entry = self.fresh();
                self.reachable.clear();
                self.start_entry(entry);
                self.create_param_cells();
                self.flush_param_cells();
                self.unpack_params()?;
            }
        }

        // A closure's ABI passes every number as a double. Where the fixpoint
        // settled on holding one of them as an integer, the narrowing happens
        // once here rather than at every use, and the parameter's own slot
        // keeps the shape the ABI gave it. A coroutine's parameters arrive
        // through the frame, which already holds them in the body's own shape.
        for (i, p) in params.items.iter().enumerate().take(if frame.is_some() { 0 } else { usize::MAX }) {
            let BindingPattern::BindingIdentifier(id) = &p.pattern else { continue };
            let Some(sym) = self.sym_of(id) else { continue };
            let ty = lam.params.get(i).cloned().unwrap_or(Ty::Void);
            let abi = lam.param_repr.get(i).copied().unwrap_or(Repr::F64);
            let want = self.var_repr(sym);
            if !ty.is_num() || want == abi || self.a.boxed.contains(&sym) {
                continue;
            }
            let from = self.vars[&sym];
            let held = self.body.new_local(Ty::Num, want, Some(format!("{}.n", id.name)));
            let (rv, _, _) = self.convert(
                RValue::Use(Operand::Copy(Place::Local(from))),
                Ty::Num,
                abi,
                &Ty::Num,
                want,
            );
            self.emit(StmtKind::Assign(Place::Local(held), rv));
            self.vars.insert(sym, held);
        }

        // Captures are read out of the environment into ordinary locals, so
        // the rest of the body does not have to know where they came from.
        for (i, sym) in lam.captures.iter().enumerate() {
            let ty = self.var_ty(*sym);
            let repr = self.var_repr(*sym);
            let boxed = self.a.boxed.contains(sym);
            let l = self.body.new_local(ty.clone(), repr, None);
            self.body.locals[l as usize].boxed = boxed;
            self.body.locals[l as usize].cell = boxed;
            let read = RValue::Load(Place::Field {
                base: env,
                index: i as u32,
                owner: FieldOwner::Env(env_shape),
            });
            // Every captured slot is held in the widest form, so a number
            // arrives as a double and narrows here. Anything else is already
            // what the body wants: reading it into a number first put a
            // pointer in a slot holding a double.
            let rv = if boxed || !ty.is_num() {
                read
            } else {
                let v = self.into_temp(read, Ty::Num, Repr::F64);
                let (c, _, _) = self.convert(RValue::Use(v), Ty::Num, Repr::F64, &ty, repr);
                c
            };
            self.emit(StmtKind::Assign(Place::Local(l), rv));
            self.vars.insert(*sym, l);
        }

        match body {
            LamBody::Block(fb) => {
                for st in &fb.statements {
                    self.stmt(st)?;
                }
                if lam.ret == Ty::Void {
                    self.terminate(Term::Return(None));
                } else {
                    self.terminate(Term::Unreachable);
                }
            }
            LamBody::Arrow(f) => match &f.body {
                // `x => e` carries the expression directly; its value is the
                // result.
                ArrowFunctionBody::FunctionBody(fb) => {
                    for st in &fb.statements {
                        self.stmt(st)?;
                    }
                    if lam.ret == Ty::Void {
                        self.terminate(Term::Return(None));
                    } else {
                        self.terminate(Term::Unreachable);
                    }
                }
                body => {
                    let e = body.as_expression().expect("an arrow body is a body or an expression");
                    let (rv, t, r) = self.expr_as(e, &lam.ret.clone(), lam.ret_repr)?;
                    let o = self.materialise(rv, t, r);
                    self.terminate(Term::Return(Some(o)));
                }
            },
        }
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// Declare one parameter. A destructured parameter still occupies one slot
    /// in the signature; the names inside it are pulled out of that slot once
    /// the entry block exists.
    fn bind_param(
        &mut self,
        pattern: &'a BindingPattern<'a>,
        ty: Ty,
        repr: Repr,
    ) -> LocalId {
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                let l = self.body.new_local(ty.clone(), repr, Some(id.name.to_string()));
                self.body.params.push(l);
                if let Some(sym) = self.sym_of(id) {
                    self.vars.insert(sym, l);
                    if self.a.boxed.contains(&sym) {
                        // A captured parameter moves into a cell on entry so
                        // the closure and the frame share one location. The
                        // cell is a local like any other and cannot be
                        // declared here: every parameter has to be declared
                        // before anything else, or a later one stops being the
                        // local its own position names. `(v, ms) => ...` with
                        // `v` captured is enough to reach that.
                        self.param_boxes.push((l, sym, ty, repr));
                    }
                }
                l
            }
            other => {
                let l = self.body.new_local(ty.clone(), repr, None);
                self.body.params.push(l);
                self.param_patterns.push((other, l, ty, repr));
                l
            }
        }
    }

    /// Pull the names out of every destructured parameter, once the entry
    /// block exists to hold the loads.
    fn unpack_params(&mut self) -> R<()> {
        for (pattern, l, ty, repr) in std::mem::take(&mut self.param_patterns) {
            self.bind_pattern(pattern, Operand::Copy(Place::Local(l)), &ty, repr)?;
        }
        Ok(())
    }

    /// The body of an async function. It is an ordinary body whose parameters
    /// arrive in a heap frame instead of registers, and whose return resolves
    /// the promise the spawner already handed the caller.
    fn build_coroutine(
        &mut self,
        sig: &FnSig,
        name: &str,
        params: &'a FormalParameters<'a>,
        fbody: &'a FunctionBody<'a>,
        span: Span,
        self_class: Option<&str>,
    ) -> R<Body> {
        let frame = self.frames.len() as u32;
        // A receiver travels in the frame like every other argument, and takes
        // slot zero so the declared parameters keep their own order after it.
        let recv: Vec<(Ty, Repr)> = self_class
            .map(|c| (Ty::Class(c.to_string()), Repr::F64))
            .into_iter()
            .collect();
        let all: Vec<(Ty, Repr)> = recv
            .iter()
            .cloned()
            .chain(
                sig.params
                    .iter()
                    .cloned()
                    .zip(sig.param_repr.iter().copied().chain(std::iter::repeat(Repr::F64))),
            )
            .collect();
        let param_lls: Vec<&'static str> = all.iter().map(|(t, r)| t.ll_repr(*r)).collect();
        let slots: Vec<FrameSlot> = all
            .iter()
            .map(|(t, r)| FrameSlot { ll: t.ll_repr(*r), ty: t.clone(), cell: false })
            .collect();
        self.frames.push(slots);
        self.frame_of.insert(name.to_string(), frame);

        self.body = Body::new(format!("{name}.body"), (sig.ret.clone(), sig.ret_repr));
        self.body.is_async = sig.is_async;
        self.body.is_generator = sig.is_generator;
        self.body.self_class = self_class.map(|c| c.to_string());
        self.body.coroutine = Some(Coroutine { frame, param_lls, state_slot: None });
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();
        self.cleanups.clear();

        let fr = self.body.new_local(Ty::Undef, Repr::F64, Some("frame".into()));
        self.body.params.push(fr);

        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);

        let shift = if self_class.is_some() { 1 } else { 0 };
        if let Some(c) = self_class {
            let ty = Ty::Class(c.to_string());
            let read = RValue::Load(Place::Field {
                base: fr,
                index: 0,
                owner: FieldOwner::Frame(frame),
            });
            let this = self.body.new_local(ty.clone(), Repr::F64, Some("this".into()));
            self.emit(StmtKind::Assign(Place::Local(this), read));
            self.this_local = Some(this);
        }
        for (i, p) in params.items.iter().enumerate() {
            let ty = sig.params.get(i).cloned().unwrap_or(Ty::Void);
            let repr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
            let read = RValue::Load(Place::Field {
                base: fr,
                index: (i + shift) as u32,
                owner: FieldOwner::Frame(frame),
            });
            let v = self.into_temp(read, ty.clone(), repr);
            self.bind_pattern(&p.pattern, v, &ty, repr)?;
        }

        for st in &fbody.statements {
            self.stmt(st)?;
        }
        self.terminate(Term::Return(None));
        self.this_local = None;
        let _ = span;
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// The spawner half: pack the arguments into a frame, start the coroutine,
    /// and hand back the promise it will settle.
    pub fn build_spawners(&mut self) -> R<Vec<Body>> {
        self.each_file(Self::spawners_of)
    }

    fn spawners_of(&mut self, body: &'a [Statement<'a>]) -> R<Vec<Body>> {
        let mut out = Vec::new();
        for t in crate::loader::top_level(body).iter() {
            if let Some(f) = t.as_fn() {
                let Some(id) = &f.id else { continue };
                let Some(sig) = self.fn_sig(id.name.as_str()).cloned() else { continue };
                if let Some(b) = self.spawner_for(&sig, None)? {
                    out.push(b);
                }
                continue;
            }
            let Some((class, name)) = t.as_class() else { continue };
            let Some(cname) = self.class_key(name).cloned() else { continue };
            let Some(info) = self.a.classes.get(&cname).cloned() else { continue };
            for el in &class.body.body {
                let ClassElement::MethodDefinition(m) = el else { continue };
                if m.kind != MethodDefinitionKind::Method || m.value.body.is_none() {
                    continue;
                }
                let Some(mname) = crate::infer::prop_name(&m.key) else { continue };
                let sig = if m.r#static {
                    let key = format!("{cname}.static.{mname}");
                    self.a.fns.get(&key).cloned()
                } else {
                    info.methods.get(&mname).cloned()
                };
                let Some(sig) = sig else { continue };
                // An inherited method belongs to the class that declared it.
                let owned = if m.r#static {
                    sig.ll_name == format!("@ts.{cname}.static.{mname}")
                } else {
                    sig.ll_name == format!("@ts.{cname}.{mname}")
                };
                if !owned {
                    continue;
                }
                let recv = (!m.r#static).then(|| cname.clone());
                if let Some(b) = self.spawner_for(&sig, recv.as_deref())? {
                    out.push(b);
                }
            }
        }
        Ok(out)
    }

    /// The spawner half of one async function or method: pack the arguments
    /// into a frame, start the task, and hand back the promise it will settle.
    ///
    /// A method's receiver is an argument like any other and takes slot zero,
    /// which is what lets `build_coroutine` read `this` back out of the frame.
    fn spawner_for(&mut self, sig: &FnSig, self_class: Option<&str>) -> R<Option<Body>> {
        {
            if !sig.is_async && !sig.is_generator {
                return Ok(None);
            }
            let name = sig.ll_name.trim_start_matches('@').to_string();
            let Some(&frame) = self.frame_of.get(&name) else { return Ok(None) };

            // A generator hands back a suspended state machine; an async
            // function hands back the promise its task will settle. An async
            // generator is the first: what it hands back is stepped, and each
            // step is a promise of its own.
            let out_ty = match (sig.is_generator, sig.is_async) {
                (true, false) => Ty::Gen(Box::new(sig.yields.clone())),
                (true, true) => Ty::AsyncGen(Box::new(sig.yields.clone())),
                (false, _) => Ty::Promise(Box::new(sig.ret.clone())),
            };
            self.body = Body::new(name.clone(), (out_ty.clone(), Repr::F64));
            self.body.self_class = self_class.map(|c| c.to_string());
            self.vars.clear();
            let mut args = Vec::new();
            if let Some(c) = self_class {
                let l = self.body.new_local(Ty::Class(c.to_string()), Repr::F64, Some("this".into()));
                self.body.params.push(l);
                args.push(l);
            }
            for (i, t) in sig.params.iter().enumerate() {
                let r = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
                let l = self.body.new_local(t.clone(), r, None);
                self.body.params.push(l);
                args.push(l);
            }
            let entry = self.fresh();
            self.reachable.clear();
            self.start_entry(entry);

            let fr = self.into_temp(
                RValue::Call {
                    func: Callee::Runtime("ts_alloc"),
                    args: vec![Operand::Const(Const::FrameSize(frame))],
                },
                Ty::Undef,
                Repr::F64,
            );
            self.used_rt.insert("ts_alloc");
            let Some(frl) = fr.local() else { return Ok(None) };
            for (i, &a) in args.iter().enumerate() {
                self.emit(StmtKind::Assign(
                    Place::Field { base: frl, index: i as u32, owner: FieldOwner::Frame(frame) },
                    RValue::Use(Operand::Copy(Place::Local(a))),
                ));
            }
            // Whichever it is owns the frame, so it is handed the frame's
            // release too: what a suspension spilled is released when the task
            // ends or the generator is dropped, and nothing else knows the
            // layout. `ts_gen_new` does not run the body; `ts_spawn` does,
            // because JavaScript runs an async body up to its first `await`.
            let helper = match (sig.is_generator, sig.is_async) {
                (true, false) => "ts_gen_new",
                (true, true) => "ts_agen_new",
                (false, _) => "ts_spawn",
            };
            // What it settles or yields is its own until it is dropped, so it
            // is handed the counting operations for that type here, where the
            // type is still known.
            let held = if sig.is_generator { sig.yields.clone() } else { sig.ret.clone() };
            let call = self.rt_call(
                helper,
                vec![
                    Operand::Const(Const::FnRef(format!("{name}.body"))),
                    fr,
                    Operand::Const(Const::FnRef(format!("ts.drop.Frame.{frame}"))),
                    Operand::Const(Const::ElemOps(held)),
                ],
                out_ty.clone(),
                Repr::F64,
            );
            let promise = self.into_temp(call, out_ty, Repr::F64);
            self.used_rt.insert(helper);
            self.terminate(Term::Return(Some(promise)));
            Ok(Some(std::mem::replace(
                &mut self.body,
                Body::new(String::new(), (Ty::Void, Repr::Int)),
            )))
        }
    }

    /// Declare the cells captured parameters need, now that every parameter is
    /// a local and none of them can move.
    fn create_param_cells(&mut self) {
        for (l, sym, ty, repr) in std::mem::take(&mut self.param_boxes) {
            let cell = self.body.new_local(ty, repr, None);
            self.body.locals[cell as usize].boxed = true;
            self.body.locals[cell as usize].cell = true;
            self.param_cells.push((l, cell));
            self.vars.insert(sym, cell);
        }
    }

    fn flush_param_cells(&mut self) {
        for (from, cell) in std::mem::take(&mut self.param_cells) {
            self.emit(StmtKind::Assign(
                Place::Local(cell),
                RValue::NewCell(Operand::Copy(Place::Local(from))),
            ));
        }
    }

    fn swap_out(&mut self) -> SavedState<'a> {
        SavedState {
            reachable: std::mem::take(&mut self.reachable),
            dead: self.dead,
            body: std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))),
            cur: self.cur,
            vars: std::mem::take(&mut self.vars),
            loops: std::mem::take(&mut self.loops),
            labels: std::mem::take(&mut self.labels),
            unwind: std::mem::take(&mut self.unwind),
            cleanups: std::mem::take(&mut self.cleanups),
            this_local: self.this_local.take(),
        }
    }

    fn swap_in(&mut self, s: SavedState<'a>) {
        self.body = s.body;
        self.cur = s.cur;
        self.vars = s.vars;
        self.loops = s.loops;
        self.labels = s.labels;
        self.unwind = s.unwind;
        self.cleanups = s.cleanups;
        self.this_local = s.this_local;
        self.reachable = s.reachable;
        self.dead = s.dead;
    }

    fn object_lit(&mut self, o: &'a ObjectExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = o.node_id();
        let ty = self.node_ty(node);
        let Ty::Shape(idx) = ty.inner().clone() else {
            return err(self.file, o.span, "an object literal of this type is not supported yet in the MIR builder");
        };
        let Some(shape) = self.a.shapes.get(idx as usize).cloned() else {
            return err(self.file, o.span, "unknown object layout");
        };

        // Fields are written in layout order, not source order, so a literal
        // that lists them the other way round still lands in the right slots.
        let mut values: Vec<Option<Operand>> = vec![None; shape.fields.len()];
        for prop in &o.properties {
            // A spread is the source's fields read out one by one, because
            // both layouts are known here. Nothing enumerates at run time and
            // a later property of the same name simply overwrites the slot.
            let ObjectPropertyKind::ObjectProperty(p) = prop else {
                let ObjectPropertyKind::SpreadProperty(sp) = prop else {
                    return err(self.file, o.span, "this object literal entry is not supported yet in the MIR builder");
                };
                let (rv, sty, sr) = self.expr(&sp.argument)?;
                let src = self.materialise(rv, sty.clone(), sr);
                let Ty::Shape(si) = sty.inner().clone() else {
                    return err(self.file, sp.span, format!("spreading `{sty}` needs a declared layout"));
                };
                let Some(sshape) = self.a.shapes.get(si as usize).cloned() else {
                    return err(self.file, sp.span, "unknown object layout");
                };
                let Some(base) = src.local() else {
                    return err(self.file, sp.span, "a spread source has to be in a local");
                };
                for (j, f) in sshape.fields.iter().enumerate() {
                    let Some(at) = shape.fields.iter().position(|g| g.name == f.name) else {
                        continue;
                    };
                    let load = RValue::Load(Place::Field {
                        base,
                        index: j as u32,
                        owner: FieldOwner::Shape(si),
                    });
                    let want = shape.fields[at].clone();
                    let (rv, t, r) = self.convert(load, f.ty.clone(), f.repr, &want.ty, want.repr);
                    values[at] = Some(self.materialise(rv, t, r));
                }
                continue;
            };
            let Some(name) = crate::infer::prop_name(&p.key) else {
                return err(self.file, o.span, "a computed key is not supported yet in the MIR builder");
            };
            let Some(at) = shape.fields.iter().position(|f| f.name == name) else {
                return err(self.file, o.span, format!("this layout has no field `{name}`"));
            };
            let f = shape.fields[at].clone();
            let (rv, t, r) = self.expr_as(&p.value, &f.ty, f.repr)?;
            values[at] = Some(self.materialise(rv, t, r));
        }

        let mut fields = Vec::new();
        for (i, v) in values.into_iter().enumerate() {
            fields.push(match v {
                Some(o) => o,
                None => zero_of(&shape.fields[i].ty, shape.fields[i].repr),
            });
        }
        Ok((RValue::Object { shape: idx, fields }, ty, Repr::F64))
    }

    fn array_lit(&mut self, a: &'a ArrayExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = a.node_id();
        let ty = self.node_ty(node);
        if let Ty::Tuple(items) = ty.inner().clone() {
            let Some(&shape) = self.a.tuple_shape.get(&items) else {
                return err(self.file, a.span, "unknown tuple layout");
            };
            let mut fields = Vec::new();
            for (i, el) in a.elements.iter().enumerate() {
                let Some(e) = el.as_expression() else {
                    return err(self.file, a.span, "a hole in a tuple is not supported yet in the MIR builder");
                };
                let want = items.get(i).cloned().unwrap_or(Ty::Void);
                let (rv, t, r) = self.expr_as(e, &want, Repr::F64)?;
                let o = self.materialise(rv, t.clone(), r);
                let later =
                    self.rest_impure(a.elements[i + 1..].iter().map(|x| x.as_expression()));
                fields.push(self.snapshot(o, &t, r, later));
            }
            return Ok((RValue::Tuple { shape, items: fields }, ty, Repr::F64));
        }
        let Ty::Array(elem) = ty.inner().clone() else {
            return err(self.file, a.span, "an array literal of this type is not supported yet in the MIR builder");
        };
        let elem_repr = self.elem_r(&elem);
        // A literal with no spread is built in one go, which is the common case
        // and lets the elements be stored straight into the payload.
        if !a.elements.iter().any(|e| matches!(e, ArrayExpressionElement::SpreadElement(_))) {
            let mut items = Vec::new();
            for el in &a.elements {
                let Some(e) = el.as_expression() else {
                    return err(self.file, 
                        a.span,
                        "holes in array literals are not supported yet in the MIR builder",
                    );
                };
                let (rv, t, r) = self.elem_as(e, &elem, elem_repr)?;
                let o = self.materialise(rv, t.clone(), r);
                let seen = items.len();
                let later =
                    self.rest_impure(a.elements[seen + 1..].iter().map(|x| x.as_expression()));
                items.push(self.snapshot(o, &t, r, later));
            }
            return Ok((RValue::Array { elem: (*elem).clone(), elem_repr, items }, ty, Repr::F64));
        }

        // With a spread the length is not known until it is run, so the array
        // is grown as it goes.
        let out = self.temp(ty.clone(), Repr::F64);
        let (size, _) = elem.layout(elem_repr);
        let seed = self.rt_call(
            "ts_array_new",
            vec![
                Operand::Const(Const::Int(size as i64)),
                Operand::Const(Const::Int(0)),
                elem_ops_operand(&elem),
            ],
            ty.clone(),
            Repr::F64,
        );
        self.emit(StmtKind::Assign(Place::Local(out), seed));
        for el in &a.elements {
            match el {
                ArrayExpressionElement::SpreadElement(sp) => {
                    let (rv, st, sr) = self.expr(&sp.argument)?;
                    let src = self.materialise(rv, st.clone(), sr);
                    // Spreading a string walks it by code point, which is what
                    // the iterator protocol does; splitting on "" would give
                    // UTF-16 code units instead and break outside the BMP.
                    let src = if st.inner() == &Ty::Str {
                        let chars = self.rt_call(
                            "ts_str_chars",
                            vec![src],
                            Ty::Array(Box::new(Ty::Str)),
                            Repr::F64,
                        );
                        self.materialise(chars, Ty::Array(Box::new(Ty::Str)), Repr::F64)
                    } else if matches!(st.inner(), Ty::Array(_) | Ty::TypedArray(_)) {
                        // A typed array is walked by index like any other, and
                        // the load out of its payload is what widens a byte
                        // into the `number` the destination holds.
                        src
                    } else if matches!(st.inner(), Ty::Iter(_)) {
                        self.runtime_array(&elem, "spreading", sp.span)?;
                        let arr = self.rt_call(
                            "ts_iter_rest",
                            vec![src],
                            Ty::Array(elem.clone()),
                            Repr::F64,
                        );
                        self.materialise(arr, Ty::Array(elem.clone()), Repr::F64)
                    } else if matches!(st.inner(), Ty::Map(..) | Ty::Set(_)) {
                        // Spreading a Set yields its elements and spreading a
                        // Map its entries; the runtime's dense snapshot is
                        // already in that order.
                        let helper: &'static str = if matches!(st.inner(), Ty::Set(_)) {
                            "ts_map_keys"
                        } else {
                            "ts_map_values"
                        };
                        self.runtime_array(&elem, "spreading", sp.span)?;
                        let arr = self.rt_call(
                            helper,
                            vec![src],
                            Ty::Array(elem.clone()),
                            Repr::F64,
                        );
                        self.materialise(arr, Ty::Array(elem.clone()), Repr::F64)
                    } else {
                        return err(self.file, 
                            sp.span,
                            format!("spreading {st} is not supported yet in the MIR builder"),
                        );
                    };
                    self.append_all(out, src, &elem, elem_repr, sp.span)?;
                }
                other => {
                    let Some(e) = other.as_expression() else {
                        return err(self.file, 
                            a.span,
                            "holes in array literals are not supported yet in the MIR builder",
                        );
                    };
                    let (rv, t, r) = self.elem_as(e, &elem, elem_repr)?;
                    let v = self.materialise(rv, t, r);
                    let slot = self.slot_temp(
                        (*elem).clone(),
                        elem_repr,
                        &Operand::Copy(Place::Local(out)),
                    );
                    let call = self.rt_call(
                        "ts_array_push_slot",
                        vec![Operand::Copy(Place::Local(out))],
                        (*elem).clone(),
                        elem_repr,
                    );
                    self.emit(StmtKind::Assign(Place::Local(slot), call));
                    self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(v)));
                }
            }
        }
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, Repr::F64))
    }

    /// A template literal is a left-to-right fold of concatenations, with each
    /// interpolation converted by what it is.
    fn template(&mut self, t: &'a TemplateLiteral<'a>) -> R<(RValue, Ty, Repr)> {
        let mut parts: Vec<Operand> = Vec::new();
        let mut exprs = t.expressions.iter();
        let mut seen = 0usize;
        for (i, q) in t.quasis.iter().enumerate() {
            let raw = q.value.cooked.as_ref().map(|c| c.to_string()).unwrap_or_default();
            if !raw.is_empty() || (i == 0 && t.quasis.len() == 1) {
                let s = self.intern(&raw);
                parts.push(Operand::Const(Const::Str(s)));
            }
            if let Some(e) = exprs.next() {
                let (rv, ety, er) = self.expr(e)?;
                let o = self.materialise(rv, ety.clone(), er);
                // The quasis are constants, so only a later hole can move this
                // read: `${i++}${i}` is two values and not one twice.
                let later = self.rest_impure(t.expressions[seen + 1..].iter().map(Some));
                let o = self.snapshot(o, &ety, er, later);
                parts.push(self.to_string_op(o, &ety, er, e.span())?);
                seen += 1;
            }
        }
        Ok(self.join_parts(parts))
    }

    /// The pieces of a concatenation as one value.
    ///
    /// Three or more go over together: folding them pairwise allocates a
    /// string per operator that nothing but the next operator reads, and each
    /// one rescans for a UTF-16 length both its operands already carry.
    fn join_parts(&mut self, mut parts: Vec<Operand>) -> (RValue, Ty, Repr) {
        // An empty literal contributes nothing, and `"" + n` is how a program
        // spells `String(n)`. Dropping it here is what stops that being a call
        // whose whole job is to hand back its second argument.
        if parts.len() > 1 {
            let empty = self.intern("");
            parts.retain(|o| !matches!(o, Operand::Const(Const::Str(s)) if *s == empty));
        }
        match parts.len() {
            0 => {
                let s = self.intern("");
                (RValue::Use(Operand::Const(Const::Str(s))), Ty::Str, Repr::F64)
            }
            1 => (RValue::Use(parts.pop().expect("one part")), Ty::Str, Repr::F64),
            2 => {
                let r = parts.pop().expect("two parts");
                let l = parts.pop().expect("two parts");
                (RValue::Binary(BinOp::Concat, l, r), Ty::Str, Repr::F64)
            }
            _ => (RValue::ConcatN(parts), Ty::Str, Repr::F64),
        }
    }

    /// Whether `place = <right>` is `x = x + ...`, which the runtime can
    /// append to rather than copy past.
    ///
    /// Three things have to hold. The target is a plain local, so no closure
    /// and no cell holds the same string. The leftmost operand of the chain is
    /// that same local, so the value being read is the one being overwritten.
    /// And everything else in the chain is pure, because these operands are
    /// read where the call is rather than where the source wrote them, and
    /// `acc += f()` with an `f` that assigns to `acc` would otherwise take the
    /// value from the wrong side of the call.
    fn appends_to(&mut self, place: &Place, right: &'a Expression<'a>) -> bool {
        let Place::Local(target) = place else { return false };
        let mut e = right.without_parentheses();
        loop {
            match e {
                Expression::BinaryExpression(b)
                    if b.operator == BinaryOperator::Addition
                        && self.node_ty(node_id_of_binary(b)) == Ty::Str =>
                {
                    if !self.pure_expr(&b.right) {
                        return false;
                    }
                    e = b.left.without_parentheses();
                }
                Expression::Identifier(id) => {
                    return matches!(self.ident_place(id), Ok((Place::Local(l), Ty::Str, _)) if l == *target);
                }
                _ => return false,
            }
        }
    }

    /// The leaves of a left-leaning `+` chain that concatenates, in the order
    /// the source wrote them.
    ///
    /// Only a sub-expression that is itself a string concatenation is
    /// descended into: `1 + 2 + "x"` adds before it concatenates, and the
    /// checker's type for the inner node is what says so.
    fn concat_leaves(&mut self, e: &'a Expression<'a>, out: &mut Vec<&'a Expression<'a>>) {
        if let Expression::BinaryExpression(b) = e {
            if b.operator == BinaryOperator::Addition
                && self.node_ty(node_id_of_binary(b)) == Ty::Str
            {
                self.concat_leaves(&b.left, out);
                self.concat_leaves(&b.right, out);
                return;
            }
        }
        out.push(e);
    }

    /// Those leaves as string operands, evaluated left to right.
    fn concat_operands(&mut self, leaves: &[&'a Expression<'a>]) -> R<Vec<Operand>> {
        let mut out = Vec::new();
        for (i, leaf) in leaves.iter().enumerate() {
            let (rv, ty, r) = self.expr(leaf)?;
            let o = self.materialise(rv, ty.clone(), r);
            let later = self.rest_impure(leaves[i + 1..].iter().map(|x| Some(*x)));
            let o = self.snapshot(o, &ty, r, later);
            out.push(self.to_string_op(o, &ty, r, leaf.span())?);
        }
        Ok(out)
    }

    /// The string form of a value.
    ///
    /// This used to answer a type it had no conversion for with the value
    /// unchanged, so `String(x)` over an array handed a raw pointer to
    /// something that then read it as a string and faulted, a long way from
    /// the cause. A type with no string form is named here instead.
    fn to_string_op(&mut self, o: Operand, ty: &Ty, repr: Repr, span: Span) -> R<Operand> {
        let helper: &'static str = match (ty, repr) {
            // A literal string type and a union of them are held exactly as a
            // `string` is, so they are already in string form.
            (Ty::Str | Ty::StrLit(_) | Ty::StrSet(_), _) => return Ok(o),
            (Ty::Bool, _) => "ts_bool_to_str",
            (Ty::Num, Repr::Int) => "ts_int_to_str",
            (Ty::Num, Repr::F64) => "ts_num_to_str",
            // An error's string form is its name and its message, the way
            // `Error.prototype.toString` builds it. Nothing else has a
            // `toString` here, so nothing else converts.
            (Ty::Class(c), _) if crate::infer::Infer::derives_from(self.a, c, "Error") => {
                "ts_error_to_str"
            }
            _ => {
                return err(
                    self.file,
                    span,
                    format!("there is no string form of a `{ty}` yet"),
                )
            }
        };
        let rv = self.rt_call(helper, vec![o], Ty::Str, Repr::F64);
        Ok(self.into_temp(rv, Ty::Str, Repr::F64))
    }

    /// Resolve an assignment target to the place it writes and the type that
    /// place holds.
    /// The place a `o.p` names, for an assignment and for `delete`.
    ///
    /// Both need the same field lookup and the same errors, and having it
    /// twice is how the two would come to disagree about which properties
    /// exist.
    fn member_place(&mut self, m: &'a StaticMemberExpression<'a>) -> R<(Place, Ty, Repr)> {
            let prop = m.property.name.as_str().to_string();
            if let Some(c) = self.class_value(&m.object) {
                let Some((owner, f)) = self.a.static_field(&c, &prop) else {
                    return err(self.file, m.span, format!("`{c}` has no static `{prop}`"));
                };
                let g = Analysis::static_global(&owner, &prop);
                return Ok((Place::Global(g), f.ty, f.repr));
            }
            let (orv, ot, or_) = self.expr(&m.object)?;
            let o = self.materialise(orv, ot.clone(), or_);
            let Some(base_local) = o.local() else {
                return err(self.file, m.span, "this assignment target is not supported yet in the MIR builder");
            };
            match ot.inner() {
                Ty::Shape(idx) => {
                    let Some(shape) = self.a.shapes.get(*idx as usize).cloned() else {
                        return err(self.file, m.span, "unknown object layout");
                    };
                    let Some(index) = shape.fields.iter().position(|f| f.name == prop)
                    else {
                        return err(self.file, m.span, format!("this object has no field `{prop}`"));
                    };
                    let f = shape.fields[index].clone();
                    Ok((
                        Place::Field {
                            base: base_local,
                            index: index as u32,
                            owner: FieldOwner::Shape(*idx),
                        },
                        f.ty,
                        f.repr,
                    ))
                }
                Ty::Class(name) => {
                    let Some(info) = self.a.classes.get(name) else {
                        return err(self.file, m.span, format!("unknown class `{name}`"));
                    };
                    let Some(index) = info.fields.iter().position(|f| f.name == prop) else {
                        return err(self.file, m.span, format!("`{name}` has no field `{prop}`"));
                    };
                    let f = info.fields[index].clone();
                    Ok((
                        Place::Field {
                            base: base_local,
                            index: index as u32,
                            owner: FieldOwner::Class(name.clone()),
                        },
                        f.ty,
                        f.repr,
                    ))
                }
                other => err(self.file, 
                    m.span,
                    format!("assigning to a field of {other} is not supported yet in the MIR builder"),
                ),
            }
    }

    fn target_place(&mut self, t: &'a AssignmentTarget<'a>) -> R<(Place, Ty, Repr)> {
        match t {
            AssignmentTarget::AssignmentTargetIdentifier(id) => self.ident_place(id),
            AssignmentTarget::PrivateFieldExpression(p) => {
                let prop = format!("#{}", p.field.name);
                let (orv, ot, or_) = self.expr(&p.object)?;
                let o = self.materialise(orv, ot.clone(), or_);
                let Some(base_local) = o.local() else {
                    return err(self.file, p.span, "this assignment target is not supported yet in the MIR builder");
                };
                let Ty::Class(cname) = ot.inner().clone() else {
                    return err(self.file, p.span, format!("`{ot}` has no field `{prop}`"));
                };
                let Some(ci) = self.a.classes.get(&cname) else {
                    return err(self.file, p.span, format!("unknown class `{cname}`"));
                };
                let Some((index, f)) = ci.field(&prop) else {
                    return err(self.file, p.span, format!("`{cname}` has no field `{prop}`"));
                };
                let (fty, frepr) = (f.ty.clone(), f.repr);
                Ok((
                    Place::Field {
                        base: base_local,
                        index: index as u32,
                        owner: FieldOwner::Class(cname),
                    },
                    fty,
                    frepr,
                ))
            }
            AssignmentTarget::StaticMemberExpression(m) => self.member_place(m),
            AssignmentTarget::ComputedMemberExpression(m) => {
                let (orv, ot, or_) = self.expr(&m.object)?;
                let o = self.materialise(orv, ot.clone(), or_);
                let (irv, it, ir) = self.expr(&m.expression)?;
                let idx = self.materialise(irv, it, ir);
                let Some(base_local) = o.local() else {
                    return err(self.file, m.span, "this assignment target is not supported yet in the MIR builder");
                };
                match ot.inner() {
                    Ty::Array(elem) => {
                        let e = (**elem).clone();
                        let repr = self.elem_r(&e);
                        let idx = self.to_int(idx);
                        // A store past the end grows the array, and growing it
                        // moves the payload, so the call has to stay inside the
                        // loop and every element pointer has to be reloaded
                        // after it. Where `infer.rs` already proved the index
                        // inside the array, or the loop was split on a test
                        // that says this array is long enough, there is nothing
                        // to grow.
                        let named = match &m.object {
                            Expression::Identifier(id) => self.sym_of_ref(id),
                            _ => None,
                        };
                        let guarded = named.is_some_and(|sy| self.no_grow.contains(&sy));
                        if !guarded && !self.a.unchecked.contains(&t.node_id()) {
                            self.ensure_capacity(o.clone(), idx.clone());
                        }
                        Ok((
                            Place::Index { base: base_local, index: Box::new(idx) },
                            e,
                            repr,
                        ))
                    }
                    other => err(self.file, 
                        m.span,
                        format!("assigning into {other} is not supported yet in the MIR builder"),
                    ),
                }
            }
            other => err(self.file, 
                other.span(),
                "this assignment target is not supported yet in the MIR builder",
            ),
        }
    }

    fn assign(&mut self, a: &'a AssignmentExpression<'a>) -> R<(RValue, Ty, Repr)> {
        // A property backed by a setter is a call, not a store, so the target
        // is resolved before anything asks for a place it does not have.
        if let AssignmentTarget::StaticMemberExpression(m) = &a.left {
            let obj_ty = self.a.ty.get(&m.object.node_id()).cloned();
            if let Some(Ty::Class(cname)) = obj_ty.map(|t| t.inner().clone()) {
                let prop = m.property.name.as_str();
                if let Some(st) =
                    self.a.classes.get(&cname).and_then(|c| c.setters.get(prop)).cloned()
                {
                    if a.operator != AssignmentOperator::Assign {
                        return err(self.file, 
                            a.span,
                            "compound assignment through a setter is not supported yet in the MIR builder",
                        );
                    }
                    let (orv, ot, or_) = self.expr(&m.object)?;
                    let recv = self.materialise(orv, ot, or_);
                    let want = st.params.first().cloned().unwrap_or(Ty::Num);
                    let wr = st.param_repr.first().copied().unwrap_or(Repr::F64);
                    let (vrv, vt, vr) = self.expr_as(&a.right, &want, wr)?;
                    let v = self.materialise(vrv, vt, vr);
                    let rv = self.user_call(
                        st.ll_name.clone(),
                        vec![recv, v.clone()],
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(rv));
                    return Ok((RValue::Use(v), want, wr));
                }
            }
            // The same shape for a property the table declares a write half
            // for, which is a call rather than a store for the same reason: a
            // `URL`'s components are held by the parser and not as fields.
            let recv_ty = self.a.ty.get(&m.object.node_id()).cloned();
            if let Some(t) = recv_ty {
                let prop = m.property.name.as_str();
                if let Some(st) = crate::api::setter_on(t.inner(), prop) {
                    if a.operator != AssignmentOperator::Assign {
                        return err(self.file, a.span,
                            "compound assignment through a setter is not supported yet in the MIR builder");
                    }
                    let sig = st.sig(t.inner());
                    let want = sig.params.first().cloned().unwrap_or(Ty::Str);
                    let (orv, ot, or_) = self.expr(&m.object)?;
                    let recv = self.materialise(orv, ot, or_);
                    let (vrv, vt, vr) = self.expr_as(&a.right, &want, Repr::F64)?;
                    let v = self.materialise(vrv, vt, vr);
                    let crate::api::Lower::Rt(name, _) = st.lower else {
                        return err(self.file, a.span,
                            format!("`{prop}` is declared but not implemented yet"));
                    };
                    let rv = self.rt_call(name, vec![recv, v.clone()], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(rv));
                    return Ok((RValue::Use(v), want, Repr::F64));
                }
            }
        }
        // A typed array is fixed length, so a store outside it is dropped: it
        // neither grows the array the way `Array` does nor traps the way a
        // checked read does. The right hand side is still evaluated, because
        // `a[9] = f()` calls `f`, and the expression still yields it
        // untruncated, because that is the value node hands back.
        if let AssignmentTarget::ComputedMemberExpression(m) = &a.left {
            let obj_ty = self.a.ty.get(&m.object.node_id()).map(|t| t.inner().clone());
            if matches!(obj_ty, Some(Ty::TypedArray(_))) {
                let (orv, ot, or_) = self.expr(&m.object)?;
                let o = self.materialise(orv, ot, or_);
                let (irv, it, ir) = self.expr(&m.expression)?;
                let idx = self.materialise(irv, it, ir);
                let idx = self.to_int(idx);
                let Some(base) = o.local() else {
                    return err(
                        self.file,
                        m.span,
                        "this assignment target is not supported yet in the MIR builder",
                    );
                };
                let len = self.into_temp(RValue::Len(o.clone()), Ty::Num, Repr::Int);
                let nonneg = self.into_temp(
                    RValue::Binary(BinOp::Ge, idx.clone(), Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                );
                let below = self.into_temp(
                    RValue::Binary(BinOp::Lt, idx.clone(), len),
                    Ty::Bool,
                    Repr::Int,
                );
                let in_range = self.into_temp(
                    RValue::Binary(BinOp::BitAnd, nonneg, below),
                    Ty::Bool,
                    Repr::Int,
                );
                let node = a.node_id();
                let want = self.node_ty(node);
                let wr = self.node_repr(node);

                if a.operator == AssignmentOperator::Assign {
                    // The value is held the way the source wrote it and
                    // narrowed only on its way into the payload, so
                    // `b[0] = 3.7` stores 3 and answers 3.7, which is the
                    // pair node gives. Narrowing first answered 3 twice.
                    let rr = self.node_repr(a.right.node_id());
                    let (vrv, vt, vr) = self.expr_as(&a.right, &Ty::Num, rr)?;
                    let v = self.materialise(vrv, vt, vr);
                    let stored = self.to_int(v.clone());
                    let store = self.fresh();
                    let join = self.fresh();
                    self.terminate(Term::If { cond: in_range, then: store, else_: join });
                    self.start(store);
                    self.emit(StmtKind::Assign(
                        Place::Index { base, index: Box::new(idx) },
                        RValue::Use(stored),
                    ));
                    self.terminate(Term::Goto(join));
                    self.start(join);
                    return Ok(self.convert(RValue::Use(v), Ty::Num, vr, &want, wr));
                }

                let bin = match a.operator {
                    AssignmentOperator::Addition => BinOp::Add,
                    AssignmentOperator::Subtraction => BinOp::Sub,
                    AssignmentOperator::Multiplication => BinOp::Mul,
                    AssignmentOperator::Division => BinOp::Div,
                    AssignmentOperator::Remainder => BinOp::Rem,
                    other => {
                        return err(
                            self.file,
                            a.span,
                            format!(
                                "`{}` into a typed array is not supported yet in the MIR builder",
                                other.as_str()
                            ),
                        )
                    }
                };
                // Read, then operate, then store, and the read is what makes
                // this more than the plain store: outside the array it is
                // `undefined`, so the arithmetic is on a NaN and the answer is
                // one, which is what node prints for `b[9] += 1`. The whole
                // thing runs in doubles for that reason and narrows only on
                // the branch that stores.
                let old = self.temp(Ty::Num, Repr::F64);
                let have = self.fresh();
                let missing = self.fresh();
                let read = self.fresh();
                self.terminate(Term::If { cond: in_range.clone(), then: have, else_: missing });

                self.start(have);
                let load = RValue::Load(Place::Index {
                    base,
                    index: Box::new(idx.clone()),
                });
                let (widened, _, _) =
                    self.convert(load, Ty::Num, Repr::Int, &Ty::Num, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(old), widened));
                self.terminate(Term::Goto(read));

                self.start(missing);
                self.emit(StmtKind::Assign(
                    Place::Local(old),
                    RValue::Use(Operand::Const(Const::F64(f64::NAN.to_bits()))),
                ));
                self.terminate(Term::Goto(read));

                self.start(read);
                // JavaScript reads the element before it evaluates the right
                // hand side, so this is where the right hand side goes.
                let (rrv, rt, rr) = self.expr_as(&a.right, &Ty::Num, Repr::F64)?;
                let rhs = self.materialise(rrv, rt, rr);
                let res = self.into_temp(
                    RValue::Binary(bin, Operand::Copy(Place::Local(old)), rhs),
                    Ty::Num,
                    Repr::F64,
                );
                let stored = self.to_int(res.clone());
                let store = self.fresh();
                let join = self.fresh();
                self.terminate(Term::If { cond: in_range, then: store, else_: join });
                self.start(store);
                self.emit(StmtKind::Assign(
                    Place::Index { base, index: Box::new(idx) },
                    RValue::Use(stored),
                ));
                self.terminate(Term::Goto(join));
                self.start(join);
                return Ok(self.convert(RValue::Use(res), Ty::Num, Repr::F64, &want, wr));
            }
        }
        let (place, ty, repr) = self.target_place(&a.left)?;

        let elem_store = matches!(place, Place::Index { .. });
        let rv = match a.operator {
            AssignmentOperator::Assign if elem_store => {
                self.elem_as(&a.right, &ty, repr)?.0
            }
            // `acc = acc + x` is what a string built in a loop looks like, and
            // the runtime can append to the buffer rather than build a rope
            // node over it, because the value being read is the one this
            // statement is about to overwrite.
            AssignmentOperator::Assign if ty == Ty::Str && self.appends_to(&place, &a.right) => {
                let mut leaves = Vec::new();
                self.concat_leaves(&a.right, &mut leaves);
                let parts = self.concat_operands(&leaves)?;
                RValue::AppendN(parts)
            }
            AssignmentOperator::Assign => self.expr_as(&a.right, &ty, repr)?.0,
            // The target is read once, and the right hand side is evaluated
            // only on the branch that stores, so `a[f()] ??= g()` calls `f`
            // once and `g` only when it stores.
            AssignmentOperator::LogicalAnd
            | AssignmentOperator::LogicalOr
            | AssignmentOperator::LogicalNullish => {
                let old = self.into_temp(RValue::Load(place.clone()), ty.clone(), repr);
                let store_when_true = a.operator != AssignmentOperator::LogicalOr;
                let cond = if a.operator == AssignmentOperator::LogicalNullish {
                    self.is_nullish(old, &ty)
                } else {
                    self.truthy(old, &ty)
                };
                let store = self.fresh();
                let join = self.fresh();
                if store_when_true {
                    self.terminate(Term::If { cond, then: store, else_: join });
                } else {
                    self.terminate(Term::If { cond, then: join, else_: store });
                }
                self.start(store);
                let (rrv, _, _) = self.expr_as(&a.right, &ty, repr)?;
                self.emit(StmtKind::Assign(place.clone(), rrv));
                self.terminate(Term::Goto(join));
                self.start(join);
                let node = a.node_id();
                let want = self.node_ty(node);
                let wr = self.node_repr(node);
                return Ok(self.convert(RValue::Load(place), ty, repr, &want, wr));
            }
            op => {
                // `x op= y` is `x = x op y`, so every operator the binary
                // form has belongs here. Five of the twelve were missing, so
                // `a &= 1` and `a **= 2` were refused where `a & 1` and
                // `a ** 2` were not.
                let bin = match op {
                    AssignmentOperator::Addition if ty == Ty::Str => BinOp::Concat,
                    AssignmentOperator::Addition => BinOp::Add,
                    AssignmentOperator::Subtraction => BinOp::Sub,
                    AssignmentOperator::Multiplication => BinOp::Mul,
                    AssignmentOperator::Division => BinOp::Div,
                    AssignmentOperator::Remainder => BinOp::Rem,
                    AssignmentOperator::BitwiseAnd => BinOp::BitAnd,
                    AssignmentOperator::BitwiseOR => BinOp::BitOr,
                    AssignmentOperator::BitwiseXOR => BinOp::BitXor,
                    AssignmentOperator::ShiftLeft => BinOp::Shl,
                    AssignmentOperator::ShiftRight => BinOp::Shr,
                    AssignmentOperator::ShiftRightZeroFill => BinOp::UShr,
                    // Exponentiation is an intrinsic rather than a `BinOp`,
                    // and `Math.pow` is the same call with the same reduction
                    // for a squaring.
                    AssignmentOperator::Exponential => {
                        let old = self.into_temp(RValue::Load(place.clone()), ty.clone(), repr);
                        let old = self.coerce(old, Ty::Num, repr, Repr::F64);
                        let (rrv, rt, rr) = self.expr_as(&a.right, &Ty::Num, Repr::F64)?;
                        let r = self.materialise(rrv, rt, rr);
                        let call = RValue::Call {
                            func: Callee::Intrinsic("llvm.pow.f64".into(), "double"),
                            args: vec![old, r],
                        };
                        let (rv, _, _) = self.convert(call, Ty::Num, Repr::F64, &ty, repr);
                        self.emit(StmtKind::Assign(place.clone(), rv));
                        return Ok((RValue::Use(Operand::Copy(place)), ty, repr));
                    }
                    other => {
                        return err(self.file, a.span, format!("`{}` is not supported yet in the MIR builder", other.as_str()))
                    }
                };
                // `acc += x` is the same append as `acc = acc + x`, and it
                // needs the target read once rather than into a temporary the
                // append would then see a second reference through.
                if bin == BinOp::Concat
                    && matches!(place, Place::Local(_))
                    && self.pure_expr(&a.right)
                {
                    let (rrv, rt, rr) = self.expr(&a.right)?;
                    let r = self.materialise(rrv, rt.clone(), rr);
                    let r = self.to_string_op(r, &rt, rr, a.right.span())?;
                    let rv = RValue::AppendN(vec![Operand::Copy(place.clone()), r]);
                    self.emit(StmtKind::Assign(place.clone(), rv));
                    return Ok((RValue::Use(Operand::Copy(place)), ty, repr));
                }
                // JavaScript reads the target before it evaluates the right
                // hand side, so `acc += f()` uses the value `acc` had on the
                // way in even when `f` assigns to it. Reading it in the
                // statement that stores the result would read it afterwards.
                let old = self.into_temp(RValue::Load(place.clone()), ty.clone(), repr);
                let (rrv, rt, rr) = if bin == BinOp::Concat {
                    self.expr(&a.right)?
                } else if elem_store {
                    self.elem_as(&a.right, &ty, repr)?
                } else {
                    self.expr_as(&a.right, &ty, repr)?
                };
                let r = self.materialise(rrv, rt.clone(), rr);
                let r = if bin == BinOp::Concat {
                    self.to_string_op(r, &rt, rr, a.right.span())?
                } else {
                    r
                };
                if is_bitwise(bin) {
                    let (rv, _, _) =
                        self.bitwise(bin, (old, ty.clone(), repr), (r, rt, rr), ty.clone(), repr);
                    rv
                } else {
                    RValue::Binary(bin, old, r)
                }
            }
        };
        self.emit(StmtKind::Assign(place.clone(), rv));
        Ok((RValue::Use(Operand::Copy(place)), ty, repr))
    }
}

/// The numeric constants `Math` and `Number` expose. These are values, not
/// calls, so they fold into the instruction that uses them.
fn numeric_constant(object: &str, name: &str) -> Option<f64> {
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
        Ty::Num if r == Repr::Int => Const::Int(0),
        Ty::Num => Const::F64(0),
        Ty::Bool => Const::Bool(false),
        _ => Const::Undef,
    })
}

// oxc exposes node ids through the AST nodes rather than the enum, so these
// pull the id out of whichever variant is in hand.
/// One argument of a call after a tuple spread has been written out.
enum ArgSrc<'a> {
    Expr(&'a Expression<'a>),
    /// An element of a tuple that was evaluated into `base`.
    Field(LocalId, u32, u32, Ty),
}

/// What `typeof` answers for a type that cannot be nullish.
fn type_of_name(t: &Ty) -> &'static str {
    match t {
        Ty::Num => "number",
        Ty::Str => "string",
        Ty::Bool => "boolean",
        Ty::Undef | Ty::Void | Ty::Never => "undefined",
        Ty::Fn(_) => "function",
        _ => "object",
    }
}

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
}

impl<'a> Adapter<'a> {
    fn cb(&self) -> &'a Expression<'a> {
        match self {
            Adapter::Map { cb, .. } | Adapter::Filter { cb } => cb,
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
/// A property name as it appears in the document: quoted, and escaped by the
/// same rules the runtime uses for a value.
/// One past the last argument that can write to something an earlier one read,
/// so an argument at a lower index has to be taken where it is written.
fn arg_impure_from<'x>(
    flat: &[ArgSrc<'x>],
    pure: impl Fn(&Expression<'x>) -> bool,
) -> usize {
    let mut last = 0;
    for (i, src) in flat.iter().enumerate() {
        let clean = match src {
            ArgSrc::Expr(e) => pure(e),
            // Already read out of a tuple the spread built.
            ArgSrc::Field(..) => true,
        };
        if !clean {
            last = i + 1;
        }
    }
    last
}

/// The operators that work on 32-bit integers rather than on doubles.
fn is_bitwise(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr | BinOp::UShr
    )
}

fn json_quoted(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 2);
    out.push('"');
    for c in name.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_key_order(sh: &crate::infer::Shape) -> Vec<String> {
    if sh.keys.is_empty() {
        return sh.fields.iter().map(|f| f.name.clone()).collect();
    }
    sh.keys.clone()
}

fn elem_ops_operand(elem: &Ty) -> Operand {
    Operand::Const(Const::ElemOps(elem.clone()))
}

/// Which of `then`, `catch` and `finally` a reaction is. All three are the same
/// task awaiting the same promise; they differ only in which settlement runs
/// the callback and what the chained promise answers with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reaction {
    Then,
    Catch,
    Finally,
}

impl Reaction {
    fn tag(self) -> &'static str {
        match self {
            Reaction::Then => "then",
            Reaction::Catch => "catch",
            Reaction::Finally => "finally",
        }
    }
}
