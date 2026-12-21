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

use std::sync::Arc;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::fmt::Write as _;

use oxc_span::Span;

use crate::ty::{Repr, Ty};

pub type BlockId = u32;
pub type LocalId = u32;

/// LLVM branch-weight metadata id for a cold `then` edge (shared with wasm IR
/// emission and the native emitter).
pub const MD_COLD: u32 = 3;
/// The same weights the other way round: the `else` is the cold edge.
pub const MD_WARM: u32 = 4;

/// A structural view's receiver ownership and callable entry symbols.
/// Entries are ordinary MIR bodies; absent optional members have no entry.
#[derive(Clone, Debug)]
pub struct WitnessTable {
    pub receiver: Ty,
    /// Ordinary adapter returning the receiver as an owned unknown.
    pub value: Option<String>,
    pub entries: Vec<Option<String>>,
    /// Requested dynamic property operations, after the declared member rows.
    pub properties: Vec<Option<String>>,
    /// The layout this is a view of, written into the witness's header so
    /// a method reading `this` through another view can find its table.
    pub view: Option<u32>,
    /// Whether `receiver` is stored directly as an unwrapped `TS_OBJ_PLAIN`
    /// pointer behind `Ty::Iface` (no `TsIface` heap wrapper).
    pub unwrapped: bool,
}

/// Whether `ty` stands directly behind `Ty::Iface` without a `TsIface` wrapper.
///
/// True when its runtime pointer is always `null` or a `TS_OBJ_PLAIN` object
/// carrying its layout id in the 4-byte header word (including `Ty::Fn(_)`
/// closures carrying `closure_inline_lid` and `sig_desc >= 0`). Strips at most
/// one `Ty::Opt`; never unwraps `Ty::Sum` (whose low 3 bits carry sum tags).
pub fn is_unwrapped_iface_receiver(a: &crate::infer::Analysis, ty: &crate::ty::Ty) -> bool {
    let inner = match ty {
        crate::ty::Ty::Opt(inner, _) => inner.as_ref(),
        other => other,
    };
    match inner {
        crate::ty::Ty::Shape(_) | crate::ty::Ty::Fn(_) => true,
        crate::ty::Ty::Class(c) => {
            a.classes.get(c.as_str()).is_some_and(|ci| ci.native.is_none())
                && crate::infer::Infer::native_of(a, c.as_str()).is_none()
        }
        _ => false,
    }
}

/// One arm of `ts.view.<shape>`: an object whose header carries this
/// number, a layout's or a view's, is read through this table.
#[derive(Clone, Debug)]
pub struct ViewArm {
    pub is_view: bool,
    pub id: u32,
    pub table: String,
}

impl WitnessTable {
    /// Receiver element ops, canonical identity, and erasure precede member entries.
    pub const HEADER_SLOTS: u32 = 3;
    /// Sentinel slot for a bound call whose entry is `None` in every surviving
    /// witness table of its view (or lies in an unreachable block after guard
    /// pruning). The emitter folds it to the return type's default constant
    /// without touching the vtable.
    pub const ALWAYS_NULL_SLOT: u32 = u32::MAX;
}

/// The table `ts.view.<view>` answers for no object at all, which is the
/// receiver of a method called off its object.
pub fn absent_witness(view: u32) -> String {
    format!("vt.{view}.undefined")
}

/// The table `ts.view.<view>` answers when unwrapping a witness over a
/// `Record<string, unknown>` (`TsMap`).
pub fn record_witness(view: u32) -> String {
    format!("vt.{view}.Record_string__unknown_")
}

/// A function body. Methods, lambdas and the module's top level are all one of
/// these; nothing about the CFG cares which it came from.
#[derive(Clone, Debug)]
pub struct Body {
    /// The LLVM symbol this becomes.
    pub name: String,
    pub locals: Vec<LocalDecl>,
    /// `locals[params[i]]` is the i-th parameter. Parameters are the first
    /// locals declared, so a parameter's index is its position.
    pub params: Vec<LocalId>,
    /// The local holding the number of arguments the caller actually wrote,
    /// where the body reads it.
    ///
    /// Every closure entry takes that count as its last parameter, a closure
    /// being reached through a pointer and the call site being the only side
    /// that knows what it passed. Where the body does not read it the emitter
    /// still declares it, so that one signature answers for every closure and
    /// a value may be held at any type it fits; where the body does, this
    /// names the local it arrives in and it is the last of `params`.
    pub argc: Option<LocalId>,
    pub blocks: Vec<Block>,
    pub ret: (Ty, Repr),
    /// The body answers the bits of whatever it returns, in an `i64`: a
    /// double's, a pointer's, a boolean's. For a callback the runtime calls
    /// through one pointer type whatever the element, the way an iterator's
    /// cursor does. The `Return` still hands the value over owned, which is
    /// what makes this a flag on the body rather than a `ToBits` at the
    /// return: that reads the value without taking it, and the release pass
    /// would release it behind the runtime's back.
    pub returns_bits: bool,
    /// The body runs as a coroutine, so a return resolves a promise instead of
    /// returning, and every parked point is a place a value can be held.
    pub is_async: bool,
    /// The body is a generator: it suspends at `yield` and is driven by
    /// `next()` rather than by the scheduler.
    pub is_generator: bool,
    /// What a generator declares it hands over, which is not `ret`: a
    /// generator returns nothing and yields many times. A `yield` converts to
    /// it the way a `return` converts to `ret`, so `yield "a"` in a
    /// `Generator<string | Uint8Array>` arrives tagged as the member it is.
    pub yields: Option<Ty>,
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
    /// One worker's module top level, which is an entry point of this program
    /// and not *the* entry point.
    ///
    /// Separate from `is_entry` because what that flag carries is `main`'s
    /// shape and `main`'s prologue: `argc` and `argv`, an `i32` result, the
    /// wasm instantiations, the addon registrations and the layouts the
    /// runtime is handed before the first statement. All of that is the
    /// program's and happens once, on the thread that starts it. What a worker
    /// shares with it is only that nothing in the module names it, the caller
    /// being `ts_worker_start` through a pointer, so it has to be a root of the
    /// dead-code walk.
    pub is_worker: bool,
    /// Whether this is a worker's teardown rather than its module top level.
    ///
    /// It writes a null over every binding that worker's files made, and it
    /// runs once the thread's loop has drained, which is after every frame
    /// that could be borrowing one is gone. So its stores are not a reason to
    /// call a binding unstable, which is the one thing that distinguishes it
    /// from the body it is paired with.
    pub is_teardown: bool,
    /// The environment this body reads is alive for the whole call, so a value
    /// taken out of it needs no reference of its own.
    ///
    /// True only of a lambda `ferrits:parallel` lifted into a kernel, and the
    /// proof is that lowering's rather than this pass's: the callback is
    /// written at the call, so the closure has exactly one use, the lowering
    /// holds it in a local across `ts_par_run`, and nothing the body can reach
    /// names it. An ordinary lambda has none of that, JavaScript letting a
    /// function drop the last reference to itself while it is running, which is
    /// why this is a flag rather than the default.
    ///
    /// What it buys is the whole of what made a counted capture a data race:
    /// binding an environment slot to a local took a reference, so every slice
    /// ran the same non-atomic increment on one header, which is what `--tsan`
    /// reported.
    pub env_borrowed: bool,
    /// The body is the slow path of a dispatch and is emitted `cold`: what
    /// that buys is in the caller, whose register allocator then keeps the
    /// fast path's values in registers and spills them around this call
    /// alone. The `.fallback` of a call through `any` is one, and with the
    /// spill in the loop instead of behind it `benchmarks/core/any_calls.ts`
    /// ran 2.7 ms against bun's 1.9; with it there, 1.9.
    pub cold: bool,
    /// The body is kept out of its one caller, which is what `coro::guard`
    /// makes of a coroutine: inlined into the frame holding the catch-all,
    /// every call in it would become an `invoke` again.
    pub noinline: bool,
    /// The body is a slow path the compiler wrote for a type, a converter, a
    /// reader of an `unknown`, a printer, and is optimised for size: what it
    /// does is dispatch and call, and inlining into it and unrolling it only
    /// multiplies a program's thousands of them.
    pub small: bool,
    /// Demand-driven module initialiser for a pure embedded `lib/node/` module
    /// or a `"sideEffects": false` package binding/chunk. Calls to this body
    /// from `main` / `worker.N` are deferred until live code reads at least one
    /// global it writes, and deleted otherwise.
    pub lazy_init: bool,
    /// Module globals known to be written (or mutated) by a `lazy_init` body
    /// before its statement is lowered on demand, or same-file globals mutated
    /// by a side-effect-free package init chunk. Empty for ordinary bodies.
    pub lazy_writes: Vec<String>,
    /// Per-file module top-level initialiser split out of `main` / `worker.N`
    /// in multi-file programs so each module's top level compiles once and in
    /// parallel across shards instead of forming a multi-megabyte monolith.
    pub is_module_init: bool,
    /// Compiler-generated per-class helper (such as `ts.inspect.class.*`) that
    /// is only reachable if some live class derives from this class.
    pub requires_class: Option<String>,
    /// Where a call that is not inside any `try` unwinds to: one block per
    /// body, holding nothing but a `Resume`, created the first time something
    /// needs it. Whether it earns a landing pad is not knowable until `rc.rs`
    /// has decided what this frame owns across each call, so every such edge
    /// is recorded and the ones with no release behind them are deleted after.
    pub fallback_pad: Option<BlockId>,
}

pub const ENTRY: BlockId = 0;

pub fn uninitialised_reads(body: &Body) -> HashSet<LocalId> {
    let nb = body.blocks.len();
    let nl = body.locals.len();
    if nb == 0 || nl == 0 {
        return HashSet::default();
    }
    let mut is_param = vec![false; nl];
    for &p in &body.params {
        if (p as usize) < nl {
            is_param[p as usize] = true;
        }
    }
    // Only a non-parameter local that is read before being written in at least
    // one block can ever be an uninitialised read. Filtering to those shrinks
    // the bitset width by 100x-1000x on large bodies full of block-local temps.
    let mut is_candidate = vec![false; nl];
    let mut local_written = vec![0u32; nl];
    let mut stamp: u32 = 0;
    for blk in &body.blocks {
        stamp = stamp.wrapping_add(1);
        if stamp == 0 {
            local_written.fill(0);
            stamp = 1;
        }
        for stmt in &blk.stmts {
            let (reads, writes) = crate::mir::statement_effects(&stmt.kind);
            for l in reads {
                let li = l as usize;
                if li < nl && !is_param[li] && local_written[li] != stamp {
                    is_candidate[li] = true;
                }
            }
            if let Some(l) = writes {
                let li = l as usize;
                if li < nl {
                    local_written[li] = stamp;
                }
            }
        }
        for l in crate::mir::terminator_reads(&blk.term) {
            let li = l as usize;
            if li < nl && !is_param[li] && local_written[li] != stamp {
                is_candidate[li] = true;
            }
        }
    }
    let mut compact_to_local: Vec<LocalId> = Vec::new();
    let mut local_to_compact = vec![u32::MAX; nl];
    for (li, &cand) in is_candidate.iter().enumerate() {
        if cand {
            local_to_compact[li] = compact_to_local.len() as u32;
            compact_to_local.push(li as LocalId);
        }
    }
    let active = compact_to_local.len();
    if active == 0 {
        return HashSet::default();
    }
    let words = active.div_ceil(64);
    const MAX_DENSE_WORDS: usize = 4 * 1024 * 1024; // 32 MiB
    if nb.saturating_mul(words) > MAX_DENSE_WORDS {
        // Sound conservative fallback: mark all cross-block candidate locals as
        // potentially uninitialised so fold/integer/scalar stay safe without
        // allocating gigabytes of dataflow bitsets.
        return compact_to_local.into_iter().collect();
    }
    let mut incoming = vec![0u64; nb * words];
    let entry_base = ENTRY as usize * words;
    for w in 0..words {
        incoming[entry_base + w] = u64::MAX;
    }
    let clear = |bits: &mut [u64], ci: u32| bits[ci as usize / 64] &= !(1u64 << (ci % 64));
    let mut reached = vec![false; nb];
    reached[ENTRY as usize] = true;
    // Visited in reverse postorder, each block once for every time what
    // reaches it grows. A stack visited a block once per path into it, and a
    // function printing a wide layout is a long run of diamonds.
    let order = body.rpo();
    let mut rank = vec![usize::MAX; nb];
    for (at, &b) in order.iter().enumerate() { rank[b as usize] = at; }
    let written: Vec<Vec<u32>> = body.blocks.iter().map(|block| block.stmts.iter()
        .filter_map(|stmt| match &stmt.kind {
            StmtKind::Assign(Place::Local(l), _) => {
                let ci = local_to_compact[*l as usize];
                (ci != u32::MAX).then_some(ci)
            }
            _ => None,
        })
        .collect()).collect();
    let mut work: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
    work.insert(rank[ENTRY as usize]);
    let mut out = vec![0u64; words];
    let mut edge = vec![0u64; words];
    while let Some(first) = work.pop_first() {
        let at = order[first];
        let block = &body.blocks[at as usize];
        let base = at as usize * words;
        out.copy_from_slice(&incoming[base..base + words]);
        for &ci in &written[at as usize] { clear(&mut out, ci); }
        for next in block.term.successors() {
            edge.copy_from_slice(&out);
            if let Term::Call { ret, .. } | Term::Await { ret, .. } = &block.term
                && *ret == next
                && let Some(l) = crate::mir::terminator_writes(&block.term)
            {
                let ci = local_to_compact[l as usize];
                if ci != u32::MAX { clear(&mut edge, ci); }
            }
            let nbase = next as usize * words;
            let mut changed = !reached[next as usize];
            for w in 0..words {
                let old = incoming[nbase + w];
                let new = old | edge[w];
                changed |= new != old;
                incoming[nbase + w] = new;
            }
            if changed {
                reached[next as usize] = true;
                work.insert(rank[next as usize]);
            }
        }
    }
    let mut result = HashSet::default();
    for (index, block) in body.blocks.iter().enumerate() {
        if !reached[index] { continue; }
        let base = index * words;
        out.copy_from_slice(&incoming[base..base + words]);
        let note = |bits: &[u64], reads: Vec<LocalId>, result: &mut HashSet<LocalId>| {
            for l in reads {
                let ci = local_to_compact[l as usize];
                if ci != u32::MAX && bits[ci as usize / 64] & (1u64 << (ci % 64)) != 0 {
                    result.insert(l);
                }
            }
        };
        for stmt in &block.stmts {
            let (reads, writes) = crate::mir::statement_effects(&stmt.kind);
            note(&out, reads, &mut result);
            if let Some(l) = writes {
                let ci = local_to_compact[l as usize];
                if ci != u32::MAX { clear(&mut out, ci); }
            }
        }
        note(&out, crate::mir::terminator_reads(&block.term), &mut result);
    }
    result
}

impl Body {
    pub fn new(name: String, ret: (Ty, Repr)) -> Body {
        Body {
            name,
            locals: Vec::new(),
            params: Vec::new(),
            blocks: Vec::new(),
            ret,
            returns_bits: false,
            is_async: false,
            is_generator: false,
            yields: None,
            self_class: None,
            env_shape: None,
            argc: None,
            coroutine: None,
            is_entry: false,
            is_worker: false,
            is_teardown: false,
            env_borrowed: false,
            cold: false,
            noinline: false,
            small: false,
            lazy_init: false,
            lazy_writes: Vec::new(),
            is_module_init: false,
            requires_class: None,
            fallback_pad: None,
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
            nonnull_elems: false,
            frozen_of: None,
            cached_view: false,
            cell: false,
            pinned: false,
            drop_flag: None,
            group: None,
            region: None,
            closed: false,
            trusted: false,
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
            nonnull_elems: false,
            frozen_of: None,
            cached_view: false,
            cell: false,
            pinned: false,
            drop_flag: None,
            group: None,
            region: None,
            closed: false,
            trusted: false,
        });
        id
    }

    pub fn new_block(&mut self) -> BlockId {
        let id = self.blocks.len() as BlockId;
        self.blocks.push(Block {
            stmts: Vec::new(),
            term: Term::Unreachable,
            span: Span::default(),
            catches: false,
            unlikely: false,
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
        let mut m: HashMap<BlockId, Vec<BlockId>> = HashMap::default();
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

/// The bodies an exception can leave, by name.
///
/// `nounwind` on a function an exception passes through is not a missed
/// optimisation but a miscompile: LLVM deletes the unwind edge of any
/// `invoke` whose callee cannot unwind, and deleting it takes the cleanup pad
/// and its releases with it. So the claim has to be accurate, and accuracy is
/// a fixpoint over the call graph: a body unwinds if it throws, if it calls a
/// runtime helper that throws, or if it calls anything that does.
///
/// A call through a closure is assumed to unwind. The callee is not known
/// here, and being wrong in that direction only costs optimisation. A call
/// through a vtable is not that case: `impls` answers every implementation it
/// could reach, so they join the fixpoint like any direct call and a hierarchy
/// whose methods do not throw keeps `nounwind`. That matters more than it
/// sounds: an `invoke` cannot be speculated into direct calls, so assuming the
/// worst here cost the whole of `emit.rs`'s devirtualisation.
/// `extra` names functions that are not bodies here and do unwind, which is
/// what a wasm export's wrapper is: a trap throws, and a caller that keeps
/// `nounwind` loses the landing pad the `try` around it needs. They are seeds
/// rather than an afterthought because the fixpoint has to carry them up the
/// call graph like any other.
pub fn unwinding_bodies(
    bodies: &[Body],
    extra: &HashSet<String>,
    impls: &dyn Fn(&str, u32) -> Vec<String>,
) -> HashSet<String> {
    let mut calls: HashMap<&str, Vec<String>> = HashMap::default();
    let mut unwinds: HashSet<String> = extra.clone();

    for body in bodies {
        let mut direct: Vec<String> = Vec::new();
        let mut seed = false;
        for blk in &body.blocks {
            // `Term::Resume` only rethrows an exception that arrived on an
            // unwind edge of this body, so it is never a root source of
            // unwinding: a body with no throwing statement/call/await can
            // never reach its cleanup pad.
            if matches!(blk.term, Term::Throw { .. }) {
                seed = true;
            }
            let callees = blk
                .stmts
                .iter()
                .filter_map(|s| match &s.kind {
                    StmtKind::Assign(_, RValue::Call { func, .. })
                    | StmtKind::Eval(RValue::Call { func, .. }) => Some(func),
                    _ => None,
                })
                .chain(match &blk.term {
                    Term::Call { func, .. } => Some(func),
                    _ => None,
                });
            for c in callees {
                match c {
                    Callee::Static(n) | Callee::Lambda { func: n, .. } => {
                        direct.push(n.trim_start_matches('@').to_string());
                    }
                    Callee::Runtime(n) => {
                        if crate::rt::find(n).is_none_or(|r| r.unwinds()) {
                            seed = true;
                        }
                    }
                    Callee::Native(sig) => {
                        if sig.unwinds() {
                            seed = true;
                        }
                    }
                    // A method reached through a witness is whatever the value
                    // that crossed into it declares, which is not known here.
                    Callee::Bound { .. } => seed = true,
                    // A C function, which does not unwind: it has no
                    // personality routine and nothing on the other side of it
                    // throws anything this program could catch.
                    Callee::Foreign { .. } => {}
                    Callee::Virtual { class, slot, .. } => {
                        let names = impls(class, *slot);
                        // An empty answer is a slot this cannot resolve, which
                        // is the old behaviour and the safe one.
                        if names.is_empty() {
                            seed = true;
                        }
                        for n in names {
                            direct.push(n.trim_start_matches('@').to_string());
                        }
                    }
                    Callee::Closure(_) => seed = true,
                    Callee::Intrinsic(..) => {}
                }
            }
            // Awaiting a rejected promise throws.
            if matches!(blk.term, Term::Await { .. }) {
                seed = true;
            }
        }
        let name = body.name.trim_start_matches('@');
        calls.insert(name, direct);
        if seed {
            unwinds.insert(name.to_string());
        }
    }

    let mut changed = true;
    while changed {
        changed = false;
        for (caller, callees) in &calls {
            if unwinds.contains(*caller) {
                continue;
            }
            if callees.iter().any(|c| unwinds.contains(c.as_str())) {
                unwinds.insert((*caller).to_string());
                changed = true;
            }
        }
    }
    unwinds
}

/// What each `ts.recast.<from>.<to>` chooses between, by the two views: each
/// of `from`'s tables over a layout beside that layout's table for `to`, and
/// the table for anything else.
pub type Recasts = std::collections::BTreeMap<(u32, u32), (Vec<(String, String)>, String)>;

/// The bodies the program can reach, from the symbols the module names outside
/// any body.
///
/// The builder emits every declaration every loaded file wrote, which for a
/// program importing `node:test` or `ferrits:tui` is the whole library whether
/// it calls one member of it or forty. Nothing downstream removes them: they
/// are external symbols, so `--gc-sections` keeps them and the backend has to
/// codegen each one first. What that costs is the assembly, which is where
/// almost all of a build's time is.
///
/// The walk is over operands rather than over syntax, because a reference can
/// be an argument as easily as a callee: a lifted lambda is a `Const::FnRef`
/// inside a `Closure`, a coroutine body is one inside the call its spawner
/// makes to `ts_spawn`, and a matcher is one handed to the runtime. The MIR
/// has every one of those as an operand and the syntax has some of them
/// nowhere.
///
/// Being wrong in the direction of keeping too much costs assembly time.
/// Being wrong the other way is a symbol the module names and does not define,
/// which is a link error rather than a wrong answer, and that asymmetry is
/// what makes the conservative choices below the right ones.
/// Inputs for whole-program MIR reachability (RTA + CFG guard + lazy init +
/// live builtins + live described ids).
pub struct ReachInput<'a> {
    pub roots: &'a std::collections::BTreeSet<String>,
    pub class_roots: &'a std::collections::BTreeSet<String>,
    pub shape_roots: &'a HashSet<u32>,
    pub extra: &'a HashMap<String, Vec<String>>,
    pub witnesses: &'a std::collections::BTreeMap<String, WitnessTable>,
    pub views: &'a std::collections::BTreeMap<u32, Vec<ViewArm>>,
    pub recasts: &'a Recasts,
    pub desc_ids: &'a HashMap<Ty, i64>,
    pub desc_classes: &'a HashMap<i64, String>,
    pub desc_roots: &'a HashSet<i64>,
    pub global_tys: &'a HashMap<String, Ty>,
    pub dispatch: &'a dyn Fn(&str, &str, u32) -> Option<String>,
    pub derives: &'a dyn Fn(&str, &str) -> bool,
    pub collect_builtins: &'a dyn Fn(&Ty, &mut HashSet<Ty>),
    pub field_ty: &'a dyn Fn(&FieldOwner, u32) -> Option<&'a Ty>,
    pub collect_rt_builtins: &'a dyn Fn(&str, &mut HashSet<Ty>),
}

type WaitingInits = HashMap<String, Vec<(String, Option<(usize, BlockId)>)>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DefLoc {
    Stmt(BlockId, usize),
    TermCall(BlockId),
}

/// Pure, non-throwing, non-mutating runtime helpers safe inside pure bodies
/// and pure top-level global initialisers.
fn is_pure_rt(name: &str) -> bool {
    matches!(
        name,
        "ts_alloc"
            | "ts_alloc_raw"
            | "ts_free"
            | "ts_obj_dup"
            | "ts_obj_drop"
            | "ts_obj_release"
            | "ts_box_drop"
            | "ts_str_dup"
            | "ts_str_drop"
            | "ts_str_concat"
            | "ts_str_concat_n"
            | "ts_str_eq"
            | "ts_str_loose_eq"
            | "ts_str_cmp"
            | "ts_str_new"
            | "ts_str_new_lit"
            | "ts_str_u16_len"
            | "ts_str_slice"
            | "ts_str_substring"
            | "ts_str_upper"
            | "ts_str_lower"
            | "ts_str_trim"
            | "ts_str_index_of"
            | "ts_str_starts_with"
            | "ts_str_ends_with"
            | "ts_str_includes"
            | "ts_str_char_code_at"
            | "ts_str_char_at"
            | "ts_str_to_num"
            | "ts_array_new"
            | "ts_array_dup"
            | "ts_array_drop"
            | "ts_array_slice"
            | "ts_array_concat"
            | "ts_map_new"
            | "ts_weakmap_new"
            | "ts_map_dup"
            | "ts_map_drop"
            | "ts_map_size"
            | "ts_map_is_empty"
            | "ts_map_has_str"
            | "ts_map_is_null_proto"
            | "ts_dict_from_map"
            | "ts_dict_has_sym"
            | "ts_symbol_new"
            | "ts_symbol_for"
            | "ts_symbol_well_known"
            | "ts_symbol_dup"
            | "ts_symbol_drop"
            | "ts_symbol_description"
            | "ts_symbol_has_description"
            | "ts_symbol_key_for"
            | "ts_symbol_to_string"
            | "ts_iface_new"
            | "ts_iface_dup"
            | "ts_iface_drop"
            | "ts_iface_identity"
            | "ts_unknown_identity"
            | "ts_closure_new"
            | "ts_closure_dup"
            | "ts_closure_drop"
            | "ts_closure_identity"
            | "ts_closure_member"
            | "ts_family_env_drop"
            | "ts_f64_wrap_i64"
            | "ts_unknown_dup"
            | "ts_unknown_drop"
            | "ts_sum_eq"
            | "ts_sum_eq_str"
            | "ts_sum_eq_num"
            | "ts_class_is"
            | "ts_object_prototype"
    )
}

/// Runtime helpers that allocate a fresh heap object (never aliasing caller
/// parameters or module globals).
fn is_fresh_alloc_rt(name: &str) -> bool {
    matches!(
        name,
        "ts_alloc"
            | "ts_alloc_raw"
            | "ts_map_new"
            | "ts_weakmap_new"
            | "ts_array_new"
            | "ts_array_slice"
            | "ts_array_concat"
            | "ts_closure_new"
            | "ts_symbol_new"
            | "ts_str_new"
            | "ts_str_new_lit"
            | "ts_str_concat"
            | "ts_str_concat_n"
            | "ts_dict_from_map"
    )
}

/// Runtime helpers that mutate ONLY `args[0]` without throwing when `args[0]`
/// is a freshly-allocated local owned by the current body.
fn is_pure_fresh_mutator_rt(name: &str) -> bool {
    matches!(
        name,
        "ts_function_property_set"
            | "ts_function_property_set_prototype"
            | "ts_map_set_str"
            | "ts_map_set_str_hint"
            | "ts_map_set_int"
            | "ts_map_set_f64"
            | "ts_map_set_null_proto"
            | "ts_map_extend"
            | "ts_dict_set_sym"
    )
}

fn collect_local_defs(body: &Body) -> (Vec<u32>, Vec<u32>, Vec<Option<DefLoc>>) {
    let n = body.locals.len();
    let mut use_count = vec![0u32; n];
    let mut def_count = vec![0u32; n];
    let mut def_loc: Vec<Option<DefLoc>> = vec![None; n];
    for (b, blk) in body.blocks.iter().enumerate() {
        let b = b as BlockId;
        for (i, st) in blk.stmts.iter().enumerate() {
            let (reads, write) = statement_effects(&st.kind);
            for l in reads {
                use_count[l as usize] += 1;
            }
            if let Some(w) = write {
                def_count[w as usize] += 1;
                def_loc[w as usize] = Some(DefLoc::Stmt(b, i));
            }
        }
        for l in terminator_reads(&blk.term) {
            use_count[l as usize] += 1;
        }
        match &blk.term {
            Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } => match p {
                Place::Field { base, .. } | Place::Cell(base) => {
                    use_count[*base as usize] += 1;
                }
                Place::Index { base, index } => {
                    use_count[*base as usize] += 1;
                    if let Some(l) = index.local() {
                        use_count[l as usize] += 1;
                    }
                }
                Place::Local(_) | Place::Global(_) => {}
            },
            _ => {}
        }
        if let Some(w) = terminator_writes(&blk.term) {
            def_count[w as usize] += 1;
            if matches!(&blk.term, Term::Call { dest: Some(Place::Local(_)), .. }) {
                def_loc[w as usize] = Some(DefLoc::TermCall(b));
            }
        }
    }
    (use_count, def_count, def_loc)
}

/// Cached whole-program purity summary for global initialisers.
///
/// Reused across `settle_live_witnesses` rounds whenever no init body,
/// transitively referenced callee, or static-fn global changed.
#[derive(Default)]
pub struct PureInitCache {
    valid: bool,
    scanned_bodies: usize,
    global_static_fn: HashMap<String, String>,
    tracked_globals: HashSet<String>,
    referenced_callees: HashSet<String>,
    watched_indices: HashSet<usize>,
    summary: PureSummary,
}

impl PureInitCache {
    pub fn invalidate(&mut self) {
        self.valid = false;
    }

    pub fn note_replaced(&mut self, idx: usize, body: &Body) {
        if !self.valid {
            return;
        }
        let bare = body.name.trim_start_matches('@');
        if self.watched_indices.contains(&idx)
            || (!body.is_teardown
                && (body.is_entry || body.is_worker || body.lazy_init || body.is_module_init))
            || self.referenced_callees.contains(bare)
            || (!body.is_teardown && body_writes_any_global(body, &self.tracked_globals))
        {
            self.valid = false;
        }
    }

    fn refresh(&mut self, bodies: &[Body], by_name: &HashMap<&str, usize>) {
        if self.valid {
            if bodies.len() < self.scanned_bodies {
                self.valid = false;
            } else {
                for b in &bodies[self.scanned_bodies..] {
                    let bare = b.name.trim_start_matches('@');
                    if (!b.is_teardown
                        && (b.is_entry || b.is_worker || b.lazy_init || b.is_module_init))
                        || self.referenced_callees.contains(bare)
                        || (!b.is_teardown && body_writes_any_global(b, &self.tracked_globals))
                    {
                        self.valid = false;
                        break;
                    }
                }
                if self.valid {
                    self.scanned_bodies = bodies.len();
                    return;
                }
            }
        }
        let (global_static_fn, tracked_globals) = build_global_static_fns_tracked(bodies);
        let (summary, referenced_callees, watched_indices) =
            compute_pure_bodies_scoped(bodies, by_name, &global_static_fn);
        self.global_static_fn = global_static_fn;
        self.tracked_globals = tracked_globals;
        self.summary = summary;
        self.referenced_callees = referenced_callees;
        self.watched_indices = watched_indices;
        self.scanned_bodies = bodies.len();
        self.valid = true;
    }
}

fn body_writes_any_global(body: &Body, tracked: &HashSet<String>) -> bool {
    if tracked.is_empty() {
        return false;
    }
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Global(g), _) = &st.kind
                && tracked.contains(g.as_str())
            {
                return true;
            }
        }
        if let Term::Call { dest: Some(Place::Global(g)), .. }
            | Term::Await { dest: Some(Place::Global(g)), .. } = &blk.term
            && tracked.contains(g.as_str())
        {
            return true;
        }
    }
    false
}

/// Maps every single-write module global initialised to an empty-env closure
/// (directly or through single-write global aliases) to that closure's bare
/// function symbol name, alongside the set of globals whose write count
/// increasing past 1 could invalidate the map.
fn build_global_static_fns_tracked(bodies: &[Body]) -> (HashMap<String, String>, HashSet<String>) {
    let mut write_count: HashMap<&str, u32> = HashMap::default();
    for body in bodies {
        if body.is_teardown {
            continue;
        }
        for blk in &body.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(Place::Global(g), _) = &st.kind {
                    *write_count.entry(g.as_str()).or_insert(0) += 1;
                }
            }
            if let Term::Call { dest: Some(Place::Global(g)), .. }
                | Term::Await { dest: Some(Place::Global(g)), .. } = &blk.term
            {
                *write_count.entry(g.as_str()).or_insert(0) += 1;
            }
        }
    }
    let mut direct: HashMap<&str, &str> = HashMap::default();
    let mut aliases: HashMap<&str, &str> = HashMap::default();
    for body in bodies {
        if body.is_teardown || !(body.is_entry || body.is_worker || body.lazy_init || body.is_module_init) {
            continue;
        }
        let (_, def_count, def_loc) = collect_local_defs(body);
        for blk in &body.blocks {
            for st in &blk.stmts {
                let StmtKind::Assign(Place::Global(g), rv) = &st.kind else { continue };
                if write_count.get(g.as_str()).copied().unwrap_or(0) != 1 {
                    continue;
                }
                let mut cur_rv = rv;
                let mut seen: HashSet<LocalId> = HashSet::default();
                loop {
                    match cur_rv {
                        RValue::Closure {
                            func,
                            env,
                            kind: ClosureKind::Static | ClosureKind::Fresh,
                            ..
                        } if env.is_empty() => {
                            direct.insert(g.as_str(), func.trim_start_matches('@'));
                            break;
                        }
                        RValue::Use(Operand::Copy(Place::Global(src)) | Operand::Move(Place::Global(src)))
                        | RValue::Load(Place::Global(src)) => {
                            aliases.insert(g.as_str(), src.as_str());
                            break;
                        }
                        RValue::Use(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)))
                        | RValue::Load(Place::Local(l)) => {
                            if !seen.insert(*l) || def_count[*l as usize] != 1 {
                                break;
                            }
                            let Some(DefLoc::Stmt(db, di)) = def_loc[*l as usize] else { break };
                            let StmtKind::Assign(Place::Local(_), next_rv) =
                                &body.blocks[db as usize].stmts[di].kind
                            else {
                                break;
                            };
                            cur_rv = next_rv;
                        }
                        _ => break,
                    }
                }
            }
        }
    }
    let alias_keys: Vec<&str> = aliases.keys().copied().collect();
    let mut tracked: HashSet<String> = HashSet::default();
    for &k in direct.keys().chain(aliases.keys()) {
        tracked.insert(k.to_string());
    }
    for start in alias_keys {
        let mut cur = start;
        let mut seen: HashSet<&str> = HashSet::default();
        while seen.insert(cur) {
            if let Some(&func) = direct.get(cur) {
                direct.insert(start, func);
                break;
            }
            let Some(&next) = aliases.get(cur) else { break };
            cur = next;
        }
    }
    let owned = direct
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    (owned, tracked)
}

fn resolve_callee<'a>(
    callee: &'a Callee,
    body: &'a Body,
    def_count: &[u32],
    def_loc: &[Option<DefLoc>],
    global_static_fn: &'a HashMap<String, String>,
) -> Option<&'a str> {
    match callee {
        Callee::Static(name) | Callee::Lambda { func: name, .. } => Some(name.trim_start_matches('@')),
        Callee::Closure(op) => {
            let mut cur_local = match op {
                Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g)) => {
                    return global_static_fn.get(g.as_str()).map(String::as_str);
                }
                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
                _ => return None,
            };
            let mut seen: HashSet<LocalId> = HashSet::default();
            loop {
                if !seen.insert(cur_local) || def_count[cur_local as usize] != 1 {
                    return None;
                }
                let Some(DefLoc::Stmt(db, di)) = def_loc[cur_local as usize] else { return None };
                let StmtKind::Assign(Place::Local(_), rv) = &body.blocks[db as usize].stmts[di].kind else {
                    return None;
                };
                match rv {
                    RValue::Closure {
                        func,
                        env,
                        kind: ClosureKind::Static | ClosureKind::Fresh,
                        ..
                    } if env.is_empty() => return Some(func.trim_start_matches('@')),
                    RValue::Load(Place::Global(g))
                    | RValue::Use(Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g))) => {
                        return global_static_fn.get(g.as_str()).map(String::as_str);
                    }
                    RValue::Load(Place::Local(src))
                    | RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))) => {
                        cur_local = *src;
                    }
                    _ => return None,
                }
            }
        }
        _ => None,
    }
}

fn const_as_exact_int(c: &Const) -> Option<i64> {
    match c {
        Const::Int(n) => Some(*n),
        Const::F64(bits) => {
            let v = f64::from_bits(*bits);
            if v.is_finite() && v.fract() == 0.0 && v >= (i64::MIN as f64) && v <= (i64::MAX as f64) {
                Some(v as i64)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn extract_const_int(
    op: &Operand,
    body: &Body,
    def_count: &[u32],
    def_loc: &[Option<DefLoc>],
) -> Option<i64> {
    let mut cur_local = match op {
        Operand::Const(c) => return const_as_exact_int(c),
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
        _ => return None,
    };
    let mut seen: HashSet<LocalId> = HashSet::default();
    loop {
        if !seen.insert(cur_local) || def_count[cur_local as usize] != 1 {
            return None;
        }
        let Some(DefLoc::Stmt(db, di)) = def_loc[cur_local as usize] else { return None };
        let StmtKind::Assign(Place::Local(_), rv) = &body.blocks[db as usize].stmts[di].kind else {
            return None;
        };
        let next_op = match rv {
            RValue::Use(inner)
            | RValue::SumNew { value: inner, .. }
            | RValue::SumRetag { value: inner, .. }
            | RValue::Cast { val: inner, .. }
            | RValue::Box(inner, _) => inner,
            RValue::Load(Place::Local(src)) => {
                cur_local = *src;
                continue;
            }
            _ => return None,
        };
        match next_op {
            Operand::Const(c) => return const_as_exact_int(c),
            Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)) => cur_local = *src,
            _ => return None,
        }
    }
}

fn is_arg0_alias(
    op: &Operand,
    arg0_param: LocalId,
    body: &Body,
    def_count: &[u32],
    def_loc: &[Option<DefLoc>],
) -> bool {
    let mut cur_local = match op {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
        _ => return false,
    };
    let mut seen: HashSet<LocalId> = HashSet::default();
    loop {
        if cur_local == arg0_param {
            return true;
        }
        if !seen.insert(cur_local) || def_count[cur_local as usize] != 1 {
            return false;
        }
        let Some(DefLoc::Stmt(db, di)) = def_loc[cur_local as usize] else { return false };
        let StmtKind::Assign(Place::Local(_), rv) = &body.blocks[db as usize].stmts[di].kind else {
            return false;
        };
        match rv {
            RValue::Load(Place::Local(src))
            | RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))) => {
                cur_local = *src;
            }
            _ => return false,
        }
    }
}

/// If `cond` is a direct `===` / `ts_sum_eq` test comparing `arg0_param`
/// against an exact integer constant `k`, return `Some(k)`.
fn extract_arg0_eq_const(
    cond: &Operand,
    arg0_param: LocalId,
    body: &Body,
    def_count: &[u32],
    def_loc: &[Option<DefLoc>],
) -> Option<i64> {
    let (Operand::Copy(Place::Local(cl)) | Operand::Move(Place::Local(cl))) = cond else {
        return None;
    };
    if def_count[*cl as usize] != 1 {
        return None;
    }
    let Some(DefLoc::Stmt(db, di)) = def_loc[*cl as usize] else { return None };
    let StmtKind::Assign(Place::Local(_), rv) = &body.blocks[db as usize].stmts[di].kind else {
        return None;
    };
    let check_pair = |a: &Operand, b: &Operand| -> Option<i64> {
        if is_arg0_alias(a, arg0_param, body, def_count, def_loc) {
            extract_const_int(b, body, def_count, def_loc)
        } else if is_arg0_alias(b, arg0_param, body, def_count, def_loc) {
            extract_const_int(a, body, def_count, def_loc)
        } else {
            None
        }
    };
    match rv {
        RValue::Binary(BinOp::Eq, a, b) => check_pair(a, b),
        RValue::Call { func: Callee::Runtime("ts_sum_eq" | "ts_sum_eq_num"), args } if args.len() >= 2 => {
            check_pair(&args[0], &args[1])
        }
        _ => None,
    }
}

/// Whether `arg0` at a call site is provably NOT equal to any integer in
/// `forbidden` (a closure/function value, or a finite numeric constant outside
/// `forbidden`).
fn arg0_avoids_forbidden(
    arg0: Option<&Operand>,
    forbidden: &[i64],
    body: &Body,
    def_count: &[u32],
    def_loc: &[Option<DefLoc>],
    global_static_fn: &HashMap<String, String>,
) -> bool {
    let Some(start) = arg0 else { return false };
    let mut cur_local = match start {
        Operand::Const(Const::Int(n)) => return !forbidden.contains(n),
        Operand::Const(Const::F64(bits)) => {
            let v = f64::from_bits(*bits);
            return v.is_finite() && !forbidden.iter().any(|&k| v == (k as f64));
        }
        Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g)) => {
            return global_static_fn.contains_key(g.as_str());
        }
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
        _ => return false,
    };
    let mut seen: HashSet<LocalId> = HashSet::default();
    loop {
        if !seen.insert(cur_local) || def_count[cur_local as usize] != 1 {
            return false;
        }
        let Some(DefLoc::Stmt(db, di)) = def_loc[cur_local as usize] else { return false };
        let StmtKind::Assign(Place::Local(_), rv) = &body.blocks[db as usize].stmts[di].kind else {
            return false;
        };
        let next_op = match rv {
            RValue::Closure { .. } | RValue::Member { .. } => return true,
            RValue::Load(Place::Global(g)) => return global_static_fn.contains_key(g.as_str()),
            RValue::Use(inner)
            | RValue::SumNew { value: inner, .. }
            | RValue::SumRetag { value: inner, .. }
            | RValue::Cast { val: inner, .. }
            | RValue::Box(inner, _) => inner,
            RValue::Load(Place::Local(src)) => {
                cur_local = *src;
                continue;
            }
            _ => return false,
        };
        match next_op {
            Operand::Const(Const::Int(n)) => return !forbidden.contains(n),
            Operand::Const(Const::F64(bits)) => {
                let v = f64::from_bits(*bits);
                return v.is_finite() && !forbidden.iter().any(|&k| v == (k as f64));
            }
            Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g)) => {
                return global_static_fn.contains_key(g.as_str());
            }
            Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)) => cur_local = *src,
            _ => return false,
        }
    }
}

fn binop_is_pure(op: BinOp, rhs: &Operand, body: &Body) -> bool {
    if !matches!(op, BinOp::Div | BinOp::Rem) {
        return true;
    }
    match rhs {
        Operand::Const(Const::F64(_)) => true,
        Operand::Const(Const::Int(n)) => *n != 0,
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            body.locals.get(*l as usize).is_some_and(|d| d.repr == Repr::F64)
        }
        _ => false,
    }
}

#[derive(Default)]
struct PureSummary {
    /// Unconditionally pure, non-throwing, terminating bodies.
    pure_bodies: HashSet<String>,
    /// Pure, non-throwing, terminating class constructors whose only non-fresh
    /// mutations are writes to `this` (`params[0]`). Only pure when called on a
    /// freshly-allocated instance.
    pure_ctors: HashSet<String>,
    /// Bodies (e.g. `Function.dual`) that are pure, non-throwing, and
    /// terminating whenever JS arg 0 avoids all listed exact integer values.
    const_arg0_pure: HashMap<String, Vec<i64>>,
}

struct BodyPurityMeta<'a> {
    bi: usize,
    name: &'a str,
    def_count: Vec<u32>,
    def_loc: Vec<Option<DefLoc>>,
    is_param: Vec<bool>,
    arg0_param: Option<LocalId>,
    is_ctor: bool,
}

type Arg0Guard<'a> = (LocalId, &'a [bool], &'a [u32], &'a [Option<DefLoc>]);

fn check_acyclic_pure(
    body: &Body,
    block_pure: &[bool],
    normal_succs: &[Vec<BlockId>],
    arg0_guard: Option<Arg0Guard<'_>>,
) -> Option<Vec<i64>> {
    let nb = body.blocks.len();
    let mut state = vec![0u8; nb];
    let mut stack: Vec<(BlockId, Vec<BlockId>, usize)> = Vec::new();
    let mut forbidden: Vec<i64> = Vec::new();

    let edges_for = |u: BlockId, forbidden: &mut Vec<i64>| -> Vec<BlockId> {
        if let Some((arg0_param, can_reach_impure, def_count, def_loc)) = arg0_guard {
            let blk = &body.blocks[u as usize];
            match &blk.term {
                Term::If { cond, then, else_ } if can_reach_impure[*then as usize] => {
                    if let Some(k) = extract_arg0_eq_const(cond, arg0_param, body, def_count, def_loc) {
                        forbidden.push(k);
                        return vec![*else_];
                    }
                }
                Term::Switch { scrutinee, arms, default }
                    if is_arg0_alias(scrutinee, arg0_param, body, def_count, def_loc) =>
                {
                    let mut out = Vec::with_capacity(arms.len() + 1);
                    for (c, target) in arms {
                        if can_reach_impure[*target as usize]
                            && let Some(k) = const_as_exact_int(c)
                        {
                            forbidden.push(k);
                        } else {
                            out.push(*target);
                        }
                    }
                    out.push(*default);
                    return out;
                }
                _ => {}
            }
        }
        normal_succs[u as usize].clone()
    };

    if !block_pure[ENTRY as usize] {
        return None;
    }
    state[ENTRY as usize] = 1;
    let init_edges = edges_for(ENTRY, &mut forbidden);
    stack.push((ENTRY, init_edges, 0));

    while let Some((u, succs, idx)) = stack.last_mut() {
        if *idx < succs.len() {
            let v = succs[*idx];
            *idx += 1;
            match state[v as usize] {
                1 => return None,
                2 => {}
                _ => {
                    if !block_pure[v as usize] {
                        return None;
                    }
                    state[v as usize] = 1;
                    let next_edges = edges_for(v, &mut forbidden);
                    stack.push((v, next_edges, 0));
                }
            }
        } else {
            let done_u = *u;
            state[done_u as usize] = 2;
            stack.pop();
        }
    }
    Some(forbidden)
}

/// Bottom-up purity fixpoint scoped strictly to non-entry, non-async bodies
/// transitively reachable via direct calls / constructors / empty-env closures
/// from `is_entry | is_worker | lazy_init | is_module_init` bodies.
/// Every body in the returned sets is proven non-throwing, terminating (acyclic
/// CFG and non-recursive), free of global writes, and free of mutations to
/// caller-owned heap state.
fn compute_pure_bodies_scoped(
    bodies: &[Body],
    by_name: &HashMap<&str, usize>,
    global_static_fn: &HashMap<String, String>,
) -> (PureSummary, HashSet<String>, HashSet<usize>) {
    let mut watched_indices: HashSet<usize> = HashSet::default();
    let mut referenced_callees: HashSet<String> = HashSet::default();
    let mut visited_candidates: HashSet<usize> = HashSet::default();
    let mut candidate_indices: Vec<usize> = Vec::new();
    let mut worklist: Vec<usize> = Vec::new();

    for (bi, b) in bodies.iter().enumerate() {
        if !b.is_teardown && (b.is_entry || b.is_worker || b.lazy_init || b.is_module_init) {
            watched_indices.insert(bi);
            worklist.push(bi);
        }
    }

    let note_callee = |cname: &str,
                           referenced_callees: &mut HashSet<String>,
                           visited_candidates: &mut HashSet<usize>,
                           watched_indices: &mut HashSet<usize>,
                           candidate_indices: &mut Vec<usize>,
                           worklist: &mut Vec<usize>| {
        if !referenced_callees.contains(cname) {
            referenced_callees.insert(cname.to_string());
        }
        if let Some(&target_bi) = by_name.get(cname) {
            let tb = &bodies[target_bi];
            if !(tb.is_entry
                || tb.is_worker
                || tb.is_teardown
                || tb.is_async
                || tb.is_generator
                || tb.is_module_init
                || tb.lazy_init
                || tb.blocks.is_empty())
                && visited_candidates.insert(target_bi)
            {
                watched_indices.insert(target_bi);
                candidate_indices.push(target_bi);
                worklist.push(target_bi);
            }
        }
    };

    while let Some(bi) = worklist.pop() {
        let body = &bodies[bi];
        for blk in &body.blocks {
            for st in &blk.stmts {
                let rv = match &st.kind {
                    StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
                    _ => continue,
                };
                match rv {
                    RValue::Call { func, .. } => match func {
                        Callee::Static(s) | Callee::Lambda { func: s, .. } => {
                            note_callee(
                                s.trim_start_matches('@'),
                                &mut referenced_callees,
                                &mut visited_candidates,
                                &mut watched_indices,
                                &mut candidate_indices,
                                &mut worklist,
                            );
                        }
                        Callee::Closure(
                            Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g)),
                        ) => {
                            if let Some(t) = global_static_fn.get(g.as_str()) {
                                note_callee(
                                    t.as_str(),
                                    &mut referenced_callees,
                                    &mut visited_candidates,
                                    &mut watched_indices,
                                    &mut candidate_indices,
                                    &mut worklist,
                                );
                            }
                        }
                        _ => {}
                    },
                    RValue::New { class, ctor: true, .. } => {
                        let cname = format!("ts.{class}.ctor");
                        note_callee(
                            cname.as_str(),
                            &mut referenced_callees,
                            &mut visited_candidates,
                            &mut watched_indices,
                            &mut candidate_indices,
                            &mut worklist,
                        );
                    }
                    RValue::Closure {
                        func,
                        env,
                        kind: ClosureKind::Static | ClosureKind::Fresh,
                        ..
                    } if env.is_empty() => {
                        note_callee(
                            func.trim_start_matches('@'),
                            &mut referenced_callees,
                            &mut visited_candidates,
                            &mut watched_indices,
                            &mut candidate_indices,
                            &mut worklist,
                        );
                    }
                    RValue::Load(Place::Global(g))
                    | RValue::Use(
                        Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g)),
                    ) => {
                        if let Some(t) = global_static_fn.get(g.as_str()) {
                            note_callee(
                                t.as_str(),
                                &mut referenced_callees,
                                &mut visited_candidates,
                                &mut watched_indices,
                                &mut candidate_indices,
                                &mut worklist,
                            );
                        }
                    }
                    _ => {}
                }
            }
            if let Term::Call { func, .. } = &blk.term {
                match func {
                    Callee::Static(s) | Callee::Lambda { func: s, .. } => {
                        note_callee(
                            s.trim_start_matches('@'),
                            &mut referenced_callees,
                            &mut visited_candidates,
                            &mut watched_indices,
                            &mut candidate_indices,
                            &mut worklist,
                        );
                    }
                    Callee::Closure(
                        Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g)),
                    ) => {
                        if let Some(t) = global_static_fn.get(g.as_str()) {
                            note_callee(
                                t.as_str(),
                                &mut referenced_callees,
                                &mut visited_candidates,
                                &mut watched_indices,
                                &mut candidate_indices,
                                &mut worklist,
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    let mut metas: Vec<BodyPurityMeta<'_>> = Vec::with_capacity(candidate_indices.len());
    for bi in candidate_indices {
        let b = &bodies[bi];
        let (_, def_count, def_loc) = collect_local_defs(b);
        let mut is_param = vec![false; b.locals.len()];
        for &p in &b.params {
            if (p as usize) < is_param.len() {
                is_param[p as usize] = true;
            }
        }
        let name = b.name.trim_start_matches('@');
        let is_ctor = b.self_class.is_some() && name.ends_with(".ctor") && !b.params.is_empty();
        let arg0_param = if b.self_class.is_some() {
            None
        } else {
            let candidate = if b.env_shape.is_some() {
                b.params.get(1).copied()
            } else {
                b.params.first().copied()
            };
            candidate.filter(|&p| {
                Some(p) != b.argc
                    && def_count[p as usize] == 0
                    && !b.locals[p as usize].boxed
            })
        };
        metas.push(BodyPurityMeta { bi, name, def_count, def_loc, is_param, arg0_param, is_ctor });
    }

    let candidate_names: HashSet<&str> = metas.iter().map(|m| m.name).collect();
    let mut pure_bodies: HashSet<&str> = HashSet::default();
    let mut pure_ctors: HashSet<&str> = HashSet::default();
    let mut const_arg0_pure: HashMap<&str, Vec<i64>> = HashMap::default();
    let mut permanently_impure: Vec<bool> = vec![false; metas.len()];

    const MAX_ITERS: usize = 16;
    for iter in 0..MAX_ITERS {
        let mut changed = false;
        for (mi, meta) in metas.iter().enumerate() {
            if permanently_impure[mi]
                || pure_bodies.contains(meta.name)
                || (meta.is_ctor && pure_ctors.contains(meta.name))
            {
                continue;
            }
            let body = &bodies[meta.bi];
            let nl = body.locals.len();
            let this_param = meta.is_ctor.then(|| body.params[0]);
            let depends_on_pending = std::cell::Cell::new(false);

            // Compute locals proven freshly allocated inside `body`.
            let mut fresh = vec![false; nl];
            for (l, slot) in fresh.iter_mut().enumerate() {
                if meta.is_param[l] || meta.def_count[l] != 1 {
                    continue;
                }
                match meta.def_loc[l] {
                    Some(DefLoc::Stmt(db, di)) => {
                        if let StmtKind::Assign(Place::Local(_), rv) = &body.blocks[db as usize].stmts[di].kind {
                            let is_fresh = match rv {
                                RValue::Object { .. }
                                | RValue::Array { .. }
                                | RValue::Tuple { .. }
                                | RValue::Closure { .. }
                                | RValue::NewCell(_)
                                | RValue::Box(..)
                                | RValue::IfaceNew { .. }
                                | RValue::ConcatN(_)
                                | RValue::New { ctor: false, .. } => true,
                                RValue::New { class, ctor: true, .. } => {
                                    let ctor = format!("ts.{class}.ctor");
                                    if pure_ctors.contains(ctor.as_str()) || pure_bodies.contains(ctor.as_str()) {
                                        true
                                    } else {
                                        if candidate_names.contains(ctor.as_str()) {
                                            depends_on_pending.set(true);
                                        }
                                        false
                                    }
                                }
                                RValue::Call { func: Callee::Runtime(rt), .. } => is_fresh_alloc_rt(rt),
                                _ => false,
                            };
                            if is_fresh {
                                *slot = true;
                            }
                        }
                    }
                    Some(DefLoc::TermCall(db)) => {
                        if let Term::Call { func: Callee::Runtime(rt), .. } = &body.blocks[db as usize].term
                            && is_fresh_alloc_rt(rt)
                        {
                            *slot = true;
                        }
                    }
                    None => {}
                }
            }
            loop {
                let mut fchanged = false;
                for l in 0..nl {
                    if fresh[l] || meta.is_param[l] || meta.def_count[l] != 1 {
                        continue;
                    }
                    let Some(DefLoc::Stmt(db, di)) = meta.def_loc[l] else { continue };
                    let StmtKind::Assign(Place::Local(_), rv) = &body.blocks[db as usize].stmts[di].kind else {
                        continue;
                    };
                    let src = match rv {
                        RValue::Use(Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)))
                        | RValue::Load(Place::Local(s))
                        | RValue::SumNew { value: Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)), .. }
                        | RValue::SumRetag { value: Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)), .. }
                        | RValue::Recast { value: Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)), .. } => {
                            Some(*s)
                        }
                        _ => None,
                    };
                    if let Some(s) = src
                        && fresh[s as usize]
                    {
                        fresh[l] = true;
                        fchanged = true;
                    }
                }
                if !fchanged {
                    break;
                }
            }

            let is_fresh_or_ctor_this = |l: LocalId| -> bool {
                fresh[l as usize] || this_param == Some(l)
            };
            let place_write_pure = |p: &Place| -> bool {
                match p {
                    Place::Local(_) => true,
                    Place::Field { base, .. } => is_fresh_or_ctor_this(*base),
                    Place::Index { base, .. } | Place::Cell(base) => fresh[*base as usize],
                    Place::Global(_) => false,
                }
            };
            let call_pure = |func: &Callee, args: &[Operand]| -> bool {
                match func {
                    Callee::Runtime(rt) => {
                        is_pure_rt(rt)
                            || (is_pure_fresh_mutator_rt(rt)
                                && args.first().is_some_and(|a| {
                                    matches!(
                                        a,
                                        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))
                                            if fresh[*l as usize]
                                    )
                                }))
                    }
                    Callee::Intrinsic(..) => true,
                    _ => {
                        let Some(target) =
                            resolve_callee(func, body, &meta.def_count, &meta.def_loc, global_static_fn)
                        else {
                            return false;
                        };
                        if pure_bodies.contains(target) {
                            return true;
                        }
                        if pure_ctors.contains(target)
                            && args.first().is_some_and(|a| {
                                matches!(
                                    a,
                                    Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))
                                        if is_fresh_or_ctor_this(*l)
                                )
                            })
                        {
                            return true;
                        }
                        if const_arg0_pure.get(target).is_some_and(|forb| {
                            arg0_avoids_forbidden(
                                args.first(),
                                forb,
                                body,
                                &meta.def_count,
                                &meta.def_loc,
                                global_static_fn,
                            )
                        }) {
                            return true;
                        }
                        if candidate_names.contains(target) {
                            depends_on_pending.set(true);
                        }
                        false
                    }
                }
            };
            let rv_pure = |rv: &RValue| -> bool {
                match rv {
                    RValue::Use(_)
                    | RValue::Unary(..)
                    | RValue::Cast { .. }
                    | RValue::Array { .. }
                    | RValue::Object { .. }
                    | RValue::Tuple { .. }
                    | RValue::Load(_)
                    | RValue::Len(_)
                    | RValue::Closure { .. }
                    | RValue::Member { .. }
                    | RValue::NewCell(_)
                    | RValue::Box(..)
                    | RValue::Unbox(..)
                    | RValue::ToBits(_)
                    | RValue::FromBits(..)
                    | RValue::IsInstance { .. }
                    | RValue::IsExactClass { .. }
                    | RValue::UnionTag { .. }
                    | RValue::UnionIndex(_)
                    | RValue::SumNew { .. }
                    | RValue::SumTag(_)
                    | RValue::DescIs { .. }
                    | RValue::DescWord(_)
                    | RValue::DescId(_)
                    | RValue::SumGet { .. }
                    | RValue::SumRetag { .. }
                    | RValue::IfaceNew { .. }
                    | RValue::Recast { .. }
                    | RValue::IfaceIdentity(_)
                    | RValue::ConcatN(_) => true,
                    RValue::Binary(op, _, rhs) => binop_is_pure(*op, rhs, body),
                    RValue::New { class, ctor, .. } => {
                        if !*ctor {
                            true
                        } else {
                            let cname = format!("ts.{class}.ctor");
                            if pure_ctors.contains(cname.as_str()) || pure_bodies.contains(cname.as_str()) {
                                true
                            } else {
                                if candidate_names.contains(cname.as_str()) {
                                    depends_on_pending.set(true);
                                }
                                false
                            }
                        }
                    }
                    RValue::Call { func, args } => call_pure(func, args),
                    _ => false,
                }
            };

            let nb = body.blocks.len();
            let mut block_pure = vec![false; nb];
            let mut normal_succs: Vec<Vec<BlockId>> = Vec::with_capacity(nb);
            for (bi_blk, blk) in body.blocks.iter().enumerate() {
                let stmts_ok = blk.stmts.iter().all(|st| match &st.kind {
                    StmtKind::Assign(p, rv) => place_write_pure(p) && rv_pure(rv),
                    StmtKind::Eval(rv) => rv_pure(rv),
                    StmtKind::Dup(_) | StmtKind::Drop(_) | StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => true,
                });
                let term_ok = match &blk.term {
                    Term::Goto(_) | Term::If { .. } | Term::Switch { .. } | Term::Return(_) | Term::Unreachable => {
                        true
                    }
                    Term::Call { func, args, dest, .. } => {
                        dest.as_ref().is_none_or(&place_write_pure) && call_pure(func, args)
                    }
                    Term::Await { .. } | Term::Yield { .. } | Term::Park | Term::Throw { .. } | Term::Resume => false,
                };
                let ok = stmts_ok && term_ok;
                block_pure[bi_blk] = ok;
                let succs = match &blk.term {
                    Term::Call { ret, .. } if ok => vec![*ret],
                    other => other.successors(),
                };
                normal_succs.push(succs);
            }

            if check_acyclic_pure(body, &block_pure, &normal_succs, None).is_some() {
                if meta.is_ctor {
                    pure_ctors.insert(meta.name);
                } else {
                    pure_bodies.insert(meta.name);
                    const_arg0_pure.remove(meta.name);
                }
                changed = true;
                continue;
            }

            if !meta.is_ctor
                && let Some(arg0_param) = meta.arg0_param
            {
                let mut rev: Vec<Vec<BlockId>> = vec![Vec::new(); nb];
                for (u, succs) in normal_succs.iter().enumerate() {
                    for &v in succs {
                        rev[v as usize].push(u as BlockId);
                    }
                }
                let mut can_reach_impure = vec![false; nb];
                let mut bfs: Vec<BlockId> = Vec::new();
                for (u, &ok) in block_pure.iter().enumerate() {
                    if !ok {
                        can_reach_impure[u] = true;
                        bfs.push(u as BlockId);
                    }
                }
                while let Some(v) = bfs.pop() {
                    for &p in &rev[v as usize] {
                        if !can_reach_impure[p as usize] {
                            can_reach_impure[p as usize] = true;
                            bfs.push(p);
                        }
                    }
                }
                if let Some(mut forbidden) = check_acyclic_pure(
                    body,
                    &block_pure,
                    &normal_succs,
                    Some((arg0_param, &can_reach_impure, &meta.def_count, &meta.def_loc)),
                ) && !forbidden.is_empty()
                    && forbidden.len() <= 8
                {
                    forbidden.sort_unstable();
                    forbidden.dedup();
                    if const_arg0_pure.get(meta.name) != Some(&forbidden) {
                        const_arg0_pure.insert(meta.name, forbidden);
                        changed = true;
                    }
                }
            }

            if !depends_on_pending.get() {
                // No pending candidate callee/ctor could change this body's
                // `fresh`, `block_pure`, or `normal_succs` on later iterations.
                permanently_impure[mi] = true;
            } else if iter == 0 {
                // Optimistic upper bound assuming every candidate callee/ctor is
                // pure: if the body STILL fails unconditionally (or its entry
                // block is impure even optimistically), it can never become pure.
                let mut opt_fresh = fresh;
                for (l, slot) in opt_fresh.iter_mut().enumerate() {
                    if *slot || meta.is_param[l] || meta.def_count[l] != 1 {
                        continue;
                    }
                    if let Some(DefLoc::Stmt(db, di)) = meta.def_loc[l]
                        && let StmtKind::Assign(Place::Local(_), RValue::New { class, ctor: true, .. }) =
                            &body.blocks[db as usize].stmts[di].kind
                    {
                        let ctor = format!("ts.{class}.ctor");
                        if candidate_names.contains(ctor.as_str()) {
                            *slot = true;
                        }
                    }
                }
                loop {
                    let mut fchanged = false;
                    for l in 0..nl {
                        if opt_fresh[l] || meta.is_param[l] || meta.def_count[l] != 1 {
                            continue;
                        }
                        let Some(DefLoc::Stmt(db, di)) = meta.def_loc[l] else { continue };
                        let StmtKind::Assign(Place::Local(_), rv) = &body.blocks[db as usize].stmts[di].kind else {
                            continue;
                        };
                        let src = match rv {
                            RValue::Use(Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)))
                            | RValue::Load(Place::Local(s))
                            | RValue::SumNew { value: Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)), .. }
                            | RValue::SumRetag { value: Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)), .. }
                            | RValue::Recast { value: Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)), .. } => {
                                Some(*s)
                            }
                            _ => None,
                        };
                        if let Some(s) = src
                            && opt_fresh[s as usize]
                        {
                            opt_fresh[l] = true;
                            fchanged = true;
                        }
                    }
                    if !fchanged {
                        break;
                    }
                }
                let opt_place_write_pure = |p: &Place| -> bool {
                    match p {
                        Place::Local(_) => true,
                        Place::Field { base, .. } => opt_fresh[*base as usize] || this_param == Some(*base),
                        Place::Index { base, .. } | Place::Cell(base) => opt_fresh[*base as usize],
                        Place::Global(_) => false,
                    }
                };
                let opt_call_pure = |func: &Callee, args: &[Operand]| -> bool {
                    match func {
                        Callee::Runtime(rt) => {
                            is_pure_rt(rt)
                                || (is_pure_fresh_mutator_rt(rt)
                                    && args.first().is_some_and(|a| {
                                        matches!(
                                            a,
                                            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))
                                                if opt_fresh[*l as usize]
                                        )
                                    }))
                        }
                        Callee::Intrinsic(..) => true,
                        _ => resolve_callee(func, body, &meta.def_count, &meta.def_loc, global_static_fn)
                            .is_some_and(|t| candidate_names.contains(t)),
                    }
                };
                let opt_rv_pure = |rv: &RValue| -> bool {
                    match rv {
                        RValue::Use(_)
                        | RValue::Unary(..)
                        | RValue::Cast { .. }
                        | RValue::Array { .. }
                        | RValue::Object { .. }
                        | RValue::Tuple { .. }
                        | RValue::Load(_)
                        | RValue::Len(_)
                        | RValue::Closure { .. }
                        | RValue::Member { .. }
                        | RValue::NewCell(_)
                        | RValue::Box(..)
                        | RValue::Unbox(..)
                        | RValue::ToBits(_)
                        | RValue::FromBits(..)
                        | RValue::IsInstance { .. }
                        | RValue::IsExactClass { .. }
                        | RValue::UnionTag { .. }
                        | RValue::UnionIndex(_)
                        | RValue::SumNew { .. }
                        | RValue::SumTag(_)
                        | RValue::DescIs { .. }
                        | RValue::DescWord(_)
                        | RValue::DescId(_)
                        | RValue::SumGet { .. }
                        | RValue::SumRetag { .. }
                        | RValue::IfaceNew { .. }
                        | RValue::Recast { .. }
                        | RValue::IfaceIdentity(_)
                        | RValue::ConcatN(_) => true,
                        RValue::Binary(op, _, rhs) => binop_is_pure(*op, rhs, body),
                        RValue::New { class, ctor, .. } => {
                            !*ctor || candidate_names.contains(format!("ts.{class}.ctor").as_str())
                        }
                        RValue::Call { func, args } => opt_call_pure(func, args),
                        _ => false,
                    }
                };
                let mut opt_block_pure = vec![false; nb];
                let mut opt_succs: Vec<Vec<BlockId>> = Vec::with_capacity(nb);
                for (bi_blk, blk) in body.blocks.iter().enumerate() {
                    let stmts_ok = blk.stmts.iter().all(|st| match &st.kind {
                        StmtKind::Assign(p, rv) => opt_place_write_pure(p) && opt_rv_pure(rv),
                        StmtKind::Eval(rv) => opt_rv_pure(rv),
                        StmtKind::Dup(_)
                        | StmtKind::Drop(_)
                        | StmtKind::StorageLive(_)
                        | StmtKind::StorageDead(_) => true,
                    });
                    let term_ok = match &blk.term {
                        Term::Goto(_)
                        | Term::If { .. }
                        | Term::Switch { .. }
                        | Term::Return(_)
                        | Term::Unreachable => true,
                        Term::Call { func, args, dest, .. } => {
                            dest.as_ref().is_none_or(&opt_place_write_pure) && opt_call_pure(func, args)
                        }
                        Term::Await { .. }
                        | Term::Yield { .. }
                        | Term::Park
                        | Term::Throw { .. }
                        | Term::Resume => false,
                    };
                    let ok = stmts_ok && term_ok;
                    opt_block_pure[bi_blk] = ok;
                    let succs = match &blk.term {
                        Term::Call { ret, .. } if ok => vec![*ret],
                        other => other.successors(),
                    };
                    opt_succs.push(succs);
                }
                if !opt_block_pure[ENTRY as usize]
                    || ((meta.is_ctor || meta.arg0_param.is_none())
                        && check_acyclic_pure(body, &opt_block_pure, &opt_succs, None).is_none())
                {
                    permanently_impure[mi] = true;
                }
            }
        }
        if !changed {
            break;
        }
    }

    let summary = PureSummary {
        pure_bodies: pure_bodies.into_iter().map(str::to_string).collect(),
        pure_ctors: pure_ctors.into_iter().map(str::to_string).collect(),
        const_arg0_pure: const_arg0_pure
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    };
    (summary, referenced_callees, watched_indices)
}

fn operand_ty_of<'a, 'b: 'a>(
    body: &'a Body,
    op: &Operand,
    global_tys: &'b HashMap<String, Ty>,
    field_ty: &dyn Fn(&FieldOwner, u32) -> Option<&'b Ty>,
) -> Option<&'a Ty> {
    operand_ty_in_locals(&body.locals, op, global_tys, field_ty)
}

fn operand_ty_in_locals<'a, 'b: 'a>(
    locals: &'a [LocalDecl],
    op: &Operand,
    global_tys: &'b HashMap<String, Ty>,
    field_ty: &dyn Fn(&FieldOwner, u32) -> Option<&'b Ty>,
) -> Option<&'a Ty> {
    match op {
        Operand::Copy(p) | Operand::Move(p) => place_ty_in_locals(locals, p, global_tys, field_ty),
        Operand::Const(Const::Str(_)) => None,
        _ => None,
    }
}

fn place_ty_of<'a, 'b: 'a>(
    body: &'a Body,
    place: &Place,
    global_tys: &'b HashMap<String, Ty>,
    field_ty: &dyn Fn(&FieldOwner, u32) -> Option<&'b Ty>,
) -> Option<&'a Ty> {
    place_ty_in_locals(&body.locals, place, global_tys, field_ty)
}

fn place_ty_in_locals<'a, 'b: 'a>(
    locals: &'a [LocalDecl],
    place: &Place,
    global_tys: &'b HashMap<String, Ty>,
    field_ty: &dyn Fn(&FieldOwner, u32) -> Option<&'b Ty>,
) -> Option<&'a Ty> {
    match place {
        Place::Local(l) | Place::Cell(l) => locals.get(*l as usize).map(|d| &d.ty),
        Place::Global(g) => global_tys.get(g),
        Place::Field { owner, index, .. } => field_ty(owner, *index),
        Place::Index { base, .. } => match locals.get(*base as usize).map(|d| d.ty.inner()) {
            Some(Ty::Array(e) | Ty::Dict(e)) => Some(e.as_ref()),
            _ => None,
        },
    }
}

fn ty_may_hide_builtin(ty: &Ty) -> bool {
    match ty.inner() {
        Ty::Unknown | Ty::Any => true,
        Ty::Array(e) | Ty::Dict(e) | Ty::Set(e) | Ty::Promise(e) | Ty::Iter(e) | Ty::AsyncGen(e) => {
            ty_may_hide_builtin(e)
        }
        _ => false,
    }
}

#[derive(Default)]
struct FnPropDescs {
    /// Function/sum types whose closure may reach `ts_function_property_get`
    /// (and thus lazily box itself via `closure->prototype_desc`).
    receivers: HashSet<Ty>,
    /// Wrapper edges `wrapper_ty -> inner_ty` (from `ClosureKind::Adapter`,
    /// `SumNew`, `SumGet`, `SumRetag`) so marking a wrapper propagates to the
    /// underlying `Ty::Fn` whose `prototype_desc` is read via `ts_closure_identity`.
    edges: HashMap<Ty, Vec<Ty>>,
}

pub fn reachable_bodies(bodies: &[Body], input: &ReachInput<'_>) -> Reached {
    reachable_bodies_cached(bodies, input, None)
}

pub fn reachable_bodies_cached(
    bodies: &[Body],
    input: &ReachInput<'_>,
    pure_cache: Option<&mut PureInitCache>,
) -> Reached {
    let by_name: HashMap<&str, usize> = bodies
        .iter()
        .enumerate()
        .map(|(i, b)| (b.name.trim_start_matches('@'), i))
        .collect();

    // Map each `lazy_init` body to the module globals it writes, including any
    // module/prototype globals written transitively by direct static/lambda
    // callees (such as IIFE class/prototype initialisers).
    let mut lazy_inits: HashMap<&str, Vec<String>> = HashMap::default();
    for (root_idx, body) in bodies.iter().enumerate() {
        if !body.lazy_init {
            continue;
        }
        let mut written: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::default();
        let mut visited_bodies: HashSet<usize> = HashSet::default();
        let mut work: Vec<usize> = vec![root_idx];
        visited_bodies.insert(root_idx);
        let note_callee = |func: &Callee, visited: &mut HashSet<usize>, work: &mut Vec<usize>| {
            let target = match func {
                Callee::Static(name) | Callee::Lambda { func: name, .. } => {
                    Some(name.trim_start_matches('@'))
                }
                _ => None,
            };
            if let Some(name) = target
                && let Some(&ci) = by_name.get(name)
                && visited.insert(ci)
            {
                work.push(ci);
            }
        };
        while let Some(bi) = work.pop() {
            let cur = &bodies[bi];
            for g in &cur.lazy_writes {
                if seen.insert(g.clone()) {
                    written.push(g.clone());
                }
            }
            for blk in &cur.blocks {
                for st in &blk.stmts {
                    match &st.kind {
                        StmtKind::Assign(Place::Global(g), rv) => {
                            if seen.insert(g.clone()) {
                                written.push(g.clone());
                            }
                            if let RValue::Call { func, .. } = rv {
                                note_callee(func, &mut visited_bodies, &mut work);
                            }
                        }
                        StmtKind::Assign(_, RValue::Call { func, .. })
                        | StmtKind::Eval(RValue::Call { func, .. }) => {
                            note_callee(func, &mut visited_bodies, &mut work);
                        }
                        _ => {}
                    }
                }
                match &blk.term {
                    Term::Call { func, dest, .. } => {
                        if let Some(Place::Global(g)) = dest
                            && seen.insert(g.clone())
                        {
                            written.push(g.clone());
                        }
                        note_callee(func, &mut visited_bodies, &mut work);
                    }
                    Term::Await { dest: Some(Place::Global(g)), .. } if seen.insert(g.clone()) => {
                        written.push(g.clone());
                    }
                    _ => {}
                }
            }
        }
        lazy_inits.insert(body.name.trim_start_matches('@'), written);
    }

    // In `main` / worker / `lazy_init` / `is_module_init` bodies, pure global
    // initialisers (constants, global re-export aliases, closures, aggregates,
    // pure runtime helpers, and calls to whole-program pure bodies) have no
    // observable effect unless some live block reads that global. Defer their
    // edges until the global is read, and record the exact dead set for
    // `prune_dead_guards`.
    let mut local_pure_cache;
    let pure_state: &PureInitCache = match pure_cache {
        Some(c) => {
            c.refresh(bodies, &by_name);
            &*c
        }
        None => {
            local_pure_cache = PureInitCache::default();
            local_pure_cache.refresh(bodies, &by_name);
            &local_pure_cache
        }
    };
    let global_static_fn = &pure_state.global_static_fn;
    let pure_summary = &pure_state.summary;
    let mut deferred_stmts: HashMap<(usize, BlockId, usize), String> = HashMap::default();
    let mut deferred_term_calls: HashMap<(usize, BlockId), String> = HashMap::default();
    let mut skip_old_reads: HashSet<(usize, BlockId, usize)> = HashSet::default();
    for (bi, body) in bodies.iter().enumerate() {
        if body.is_teardown || !(body.is_entry || body.is_worker || body.lazy_init || body.is_module_init) {
            continue;
        }
        let (use_count, def_count, def_loc) = collect_local_defs(body);
        let post_rc = body
            .blocks
            .iter()
            .any(|blk| blk.stmts.iter().any(|s| matches!(s.kind, StmtKind::Dup(_) | StmtKind::Drop(_))));

        let push_pure_op = |op: &Operand, stack: &mut Vec<LocalId>| -> bool {
            match op {
                Operand::Const(_) => true,
                Operand::Copy(Place::Global(_)) | Operand::Move(Place::Global(_)) => !post_rc,
                Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)) => {
                    stack.push(*src);
                    true
                }
                _ => false,
            }
        };
        let check_pure_call = |func: &Callee, args: &[Operand], stack: &mut Vec<LocalId>| -> bool {
            if post_rc {
                return false;
            }
            let callee_ok = match func {
                Callee::Runtime(rt) => is_pure_rt(rt),
                Callee::Intrinsic(..) => true,
                _ => {
                    let Some(target) =
                        resolve_callee(func, body, &def_count, &def_loc, global_static_fn)
                    else {
                        return false;
                    };
                    pure_summary.pure_bodies.contains(target)
                        || pure_summary.const_arg0_pure.get(target).is_some_and(|forb| {
                            arg0_avoids_forbidden(
                                args.first(),
                                forb,
                                body,
                                &def_count,
                                &def_loc,
                                global_static_fn,
                            )
                        })
                }
            };
            if !callee_ok {
                return false;
            }
            match func {
                Callee::Closure(op) | Callee::Lambda { closure: op, .. } if !push_pure_op(op, stack) => {
                    return false;
                }
                _ => {}
            }
            args.iter().all(|a| push_pure_op(a, stack))
        };
        let check_pure_rv = |rv: &RValue, stack: &mut Vec<LocalId>| -> bool {
            match rv {
                RValue::Closure { kind: ClosureKind::Static, env, .. } if env.is_empty() => true,
                RValue::Closure {
                    kind: ClosureKind::Static | ClosureKind::Adapter | ClosureKind::Fresh,
                    env,
                    ..
                } if !post_rc => env.iter().all(|o| push_pure_op(o, stack)),
                RValue::Use(op) => push_pure_op(op, stack),
                RValue::Load(Place::Local(src)) => {
                    stack.push(*src);
                    true
                }
                RValue::Load(Place::Global(_)) => !post_rc,
                RValue::Object { fields, spread, .. } => {
                    if post_rc {
                        spread.is_empty() && fields.iter().all(|f| push_pure_op(f, stack))
                    } else {
                        fields
                            .iter()
                            .chain(spread.iter().map(|(o, _)| o))
                            .all(|o| push_pure_op(o, stack))
                    }
                }
                RValue::Array { items, .. } => items.iter().all(|o| push_pure_op(o, stack)),
                RValue::Tuple { items, length, .. } => {
                    push_pure_op(length, stack) && items.iter().all(|o| push_pure_op(o, stack))
                }
                RValue::SumNew { value: o, .. }
                | RValue::SumRetag { value: o, .. }
                | RValue::Cast { val: o, .. }
                | RValue::Box(o, _)
                | RValue::NewCell(o)
                | RValue::IfaceNew { value: o, .. }
                | RValue::Unary(_, o)
                | RValue::ToBits(o)
                | RValue::FromBits(o, _)
                    if !post_rc =>
                {
                    push_pure_op(o, stack)
                }
                RValue::Binary(op, a, b) if !post_rc => {
                    binop_is_pure(*op, b, body) && push_pure_op(a, stack) && push_pure_op(b, stack)
                }
                RValue::ConcatN(parts) if !post_rc => parts.iter().all(|o| push_pure_op(o, stack)),
                RValue::New { class, args, ctor, .. } if !post_rc => {
                    let ctor_ok = if !*ctor {
                        true
                    } else {
                        let cname = format!("ts.{class}.ctor");
                        pure_summary.pure_ctors.contains(cname.as_str())
                            || pure_summary.pure_bodies.contains(cname.as_str())
                    };
                    ctor_ok && args.iter().all(|o| push_pure_op(o, stack))
                }
                RValue::Call { func, args } => check_pure_call(func, args, stack),
                _ => false,
            }
        };
        let drain_pure_chain = |stack: &mut Vec<LocalId>,
                                chain_stmts: &mut Vec<(BlockId, usize)>,
                                chain_terms: &mut Vec<BlockId>|
         -> bool {
            let mut seen: HashSet<LocalId> = HashSet::default();
            while let Some(l) = stack.pop() {
                if !seen.insert(l) {
                    continue;
                }
                if def_count[l as usize] != 1 || use_count[l as usize] != 1 {
                    return false;
                }
                match def_loc[l as usize] {
                    Some(DefLoc::Stmt(db, di)) => {
                        let StmtKind::Assign(Place::Local(_), rv) =
                            &body.blocks[db as usize].stmts[di].kind
                        else {
                            return false;
                        };
                        if !check_pure_rv(rv, stack) {
                            return false;
                        }
                        chain_stmts.push((db, di));
                    }
                    Some(DefLoc::TermCall(db)) if !post_rc => {
                        let Term::Call { func, args, dest: Some(Place::Local(_)), .. } =
                            &body.blocks[db as usize].term
                        else {
                            return false;
                        };
                        if !check_pure_call(func, args, stack) {
                            return false;
                        }
                        chain_terms.push(db);
                    }
                    _ => return false,
                }
            }
            true
        };

        for (b, blk) in body.blocks.iter().enumerate() {
            let b = b as BlockId;
            for (i, st) in blk.stmts.iter().enumerate() {
                let StmtKind::Assign(Place::Global(g), rv) = &st.kind else { continue };
                let mut stack: Vec<LocalId> = Vec::new();
                let mut chain_stmts: Vec<(BlockId, usize)> = Vec::new();
                let mut chain_terms: Vec<BlockId> = Vec::new();
                if check_pure_rv(rv, &mut stack)
                    && drain_pure_chain(&mut stack, &mut chain_stmts, &mut chain_terms)
                {
                    deferred_stmts.insert((bi, b, i), g.clone());
                    for (cb, ci) in chain_stmts {
                        deferred_stmts.insert((bi, cb, ci), g.clone());
                    }
                    for tb in chain_terms {
                        deferred_term_calls.insert((bi, tb), g.clone());
                    }
                    // Ignore the `tmp = @g` read that exists solely for `drop tmp`
                    // of the overwritten slot after `own::count`.
                    if i > 0
                        && let StmtKind::Assign(
                            Place::Local(tmp),
                            RValue::Load(Place::Global(g2))
                            | RValue::Use(Operand::Copy(Place::Global(g2))),
                        ) = &blk.stmts[i - 1].kind
                        && g2 == g
                        && use_count[*tmp as usize] == 1
                        && blk.stmts.get(i + 1).is_some_and(|next| {
                            matches!(
                                &next.kind,
                                StmtKind::Drop(Operand::Copy(Place::Local(d)) | Operand::Move(Place::Local(d)))
                                    if d == tmp
                            )
                        })
                    {
                        skip_old_reads.insert((bi, b, i - 1));
                    }
                }
            }
            if let Term::Call { func, args, dest: Some(Place::Global(g)), .. } = &blk.term {
                let mut stack: Vec<LocalId> = Vec::new();
                let mut chain_stmts: Vec<(BlockId, usize)> = Vec::new();
                let mut chain_terms: Vec<BlockId> = Vec::new();
                if check_pure_call(func, args, &mut stack)
                    && drain_pure_chain(&mut stack, &mut chain_stmts, &mut chain_terms)
                {
                    deferred_term_calls.insert((bi, b), g.clone());
                    for (cb, ci) in chain_stmts {
                        deferred_stmts.insert((bi, cb, ci), g.clone());
                    }
                    for tb in chain_terms {
                        deferred_term_calls.insert((bi, tb), g.clone());
                    }
                }
            }
        }
    }

    // Rapid Type Analysis + block-level CFG reachability:
    // - A virtual method is live only when BOTH its concrete class is live AND
    //   a virtual call site on an ancestor invokes that slot.
    // - A `then` branch guarded by `IsInstance { class: k }` is entered only
    //   once some live class derives from `k`; `DescIs { ask: DescAsk::Class(k) }`
    //   additionally requires a described subclass of `k` to be boxed in `live_descs`.
    // - A `DescId` switch arm is entered only once that descriptor id is boxed
    //   in live code (and, for a class arm, once a live class derives from it).
    // - `ts.view.<v>` and `ts.recast.<from>.<to>` arms wake only once their
    //   concrete receiver class/shape/view or source witness table is live.
    // - Pure global initialisers and `lazy_init` node stdlib module initialisers
    //   are deferred until some live block reads a global they write.
    let mut live: HashSet<String> = HashSet::default();
    let mut classes: HashSet<String> = HashSet::default();
    let mut live_shapes: HashSet<u32> = input.shape_roots.clone();
    let mut live_globals: HashSet<String> = HashSet::default();
    let mut builtins: HashSet<Ty> = HashSet::default();
    let mut live_descs: HashSet<i64> = HashSet::default();
    let mut boxed_class_bases: HashSet<String> = HashSet::default();
    let mut vslots: HashSet<(String, u32)> = HashSet::default();
    let mut visited: Vec<Vec<bool>> = bodies.iter().map(|b| vec![false; b.blocks.len()]).collect();
    let mut queue: Vec<String> = Vec::new();
    let mut block_queue: Vec<(usize, BlockId)> = Vec::new();
    let mut pending_classes: Vec<String> = Vec::new();
    let mut pending_vslots: Vec<(String, u32)> = Vec::new();
    let mut pending_descs: Vec<i64> = Vec::new();
    let mut waiting_class: HashMap<String, Vec<(usize, BlockId)>> = HashMap::default();
    let mut waiting_exact_class: HashMap<String, Vec<(usize, BlockId)>> = HashMap::default();
    let mut waiting_desc_class: HashMap<String, Vec<(usize, BlockId)>> = HashMap::default();
    let mut waiting_desc: HashMap<i64, Vec<(usize, BlockId)>> = HashMap::default();
    let mut waiting_global: HashMap<String, Vec<(usize, BlockId, usize)>> = HashMap::default();
    let mut waiting_term_global: HashMap<String, Vec<(usize, BlockId)>> = HashMap::default();
    let mut waiting_init: WaitingInits = HashMap::default();
    let mut waiting_view_class: HashMap<String, Vec<String>> = HashMap::default();
    let mut waiting_view_shape: HashMap<u32, Vec<String>> = HashMap::default();
    let mut waiting_view_iface: HashMap<u32, Vec<String>> = HashMap::default();
    let mut waiting_recast_src: HashMap<String, Vec<String>> = HashMap::default();
    let mut waiting_elided_class: HashMap<String, Vec<(String, String)>> = HashMap::default();
    let mut waiting_elided_shape: HashMap<u32, Vec<(String, String)>> = HashMap::default();
    let mut callback_checked: HashSet<String> = HashSet::default();
    let view_by_sym: HashMap<String, u32> = input
        .views
        .keys()
        .map(|&v| (format!("ts.view.{v}"), v))
        .collect();
    let recast_by_sym: HashMap<String, (u32, u32)> = input
        .recasts
        .keys()
        .map(|&(from, to)| (format!("ts.recast.{from}.{to}"), (from, to)))
        .collect();
    let mut always_flows_from: HashMap<u32, Vec<u32>> = HashMap::default();
    for (&(from, to), (_, fb)) in input.recasts {
        if from != to && fb == "*" {
            always_flows_from.entry(from).or_default().push(to);
        }
    }

    for r in input.roots {
        if live.insert(r.clone()) {
            queue.push(r.clone());
        }
    }
    for c in input.class_roots {
        if classes.insert(c.clone()) {
            pending_classes.push(c.clone());
        }
    }
    for (&(from, to), (arms, fb)) in input.recasts {
        if from != to || fb != "*" {
            continue;
        }
        let recast_sym = format!("ts.recast.{from}.{to}");
        for (_, dst) in arms {
            let dst_bare = dst.trim_start_matches('@');
            match input.witnesses.get(dst_bare).map(|t| t.receiver.inner()) {
                Some(Ty::Class(base)) => {
                    if classes.iter().any(|c| (input.derives)(c, base)) {
                        if live.insert(dst_bare.to_string()) {
                            queue.push(dst_bare.to_string());
                        }
                        if live.insert(recast_sym.clone()) {
                            queue.push(recast_sym.clone());
                        }
                    } else {
                        waiting_elided_class
                            .entry(base.clone())
                            .or_default()
                            .push((dst_bare.to_string(), recast_sym.clone()));
                    }
                }
                Some(Ty::Shape(s)) => {
                    if live_shapes.contains(s) {
                        if live.insert(dst_bare.to_string()) {
                            queue.push(dst_bare.to_string());
                        }
                        if live.insert(recast_sym.clone()) {
                            queue.push(recast_sym.clone());
                        }
                    } else {
                        waiting_elided_shape
                            .entry(*s)
                            .or_default()
                            .push((dst_bare.to_string(), recast_sym.clone()));
                    }
                }
                _ => {
                    if live.insert(dst_bare.to_string()) {
                        queue.push(dst_bare.to_string());
                    }
                    if live.insert(recast_sym.clone()) {
                        queue.push(recast_sym.clone());
                    }
                }
            }
        }
    }
    for &id in input.desc_roots {
        if live_descs.insert(id) {
            pending_descs.push(id);
        }
        if let Some(cls) = input.desc_classes.get(&id) {
            boxed_class_bases.insert(cls.clone());
        }
    }

    let push_sym = |sym: String, live: &mut HashSet<String>, queue: &mut Vec<String>| {
        if live.insert(sym.clone()) {
            queue.push(sym);
        }
    };
    let push_block = |bi: usize, b: BlockId, visited: &mut [Vec<bool>], bq: &mut Vec<(usize, BlockId)>| {
        if let Some(slot) = visited[bi].get_mut(b as usize)
            && !*slot
        {
            *slot = true;
            bq.push((bi, b));
        }
    };
    let mark_callback = |sym: &str,
                         callback_checked: &mut HashSet<String>,
                         builtins: &mut HashSet<Ty>| {
        let bare = sym.trim_start_matches('@');
        if !callback_checked.insert(bare.to_string()) {
            return;
        }
        if let Some(&bi) = by_name.get(bare) {
            let b = &bodies[bi];
            for &p in &b.params {
                if let Some(decl) = b.locals.get(p as usize) {
                    (input.collect_builtins)(&decl.ty, builtins);
                }
            }
        }
    };
    let mark_desc_id = |id: i64, live_descs: &mut HashSet<i64>, pending_descs: &mut Vec<i64>| {
        if id >= 0 && live_descs.insert(id) {
            pending_descs.push(id);
        }
    };
    let mark_desc_ty = |ty: &Ty,
                        classes: &HashSet<String>,
                        boxed_class_bases: &mut HashSet<String>,
                        live_descs: &mut HashSet<i64>,
                        pending_descs: &mut Vec<i64>| {
        let mut stack = vec![ty.clone()];
        while let Some(t) = stack.pop() {
            if let Some(&id) = input.desc_ids.get(&t) {
                mark_desc_id(id, live_descs, pending_descs);
            }
            let inner = t.inner();
            if let Some(&id) = input.desc_ids.get(inner) {
                mark_desc_id(id, live_descs, pending_descs);
            }
            if let Ty::Class(base) = inner
                && boxed_class_bases.insert(base.clone())
            {
                for c in classes {
                    if (input.derives)(c, base)
                        && let Some(&id) = input.desc_ids.get(&Ty::Class(c.clone()))
                    {
                        mark_desc_id(id, live_descs, pending_descs);
                    }
                }
            }
        }
    };
    let mark_container_descs = |ty: &Ty,
                                classes: &HashSet<String>,
                                boxed_class_bases: &mut HashSet<String>,
                                live_descs: &mut HashSet<i64>,
                                pending_descs: &mut Vec<i64>| {
        match ty.inner() {
            Ty::Array(e)
            | Ty::Dict(e)
            | Ty::Set(e)
            | Ty::Promise(e)
            | Ty::AsyncGen(e)
            | Ty::Iter(e)
            | Ty::ReadableStream(e)
            | Ty::WritableStream(e)
            | Ty::Awaitable(e) => {
                mark_desc_ty(e, classes, boxed_class_bases, live_descs, pending_descs);
            }
            Ty::Map(k, v) | Ty::TransformStream(k, v) => {
                mark_desc_ty(k, classes, boxed_class_bases, live_descs, pending_descs);
                mark_desc_ty(v, classes, boxed_class_bases, live_descs, pending_descs);
            }
            Ty::Gen(y, r, n) => {
                mark_desc_ty(y, classes, boxed_class_bases, live_descs, pending_descs);
                mark_desc_ty(r, classes, boxed_class_bases, live_descs, pending_descs);
                mark_desc_ty(n, classes, boxed_class_bases, live_descs, pending_descs);
            }
            _ => {}
        }
    };

    let mut fn_prop_descs = FnPropDescs::default();
    let mut desc_unboxed: HashSet<(usize, LocalId)> = HashSet::default();
    let is_desc_unboxed = |bi: usize, op: &Operand, desc_unboxed: &HashSet<(usize, LocalId)>| -> bool {
        matches!(op, Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) if desc_unboxed.contains(&(bi, *l)))
    };
    let mark_fn_prop_receiver = |ty: &Ty,
                                 fn_prop_descs: &mut FnPropDescs,
                                 classes: &HashSet<String>,
                                 boxed_class_bases: &mut HashSet<String>,
                                 live_descs: &mut HashSet<i64>,
                                 pending_descs: &mut Vec<i64>| {
        let mut stack = vec![ty.inner().clone()];
        while let Some(t) = stack.pop() {
            if !fn_prop_descs.receivers.insert(t.clone()) {
                continue;
            }
            mark_desc_ty(&t, classes, boxed_class_bases, live_descs, pending_descs);
            if let Some(nexts) = fn_prop_descs.edges.get(&t) {
                for next in nexts {
                    if !fn_prop_descs.receivers.contains(next) {
                        stack.push(next.clone());
                    }
                }
            }
        }
    };
    let record_fn_prop_edge = |wrapper: &Ty,
                               inner: &Ty,
                               fn_prop_descs: &mut FnPropDescs,
                               classes: &HashSet<String>,
                               boxed_class_bases: &mut HashSet<String>,
                               live_descs: &mut HashSet<i64>,
                               pending_descs: &mut Vec<i64>| {
        let (w, i) = (wrapper.inner(), inner.inner());
        if w == i {
            return;
        }
        let list = fn_prop_descs.edges.entry(w.clone()).or_default();
        if !list.contains(i) {
            list.push(i.clone());
        }
        if fn_prop_descs.receivers.contains(w) {
            mark_fn_prop_receiver(i, fn_prop_descs, classes, boxed_class_bases, live_descs, pending_descs);
        }
    };

    let mark_shape_live = |shape: u32,
                           live_shapes: &mut HashSet<u32>,
                           waiting_view_shape: &mut HashMap<u32, Vec<String>>,
                           waiting_elided_shape: &mut HashMap<u32, Vec<(String, String)>>,
                           live: &mut HashSet<String>,
                           queue: &mut Vec<String>| {
        if live_shapes.insert(shape) {
            if let Some(tables) = waiting_view_shape.remove(&shape) {
                for t in tables {
                    push_sym(t, live, queue);
                }
            }
            if let Some(pairs) = waiting_elided_shape.remove(&shape) {
                for (dst, recast_sym) in pairs {
                    push_sym(dst, live, queue);
                    push_sym(recast_sym, live, queue);
                }
            }
        }
    };

    let collect_const_meta = |c: &Const,
                                  classes: &HashSet<String>,
                                  boxed_class_bases: &mut HashSet<String>,
                                  live_descs: &mut HashSet<i64>,
                                  pending_descs: &mut Vec<i64>,
                                  builtins: &mut HashSet<Ty>,
                                  callback_checked: &mut HashSet<String>,
                                  live_shapes: &mut HashSet<u32>,
                                  waiting_view_shape: &mut HashMap<u32, Vec<String>>,
                                  waiting_elided_shape: &mut HashMap<u32, Vec<(String, String)>>,
                                  live: &mut HashSet<String>,
                                  queue: &mut Vec<String>| {
        match c {
            Const::ValueOps(t) | Const::ElemOps(t) => {
                mark_desc_ty(t, classes, boxed_class_bases, live_descs, pending_descs);
                mark_container_descs(t, classes, boxed_class_bases, live_descs, pending_descs);
                (input.collect_builtins)(t, builtins);
                t.any_part(&mut |part| {
                    if let Ty::Shape(s) = part {
                        mark_shape_live(
                            *s,
                            live_shapes,
                            waiting_view_shape,
                            waiting_elided_shape,
                            live,
                            queue,
                        );
                    }
                    false
                });
            }
            Const::FnRef(f) => mark_callback(f, callback_checked, builtins),
            _ => {}
        }
    };

    let scan_operand_meta = |op: &Operand,
                                 classes: &HashSet<String>,
                                 boxed_class_bases: &mut HashSet<String>,
                                 live_descs: &mut HashSet<i64>,
                                 pending_descs: &mut Vec<i64>,
                                 builtins: &mut HashSet<Ty>,
                                 callback_checked: &mut HashSet<String>,
                                 live_shapes: &mut HashSet<u32>,
                                 waiting_view_shape: &mut HashMap<u32, Vec<String>>,
                                 waiting_elided_shape: &mut HashMap<u32, Vec<(String, String)>>,
                                 live: &mut HashSet<String>,
                                 queue: &mut Vec<String>| {
        if let Operand::Const(c) = op {
            collect_const_meta(
                c,
                classes,
                boxed_class_bases,
                live_descs,
                pending_descs,
                builtins,
                callback_checked,
                live_shapes,
                waiting_view_shape,
                waiting_elided_shape,
                live,
                queue,
            );
        }
    };

    let mut woken_stmts: Vec<(usize, BlockId, usize)> = Vec::new();
    let mut woken_terms: Vec<(usize, BlockId)> = Vec::new();
    let mut live_witness_syms: Vec<String> = Vec::new();
    let mut live_witnesses_by_view: HashMap<u32, Vec<String>> = HashMap::default();
    let mut live_bound_slots: HashSet<(Option<u32>, u32)> = HashSet::default();
    let mut erased_views: HashSet<u32> = HashSet::default();
    let mut erased_views_wildcard = false;
    let wake_witness_slot = |sym: &str,
                             slot: u32,
                             live: &mut HashSet<String>,
                             queue: &mut Vec<String>| {
        let Some(table) = input.witnesses.get(sym) else { return };
        let idx = slot as usize;
        let entry = if idx < table.entries.len() {
            table.entries.get(idx).and_then(|e| e.as_deref())
        } else {
            table.properties.get(idx - table.entries.len()).and_then(|e| e.as_deref())
        };
        if let Some(name) = entry {
            push_sym(name.trim_start_matches('@').to_string(), live, queue);
        }
    };
    let desc_class_live = |guard_class: &str,
                           live_descs: &HashSet<i64>,
                           classes: &HashSet<String>| -> bool {
        live_descs.iter().any(|id| {
            input.desc_classes.get(id).is_some_and(|cls| {
                (input.derives)(cls, guard_class)
                    && classes.iter().any(|live_c| (input.derives)(live_c, cls))
            })
        })
    };
    let note_callee_witness = |body: &Body,
                               func: &Callee,
                               args: &[Operand],
                               erased_views: &mut HashSet<u32>,
                               erased_views_wildcard: &mut bool,
                               live_witness_syms: &[String],
                               live_witnesses_by_view: &HashMap<u32, Vec<String>>,
                               live_bound_slots: &mut HashSet<(Option<u32>, u32)>,
                               classes: &HashSet<String>,
                               boxed_class_bases: &mut HashSet<String>,
                               live_descs: &mut HashSet<i64>,
                               pending_descs: &mut Vec<i64>,
                               live: &mut HashSet<String>,
                               queue: &mut Vec<String>| {
        match func {
            Callee::Runtime(rt) if *rt == "ts_iface_value" => {
                let view = args
                    .first()
                    .and_then(|arg| operand_ty_of(body, arg, input.global_tys, input.field_ty))
                    .and_then(|t| match t.inner() {
                        Ty::Iface(v) => Some(*v),
                        _ => None,
                    });
                if let Some(v) = view {
                    if erased_views.insert(v)
                        && !*erased_views_wildcard
                        && let Some(syms) = live_witnesses_by_view.get(&v)
                    {
                        for sym in syms {
                            if let Some(table) = input.witnesses.get(sym.as_str()) {
                                if let Some(val) = table.value.as_deref() {
                                    push_sym(val.trim_start_matches('@').to_string(), live, queue);
                                }
                                mark_desc_ty(&table.receiver, classes, boxed_class_bases, live_descs, pending_descs);
                            }
                        }
                    }
                } else if !*erased_views_wildcard {
                    *erased_views_wildcard = true;
                    for sym in live_witness_syms {
                        if let Some(table) = input.witnesses.get(sym.as_str()) {
                            if let Some(val) = table.value.as_deref() {
                                push_sym(val.trim_start_matches('@').to_string(), live, queue);
                            }
                            mark_desc_ty(&table.receiver, classes, boxed_class_bases, live_descs, pending_descs);
                        }
                    }
                }
            }
            Callee::Bound { view, slot, .. } => {
                if *slot == WitnessTable::ALWAYS_NULL_SLOT {
                    return;
                }
                if live_bound_slots.insert((Some(*view), *slot))
                    && let Some(syms) = live_witnesses_by_view.get(view)
                {
                    for sym in syms {
                        wake_witness_slot(sym, *slot, live, queue);
                    }
                }
            }
            _ => {}
        }
    };
    let wake_global = |g: &str,
                       live_globals: &mut HashSet<String>,
                       waiting_global: &mut HashMap<String, Vec<(usize, BlockId, usize)>>,
                       waiting_term_global: &mut HashMap<String, Vec<(usize, BlockId)>>,
                       waiting_init: &mut WaitingInits,
                       woken_stmts: &mut Vec<(usize, BlockId, usize)>,
                       woken_terms: &mut Vec<(usize, BlockId)>,
                       live: &mut HashSet<String>,
                       queue: &mut Vec<String>,
                       visited: &mut [Vec<bool>],
                       block_queue: &mut Vec<(usize, BlockId)>,
                       builtins: &mut HashSet<Ty>| {
        if live_globals.insert(g.to_string()) {
            if let Some(gty) = input.global_tys.get(g) {
                (input.collect_builtins)(gty, builtins);
            }
            if let Some(ws) = waiting_global.remove(g) {
                woken_stmts.extend(ws);
            }
            if let Some(wt) = waiting_term_global.remove(g) {
                woken_terms.extend(wt);
            }
            if let Some(inits) = waiting_init.remove(g) {
                for (init_name, unwind) in inits {
                    push_sym(init_name, live, queue);
                    if let Some((ubi, ub)) = unwind {
                        push_block(ubi, ub, visited, block_queue);
                    }
                }
            }
        }
    };

    macro_rules! scan_term_call {
        ($bi:expr, $body:expr, $func:expr, $args:expr, $dest:expr, $names:expr, $vcs:expr, $greads:expr) => {{
            note_callee_witness(
                $body,
                $func,
                $args,
                &mut erased_views,
                &mut erased_views_wildcard,
                &live_witness_syms,
                &live_witnesses_by_view,
                &mut live_bound_slots,
                &classes,
                &mut boxed_class_bases,
                &mut live_descs,
                &mut pending_descs,
                &mut live,
                &mut queue,
            );
            callee_names($func, &mut $names, &mut $vcs);
            callee_global_reads($func, &mut $greads);
            for a in $args {
                operand_names(a, &mut $names);
                operand_global_reads(a, &mut $greads);
                scan_operand_meta(
                    a,
                    &classes,
                    &mut boxed_class_bases,
                    &mut live_descs,
                    &mut pending_descs,
                    &mut builtins,
                    &mut callback_checked,
                    &mut live_shapes,
                    &mut waiting_view_shape,
                    &mut waiting_elided_shape,
                    &mut live,
                    &mut queue,
                );
            }
            if let Some(p) = $dest {
                place_names(p, &mut $names);
                place_global_reads(p, false, &mut $greads);
            }
            if matches!($func, Callee::Runtime(_) | Callee::Native(_) | Callee::Foreign { .. }) {
                let pt = $dest.as_ref().and_then(|p| place_ty_of($body, p, input.global_tys, input.field_ty));
                if let Some(pt) = pt {
                    (input.collect_builtins)(pt, &mut builtins);
                    mark_container_descs(pt, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                    if *pt.inner() == Ty::BigInt {
                        mark_desc_ty(&Ty::BigInt, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                    }
                }
                if let Callee::Runtime(rt_name) = $func {
                    if matches!(*rt_name, "ts_function_property_get" | "ts_function_props_record")
                        && let Some(arg0) = $args.first()
                        && !is_desc_unboxed($bi, arg0, &desc_unboxed)
                        && let Some(at) = operand_ty_of($body, arg0, input.global_tys, input.field_ty)
                    {
                        mark_fn_prop_receiver(at, &mut fn_prop_descs, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                    } else if *rt_name == "ts_function_property_set_prototype" {
                        for arg in $args.iter().take(2) {
                            if !is_desc_unboxed($bi, arg, &desc_unboxed)
                                && let Some(at) = operand_ty_of($body, arg, input.global_tys, input.field_ty)
                            {
                                mark_fn_prop_receiver(at, &mut fn_prop_descs, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                            }
                        }
                    } else if *rt_name == "ts_map_set_proto" {
                        if let Some(arg1) = $args.get(1)
                            && !is_desc_unboxed($bi, arg1, &desc_unboxed)
                            && let Some(at) = operand_ty_of($body, arg1, input.global_tys, input.field_ty)
                        {
                            mark_fn_prop_receiver(at, &mut fn_prop_descs, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                        }
                    }
                    if pt.is_none_or(ty_may_hide_builtin) {
                        (input.collect_rt_builtins)(rt_name, &mut builtins);
                    }
                }
            }
        }};
    }

    macro_rules! scan_one_stmt {
        ($bi:expr, $st:expr, $skip_read:expr) => {{
            let body = &bodies[$bi];
            let mut names = Vec::new();
            let mut vcs = Vec::new();
            let mut greads = Vec::new();
            let mut check_rv = |rv: &RValue, dest: Option<&Place>| {
                match rv {
                    RValue::New { class, .. } | RValue::NativeNew { class } => {
                        if classes.insert(class.clone()) {
                            pending_classes.push(class.clone());
                        }
                    }
                    RValue::SumNew { desc, value, .. } => {
                        if let Some(t) = desc {
                            mark_desc_ty(t, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                        } else if let Some(p) = dest
                            && let Some(pt) = place_ty_of(body, p, input.global_tys, input.field_ty)
                            && let Some(vt) = operand_ty_of(body, value, input.global_tys, input.field_ty)
                            && matches!(vt.inner(), Ty::Fn(_))
                        {
                            record_fn_prop_edge(pt, vt, &mut fn_prop_descs, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                        }
                        scan_operand_meta(
                            value,
                            &classes,
                            &mut boxed_class_bases,
                            &mut live_descs,
                            &mut pending_descs,
                            &mut builtins,
                            &mut callback_checked,
                            &mut live_shapes,
                            &mut waiting_view_shape,
                            &mut waiting_elided_shape,
                            &mut live,
                            &mut queue,
                        );
                    }
                    RValue::SumGet { value, slot, .. } => {
                        if matches!(slot, crate::ty::SumSlot::Desc) {
                            if let Some(Place::Local(l)) = dest {
                                desc_unboxed.insert(($bi, *l));
                            }
                        } else if let Some(p) = dest
                            && let Some(pt) = place_ty_of(body, p, input.global_tys, input.field_ty)
                            && matches!(pt.inner(), Ty::Fn(_))
                            && let Some(vt) = operand_ty_of(body, value, input.global_tys, input.field_ty)
                        {
                            record_fn_prop_edge(pt, vt, &mut fn_prop_descs, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                        }
                    }
                    RValue::SumRetag { value, .. } => {
                        if let Some(p) = dest
                            && let Some(pt) = place_ty_of(body, p, input.global_tys, input.field_ty)
                            && let Some(vt) = operand_ty_of(body, value, input.global_tys, input.field_ty)
                        {
                            record_fn_prop_edge(pt, vt, &mut fn_prop_descs, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                        }
                    }
                    RValue::Closure { func, env, kind, .. } => {
                        mark_callback(func, &mut callback_checked, &mut builtins);
                        for o in env {
                            scan_operand_meta(
                                o,
                                &classes,
                                &mut boxed_class_bases,
                                &mut live_descs,
                                &mut pending_descs,
                                &mut builtins,
                                &mut callback_checked,
                                &mut live_shapes,
                                &mut waiting_view_shape,
                                &mut waiting_elided_shape,
                                &mut live,
                                &mut queue,
                            );
                        }
                        if *kind == ClosureKind::Adapter
                            && let Some(p) = dest
                            && let Some(pt) = place_ty_of(body, p, input.global_tys, input.field_ty)
                            && let Some(inner) = env.first().and_then(|o| operand_ty_of(body, o, input.global_tys, input.field_ty))
                        {
                            record_fn_prop_edge(pt, inner, &mut fn_prop_descs, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                        }
                    }
                    RValue::Member { func, of, .. } => {
                        mark_callback(func, &mut callback_checked, &mut builtins);
                        scan_operand_meta(
                            of,
                            &classes,
                            &mut boxed_class_bases,
                            &mut live_descs,
                            &mut pending_descs,
                            &mut builtins,
                            &mut callback_checked,
                            &mut live_shapes,
                            &mut waiting_view_shape,
                            &mut waiting_elided_shape,
                            &mut live,
                            &mut queue,
                        );
                    }
                    RValue::Array { elem, items, .. } => {
                        for o in items {
                            scan_operand_meta(
                                o,
                                &classes,
                                &mut boxed_class_bases,
                                &mut live_descs,
                                &mut pending_descs,
                                &mut builtins,
                                &mut callback_checked,
                                &mut live_shapes,
                                &mut waiting_view_shape,
                                &mut waiting_elided_shape,
                                &mut live,
                                &mut queue,
                            );
                        }
                        mark_desc_ty(elem, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                        if let Some(p) = dest
                            && let Some(pt) = place_ty_of(body, p, input.global_tys, input.field_ty)
                        {
                            mark_container_descs(pt, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                        }
                    }
                    RValue::Call { func, args } => {
                        note_callee_witness(
                            body,
                            func,
                            args,
                            &mut erased_views,
                            &mut erased_views_wildcard,
                            &live_witness_syms,
                            &live_witnesses_by_view,
                            &mut live_bound_slots,
                            &classes,
                            &mut boxed_class_bases,
                            &mut live_descs,
                            &mut pending_descs,
                            &mut live,
                            &mut queue,
                        );
                        for o in args {
                            scan_operand_meta(
                                o,
                                &classes,
                                &mut boxed_class_bases,
                                &mut live_descs,
                                &mut pending_descs,
                                &mut builtins,
                                &mut callback_checked,
                                &mut live_shapes,
                                &mut waiting_view_shape,
                                &mut waiting_elided_shape,
                                &mut live,
                                &mut queue,
                            );
                        }
                        if matches!(func, Callee::Runtime(_) | Callee::Native(_) | Callee::Foreign { .. }) {
                            let pt = dest.as_ref().and_then(|p| place_ty_of(body, p, input.global_tys, input.field_ty));
                            if let Some(pt) = pt {
                                (input.collect_builtins)(pt, &mut builtins);
                                mark_container_descs(pt, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                                if *pt.inner() == Ty::BigInt {
                                    mark_desc_ty(&Ty::BigInt, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                                }
                            }
                            if let Callee::Runtime(rt_name) = func {
                                if matches!(*rt_name, "ts_function_property_get" | "ts_function_props_record")
                                    && let Some(arg0) = args.first()
                                    && !is_desc_unboxed($bi, arg0, &desc_unboxed)
                                    && let Some(at) = operand_ty_of(body, arg0, input.global_tys, input.field_ty)
                                {
                                    mark_fn_prop_receiver(at, &mut fn_prop_descs, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                                } else if *rt_name == "ts_function_property_set_prototype" {
                                    for arg in args.iter().take(2) {
                                        if !is_desc_unboxed($bi, arg, &desc_unboxed)
                                            && let Some(at) = operand_ty_of(body, arg, input.global_tys, input.field_ty)
                                        {
                                            mark_fn_prop_receiver(at, &mut fn_prop_descs, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                                        }
                                    }
                                } else if *rt_name == "ts_map_set_proto" {
                                    if let Some(arg1) = args.get(1)
                                        && !is_desc_unboxed($bi, arg1, &desc_unboxed)
                                        && let Some(at) = operand_ty_of(body, arg1, input.global_tys, input.field_ty)
                                    {
                                        mark_fn_prop_receiver(at, &mut fn_prop_descs, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                                    }
                                }
                                if pt.is_none_or(ty_may_hide_builtin) {
                                    (input.collect_rt_builtins)(rt_name, &mut builtins);
                                }
                            }
                        }
                    }
                    RValue::Use(o) => {
                        scan_operand_meta(
                            o,
                            &classes,
                            &mut boxed_class_bases,
                            &mut live_descs,
                            &mut pending_descs,
                            &mut builtins,
                            &mut callback_checked,
                            &mut live_shapes,
                            &mut waiting_view_shape,
                            &mut waiting_elided_shape,
                            &mut live,
                            &mut queue,
                        );
                    }
                    RValue::Object { shape, fields, spread, .. } => {
                        mark_shape_live(
                            *shape,
                            &mut live_shapes,
                            &mut waiting_view_shape,
                            &mut waiting_elided_shape,
                            &mut live,
                            &mut queue,
                        );
                        for o in fields.iter().chain(spread.iter().map(|(o, _)| o)) {
                            scan_operand_meta(
                                o,
                                &classes,
                                &mut boxed_class_bases,
                                &mut live_descs,
                                &mut pending_descs,
                                &mut builtins,
                                &mut callback_checked,
                                &mut live_shapes,
                                &mut waiting_view_shape,
                                &mut waiting_elided_shape,
                                &mut live,
                                &mut queue,
                            );
                        }
                    }
                    RValue::Tuple { items, .. } => {
                        for o in items {
                            scan_operand_meta(
                                o,
                                &classes,
                                &mut boxed_class_bases,
                                &mut live_descs,
                                &mut pending_descs,
                                &mut builtins,
                                &mut callback_checked,
                                &mut live_shapes,
                                &mut waiting_view_shape,
                                &mut waiting_elided_shape,
                                &mut live,
                                &mut queue,
                            );
                        }
                    }
                    _ => {}
                }
            };
            match &$st.kind {
                StmtKind::Assign(p, rv) => {
                    place_names(p, &mut names);
                    if !$skip_read {
                        place_global_reads(p, false, &mut greads);
                        rvalue_global_reads(rv, &mut greads);
                    }
                    rvalue_names(rv, &mut names, &mut vcs);
                    check_rv(rv, Some(p));
                }
                StmtKind::Eval(rv) => {
                    if (body.is_entry || body.is_worker)
                        && let RValue::Call { func: Callee::Static(cname), .. } = rv
                        && let Some(written) = lazy_inits.get(cname.trim_start_matches('@'))
                    {
                        let bare = cname.trim_start_matches('@');
                        if written.iter().any(|g| live_globals.contains(g)) {
                            push_sym(bare.to_string(), &mut live, &mut queue);
                        } else {
                            for g in written {
                                waiting_init.entry(g.clone()).or_default().push((bare.to_string(), None));
                            }
                        }
                    } else {
                        rvalue_names(rv, &mut names, &mut vcs);
                        rvalue_global_reads(rv, &mut greads);
                        check_rv(rv, None);
                    }
                }
                StmtKind::Dup(o) | StmtKind::Drop(o) => {
                    operand_names(o, &mut names);
                    operand_global_reads(o, &mut greads);
                }
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
            }
            for n in names {
                push_sym(n, &mut live, &mut queue);
            }
            for vc in vcs {
                if vslots.insert(vc.clone()) {
                    pending_vslots.push(vc);
                }
            }
            for g in greads {
                wake_global(
                    &g,
                    &mut live_globals,
                    &mut waiting_global,
                    &mut waiting_term_global,
                    &mut waiting_init,
                    &mut woken_stmts,
                    &mut woken_terms,
                    &mut live,
                    &mut queue,
                    &mut visited,
                    &mut block_queue,
                    &mut builtins,
                );
            }
        }};
    }

    loop {
        if let Some((bi, b, i)) = woken_stmts.pop() {
            let st = &bodies[bi].blocks[b as usize].stmts[i];
            scan_one_stmt!(bi, st, false);
            continue;
        }
        if let Some((bi, b)) = woken_terms.pop() {
            let body = &bodies[bi];
            let blk = &body.blocks[b as usize];
            if let Term::Call { func, args, dest, unwind, .. } = &blk.term {
                let mut names = Vec::new();
                let mut vcs = Vec::new();
                let mut greads = Vec::new();
                scan_term_call!(bi, body, func, args, dest, names, vcs, greads);
                for n in names {
                    push_sym(n, &mut live, &mut queue);
                }
                for vc in vcs {
                    if vslots.insert(vc.clone()) {
                        pending_vslots.push(vc);
                    }
                }
                for g in greads {
                    wake_global(
                        &g,
                        &mut live_globals,
                        &mut waiting_global,
                        &mut waiting_term_global,
                        &mut waiting_init,
                        &mut woken_stmts,
                        &mut woken_terms,
                        &mut live,
                        &mut queue,
                        &mut visited,
                        &mut block_queue,
                        &mut builtins,
                    );
                }
                if let Some(u) = unwind {
                    push_block(bi, *u, &mut visited, &mut block_queue);
                }
            }
            continue;
        }
        if let Some((bi, b)) = block_queue.pop() {
            let body = &bodies[bi];
            let blk = &body.blocks[b as usize];
            for (i, st) in blk.stmts.iter().enumerate() {
                if let Some(g) = deferred_stmts.get(&(bi, b, i))
                    && !live_globals.contains(g)
                {
                    waiting_global.entry(g.clone()).or_default().push((bi, b, i));
                    continue;
                }
                let skip_read = skip_old_reads.contains(&(bi, b, i));
                scan_one_stmt!(bi, st, skip_read);
            }
            let mut names = Vec::new();
            let mut vcs = Vec::new();
            let mut greads = Vec::new();
            let mut deferred_lazy_call = false;
            match &blk.term {
                Term::Call { func, args, dest, ret, unwind } => {
                    if (body.is_entry || body.is_worker)
                        && let Callee::Static(cname) = func
                        && let Some(written) = lazy_inits.get(cname.trim_start_matches('@'))
                    {
                        let bare = cname.trim_start_matches('@');
                        if written.iter().any(|g| live_globals.contains(g)) {
                            push_sym(bare.to_string(), &mut live, &mut queue);
                            if let Some(u) = unwind {
                                push_block(bi, *u, &mut visited, &mut block_queue);
                            }
                        } else {
                            let u = unwind.map(|ub| (bi, ub));
                            for g in written {
                                waiting_init.entry(g.clone()).or_default().push((bare.to_string(), u));
                            }
                        }
                        push_block(bi, *ret, &mut visited, &mut block_queue);
                        deferred_lazy_call = true;
                    } else if let Some(g) = deferred_term_calls.get(&(bi, b))
                        && !live_globals.contains(g)
                    {
                        waiting_term_global.entry(g.clone()).or_default().push((bi, b));
                        push_block(bi, *ret, &mut visited, &mut block_queue);
                        deferred_lazy_call = true;
                    } else {
                        scan_term_call!(bi, body, func, args, dest, names, vcs, greads);
                    }
                }
                Term::Await { promise, dest, .. } => {
                    operand_names(promise, &mut names);
                    operand_global_reads(promise, &mut greads);
                    if let Some(p) = dest {
                        place_names(p, &mut names);
                        place_global_reads(p, false, &mut greads);
                    }
                }
                Term::If { cond, .. } => {
                    operand_names(cond, &mut names);
                    operand_global_reads(cond, &mut greads);
                }
                Term::Switch { scrutinee, arms, .. } => {
                    operand_names(scrutinee, &mut names);
                    operand_global_reads(scrutinee, &mut greads);
                    for (c, _) in arms {
                        const_names(c, &mut names);
                    }
                }
                Term::Throw { value: o, .. } => {
                    operand_names(o, &mut names);
                    operand_global_reads(o, &mut greads);
                    scan_operand_meta(
                        o,
                        &classes,
                        &mut boxed_class_bases,
                        &mut live_descs,
                        &mut pending_descs,
                        &mut builtins,
                        &mut callback_checked,
                        &mut live_shapes,
                        &mut waiting_view_shape,
                        &mut waiting_elided_shape,
                        &mut live,
                        &mut queue,
                    );
                    if let Some(ot) = operand_ty_of(body, o, input.global_tys, input.field_ty) {
                        mark_desc_ty(ot, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                    }
                }
                Term::Return(Some(o)) | Term::Yield { value: o, .. } => {
                    operand_names(o, &mut names);
                    operand_global_reads(o, &mut greads);
                    scan_operand_meta(
                        o,
                        &classes,
                        &mut boxed_class_bases,
                        &mut live_descs,
                        &mut pending_descs,
                        &mut builtins,
                        &mut callback_checked,
                        &mut live_shapes,
                        &mut waiting_view_shape,
                        &mut waiting_elided_shape,
                        &mut live,
                        &mut queue,
                    );
                }
                Term::Return(None) | Term::Goto(_) | Term::Park | Term::Resume | Term::Unreachable => {}
            }
            for n in names {
                push_sym(n, &mut live, &mut queue);
            }
            for vc in vcs {
                if vslots.insert(vc.clone()) {
                    pending_vslots.push(vc);
                }
            }
            for g in greads {
                wake_global(
                    &g,
                    &mut live_globals,
                    &mut waiting_global,
                    &mut waiting_term_global,
                    &mut waiting_init,
                    &mut woken_stmts,
                    &mut woken_terms,
                    &mut live,
                    &mut queue,
                    &mut visited,
                    &mut block_queue,
                    &mut builtins,
                );
            }
            if deferred_lazy_call {
                continue;
            }
            if let Term::If { cond, then, else_ } = &blk.term
                && let Some(guard) = block_guard(blk, cond)
            {
                push_block(bi, *else_, &mut visited, &mut block_queue);
                match guard {
                    BlockGuard::Class(guard_class) => {
                        if classes.iter().any(|c| (input.derives)(c, guard_class)) {
                            push_block(bi, *then, &mut visited, &mut block_queue);
                        } else {
                            waiting_class.entry(guard_class.to_string()).or_default().push((bi, *then));
                        }
                    }
                    BlockGuard::ExactClass(guard_class) => {
                        if classes.contains(guard_class) {
                            push_block(bi, *then, &mut visited, &mut block_queue);
                        } else {
                            waiting_exact_class.entry(guard_class.to_string()).or_default().push((bi, *then));
                        }
                    }
                    BlockGuard::DescClass(guard_class) => {
                        if desc_class_live(guard_class, &live_descs, &classes) {
                            push_block(bi, *then, &mut visited, &mut block_queue);
                        } else {
                            waiting_desc_class.entry(guard_class.to_string()).or_default().push((bi, *then));
                        }
                    }
                    BlockGuard::DescExact(ty) => {
                        if let Some(&id) = input.desc_ids.get(ty) {
                            let desc_ok = live_descs.contains(&id);
                            let class_ok = input.desc_classes.get(&id).is_none_or(|cls| {
                                classes.iter().any(|live_c| (input.derives)(live_c, cls))
                            });
                            if desc_ok && class_ok {
                                push_block(bi, *then, &mut visited, &mut block_queue);
                            } else if !desc_ok {
                                waiting_desc.entry(id).or_default().push((bi, *then));
                            } else if let Some(cls) = input.desc_classes.get(&id) {
                                waiting_class.entry(cls.clone()).or_default().push((bi, *then));
                            }
                        }
                    }
                }
            } else if let Term::Switch { scrutinee, arms, default } = &blk.term
                && block_is_desc_id(blk, scrutinee)
            {
                push_block(bi, *default, &mut visited, &mut block_queue);
                for (c, target) in arms {
                    if let Const::Int(id) = c {
                        let desc_ok = live_descs.contains(id);
                        let class_ok = input.desc_classes.get(id).is_none_or(|cls| {
                            classes.iter().any(|live_c| (input.derives)(live_c, cls))
                        });
                        if desc_ok && class_ok {
                            push_block(bi, *target, &mut visited, &mut block_queue);
                        } else if !desc_ok {
                            waiting_desc.entry(*id).or_default().push((bi, *target));
                        } else if let Some(cls) = input.desc_classes.get(id) {
                            waiting_class.entry(cls.clone()).or_default().push((bi, *target));
                        }
                    } else {
                        push_block(bi, *target, &mut visited, &mut block_queue);
                    }
                }
            } else {
                for succ in blk.term.successors() {
                    push_block(bi, succ, &mut visited, &mut block_queue);
                }
            }
            continue;
        }
        if let Some(name) = queue.pop() {
            if let Some(&bi) = by_name.get(name.as_str()) {
                if let Some(req) = &bodies[bi].requires_class {
                    if classes.iter().any(|c| (input.derives)(c, req)) {
                        push_block(bi, 0, &mut visited, &mut block_queue);
                    } else {
                        waiting_class.entry(req.clone()).or_default().push((bi, 0));
                    }
                } else {
                    push_block(bi, 0, &mut visited, &mut block_queue);
                }
            }
            if let Some(targets) = waiting_recast_src.remove(name.as_str()) {
                for dst in targets {
                    push_sym(dst, &mut live, &mut queue);
                }
            }
            if let Some(table) = input.witnesses.get(name.as_str()) {
                live_witness_syms.push(name.clone());
                if let Some(v) = table.view {
                    if matches!(table.receiver.inner(), Ty::Fn(sig) if sig.any) {
                        let unk = format!("vt.{v}.unknown");
                        if input.witnesses.contains_key(&unk) {
                            push_sym(unk, &mut live, &mut queue);
                        }
                    }
                    let first = !live_witnesses_by_view.contains_key(&v);
                    live_witnesses_by_view.entry(v).or_default().push(name.clone());
                    if first {
                        if let Some(tables) = waiting_view_iface.remove(&v) {
                            for t in tables {
                                push_sym(t, &mut live, &mut queue);
                            }
                        }
                        if let Some(targets) = always_flows_from.get(&v) {
                            for &to in targets {
                                push_sym(format!("ts.recast.{v}.{to}"), &mut live, &mut queue);
                            }
                        }
                    }
                }
                if erased_views_wildcard
                    || table.view.is_some_and(|v| erased_views.contains(&v))
                {
                    if let Some(val) = table.value.as_deref() {
                        push_sym(val.trim_start_matches('@').to_string(), &mut live, &mut queue);
                    }
                    mark_desc_ty(&table.receiver, &classes, &mut boxed_class_bases, &mut live_descs, &mut pending_descs);
                }
                let slots: Vec<u32> = live_bound_slots
                    .iter()
                    .filter_map(|&(opt_v, slot)| {
                        (opt_v.is_none() || opt_v == table.view).then_some(slot)
                    })
                    .collect();
                for slot in slots {
                    wake_witness_slot(&name, slot, &mut live, &mut queue);
                }
            }
            if let Some(&view) = view_by_sym.get(name.as_str()) {
                push_sym(absent_witness(view), &mut live, &mut queue);
                let rec = record_witness(view);
                if input.witnesses.contains_key(&rec) {
                    push_sym(rec, &mut live, &mut queue);
                }
                let unk = format!("vt.{view}.unknown");
                if input.witnesses.contains_key(&unk) {
                    push_sym(unk, &mut live, &mut queue);
                }
                if let Some(arms) = input.views.get(&view) {
                    for arm in arms {
                        let table_sym = arm.table.trim_start_matches('@');
                        if arm.is_view {
                            if live_witnesses_by_view.contains_key(&arm.id) {
                                push_sym(table_sym.to_string(), &mut live, &mut queue);
                            } else {
                                waiting_view_iface
                                    .entry(arm.id)
                                    .or_default()
                                    .push(table_sym.to_string());
                            }
                        } else {
                            match input.witnesses.get(table_sym).map(|t| t.receiver.inner()) {
                                Some(Ty::Class(c)) => {
                                    if classes.contains(c) {
                                        push_sym(table_sym.to_string(), &mut live, &mut queue);
                                    } else {
                                        waiting_view_class
                                            .entry(c.clone())
                                            .or_default()
                                            .push(table_sym.to_string());
                                    }
                                }
                                Some(Ty::Shape(s)) => {
                                    if live_shapes.contains(s) {
                                        push_sym(table_sym.to_string(), &mut live, &mut queue);
                                    } else {
                                        waiting_view_shape
                                            .entry(*s)
                                            .or_default()
                                            .push(table_sym.to_string());
                                    }
                                }
                                _ => push_sym(table_sym.to_string(), &mut live, &mut queue),
                            }
                        }
                    }
                }
            }
            if let Some(&pair) = recast_by_sym.get(name.as_str())
                && let Some((arms, fallback)) = input.recasts.get(&pair)
            {
                if !fallback.is_empty() && fallback != "*" {
                    push_sym(fallback.trim_start_matches('@').to_string(), &mut live, &mut queue);
                }
                for (src, dst) in arms {
                    let src_bare = src.trim_start_matches('@');
                    let dst_bare = dst.trim_start_matches('@');
                    if src_bare == dst_bare {
                        continue;
                    }
                    if live.contains(src_bare) {
                        push_sym(dst_bare.to_string(), &mut live, &mut queue);
                    } else {
                        waiting_recast_src
                            .entry(src_bare.to_string())
                            .or_default()
                            .push(dst_bare.to_string());
                    }
                }
            }
            if let Some(names) = input.extra.get(name.as_str()) {
                for n in names {
                    mark_callback(n, &mut callback_checked, &mut builtins);
                    push_sym(n.clone(), &mut live, &mut queue);
                }
            }
            continue;
        }
        if let Some(id) = pending_descs.pop() {
            if let Some(blks) = waiting_desc.remove(&id) {
                let class_ok = input.desc_classes.get(&id).is_none_or(|cls| {
                    classes.iter().any(|live_c| (input.derives)(live_c, cls))
                });
                if class_ok {
                    for (bi, b) in blks {
                        push_block(bi, b, &mut visited, &mut block_queue);
                    }
                } else if let Some(cls) = input.desc_classes.get(&id) {
                    waiting_class.entry(cls.clone()).or_default().extend(blks);
                }
            }
            if let Some(cls) = input.desc_classes.get(&id)
                && classes.iter().any(|live_c| (input.derives)(live_c, cls))
            {
                let woken_keys: Vec<String> = waiting_desc_class
                    .keys()
                    .filter(|k| (input.derives)(cls, k))
                    .cloned()
                    .collect();
                for k in woken_keys {
                    if let Some(blks) = waiting_desc_class.remove(&k) {
                        for (bi, b) in blks {
                            push_block(bi, b, &mut visited, &mut block_queue);
                        }
                    }
                }
            }
            continue;
        }
        if let Some(class) = pending_classes.pop() {
            if let Some(base) = crate::own::table::native_base(&class) {
                (input.collect_builtins)(&base, &mut builtins);
            }
            if let Some(tables) = waiting_view_class.remove(&class) {
                for t in tables {
                    push_sym(t, &mut live, &mut queue);
                }
            }
            let woken_elided: Vec<String> = waiting_elided_class
                .keys()
                .filter(|base| (input.derives)(&class, base))
                .cloned()
                .collect();
            for base in woken_elided {
                if let Some(pairs) = waiting_elided_class.remove(&base) {
                    for (dst, recast_sym) in pairs {
                        push_sym(dst, &mut live, &mut queue);
                        push_sym(recast_sym, &mut live, &mut queue);
                    }
                }
            }
            if let Some(blks) = waiting_exact_class.remove(&class) {
                for (bi, b) in blks {
                    push_block(bi, b, &mut visited, &mut block_queue);
                }
            }
            if boxed_class_bases.iter().any(|base| (input.derives)(&class, base))
                && let Some(&id) = input.desc_ids.get(&Ty::Class(class.clone()))
            {
                mark_desc_id(id, &mut live_descs, &mut pending_descs);
            }
            let woken_keys: Vec<String> = waiting_class
                .keys()
                .filter(|k| (input.derives)(&class, k))
                .cloned()
                .collect();
            for k in woken_keys {
                if let Some(blks) = waiting_class.remove(&k) {
                    for (bi, b) in blks {
                        push_block(bi, b, &mut visited, &mut block_queue);
                    }
                }
            }
            let woken_desc_keys: Vec<String> = waiting_desc_class
                .keys()
                .filter(|k| (input.derives)(&class, k) && desc_class_live(k, &live_descs, &classes))
                .cloned()
                .collect();
            for k in woken_desc_keys {
                if let Some(blks) = waiting_desc_class.remove(&k) {
                    for (bi, b) in blks {
                        push_block(bi, b, &mut visited, &mut block_queue);
                    }
                }
            }
            for (base, slot) in &vslots {
                if let Some(sym) = (input.dispatch)(&class, base, *slot) {
                    push_sym(sym.trim_start_matches('@').to_string(), &mut live, &mut queue);
                }
            }
            continue;
        }
        let Some((base, slot)) = pending_vslots.pop() else { break };
        for class in &classes {
            if let Some(sym) = (input.dispatch)(class, &base, slot) {
                push_sym(sym.trim_start_matches('@').to_string(), &mut live, &mut queue);
            }
        }
    }
    // Bodies with `requires_class` whose entry block was never reached are dead.
    for (bi, body) in bodies.iter().enumerate() {
        if body.requires_class.is_some() && !visited[bi].first().copied().unwrap_or(false) {
            live.remove(body.name.trim_start_matches('@'));
        }
    }
    // Record deferred pure statements and `Term::Call`s whose target global was
    // never read by any live body so `prune_dead_guards` deletes the exact same
    // set (even after unreachable pure callees are retained out of `bodies`).
    let mut dead_deferred_stmts: HashMap<String, HashSet<(BlockId, usize)>> = HashMap::default();
    for ((bi, b, i), g) in &deferred_stmts {
        if !live_globals.contains(g) {
            let name = bodies[*bi].name.trim_start_matches('@');
            if live.contains(name) {
                dead_deferred_stmts
                    .entry(name.to_string())
                    .or_default()
                    .insert((*b, *i));
            }
        }
    }
    let mut dead_deferred_terms: HashMap<String, HashSet<BlockId>> = HashMap::default();
    for ((bi, b), g) in &deferred_term_calls {
        if !live_globals.contains(g) {
            let name = bodies[*bi].name.trim_start_matches('@');
            if live.contains(name) {
                dead_deferred_terms
                    .entry(name.to_string())
                    .or_default()
                    .insert(*b);
            }
        }
    }
    Reached {
        bodies: live,
        classes,
        shapes: live_shapes,
        live_ifaces: live_witnesses_by_view.keys().copied().collect(),
        erased_views,
        erased_views_wildcard,
        globals: live_globals,
        builtins,
        descs: live_descs,
        bound_slots: live_bound_slots,
        dead_deferred_stmts,
        dead_deferred_terms,
    }
}

enum BlockGuard<'a> {
    Class(&'a str),
    ExactClass(&'a str),
    DescClass(&'a str),
    DescExact(&'a Ty),
}

/// If `cond` is a local whose last definition in `blk` is a guard test whose
/// truth can be decided from whole-program reachability, return that guard.
fn block_guard<'a>(blk: &'a Block, cond: &Operand) -> Option<BlockGuard<'a>> {
    let target = cond.local()?;
    for st in blk.stmts.iter().rev() {
        let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
        if *l != target {
            continue;
        }
        return match rv {
            RValue::IsInstance { class, .. } => Some(BlockGuard::Class(class.as_str())),
            RValue::DescIs { ask: DescAsk::Class(class), .. } => Some(BlockGuard::DescClass(class.as_str())),
            RValue::IsExactClass { class, .. } => Some(BlockGuard::ExactClass(class.as_str())),
            RValue::DescIs { ask: DescAsk::Exact(ty), .. } => Some(BlockGuard::DescExact(ty)),
            _ => None,
        };
    }
    None
}

fn place_global_reads(p: &Place, load: bool, out: &mut Vec<String>) {
    match p {
        Place::Global(g) if load => out.push(g.clone()),
        Place::Index { index, .. } => operand_global_reads(index, out),
        _ => {}
    }
}

fn operand_global_reads(o: &Operand, out: &mut Vec<String>) {
    if let Some(p) = o.place() {
        place_global_reads(p, true, out);
    }
}

fn callee_global_reads(c: &Callee, out: &mut Vec<String>) {
    match c {
        Callee::Lambda { closure: o, .. }
        | Callee::Virtual { recv: o, .. }
        | Callee::Bound { witness: o, .. }
        | Callee::Closure(o)
        | Callee::Foreign { ptr: o, .. } => operand_global_reads(o, out),
        Callee::Static(_) | Callee::Runtime(_) | Callee::Native(_) | Callee::Intrinsic(..) => {}
    }
}

fn rvalue_global_reads(rv: &RValue, out: &mut Vec<String>) {
    if let RValue::Load(p) = rv {
        place_global_reads(p, true, out);
        return;
    }
    let mut copy = rv.clone();
    rvalue_operands_mut(&mut copy, &mut |o| operand_global_reads(o, out));
}

/// Collect all module globals written and read by `body` (deduplicated, in
/// deterministic traversal order).
pub fn body_global_accesses(body: &Body) -> (HashSet<String>, Vec<String>) {
    let mut written: HashSet<String> = HashSet::default();
    let mut read: Vec<String> = Vec::new();
    let mut read_seen: HashSet<String> = HashSet::default();
    let mut push_reads = |list: Vec<String>| {
        for g in list {
            if read_seen.insert(g.clone()) {
                read.push(g);
            }
        }
    };
    for blk in &body.blocks {
        for st in &blk.stmts {
            let mut greads = Vec::new();
            match &st.kind {
                StmtKind::Assign(p, rv) => {
                    if let Place::Global(g) = p {
                        written.insert(g.clone());
                    }
                    place_global_reads(p, false, &mut greads);
                    rvalue_global_reads(rv, &mut greads);
                }
                StmtKind::Eval(rv) => rvalue_global_reads(rv, &mut greads),
                StmtKind::Dup(o) | StmtKind::Drop(o) => operand_global_reads(o, &mut greads),
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
            }
            push_reads(greads);
        }
        let mut greads = Vec::new();
        match &blk.term {
            Term::Call { func, args, dest, .. } => {
                if let Some(Place::Global(g)) = dest {
                    written.insert(g.clone());
                }
                callee_global_reads(func, &mut greads);
                for a in args {
                    operand_global_reads(a, &mut greads);
                }
                if let Some(p) = dest {
                    place_global_reads(p, false, &mut greads);
                }
            }
            Term::Await { promise, dest, .. } => {
                if let Some(Place::Global(g)) = dest {
                    written.insert(g.clone());
                }
                operand_global_reads(promise, &mut greads);
                if let Some(p) = dest {
                    place_global_reads(p, false, &mut greads);
                }
            }
            Term::If { cond, .. } | Term::Switch { scrutinee: cond, .. } | Term::Throw { value: cond, .. } => {
                operand_global_reads(cond, &mut greads);
            }
            Term::Return(Some(o)) | Term::Yield { value: o, .. } => {
                operand_global_reads(o, &mut greads);
            }
            _ => {}
        }
        push_reads(greads);
    }
    (written, read)
}

/// Whether `scrutinee` is a local whose last definition in `blk` is
/// `RValue::DescId`, meaning its switch arms are indexed by `described_ids`.
fn block_is_desc_id(blk: &Block, scrutinee: &Operand) -> bool {
    let Some(target) = scrutinee.local() else { return false };
    for st in blk.stmts.iter().rev() {
        let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
        if *l != target {
            continue;
        }
        return matches!(rv, RValue::DescId(_));
    }
    false
}

/// Fold `IsInstance`, `DescIs(Class)` and `DescId` switch arms for classes no
/// live code can construct, prune their unreachable blocks, and delete pure
/// initialisers of globals no live code ever reads.
pub fn prune_dead_guards(
    bodies: &mut [Body],
    live: &Reached,
    desc_ids: &HashMap<Ty, i64>,
    desc_classes: &HashMap<i64, String>,
    derives: &dyn Fn(&str, &str) -> bool,
) {
    let class_live = |k: &str| live.classes.iter().any(|c| derives(c, k));
    let desc_class_live = |k: &str| {
        live.descs.iter().any(|id| {
            desc_classes.get(id).is_some_and(|cls| derives(cls, k) && class_live(cls))
        })
    };
    let desc_exact_live = |ty: &Ty| {
        desc_ids.get(ty).is_some_and(|id| {
            live.descs.contains(id) && desc_classes.get(id).is_none_or(|cls| class_live(cls))
        })
    };
    for body in bodies.iter_mut() {
        let mut folded_branch = false;
        let bare_name = body.name.trim_start_matches('@');
        let dead_stmts = live.dead_deferred_stmts.get(bare_name);
        let dead_terms = live.dead_deferred_terms.get(bare_name);
        for (b, blk) in body.blocks.iter_mut().enumerate() {
            let b = b as BlockId;
            if let Some(dead_stmts) = dead_stmts {
                let mut idx = 0usize;
                blk.stmts.retain(|_| {
                    let keep = !dead_stmts.contains(&(b, idx));
                    idx += 1;
                    keep
                });
            }
            // Drop void calls to pruned `lazy_init` / `requires_class` helpers.
            blk.stmts.retain(|st| {
                !matches!(
                    &st.kind,
                    StmtKind::Eval(RValue::Call { func: Callee::Static(cname), .. })
                        if !live.bodies.contains(cname.trim_start_matches('@'))
                )
            });
            if dead_terms.is_some_and(|dt| dt.contains(&b))
                && let Term::Call { ret, .. } = &blk.term
            {
                blk.term = Term::Goto(*ret);
                folded_branch = true;
                continue;
            }
            if let Term::Call { func: Callee::Static(cname), ret, dest: None, .. } = &blk.term
                && !live.bodies.contains(cname.trim_start_matches('@'))
            {
                blk.term = Term::Goto(*ret);
                folded_branch = true;
                continue;
            }
            let dead_guard = if let Term::If { cond, .. } = &blk.term {
                block_guard(blk, cond).is_some_and(|g| match g {
                    BlockGuard::Class(k) => !class_live(k),
                    BlockGuard::ExactClass(k) => !live.classes.contains(k),
                    BlockGuard::DescClass(k) => !desc_class_live(k),
                    BlockGuard::DescExact(ty) => !desc_exact_live(ty),
                })
            } else {
                false
            };
            let is_desc = matches!(&blk.term, Term::Switch { scrutinee, .. } if block_is_desc_id(blk, scrutinee));
            for st in &mut blk.stmts {
                if let StmtKind::Assign(_, rv) = &mut st.kind {
                    let dead = match rv {
                        RValue::IsInstance { class, .. } => !class_live(class),
                        RValue::DescIs { ask: DescAsk::Class(class), .. } => !desc_class_live(class),
                        RValue::IsExactClass { class, .. } => !live.classes.contains(class),
                        RValue::DescIs { ask: DescAsk::Exact(ty), .. } => !desc_exact_live(ty),
                        _ => false,
                    };
                    if dead {
                        *rv = RValue::Use(Operand::Const(Const::Bool(false)));
                    }
                }
            }
            if dead_guard
                && let Term::If { else_, .. } = blk.term
            {
                blk.term = Term::Goto(else_);
                folded_branch = true;
            } else if is_desc
                && let Term::Switch { arms, .. } = &mut blk.term
            {
                let before = arms.len();
                arms.retain(|(c, _)| {
                    !matches!(
                        c,
                        Const::Int(id)
                            if !live.descs.contains(id)
                                || desc_classes.get(id).is_some_and(|cls| !class_live(cls))
                    )
                });
                if arms.len() != before {
                    folded_branch = true;
                }
            }
        }
        if folded_branch {
            clear_unreachable(body);
        }
    }
}

/// What a program can reach: the bodies it can enter, the classes it can
/// build, the module globals live code reads, the builtins it can construct,
/// and the descriptor ids it can box.
pub struct Reached {
    pub bodies: HashSet<String>,
    pub classes: HashSet<String>,
    pub shapes: HashSet<u32>,
    pub live_ifaces: HashSet<u32>,
    pub erased_views: HashSet<u32>,
    pub erased_views_wildcard: bool,
    pub globals: HashSet<String>,
    pub builtins: HashSet<Ty>,
    pub descs: HashSet<i64>,
    pub bound_slots: HashSet<(Option<u32>, u32)>,
    pub dead_deferred_stmts: HashMap<String, HashSet<(BlockId, usize)>>,
    pub dead_deferred_terms: HashMap<String, HashSet<BlockId>>,
}

/// Compact surviving witness tables to dense live slots (`0..K-1`) per view.
///
/// Live all-null slots (and dead-block calls whose slot is not reachable) are
/// rewritten to `WitnessTable::ALWAYS_NULL_SLOT`.
pub fn compact_witness_slots<'a>(
    bodies: &mut [Body],
    witnesses: &mut std::collections::BTreeMap<String, WitnessTable>,
    bound_slots: &HashSet<(Option<u32>, u32)>,
    global_tys: &'a HashMap<String, Ty>,
    field_ty: &dyn Fn(&FieldOwner, u32) -> Option<&'a Ty>,
) {
    if witnesses.is_empty() && bound_slots.is_empty() {
        return;
    }
    if bound_slots.iter().any(|(v, _)| v.is_none()) {
        return;
    }
    if witnesses.values().any(|t| t.view.is_none()) {
        return;
    }
    let mut live_by_view: HashMap<u32, Vec<u32>> = HashMap::default();
    for &(opt_v, slot) in bound_slots {
        if slot == WitnessTable::ALWAYS_NULL_SLOT {
            continue;
        }
        if let Some(v) = opt_v {
            live_by_view.entry(v).or_default().push(slot);
        }
    }
    for slots in live_by_view.values_mut() {
        slots.sort_unstable();
        slots.dedup();
    }
    let mut has_non_null: HashSet<(u32, u32)> = HashSet::default();
    for table in witnesses.values() {
        let Some(view) = table.view else { continue };
        let Some(slots) = live_by_view.get(&view) else { continue };
        let n_entries = table.entries.len();
        for &old_slot in slots {
            let idx = old_slot as usize;
            let present = if idx < n_entries {
                table.entries.get(idx).is_some_and(Option::is_some)
            } else {
                table.properties.get(idx - n_entries).is_some_and(Option::is_some)
            };
            if present {
                has_non_null.insert((view, old_slot));
            }
        }
    }
    let mut dense_by_view: HashMap<u32, Vec<u32>> = HashMap::default();
    let mut remap: HashMap<(u32, u32), u32> = HashMap::default();
    for (&view, slots) in &live_by_view {
        let mut dense = Vec::new();
        for &old_slot in slots {
            if has_non_null.contains(&(view, old_slot)) {
                let new_slot = dense.len() as u32;
                dense.push(old_slot);
                remap.insert((view, old_slot), new_slot);
            } else {
                remap.insert((view, old_slot), WitnessTable::ALWAYS_NULL_SLOT);
            }
        }
        dense_by_view.insert(view, dense);
    }
    for table in witnesses.values_mut() {
        let Some(view) = table.view else { continue };
        let n_entries = table.entries.len();
        let new_entries = match dense_by_view.get(&view) {
            Some(dense) => dense
                .iter()
                .map(|&old_slot| {
                    let idx = old_slot as usize;
                    if idx < n_entries {
                        table.entries.get(idx).cloned().flatten()
                    } else {
                        table.properties.get(idx - n_entries).cloned().flatten()
                    }
                })
                .collect(),
            None => Vec::new(),
        };
        table.entries = new_entries;
        table.properties.clear();
    }
    let _ = (global_tys, field_ty);
    for body in bodies.iter_mut() {
        let remap_callee = |func: &mut Callee| {
            let Callee::Bound { view, slot, .. } = func else { return };
            if *slot == WitnessTable::ALWAYS_NULL_SLOT {
                return;
            }
            *slot = remap
                .get(&(*view, *slot))
                .copied()
                .unwrap_or(WitnessTable::ALWAYS_NULL_SLOT);
        };
        for blk in &mut body.blocks {
            for stmt in &mut blk.stmts {
                match &mut stmt.kind {
                    StmtKind::Assign(_, RValue::Call { func, .. })
                    | StmtKind::Eval(RValue::Call { func, .. }) => remap_callee(func),
                    _ => {}
                }
            }
            if let Term::Call { func, .. } = &mut blk.term {
                remap_callee(func);
            }
        }
    }
}

/// The classes one body allocates.
///
/// `New` is the whole of it: a vtable pointer is written where the object is
/// made and nowhere else, so a class no `New` names is one no value carries.
/// `IsInstance` reads those pointers and creates none, which is why a
/// comparison does not keep a class alive.
fn built_classes(body: &Body) -> Vec<String> {
    let mut out = Vec::new();
    for blk in &body.blocks {
        for s in &blk.stmts {
            let rv = match &s.kind {
                StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
                _ => continue,
            };
            if let RValue::New { class, .. } | RValue::NativeNew { class } = rv {
                out.push(class.clone());
            }
        }
    }
    out
}

fn place_names(p: &Place, out: &mut Vec<String>) {
    if let Place::Index { index, .. } = p {
        operand_names(index, out);
    }
}

fn operand_names(o: &Operand, out: &mut Vec<String>) {
    match o {
        Operand::Copy(p) | Operand::Move(p) => place_names(p, out),
        Operand::Const(c) => const_names(c, out),
    }
}

/// MIR helper bodies referenced through the emitter-generated
/// `@ts.shape_view_ops` dispatch table (`TsMapViewOps`).
pub const SHAPE_VIEW_OPS_HELPERS: [&str; 6] = [
    "ts.view_ops.get_str",
    "ts.view_ops.has_own_str",
    "ts.view_ops.has_in_str",
    "ts.view_ops.get_sym",
    "ts.view_ops.has_sym",
    "ts.view_ops.materialize",
];

fn const_names(c: &Const, out: &mut Vec<String>) {
    match c {
        Const::FnRef(n) => out.push(n.trim_start_matches('@').to_string()),
        Const::Global("ts.shape_view_ops") => {
            for name in SHAPE_VIEW_OPS_HELPERS {
                out.push(name.to_string());
            }
        }
        _ => {}
    }
}

fn callee_names(c: &Callee, out: &mut Vec<String>, vcalls: &mut Vec<(String, u32)>) {
    match c {
        Callee::Static(n) => out.push(n.trim_start_matches('@').to_string()),
        Callee::Lambda { func, closure } => {
            out.push(func.trim_start_matches('@').to_string());
            operand_names(closure, out);
        }
        Callee::Virtual { recv, class, slot } => {
            operand_names(recv, out);
            vcalls.push((class.clone(), *slot));
        }
        Callee::Bound { witness, .. } => operand_names(witness, out),
        Callee::Closure(o) => operand_names(o, out),
        // The address is a value like any other and the symbol behind it is
        // not this program's, so there is no body to name.
        Callee::Foreign { ptr, .. } => operand_names(ptr, out),
        Callee::Runtime(_) | Callee::Native(_) | Callee::Intrinsic(..) => {}
    }
}

fn rvalue_names(rv: &RValue, out: &mut Vec<String>, vcalls: &mut Vec<(String, u32)>) {
    match rv {
        RValue::Use(o) | RValue::Unary(_, o) | RValue::Cast { val: o, .. }
        | RValue::Len(o) | RValue::NewCell(o) | RValue::Box(o, _) | RValue::Unbox(o, _)
        | RValue::ToBits(o) | RValue::FromBits(o, _) | RValue::UnionIndex(o)
        | RValue::SumTag(o) | RValue::DescWord(o) | RValue::DescId(o)
        | RValue::IfaceIdentity(o) => operand_names(o, out),
        // The pool is emitted rather than called, so nothing here names a
        // body: the thunks are the emitter's own and reach the closure
        // through a slot rather than through a symbol this pass can see.
        RValue::FfiPool(_) => {}
        RValue::NapiFrom(x) => {
            operand_names(&x.0, out);
            operand_names(&x.3, out);
        }
        RValue::NapiInto(x) => operand_names(&x.0, out),
        RValue::NapiExports(_) => {}
        RValue::NapiNew(x) => {
            operand_names(&x.0, out);
            for a in &x.1 {
                operand_names(a, out);
            }
            operand_names(&x.2, out);
        }
        RValue::NapiCall(x) => {
            operand_names(&x.0, out);
            operand_names(&x.1, out);
            for a in &x.2 {
                operand_names(a, out);
            }
            operand_names(&x.3, out);
        }
        RValue::Binary(_, a, b) => {
            operand_names(a, out);
            operand_names(b, out);
        }
        // The constructor, whether the call is written here or emitted from
        // this node: a class the program never builds keeps neither.
        RValue::New { class, args, .. } => {
            out.push(format!("ts.{class}.ctor"));
            for a in args {
                operand_names(a, out);
            }
        }
        // The constructor is a call the builder writes beside it.
        RValue::NativeNew { .. } => {}
        RValue::Tuple { items, length, .. } => {
            operand_names(length, out);
            for item in items { operand_names(item, out); }
        }
        RValue::Array { items, .. } => {
            for i in items {
                operand_names(i, out);
            }
        }
        RValue::Object { fields, spread, .. } => {
            for f in fields {
                operand_names(f, out);
            }
            for (o, _) in spread {
                operand_names(o, out);
            }
        }
        RValue::Load(p) => place_names(p, out),
        // The lifted body, which nothing else names: a closure is the only
        // thing that reaches it.
        RValue::Closure { func, env, .. } => {
            out.push(func.trim_start_matches('@').to_string());
            for e in env {
                operand_names(e, out);
            }
        }
        RValue::Member { of, func, .. } => {
            out.push(func.trim_start_matches('@').to_string());
            operand_names(of, out);
        }
        RValue::IsInstance { value, .. }
        | RValue::IsExactClass { value, .. }
        | RValue::UnionTag { value, .. }
        | RValue::DescIs { value, .. } | RValue::SumGet { value, .. }
        | RValue::SumRetag { value, .. } => {
            operand_names(value, out);
        }
        RValue::IfaceNew { value, vtable, .. } => {
            operand_names(value, out);
            out.push(vtable.trim_start_matches('@').to_string());
        }
        RValue::ViewOf { value, view } => {
            operand_names(value, out);
            out.push(format!("ts.view.{view}"));
        }
        RValue::Recast { value, from, to } => {
            operand_names(value, out);
            out.push(format!("ts.recast.{from}.{to}"));
        }
        RValue::SumNew { value, .. } => operand_names(value, out),
        RValue::Call { func, args } => {
            callee_names(func, out, vcalls);
            for a in args {
                operand_names(a, out);
            }
        }
        RValue::ConcatN(parts) | RValue::AppendN(parts) | RValue::Integer { args: parts, .. } => {
            for p in parts {
                operand_names(p, out);
            }
        }
    }
}

/// Every block some terminator names as its unwind edge.
///
/// These are the landing pads: control arrives from the unwinder rather than
/// from a branch, so each one opens with a `landingpad` and LLVM requires that
/// nothing else jump to it.
///
/// Ordered, because `split_shared_pads` walks this to make a block per pad and
/// a `HashSet` walks in an order that varies per process: two pads in one body
/// were numbered either way round, so the same source compiled to two
/// different-looking modules. Same program both times, but nothing downstream
/// could be compared against a previous run.
pub fn pad_blocks(body: &Body) -> std::collections::BTreeSet<BlockId> {
    let mut out = std::collections::BTreeSet::new();
    for b in &body.blocks {
        match &b.term {
            Term::Call { unwind: Some(u), .. }
            | Term::Await { unwind: Some(u), .. }
            | Term::Throw { unwind: Some(u), .. } => {
                out.insert(*u);
            }
            _ => {}
        }
    }
    out
}

/// The pads a `throw` reaches by branching rather than by unwinding.
///
/// A throw whose handler is in this same frame has no use for the unwinder:
/// what the handler reads is `tsi_exc` and `tsi_exc_ops`, which the raise sets
/// before it starts looking, and the pad the `invoke` would have unwound into
/// is a block in this function that the throw can simply jump to. What that
/// skips is `_Unwind_RaiseException` and the `_Unwind_Find_FDE` search under
/// it, which is where 40% of a throw goes.
///
/// Only a pad that stops the exception. A `finally` with nothing catching
/// under it ends in a `resume`, and a `resume` needs the `_Unwind_Exception`
/// the raise allocated: the branch never made one, so the answer there has to
/// stay the raise. `pad_catches` is exactly that question and follows the same
/// chain of release blocks the unwinder would run.
pub fn fast_throw_pads(body: &Body) -> std::collections::BTreeSet<BlockId> {
    let mut out = std::collections::BTreeSet::new();
    for b in &body.blocks {
        let u = match &b.term {
            Term::Throw { unwind: Some(u), .. } => *u,
            // A helper whose only failure is a raise it performs as its last
            // act is the same question one rung down: `rt::CHECKED` is where a
            // helper says so, and `await` of a rejected promise is the one
            // that says it. The caller reads a flag and branches rather than
            // paying for a search through a frame that is not its own.
            Term::Call { func: Callee::Runtime(name), unwind: Some(u), .. }
                if crate::rt::checked_twin(name).is_some() =>
            {
                *u
            }
            _ => continue,
        };
        if pad_catches(body, u) {
            out.insert(u);
        }
    }
    out
}

/// Every block something reaches by an ordinary branch rather than by
/// unwinding.
pub fn plain_branch_targets(body: &Body) -> std::collections::BTreeSet<BlockId> {
    let mut out = std::collections::BTreeSet::new();
    for b in 0..body.blocks.len() as BlockId {
        match &body.blocks[b as usize].term {
            Term::Call { ret, .. } | Term::Await { ret, .. } | Term::Yield { ret, .. } => {
                out.insert(*ret);
            }
            Term::Throw { .. } => {}
            t => out.extend(t.successors()),
        }
    }
    out
}

/// Whether a pad stops the exception or only releases what the frame held.
///
/// The release pass interposes a block of its own on an unwind edge that has
/// something to drop, so the pad reached by the unwinder is often not the
/// block the builder marked. Following the chain of releases answers for the
/// pad that actually exists.
pub fn pad_catches(body: &Body, pad: BlockId) -> bool {
    let mut cur = pad;
    for _ in 0..=body.blocks.len() {
        let b = &body.blocks[cur as usize];
        if b.catches {
            return true;
        }
        if !b.stmts.iter().all(|s| matches!(s.kind, StmtKind::Drop(_))) {
            return false;
        }
        match b.term {
            Term::Goto(n) => cur = n,
            _ => return false,
        }
    }
    false
}

/// One field of a coroutine's heap frame.
///
/// The frame is a counted object like any other, so a slot has to say what it
/// holds and not only how wide it is: a frame that is dropped releases the
/// values it was holding across the `await` that parked it, and without the
/// type there is nothing to release them with.
#[derive(Debug, Clone)]
pub struct FrameSlot {
    pub ll: &'static str,
    pub ty: Ty,
    /// The slot holds a cell rather than the value, because the local it
    /// spills is a captured variable.
    pub cell: bool,
    /// The slot holds a closure's environment of this layout and keeps it:
    /// a generator's body first runs at its first `next()`, after the
    /// closure that made it may have been let go.
    pub env: Option<u32>,
}

/// The spawner and body pair an async function becomes.
#[derive(Debug, Clone)]
pub struct Coroutine {
    /// Layout index of the heap frame the spawner packs its arguments into.
    pub frame: u32,
    /// Types held in that frame, in parameter order.
    pub param_lls: Vec<&'static str>,
    /// Frame slot holding the resume index, assigned when the body is split
    /// into a state machine.
    pub state_slot: Option<u32>,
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
    /// The array this local names holds no null element and cannot come to,
    /// which makes an element load out of it `!nonnull` and the test `a[i]!`
    /// compiles to fold. Only `facts::apply_frozen_facts` sets it, and only for a
    /// module-level binding whose contents the whole program cannot change.
    pub nonnull_elems: bool,
    /// The frozen module-level binding whose array this local names, in a
    /// body that reads the binding once at entry. The emitter loads the
    /// payload pointer beside that read and every index through the local
    /// goes through it, rather than through a header that a call in the
    /// loop could have replaced as far as LLVM can tell. Only
    /// `facts::apply_frozen_facts` sets it, and only where `facts::hoist_stable_loads`
    /// put the read at entry.
    pub frozen_of: Option<String>,
    /// A `TypedArray` alias whose `len` and `data` header fields are cached in
    /// dedicated stack slots (`%ta.len.<id>`, `%ta.data.<id>`) on assignment
    /// and read from those slots by `RValue::Len`, `Place::Index`, and native
    /// `Slice` arguments. Set only by `facts::hoist_view_headers` across
    /// regions proven free of `Effect::ViewHeaders`.
    pub cached_view: bool,
    /// The local holds a heap cell: a variable a closure captured and something
    /// assigns to, so the frame and every closure share one location. `boxed`
    /// alone does not say this, because a slot a runtime helper handed back is
    /// boxed too and is an interior pointer rather than an allocation.
    pub cell: bool,
    /// Every read of it is volatile, so it stays a stack slot LLVM does not
    /// promote, while a store nothing can read before the next is still one
    /// LLVM may sink out of a loop: what a landing pad reads a double
    /// through, see `own::unwind::pin_handler_doubles`.
    pub pinned: bool,
    /// The flag saying whether this local owns what it holds, where some of
    /// its definitions are borrows of a parameter and others are values of
    /// its own: a release of it happens only where the flag is set, which
    /// is Rust's drop flag, and the borrowed definitions take no count.
    pub drop_flag: Option<LocalId>,
    /// The frame group this frame object dies with. A closure in one
    /// member's table may reach another member long after the last line that
    /// names it, so a read of any member is a read of all of them, and the
    /// whole group's fields are let go of together.
    pub group: Option<u32>,
    /// An allocation assigned to this local is made in the region the named
    /// local holds, rather than on the heap.
    pub region: Option<LocalId>,
    /// What that allocation holds is the region's alone, so freeing the
    /// region has nothing of it to release.
    pub closed: bool,
    /// A frame object the planner sealed something else on the promise of:
    /// a member holding it needs no release only while it stays in the frame.
    pub trusted: bool,
}

/// One slot of a captured environment.
///
/// `cell` says the slot holds a heap cell rather than the value: a captured
/// variable something assigns to is shared through one, so releasing the
/// environment has to let go of the cell and not of what it points at.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EnvSlot {
    pub ll: &'static str,
    pub ty: Ty,
    pub cell: bool,
}

/// Each environment layout's representative: the first with the same slots.
///
/// An environment is opaque past its slots, so two closures capturing the
/// same types are one layout as far as anything emitted is concerned: one
/// type, one alias set for each slot, one release, one traversal and one
/// number in the collector's table. Made one per closure, upm carried a
/// thousand releases and as many traversals for a few hundred layouts.
pub fn env_representatives(envs: &[Vec<EnvSlot>]) -> Vec<u32> {
    let mut first: HashMap<&[EnvSlot], u32> = HashMap::default();
    envs.iter().enumerate().map(|(i, slots)| *first.entry(slots.as_slice()).or_insert(i as u32)).collect()
}

/// Where a class constructor's environment holds the constructor it extends.
///
/// After the slot naming itself and ahead of what it captured, so
/// `ts_class_base` in `runtime/core.c` reads it off a class it cannot name.
pub const CLASS_BASE_SLOT: u32 = 1;

#[derive(Debug, Clone)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub term: Term,
    /// Where the terminator came from.
    pub span: Span,
    /// The block a `try` with a `catch` clause hands control to. It is what
    /// tells a landing pad reached along an unwind edge that it *stops* the
    /// exception rather than releasing what this frame held and letting it
    /// carry on, which is the difference between `catch ptr null` and
    /// `cleanup`. A `try` with only a `finally` is a cleanup: the exception
    /// passes through it.
    pub catches: bool,
    /// The block rarely runs, so a branch to it is weighted against it: the
    /// fallback beside a devirtualised call is one, and what the weight buys
    /// is a loop whose values stay in registers past the call it will not
    /// make.
    pub unlikely: bool,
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

/// The blocks a direct `throw` writes out rather than jumping to.
///
/// The pad itself, and then the empty blocks it jumps through, up to and
/// including the first one that does anything. That last one is the handler,
/// and it is the one that has to be written out: it reads the current
/// exception, and the point of the copy is that the value and the operations
/// the throw just stored are constants where it stands.
///
/// It stops there rather than following further, which bounds the copy to one
/// block per throw site however long the `catch` body is: everything after it
/// is shared, both ways in branching to the same place.
pub fn fast_chain(b: &Body, pad: BlockId) -> Vec<BlockId> {
    let mut chain = vec![pad];
    let mut cur = pad;
    while b.blocks[cur as usize].stmts.is_empty() {
        match &b.blocks[cur as usize].term {
            Term::Goto(next) if !chain.contains(next) => {
                chain.push(*next);
                cur = *next;
            }
            _ => break,
        }
    }
    chain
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

/// Ordered so that a union's members have one canonical order and two
/// spellings of the same union intern as one type.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FieldOwner {
    Class(String),
    Shape(u32),
    Tuple(u32),
    /// A closure's captured environment, by layout index.
    Env(u32),
    /// A function's code, captured environment, environment release, canonical
    /// identity and own-property table. One runtime layout serves every
    /// environment; its traced environment carries its own layout number.
    Closure,
    /// An async function's argument frame, by layout index.
    Frame(u32),
    /// A discriminated union, by union index. It has no fields of its own: the
    /// release it names dispatches on the tag the object carries and runs the
    /// member's.
    Union(u32),
    /// A sum, by sum index. One eight-byte cell holding one member, and the
    /// release switches on the member's type id to decide what is inside
    /// before handing the cell back.
    Sum(u32),
    /// `unknown`, whose release switches over the six shapes it may hold. Its
    /// own owner rather than a `Sum` because its member list is a constant
    /// rather than an entry in `Analysis::sums`.
    Unknown,
    /// A captured variable something assigns to: eight bytes of its own
    /// holding one value of the type, shared by the frame and the closures
    /// that captured it. A layout for the collector, which walks one where a
    /// cycle can pass through what it holds.
    Cell(crate::ty::Ty),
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
    /// Promise storage must distinguish types even when their ownership
    /// operations are identical, such as numbers and booleans.
    ValueOps(Ty),
    /// The address of the function that structured-clones a value of this
    /// type, which the emitter writes for the same reason it writes a release:
    /// the walk is the layout's fields and their types, and it is the only
    /// side that knows them.
    CloneOf(Ty),
    /// The address of the function that hands a value of this type and
    /// everything under it to the threads, which the emitter writes for the
    /// same reason it writes the clone beside it.
    ShareOf(Ty),
    /// The address of the walk `publish` runs over a value of this type,
    /// marking every object under it immortal and immutable.
    PublishOf(Ty),
    /// The table a container names for its slots.
    ///
    /// Separate from `ElemOps` because a container has a question nothing else
    /// asks: an `unknown` holding an array knows only that it is one, so the
    /// array itself has to say what its slots mean. An element type that owns
    /// nothing still gets a table for that, carrying neither `dup` nor `drop`,
    /// rather than omitting the table as `ElemOps` does.
    AnyOps(Ty),
    /// Where a `bigint` literal's value is kept, by the index of the string
    /// its digits interned to.
    ///
    /// Literal and folded values share this storage. The slot makes parsing
    /// happen once per program instead of once per evaluation in a loop.
    BigIntSlot(u32),
    /// Where a formatter built from constants is kept, by the index of the
    /// string its locale and skeleton interned to.
    ///
    /// The same idea as `BigIntSlot` one line up and for the same reason. A
    /// `new Intl.NumberFormat("de-DE")` in a loop was an ICU open and close on
    /// every iteration, which is 6.9 microseconds against 0.2 to format with
    /// the result; the slot makes "built once" true for the program rather
    /// than for the expression. Two call sites written the same way share it,
    /// interning having already made the key one string.
    ///
    /// Only a locale the compiler can see is cached. A tag read out of a
    /// request header passes no slot and is opened per call.
    IntlSlot(u32),
    /// The size of a coroutine frame. Not a number when the spawner is built:
    /// the frame grows a slot per local that turns out to live across an
    /// `await`, and that is only known once `coro.rs` has split the body.
    FrameSize(u32),
}

/// What a described box is being asked about.
///
/// Both questions are the same switch over the id the box carries, and both
/// are settled where the program's set of boxed types is known, which is the
/// emitter.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum DescAsk {
    Exact(crate::ty::Ty),
    ArrayBufferView,
    /// `x instanceof C`, which a subclass of `C` also answers.
    Class(String),
    /// `x instanceof ArrayBuffer`, where the name is a builtin type rather
    /// than a class. There is no hierarchy under a builtin, so the arms are
    /// the one boxed type that is it.
    Builtin(crate::ty::Ty),
    /// The word `typeof` would give, for the fused comparison.
    Word(&'static str),
}

impl DescAsk {
    /// Brand tests ignore the entry union carried by FormData's static type.
    /// Canonicalizing here also gives descriptor helpers one identity.
    pub fn builtin(ty: Ty) -> Self {
        Self::Builtin(match ty { Ty::FormData(_) => Ty::FormData(0), other => other })
    }
}

/// Whether constructing a closure creates a new JavaScript function identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClosureKind {
    Fresh,
    Static,
    /// A calling-convention adapter preserves the identity captured in slot zero.
    Adapter,
    /// A fresh class constructor. Environment slot zero points back to this
    /// closure without owning it; instances retain the constructor instead.
    Class,
    /// The first function of a family: functions declared in one body that
    /// name one another share one environment, which this allocates. See
    /// `RValue::Member`.
    Founder,
}

/// The words a family's environment starts with, ahead of what it captured:
/// its own release, one slot a member, and the mark that ends them.
///
/// A member's slot holds the closure that member is while one exists, without
/// owning it, so two reads of one function are one object and the environment
/// holds no reference back to the closures that hold it. `runtime/core.c` is
/// the other reader of this layout.
pub const FAMILY_HEAD: u32 = 1;

#[derive(Debug, Clone)]
pub struct IntegerExpr {
    pub width: u32,
    pub op: IntegerOp,
}

#[derive(Debug, Clone)]
pub enum IntegerOp {
    Words { low: usize, high: Option<usize> },
    Binary(BinOp, Box<IntegerExpr>, Box<IntegerExpr>),
    UnsignedDivision { remainder: bool, dividend: Box<IntegerExpr>, divisor: Box<IntegerExpr> },
    WordDivision { signed: bool, remainder: bool, dividend: Box<IntegerExpr>, divisor: Box<IntegerExpr> },
    Unary { negate: bool, value: Box<IntegerExpr> },
    Shift { right: i64, value: Box<IntegerExpr> },
    ArithmeticShift { right: u32, value: Box<IntegerExpr> },
    DynamicShift { right: bool, value: Box<IntegerExpr>, count: Box<IntegerExpr> },
    Truncate(Box<IntegerExpr>),
}

/// Which fields of a layout a literal wrote, a bit a field in words of
/// thirty-two, as many as the layout has fields for.
///
/// A literal written by the compiler for a value it built whole says `all`,
/// which is every bit of every word and saves each of those sites knowing how
/// wide the layout is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Presence {
    all: bool,
    words: Vec<u32>,
    /// Which of its layout's property orders the value was made in, for a
    /// layout values were made in more than one order of.
    pub order: u32,
    /// How an `ordered` layout's list of its properties is written, for a
    /// literal whose entries decide it; `None` lists them in the layout's own
    /// order, each where the object has it.
    pub log: Option<Vec<LogStep>>,
}

/// One entry of a literal, as it adds to the order an `ordered` layout keeps.
///
/// Whatever an entry reads at run time is a word in the literal's `spread`,
/// named by its index there, because the object it came from may already be
/// released by the time this one is made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogStep {
    /// A property the literal writes, by its field.
    Key(u32),
    /// A property a spread hands over where the source has it: bit `bit` of
    /// the word `spread[word]`.
    Carried { word: u32, bit: u32, field: u32 },
    /// Another object's list, as the words `spread[first..first + words]`,
    /// each entry renamed by `map`: the source's field is the index, this
    /// layout's entry is the byte, and nought is a property this layout has
    /// not got.
    Log { first: u32, words: u32, map: Vec<u8> },
}

impl Presence {
    pub fn all() -> Self {
        Presence { all: true, words: Vec::new(), order: 0, log: None }
    }

    pub fn set(&mut self, index: usize) {
        let at = index / 32;
        if self.words.len() <= at {
            self.words.resize(at + 1, 0);
        }
        self.words[at] |= 1u32 << (index % 32);
    }

    /// The word holding fields `32 * at` onwards.
    pub fn word(&self, at: usize) -> u32 {
        if self.all { u32::MAX } else { self.words.get(at).copied().unwrap_or(0) }
    }
}

/// A mask over a layout's first thirty-two fields, which is the whole of most
/// layouts. Every bit set is `all`, so a site that wrote `u32::MAX` for "each
/// field I built" says the same of a wider layout.
impl From<u32> for Presence {
    fn from(mask: u32) -> Self {
        if mask == u32::MAX { Presence::all() } else { Presence { all: false, words: vec![mask], order: 0, log: None } }
    }
}

impl std::fmt::Display for Presence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.all {
            f.write_str("all")?;
        } else {
            let words: Vec<String> = self.words.iter().map(|w| format!("{w:#x}")).collect();
            f.write_str(&words.join(":"))?;
        }
        if self.order != 0 {
            write!(f, "@{}", self.order)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub enum RValue {
    Use(Operand),
    Binary(BinOp, Operand, Operand),
    Integer { expr: Box<IntegerExpr>, args: Vec<Operand>, signed: bool },
    Unary(UnOp, Operand),
    /// A cast between machine representations of `number`.
    Cast { op: CastOp, val: Operand },
    /// `new C(args)`. `on_stack` is set when escape analysis proved the object
    /// does not outlive the frame, in which case there is nothing to release.
    /// Allocating an instance. `ctor` is false where the builder emits the
    /// constructor call itself, which it does so the call can carry an unwind
    /// edge: a constructor runs the program's own code and can throw, and a
    /// `new` inside a `try` has to be caught by it.
    New { class: String, args: Vec<Operand>, on_stack: bool, ctor: bool },
    /// An instance of a program's class over a runtime value, `class X
    /// extends EventTarget`: the runtime's value made blank, and a block of
    /// the class's own layout allocated and handed to it. The value is the
    /// instance, owned, and the constructor runs on it afterwards as it runs
    /// on any object; `super(...)` is what fills the value in.
    NativeNew { class: String },
    /// An array literal or a `new Array`-shaped construction. `on_stack` is
    /// the rest array packed for a call whose callee keeps it in no way and
    /// never resizes it, which escape analysis proved: the header and the
    /// payload are then the caller's frame, and its count reads as
    /// persistent so nothing counts or frees it.
    Array { elem: Ty, elem_repr: Repr, items: Vec<Operand>, on_stack: bool },
    Object {
        shape: u32,
        fields: Vec<Operand>,
        /// The storage for a call's answer that escape analysis kept in the
        /// caller's frame, filled by the callee: an `alloca` with a count
        /// that reads as persistent, exactly as `New` places one.
        on_stack: bool,
        /// Which fields this literal wrote, one bit each, for a layout that
        /// records that. `infer::tracks_presence` says which layouts do and
        /// why; one that does not never reads this.
        present: Presence,
        /// Spread sources whose own presence decides some of these bits, as
        /// one of that source's presence words and the pairs it carried over:
        /// the bit within that word, and the field of ours it decides.
        /// `{ ...opts, y: 2 }` is present in `y` outright and in whatever
        /// `opts` was present in.
        ///
        /// The word rather than the object, because the object's last read is
        /// the spread and the release pass puts its drop between there and
        /// here: reading it at construction time read freed memory.
        spread: Vec<(Operand, Vec<(u32, u32)>)>,
    },
    /// `on_stack` is a rest the callee neither keeps nor resizes, packed in
    /// the caller's frame as a frame array is.
    Tuple { shape: u32, items: Vec<Operand>, length: Operand, on_stack: bool },
    /// Reading a field, an index, or a length.
    Load(Place),
    Len(Operand),
    /// Allocating a closure: the environment plus the code pointer.
    Closure { func: String, env: Vec<Operand>, env_shape: u32, kind: ClosureKind, function_kind: crate::ty::FunctionKind },
    /// A function of a family as a value: the closure its slot in the
    /// family's environment already holds, or a new one over that environment
    /// where none is live.
    ///
    /// `of` is borrowed. It is the environment itself inside a member's body,
    /// and a member's closure, whose environment is read out of it, where
    /// `through` is set: the frame that declared the family holds no
    /// environment of its own, only the closures.
    Member {
        of: Operand,
        through: bool,
        slot: u32,
        env_shape: u32,
        func: String,
        function_kind: crate::ty::FunctionKind,
    },
    /// A cell for a captured, assigned variable.
    NewCell(Operand),
    /// Widening a number or a boolean into `T | null`. There is no spare bit
    /// pattern in a double, so the value goes on the heap and the option is the
    /// pointer to it.
    ///
    /// The type says what is in the eight bytes, because a `number` and a
    /// `boolean` are not the same width in a register and both are boxed the
    /// same way. A `number` always goes in as its double form, so that boxing
    /// and unboxing agree however the source was represented.
    Box(Operand, Ty),
    /// Reading a boxed option back, as the type that went in. Only valid where
    /// the null case has already been excluded.
    Unbox(Operand, Ty),
    /// The pool of C-ABI thunks for one signature, as a pointer to its
    /// descriptor.
    ///
    /// A C callback is one word and a closure here is two, so something has to
    /// carry the second. Where the C API has a `void *` of its own there is
    /// nowhere better to put it and `node:sqlite` does exactly that; where it
    /// has none, which is every `registerCallback`, the only place left is the
    /// thunk's own identity. So the emitter writes a fixed set of them per
    /// signature, each knowing its own index, and registering takes the next
    /// free one. libffi builds one at run time instead and needs memory that
    /// is both writable and executable to do it.
    FfiPool(Arc<crate::ty::ForeignSig>),
    /// A handle from a Node-API addon, as the type the declaration gave it.
    ///
    /// The conversion is a walk over that type and is written by `emit`, the
    /// same walk a wrapper's answer takes: the handle, the type, how it is
    /// held, and the scope to close if it throws.
    NapiFrom(Box<(Operand, crate::ty::Ty, crate::ty::Repr, Operand)>),
    /// The other direction: a value of this compiler's, as a handle in the
    /// open scope. The conversion is the same walk a wrapper's arguments take.
    NapiInto(Box<(Operand, crate::ty::Ty, crate::ty::Repr)>),
    /// A call through a handle, with a receiver and the arguments already
    /// converted. `emit` writes the argument vector, which is an `alloca` and
    /// so cannot be a runtime helper's variadic list.
    NapiCall(Box<(Operand, Operand, Vec<Operand>, Operand)>),
    /// `new C(...)` through a class value, which is the same argument vector
    /// with the constructor protocol around it.
    NapiNew(Box<(Operand, Vec<Operand>, Operand)>),
    /// The exports object of one addon, which is a global the emitter wrote
    /// and nothing else in the MIR can name.
    NapiExports(u32),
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
    /// Exact dynamic class identity check (`obj->vtable == @vt.<class>`), used
    /// by `x.constructor` dispatch so a constructed subclass does not keep its
    /// unconstructed base class's constructor alive.
    IsExactClass { value: Operand, base: String, class: String },
    /// The discriminant of a discriminated union, as the string it holds.
    ///
    /// Which member a union holds lives in the `kind` word of the header, next
    /// to the count, so this is a load and an index into a constant table of
    /// the literals. The members are laid out separately and the discriminant
    /// has no shared offset, which is why this does not read a field.
    UnionTag { value: Operand, union: u32 },
    /// Which layout a discriminated union holds, as the number its header
    /// carries. `UnionTag` is the same load with the literal looked up after
    /// it; this is what a test wants, a comparison against a constant being
    /// what `"a" in x` and a `switch` over the tag both come down to.
    UnionIndex(Operand),
    /// Wrapping a value as a member of a sum.
    ///
    /// A sum is a pointer whose low three bits say which member it holds, so a
    /// member that is itself a pointer needs nothing allocated: the value is
    /// that pointer with the tag in it. Only a `number` keeps a cell, because
    /// it needs all sixty-four bits.
    /// A value of a type none of `unknown`'s other members name goes in a box
    /// of sixteen bytes instead, and `desc` is the type that box records. The
    /// number standing for it is the emitter's, which is where the whole
    /// program's set of them is known. `on_stack` puts that box in the
    /// frame, which the planner does where nothing outlives it.
    SumNew { tag: u8, slot: crate::ty::SumSlot, value: Operand, desc: Option<Ty>, on_stack: bool },
    /// Which member a sum holds, as an `i64` a test can compare.
    SumTag(Operand),
    /// Whether a tagged value is a described box holding a type that answers
    /// this question, which is the whole of `x instanceof C` and of the
    /// described half of `typeof x === "function"` for an `unknown`.
    ///
    /// The tag test and the identity test are one `RValue` because the second
    /// is only meaningful after the first: reading the id word out of a value
    /// under any other tag would read a string's length or a number's bits.
    ///
    /// The tag travels with the question because it is the containing type's
    /// and not the program's: `unknown` numbers its box 6 and the `object`
    /// beside it numbers the same box 3, both being `sum_slots` counting the
    /// members it was given. A single test baked with one of the two answered
    /// `false` for every value of the other, which is a divergence rather than
    /// a refusal.
    DescIs { value: Operand, ask: DescAsk, tag: u8 },
    /// The word `typeof` answers for what a described box holds.
    DescWord(Operand),
    /// Which type a described box records, as the `i64` the emitter handed
    /// out. Only valid where the tag has already said it is one.
    DescId(Operand),
    /// A witness over a value, as the pair `{ value, table }` behind a
    /// pointer (or the bare `TS_OBJ_PLAIN` pointer directly when `unwrapped`).
    /// The table is a module constant naming that value's type's methods bound
    /// to it, and the release for what it carries.
    IfaceNew { value: Operand, vtable: String, on_stack: bool, unwrapped: bool },
    /// The witness of a value through a view, chosen by the layout number
    /// in the value's header: what a method's `this` is, the object it was
    /// called on being any layout that has the members. `ts.view.<shape>`
    /// in the emitter is the switch, over every layout the builder found
    /// to satisfy the view, and it stops the program on one that does not.
    ViewOf { value: Operand, view: u32 },
    /// A witness of view `from` read as view `to`: the object it stands over
    /// with that object's own table for `to`, where the object is a layout,
    /// and the witness itself under a table reading through it otherwise.
    /// `ts.recast.<from>.<to>` in the emitter is the choice, over the tables
    /// `from` has; a view read as a wider one sees what the object holds
    /// rather than only what the narrower view named.
    Recast { value: Operand, from: u32, to: u32 },
    /// The receiver's canonical identity, including closure adapters or
    /// nested views. Reading it is what makes `sink === process.stdout` the comparison it
    /// looks like, TypeScript's coercion being nothing at run time.
    IfaceIdentity(Operand),
    /// The member out of the word, read as the type a tag test has proved it
    /// is. Only valid where that test has already happened.
    SumGet { value: Operand, ty: Ty, slot: crate::ty::SumSlot },
    /// The same value under another sum's tags, which is what assigning one to
    /// another is: the member is the same and only the number naming it
    /// differs.
    SumRetag { value: Operand, arms: Vec<(u8, u8)> },
    /// A call that cannot throw, so it does not need to end its block. Most
    /// runtime helpers are in this class; anything that can unwind is a
    /// `Term::Call` instead, because a release has to be able to run on the
    /// path where it does.
    Call { func: Callee, args: Vec<Operand> },
    /// The pieces of one concatenation, which a template literal and an
    /// `a + b + c` chain both are. Folding them pairwise builds a string per
    /// operator that nothing reads, so they go over in one call through a
    /// stack array. The operands are borrowed, exactly as `Concat`'s are, and
    /// the string that comes back belongs to the caller.
    ConcatN(Vec<Operand>),
    /// `acc = acc + x`, where the first operand is the local the result is
    /// stored back into. The runtime appends into the buffer rather than
    /// building a node over it; `text.c` carries why that is safe only when
    /// the compiler says so.
    AppendN(Vec<Operand>),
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
    /// A call through a witness's table, which is what a method on a
    /// structural type is. The value the witness carries goes in as the first
    /// argument, so the code behind the slot is the method already bound to
    /// it. See `Ty::Iface`.
    Bound { witness: Operand, view: u32, slot: u32 },
    /// A call through a closure whose function turned out to be known. The
    /// environment still comes out of the object, because the closure may have
    /// travelled through a local since it was built, but the call is direct and
    /// so the body can inline into the caller.
    Lambda { func: String, closure: Operand },
    /// A runtime helper. These never unwind unless marked, and never take
    /// ownership of their arguments.
    Runtime(&'static str),
    /// A static C/C++ symbol declared in a native package `.d.ts` (`ferrits:native`).
    /// Emits a direct LLVM `call @sym(...)` with full LTO inlining, escape/borrow
    /// precision, and per-symbol unwinding contracts.
    Native(Arc<crate::ty::NativeSig>),
    /// An LLVM intrinsic, with the type it returns. These fold for constant
    /// arguments and become one instruction otherwise.
    Intrinsic(String, &'static str),
    /// A C function through the address `dlsym` answered, with the signature
    /// the program wrote at `dlopen`.
    ///
    /// The signature travels on the callee rather than being read off the
    /// argument types, because `int32` and `float64` are both `number` here
    /// and the two are not the same instruction. That is the whole of what
    /// `node:ffi` costs: node builds this through libffi at every call and
    /// measures 15.19 ns against a C `dlsym` loop's 1.28.
    Foreign { ptr: Operand, sig: Arc<crate::ty::ForeignSig> },
}

#[derive(Debug, Clone)]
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
    /// Handing a value out of a generator and suspending until `next()` is
    /// called again. Like an `await` that always parks: there is no settled
    /// case to take, because nothing has been waited on.
    Yield { value: Operand, ret: BlockId },
    /// Leaving a coroutine body because an `await` parked it.
    ///
    /// Not a `Return`: a return from a coroutine settles the promise the task
    /// handed its caller, and a parked body has not finished. Everything it
    /// still holds is in the frame by this point.
    Park,
    /// `unwind` is the pad in this same function that takes it, where there is
    /// one. Control does reach that pad, so unlike everything else about a
    /// throw this is an ordinary edge and liveness follows it.
    Throw { value: Operand, unwind: Option<BlockId> },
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
            Term::Yield { ret, .. } => vec![*ret],
            Term::Throw { unwind: Some(u), .. } => vec![*u],
            Term::Return(_) | Term::Throw { .. } | Term::Resume | Term::Park
            | Term::Unreachable => Vec::new(),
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
        Ty::Indexed { object, .. } => rc_managed(object),
        // An addon's object is a `TsNapiObj`, which carries a count like
        // anything else the allocator hands out.
        Ty::Addon(_) => true,
        // One value per module, so the word is a constant and nothing owns it.
        Ty::Module(_) => false,
        // No value ever has it: the declaration it came from was refused and
        // the build stopped there. Answering false is what a type with no
        // values means, and the counting pass never sees one.
        Ty::Error => false,
        // A literal string type and a union of them are held exactly as a
        // `string` is, so they are counted the same way.
        Ty::Str
        | Ty::StrLit(_)
        | Ty::StrSet(_)
        // A witness owns the value it carries, and letting go of it is letting
        // go of that: see `emit::iface_drop_body`.
        | Ty::Iface(_)
        | Ty::Union(_)
        | Ty::Sum(_)
        | Ty::Unknown
        | Ty::Any
        // The box is sixteen bytes of the allocator's, holding the value it
        // describes, so letting go of it is letting go of that too.
        | Ty::Described
        // Its inner type is the array it is, and an array is counted.
        | Ty::ArrayMin(..)
        | Ty::OpenTuple(_)
        | Ty::Array(_)
        | Ty::TypedArray(_)
        // Counted before the runtime can count them, which is the staging
        // `own::table::runtime_counts` describes: the analysis reasons about every
        // counted type, so widening that predicate is the whole of what
        // building one of these later costs. None can be constructed yet.
        | Ty::ArrayBuffer
        | Ty::SharedArrayBuffer
        | Ty::DataView
        | Ty::BigInt
        | Ty::Symbol
        | Ty::UniqueSym(_)
        | Ty::Class(_)
        | Ty::Shape(_)
        | Ty::Fn(_)
        | Ty::Map(..)
        | Ty::Dict(_)
        | Ty::Set(_)
        | Ty::Promise(_)
        | Ty::Iter(_)
        | Ty::Gen(..)
        | Ty::AsyncGen(_)
        | Ty::Controller
        | Ty::Signal
        | Ty::Stats
        | Ty::BigIntStats
        | Ty::StatWatcher
        | Ty::FsWatcher
        | Ty::Dirent
        | Ty::Process
        | Ty::PerfEntry
        | Ty::IntervalHistogram
        | Ty::Dir
        | Ty::Date
        | Ty::Stdio
        | Ty::Console
        | Ty::Region
        | Ty::FileHandle
        | Ty::Socket
        | Ty::Listener
        | Ty::UdpSocket
        | Ty::DgramSocket
        | Ty::IncomingMessage
        | Ty::Server
        | Ty::Request
        | Ty::Response
        | Ty::Headers
        | Ty::RegExp
        | Ty::WasmMemory
        | Ty::Wasi
        | Ty::Readline
        | Ty::Hash
        | Ty::Hmac
        | Ty::Cipher
        | Ty::Decipher
        | Ty::CryptoKey
        | Ty::KeyObject
        | Ty::Zlib
        | Ty::StreamWrap
        | Ty::HttpParser
        | Ty::Database
        | Ty::Sql
        | Ty::SqlConn
        | Ty::Library
        | Ty::NativeHandle
        | Ty::Session
        | Ty::Statement(_)
        | Ty::PgStatement(_)
        | Ty::RowIter(_)
        | Ty::Http2Session
        | Ty::QuicEndpoint
        | Ty::QuicSession
        | Ty::SecureContext
        | Ty::MatchResult
        | Ty::TemplateStrings
        | Ty::Arguments
        | Ty::TextDecoder
        | Ty::TextEncoder
        | Ty::StringDecoder
        | Ty::AsyncLocalStorage(_)
        | Ty::AsyncResource
        | Ty::WebSocket
        | Ty::WsServer
        | Ty::Event
        | Ty::CustomEvent
        | Ty::EventTarget
        | Ty::MessageEvent
        | Ty::CloseEvent
        | Ty::ErrorEvent
        | Ty::JsValue
        | Ty::GpuValue
        | Ty::SkiaValue
        | Ty::AudioValue
        | Ty::MediaValue
        | Ty::Blob
        | Ty::File
        | Ty::Timeout
        | Ty::Immediate
        | Ty::Worker(..)
        | Ty::MessageChannel(..)
        | Ty::ParScope
        | Ty::MessagePort(..)
        | Ty::PortEvent(_)
        | Ty::ReadableStream(_)
        | Ty::StreamReader(_)
        | Ty::StreamController(_)
        | Ty::WritableStream(_)
        | Ty::StreamWriter(_)
        | Ty::WritableController
        | Ty::TransformStream(..)
        | Ty::TransformController(_)
        | Ty::TextDecoderStream
        | Ty::TextEncoderStream
        | Ty::Url
        | Ty::RawJson
        | Ty::FormData(_)
        | Ty::SearchParams
        | Ty::NumberFormat
        | Ty::ListFormat
        | Ty::DurationFormat
        | Ty::Locale
        | Ty::PluralRules
        | Ty::Collator
        | Ty::RelativeFormat
        | Ty::DisplayNames
        | Ty::DateTimeFormat
        | Ty::Segmenter(_)
        | Ty::Segments(_)
        | Ty::Group(_)
        | Ty::Tuple(_) => true,
        // `number | undefined` is a pointer to a boxed double, so it is
        // allocated even though a bare `number` is not.
        Ty::Opt(inner, _) => rc_managed(inner) || crate::ty::opt_boxed(inner),
        // Only a callback's declared return position in `src/api/` has this,
        // and a value never does: what a body answers is the value or the
        // promise, and it is counted as whichever it is.
        Ty::Awaitable(inner) => rc_managed(inner),
        // A pattern has no runtime object: it is the matcher emitted for it,
        // and a matcher is code rather than a value.
        Ty::Regex
        // An address `dlsym` handed over, which nothing here allocated and
        // nothing here frees: the library owns it and `dlclose` is what gives
        // it back.
        | Ty::Foreign(_)
        | Ty::Num
        // A set of numeric literal types is a `number` and is not counted
        // either: the values are the same eight bytes and the set is what the
        // checker knows about them.
        | Ty::NumSet(_)
        | Ty::Bool
        | Ty::BoolLit(_)
        | Ty::Void
        | Ty::Never
        | Ty::Null
        | Ty::Undef => false,
    }
}

// ------------------------------------------------------------ printing
//
// `ferrits --emit-mir` prints this. Reading the release placement is the only
// practical way to tell a correct insertion from a plausible one.

impl std::fmt::Display for Body {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "fn {}() -> {} {{", self.name, self.ret.0)?;
        for (i, l) in self.locals.iter().enumerate() {
            let n = l.name.clone().unwrap_or_else(|| format!("_{i}"));
            let role = if self.params.contains(&(i as LocalId)) { "arg" } else { "let" };
            let cell = if l.boxed { " cell" } else { "" };
            let region = match l.region {
                Some(r) if l.closed => format!(" in _{r} closed"),
                Some(r) => format!(" in _{r}"),
                None => String::new(),
            };
            let frame = match (l.on_stack, l.closed) {
                (true, true) => " frame closed",
                (true, false) => " frame",
                _ => "",
            };
            writeln!(f, "  {role} _{i}: {}{cell}{region}{frame}   // {n}", l.ty)?;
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
            Const::ValueOps(t) => write!(f, "@vops({t})"),
            Const::CloneOf(t) => write!(f, "@clone({t})"),
            Const::ShareOf(t) => write!(f, "@share({t})"),
            Const::PublishOf(t) => write!(f, "@publish({t})"),
            Const::AnyOps(t) => write!(f, "@anyops({t})"),
            Const::BigIntSlot(i) => write!(f, "@bigint#{i}"),
            Const::IntlSlot(i) => write!(f, "@intl#{i}"),
            Const::FrameSize(i) => write!(f, "sizeof(frame {i})"),
        }
    }
}

impl std::fmt::Display for RValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RValue::Use(o) => write!(f, "{o}"),
            RValue::FfiPool(sig) => write!(f, "ffi.pool({})", sig.symbol),
            RValue::NapiFrom(x) => write!(f, "napi.from({} as {})", x.0, x.1),
            RValue::NapiInto(x) => write!(f, "napi.into({} as {})", x.0, x.1),
            RValue::NapiCall(x) => write!(f, "napi.call({}, {} args)", x.0, x.2.len()),
            RValue::NapiNew(x) => write!(f, "napi.new({}, {} args)", x.0, x.1.len()),
            RValue::NapiExports(a) => write!(f, "napi.exports({a})"),
            RValue::Binary(op, a, b) => write!(f, "{a} {op:?} {b}"),
            RValue::Unary(op, a) => write!(f, "{op:?} {a}"),
            RValue::Cast { op, val } => write!(f, "{op:?}({val})"),
            RValue::New { class, args, on_stack, .. } => {
                let where_ = if *on_stack { "stack " } else { "" };
                write!(f, "{where_}new {class}({})", join(args))
            }
            RValue::NativeNew { class } => write!(f, "native new {class}"),
            RValue::Array { items, on_stack, .. } => {
                write!(f, "{}[{}]", if *on_stack { "frame " } else { "" }, join(items))
            }
            RValue::Object { shape, fields, present, on_stack, .. } => {
                let frame = if *on_stack { "frame " } else { "" };
                write!(f, "{frame}shape#{shape} {{{}}} present {present}", join(fields))
            }
            RValue::UnionTag { value, union } => write!(f, "tag#{union}({value})"),
            RValue::UnionIndex(value) => write!(f, "layout {value}"),
            RValue::SumNew { tag, value, desc: Some(d), on_stack, .. } => {
                let frame = if *on_stack { "frame " } else { "" };
                write!(f, "{frame}sum {tag} <- {value} : {d}")
            }
            RValue::SumNew { tag, value, .. } => write!(f, "sum {tag} <- {value}"),
            RValue::DescIs { value, ask, .. } => match ask {
                DescAsk::Class(c) => write!(f, "{value} describes {c}"),
                DescAsk::Exact(t) => write!(f, "{value} describes exactly {t}"),
                DescAsk::ArrayBufferView => write!(f, "{value} describes an ArrayBuffer view"),
                DescAsk::Builtin(t) => write!(f, "{value} describes a {t}"),
                DescAsk::Word(w) => write!(f, "{value} describes a {w}"),
            },
            RValue::DescWord(value) => write!(f, "typeof {value}"),
            RValue::DescId(value) => write!(f, "descid {value}"),
            RValue::SumTag(o) => write!(f, "sumtag {o}"),
            RValue::IfaceNew { value, vtable, on_stack, unwrapped } => {
                let frame = if *on_stack {
                    "frame "
                } else if *unwrapped {
                    "unwrapped "
                } else {
                    ""
                };
                write!(f, "{frame}witness {value} : {vtable}")
            }
            RValue::ViewOf { value, view } => write!(f, "view {value} as object#{view}"),
            RValue::Recast { value, from, to } => write!(f, "recast {value} from object#{from} to object#{to}"),
            RValue::IfaceIdentity(o) => write!(f, "witnessed {o}"),
            RValue::SumGet { value, ty, .. } => write!(f, "sumget {value} as {ty}"),
            RValue::SumRetag { value, .. } => write!(f, "retag {value}"),
            RValue::Tuple { items, on_stack, .. } => write!(f, "{}({})", if *on_stack { "frame " } else { "" }, join(items)),
            RValue::Load(p) => write!(f, "{p}"),
            RValue::Len(o) => write!(f, "len {o}"),
            RValue::Member { of, func, slot, .. } => write!(f, "member {func}[{slot}] of {of}"),
            RValue::IsInstance { value, class, .. } => write!(f, "{value} instanceof {class}"),
            RValue::IsExactClass { value, class, .. } => write!(f, "{value} exact {class}"),
            RValue::Closure { func, env, .. } => write!(f, "closure {func}[{}]", join(env)),
            RValue::NewCell(o) => write!(f, "cell {o}"),
            RValue::Box(o, t) => write!(f, "box {o} as {t}"),
            RValue::Unbox(o, t) => write!(f, "unbox {o} as {t}"),
            RValue::ToBits(o) => write!(f, "bits {o}"),
            RValue::FromBits(o, t) => write!(f, "{t}::from_bits({o})"),
            RValue::Call { func, args } => write!(f, "call {func:?}({})", join(args)),
            RValue::ConcatN(xs) => write!(f, "concat({})", join(xs)),
            RValue::Integer { expr, args, signed } => write!(f, "integer(signed={signed}, {expr:?}, {})", join(args)),
            RValue::AppendN(xs) => write!(f, "append({})", join(xs)),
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
            Term::Park => write!(f, "park"),
            Term::Yield { value, ret } => write!(f, "yield {value} -> bb{ret}"),
            Term::Throw { value, unwind: None } => write!(f, "throw {value}"),
            Term::Throw { value, unwind: Some(u) } => {
                write!(f, "throw {value} unwind bb{u}")
            }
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

impl RValue {
    /// A full tuple. Partial constructions carry their actual length explicitly.
    pub fn tuple(shape: u32, items: Vec<Operand>) -> Self {
        let length = Operand::Const(Const::Int(items.len() as i64));
        Self::Tuple { shape, items, length, on_stack: false }
    }
}

/// Every read of an `unknown[]`'s element made through the array.
///
/// An array of strings or numbers put in an `unknown` keeps its own slots,
/// and narrowed back to `unknown[]` it is the same array, so a slot of it
/// is not a tagged word. In a program where such an array can reach an
/// `unknown` (`Analysis::arrays_widened`), a load of an element of an
/// `unknown[]` becomes a call that asks the array what its slots hold and
/// answers the element as an `unknown`. The counting pass runs after this,
/// so the call's answer is owned where the load's was borrowed. A store and
/// a push can stop the program, so the builder makes those itself, where it
/// knows the handler (`Builder::widened_array`).
///
/// A load the builder made as a borrow of the array stops being one: the
/// element it answers is a reference of its own, which a borrow never
/// releases.
pub fn ask_widened_arrays(body: &mut Body) {
    let mut owned = Vec::new();
    let mut rewritten: Vec<(BlockId, usize, LocalId, Operand, LocalId)> = Vec::new();
    for b in 0..body.blocks.len() {
        for (si, stmt) in body.blocks[b].stmts.iter_mut().enumerate() {
            let StmtKind::Assign(to, RValue::Load(Place::Index { base, index })) = &stmt.kind else { continue };
            if !matches!(body.locals[*base as usize].ty.inner(), Ty::Array(e) if matches!(**e, Ty::Unknown | Ty::Any)) {
                continue;
            }
            let base_l = *base;
            let idx_op = (**index).clone();
            if let Place::Local(l) = to {
                owned.push(*l);
                rewritten.push((b as BlockId, si, base_l, idx_op.clone(), *l));
            }
            let arr_place = if body.locals.get(base_l as usize).is_some_and(|d| d.boxed) {
                Place::Cell(base_l)
            } else {
                Place::Local(base_l)
            };
            let call = RValue::Call {
                func: Callee::Runtime("ts_array_unknown_at"),
                args: vec![Operand::Copy(arr_place), idx_op],
            };
            let StmtKind::Assign(_, rv) = &mut stmt.kind else { unreachable!("matched above") };
            *rv = call;
        }
    }
    for l in owned {
        let local = &mut body.locals[l as usize];
        local.borrowed = false;
        local.borrows = None;
    }
    if !rewritten.is_empty() {
        elide_redundant_unknown_bounds(body, &rewritten);
    }
}

fn operand_local_id(op: &Operand) -> Option<LocalId> {
    match op {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => Some(*l),
        _ => None,
    }
}

fn same_index_operand(a: &Operand, b: &Operand) -> bool {
    match (a, b) {
        (
            Operand::Copy(Place::Local(x)) | Operand::Move(Place::Local(x)),
            Operand::Copy(Place::Local(y)) | Operand::Move(Place::Local(y)),
        ) => x == y,
        (Operand::Const(Const::Int(x)), Operand::Const(Const::Int(y))) => x == y,
        _ => false,
    }
}

fn is_provably_non_negative(body: &Body, op: &Operand) -> bool {
    let mut visiting = HashSet::default();
    is_provably_non_negative_inner(body, op, &mut visiting, 0)
}

fn is_provably_non_negative_inner(
    body: &Body,
    op: &Operand,
    visiting: &mut HashSet<LocalId>,
    depth: u32,
) -> bool {
    if depth > 4 {
        return false;
    }
    match op {
        Operand::Const(Const::Int(k)) => *k >= 0,
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            if !visiting.insert(*l) {
                return false;
            }
            let ok = (|| {
                let Some(decl) = body.locals.get(*l as usize) else {
                    return false;
                };
                if !decl.ty.is_num()
                    || decl.repr != Repr::Int
                    || decl.boxed
                    || decl.cell
                    || body.params.contains(l)
                {
                    return false;
                }
                let mut saw_def = false;
                let mut has_base = false;
                for blk in &body.blocks {
                    if terminator_writes(&blk.term) == Some(*l) {
                        return false;
                    }
                    for st in &blk.stmts {
                        let StmtKind::Assign(Place::Local(dst), rv) = &st.kind else {
                            continue;
                        };
                        if dst != l {
                            continue;
                        }
                        saw_def = true;
                        match rv {
                            RValue::Use(Operand::Const(Const::Int(k))) if *k >= 0 => {
                                has_base = true;
                            }
                            RValue::Use(
                                inner @ (Operand::Copy(Place::Local(src))
                                | Operand::Move(Place::Local(src))),
                            ) if src != l
                                && is_provably_non_negative_inner(body, inner, visiting, depth + 1) =>
                            {
                                has_base = true;
                            }
                            RValue::Load(Place::Local(src))
                                if src != l
                                    && is_provably_non_negative_inner(
                                        body,
                                        &Operand::Copy(Place::Local(*src)),
                                        visiting,
                                        depth + 1,
                                    ) =>
                            {
                                has_base = true;
                            }
                            RValue::Len(_)
                            | RValue::Call { func: Callee::Runtime("ts_array_view_len"), .. } => {
                                has_base = true;
                            }
                            RValue::Binary(BinOp::Add, a, b)
                                if (operand_local_id(a) == Some(*l)
                                    && matches!(b, Operand::Const(Const::Int(k)) if *k >= 0))
                                    || (operand_local_id(b) == Some(*l)
                                        && matches!(a, Operand::Const(Const::Int(k)) if *k >= 0)) =>
                            {
                                // Inductive non-negative step (`i = i + k`, `k >= 0`).
                            }
                            RValue::Binary(BinOp::BitAnd, a, b)
                                if matches!(a, Operand::Const(Const::Int(m)) if (0..=i64::from(i32::MAX)).contains(m))
                                    || matches!(b, Operand::Const(Const::Int(m)) if (0..=i64::from(i32::MAX)).contains(m)) =>
                            {
                                has_base = true;
                            }
                            _ => return false,
                        }
                    }
                }
                saw_def && has_base
            })();
            visiting.remove(l);
            ok
        }
        _ => false,
    }
}

fn stmt_is_pure_for_bounds(kind: &StmtKind, base: LocalId, idx_local: Option<LocalId>) -> bool {
    match kind {
        StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => true,
        StmtKind::Assign(Place::Local(dst), rv) => {
            if *dst == base || idx_local == Some(*dst) {
                return false;
            }
            match rv {
                RValue::Call { func: Callee::Intrinsic(..), .. } => true,
                RValue::Call { .. }
                | RValue::New { ctor: true, .. }
                | RValue::NapiFrom(_)
                | RValue::NapiInto(_)
                | RValue::NapiCall(_)
                | RValue::NapiNew(_)
                | RValue::NapiExports(_) => false,
                _ => true,
            }
        }
        _ => false,
    }
}

fn is_local_read_in_body(body: &Body, target: LocalId) -> bool {
    for blk in &body.blocks {
        for st in &blk.stmts {
            if statement_effects(&st.kind).0.contains(&target) {
                return true;
            }
        }
        if terminator_reads(&blk.term).contains(&target) {
            return true;
        }
        if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } = &blk.term {
            let reads_target = match p {
                Place::Field { base, .. } | Place::Cell(base) => *base == target,
                Place::Index { base, index } => *base == target || index.local() == Some(target),
                Place::Local(_) | Place::Global(_) => false,
            };
            if reads_target {
                return true;
            }
        }
    }
    false
}

/// Elides redundant `index < len(base)` (and, when `index` is provably
/// non-negative, the entire `0 <= index && index < len(base)`) outer bounds
/// checks immediately dominating a `ts_array_unknown_at` read whose OOB arm
/// simply yields `Const::Undef` and joins immediately after.
///
/// `ts_array_unknown_at` already checks `index < len(base)` and returns
/// `undefined` (`Const::Undef`) when out of bounds, while `ts_array_unknown_next`
/// only guards `position >= len`, so negative indices MUST remain guarded unless
/// `index >= 0` is statically proven.
fn elide_redundant_unknown_bounds(
    body: &mut Body,
    rewritten: &[(BlockId, usize, LocalId, Operand, LocalId)],
) {
    let preds = body.predecessors();
    // Single-definition compiler-generated temporary locals holding `RValue::Len(arr)`
    // (such as lengths hoisted to a loop preheader by `unswitch::hoist_invariant_lens`).
    let mut single_temp_len: HashMap<LocalId, Option<LocalId>> = HashMap::default();
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(l), rv) = &st.kind {
                let arr = match rv {
                    RValue::Len(op) => operand_local_id(op),
                    _ => None,
                };
                single_temp_len.entry(*l).and_modify(|e| *e = None).or_insert(arr);
            }
        }
        if let Some(w) = terminator_writes(&blk.term) {
            single_temp_len.insert(w, None);
        }
    }
    single_temp_len.retain(|&l, arr| {
        arr.is_some()
            && !body.params.contains(&l)
            && body.locals.get(l as usize).is_some_and(|d| d.is_temp && !d.boxed && !d.cell)
    });
    let mut folded_any = false;

    for &(have_bb, stmt_idx, base, ref index, out_l) in rewritten {
        if have_bb == ENTRY || body.blocks[have_bb as usize].catches {
            continue;
        }
        let Some(out_decl) = body.locals.get(out_l as usize) else {
            continue;
        };
        if !matches!(out_decl.ty, Ty::Unknown | Ty::Any) || out_decl.boxed || out_decl.cell {
            continue;
        }
        let Some(have_preds) = preds.get(&have_bb) else {
            continue;
        };
        if have_preds.len() != 1 {
            continue;
        }
        let pred_bb = have_preds[0];
        let Term::Goto(join_bb) = body.blocks[have_bb as usize].term else {
            continue;
        };
        let have_only_read = body.blocks[have_bb as usize]
            .stmts
            .iter()
            .enumerate()
            .all(|(i, st)| i == stmt_idx || matches!(st.kind, StmtKind::StorageLive(_) | StmtKind::StorageDead(_)));
        if !have_only_read {
            continue;
        }
        let Term::If { cond, then, else_ } = &body.blocks[pred_bb as usize].term else {
            continue;
        };
        if *then != have_bb {
            continue;
        }
        let missing_bb = *else_;
        let Some(cond_l) = operand_local_id(cond) else {
            continue;
        };
        if missing_bb == ENTRY
            || missing_bb == have_bb
            || body.blocks[missing_bb as usize].catches
            || preds.get(&missing_bb).is_none_or(|ps| ps.as_slice() != [pred_bb])
            || !matches!(body.blocks[missing_bb as usize].term, Term::Goto(j) if j == join_bb)
        {
            continue;
        }
        let mut undef_assigns = 0usize;
        let mut missing_ok = true;
        for st in &body.blocks[missing_bb as usize].stmts {
            match &st.kind {
                StmtKind::Assign(Place::Local(ml), RValue::Use(Operand::Const(Const::Undef)))
                    if *ml == out_l =>
                {
                    undef_assigns += 1;
                }
                StmtKind::StorageLive(ml) | StmtKind::StorageDead(ml) if *ml == out_l => {}
                _ => {
                    missing_ok = false;
                    break;
                }
            }
        }
        if !missing_ok || undef_assigns != 1 {
            continue;
        }

        // Map single-assignment locals inside `pred_bb` to their statement index.
        let mut local_def: HashMap<LocalId, Option<usize>> = HashMap::default();
        for (si, st) in body.blocks[pred_bb as usize].stmts.iter().enumerate() {
            if let StmtKind::Assign(Place::Local(l), _) = &st.kind {
                local_def.entry(*l).and_modify(|v| *v = None).or_insert(Some(si));
            }
        }
        let def_idx = |l: LocalId| -> Option<usize> { local_def.get(&l).copied().flatten() };
        let pred_stmts = &body.blocks[pred_bb as usize].stmts;

        let is_below = |l: LocalId| -> Option<usize> {
            let si = def_idx(l)?;
            let StmtKind::Assign(Place::Local(_), rv) = &pred_stmts[si].kind else {
                return None;
            };
            let ok = match rv {
                RValue::Binary(BinOp::Ge, lhs, Operand::Const(Const::Int(0))) => {
                    same_index_operand(lhs, index)
                }
                RValue::Binary(BinOp::Le, Operand::Const(Const::Int(0)), rhs) => {
                    same_index_operand(rhs, index)
                }
                _ => false,
            };
            ok.then_some(si)
        };
        let is_above = |l: LocalId| -> Option<(usize, Option<(LocalId, usize)>)> {
            let si = def_idx(l)?;
            let StmtKind::Assign(Place::Local(_), rv) = &pred_stmts[si].kind else {
                return None;
            };
            let len_l = match rv {
                RValue::Binary(BinOp::Lt, lhs, rhs) if same_index_operand(lhs, index) => {
                    operand_local_id(rhs)?
                }
                RValue::Binary(BinOp::Gt, lhs, rhs) if same_index_operand(rhs, index) => {
                    operand_local_id(lhs)?
                }
                _ => return None,
            };
            if let Some(len_si) = def_idx(len_l) {
                if len_si >= si {
                    return None;
                }
                let ok = match &pred_stmts[len_si].kind {
                    StmtKind::Assign(Place::Local(_), RValue::Len(arr_op)) => {
                        operand_local_id(arr_op) == Some(base)
                    }
                    StmtKind::Assign(Place::Local(_), RValue::Use(op)) => {
                        operand_local_id(op)
                            .is_some_and(|h| single_temp_len.get(&h).copied().flatten() == Some(base))
                    }
                    _ => false,
                };
                ok.then_some((si, Some((len_l, len_si))))
            } else if single_temp_len.get(&len_l).copied().flatten() == Some(base) {
                Some((si, None))
            } else {
                None
            }
        };
        type BoundsPair = (usize, LocalId, usize, LocalId, usize, Option<(LocalId, usize)>);
        let match_pair = |l: LocalId| -> Option<BoundsPair> {
            let pair_si = def_idx(l)?;
            let StmtKind::Assign(Place::Local(_), RValue::Binary(BinOp::BitAnd, a, b)) =
                &pred_stmts[pair_si].kind
            else {
                return None;
            };
            let (al, bl) = (operand_local_id(a)?, operand_local_id(b)?);
            for (cand_below, cand_above) in [(al, bl), (bl, al)] {
                if let (Some(below_si), Some((above_si, len_def))) =
                    (is_below(cand_below), is_above(cand_above))
                    && below_si < pair_si
                    && above_si < pair_si
                {
                    return Some((pair_si, cand_below, below_si, cand_above, above_si, len_def));
                }
            }
            None
        };

        enum BoundsMatch {
            Pair {
                cond_si: usize,
                below_l: LocalId,
                below_si: usize,
                above_l: LocalId,
                above_si: usize,
                len_def: Option<(LocalId, usize)>,
            },
            PairAndExtra {
                cond_si: usize,
                inner_l: LocalId,
                inner_si: usize,
                below_l: LocalId,
                below_si: usize,
                above_l: LocalId,
                above_si: usize,
                len_def: Option<(LocalId, usize)>,
                extra_op: Operand,
            },
            AboveOnly {
                above_si: usize,
                len_def: Option<(LocalId, usize)>,
            },
        }

        let matched = if let Some((cond_si, below_l, below_si, above_l, above_si, len_def)) =
            match_pair(cond_l)
        {
            Some(BoundsMatch::Pair { cond_si, below_l, below_si, above_l, above_si, len_def })
        } else if let Some(cond_si) = def_idx(cond_l)
            && let StmtKind::Assign(Place::Local(_), RValue::Binary(BinOp::BitAnd, a, b)) =
                &pred_stmts[cond_si].kind
        {
            let mut found = None;
            for (side, extra) in [(a, b), (b, a)] {
                if let Some(inner_l) = operand_local_id(side)
                    && let Some((inner_si, below_l, below_si, above_l, above_si, len_def)) =
                        match_pair(inner_l)
                    && inner_si < cond_si
                {
                    found = Some(BoundsMatch::PairAndExtra {
                        cond_si,
                        inner_l,
                        inner_si,
                        below_l,
                        below_si,
                        above_l,
                        above_si,
                        len_def,
                        extra_op: extra.clone(),
                    });
                    break;
                }
            }
            found
        } else if let Some((above_si, len_def)) = is_above(cond_l) {
            Some(BoundsMatch::AboveOnly { above_si, len_def })
        } else {
            None
        };
        let Some(matched) = matched else {
            continue;
        };

        let earliest_si = match &matched {
            BoundsMatch::Pair { below_si, above_si, len_def, .. }
            | BoundsMatch::PairAndExtra { below_si, above_si, len_def, .. } => {
                let mut e = (*below_si).min(*above_si);
                if let Some((_, lsi)) = len_def {
                    e = e.min(*lsi);
                }
                e
            }
            BoundsMatch::AboveOnly { above_si, len_def } => {
                len_def.map_or(*above_si, |(_, lsi)| (*above_si).min(lsi))
            }
        };
        let idx_local = operand_local_id(index);
        if !pred_stmts[earliest_si..]
            .iter()
            .all(|st| stmt_is_pure_for_bounds(&st.kind, base, idx_local))
        {
            continue;
        }

        let non_neg = is_provably_non_negative(body, index);
        let mut dead_candidates: Vec<(LocalId, usize)> = Vec::new();
        match matched {
            BoundsMatch::Pair { cond_si, below_l, below_si, above_l, above_si, len_def } => {
                if non_neg {
                    body.blocks[pred_bb as usize].term = Term::Goto(have_bb);
                    folded_any = true;
                    dead_candidates.extend([
                        (cond_l, cond_si),
                        (above_l, above_si),
                        (below_l, below_si),
                    ]);
                } else {
                    body.blocks[pred_bb as usize].term = Term::If {
                        cond: Operand::Copy(Place::Local(below_l)),
                        then: have_bb,
                        else_: missing_bb,
                    };
                    dead_candidates.extend([(cond_l, cond_si), (above_l, above_si)]);
                }
                if let Some(ld) = len_def {
                    dead_candidates.push(ld);
                }
            }
            BoundsMatch::PairAndExtra {
                cond_si,
                inner_l,
                inner_si,
                below_l,
                below_si,
                above_l,
                above_si,
                len_def,
                extra_op,
            } => {
                if non_neg {
                    body.blocks[pred_bb as usize].term = Term::If {
                        cond: extra_op,
                        then: have_bb,
                        else_: missing_bb,
                    };
                    dead_candidates.extend([
                        (cond_l, cond_si),
                        (inner_l, inner_si),
                        (above_l, above_si),
                        (below_l, below_si),
                    ]);
                } else {
                    // Only rewrite `cond_l` in place if it is solely consumed by `pred_bb.term`.
                    let mut other_reads = 0usize;
                    for (bi, blk) in body.blocks.iter().enumerate() {
                        for st in &blk.stmts {
                            other_reads += statement_effects(&st.kind)
                                .0
                                .into_iter()
                                .filter(|&r| r == cond_l)
                                .count();
                        }
                        if bi as BlockId != pred_bb {
                            other_reads += terminator_reads(&blk.term)
                                .into_iter()
                                .filter(|&r| r == cond_l)
                                .count();
                        }
                    }
                    if other_reads != 0 {
                        continue;
                    }
                    if let StmtKind::Assign(_, rv) = &mut body.blocks[pred_bb as usize].stmts[cond_si].kind {
                        *rv = RValue::Binary(
                            BinOp::BitAnd,
                            Operand::Copy(Place::Local(below_l)),
                            extra_op,
                        );
                    }
                    dead_candidates.extend([(inner_l, inner_si), (above_l, above_si)]);
                }
                if let Some(ld) = len_def {
                    dead_candidates.push(ld);
                }
            }
            BoundsMatch::AboveOnly { above_si, len_def } => {
                if !non_neg {
                    continue;
                }
                body.blocks[pred_bb as usize].term = Term::Goto(have_bb);
                folded_any = true;
                dead_candidates.push((cond_l, above_si));
                if let Some(ld) = len_def {
                    dead_candidates.push(ld);
                }
            }
        }

        // Remove dead temporaries in strictly descending statement order so earlier indices stay valid.
        dead_candidates.sort_unstable_by_key(|a| std::cmp::Reverse(a.1));
        dead_candidates.dedup_by_key(|x| x.1);
        for (cand_l, cand_si) in dead_candidates {
            if body.params.contains(&cand_l) {
                continue;
            }
            let Some(d) = body.locals.get(cand_l as usize) else {
                continue;
            };
            if d.boxed || d.cell {
                continue;
            }
            if !is_local_read_in_body(body, cand_l) {
                body.blocks[pred_bb as usize].stmts.remove(cand_si);
            }
        }
    }

    if folded_any {
        clear_unreachable(body);
    }
}

/// Routes operations on `Array<T>` through `ts_array_view_*` for any element
/// type `T` that crossed a live `TS_ARRAY_VIEW` boundary.
///
/// Normal `Array<T>` values hit a single-branch fast path, and unaffected
/// element types pay zero overhead.
pub fn ask_adapted_arrays(body: &mut Body, targets: &rustc_hash::FxHashSet<Ty>) {
    if targets.is_empty() {
        return;
    }
    let array_elem = |ty: &Ty| -> Option<Ty> {
        match ty.inner() {
            Ty::Array(e) => Some((**e).clone()),
            Ty::ArrayMin(arr, _) => match arr.inner() {
                Ty::Array(e) => Some((**e).clone()),
                _ => None,
            },
            Ty::OpenTuple(o) => match o.array.inner() {
                Ty::Array(e) => Some((**e).clone()),
                _ => None,
            },
            _ => None,
        }
    };
    // Locals with a single definition that directly constructs a fresh `TsArray`
    // (`RValue::Array` or `ts_array_new`, plus single-def non-cell copy/move
    // aliases of them) can never hold a `TS_ARRAY_VIEW` and keep direct inline
    // indexing/length/push operations.
    let mut def_count = vec![0u32; body.locals.len()];
    for &p in &body.params {
        if let Some(d) = def_count.get_mut(p as usize) {
            *d += 1;
        }
    }
    let mut fresh_array = vec![false; body.locals.len()];
    for block in &body.blocks {
        for stmt in &block.stmts {
            if let StmtKind::Assign(Place::Local(l), rv) = &stmt.kind
                && let Some(d) = def_count.get_mut(*l as usize)
            {
                *d += 1;
                if matches!(
                    rv,
                    RValue::Array { .. }
                        | RValue::Call { func: Callee::Runtime("ts_array_new"), .. }
                ) {
                    fresh_array[*l as usize] = true;
                }
            }
        }
        if let Some(l) = terminator_writes(&block.term)
            && let Some(d) = def_count.get_mut(l as usize)
        {
            *d += 1;
            if matches!(
                &block.term,
                Term::Call { func: Callee::Runtime("ts_array_new"), .. }
            ) {
                fresh_array[l as usize] = true;
            }
        }
    }
    loop {
        let mut changed = false;
        for block in &body.blocks {
            for stmt in &block.stmts {
                if let StmtKind::Assign(
                    Place::Local(d),
                    RValue::Use(
                        Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                    ),
                ) = &stmt.kind
                    && fresh_array.get(*src as usize).copied() == Some(true)
                    && def_count.get(*src as usize).copied() == Some(1)
                    && body.locals.get(*src as usize).is_some_and(|ld| !ld.cell && !ld.boxed)
                    && def_count.get(*d as usize).copied() == Some(1)
                    && body.locals.get(*d as usize).is_some_and(|ld| !ld.cell && !ld.boxed)
                    && let Some(slot) = fresh_array.get_mut(*d as usize)
                    && !*slot
                {
                    *slot = true;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    let non_view = |body: &Body, base: LocalId| -> bool {
        let i = base as usize;
        def_count.get(i).copied() == Some(1)
            && fresh_array.get(i).copied() == Some(true)
            && body.locals.get(i).is_some_and(|d| !d.cell && !d.boxed)
    };
    let is_adapted = |body: &Body, base: LocalId| -> Option<Ty> {
        if non_view(body, base) {
            return None;
        }
        let elem = array_elem(&body.locals.get(base as usize)?.ty)?;
        targets.contains(&elem).then_some(elem)
    };
    let local_of = |op: &Operand| -> Option<LocalId> {
        match op {
            Operand::Copy(Place::Local(l) | Place::Cell(l))
            | Operand::Move(Place::Local(l) | Place::Cell(l)) => Some(*l),
            _ => None,
        }
    };
    let mut owned: Vec<LocalId> = Vec::new();
    for b in 0..body.blocks.len() {
        let old_stmts = std::mem::take(&mut body.blocks[b].stmts);
        let mut new_stmts = Vec::with_capacity(old_stmts.len());
        let mut iter = old_stmts.into_iter().peekable();
        while let Some(stmt) = iter.next() {
            let span = stmt.span;
            // Pattern 1: `slot = ts_array_{push,unshift,insert}_slot(base, ...)` + `*slot = val`
            if let StmtKind::Assign(
                Place::Local(slot),
                RValue::Call {
                    func: Callee::Runtime(name @ ("ts_array_push_slot" | "ts_array_unshift_slot" | "ts_array_insert_slot")),
                    ref args,
                },
            ) = stmt.kind
                && let Some(base) = args.first().and_then(local_of)
                && let Some(elem) = is_adapted(body, base)
                && iter.peek().is_some_and(|next| {
                    matches!(&next.kind, StmtKind::Assign(Place::Cell(c), _) if *c == slot)
                })
            {
                let next_stmt = iter.next().expect("peeked");
                let StmtKind::Assign(_, val_rv) = next_stmt.kind else { unreachable!() };
                let val_op = match val_rv {
                    RValue::Use(op) => op,
                    other => {
                        let tmp = body.new_temp(elem, Repr::F64);
                        new_stmts.push(Stmt { span: next_stmt.span, kind: StmtKind::Assign(Place::Local(tmp), other) });
                        Operand::Copy(Place::Local(tmp))
                    }
                };
                let (view_fn, mut call_args) = match name {
                    "ts_array_push_slot" => ("ts_array_view_push", vec![args[0].clone()]),
                    "ts_array_unshift_slot" => ("ts_array_view_unshift", vec![args[0].clone()]),
                    "ts_array_insert_slot" => ("ts_array_view_insert", vec![args[0].clone(), args[1].clone()]),
                    _ => unreachable!(),
                };
                call_args.push(val_op);
                new_stmts.push(Stmt {
                    span,
                    kind: StmtKind::Eval(RValue::Call { func: Callee::Runtime(view_fn), args: call_args }),
                });
                continue;
            }
            // Pattern 2: `slot = ts_array_{pop,shift}_slot(base)` + `to = Move/Copy(*slot)`
            if let StmtKind::Assign(
                Place::Local(slot),
                RValue::Call {
                    func: Callee::Runtime(name @ ("ts_array_pop_slot" | "ts_array_shift_slot")),
                    ref args,
                },
            ) = stmt.kind
                && let Some(base) = args.first().and_then(local_of)
                && is_adapted(body, base).is_some()
                && iter.peek().is_some_and(|next| {
                    matches!(
                        &next.kind,
                        StmtKind::Assign(_, RValue::Use(Operand::Move(Place::Cell(c)) | Operand::Copy(Place::Cell(c))))
                        if *c == slot
                    )
                })
            {
                let next_stmt = iter.next().expect("peeked");
                let StmtKind::Assign(to, _) = next_stmt.kind else { unreachable!() };
                if let Place::Local(l) = to {
                    owned.push(l);
                }
                let view_fn = if name == "ts_array_pop_slot" { "ts_array_view_pop" } else { "ts_array_view_shift" };
                new_stmts.push(Stmt {
                    span: next_stmt.span,
                    kind: StmtKind::Assign(
                        to,
                        RValue::Call { func: Callee::Runtime(view_fn), args: vec![args[0].clone()] },
                    ),
                });
                continue;
            }
            // Pattern 3: `to = Len(base)`
            if let StmtKind::Assign(to, RValue::Len(op)) = &stmt.kind
                && let Some(base) = local_of(op)
                && is_adapted(body, base).is_some()
            {
                new_stmts.push(Stmt {
                    span,
                    kind: StmtKind::Assign(
                        to.clone(),
                        RValue::Call { func: Callee::Runtime("ts_array_view_len"), args: vec![op.clone()] },
                    ),
                });
                continue;
            }
            // Pattern 4: `to = Load(Index { base, index })`
            if let StmtKind::Assign(to, RValue::Load(Place::Index { base, index })) = &stmt.kind
                && is_adapted(body, *base).is_some()
            {
                if let Place::Local(l) = to {
                    owned.push(*l);
                }
                let arr_place = if body.locals.get(*base as usize).is_some_and(|d| d.boxed) {
                    Place::Cell(*base)
                } else {
                    Place::Local(*base)
                };
                new_stmts.push(Stmt {
                    span,
                    kind: StmtKind::Assign(
                        to.clone(),
                        RValue::Call {
                            func: Callee::Runtime("ts_array_view_get"),
                            args: vec![Operand::Copy(arr_place), (**index).clone()],
                        },
                    ),
                });
                continue;
            }
            // Pattern 5: `Index { base, index } = rv`
            if let StmtKind::Assign(Place::Index { base, .. }, _) = &stmt.kind
                && let Some(elem) = is_adapted(body, *base)
            {
                let StmtKind::Assign(Place::Index { base, index }, rv) = stmt.kind else { unreachable!() };
                let val_op = match rv {
                    RValue::Use(op) => op,
                    other => {
                        let tmp = body.new_temp(elem, Repr::F64);
                        new_stmts.push(Stmt { span, kind: StmtKind::Assign(Place::Local(tmp), other) });
                        Operand::Copy(Place::Local(tmp))
                    }
                };
                let arr_place = if body.locals.get(base as usize).is_some_and(|d| d.boxed) {
                    Place::Cell(base)
                } else {
                    Place::Local(base)
                };
                new_stmts.push(Stmt {
                    span,
                    kind: StmtKind::Eval(RValue::Call {
                        func: Callee::Runtime("ts_array_view_set"),
                        args: vec![Operand::Copy(arr_place), *index, val_op],
                    }),
                });
                continue;
            }
            new_stmts.push(stmt);
        }
        body.blocks[b].stmts = new_stmts;
    }
    for l in owned {
        let local = &mut body.locals[l as usize];
        local.borrowed = false;
        local.borrows = None;
    }
}

/// A read of an interior pointer is a read of what it points into.
///
/// A runtime helper that hands back a slot, as `push`, `Map.get` and `pop` all
/// do, returns an address inside a counted object. The load or store that follows
/// dereferences it, so the object has to be alive at that point and not merely
/// at the call that produced the address. Without this the container's release
/// lands between the two.
pub(crate) fn through_borrows(body: &Body, reads: Vec<LocalId>) -> Vec<LocalId> {
    let mut out = reads;
    let mut i = 0;
    while i < out.len() {
        let l = out[i];
        i += 1;
        let Some(base) = body.locals.get(l as usize).and_then(|d| d.borrows) else {
            continue;
        };
        if !out.contains(&base) {
            out.push(base);
        }
    }
    out
}

/// Locals read by a statement, and the local it writes.
pub(crate) fn statement_effects(k: &StmtKind) -> (Vec<LocalId>, Option<LocalId>) {
    let mut reads = Vec::new();
    let mut writes = None;
    match k {
        StmtKind::Assign(place, rv) => {
            match place {
                Place::Local(l) => writes = Some(*l),
                // Writing through a field, an index or a cell reads the base
                // rather than replacing it.
                Place::Field { base, .. } => reads.push(*base),
                Place::Cell(l) => reads.push(*l),
                Place::Index { base, index } => {
                    reads.push(*base);
                    if let Some(l) = index.local() {
                        reads.push(l);
                    }
                }
                Place::Global(_) => {}
            }
            rvalue_reads(rv, &mut |o: &Operand| {
                if let Some(l) = o.local() {
                    reads.push(l);
                }
            });
        }
        StmtKind::Eval(rv) => rvalue_reads(rv, &mut |o: &Operand| {
            if let Some(l) = o.local() {
                reads.push(l);
            }
        }),
        StmtKind::Dup(o) | StmtKind::Drop(o) => {
            if let Some(l) = o.local() {
                reads.push(l);
            }
        }
        StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
    }
    (reads, writes)
}

pub(crate) fn rvalue_reads(rv: &RValue, op: &mut impl FnMut(&Operand)) {
    match rv {
        // A static address the emitter wrote, which reads no operand.
        RValue::FfiPool(_) | RValue::NativeNew { .. } => {}
        // The handle and the scope's mark, both of which are borrowed: the
        // handle belongs to the scope and the mark is a number.
        RValue::NapiFrom(x) => {
            op(&x.0);
            op(&x.3);
        }
        RValue::NapiInto(x) => op(&x.0),
        RValue::NapiExports(_) => {}
        RValue::NapiNew(x) => {
            op(&x.0);
            for a in &x.1 {
                op(a);
            }
            op(&x.2);
        }
        RValue::NapiCall(x) => {
            op(&x.0);
            op(&x.1);
            for a in &x.2 {
                op(a);
            }
            op(&x.3);
        }
        RValue::Use(o)
        | RValue::Unary(_, o)
        | RValue::Len(o)
        | RValue::Member { of: o, .. }
        | RValue::IsInstance { value: o, .. }
        | RValue::IsExactClass { value: o, .. }
        | RValue::UnionTag { value: o, .. }
        | RValue::UnionIndex(o)
        | RValue::SumTag(o)
        | RValue::DescIs { value: o, .. }
        | RValue::DescWord(o)
        | RValue::DescId(o)
        | RValue::SumRetag { value: o, .. }
        | RValue::SumGet { value: o, .. }
        | RValue::SumNew { value: o, .. }
        | RValue::IfaceNew { value: o, .. }
        | RValue::ViewOf { value: o, .. }
        | RValue::Recast { value: o, .. }
        | RValue::IfaceIdentity(o)
        | RValue::NewCell(o)
        | RValue::Box(o, _)
        | RValue::Unbox(o, _)
        | RValue::ToBits(o)
        | RValue::FromBits(o, _) => op(o),
        RValue::Cast { val, .. } => op(val),
        RValue::Binary(_, a, b) => {
            op(a);
            op(b);
        }
        RValue::Tuple { items, length, .. } => {
            op(length);
            for item in items { op(item); }
        }
        // A literal reads the presence words its spreads carried as well as
        // its fields. They are plain integers and nothing counts them, but a
        // pass that asks what is read has to hear about them: left out, the
        // assignment that made one was removed as dead and the literal read a
        // word nothing had written.
        RValue::Object { fields, spread, .. } => {
            for x in fields {
                op(x);
            }
            for (word, _) in spread {
                op(word);
            }
        }
        RValue::New { args: xs, .. }
        | RValue::Array { items: xs, .. }
        | RValue::Closure { env: xs, .. }
        | RValue::ConcatN(xs)
        | RValue::Integer { args: xs, .. }
        | RValue::AppendN(xs) => {
            for x in xs {
                op(x);
            }
        }
        RValue::Call { func, args } => {
            for a in args {
                op(a);
            }
            if let Callee::Virtual { recv, .. }
            | Callee::Closure(recv)
            | Callee::Foreign { ptr: recv, .. }
            | Callee::Bound { witness: recv, .. }
            | Callee::Lambda { closure: recv, .. } = func
        {
                op(recv);
            }
        }
        RValue::Load(p) => match p {
            Place::Field { base, .. } | Place::Cell(base) => {
                op(&Operand::Copy(Place::Local(*base)))
            }
            Place::Index { base, index } => {
                op(&Operand::Copy(Place::Local(*base)));
                op(index);
            }
            Place::Local(l) => op(&Operand::Copy(Place::Local(*l))),
            Place::Global(_) => {}
        },
    }
}

pub(crate) fn terminator_reads(t: &Term) -> Vec<LocalId> {
    let mut reads = Vec::new();
    let mut op = |o: &Operand| {
        if let Some(l) = o.local() {
            reads.push(l);
        }
    };
    match t {
        Term::If { cond, .. } => op(cond),
        Term::Switch { scrutinee, .. } => op(scrutinee),
        Term::Call { func, args, .. } => {
            for a in args {
                op(a);
            }
            if let Callee::Virtual { recv, .. }
            | Callee::Closure(recv)
            | Callee::Foreign { ptr: recv, .. }
            | Callee::Bound { witness: recv, .. }
            | Callee::Lambda { closure: recv, .. } = func
        {
                op(recv);
            }
        }
        Term::Await { promise, .. } => op(promise),
        Term::Yield { value, .. } => op(value),
        Term::Return(Some(o)) | Term::Throw { value: o, .. } => op(o),
        _ => {}
    }
    reads
}

pub(crate) fn terminator_writes(t: &Term) -> Option<LocalId> {
    match t {
        Term::Call { dest: Some(Place::Local(l)), .. }
        | Term::Await { dest: Some(Place::Local(l)), .. } => Some(*l),
        _ => None,
    }
}

/// Bitset-based backward liveness: returns `(live_in, live_out)` per block.
///
/// Only locals that are read before being written in at least one block (the
/// cross-block `gen` set) can ever appear in `live_in` or `live_out` of any
/// block. Compressing the bitset to those locals alone shrinks large bodies by
/// 10x-1000x; if `blocks * words` would still exceed a dense budget, we run the
/// exact same backward dataflow sparsely over `HashSet<LocalId>`.
fn live_sets(body: &Body, want_in: bool) -> HashMap<BlockId, HashSet<LocalId>> {
    let n = body.blocks.len();
    let locals = body.locals.len();
    if n == 0 || locals == 0 {
        return (0..n as BlockId).map(|b| (b, HashSet::default())).collect();
    }

    let mut block_gens: Vec<Vec<LocalId>> = Vec::with_capacity(n);
    let mut block_kills: Vec<Vec<LocalId>> = Vec::with_capacity(n);
    let mut is_cross_block = vec![false; locals];
    let mut local_killed = vec![0u32; locals];
    let mut stamp: u32 = 0;

    for blk in &body.blocks {
        stamp = stamp.wrapping_add(1);
        if stamp == 0 {
            local_killed.fill(0);
            stamp = 1;
        }
        let mut gens = Vec::new();
        let mut kill = Vec::new();
        for st in &blk.stmts {
            let (reads, writes) = statement_effects(&st.kind);
            for l in through_borrows(body, reads) {
                let li = l as usize;
                if local_killed[li] != stamp {
                    gens.push(l);
                    is_cross_block[li] = true;
                }
            }
            if let Some(wr) = writes {
                let li = wr as usize;
                if local_killed[li] != stamp {
                    local_killed[li] = stamp;
                    kill.push(wr);
                }
            }
        }
        for l in through_borrows(body, terminator_reads(&blk.term)) {
            let li = l as usize;
            if local_killed[li] != stamp {
                gens.push(l);
                is_cross_block[li] = true;
            }
        }
        if let Some(wr) = terminator_writes(&blk.term) {
            let li = wr as usize;
            if local_killed[li] != stamp {
                local_killed[li] = stamp;
                kill.push(wr);
            }
        }
        gens.sort_unstable();
        gens.dedup();
        block_gens.push(gens);
        block_kills.push(kill);
    }

    let mut compact_to_local: Vec<LocalId> = Vec::new();
    let mut local_to_compact = vec![u32::MAX; locals];
    for (li, &cross) in is_cross_block.iter().enumerate() {
        if cross {
            local_to_compact[li] = compact_to_local.len() as u32;
            compact_to_local.push(li as LocalId);
        }
    }
    let active = compact_to_local.len();
    if active == 0 {
        return (0..n as BlockId).map(|b| (b, HashSet::default())).collect();
    }

    let succs: Vec<Vec<BlockId>> = (0..n as BlockId).map(|b| body.successors(b)).collect();
    let mut order = body.rpo();
    order.reverse();

    let words = active.div_ceil(64);
    const MAX_DENSE_WORDS: usize = 8 * 1024 * 1024; // 64 MiB per bitset
    if n.saturating_mul(words) <= MAX_DENSE_WORDS {
        let mut gen_bits = vec![0u64; n * words];
        let mut kill_bits = vec![0u64; n * words];
        for b in 0..n {
            let base = b * words;
            for &l in &block_gens[b] {
                let ci = local_to_compact[l as usize] as usize;
                gen_bits[base + ci / 64] |= 1u64 << (ci % 64);
            }
            for &l in &block_kills[b] {
                let ci = local_to_compact[l as usize];
                if ci != u32::MAX {
                    let ci = ci as usize;
                    kill_bits[base + ci / 64] |= 1u64 << (ci % 64);
                }
            }
        }
        let mut live_in = vec![0u64; n * words];
        let mut live_out = vec![0u64; n * words];
        let mut changed = true;
        while changed {
            changed = false;
            for &b in &order {
                let bi = b as usize;
                let base = bi * words;
                let mut block_changed = false;
                for w in 0..words {
                    let mut out_w = 0u64;
                    for &s in &succs[bi] {
                        out_w |= live_in[s as usize * words + w];
                    }
                    let in_w = gen_bits[base + w] | (out_w & !kill_bits[base + w]);
                    if out_w != live_out[base + w] || in_w != live_in[base + w] {
                        live_out[base + w] = out_w;
                        live_in[base + w] = in_w;
                        block_changed = true;
                    }
                }
                changed |= block_changed;
            }
        }
        let bits = if want_in { &live_in } else { &live_out };
        let mut map = HashMap::with_capacity_and_hasher(n, Default::default());
        for b in 0..n {
            let mut set = HashSet::default();
            let base = b * words;
            for w in 0..words {
                let mut word = bits[base + w];
                while word != 0 {
                    let tz = word.trailing_zeros();
                    set.insert(compact_to_local[w * 64 + tz as usize]);
                    word &= word - 1;
                }
            }
            map.insert(b as BlockId, set);
        }
        return map;
    }

    // Sparse fallback for very large bodies so memory scales with actual live
    // variables rather than `blocks * locals`.
    let kills_sets: Vec<HashSet<LocalId>> = block_kills
        .into_iter()
        .map(|ks| ks.into_iter().filter(|&l| local_to_compact[l as usize] != u32::MAX).collect())
        .collect();
    let mut live_in: Vec<HashSet<LocalId>> = vec![HashSet::default(); n];
    let mut live_out: Vec<HashSet<LocalId>> = vec![HashSet::default(); n];
    let mut changed = true;
    while changed {
        changed = false;
        for &b in &order {
            let bi = b as usize;
            let mut out_set: HashSet<LocalId> = HashSet::default();
            for &s in &succs[bi] {
                out_set.extend(live_in[s as usize].iter().copied());
            }
            let mut in_set = out_set.clone();
            for &k in &kills_sets[bi] {
                in_set.remove(&k);
            }
            for &g in &block_gens[bi] {
                in_set.insert(g);
            }
            if out_set != live_out[bi] || in_set != live_in[bi] {
                live_out[bi] = out_set;
                live_in[bi] = in_set;
                changed = true;
            }
        }
    }
    let chosen = if want_in { live_in } else { live_out };
    chosen.into_iter().enumerate().map(|(b, s)| (b as BlockId, s)).collect()
}

/// Backward liveness: which counted locals are still wanted on the way out of
/// each block.
pub(crate) fn live_out_sets(body: &Body) -> HashMap<BlockId, HashSet<LocalId>> {
    live_sets(body, false)
}

pub(crate) fn live_in_sets(body: &Body) -> HashMap<BlockId, HashSet<LocalId>> {
    live_sets(body, true)
}

/// A block nothing reaches any more still gets emitted, so empty it. Left
/// alone, a `Resume` stranded by pruning would ask for a landing pad value
/// this function no longer has.
pub fn clear_unreachable(body: &mut Body) {
    let live: HashSet<BlockId> = body.rpo().into_iter().collect();
    for b in 0..body.blocks.len() as BlockId {
        if live.contains(&b) {
            continue;
        }
        body.blocks[b as usize].stmts.clear();
        body.blocks[b as usize].term = Term::Unreachable;
        body.blocks[b as usize].catches = false;
    }
}

pub(crate) fn redirect(t: &mut Term, from: BlockId, to: BlockId) {
    let swap = |b: &mut BlockId| {
        if *b == from {
            *b = to;
        }
    };
    match t {
        Term::Goto(b) => swap(b),
        Term::If { then, else_, .. } => {
            swap(then);
            swap(else_);
        }
        Term::Switch { arms, default, .. } => {
            for (_, b) in arms {
                swap(b);
            }
            swap(default);
        }
        Term::Call { ret, unwind, .. } | Term::Await { ret, unwind, .. } => {
            swap(ret);
            if let Some(u) = unwind {
                swap(u);
            }
        }
        Term::Yield { ret, .. } => swap(ret),
        Term::Throw { unwind: Some(u), .. } => swap(u),
        _ => {}
    }
}

/// Every block that can reach itself.
///
/// Its strongly connected component holds another block, or it is its own
/// successor. Tarjan's algorithm, iteratively, so the answer is one walk of the
/// graph: a search from every block was quadratic, and a function printing a
/// layout of seventy optional properties is thousands of blocks.
pub(crate) fn blocks_on_a_cycle(body: &Body) -> HashSet<BlockId> {
    cycles(body).into_iter().flatten().collect()
}

/// Each set of blocks every one of which reaches every other, where it is a
/// cycle: more than one block, or one that branches to itself. The blocks a
/// header reaches that also reach it back are its own set's.
pub(crate) fn cycles(body: &Body) -> Vec<Vec<BlockId>> {
    let n = body.blocks.len();
    let succ: Vec<Vec<BlockId>> = body.blocks.iter().map(|b| b.term.successors()).collect();
    let mut index = vec![u32::MAX; n];
    let mut low = vec![0u32; n];
    let mut on_stack = vec![false; n];
    let mut stack: Vec<BlockId> = Vec::new();
    let mut out = Vec::new();
    let mut next = 0u32;
    for root in 0..n {
        if index[root] != u32::MAX {
            continue;
        }
        index[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root as BlockId);
        on_stack[root] = true;
        let mut work: Vec<(usize, usize)> = vec![(root, 0)];
        while let Some(&(v, i)) = work.last() {
            if let Some(&w) = succ[v].get(i) {
                if let Some(top) = work.last_mut() {
                    top.1 += 1;
                }
                let w = w as usize;
                if w >= n {
                    continue;
                }
                if index[w] == u32::MAX {
                    index[w] = next;
                    low[w] = next;
                    next += 1;
                    stack.push(w as BlockId);
                    on_stack[w] = true;
                    work.push((w, 0));
                } else if on_stack[w] {
                    low[v] = low[v].min(index[w]);
                }
                continue;
            }
            work.pop();
            if let Some(&(parent, _)) = work.last() {
                low[parent] = low[parent].min(low[v]);
            }
            if low[v] != index[v] {
                continue;
            }
            let mut members = Vec::new();
            while let Some(w) = stack.pop() {
                on_stack[w as usize] = false;
                members.push(w);
                if w as usize == v {
                    break;
                }
            }
            if members.len() > 1 || succ[v].contains(&(v as BlockId)) {
                out.push(members);
            }
        }
    }
    out
}

/// Each block's immediate dominator, by Cooper, Harvey and Kennedy's
/// iteration over reverse postorder. The entry and an unreachable block
/// answer `None`.
pub fn immediate_dominators(body: &Body) -> Vec<Option<BlockId>> {
    let n = body.blocks.len();
    let order = body.rpo();
    let mut index = vec![usize::MAX; n];
    for (i, &b) in order.iter().enumerate() {
        index[b as usize] = i;
    }
    let preds = body.predecessors();
    let mut idom: Vec<Option<BlockId>> = vec![None; n];
    idom[ENTRY as usize] = Some(ENTRY);
    let intersect = |idom: &[Option<BlockId>], mut a: BlockId, mut b: BlockId| -> BlockId {
        while a != b {
            while index[a as usize] > index[b as usize] {
                a = idom[a as usize].unwrap_or(ENTRY);
            }
            while index[b as usize] > index[a as usize] {
                b = idom[b as usize].unwrap_or(ENTRY);
            }
        }
        a
    };
    let mut changed = true;
    while changed {
        changed = false;
        for &b in order.iter().skip(1) {
            let mut new: Option<BlockId> = None;
            for &p in preds.get(&b).map(|v| v.as_slice()).unwrap_or(&[]) {
                if idom[p as usize].is_none() || index[p as usize] == usize::MAX {
                    continue;
                }
                new = Some(match new {
                    None => p,
                    Some(cur) => intersect(&idom, p, cur),
                });
            }
            if new.is_some() && idom[b as usize] != new {
                idom[b as usize] = new;
                changed = true;
            }
        }
    }
    idom[ENTRY as usize] = None;
    idom
}

/// Whether block `a` dominates block `b`, given `immediate_dominators`.
pub fn dominates(idom: &[Option<BlockId>], a: BlockId, mut b: BlockId) -> bool {
    loop {
        if a == b {
            return true;
        }
        match idom[b as usize] {
            Some(up) => b = up,
            None => return false,
        }
    }
}

/// Natural loops in `body`, merged by header and sorted outermost-first
/// (descending block count, tie-breaking by ascending header `BlockId`).
pub(crate) fn natural_loops(body: &Body) -> Vec<(BlockId, HashSet<BlockId>)> {
    if body.blocks.is_empty() {
        return Vec::new();
    }
    let idom = immediate_dominators(body);
    let preds = body.predecessors();
    let reachable: HashSet<BlockId> = body.rpo().into_iter().collect();
    let mut by_header: HashMap<BlockId, HashSet<BlockId>> = HashMap::default();
    for &n in &reachable {
        for h in body.successors(n) {
            if !dominates(&idom, h, n) {
                continue;
            }
            let members = by_header.entry(h).or_default();
            members.insert(h);
            if members.insert(n) {
                let mut work = vec![n];
                while let Some(cur) = work.pop() {
                    if let Some(ps) = preds.get(&cur) {
                        for &p in ps {
                            if reachable.contains(&p) && members.insert(p) {
                                work.push(p);
                            }
                        }
                    }
                }
            }
        }
    }
    let mut loops: Vec<(BlockId, HashSet<BlockId>)> = by_header.into_iter().collect();
    loops.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
    loops
}

pub(crate) fn redirect_normal(t: &mut Term, from: BlockId, to: BlockId) {
    let swap = |b: &mut BlockId| {
        if *b == from {
            *b = to;
        }
    };
    match t {
        Term::Goto(b) => swap(b),
        Term::If { then, else_, .. } => {
            swap(then);
            swap(else_);
        }
        Term::Switch { arms, default, .. } => {
            for (_, b) in arms {
                swap(b);
            }
            swap(default);
        }
        Term::Call { ret, .. } | Term::Await { ret, .. } | Term::Yield { ret, .. } => swap(ret),
        Term::Throw { .. }
        | Term::Return(_)
        | Term::Resume
        | Term::Park
        | Term::Unreachable => {}
    }
}

/// Ensures a preheader block exists for the natural loop headed at `header`.
///
/// Returns `None` if `header` is `ENTRY`, is a landing pad, is unreachable, has
/// no reachable non-loop predecessors, or is entered via any unwind edge.
/// Reuses a unique reachable non-loop predecessor when it ends in
/// `Term::Goto(header)` and is not a landing pad; otherwise creates a fresh
/// block ending in `Term::Goto(header)` and redirects all reachable non-loop
/// normal edges targeting `header` to it.
pub(crate) fn ensure_preheader(
    body: &mut Body,
    header: BlockId,
    loop_blocks: &HashSet<BlockId>,
    pads: &HashSet<BlockId>,
) -> Option<BlockId> {
    if header == ENTRY || pads.contains(&header) {
        return None;
    }
    let reachable: HashSet<BlockId> = body.rpo().into_iter().collect();
    if !reachable.contains(&header) {
        return None;
    }
    let mut outside_preds: Vec<BlockId> = Vec::new();
    for (i, blk) in body.blocks.iter().enumerate() {
        let b = i as BlockId;
        if !reachable.contains(&b) || loop_blocks.contains(&b) {
            continue;
        }
        if !blk.term.successors().contains(&header) {
            continue;
        }
        let unwinds_to_header = matches!(
            &blk.term,
            Term::Call { unwind: Some(u), .. }
            | Term::Await { unwind: Some(u), .. }
            | Term::Throw { unwind: Some(u), .. }
                if *u == header
        );
        if unwinds_to_header {
            return None;
        }
        outside_preds.push(b);
    }
    if outside_preds.is_empty() {
        return None;
    }
    if outside_preds.len() == 1 {
        let p = outside_preds[0];
        if matches!(body.blocks[p as usize].term, Term::Goto(t) if t == header)
            && !pads.contains(&p)
        {
            return Some(p);
        }
    }
    let span = body.blocks[header as usize].span;
    let pre = body.new_block();
    body.blocks[pre as usize].term = Term::Goto(header);
    body.blocks[pre as usize].span = span;
    for p in outside_preds {
        redirect_normal(&mut body.blocks[p as usize].term, header, pre);
    }
    Some(pre)
}

/// Every operand an rvalue reads, to rewrite. The mirror of `rvalue_reads`,
/// with a place an rvalue loads from handed over as the operand naming it.
pub(crate) fn rvalue_operands_mut(rv: &mut RValue, op: &mut impl FnMut(&mut Operand)) {
    match rv {
        RValue::FfiPool(_) | RValue::NativeNew { .. } | RValue::NapiExports(_) => {}
        RValue::NapiFrom(x) => {
            op(&mut x.0);
            op(&mut x.3);
        }
        RValue::NapiInto(x) => op(&mut x.0),
        RValue::NapiNew(x) => {
            op(&mut x.0);
            x.1.iter_mut().for_each(&mut *op);
            op(&mut x.2);
        }
        RValue::NapiCall(x) => {
            op(&mut x.0);
            op(&mut x.1);
            x.2.iter_mut().for_each(&mut *op);
            op(&mut x.3);
        }
        RValue::Use(o)
        | RValue::Unary(_, o)
        | RValue::Len(o)
        | RValue::Member { of: o, .. }
        | RValue::IsInstance { value: o, .. }
        | RValue::IsExactClass { value: o, .. }
        | RValue::UnionTag { value: o, .. }
        | RValue::UnionIndex(o)
        | RValue::SumTag(o)
        | RValue::DescIs { value: o, .. }
        | RValue::DescWord(o)
        | RValue::DescId(o)
        | RValue::SumRetag { value: o, .. }
        | RValue::SumGet { value: o, .. }
        | RValue::SumNew { value: o, .. }
        | RValue::IfaceNew { value: o, .. }
        | RValue::ViewOf { value: o, .. }
        | RValue::Recast { value: o, .. }
        | RValue::IfaceIdentity(o)
        | RValue::NewCell(o)
        | RValue::Box(o, _)
        | RValue::Unbox(o, _)
        | RValue::ToBits(o)
        | RValue::FromBits(o, _) => op(o),
        RValue::Cast { val, .. } => op(val),
        RValue::Binary(_, a, b) => {
            op(a);
            op(b);
        }
        RValue::Tuple { items, length, .. } => {
            op(length);
            items.iter_mut().for_each(&mut *op);
        }
        RValue::Object { fields, spread, .. } => {
            fields.iter_mut().for_each(&mut *op);
            for (word, _) in spread {
                op(word);
            }
        }
        RValue::New { args: xs, .. }
        | RValue::Array { items: xs, .. }
        | RValue::Closure { env: xs, .. }
        | RValue::ConcatN(xs)
        | RValue::Integer { args: xs, .. }
        | RValue::AppendN(xs) => xs.iter_mut().for_each(&mut *op),
        RValue::Call { func, args } => {
            args.iter_mut().for_each(&mut *op);
            callee_operands_mut(func, op);
        }
        RValue::Load(p) => place_operands_mut(p, op),
    }
}

fn callee_operands_mut(func: &mut Callee, op: &mut impl FnMut(&mut Operand)) {
    if let Callee::Virtual { recv, .. }
    | Callee::Closure(recv)
    | Callee::Foreign { ptr: recv, .. }
    | Callee::Bound { witness: recv, .. }
    | Callee::Lambda { closure: recv, .. } = func
    {
        op(recv);
    }
}

/// The locals a place names, as operands to rewrite: its base, and an
/// index's operand.
fn place_operands_mut(p: &mut Place, op: &mut impl FnMut(&mut Operand)) {
    match p {
        Place::Local(l) | Place::Field { base: l, .. } | Place::Cell(l) => {
            let mut o = Operand::Copy(Place::Local(*l));
            op(&mut o);
            if let Some(m) = o.local() {
                *l = m;
            }
        }
        Place::Index { base, index } => {
            let mut o = Operand::Copy(Place::Local(*base));
            op(&mut o);
            if let Some(m) = o.local() {
                *base = m;
            }
            op(index);
        }
        Place::Global(_) => {}
    }
}

/// Renumber every local a body names through `f`.
pub(crate) fn renumber_locals(body: &mut Body, f: &impl Fn(LocalId) -> LocalId) {
    let mut op = |o: &mut Operand| {
        if let Operand::Copy(p) | Operand::Move(p) = o {
            match p {
                Place::Local(l) | Place::Field { base: l, .. } | Place::Cell(l) => *l = f(*l),
                Place::Index { base, index } => {
                    *base = f(*base);
                    if let Operand::Copy(Place::Local(i)) | Operand::Move(Place::Local(i)) = &mut **index {
                        *i = f(*i);
                    }
                }
                Place::Global(_) => {}
            }
        }
    };
    let place = |p: &mut Place| match p {
        Place::Local(l) | Place::Field { base: l, .. } | Place::Cell(l) => *l = f(*l),
        Place::Index { base, index } => {
            *base = f(*base);
            if let Operand::Copy(Place::Local(i)) | Operand::Move(Place::Local(i)) = &mut **index {
                *i = f(*i);
            }
        }
        Place::Global(_) => {}
    };
    for p in &mut body.params {
        *p = f(*p);
    }
    if let Some(a) = &mut body.argc {
        *a = f(*a);
    }
    for d in &mut body.locals {
        for l in [&mut d.borrows, &mut d.drop_flag, &mut d.region].into_iter().flatten() {
            *l = f(*l);
        }
    }
    for blk in &mut body.blocks {
        for st in &mut blk.stmts {
            match &mut st.kind {
                StmtKind::Assign(p, rv) => {
                    place(p);
                    match rv {
                        RValue::Load(lp) => place(lp),
                        _ => rvalue_operands_mut(rv, &mut op),
                    }
                }
                StmtKind::Eval(rv) => match rv {
                    RValue::Load(lp) => place(lp),
                    _ => rvalue_operands_mut(rv, &mut op),
                },
                StmtKind::Dup(o) | StmtKind::Drop(o) => op(o),
                StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => *l = f(*l),
            }
        }
        match &mut blk.term {
            Term::If { cond, .. } => op(cond),
            Term::Switch { scrutinee, .. } => op(scrutinee),
            Term::Call { func, args, dest, .. } => {
                args.iter_mut().for_each(&mut op);
                callee_operands_mut(func, &mut op);
                if let Some(d) = dest {
                    place(d);
                }
            }
            Term::Await { promise, dest, .. } => {
                op(promise);
                if let Some(d) = dest {
                    place(d);
                }
            }
            Term::Return(Some(o)) | Term::Yield { value: o, .. } | Term::Throw { value: o, .. } => op(o),
            _ => {}
        }
    }
}

/// Add a parameter after the existing ones. Parameters are the first
/// locals, so every other local moves up by one.
pub(crate) fn push_param(body: &mut Body, ty: Ty, repr: Repr, name: &str) -> LocalId {
    let at = body.params.len() as LocalId;
    renumber_locals(body, &|l| if l >= at { l + 1 } else { l });
    let decl = LocalDecl {
        ty,
        repr,
        name: Some(name.to_string()),
        boxed: false,
        is_temp: false,
        borrows: None,
        on_stack: false,
        borrowed: false,
        nonnull_elems: false,
        frozen_of: None,
        cached_view: false,
        cell: false,
        pinned: false,
        drop_flag: None,
        group: None,
        region: None,
        closed: false,
        trusted: false,
    };
    body.locals.insert(at as usize, decl);
    body.params.push(at);
    at
}

/// Every body the program reaches other than by calling it by name: a lifted
/// lambda's closure, a function value, a coroutine handed to the runtime.
pub fn taken_as_values(bodies: &[Body]) -> HashSet<String> {
    let mut out: Vec<String> = Vec::new();
    for body in bodies {
        for blk in &body.blocks {
            for st in &blk.stmts {
                match &st.kind {
                    StmtKind::Assign(p, rv) => {
                        place_names(p, &mut out);
                        if let RValue::Closure { func, .. } = rv {
                            out.push(func.trim_start_matches('@').to_string());
                        }
                        rvalue_reads(rv, &mut |o| operand_names(o, &mut out));
                    }
                    StmtKind::Eval(rv) => {
                        if let RValue::Closure { func, .. } = rv {
                            out.push(func.trim_start_matches('@').to_string());
                        }
                        rvalue_reads(rv, &mut |o| operand_names(o, &mut out));
                    }
                    StmtKind::Dup(o) | StmtKind::Drop(o) => operand_names(o, &mut out),
                    StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                }
            }
            match &blk.term {
                Term::Call { func, args, .. } => {
                    if let Callee::Lambda { closure, .. } = func {
                        operand_names(closure, &mut out);
                    }
                    for a in args {
                        operand_names(a, &mut out);
                    }
                }
                Term::Await { promise, .. } => operand_names(promise, &mut out),
                Term::If { cond, .. } => operand_names(cond, &mut out),
                Term::Switch { scrutinee, .. } => operand_names(scrutinee, &mut out),
                Term::Return(Some(o)) | Term::Yield { value: o, .. } | Term::Throw { value: o, .. } => {
                    operand_names(o, &mut out)
                }
                _ => {}
            }
        }
    }
    out.into_iter().collect()
}

/// Runs `f` over every body in parallel using deterministic LPT load balancing.
///
/// Bodies are weighted by statement and block count so giant functions do not
/// stall a single worker thread, while preserving exact body ordering.
pub fn par_for_each_lpt<F>(bodies: &mut Vec<Body>, max_threads: usize, f: F)
where
    F: Fn(&mut Body) + Sync,
{
    let _ = par_map_lpt(bodies, max_threads, |b| {
        f(b);
    });
}

/// Runs `f` over every body in `bodies` in parallel with deterministic LPT load
/// balancing and returns the per-body outputs in exact original index order.
pub fn par_map_lpt<R, F>(bodies: &mut Vec<Body>, max_threads: usize, f: F) -> Vec<R>
where
    R: Send,
    F: Fn(&mut Body) -> R + Sync,
{
    let n = bodies.len();
    let threads = if n >= 64 && max_threads > 1 {
        let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        (n / 32).min(cores).clamp(1, max_threads)
    } else {
        1
    };
    if threads <= 1 {
        return bodies.iter_mut().map(f).collect();
    }

    let mut order: Vec<(usize, usize)> = bodies
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let w: usize = b.blocks.iter().map(|blk| blk.stmts.len() + 2).sum();
            (i, w.max(1))
        })
        .collect();
    order.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut slots: Vec<Option<Body>> = bodies.drain(..).map(Some).collect();
    let mut bins: Vec<Vec<(usize, Body)>> =
        std::iter::repeat_with(Vec::new).take(threads).collect();
    let mut loads = vec![0usize; threads];
    for (idx, weight) in order {
        let best = loads
            .iter()
            .enumerate()
            .min_by_key(|&(_, &l)| l)
            .map_or(0, |(c, _)| c);
        bins[best].push((idx, slots[idx].take().expect("unique index")));
        loads[best] += weight;
    }

    let f_ref = &f;
    let native_classes = crate::own::table::native_classes_handle();
    let mut outs: Vec<Option<R>> = std::iter::repeat_with(|| None).take(n).collect();
    let worker_results: Vec<Vec<(usize, Body, R)>> = std::thread::scope(|s| {
        let handles: Vec<_> = bins
            .into_iter()
            .map(|bin| {
                let nc = std::sync::Arc::clone(&native_classes);
                s.spawn(move || {
                    crate::own::table::with_native_classes(nc, || {
                        bin.into_iter()
                            .map(|(idx, mut body)| {
                                let r = f_ref(&mut body);
                                (idx, body, r)
                            })
                            .collect()
                    })
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("LPT MIR worker panicked")).collect()
    });
    for group in worker_results {
        for (idx, body, r) in group {
            slots[idx] = Some(body);
            outs[idx] = Some(r);
        }
    }
    bodies.extend(slots.into_iter().map(|b| b.expect("every body restored")));
    outs.into_iter().map(|r| r.expect("every result produced")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(id: LocalId) -> Operand {
        Operand::Copy(Place::Local(id))
    }

    fn assign(body: &mut Body, bb: BlockId, to: LocalId, rv: RValue) {
        body.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(to), rv),
            Span::default(),
        ));
    }

    #[test]
    fn ask_widened_arrays_elides_full_bounds_check_for_non_negative_loop_index() {
        let mut body = Body::new("widened_loop".into(), (Ty::Unknown, Repr::F64));
        let arr = body.new_local(Ty::Array(Arc::new(Ty::Unknown)), Repr::F64, None);
        let n = body.new_local(Ty::Num, Repr::Int, None);
        let i = body.new_local(Ty::Num, Repr::Int, None);
        let more = body.new_temp(Ty::Bool, Repr::Int);
        let len = body.new_temp(Ty::Num, Repr::Int);
        let below = body.new_temp(Ty::Bool, Repr::Int);
        let above = body.new_temp(Ty::Bool, Repr::Int);
        let in_range = body.new_temp(Ty::Bool, Repr::Int);
        let out = body.new_temp(Ty::Unknown, Repr::F64);
        body.params.extend([arr, n]);
        for _ in 0..7 {
            body.new_block();
        }
        assign(&mut body, 0, i, RValue::Use(Operand::Const(Const::Int(0))));
        assign(&mut body, 0, out, RValue::Use(Operand::Const(Const::Undef)));
        body.blocks[0].term = Term::Goto(1);

        assign(&mut body, 1, more, RValue::Binary(BinOp::Lt, local(i), local(n)));
        body.blocks[1].term = Term::If { cond: local(more), then: 2, else_: 6 };

        assign(&mut body, 2, len, RValue::Len(local(arr)));
        assign(&mut body, 2, below, RValue::Binary(BinOp::Ge, local(i), Operand::Const(Const::Int(0))));
        assign(&mut body, 2, above, RValue::Binary(BinOp::Lt, local(i), local(len)));
        assign(&mut body, 2, in_range, RValue::Binary(BinOp::BitAnd, local(below), local(above)));
        body.blocks[2].term = Term::If { cond: local(in_range), then: 3, else_: 4 };

        assign(
            &mut body,
            3,
            out,
            RValue::Load(Place::Index { base: arr, index: Box::new(local(i)) }),
        );
        body.blocks[3].term = Term::Goto(5);

        assign(&mut body, 4, out, RValue::Use(Operand::Const(Const::Undef)));
        body.blocks[4].term = Term::Goto(5);

        assign(&mut body, 5, i, RValue::Binary(BinOp::Add, local(i), Operand::Const(Const::Int(1))));
        body.blocks[5].term = Term::Goto(1);

        body.blocks[6].term = Term::Return(Some(local(out)));

        assert!(crate::verify::verify(&body).is_ok());
        ask_widened_arrays(&mut body);
        assert!(crate::verify::verify(&body).is_ok());
        assert!(matches!(body.blocks[2].term, Term::Goto(3)));
        assert!(body.blocks[2].stmts.is_empty(), "redundant Len and bounds checks must be removed");
        assert!(body.blocks[4].stmts.is_empty(), "unreachable missing arm must be cleared");
        assert!(matches!(
            &body.blocks[3].stmts[0].kind,
            StmtKind::Assign(
                Place::Local(l),
                RValue::Call { func: Callee::Runtime("ts_array_unknown_at"), .. }
            ) if *l == out
        ));
    }

    #[test]
    fn ask_widened_arrays_keeps_negative_guard_for_unknown_index_but_drops_len() {
        let mut body = Body::new("widened_param_idx".into(), (Ty::Unknown, Repr::F64));
        let arr = body.new_local(Ty::Array(Arc::new(Ty::Unknown)), Repr::F64, None);
        let idx = body.new_local(Ty::Num, Repr::Int, None);
        let len = body.new_temp(Ty::Num, Repr::Int);
        let below = body.new_temp(Ty::Bool, Repr::Int);
        let above = body.new_temp(Ty::Bool, Repr::Int);
        let in_range = body.new_temp(Ty::Bool, Repr::Int);
        let out = body.new_temp(Ty::Unknown, Repr::F64);
        body.params.extend([arr, idx]);
        for _ in 0..4 {
            body.new_block();
        }
        assign(&mut body, 0, len, RValue::Len(local(arr)));
        assign(&mut body, 0, below, RValue::Binary(BinOp::Ge, local(idx), Operand::Const(Const::Int(0))));
        assign(&mut body, 0, above, RValue::Binary(BinOp::Lt, local(idx), local(len)));
        assign(&mut body, 0, in_range, RValue::Binary(BinOp::BitAnd, local(below), local(above)));
        body.blocks[0].term = Term::If { cond: local(in_range), then: 1, else_: 2 };

        assign(
            &mut body,
            1,
            out,
            RValue::Load(Place::Index { base: arr, index: Box::new(local(idx)) }),
        );
        body.blocks[1].term = Term::Goto(3);

        assign(&mut body, 2, out, RValue::Use(Operand::Const(Const::Undef)));
        body.blocks[2].term = Term::Goto(3);

        body.blocks[3].term = Term::Return(Some(local(out)));

        assert!(crate::verify::verify(&body).is_ok());
        ask_widened_arrays(&mut body);
        assert!(crate::verify::verify(&body).is_ok());
        // Must still guard `idx >= 0`, but `Len` and `above` must be gone.
        assert!(matches!(
            &body.blocks[0].term,
            Term::If { cond: Operand::Copy(Place::Local(c)), then: 1, else_: 2 } if *c == below
        ));
        assert_eq!(body.blocks[0].stmts.len(), 1);
        assert!(matches!(
            &body.blocks[0].stmts[0].kind,
            StmtKind::Assign(Place::Local(l), RValue::Binary(BinOp::Ge, ..)) if *l == below
        ));
    }

    #[test]
    fn reachable_bodies_marks_shapes_in_elem_and_value_ops_and_wakes_waiters() {
        let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
        main.is_entry = true;
        main.new_block();
        let out = main.new_temp(Ty::Shape(8), Repr::F64);
        let opt_shape = Ty::Opt(Arc::new(Ty::Shape(9)), crate::ty::Nullish::UNDEF);
        let arr_shape = Ty::Array(Arc::new(Ty::Shape(10)));
        main.blocks[0].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(out),
                RValue::Call {
                    func: Callee::Runtime("ts_process_report"),
                    args: vec![
                        Operand::Const(Const::ElemOps(Ty::Shape(8))),
                        Operand::Const(Const::ElemOps(Ty::Shape(7))),
                        Operand::Const(Const::ValueOps(opt_shape)),
                        Operand::Const(Const::ElemOps(arr_shape)),
                    ],
                },
            ),
            Span::default(),
        ));
        main.blocks[0].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call {
                func: Callee::Static("@ts.view.1".into()),
                args: vec![],
            }),
            Span::default(),
        ));
        main.blocks[0].term = Term::Return(None);

        let mut roots = std::collections::BTreeSet::new();
        roots.insert("main".into());
        let class_roots = std::collections::BTreeSet::new();
        let shape_roots = HashSet::default();
        let extra = HashMap::default();
        let mut witnesses = std::collections::BTreeMap::new();
        witnesses.insert(
            "vt.1.s7".into(),
            WitnessTable {
                receiver: Ty::Shape(7),
                value: None,
                entries: vec![],
                properties: vec![],
                view: Some(1),
                unwrapped: false,
            },
        );
        witnesses.insert(
            "vt.2.s9".into(),
            WitnessTable {
                receiver: Ty::Shape(9),
                value: None,
                entries: vec![],
                properties: vec![],
                view: Some(2),
                unwrapped: false,
            },
        );
        let mut views = std::collections::BTreeMap::new();
        views.insert(
            1,
            vec![ViewArm { is_view: false, id: 7, table: "@vt.1.s7".into() }],
        );
        let mut recasts: Recasts = std::collections::BTreeMap::new();
        recasts.insert(
            (2, 2),
            (vec![("@vt.2.s9".into(), "@vt.2.s9".into())], "*".into()),
        );
        let desc_ids = HashMap::default();
        let desc_classes = HashMap::default();
        let desc_roots = HashSet::default();
        let global_tys = HashMap::default();

        let reached = reachable_bodies(
            &[main],
            &ReachInput {
                roots: &roots,
                class_roots: &class_roots,
                shape_roots: &shape_roots,
                extra: &extra,
                witnesses: &witnesses,
                views: &views,
                recasts: &recasts,
                desc_ids: &desc_ids,
                desc_classes: &desc_classes,
                desc_roots: &desc_roots,
                global_tys: &global_tys,
                dispatch: &|_, _, _| None,
                derives: &|_, _| false,
                collect_builtins: &|_, _| {},
                field_ty: &|_, _| None,
                collect_rt_builtins: &|_, _| {},
            },
        );

        assert!(reached.shapes.contains(&7));
        assert!(reached.shapes.contains(&8));
        assert!(reached.shapes.contains(&9));
        assert!(reached.shapes.contains(&10));
        assert!(reached.bodies.contains("vt.1.s7"));
        assert!(reached.bodies.contains("vt.2.s9"));
        assert!(reached.bodies.contains("ts.recast.2.2"));
    }
}
