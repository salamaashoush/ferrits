//! MIR to LLVM IR.
//!
//! Every local becomes an `alloca` and every read and write becomes a load or
//! a store, which is what the old direct-from-AST emitter did too: `mem2reg`
//! rebuilds SSA and does it better than a hand-rolled phi placement would.
//! What is new is that control flow arrives already decided, so this file
//! makes no choices about where a branch goes. It only writes down what the
//! graph says.

#![allow(dead_code)]

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::Arc;

use crate::infer::Analysis;
use crate::target::Target;
use crate::mir::*;
use crate::rt;
use crate::ty::{Repr, Ty};

mod integer;

/// The metadata nodes that are the same in every module, and the numbering the
/// alias sets take around them.
///
/// These used to be `!900`, `!901` and `!902`, written as literals, while an
/// alias set took `n * 2 + 1` and `n * 2 + 2` counting from zero. The two
/// numberings are independent, so a program with 450 distinct field sets wrote
/// `!900` twice and LLVM refused the module with `Metadata id is already
/// used`. A 513-file generated graph was the first thing here big enough to do
/// it. Fixed nodes are low and alias sets start above them, so the two cannot
/// meet however many sets a program has.
pub const MD_RANGE: u32 = 1;
pub const MD_EMPTY: u32 = 2;
pub use crate::mir::{MD_COLD, MD_WARM};

/// The access tag of alias set `n`. Its type node is the one below it.
fn tbaa_tag(n: u32) -> u32 {
    n * 2 + MD_WARM + 2
}
/// What the `null` literal is: the singleton's `TsString` part, eight bytes in,
/// so that the count a compiler-laid-out value keeps before its pointer exists
/// and reads as zero.
const NULL_VALUE: &str =
    "getelementptr inbounds ({ [8 x i8], %TsString }, ptr @ts.null.blk, i32 0, i32 1)";

/// What `false` and `true` are inside a sum.
///
/// A singleton each rather than a bit in the pointer, so that every value a sum
/// can hold which is *not* counted reads a zero count: `undefined` is the null
/// pointer, and `null`, `false` and `true` all point at eight zero bytes with
/// eight more in front. That is what lets a retain be the one null test and the
/// one persistent test every other value in the compiler pays, instead of first
/// asking which member is inside. The blocks are sixteen-byte aligned and the
/// payload eight past one, so the tag bits are free exactly as they are for
/// anything the allocator hands out.
const FALSE_VALUE: &str =
    "getelementptr inbounds ({ [8 x i8], [16 x i8] }, ptr @ts.false.blk, i32 0, i32 1)";
const TRUE_VALUE: &str =
    "getelementptr inbounds ({ [8 x i8], [16 x i8] }, ptr @ts.true.blk, i32 0, i32 1)";


/// The `kind` word every compiler-laid-out object carries, mirroring
/// `TS_OBJ_PLAIN` in `runtime/rt.h`. A layout that is a member of a discriminated
/// union puts its layout index in the high bits, which is why the runtime
/// masks before comparing.
const TS_OBJ_PLAIN: u32 = 0x4F;
const TS_OBJ_IFACE: u32 = 0x9B;
const TS_OBJ_DESC: u32 = 0x9A;
/// The kind an array header carries, `TS_OBJ_ARRAY` in `runtime/rt.h`, for
/// the one array the emitter lays out itself: a rest array kept in the frame.
const TS_OBJ_ARRAY: u32 = 0x41;
/// The bytes a compiler-laid-out value's count sits behind its pointer, which
/// is the runtime's `TS_HDR`.
const TS_HDR: i64 = 8;
/// A kind word's two top bits, `TS_TRACED` and `TS_BUFFERED` in
/// `runtime/rt.h`: a value the collector watches, and one it is holding.
const TS_TRACED: u32 = 1 << 30;
const TS_BUFFERED: u32 = 1 << 31;
/// The collector's colour bits in the same word, and the one a value the
/// running collection doomed carries: `TS_COLOUR_MASK` and `TS_GRAY`.
const TS_COLOUR_MASK: u32 = 3 << 28;
const TS_GRAY: u32 = 1 << 28;

/// The bytes and alignment of one scalar the emitter writes into a layout of
/// its own, under the target. `ptr` is the one that differs between them.
fn ll_layout(ll: &str, t: Target) -> (u64, u64) {
    match ll {
        "double" | "i64" => (8, 8),
        "i32" | "float" => (4, 4),
        "i16" => (2, 2),
        "i1" | "i8" => (1, 1),
        "ptr" => (t.ptr_bytes, t.ptr_bytes),
        other => unreachable!("no layout for an `{other}` field"),
    }
}

/// Where each field of a `type {{ ... }}` of these scalars sits and how big
/// the whole is, which is the rule LLVM lays a struct out by: each field at
/// the next multiple of its alignment, the whole padded to the largest. Every
/// byte count the emitter hands the runtime about a layout it wrote comes
/// from here, so the two cannot disagree about where a field is on a target
/// where a pointer is not eight bytes.
fn struct_layout(fields: impl IntoIterator<Item = (u64, u64)>) -> (Vec<u64>, u64) {
    let mut offsets = Vec::new();
    let mut size = 0u64;
    let mut align = 1u64;
    for (s, a) in fields {
        size = size.div_ceil(a) * a;
        offsets.push(size);
        size += s;
        align = align.max(a);
    }
    (offsets, (size.div_ceil(align) * align).max(1))
}

/// Structural deduplication keys for generated RC drop / finalize / cyclic-release helpers.
type DropDedupKey = (u64, bool, Vec<(u64, String)>);
type FinDedupKey = (bool, u64, Vec<(u64, String)>);
type CrelDedupKey = Vec<(u64, Option<u32>, String)>;

/// Precomputed 4-tier dispatch plan for `Callee::Bound { witness, view, slot }`.
type LidRange = (u32, u32);
type BoundLidGroup = (Option<String>, Vec<LidRange>);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct BoundDescKey {
    view: u32,
    slot: u32,
    ret_ll: String,
    param_lls: Vec<String>,
    default_val: String,
}

fn bound_desc_sym(key: &BoundDescKey) -> String {
    let mut sig = String::new();
    sig.push_str(&key.ret_ll);
    sig.push('|');
    for p in &key.param_lls {
        sig.push_str(p);
        sig.push(',');
    }
    sig.push('|');
    sig.push_str(&key.default_val);
    let h = fnv128_hex(sig.as_bytes());
    format!("ts.iface.desc.{}.{}.{}", key.view, key.slot, &h[..8])
}

#[derive(Clone, Debug)]
enum BoundDispatchPlan {
    /// Every surviving table for `(view, slot)` has `None` (or no tables exist).
    AlwaysNull,
    /// Only described `TS_OBJ_DESC` and/or unwrapped `Ty::Fn` receivers exist for `view`.
    DescOnly {
        desc_entries: Vec<(i64, String)>,
        fn_entries: Vec<(i64, String)>,
        unknown_entry: Option<String>,
    },
    /// Tier 1: single static target across all unwrapped plain receivers, no described receivers.
    Monomorphic(String),
    /// Tier 2: oligomorphic inline chain of up to 4 target groups (with coalesced `[lo, hi]` `lid` ranges).
    Oligomorphic {
        groups: Vec<BoundLidGroup>,
        has_desc: bool,
        has_fn_plain: bool,
        desc_entries: Vec<(i64, String)>,
        fn_entries: Vec<(i64, String)>,
        unknown_entry: Option<String>,
    },
    /// Tier 3: dense flat rodata table (`max_lid - min_lid <= 256`).
    DenseTable {
        min_lid: u32,
        entries: Vec<Option<String>>,
        has_null: bool,
        has_desc: bool,
        has_fn_plain: bool,
        desc_entries: Vec<(i64, String)>,
        fn_entries: Vec<(i64, String)>,
        unknown_entry: Option<String>,
    },
    /// Tier 4: sparse (`max_lid - min_lid > 256`), dispatched via outlined `@ts.bound.lookup.{view}.{slot}`.
    SparseSwitch {
        entries: Vec<(u32, String)>,
        has_desc: bool,
        has_fn_plain: bool,
        desc_entries: Vec<(i64, String)>,
        fn_entries: Vec<(i64, String)>,
        unknown_entry: Option<String>,
    },
}

/// Strategy for mapping a union member's layout ID to its discriminant string literal.
enum UnionTagLookup {
    Empty,
    Single(usize),
    DenseTable { sym: String, min_lid: u32, span: u32 },
    SwitchFn(String),
}

/// Coalesce a sorted slice of layout IDs into contiguous inclusive `(lo, hi)` ranges.
fn coalesce_lid_ranges(sorted_lids: &[u32]) -> Vec<(u32, u32)> {
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for &lid in sorted_lids {
        if let Some(last) = ranges.last_mut() {
            if lid == last.1 {
                continue;
            }
            if lid == last.1 + 1 {
                last.1 = lid;
                continue;
            }
        }
        ranges.push((lid, lid));
    }
    ranges
}

/// If `op` is a local carrying `Ty::Iface(view)` (possibly optional), returns
/// `(view, is_opt, has_js_null)`.
fn operand_iface_ty(b: &Body, op: &Operand) -> Option<(u32, bool, bool)> {
    let local = op.local()?;
    let ty = &b.locals[local as usize].ty;
    if let Ty::Iface(view) = ty.inner() {
        let is_opt = ty.is_opt();
        let has_null = ty.nullish().is_some_and(|n| n.null);
        Some((*view, is_opt, has_null))
    } else {
        None
    }
}

/// Deterministic 128-bit FNV-1a digest as 32 lowercase hex digits, used for
/// order-independent symbol naming across parallel body emitters.
fn fnv128_hex(bytes: &[u8]) -> String {
    const OFFSET: u128 = 0x6c62272e07bb014262b821756295c58d;
    const PRIME: u128 = 0x0000000001000000000000000000013b;
    let mut h = OFFSET;
    for &b in bytes {
        h ^= u128::from(b);
        h = h.wrapping_mul(PRIME);
    }
    format!("{h:032x}")
}

pub struct Emitter<'a> {
    a: &'a Analysis,
    strings: &'a [String],
    out: String,
    body: String,
    tmp: u32,
    used_rt: BTreeSet<&'static str>,
    /// Whether any body gives a function a property, which is what can put
    /// anything at all behind a closure besides its environment.
    function_properties: bool,
    /// Whether the entry point has to drain the event loop before it returns.
    drains_loop: bool,
    /// Whether the program assigns `process.exitCode`, which decides whether
    /// `main` returns a constant or reads the slot back.
    sets_exit_code: bool,
    /// Whether the program reaches a helper that builds an `unknown`, and so
    /// has to hand the runtime that type's encoding before anything runs.
    builds_unknown: bool,
    /// Whether the program ever drains a port synchronously.
    ///
    /// A message goes on two lists: the receiving loop's completion queue, and
    /// the inbox `receiveMessageOnPort` takes from. The second is 90
    /// instructions each way and is of no use at all to a program that never
    /// asks, so the runtime is told once at start-up and skips it otherwise.
    drains_port: bool,
    /// Whether some `new Worker` is handed its file as a value, which is what
    /// reads the table of files a worker may be started on.
    starts_worker_by_value: bool,
    builds_sql_cell: bool,
    ffi_pools: std::collections::HashMap<String, usize>,
    sql_cell_tags_written: bool,
    /// Whether the tag table that call points at has been written.
    unknown_tags_written: bool,
    /// Types the module needs, emitted once at the top.
    globals: String,
    static_closures: BTreeSet<String>,
    /// Intrinsic declarations, deduplicated.
    intrinsics: BTreeSet<String>,
    word_division_used: bool,
    /// Captured-environment layouts, in the order the builder assigned them.
    pub envs: Arc<Vec<Vec<EnvSlot>>>,
    /// `cpu::Config::function_attributes`, appended to every attribute group.
    pub target_attributes: String,
    /// `mir::env_representatives` of `envs`, which every name an environment
    /// is emitted under goes through.
    env_representative: Arc<[u32]>,
    /// Single-slot non-cell `Ty::Fn` `env_shape` IDs (for `Fresh` / `Adapter`
    /// closures never mutated or shared as a family/class env) whose captured
    /// closure is stored directly in `TsClosure.env` with zero `%Env` wrapper
    /// allocation (`edrop = @ts_closure_drop`).
    direct_closure_envs: Arc<HashSet<u32>>,
    /// Coroutine frame layouts, in the order the builder assigned them.
    pub frames: Arc<Vec<Vec<FrameSlot>>>,
    /// Top-level functions used as values. Each gets a thunk with the closure
    /// ABI that forwards to the real one.
    pub fn_thunks: BTreeSet<String>,
    /// Each function value's name, length and kind, by its code's symbol,
    /// where the program reads any of them.
    pub fn_meta: Vec<(String, crate::build::FnMeta)>,
    /// The layouts a cycle can pass through, and the identifier each carries.
    /// Empty for a program whose data cannot be cyclic, which is most of them.
    pub cyclic: Arc<crate::own::cycles::Cyclic>,
    /// The witness tables the program needs. See `Builder::witness`.
    pub witnesses: Arc<std::collections::BTreeMap<String, crate::mir::WitnessTable>>,
    /// Precomputed 4-tier dispatch plan per `(view, slot)` for `Callee::Bound`.
    bound_plans: Arc<HashMap<(u32, u32), BoundDispatchPlan>>,
    /// Views proven to carry exclusively unwrapped non-closure `TS_OBJ_PLAIN`
    /// receivers (no `TS_OBJ_DESC`, no `Ty::Fn`, no `Ty::Unknown`) — safe for
    /// 0-instruction `ts_iface_identity`.
    view_plain_only: Arc<HashSet<u32>>,
    /// Views proven to carry zero `TS_OBJ_DESC` receivers (only unwrapped
    /// `TS_OBJ_PLAIN` classes, shapes, and/or `Ty::Fn` closures) — safe for
    /// `@tsi_plain_drop`, `ts_iface_is_wrapped == 0`, and inline `ts_iface_value`.
    view_no_desc: Arc<HashSet<u32>>,
    /// Tier 3 dense rodata dispatch tables `@vt.disp.{view}.{slot}.tbl` referenced by emitted bodies.
    bound_disp_tables: BTreeSet<(u32, u32)>,
    /// Tier 4 outlined sparse switch lookup functions `@ts.bound.lookup.{view}.{slot}` referenced by emitted bodies.
    bound_lookup_fns: BTreeSet<(u32, u32)>,
    /// Cold outlined `TS_OBJ_DESC` dispatch helpers `@ts.iface.desc.{view}.{slot}.{h}` referenced by emitted bodies.
    bound_desc_fns: BTreeSet<BoundDescKey>,
    /// Persistent `rc == 0` rodata `TS_OBJ_DESC` singletons `@ts.iface.const.{did}` for `Ty::Undef` and `Ty::Module`.
    iface_const_singletons: BTreeSet<i64>,
    /// Per view, the tables a value may be read through it with, by the
    /// number in its header: a layout's, or a view's for a witness over a
    /// witness. `ts.view.<shape>` switches over them. See `Builder::ensure_views`.
    pub views: Arc<std::collections::BTreeMap<u32, Vec<crate::mir::ViewArm>>>,
    /// `ts.recast.<from>.<to>`'s choices: `Builder::settle_recasts`.
    pub recasts: Arc<crate::mir::Recasts>,
    /// The classes the program can build, from `mir::reachable_bodies`.
    ///
    /// A vtable is written for one of these and for nothing else, and every
    /// identity test against a vtable compares only these: a class no `New`
    /// names is stored in no object, so it answers `instanceof` for no value
    /// and its release runs for none. Empty until the walk has said, which is
    /// what `--emit-mir` and anything else that skips the walk leave it as;
    /// `live` reads that as "everything".
    pub live_classes: Arc<rustc_hash::FxHashSet<String>>,
    /// Live shape layouts constructed anywhere in reachable code, from
    /// `mir::reachable_bodies`. `None` until set (read as "all shapes live").
    pub live_shapes: Option<Arc<HashSet<u32>>>,
    /// The bodies `mir::reachable_bodies` kept. Unused vtable slots emit
    /// `null` rather than referencing pruned bodies, and virtual call
    /// speculation considers only live implementations.
    pub live_bodies: Arc<rustc_hash::FxHashSet<String>>,
    /// Live opaque builtin types constructed anywhere in reachable code;
    /// retain/release of unconstructed builtins is a no-op (always null).
    pub live_builtins: Option<Arc<rustc_hash::FxHashSet<Ty>>>,
    /// Live descriptor types that can be boxed in reachable code; dead types omit
    /// `eops` entries and `desc_let_go` / `desc_is` switch arms.
    pub live_descs: Option<Arc<rustc_hash::FxHashSet<Ty>>>,
    /// Post-DCE compacted layout IDs (`LayoutMap`), replacing sparse
    /// `Analysis::layout_id` / `class_id_range` / `layout_ids`.
    pub layouts: Option<Arc<tsllvm_core::compact::LayoutMap>>,
    /// Post-DCE compacted descriptor table (`DescMap::desc_types`), used
    /// directly in `analyse_cycles` instead of recomputing `described_types`.
    pub compact_descs: Option<Arc<Vec<Ty>>>,
    /// True when emitting for an ELF target (Linux), enabling `.text.unlikely`
    /// section placement on cold compiler glue.
    pub is_elf: bool,
    /// Emit compact single-call releases instead of multi-block inline RC fast
    /// paths while inside cold/small bodies, drop helpers, and unwind pads.
    compact_rc: bool,
    /// Allow `emit_iface_release` inline fast path even when `compact_rc` is
    /// set on small (`<= 12` blocks) non-cold `b.small` bodies (e.g. witness thunks).
    inline_iface_rc: bool,
    /// Per-block tracking of `(local, bare_ptr)` from `Assign(Local, RValue::DescId)`
    /// so a following `Term::Switch` can fuse into a direct `lid`-indexed LUT.
    desc_id_local: Option<(LocalId, String)>,
    /// Ephemeral bare `ptr` SSA value computed by the most recent `RValue::DescId`.
    last_desc_id_bare: Option<String>,
    /// Polymorphic class virtual drop helpers (`@ts.vdrop.C.<class>`).
    vdrops: BTreeSet<String>,
    /// The types a described `unknown` box holds anywhere in this program, in
    /// the order their ids are handed out.
    ///
    /// Sorted, so the number a type carries depends on the set and not on the
    /// order the bodies happened to be walked in. `just reproducible` is what
    /// that is for.
    desc_types: Arc<[Ty]>,
    /// Mapping from `TS_OBJ_PLAIN` layout id to `desc_id` (`-1` if not inlineable).
    /// Non-native classes and unique shapes travel directly under `SumSlot::Desc`
    /// with zero 16-byte `TS_OBJ_DESC` heap allocation.
    layout_to_desc: Arc<[i64]>,
    /// `desc_id`s in `desc_types` that are always stored inline as bare `TS_OBJ_PLAIN`
    /// pointers rather than wrapped in a 16-byte `TS_OBJ_DESC` box.
    inline_desc_ids: Arc<rustc_hash::FxHashSet<i64>>,
    /// Dedicated `TS_OBJ_PLAIN` layout id carrying sentinel `-2` in
    /// `layout_to_desc` for inline `TsClosureRef` values whose `sig_desc` sits
    /// in field 6 (`offset 44`), or `None` when no live `Ty::Fn` is described.
    closure_inline_lid: Option<u32>,
    /// What the program asks a described box about, and under which tag: two
    /// tagged types carrying a box number it differently.
    desc_tests: BTreeSet<(crate::mir::DescAsk, u8)>,
    /// String constants this file wrote for itself, by content. The intern
    /// table is the builder's and closed by the time these are wanted.
    static_strings: std::collections::BTreeMap<String, String>,
    /// Indices into `self.strings` actually referenced by the emitted module,
    /// so dead interned literals from pruned bodies are omitted.
    used_strings: BTreeSet<usize>,
    /// Whether floating point arithmetic may be reassociated. Off by default,
    /// because `(a + b) + c` and `a + (b + c)` are different doubles.
    pub fast_math: bool,
    /// Layouts whose release function has been asked for. The bodies are
    /// written once every function is emitted, because writing one can ask for
    /// another: a class holding an object holding a string.
    drops: std::collections::BTreeMap<String, FieldOwner>,
    /// Structural deduplication map for non-polymorphic `ts.drop.*` helpers.
    drop_dedup: Arc<HashMap<DropDedupKey, (String, FieldOwner)>>,
    /// Structural deduplication map for `ts.fin.*` / `ts.rfin.*` helpers.
    fin_dedup: Arc<HashMap<FinDedupKey, (String, FieldOwner)>>,
    finalizes: std::collections::BTreeMap<String, FieldOwner>,
    /// The region the allocation being emitted goes into, where its
    /// destination names one.
    into_region: Option<String>,
    /// The allocation holds nothing outside its region.
    region_closed: bool,
    /// Cell releases asked for, by the type each cell holds.
    cells: std::collections::BTreeMap<String, Ty>,
    /// Structured clones asked for, by the type each one copies. Written to a
    /// fixed point beside the releases and for the same reason: cloning a
    /// record asks for the clone of every field it holds.
    clones: std::collections::BTreeMap<String, Ty>,
    /// The type at every `Const::CloneOf`, which is every walk's starting
    /// point. What it is for is in `memo_free_layouts`.
    clone_roots: Vec<Ty>,
    /// The classes needing an *exact* clone beside the dispatching one,
    /// because a base-typed value may be any of them. `hierarchy_clone` says
    /// why the two are separate symbols.
    clone_exacts: std::collections::BTreeMap<String, String>,
    /// The described types a clone reaching an `unknown` may meet, each a
    /// root of its own and memoised as a container's element is.
    unknown_roots: Vec<Ty>,
    /// The layouts whose clone needs no memo entry, by their clone symbol.
    /// Empty until `memo_free_layouts` has run, which is once and before the
    /// first walk is written.
    memo_free: std::collections::HashSet<String>,
    /// The same for the walk that hands a value to the threads, which differs
    /// from the clone in what it does at each node and in nothing else.
    shares: std::collections::BTreeMap<String, Ty>,
    /// The same for `publish`, which marks every object a value reaches
    /// immortal and immutable; and the walks of one class exactly, which a
    /// hierarchy's walk dispatches to by vtable.
    publishes: std::collections::BTreeMap<String, Ty>,
    publish_exacts: std::collections::BTreeMap<String, String>,
    /// The walk at a position `publish` may not take, by symbol, and the
    /// message it refuses with where a value is there.
    publish_refusals: std::collections::BTreeMap<String, String>,
    /// The retains a tagged type needs written, by symbol.
    retains: std::collections::BTreeMap<String, Ty>,
    /// Whether the runtime this links against validates every count.
    ///
    /// A tagged retain is written inline when it does not, and as calls to the
    /// runtime's own `dup` helpers when it does, because those are what carry
    /// the kind check `--rc-check` exists for.
    pub rc_check: bool,
    /// Whether anything indexed a string, so the inline form is written.
    pub used_str_index: bool,
    /// Whether anything called `String.prototype.charCodeAt`, so the inline
    /// ASCII fast-path thunk is written.
    pub used_str_char_code_at: bool,
    /// Post-body `alwaysinline` lazy-promotion fast-skip helpers.
    used_promote_unk: bool,
    used_promote_obj: bool,
    used_promote_head: bool,
    /// Post-body `alwaysinline` `Array<unknown>` / `ArrayView` fast-path helpers.
    used_arr_unk_at: bool,
    used_arr_unk_store: bool,
    used_arr_unk_push: bool,
    used_arr_unk_push_plain: bool,
    used_arr_unk_next: bool,
    used_arr_view_get: bool,
    used_arr_view_set: bool,
    /// Post-body `alwaysinline` array-iterator fast-path helper.
    used_iter_next_slot: bool,
    /// Post-body `@ts.shape_view_ops` table + C-ABI `i32` thunks for COW `TsMap` views.
    used_shape_view_ops: bool,
    /// Post-body `alwaysinline` `@ts.rec.match.<1..=4>` inline record matchers.
    used_rec_match: [bool; 4],
    /// Unions whose discriminant table has been emitted.
    union_tables: std::collections::BTreeSet<u32>,
    /// Constants a body asked for while it was being written, which cannot go
    /// into the module text until that body is finished.
    pending_globals: Vec<String>,
    /// Symbol-keyed deduplicated globals accumulated by parallel body workers
    /// and flushed in deterministic sorted order after merging.
    deferred_globals: std::collections::BTreeMap<String, String>,
    /// True inside a parallel body-emission worker (disables mutating `tbaa`
    /// and routes deduplicated globals through `deferred_globals`).
    parallel_worker: bool,
    /// TBAA names requested inside a worker that were absent from `tbaa`
    /// (empty in normal operation; checked in debug builds).
    missed_tbaa: BTreeSet<String>,
    /// The renaming each spread of an `ordered` layout's value hands its
    /// list over through, by its bytes, each written once.
    order_maps: HashMap<Vec<u8>, String>,
    /// Content-deduplicated `[M x i8]` byte-table globals for sparse integer switches.
    switch_tables: HashSet<String>,
    /// The declared names of each `open` layout a store names a property
    /// of, as the table the runtime reads one out of by its field, and the
    /// table's length.
    rest_names: HashMap<u32, (String, usize)>,
    /// Alias sets, one per distinct kind of location.
    tbaa: Arc<HashMap<String, u32>>,
    /// Which `bigint` literals already have a slot, so one is declared once
    /// however many times the literal is written.
    bigint_slots: std::collections::BTreeSet<u32>,
    /// The same, for a formatter built from a locale and a skeleton the
    /// compiler could see. `Const::IntlSlot` is why.
    intl_slots: std::collections::BTreeSet<u32>,
    /// Which of the runtime's element-operation tables this module named.
    rt_eops_used: std::collections::BTreeSet<String>,
    /// Stack slots for objects the escape analysis kept out of the heap. They
    /// belong in the entry block: an `alloca` inside a loop grows the stack
    /// every turn, and a million-iteration loop overflows it.
    frame_allocas: Vec<String>,
    integer_storage: Vec<Option<crate::integer::storage::Width>>,
    integer_returns: Arc<crate::integer::storage::Returns>,
    /// The frozen bindings whose payload pointer this body holds in a slot of
    /// its own, written beside the one read of the binding at entry: the
    /// name of each, which is the slot's.
    frozen_payloads: HashSet<String>,
    /// Single-assignment locals in the current body guaranteed to hold a
    /// freshly constructed non-view `Unknown[]` (`RValue::Array { elem: Ty::Unknown, .. }`).
    plain_unk_arrays: HashSet<LocalId>,
    /// Element types whose `TsElemOps` constant has been asked for.
    eops: std::collections::BTreeMap<String, Ty>,
    value_ops: std::collections::BTreeMap<Ty, String>,
    /// The LLVM type held in each module global.
    global_ll: Arc<HashMap<String, &'static str>>,
    /// The module globals that are each thread's own.
    thread_globals: Arc<HashSet<String>>,
    /// The type of the place the statement being written stores a call's
    /// result straight into, where that place is no local: a module binding
    /// or a field. A call is typed by where it lands, and `place_ty` knows
    /// only a local.
    lands_in: Option<String>,
    /// The unwind edge the call being emitted carries, as the label it returns
    /// to and the pad it unwinds to. Set only while a `Term::Call` that has one
    /// is being written, which is what turns `call` into `invoke`.
    invoke: Option<(String, String)>,
    /// Whether the function being emitted has a landing pad, and so needs a
    /// personality, a slot to keep the pad's value in, and honest attributes.
    has_pads: bool,
    /// Whether anything in the module named a personality, which is what the
    /// `declare` for it waits on.
    personality_used: bool,
    /// The pads a `throw` in this body branches to rather than unwinds into.
    ///
    /// A `landingpad` may be entered only from an unwind edge, so a pad
    /// something branches to is written in two halves: the pad itself, which
    /// the unwinder enters and which takes the exception object apart, and a
    /// `.body` label after it that both ways in reach. `fast_throws` is what
    /// says which pads need the second half.
    fast_pads: std::collections::BTreeSet<BlockId>,
    /// Whether anything in the module threw that way, which is what the two
    /// `external global` lines wait on.
    direct_throw_used: bool,
    /// The exception a handler being inlined at a `throw` is holding: the
    /// value and its element operations, as the emitter wrote them at the
    /// store one instruction earlier.
    ///
    /// While it is set, a read of the current exception is answered from these
    /// rather than from the thread-local pair. That is the whole of the fold:
    /// the operations are a constant here and are not there.
    exc_known: Option<(String, String)>,
    /// The bodies an exception can leave, which are the ones that must not
    /// claim `nounwind`.
    unwinding: Arc<HashSet<String>>,
    /// The class fields held in 32 bits, by class and then by index:
    /// `integer::storage::fields`.
    narrow: Arc<HashMap<String, Vec<bool>>>,
    /// Whether any function in the module needed the attribute set without
    /// `nounwind` in it.
    unwind_attr_used: bool,
    browser_turn_used: bool,
    /// The wasm modules, already compiled: their IR, the calls that start them
    /// and the wrappers a trap can leave.
    wasm_ir: String,
    wasm_inits: Arc<[String]>,
    wasm_unwinding: Vec<String>,
    /// One registration per addon, called from the entry before anything the
    /// program wrote runs, in the order the loader reached them.
    napi_inits: Arc<[String]>,
    /// The wrappers, which are bodies the MIR has never seen and every one of
    /// which can throw.
    napi_unwinding: Vec<String>,
    /// A constant per field name a conversion reads or writes, so a layout
    /// crossing twice names each of them once.
    napi_keys: HashMap<String, String>,
    /// One conversion function per type a promise across this boundary
    /// carries, because a settle happens in a turn of the loop and the
    /// wrapper that made the promise has returned by then.
    napi_settles: HashMap<String, usize>,
    /// One `napi_callback` per signature a function of the program's crosses
    /// under. Per signature and not per closure, because Node-API's function
    /// carries a `void *` and what varies between two closures is that.
    napi_callbacks: HashMap<String, usize>,
    /// The scope a conversion closes on the way out of a throw. `%mark` inside
    /// a wrapper, and whatever local a member read opened its own scope into.
    napi_mark: String,
    /// Precomputed live descendants of each class (including itself), in
    /// `class_order`, shared across parallel workers.
    descendants_cache: std::sync::Arc<HashMap<String, Vec<String>>>,
}

/// LLVM name for a local's slot.
/// The stack slot a body keeps a frozen binding's payload pointer in.
fn frozen_payload_slot(global: &str) -> String {
    format!("%\"payload.{global}\"")
}

fn slot(l: LocalId) -> String {
    format!("%l{l}")
}

fn ta_len_slot(l: LocalId) -> String {
    format!("%ta.len.{l}")
}

fn ta_data_slot(l: LocalId) -> String {
    format!("%ta.data.{l}")
}

/// The type a parameter is declared with. A `void` one is the pointer an
/// `undefined` is, `(x: void) => ...` being a function a program may write
/// and call with one; `void` is a type only in result position.
fn param_ll(d: &LocalDecl, r: Repr) -> &'static str {
    if d.boxed {
        return "ptr";
    }
    match d.ty {
        Ty::Void => "ptr",
        _ => d.ty.ll_repr(r),
    }
}

fn label(b: BlockId) -> String {
    format!("bb{b}")
}

/// Where a landing pad parks the `{ ptr, i32 }` the unwinder hands it, so a
/// `resume` in a later block can hand it back without the value being threaded
/// through the graph as an SSA name. `mem2reg` removes the slot again.
const EH_SLOT: &str = "%eh.slot";

impl<'a> Emitter<'a> {
    pub fn new(a: &'a Analysis, strings: &'a [String]) -> Emitter<'a> {
        Emitter {
            a,
            strings,
            out: String::new(),
            body: String::new(),
            tmp: 0,
            invoke: None,
            has_pads: false,
            fast_pads: std::collections::BTreeSet::new(),
            direct_throw_used: false,
            exc_known: None,
            personality_used: false,
            unwinding: Arc::new(HashSet::default()),
            narrow: Arc::new(HashMap::default()),
            unwind_attr_used: false,
            browser_turn_used: false,
            wasm_ir: String::new(),
            wasm_inits: Arc::from([]),
            wasm_unwinding: Vec::new(),
            napi_inits: Arc::from([]),
            napi_unwinding: Vec::new(),
            napi_keys: HashMap::default(),
            napi_settles: HashMap::default(),
            napi_callbacks: HashMap::default(),
            napi_mark: "%mark".to_string(),
            descendants_cache: Arc::new(HashMap::default()),
            used_rt: BTreeSet::new(),
            function_properties: true,
            drains_loop: true,
            sets_exit_code: false,
            globals: String::new(),
            static_closures: BTreeSet::new(),
            intrinsics: BTreeSet::new(),
            word_division_used: false,
            envs: Arc::new(Vec::new()),
            target_attributes: String::new(),
            env_representative: Arc::from([]),
            direct_closure_envs: Arc::new(HashSet::default()),
            frames: Arc::new(Vec::new()),
            fn_thunks: BTreeSet::new(),
            fn_meta: Vec::new(),
            cyclic: Arc::new(crate::own::cycles::Cyclic::default()),
            witnesses: Arc::new(std::collections::BTreeMap::new()),
            bound_plans: Arc::new(HashMap::default()),
            view_plain_only: Arc::new(HashSet::default()),
            view_no_desc: Arc::new(HashSet::default()),
            bound_disp_tables: BTreeSet::new(),
            bound_lookup_fns: BTreeSet::new(),
            bound_desc_fns: BTreeSet::new(),
            iface_const_singletons: BTreeSet::new(),
            views: Arc::new(std::collections::BTreeMap::new()),
            recasts: Arc::new(std::collections::BTreeMap::new()),
            live_classes: Arc::new(rustc_hash::FxHashSet::default()),
            live_shapes: None,
            live_bodies: Arc::new(rustc_hash::FxHashSet::default()),
            live_builtins: None,
            live_descs: None,
            layouts: None,
            compact_descs: None,
            is_elf: !a.target.wasm && cfg!(target_os = "linux"),
            compact_rc: false,
            inline_iface_rc: false,
            desc_id_local: None,
            last_desc_id_bare: None,
            vdrops: BTreeSet::new(),
            desc_types: Arc::from([]),
            layout_to_desc: Arc::from([]),
            inline_desc_ids: Arc::new(rustc_hash::FxHashSet::default()),
            closure_inline_lid: None,
            desc_tests: BTreeSet::new(),
            static_strings: std::collections::BTreeMap::new(),
            used_strings: BTreeSet::new(),
            used_str_index: false,
            used_str_char_code_at: false,
            used_promote_unk: false,
            used_promote_obj: false,
            used_promote_head: false,
            used_arr_unk_at: false,
            used_arr_unk_store: false,
            used_arr_unk_push: false,
            used_arr_unk_push_plain: false,
            used_arr_unk_next: false,
            used_arr_view_get: false,
            used_arr_view_set: false,
            used_iter_next_slot: false,
            used_shape_view_ops: false,
            used_rec_match: [false; 4],
            rc_check: false,
            retains: std::collections::BTreeMap::new(),
            fast_math: false,
            drops: std::collections::BTreeMap::new(),
            drop_dedup: Arc::new(HashMap::default()),
            fin_dedup: Arc::new(HashMap::default()),
            finalizes: std::collections::BTreeMap::new(),
            into_region: None,
            region_closed: false,
            cells: std::collections::BTreeMap::new(),
            clones: std::collections::BTreeMap::new(),
            clone_roots: Vec::new(),
            clone_exacts: std::collections::BTreeMap::new(),
            unknown_roots: Vec::new(),
            memo_free: std::collections::HashSet::new(),
            shares: std::collections::BTreeMap::new(),
            publishes: std::collections::BTreeMap::new(),
            publish_exacts: std::collections::BTreeMap::new(),
            publish_refusals: std::collections::BTreeMap::new(),
            union_tables: std::collections::BTreeSet::new(),
            builds_unknown: false,
            drains_port: false,
            starts_worker_by_value: false,
            builds_sql_cell: false,
            ffi_pools: std::collections::HashMap::new(),
            sql_cell_tags_written: false,
            unknown_tags_written: false,
            pending_globals: Vec::new(),
            deferred_globals: std::collections::BTreeMap::new(),
            parallel_worker: false,
            missed_tbaa: BTreeSet::new(),
            order_maps: HashMap::default(),
            switch_tables: HashSet::default(),
            rest_names: HashMap::default(),
            tbaa: Arc::new(HashMap::default()),
            bigint_slots: std::collections::BTreeSet::new(),
            intl_slots: std::collections::BTreeSet::new(),
            rt_eops_used: std::collections::BTreeSet::new(),
            frame_allocas: Vec::new(),
            integer_storage: Vec::new(),
            integer_returns: Arc::new(crate::integer::storage::Returns::default()),
            frozen_payloads: HashSet::default(),
            plain_unk_arrays: HashSet::default(),
            eops: std::collections::BTreeMap::new(),
            value_ops: std::collections::BTreeMap::new(),
            global_ll: Arc::new(HashMap::default()),
            thread_globals: Arc::new(HashSet::default()),
            lands_in: None,
        }
    }

    /// Returns all runtime function and element-ops global names referenced by
    /// the emitted module (used for modular runtime component selection, target
    /// refusals, ICU surface detection, and system library linking).
    pub fn runtime_symbols(&self) -> Vec<String> {
        let mut out: Vec<String> = self.used_rt.iter().map(|s| (*s).to_string()).collect();
        out.extend(self.rt_eops_used.iter().cloned());
        out.sort();
        out.dedup();
        out
    }

    /// Define the module's globals, each holding what `build::global_init`
    /// says a binding reads before main assigns it.
    pub fn globals_of(&mut self, defs: &[(String, &'static str, String, bool)]) {
        let global_ll = Arc::make_mut(&mut self.global_ll);
        let thread_globals = Arc::make_mut(&mut self.thread_globals);
        for (name, ll, init, per_thread) in defs {
            // A worker's own module bindings are the thread's rather than the
            // program's, which is the whole of shared-nothing at this level:
            // two workers running one file get two of everything it binds and
            // no write of one is visible to the other.
            //
            // `localexec` because the module being written is always an
            // executable's: the variable is `internal` and lives in the main
            // program's own TLS block, so the access is a `%fs:` displacement
            // rather than a call into the dynamic loader.
            let tls = if *per_thread { "thread_local(localexec) " } else { "" };
            let _ = writeln!(self.globals, "@{name} = internal {tls}global {ll} {init}");
            global_ll.insert(name.clone(), ll);
            if *per_thread {
                thread_globals.insert(name.clone());
            }
        }
    }

    /// The wasm modules this program names, compiled before anything here
    /// runs. Their bodies are IR of their own, so what the emitter needs is
    /// the text, the helpers they call and which of their entry points can
    /// leave an exception behind.
    /// The two alias sets a wasm memory access uses.
    ///
    /// The bytes share `ts.elem.view` with every typed array, because a
    /// program reaches a wasm memory through exactly those and the two have to
    /// be seen as the same storage. The header is a separate allocation and
    /// gets a set of its own, which is what lets LLVM hoist the length and the
    /// data pointer out of a loop that writes bytes.
    pub fn wasm_tbaa(&mut self) -> (String, String) {
        (self.tbaa("ts.elem.view"), self.tbaa("ts.wasm.header"))
    }

    /// Where a tuple of these element types lives, for the wasm emitter,
    /// which writes an export's several results into one without the MIR.
    pub fn tuple_layout(&self, items: &[Ty]) -> Option<crate::wasm::TupleLayout> {
        let shape = *self.a.tuple_shape.get(items)?;
        let owner = FieldOwner::Tuple(shape);
        Some(crate::wasm::TupleLayout { shape, size: self.layout_size(&owner), kind: self.kind_word(&owner) })
    }

    pub fn set_wasm(&mut self, w: crate::wasm::Emitted, inits: Vec<String>) {
        self.wasm_ir = w.ir;
        self.wasm_inits = Arc::from(inits);
        self.wasm_unwinding = w.unwinding;
        for r in w.rt_used {
            self.rt_used(r);
        }
        self.intrinsics.extend(w.intrinsics);
        if w.unwinds {
            self.unwind_attr_used = true;
        }
        // A `try_table` is a landing pad, and a pad needs the routine that
        // selects one. It is the same personality every TypeScript body uses,
        // so a program with both declares it once.
        if w.personality {
            self.personality_used = true;
        }
    }

    fn t(&mut self) -> String {
        self.tmp += 1;
        format!("%t{}", self.tmp)
    }

    fn line(&mut self, s: impl AsRef<str>) {
        self.body.push_str("  ");
        self.body.push_str(s.as_ref());
        self.body.push('\n');
    }

    fn line_fmt(&mut self, args: std::fmt::Arguments<'_>) {
        self.body.push_str("  ");
        let _ = std::fmt::Write::write_fmt(&mut self.body, args);
        self.body.push('\n');
    }

    fn cont_label(&mut self) -> String {
        self.tmp += 1;
        format!("cont{}", self.tmp)
    }

    /// Write a call, as an `invoke` where the terminator being emitted carries
    /// an unwind edge. `invoke` is itself a terminator, so what follows it goes
    /// in the block it returns to, and that label is opened here.
    fn call_line(&mut self, head: &str, tail: &str) {
        match self.invoke.take() {
            None => self.line_fmt(format_args!("{head}call {tail}")),
            Some((cont, pad)) => {
                self.line_fmt(format_args!("{head}invoke {tail} to label %{cont} unwind label %{pad}"));
                let _ = writeln!(self.body, "{cont}:");
            }
        }
    }

    fn rt_used(&mut self, name: &'static str) {
        self.used_rt.insert(name);
    }

    fn str_sym(&mut self, i: usize) -> String {
        self.used_strings.insert(i);
        format!("@.str.{i}")
    }

    /// Representative `%Env.*` IDs actually referenced by live bodies,
    /// coroutine frames, or the cycle table. Pruning dead and duplicate
    /// environment types keeps the preamble small across sharded modules.
    fn collect_live_envs(&self, bodies: &[Body]) -> BTreeSet<u32> {
        let mut live = BTreeSet::new();
        let rep = |id: u32| self.env_representative.get(id as usize).copied().unwrap_or(id);
        let visit_place = |p: &Place, live: &mut BTreeSet<u32>| {
            if let Place::Field { owner: FieldOwner::Env(e), .. } = p {
                live.insert(rep(*e));
            }
        };
        let visit_op = |o: &Operand, live: &mut BTreeSet<u32>| {
            if let Some(p) = o.place() {
                visit_place(p, live);
            }
        };
        let visit_rv = |rv: &RValue, live: &mut BTreeSet<u32>| match rv {
            RValue::Closure { env_shape, env, .. } => {
                live.insert(rep(*env_shape));
                for o in env {
                    visit_op(o, live);
                }
            }
            RValue::Member { env_shape, of, .. } => {
                live.insert(rep(*env_shape));
                visit_op(of, live);
            }
            RValue::Load(p) => visit_place(p, live),
            RValue::Use(o)
            | RValue::Unary(_, o)
            | RValue::Cast { val: o, .. }
            | RValue::Len(o)
            | RValue::NewCell(o)
            | RValue::Box(o, _) => visit_op(o, live),
            RValue::Binary(_, l, r) => {
                visit_op(l, live);
                visit_op(r, live);
            }
            RValue::Object { fields, .. } => {
                for o in fields {
                    visit_op(o, live);
                }
            }
            RValue::New { args, .. }
            | RValue::Call { args, .. }
            | RValue::Array { items: args, .. } => {
                for o in args {
                    visit_op(o, live);
                }
            }
            _ => {}
        };
        for b in bodies {
            if let Some(e) = b.env_shape {
                live.insert(rep(e));
            }
            for blk in &b.blocks {
                for s in &blk.stmts {
                    match &s.kind {
                        StmtKind::Assign(p, rv) => {
                            visit_place(p, &mut live);
                            visit_rv(rv, &mut live);
                        }
                        StmtKind::Eval(rv) => visit_rv(rv, &mut live),
                        StmtKind::Dup(o) | StmtKind::Drop(o) => visit_op(o, &mut live),
                        StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                    }
                }
                match &blk.term {
                    Term::Call { dest, args, .. } => {
                        if let Some(p) = dest {
                            visit_place(p, &mut live);
                        }
                        for o in args {
                            visit_op(o, &mut live);
                        }
                    }
                    Term::Await { promise, dest, .. } => {
                        visit_op(promise, &mut live);
                        if let Some(p) = dest {
                            visit_place(p, &mut live);
                        }
                    }
                    Term::If { cond, .. } => visit_op(cond, &mut live),
                    Term::Switch { scrutinee, .. } => visit_op(scrutinee, &mut live),
                    Term::Return(Some(o)) => visit_op(o, &mut live),
                    Term::Yield { value, .. } | Term::Throw { value, .. } => {
                        visit_op(value, &mut live);
                    }
                    _ => {}
                }
            }
        }
        for frame in self.frames.iter() {
            for held in frame {
                if let Some(e) = held.env {
                    live.insert(rep(e));
                }
            }
        }
        for entry in &self.cyclic.table {
            if let Some(FieldOwner::Env(e)) = entry {
                live.insert(rep(*e));
            }
        }
        for owner in self.cyclic.id.keys() {
            if let FieldOwner::Env(e) = owner {
                live.insert(rep(*e));
            }
        }
        live
    }

    // ------------------------------------------------------------ module

    pub fn analyse_cycles(&mut self, bodies: &[Body], fresh_descs: &[Ty]) {
        self.env_representative = Arc::from(crate::mir::env_representatives(&self.envs));
        self.direct_closure_envs = Arc::new(self.compute_direct_closure_envs(bodies));
        self.desc_types = if let Some(ref d) = self.compact_descs {
            Arc::from(d.as_slice())
        } else {
            Arc::from(described_types(bodies, self.a, fresh_descs))
        };
        self.function_properties = reaches_helper(bodies, |name| name.starts_with("ts_function_property_"));
        let live_desc_vec: Vec<Ty> = self.desc_types.iter().filter(|t| self.desc_live(t)).cloned().collect();
        self.cyclic = Arc::new(crate::own::cycles::analyse(
            self.a,
            bodies,
            &self.envs,
            &live_desc_vec,
            &self.witnesses,
            self.function_properties,
            self.layouts.as_deref(),
        ));
    }

    fn layout_id(&self, owner: &FieldOwner) -> Option<u32> {
        self.layouts
            .as_deref()
            .map_or_else(|| self.a.layout_id(owner), |m| m.layout_id(owner))
    }

    fn class_id_range(&self, class: &str) -> Option<(u32, u32)> {
        self.layouts
            .as_deref()
            .map_or_else(|| self.a.class_id_range(class), |m| m.class_id_range(class))
    }

    fn layout_ids(&self) -> u32 {
        self.layouts
            .as_deref()
            .map_or_else(|| self.a.layout_ids(), |m| m.layout_ids())
    }

    fn cold_section(&self) -> &'static str {
        if self.is_elf {
            " section \".text.unlikely\""
        } else {
            ""
        }
    }

    /// Single-slot non-cell `Ty::Fn` environment shapes that are only ever
    /// built by `ClosureKind::Fresh` / `ClosureKind::Adapter` and never written
    /// after construction: store the captured `TsClosureRef*` directly in
    /// `TsClosure.env` with `@ts_closure_drop` as `edrop`, eliminating both
    /// the 8-byte `%Env` heap allocation and the indirection load on every call.
    fn compute_direct_closure_envs(&self, bodies: &[Body]) -> HashSet<u32> {
        let mut eligible: HashSet<u32> = self
            .envs
            .iter()
            .enumerate()
            .filter_map(|(i, slots)| {
                (slots.len() == 1
                    && !slots[0].cell
                    && slots[0].ll == "ptr"
                    && matches!(slots[0].ty.inner(), Ty::Fn(_)))
                .then_some(i as u32)
            })
            .collect();
        if eligible.is_empty() {
            return eligible;
        }
        let disqualify_place = |p: &Place, eligible: &mut HashSet<u32>| {
            if let Place::Field { owner: FieldOwner::Env(e), .. } = p {
                eligible.remove(e);
            }
        };
        let disqualify_rv = |rv: &RValue, eligible: &mut HashSet<u32>| match rv {
            RValue::Closure { env_shape, env, kind, .. } => {
                if !matches!(kind, ClosureKind::Fresh | ClosureKind::Adapter) || env.len() != 1 {
                    eligible.remove(env_shape);
                }
            }
            RValue::Member { env_shape, .. } => {
                eligible.remove(env_shape);
            }
            _ => {}
        };
        for b in bodies {
            for blk in &b.blocks {
                for st in &blk.stmts {
                    match &st.kind {
                        StmtKind::Assign(p, rv) => {
                            disqualify_place(p, &mut eligible);
                            disqualify_rv(rv, &mut eligible);
                        }
                        StmtKind::Eval(rv) => disqualify_rv(rv, &mut eligible),
                        StmtKind::Dup(_)
                        | StmtKind::Drop(_)
                        | StmtKind::StorageLive(_)
                        | StmtKind::StorageDead(_) => {}
                    }
                }
                match &blk.term {
                    Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } => {
                        disqualify_place(p, &mut eligible);
                    }
                    _ => {}
                }
            }
        }
        eligible
    }

    pub fn module(&mut self, bodies: &[Body], module_name: &str) -> String {
        self.module_inner(bodies, None, module_name)
    }

    pub fn module_consuming(&mut self, mut bodies: Vec<Body>, module_name: &str) -> String {
        let mut owned = std::mem::take(&mut bodies);
        self.module_inner(&[], Some(&mut owned), module_name)
    }

    fn module_inner(&mut self, shared_bodies: &[Body], owned_bodies: Option<&mut Vec<Body>>, module_name: &str) -> String {
        let phase = std::env::var_os("TSLLVM_PHASES").is_some();
        let t_emit = std::time::Instant::now();
        let bodies: &[Body] = match owned_bodies.as_deref() {
            Some(v) => v.as_slice(),
            None => shared_bodies,
        };
        self.precompute_descendants();
        self.used_str_char_code_at = reaches_helper(bodies, |name| name == "ts_str_char_code_at");
        self.integer_returns = Arc::new(crate::integer::storage::returns(bodies));
        let mut narrow = HashMap::default();
        for (class, index) in crate::integer::storage::fields(bodies, self.a, &self.integer_returns, &self.witnesses, &self.envs) {
            let Some(info) = self.a.classes.get(&class) else { continue };
            let bits = narrow.entry(class).or_insert_with(|| vec![false; info.fields.len()]);
            if let Some(b) = bits.get_mut(index as usize) {
                *b = true;
            }
        }
        self.narrow = Arc::new(narrow);
        self.drains_loop = drains_loop(bodies);
        self.sets_exit_code = reaches_helper(bodies, |n| n == "ts_set_exit_code");
        // A clone that can reach an `unknown` reads the encoding too, and it
        // does so through a walk handed as a pointer rather than a call.
        self.builds_unknown = builds_unknown(bodies) || self.reaches_unknown(clone_roots_in(bodies));
        self.builds_sql_cell = builds_sql_cell(bodies);
        self.drains_port = reaches_helper(bodies, |n| {
            matches!(n, "ts_port_receive_num" | "ts_port_receive_ptr" | "ts_port_has_message")
        });
        self.starts_worker_by_value = reaches_helper(bodies, |n| n == "ts_worker_new_at");
        self.init_inline_desc_tables();
        self.precompute_bound_slots();
        let desc_types = Arc::clone(&self.desc_types);
        let desc_ops: Vec<_> = desc_types.iter()
            .map(|ty| {
                if self.desc_live(ty) {
                    format!("ptr {}", self.elem_ops_symbol(ty))
                } else {
                    "ptr null".to_string()
                }
            }).collect();
        let mut m = String::new();
        let _ = writeln!(m, "; ModuleID = '{module_name}'");
        m.push_str(PRELUDE);
        let _ = writeln!(m, "@tsi_desc_count = constant i32 {}", desc_ops.len());
        let _ = writeln!(m, "@tsi_desc_ops = constant [{} x ptr] [{}]", desc_ops.len(), desc_ops.join(", "));
        if !self.layout_to_desc.is_empty() {
            let entries: Vec<String> = self.layout_to_desc.iter().map(|id| format!("i64 {id}")).collect();
            let _ = writeln!(m, "@tsi_layout_to_desc_count = hidden constant i32 {}", self.layout_to_desc.len());
            let _ = writeln!(m, "@tsi_layout_to_desc = hidden constant [{} x i64] [{}]", self.layout_to_desc.len(), entries.join(", "));
        }
        m.push_str(&self.desc_id_body());

        m.push_str(&self.desc_resolve_body());
        m.push_str(&self.desc_identity_body());
        m.push_str(&self.desc_assignable_body());
        if self.drains_loop {
            let guard = self.guard_body();
            m.push_str(&guard);
        }

        // The function table `runtime/core.c` looks a code pointer up in, of
        // the functions this module defines.
        if !self.fn_meta.is_empty() {
            let defined: BTreeSet<String> = bodies.iter().map(|b| b.name.clone())
                .chain(self.fn_thunks.iter().map(|k| format!("ts.{k}.thunk")))
                .collect();
            let used = &mut self.used_strings;
            let rows: Vec<String> = self.fn_meta.iter().filter(|(sym, _)| defined.contains(sym)).map(|(sym, m)| {
                used.insert(m.name as usize);
                let base = m.base.map_or("null".to_string(), |b| {
                    used.insert(b as usize);
                    format!("@.str.{b}")
                });
                format!("{{ ptr, ptr, i64, i64, ptr }} {{ ptr @{sym}, ptr @.str.{}, i64 {}, i64 {}, ptr {base} }}", m.name, m.length, m.kind as i64)
            }).collect();
            let _ = writeln!(m, "@ts.fn.meta.rows = private constant [{} x {{ ptr, ptr, i64, i64, ptr }}] [{}]", rows.len(), rows.join(", "));
            let _ = writeln!(m, "@ts_fn_meta_table = global ptr @ts.fn.meta.rows");
            let _ = writeln!(m, "@ts_fn_meta_count = global i64 {}", rows.len());
        }

        let live_envs = self.collect_live_envs(bodies);

        // Structural layouts, then nominal ones. A polymorphic class carries a
        // vtable pointer in field zero, which is why every field index the MIR
        // names is shifted by one for those classes and not for the rest.
        for (i, sh) in self.a.shapes.iter().enumerate() {
            let mut fields: Vec<&str> = sh.fields.iter().map(|f| f.ty.ll_held(f.repr)).collect();
            // The presence word, after the fields so no index the MIR names
            // moves. `tracks_presence` says which layouts have one and why.
            let words = crate::infer::shape_presence_words(self.a, i as u32);
            fields.extend(std::iter::repeat_n("i32", words as usize));
            if crate::infer::shape_order_slot(self.a, i as u32).is_some() {
                fields.push("i32");
            }
            if let Some((_, words)) = crate::infer::shape_log(self.a, i as u32) {
                fields.extend(std::iter::repeat_n("i32", words as usize));
            }
            if crate::infer::shape_rest_slot(self.a, i as u32).is_some() {
                fields.push("ptr");
            }
            let _ = writeln!(m, "%S.{i} = type {{ {} }}", fields.join(", "));
        }
        for (layout, tys) in tuple_layouts(self.a) {
            let _ = writeln!(m, "%T.{layout} = type {{ {} }}", tys.join(", "));
        }
        for &i in &live_envs {
            if let Some(fields) = self.envs.get(i as usize) {
                let f = if fields.is_empty() {
                    "i8".to_string()
                } else {
                    fields.iter().map(|f| f.ll).collect::<Vec<_>>().join(", ")
                };
                let _ = writeln!(m, "%Env.{i} = type {{ {f} }}");
            }
        }
        for (i, fields) in self.frames.iter().enumerate() {
            let f = if fields.is_empty() {
                "i8".to_string()
            } else {
                fields.iter().map(|f| f.ll).collect::<Vec<_>>().join(", ")
            };
            let _ = writeln!(m, "%AFrame.{i} = type {{ {f} }}");
        }
        for name in &self.a.layout_order {
            let c = &self.a.classes[name];
            let mut fields: Vec<&str> = Vec::new();
            if c.polymorphic {
                fields.push("ptr");
            }
            fields.extend(std::iter::repeat_n("i32", c.presence_words as usize));
            if c.open {
                fields.push("ptr");
            }
            fields.extend(self.class_field_lls(name));
            let _ = writeln!(m, "%C.{} = type {{ {} }}", c.name, fields.join(", "));
        }
        for name in self.a.class_order.clone() {
            let c = self.a.classes[&name].clone();
            if !c.polymorphic || !self.live(&name) {
                continue;
            }
            // Slot zero is the release and slot one the finaliser, which is
            // the same work without the count: a base-typed pointer has to run
            // the derived class's either way, or it releases the wrong fields
            // and hands the allocator the wrong size.
            //
            // Two entries rather than one because the count is the same
            // instruction for every class and the fields are not. `emit_release`
            // decrements inline and reaches slot one only on the release that
            // took the count to zero, so a live object costs no call at all and
            // the pair around a borrowed receiver folds away.
            let owner = FieldOwner::Class(c.name.clone());
            let mut entries = vec![
                format!("ptr @{}", self.layout_drop(&owner)),
                format!("ptr @{}", self.layout_finalize(&owner)),
            ];
            entries.extend(c.vslots.iter().map(|slot| {
                // A member declared with no body has a signature and no
                // symbol. The class carrying one cannot be instantiated, so
                // nothing ever loads this entry; naming the symbol anyway
                // emitted a module that would not assemble.
                if c.abstract_members.contains(slot) {
                    return "ptr null".to_string();
                }
                match self.a.slot_impl(&c.name, slot) {
                    Some(symbol)
                        if self.live_bodies.is_empty()
                            || self.live_bodies.contains(symbol.trim_start_matches('@')) =>
                    {
                        format!("ptr {symbol}")
                    }
                    _ => "ptr null".to_string(),
                }
            }));
            // A class a published value can reach keeps its exact publish
            // walk one word in front of slot zero, behind an alias that names
            // slot zero, so every other slot keeps its index. A walk over a
            // base-typed value is then one load and one call where it was a
            // comparison with every subclass's vtable, and a syntax tree's
            // base has hundreds.
            if self.publish_slot(&c.name) {
                let walk = publish_exact_symbol_of(&c.name);
                self.publish_exacts.insert(walk.clone(), c.name.clone());
                let n = entries.len();
                let _ = writeln!(
                    m,
                    "@vt.{name}.full = internal constant {{ ptr, [{n} x ptr] }} {{ ptr @{walk}, [{n} x ptr] [{}] }}, align 8\n@vt.{name} = internal alias [{n} x ptr], getelementptr inbounds ({{ ptr, [{n} x ptr] }}, ptr @vt.{name}.full, i32 0, i32 1)",
                    entries.join(", "),
                    name = c.name,
                );
                continue;
            }
            let _ = writeln!(
                m,
                "@vt.{} = internal constant [{} x ptr] [{}]",
                c.name,
                entries.len(),
                entries.join(", ")
            );
        }

        // One matcher per pattern the program wrote. They are leaves: no
        // allocation, nothing counted, nothing that can unwind, so none of the
        // machinery a body goes through applies and they are written as IR
        // directly.
        for (i, re) in self.a.regexes.iter().enumerate() {
            if crate::regex::emit::needs_decoder(re) {
                self.rt_used("ts_re_cp");
            }
            if crate::regex::emit::first_byte(re).is_some() {
                self.rt_used("ts_re_skip");
            }
            if re.backtrack || crate::regex::emit::needs_decoder(re) {
                self.rt_used("ts_re_lre_find");
            }
            self.rt_used("ts_str_flatten");
            self.rt_used("ts_str_bytes");
            m.push_str(&crate::regex::emit::matcher(re, &format!("ts.re.{i}")));
        }

        // Every wasm module the program imports, as the functions a call to it
        // goes to. Written before the bodies because a body may call one.
        m.push_str(&self.wasm_ir);

        // Every Node-API addon it imports: the registration that runs before
        // the program's first statement, and one wrapper per export. Written
        // here for the same reason.
        let napi = self.napi_module();
        m.push_str(&napi);

        // `s[i]`, inline. The whole of it for a string that is already flat
        // and all ASCII is a load and an index into the shared characters, and
        // the call it replaces cost more than the work: a scan was three times
        // bun and the call was all of the difference. Anything else is the
        // runtime's, which this tails into.
        if self.used_str_index {
            self.rt_used("ts_str_index");
            self.intrinsics.insert("declare i64 @llvm.fptosi.sat.i64.f64(double)".into());
            m.push_str("\n@tsi_ascii_strs = external global [128 x %TsString]\n");
            m.push_str(&str_index_thunk());
        }
        if self.used_str_char_code_at {
            self.rt_used("ts_str_char_code_at");
            self.intrinsics.insert("declare i64 @llvm.fptosi.sat.i64.f64(double)".into());
            m.push_str(&str_char_code_at_thunk());
        }

        let views = Arc::clone(&self.views);
        for (&view, arms) in views.as_ref() {
            m.push_str(&self.view_function(view, arms));
        }

        // After the witness tables, because writing a traversal
        // asks for the releases of whatever the layout holds and those are
        // collected the same way the rest are.
        let traces = self.trace_table();
        m.push_str(&traces);

        // `Error` is synthesised when the program uses it without declaring
        // one, and its constructor is small enough to write out directly.
        if self.a.builtin_error {
            // The message is kept by the Error, so the Error takes a reference
            // of its own. A constructor written in the language does this
            // through the ordinary field-store rule; this one is written out by
            // hand and has to say so.
            self.rt_used("ts_str_dup");
            // Subclassing `Error` makes it polymorphic, which puts the vtable
            // pointer in slot zero and pushes `message` one along. Storing
            // through the bare `this` wrote the message over the vtable, and
            // the first virtual call after that jumped into a string.
            // `name` is the second field alphabetically, and it holds the
            // literal the builder interned. A literal's count is zero and
            // stays zero, so it needs no reference taken and a subclass
            // assigning over it releases nothing.
            let empty = self
                .strings
                .iter()
                .position(|s| s.is_empty())
                .map_or("null".to_string(), |i| self.str_sym(i));
            // `(message?: string, options?: ErrorOptions)`, both optional
            // and so followed by the count every call appends. A message
            // left off is the empty string, which is what node's `message`
            // is then; an options object with a `cause` in it is kept as
            // the error's own, and the layout it is read from is the one
            // `ErrorOptions` names, whose one field is `cause`.
            let options = match self.a.classes.get("Error").and_then(|c| c.ctor.as_ref()).and_then(|p| p.get(1)) {
                Some(t) => match t.inner() {
                    Ty::Shape(i) => Some(*i),
                    _ => None,
                },
                None => None,
            };
            let dup_unknown = self.tagged_retain(&Ty::Unknown).expect("unknown has a retain");
            let mut subs = vec!["Error".to_string()];
            subs.extend(self.a.synth_errors.clone());
            // The subclasses beside it, each storing its own name so that
            // `new RangeError("x").name` is `"RangeError"` rather than the
            // `"Error"` an inherited constructor would have written.
            for sub in subs {
                if sub == "SuppressedError" || sub == crate::infer::decl::ERRNO_ERROR { continue; }
                self.rt_used("ts_str_dup");
                let slot = self.field_bias(&FieldOwner::Class(sub.clone()));
                let name = self
                    .strings
                    .iter()
                    .position(|s| *s == sub)
                    .map_or("null".to_string(), |i| self.str_sym(i));
                if sub == "DOMException" {
                    let default_name = self.strings.iter().position(|s| s == "Error")
                        .map_or("null".to_string(), |i| self.str_sym(i));
                    let _ = write!(m,
                        "\ndefine void @ts.DOMException.ctor(ptr %arg.this, ptr %m, ptr %n, i64 %argc) #0 {{\nentry:\n  \
                         %hasm = icmp ne ptr %m, null\n  \
                         %message = select i1 %hasm, ptr %m, ptr {empty}\n  \
                         %hasn = icmp ne ptr %n, null\n  \
                         %name = select i1 %hasn, ptr %n, ptr {default_name}\n  \
                         call void @ts_str_dup(ptr %message)\n  \
                         call void @ts_str_dup(ptr %name)\n  \
                         %mp = getelementptr inbounds %C.DOMException, ptr %arg.this, i32 0, i32 {slot}\n  \
                         store ptr %message, ptr %mp\n  \
                         %np = getelementptr inbounds %C.DOMException, ptr %arg.this, i32 0, i32 {}\n  \
                         store ptr %name, ptr %np\n  ret void\n}}\n", slot + 1);
                    continue;
                }
                let counted = self.unknown_counted_tag();
                let dup_cause = if !self.rc_check && counted < 8 {
                    let cmp = if self.num_inline() { "icmp sgt" } else { "icmp ne" };
                    format!(
                        "%cz = ptrtoint ptr %c to i64\n  \
                         %ctag = and i64 %cz, 7\n  \
                         %ccnt = icmp uge i64 %ctag, {counted}\n  \
                         %cptr = {cmp} i64 %cz, 0\n  \
                         %cneed = and i1 %cptr, %ccnt\n  \
                         br i1 %cneed, label %cdup, label %cstore\n\
                         cdup:\n  \
                         call void @{dup_unknown}(ptr %c)\n  \
                         br label %cstore\n\
                         cstore:\n  "
                    )
                } else {
                    format!("call void @{dup_unknown}(ptr %c)\n  ")
                };
                let cause = match options {
                    Some(o) => format!(
                        "  %hasopt = icmp ne ptr %o, null\n  \
                         br i1 %hasopt, label %opt, label %done\n\
                         opt:\n  \
                         %cp = getelementptr inbounds %S.{o}, ptr %o, i32 0, i32 0\n  \
                         %c = load ptr, ptr %cp\n  \
                         {dup_cause}\
                         %cf = getelementptr inbounds %C.{sub}, ptr %arg.this, i32 0, i32 {}\n  \
                         store ptr %c, ptr %cf\n  \
                         br label %done\n\
                         done:\n",
                        slot + 2
                    ),
                    None => String::new(),
                };
                let _ = write!(
                    m,
                    "\ndefine void @ts.{sub}.ctor(ptr %arg.this, ptr %m, ptr %o, i64 %argc) #0 {{\nentry:\n  \
                     %has = icmp ne ptr %m, null\n  \
                     %m1 = select i1 %has, ptr %m, ptr {empty}\n  \
                     call void @ts_str_dup(ptr %m1)\n  \
                     %msg = getelementptr inbounds %C.{sub}, ptr %arg.this, i32 0, i32 {slot}\n  \
                     store ptr %m1, ptr %msg\n  \
                     %np = getelementptr inbounds %C.{sub}, ptr %arg.this, i32 0, i32 {}\n  \
                     store ptr {name}, ptr %np\n{cause}  ret void\n}}\n",
                    slot + 1,
                );
            }
        }

        // A wasm function traps by throwing, and `unwinding_bodies` walks the
        // MIR, which a wasm body is not in. Without these seeds the caller of
        // an export keeps `nounwind`, and LLVM deletes the unwind edge of the
        // `try` around it along with the releases on it.
        let mut seeds: HashSet<String> = self
            .wasm_unwinding
            .iter()
            .chain(self.napi_unwinding.iter())
            .map(|w| w.trim_start_matches('@').to_string())
            .collect();
        // An instantiation runs before the program's first statement, and a
        // start function can trap there, so the entry body inherits it. An
        // addon's registration is the same: it runs there and it throws when
        // the file has no Node-API entry point.
        if !seeds.is_empty()
            && let Some(entry) = bodies.iter().find(|b| b.is_entry)
        {
            seeds.insert(entry.name.trim_start_matches('@').to_string());
        }
        // The implementations a vtable slot can reach, for the fixpoint. A
        // borrow of `self.a` rather than of `self`, so the closure and the
        // assignment do not overlap.
        let a = self.a;
        let virt = |class: &str, slot: u32| -> Vec<String> {
            let Some(ci) = a.classes.get(class) else { return Vec::new() };
            let Some(m) = slot.checked_sub(2).and_then(|i| ci.vslots.get(i as usize)) else {
                return Vec::new();
            };
            crate::infer::Infer::method_impls(a, class, m)
        };
        self.unwinding = Arc::new(crate::mir::unwinding_bodies(bodies, &seeds, &virt));
        let reaches_audio_worklet = reaches_helper(bodies, |n| n == "ts_audio_worklet_node");
        for name in self.fn_thunks.clone() {
            m.push_str(&self.fn_thunk(&name));
        }
        let can_parallel = bodies.len() >= 128
            && self.a.napi_fns.is_empty()
            && !bodies.iter().any(|b| {
                b.blocks.iter().any(|blk| {
                    blk.stmts.iter().any(|s| {
                        matches!(
                            &s.kind,
                            StmtKind::Assign(_, RValue::FfiPool(_)) | StmtKind::Eval(RValue::FfiPool(_))
                        )
                    })
                })
            });
        let max_workers = if bodies.len() > 4096 { 8 } else { 24 };
        let worker_count = if can_parallel {
            std::thread::available_parallelism().map_or(1, |n| n.get()).min(max_workers)
        } else {
            1
        };
        if phase {
            eprintln!("    emit/prep: {} ms (head={} bytes, workers={worker_count})", t_emit.elapsed().as_millis(), m.len());
        }
        if worker_count > 1 {
            match owned_bodies {
                Some(owned) => {
                    self.emit_bodies_parallel_mut(owned, worker_count, &live_envs, &mut m);
                }
                None => {
                    self.emit_bodies_parallel(shared_bodies, worker_count, &live_envs, &mut m);
                }
            }
        } else {
            match owned_bodies {
                Some(owned) => {
                    for b in owned.iter_mut() {
                        let text = self.function(b);
                        b.blocks = Vec::new();
                        b.locals = Vec::new();
                        for g in std::mem::take(&mut self.pending_globals) {
                            m.push_str(&g);
                        }
                        m.push_str(&text);
                    }
                    owned.clear();
                    owned.shrink_to_fit();
                }
                None => {
                    for b in shared_bodies {
                        let text = self.function(b);
                        // A body can ask for a constant while it is being written, and the
                        // constant cannot go inside it, so it lands here.
                        for g in std::mem::take(&mut self.pending_globals) {
                            m.push_str(&g);
                        }
                        m.push_str(&text);
                    }
                }
            }
        }
        if phase {
            eprintln!("    emit/bodies: {} ms ({} bytes)", t_emit.elapsed().as_millis(), m.len());
        }
        // Emit post-body helpers, globals, and metadata into a small tail
        // buffer, then append with `reserve_exact` so a large module buffer
        // never triggers a 2x capacity doubling after body emission.
        let mut head_and_bodies = std::mem::take(&mut m);

        // Every coroutine frame needs its release written: the spawner hands
        // the symbol to `ts_spawn`, which is the only thing that knows when
        // the task is over and the frame's contents can go.
        for i in 0..self.frames.len() as u32 {
            self.layout_drop(&FieldOwner::Frame(i));
        }
        m.push_str(&self.error_predicates());
        if self.drains_loop || self.personality_used {
            let protect = self.protect_body();
            m.push_str(&protect);
        }
        if !self.cyclic.is_empty() {
            let trace_len = self.cyclic.table.len();
            if self.used_promote_unk {
                self.rt_used("ts_obj_promote_if_cyclic");
                m.push_str(&promote_unk_thunk(trace_len));
            }
            if self.used_promote_obj {
                self.rt_used("ts_obj_promote_if_cyclic");
                m.push_str(&promote_obj_thunk(trace_len));
            }
            if self.used_promote_head {
                self.rt_used("ts_obj_promote_if_cyclic");
                m.push_str(&promote_head_thunk(trace_len));
            }
        }
        if self.used_arr_unk_at
            || self.used_arr_unk_store
            || self.used_arr_unk_push
            || self.used_arr_unk_push_plain
            || self.used_arr_unk_next
            || self.used_arr_view_get
            || self.used_arr_view_set
        {
            self.unwind_attr_used = true;
            let _ = self.elem_ops_symbol(&Ty::Unknown);
            let ptr_bytes = self.a.target.ptr_bytes;
            let counted = self.unknown_counted_tag();
            let num_inline = self.num_inline();
            let unk_num_tag = if num_inline {
                self.unknown_slot_tag(crate::ty::SumSlot::Box)
            } else {
                None
            };
            if unk_num_tag.is_some() && (self.used_arr_unk_at || self.used_arr_unk_next) {
                let _ = self.rt_eops("@ts_elem_f64");
                let _ = self.rt_eops("@ts_elem_int");
            }
            if self.used_arr_unk_at {
                self.rt_used("ts_array_unknown_at");
                m.push_str(&arr_unk_get_thunk(
                    "ts.arr.unk.at",
                    "ts_array_unknown_at",
                    ptr_bytes,
                    counted,
                    num_inline,
                    unk_num_tag,
                ));
            }
            if self.used_arr_unk_store {
                self.rt_used("ts_array_store_unknown");
                m.push_str(&arr_unk_set_thunk(
                    "ts.arr.unk.store",
                    "ts_array_store_unknown",
                    ptr_bytes,
                    counted,
                    num_inline,
                ));
            }
            if self.used_arr_unk_push {
                self.rt_used("ts_array_push_unknown");
                m.push_str(&arr_unk_push_thunk(
                    "ts.arr.unk.push",
                    "ts_array_push_unknown",
                    ptr_bytes,
                    counted,
                    num_inline,
                ));
            }
            if self.used_arr_unk_push_plain {
                self.rt_used("ts_array_push_unknown");
                m.push_str(&arr_unk_push_plain_thunk(
                    "ts.arr.unk.push.plain",
                    "ts_array_push_unknown",
                    counted,
                    num_inline,
                ));
            }
            if self.used_arr_unk_next {
                self.rt_used("ts_array_unknown_next");
                m.push_str(&arr_unk_next_thunk(
                    "ts.arr.unk.next",
                    "ts_array_unknown_next",
                    ptr_bytes,
                    counted,
                    num_inline,
                    unk_num_tag,
                ));
            }
            if self.used_arr_view_get {
                self.rt_used("ts_array_view_get");
                m.push_str(&arr_unk_get_thunk(
                    "ts.arr.view.get",
                    "ts_array_view_get",
                    ptr_bytes,
                    counted,
                    num_inline,
                    None,
                ));
            }
            if self.used_arr_view_set {
                self.rt_used("ts_array_view_set");
                m.push_str(&arr_unk_set_thunk(
                    "ts.arr.view.set",
                    "ts_array_view_set",
                    ptr_bytes,
                    counted,
                    num_inline,
                ));
            }
        }
        if self.used_iter_next_slot {
            self.unwind_attr_used = true;
            self.rt_used("ts_iter_next_slot");
            m.push_str(iter_next_slot_thunk());
        }
        if self.used_shape_view_ops {
            self.unwind_attr_used = true;
            m.push_str(shape_view_ops_def());
        }
        for n in 1..=4 {
            if self.used_rec_match[n - 1] {
                self.rt_used("ts_record_match_inline");
                m.push_str(&rec_match_inline_thunk(n));
            }
        }

        // An array of objects walks its payload through a constant naming the
        // element's release, so those are resolved first: each one asks for a
        // release that the loop below then writes.
        let mut value_callbacks = std::collections::BTreeSet::new();
        for (sym, ty) in self.eops.clone() {
            let dead_b = self.dead_builtin(&ty);
            let counts = if dead_b { None } else { crate::own::table::counting_ops(&ty) };
            // C ownership functions take typed pointers; table callbacks
            // require void *, which is a different function type under UBSan.
            if let Some((dup, drop)) = counts {
                for callback in [dup, drop] {
                    if value_callbacks.insert(callback) {
                        self.rt_used(callback);
                        let _ = writeln!(m,
                            "define internal void @ts.value.{callback}(ptr %value) #0 {{\nentry:\n  call void @{callback}(ptr %value)\n  ret void\n}}"
                        );
                    }
                }
            }
            let drop = match (ty.inner(), counts) {
                (_, _) if dead_b => "null".into(),
                (_, Some((_, drop))) => {
                    format!("@ts.value.{drop}")
                }
                (_, None) if !crate::own::table::runtime_counts(&ty) => "null".into(),
                (Ty::Class(c), _) if self.a.classes.get(c).is_some_and(|i| i.polymorphic) => {
                    self.vdrops.insert(c.clone());
                    self.layout_drop(&FieldOwner::Class(c.clone()));
                    format!("@ts.vdrop.C.{c}")
                }
                (other, _) => {
                    let owner = self.layout_of(other).expect("a layout for an element type");
                    format!("@{}", self.layout_drop(&owner))
                }
            };
            // A tagged value's retain is whichever member it holds, so an
            // array of them cannot share the one increment everything else
            // the compiler lays out uses.
            let dup = match (counts, self.tagged_retain(&ty)) {
                _ if dead_b => "null".into(),
                (Some((dup, _)), _) => {
                    format!("@ts.value.{dup}")
                }
                (_, Some(sym)) => format!("@{sym}"),
                _ if !crate::own::table::runtime_counts(&ty) => "null".into(),
                _ => {
                    self.rt_used("ts_obj_dup");
                    "@ts_obj_dup".to_string()
                }
            };
            let any = self.elem_any_kind(&ty, false);
            // Where an element keeps its count, for the cycle collector. An
            // array of a layout the walk can follow is itself something the
            // walk can follow, and this is what says so.
            let child = self.cyclic.traced_child(&ty).unwrap_or(0);
            // How two of these are compared, for a map keyed by them. A sum
            // allocates a cell per widening in two of its five slots, so a
            // table that hashed the word would lose every key that went
            // through one.
            let sum = self
                .a
                .tagged_slots(&ty)
                .map_or(0, |slots| crate::ty::sum_kinds(&slots));
            // Which id a described box would carry for this type, for the one
            // place a tag is built from the operations rather than from the
            // type: a caught exception, which travels without one.
            let desc = self.desc_id(&ty);
            // The slot kind that reads by that id means nothing without one,
            // and a type no program put in an `unknown` has none.
            let any = if any == 9 && desc < 0 { 0 } else { any };
            let _ = writeln!(
                m,
                "@{sym} = internal constant %TsElemOps \
                 {{ ptr {dup}, ptr {drop}, i32 {any}, i32 {child}, i64 {sum}, i64 {desc} }}"
            );
        }

        // The described box's three helpers. They go ahead of the releases
        // below because writing the box's own asks for the release of every
        // type it can hold, and that loop is what writes those.
        //
        // Written unconditionally: the release is named by the `unknown`'s
        // own, which the loop below is what writes, so whether one is reached
        // is not known until after this point. They are internal, so the
        // backend deletes the ones a program does not call.
        {
            let text = self.desc_word_body();
            for g in std::mem::take(&mut self.pending_globals) {
                m.push_str(&g);
            }
            m.push_str(&text);
            for (ask, tag) in self.desc_tests.clone() {
                let text = self.desc_is_body(&ask, tag);
                m.push_str(&text);
            }
            let text = self.desc_drop_body();
            m.push_str(&text);
            let hooks = self.iface_desc_hooks_body();
            m.push_str(&hooks);
        }

        // The retains a tagged type needs, which is a switch on the tag: a
        // sum is whichever member it holds, and taking a reference to it is
        // taking one to that.
        let mut written: BTreeSet<String> = BTreeSet::new();
        loop {
            let pending: Vec<(String, Ty)> = self
                .retains
                .iter()
                .filter(|(sym, _)| !written.contains(*sym))
                .map(|(s, t)| (s.clone(), t.clone()))
                .collect();
            if pending.is_empty() {
                break;
            }
            for (sym, of) in pending {
                written.insert(sym.clone());
                let text = self.tagged_counting_body(&sym, &of, true);
                m.push_str(&text);
            }
        }

        // A clone that can reach an `unknown` can meet any described box, so
        // each described type a message may be copied as has its walk filed
        // under the box's id, which is the table `ts_clone_unknown` reads. An
        // `AudioWorkletNode`'s `processorOptions` is one such clone, made by
        // the runtime rather than by a walk written here.
        if self.reaches_unknown(self.clone_roots.clone()) || reaches_audio_worklet {
            let mut entries = Vec::new();
            let desc_types = Arc::clone(&self.desc_types);
            for ty in desc_types.as_ref() {
                if self.desc_live(ty) && crate::infer::crossable(self.a, ty).is_ok() {
                    let sym = self.clone_symbol(ty);
                    self.clone_roots.push(ty.clone());
                    self.unknown_roots.push(ty.clone());
                    entries.push(format!("ptr {sym}"));
                } else {
                    entries.push("ptr null".into());
                }
            }
            let _ = writeln!(m, "@tsi_desc_clone = constant [{} x ptr] [{}]", entries.len(), entries.join(", "));
            let _ = writeln!(m, "@tsi_desc_clone_count = constant i32 {}", entries.len());
            m.push_str(&self.plain_clone_body());
        }

        // Tier 3 dense rodata tables, Tier 4 outlined sparse switch lookups,
        // cold `TS_OBJ_DESC` dispatch helpers, and rodata iface singletons.
        for (view, slot) in self.bound_disp_tables.clone() {
            m.push_str(&self.emit_bound_disp_table(view, slot));
        }
        for (view, slot) in self.bound_lookup_fns.clone() {
            m.push_str(&self.emit_bound_lookup_fn(view, slot));
        }
        for key in self.bound_desc_fns.clone() {
            m.push_str(&self.emit_bound_desc_fn(&key));
        }
        for did in self.iface_const_singletons.clone() {
            let _ = writeln!(
                m,
                "@ts.iface.const.{did} = private unnamed_addr constant {{ i32, i32, i64, ptr }} {{ i32 0, i32 {TS_OBJ_DESC}, i64 {did}, ptr null }}, align 16"
            );
        }

        // Which layouts need no memo entry, settled here because every root is
        // known by now and nothing below adds one: `Const::CloneOf` is an
        // operand, so it appears in a function body and never in a walk. The
        // answer is a property of the whole graph rather than of one walk.
        self.memo_free = self.memo_free_layouts();

        // Writing one release can ask for another, so this runs to a fixed
        // point: a class holding an object holding a string needs all three.
        let mut written: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        loop {
            let pending: Vec<(String, FieldOwner)> = self
                .drops
                .iter()
                .filter(|(k, _)| !written.contains(*k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let cells: Vec<(String, Ty)> = self
                .cells
                .iter()
                .filter(|(k, _)| !written.contains(*k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let fins: Vec<(String, FieldOwner)> = self
                .finalizes
                .iter()
                .filter(|(k, _)| !written.contains(*k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let clones: Vec<(String, Ty)> = self
                .clones
                .iter()
                .filter(|(k, _)| !written.contains(*k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let shares: Vec<(String, Ty)> = self
                .shares
                .iter()
                .filter(|(k, _)| !written.contains(*k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let exacts: Vec<(String, String)> = self
                .clone_exacts
                .iter()
                .filter(|(k, _)| !written.contains(*k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let publishes: Vec<(String, Ty)> = self
                .publishes
                .iter()
                .filter(|(k, _)| !written.contains(*k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let publish_exacts: Vec<(String, String)> = self
                .publish_exacts
                .iter()
                .filter(|(k, _)| !written.contains(*k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let refusals: Vec<(String, String)> = self
                .publish_refusals
                .iter()
                .filter(|(k, _)| !written.contains(*k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let vdrops: Vec<String> = self
                .vdrops
                .iter()
                .filter(|c| !written.contains(&format!("ts.vdrop.C.{c}")))
                .cloned()
                .collect();
            if pending.is_empty()
                && cells.is_empty()
                && fins.is_empty()
                && vdrops.is_empty()
                && clones.is_empty()
                && shares.is_empty()
                && exacts.is_empty()
                && publishes.is_empty()
                && publish_exacts.is_empty()
                && refusals.is_empty()
            {
                break;
            }
            for c in vdrops {
                written.insert(format!("ts.vdrop.C.{c}"));
                let text = self.vdrop_body(&c);
                m.push_str(&text);
            }
            for (sym, message) in refusals {
                written.insert(sym.clone());
                self.rt_used("ts_publish_refuse");
                let _ = write!(
                    m,
                    "\ndefine internal void @{sym}(ptr %p) optsize minsize #0 {{\nentry:\n  %u = icmp eq ptr %p, null\n  br i1 %u, label %done, label %notundef\nnotundef:\n  %n = icmp eq ptr %p, {NULL_VALUE}\n  br i1 %n, label %done, label %live\nlive:\n  call void @ts_publish_refuse(ptr {message})\n  br label %done\ndone:\n  ret void\n}}\n"
                );
            }
            for (sym, ty) in publishes {
                written.insert(sym.clone());
                let text = self.layout_publish_body(&sym, &ty, false);
                m.push_str(&text);
            }
            for (sym, class) in publish_exacts {
                written.insert(sym.clone());
                let text = self.layout_publish_body(&sym, &Ty::Class(class), true);
                m.push_str(&text);
            }
            for (sym, ty) in shares {
                written.insert(sym.clone());
                let text = self.layout_share_body(&sym, &ty);
                m.push_str(&text);
            }
            // Beside the releases and to the same fixed point: cloning a
            // record asks for the clone of every counted field it holds, and
            // a record holding a record holding an array needs all three.
            for (sym, ty) in clones {
                written.insert(sym.clone());
                let text = self.layout_clone_body(&sym, &ty, false);
                m.push_str(&text);
            }
            for (sym, class) in exacts {
                written.insert(sym.clone());
                let text = self.layout_clone_body(&sym, &Ty::Class(class), true);
                m.push_str(&text);
            }
            for (sym, owner) in pending {
                written.insert(sym);
                let text = self.layout_drop_body(&owner);
                m.push_str(&text);
            }
            for (sym, owner) in fins {
                let text = self.layout_finalize_body(&sym, &owner);
                written.insert(sym);
                m.push_str(&text);
            }
            for (sym, inner) in cells {
                written.insert(sym.clone());
                let text = self.cell_drop_body(&sym, &inner);
                m.push_str(&text);
            }
        }
        // What the walks above asked for, a publication's refusal message
        // being one.
        for g in std::mem::take(&mut self.pending_globals) {
            m.push_str(&g);
        }
        if phase {
            eprintln!("    emit/drops: {} ms (tail={} bytes)", t_emit.elapsed().as_millis(), m.len());
        }
        self.drop_dedup = Arc::new(Default::default());
        self.fin_dedup = Arc::new(Default::default());
        self.drops.clear();
        self.finalizes.clear();
        self.cells.clear();
        self.clones.clear();
        self.shares.clear();
        self.clone_exacts.clear();
        self.publishes.clear();
        self.publish_exacts.clear();
        self.publish_refusals.clear();
        self.retains.clear();
        self.eops.clear();
        self.desc_tests.clear();
        self.vdrops.clear();
        self.memo_free = std::collections::HashSet::new();

        // String literals actually referenced by the emitted module, in
        // read-only memory with a count of zero so releases leave them alone.
        for &i in &self.used_strings {
            let s = &self.strings[i];
            // The bytes the runtime holds, which are the text's own but for
            // half a surrogate pair: `ty::LONE` has how a name carries one.
            let (bytes, units) = crate::ty::wtf8(s);
            let _ = writeln!(
                m,
                "@.sdata.{i} = private unnamed_addr constant [{} x i8] c\"{}\\00\"",
                bytes.len() + 1,
                escape(&bytes)
            );
            let _ = writeln!(
                m,
                "@.str.{i} = private unnamed_addr constant %TsString {{ i32 0, i32 0, i64 {}, ptr @.sdata.{i}, ptr null, ptr null, i64 {units}, i32 {}, i32 0 }}, align 16",
                bytes.len(),
                str_hash(&bytes) as i32
            );
        }

        m.push_str(&std::mem::take(&mut self.globals));
        if self.word_division_used { m.push_str(integer::WORD_DIVISION); }
        m.push_str(&rt::declarations(&self.used_rt));
        for d in &self.intrinsics {
            let _ = writeln!(m, "{d}");
        }
        if self.personality_used {
            if self.a.target.wasm {
                // The backend recognises this name and no other as the
                // WebAssembly exception model. Every pad here is a catch-all,
                // and for one of those the backend never calls the routine,
                // so nothing has to define it: `eh9.wasm` in the design
                // document links against libunwind alone.
                m.push_str("\ndeclare i32 @__gxx_wasm_personality_v0(...)\n");
                m.push_str("declare ptr @llvm.wasm.get.exception(token)\n");
            } else {
                m.push_str("\ndeclare i32 @tsi_personality(...)\n");
            }
        }
        // What a `throw` whose handler is in the same frame writes instead of
        // raising. `runtime/except.c` owns both and `ts_throw` sets the same
        // two, so a handler cannot tell which way it was reached.
        if self.direct_throw_used {
            m.push_str("\n@tsi_exc = external thread_local global ptr\n");
            m.push_str("@tsi_exc_ops = external thread_local global ptr\n");
        }
        // Runtime containers and described boxes can form cycles even when
        // no compiler-owned layout needs a trace table.
        m.push_str("\ndeclare void @tsi_cycle_candidate(ptr) nounwind\n");
        m.push_str("declare void @tsi_closure_maybe_buffer(ptr) cold nounwind\n");
        m.push_str("declare void @tsi_desc_maybe_buffer(ptr) nounwind\n");
        m.push_str("declare void @tsi_cycle_finish() cold nounwind\n");
        m.push_str("declare void @tsi_cycle_free(ptr) cold nounwind\n");
        m.push_str("declare i32 @tsi_traceable(ptr)\n");
        m.push_str("declare i32 @tsi_doomed(ptr)\n");
        m.push_str("declare void @tsi_trace_push(ptr, ptr)\n");
        let target = &self.target_attributes;
        let _ = writeln!(m, "\nattributes #0 = {{ nounwind mustprogress{target} }}");
        // The two a wasm function takes. Neither claims `mustprogress`: a
        // `loop` with no exit is a legal wasm program that has to keep
        // looping, and that attribute is a licence to delete one.
        if !self.wasm_ir.is_empty() {
            let _ = writeln!(m, "attributes #2 = {{ nounwind{target} }}");
            let _ = writeln!(m, "attributes #3 = {{ uwtable{target} }}");
        }
        // A function with a landing pad in it does unwind, and saying so is
        // what the whole mechanism rests on. `uwtable` goes with it: without
        // that attribute LLVM emits no unwind information for the function at
        // all, and a table-driven unwinder walking a frame it has no table for
        // finds nothing and reports the throw as uncaught.
        // `benchmarks/run.sh` is where the cost of the lost `nounwind` shows.
        if self.unwind_attr_used {
            let _ = writeln!(m, "attributes #1 = {{ mustprogress uwtable{target} }}");
        }
        if self.browser_turn_used {
            let _ = writeln!(m, "attributes #4 = {{ mustprogress uwtable \"wasm-export-name\"=\"tsllvm_turn\"{target} }}");
        }
        // Alias sets. An array's payload, its header, a class instance and a
        // structural object are separate allocations of unrelated kinds, and no
        // expression in this subset produces a pointer that is two of them at
        // once. Telling LLVM that is what lets it hoist an array's length and
        // payload pointer out of a loop that also writes elements.
        // The runtime's own tables, declared because they were used rather than
        // because a list somewhere said they might be.
        for sym in &self.rt_eops_used {
            let _ = writeln!(m, "@{sym} = external constant %TsElemOps");
        }
        m.push_str("\n!0 = !{!\"tsllvm\"}\n");
        // A length is never negative and never absurd, which is what the loop
        // machinery needs to compute a trip count.
        let _ = writeln!(m, "!{MD_RANGE} = !{{i64 0, i64 4611686018427387904}}");
        let _ = writeln!(m, "!{MD_EMPTY} = !{{}}");
        // A bounds check that fails ends the program, so the taken edge is the
        // cold one and the fall-through is what the layout should favour.
        let _ = writeln!(m, "!{MD_COLD} = !{{!\"branch_weights\", i32 1, i32 2000}}");
        let _ = writeln!(m, "!{MD_WARM} = !{{!\"branch_weights\", i32 2000, i32 1}}");
        let mut sets: Vec<(&String, &u32)> = self.tbaa.iter().collect();
        sets.sort_by_key(|(_, n)| **n);
        for (name, n) in sets {
            let ty = tbaa_tag(*n) - 1;
            let _ = writeln!(m, "!{ty} = !{{!\"{name}\", !0}}");
            let _ = writeln!(m, "!{} = !{{!{ty}, !{ty}, i64 0}}", tbaa_tag(*n));
        }
        self.tbaa = Arc::new(Default::default());
        self.used_strings.clear();
        self.static_strings.clear();
        self.witnesses = Arc::new(Default::default());
        self.view_plain_only = Arc::new(Default::default());
        self.view_no_desc = Arc::new(Default::default());
        self.views = Arc::new(Default::default());
        self.recasts = Arc::new(Default::default());
        self.live_bodies = Arc::new(Default::default());
        self.fn_meta = Vec::new();
        self.envs = Arc::new(Default::default());
        self.frames = Arc::new(Default::default());
        self.descendants_cache = Arc::new(Default::default());
        self.unwinding = Arc::new(Default::default());
        self.integer_returns = Arc::new(Default::default());
        self.narrow = Arc::new(Default::default());
        m.shrink_to_fit();
        llvm_backend::elf_link::trim_heap();
        if phase {
            eprintln!(
                "    emit/tail: {} ms (head_and_bodies={} bytes, tail={} bytes)",
                t_emit.elapsed().as_millis(),
                head_and_bodies.len(),
                m.len(),
            );
        }
        head_and_bodies.reserve_exact(m.len());
        head_and_bodies.push_str(&m);
        drop(m);
        head_and_bodies
    }

    /// Pre-seed deduplicated drop/finalize maps and TBAA IDs deterministically,
    /// then emit `bodies` across `worker_count` threads in consecutive
    /// LPT-balanced waves so peak RAM stays bounded by one wave rather than
    /// duplicating the entire module text, while preserving exact original body
    /// order for bit-for-bit reproducibility.
    fn emit_bodies_parallel_mut(
        &mut self,
        bodies: &mut Vec<Body>,
        worker_count: usize,
        live_envs: &BTreeSet<u32>,
        m: &mut String,
    ) {
        self.pre_seed_dedup(live_envs);
        self.pre_seed_tbaa(bodies);

        let mut workers: Vec<Emitter<'a>> =
            std::iter::repeat_with(|| self.fork_worker()).take(worker_count).collect();
        let mut emitted_deferred: HashSet<String> = HashSet::default();
        let native_classes = crate::own::table::native_classes_handle();

        let waves = if bodies.len() > 4096 { 16 } else { 8 };
        let wave_len = if bodies.len() > 2048 {
            bodies.len().div_ceil(waves)
        } else {
            bodies.len()
        };
        let mut wave_chunks: Vec<String> = Vec::with_capacity(waves);

        for wave in bodies.chunks_mut(wave_len.max(1)) {
            let mut order: Vec<(usize, usize)> = wave
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    let weight: usize = b.blocks.iter().map(|blk| blk.stmts.len() + 2).sum();
                    (i, weight.max(1))
                })
                .collect();
            order.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let mut bins: Vec<Vec<usize>> = vec![Vec::new(); worker_count];
            let mut loads = vec![0usize; worker_count];
            for (idx, weight) in order {
                let mut best = 0;
                for w in 1..worker_count {
                    if loads[w] < loads[best] {
                        best = w;
                    }
                }
                bins[best].push(idx);
                loads[best] += weight;
            }
            for bin in &mut bins {
                bin.sort_unstable();
            }

            let mut worker_outputs: Vec<Vec<(usize, String, Vec<Ty>)>> = vec![Vec::new(); worker_count];
            {
                let wave_ref: &[Body] = &*wave;
                std::thread::scope(|scope| {
                    let mut handles = Vec::with_capacity(worker_count);
                    for ((worker, bin), out_slot) in workers
                        .iter_mut()
                        .zip(bins.iter())
                        .zip(worker_outputs.iter_mut())
                    {
                        let nc = std::sync::Arc::clone(&native_classes);
                        handles.push(scope.spawn(move || {
                            crate::own::table::with_native_classes(nc, || {
                                out_slot.reserve(bin.len());
                                for &idx in bin {
                                    worker.clone_roots.clear();
                                    let text = worker.function(&wave_ref[idx]);
                                    let roots = std::mem::take(&mut worker.clone_roots);
                                    out_slot.push((idx, text, roots));
                                }
                            });
                        }));
                    }
                    for h in handles {
                        h.join().expect("parallel body emitter thread panicked");
                    }
                });
            }
            // Release this wave's MIR memory immediately before storing IR text.
            for b in wave.iter_mut() {
                b.blocks = Vec::new();
                b.locals = Vec::new();
            }
            drop(bins);

            let mut ordered_texts: Vec<String> = vec![String::new(); wave.len()];
            let mut ordered_roots: Vec<Vec<Ty>> = vec![Vec::new(); wave.len()];
            let mut wave_bytes = 0usize;
            for chunk in worker_outputs {
                for (idx, text, roots) in chunk {
                    wave_bytes += text.len();
                    ordered_texts[idx] = text;
                    ordered_roots[idx] = roots;
                }
            }
            for roots in ordered_roots {
                self.clone_roots.extend(roots);
            }

            let mut wave_deferred: std::collections::BTreeMap<String, String> =
                std::collections::BTreeMap::new();
            for worker in &mut workers {
                for (k, v) in std::mem::take(&mut worker.deferred_globals) {
                    if !emitted_deferred.contains(&k) {
                        wave_deferred.entry(k).or_insert(v);
                    }
                }
            }
            for k in wave_deferred.keys() {
                emitted_deferred.insert(k.clone());
            }
            let deferred_bytes: usize = wave_deferred.values().map(String::len).sum();
            let mut chunk_str = String::with_capacity(deferred_bytes + wave_bytes);
            for def in wave_deferred.into_values() {
                chunk_str.push_str(&def);
                drop(def);
            }
            for text in ordered_texts {
                chunk_str.push_str(&text);
                drop(text);
            }
            wave_chunks.push(chunk_str);
            llvm_backend::elf_link::trim_heap();
        }

        bodies.clear();
        bodies.shrink_to_fit();
        for worker in workers {
            self.merge_worker(worker);
        }
        llvm_backend::elf_link::trim_heap();

        let total_wave_bytes: usize = wave_chunks.iter().map(String::len).sum();
        m.reserve_exact(total_wave_bytes);
        for chunk in wave_chunks {
            m.push_str(&chunk);
            drop(chunk);
        }
        debug_assert!(
            self.missed_tbaa.is_empty(),
            "parallel emit missed TBAA names: {:?}",
            self.missed_tbaa
        );
    }

    fn emit_bodies_parallel(
        &mut self,
        bodies: &[Body],
        worker_count: usize,
        live_envs: &BTreeSet<u32>,
        m: &mut String,
    ) {
        self.pre_seed_dedup(live_envs);
        self.pre_seed_tbaa(bodies);

        let mut workers: Vec<Emitter<'a>> =
            std::iter::repeat_with(|| self.fork_worker()).take(worker_count).collect();
        let mut emitted_deferred: HashSet<String> = HashSet::default();
        let native_classes = crate::own::table::native_classes_handle();

        const WAVES: usize = 8;
        let wave_len = if bodies.len() > 2048 {
            bodies.len().div_ceil(WAVES)
        } else {
            bodies.len()
        };

        for wave in bodies.chunks(wave_len.max(1)) {
            // Assign bodies in this wave to workers via deterministic LPT
            // bin-packing by statement + block weight so multi-megabyte
            // functions never collide.
            let mut order: Vec<(usize, usize)> = wave
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    let weight: usize = b.blocks.iter().map(|blk| blk.stmts.len() + 2).sum();
                    (i, weight.max(1))
                })
                .collect();
            order.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let mut bins: Vec<Vec<usize>> = vec![Vec::new(); worker_count];
            let mut loads = vec![0usize; worker_count];
            for (idx, weight) in order {
                let mut best = 0;
                for w in 1..worker_count {
                    if loads[w] < loads[best] {
                        best = w;
                    }
                }
                bins[best].push(idx);
                loads[best] += weight;
            }
            // Keep each worker's local order deterministic (by local index).
            for bin in &mut bins {
                bin.sort_unstable();
            }

            let mut worker_outputs: Vec<Vec<(usize, String, Vec<Ty>)>> = vec![Vec::new(); worker_count];
            std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(worker_count);
                for ((worker, bin), out_slot) in workers
                    .iter_mut()
                    .zip(bins.iter())
                    .zip(worker_outputs.iter_mut())
                {
                    let nc = std::sync::Arc::clone(&native_classes);
                    handles.push(scope.spawn(move || {
                        crate::own::table::with_native_classes(nc, || {
                            out_slot.reserve(bin.len());
                            for &idx in bin {
                                worker.clone_roots.clear();
                                let text = worker.function(&wave[idx]);
                                let roots = std::mem::take(&mut worker.clone_roots);
                                out_slot.push((idx, text, roots));
                            }
                        });
                    }));
                }
                for h in handles {
                    h.join().expect("parallel body emitter thread panicked");
                }
            });
            drop(bins);

            let mut ordered_texts: Vec<String> = vec![String::new(); wave.len()];
            let mut ordered_roots: Vec<Vec<Ty>> = vec![Vec::new(); wave.len()];
            let mut wave_bytes = 0usize;
            for chunk in worker_outputs {
                for (idx, text, roots) in chunk {
                    wave_bytes += text.len();
                    ordered_texts[idx] = text;
                    ordered_roots[idx] = roots;
                }
            }
            for roots in ordered_roots {
                self.clone_roots.extend(roots);
            }

            let mut wave_deferred: std::collections::BTreeMap<String, String> =
                std::collections::BTreeMap::new();
            for worker in &mut workers {
                for (k, v) in std::mem::take(&mut worker.deferred_globals) {
                    if !emitted_deferred.contains(&k) {
                        wave_deferred.entry(k).or_insert(v);
                    }
                }
            }
            for k in wave_deferred.keys() {
                emitted_deferred.insert(k.clone());
            }
            let deferred_bytes: usize = wave_deferred.values().map(String::len).sum();
            m.reserve_exact(deferred_bytes + wave_bytes);
            for def in wave_deferred.into_values() {
                m.push_str(&def);
                drop(def);
            }
            for text in ordered_texts {
                m.push_str(&text);
                drop(text);
            }
        }

        for worker in workers {
            self.merge_worker(worker);
        }
        debug_assert!(
            self.missed_tbaa.is_empty(),
            "parallel emit missed TBAA names: {:?}",
            self.missed_tbaa
        );
    }

    fn pre_seed_dedup(&mut self, live_envs: &BTreeSet<u32>) {
        let shape_count = self.live_shapes.as_ref().map_or(self.a.shapes.len(), |s| s.len());
        let mut owners: Vec<FieldOwner> = Vec::with_capacity(
            shape_count + self.a.class_order.len() + live_envs.len() + 16,
        );
        for i in 0..self.a.shapes.len() as u32 {
            if self.shape_live(i) {
                owners.push(FieldOwner::Shape(i));
            }
        }
        for (i, _) in tuple_layouts(self.a) {
            owners.push(FieldOwner::Tuple(i));
        }
        for c in &self.a.class_order {
            owners.push(FieldOwner::Class(c.clone()));
        }
        for &i in live_envs {
            owners.push(FieldOwner::Env(i));
        }
        for raw in owners {
            let owner = self.representative(&raw);
            if let Some(key) = self.drop_dedup_key(&owner) {
                Arc::make_mut(&mut self.drop_dedup)
                    .entry(key)
                    .or_insert_with(|| (drop_symbol(&owner), owner.clone()));
            }
            if !self.layout_fields(&owner).0.is_empty()
                && let Some(key) = self.fin_dedup_key(&owner, true)
            {
                Arc::make_mut(&mut self.fin_dedup).entry(key).or_insert_with(|| {
                    (
                        finalize_symbol(&owner).replacen("ts.fin.", "ts.rfin.", 1),
                        owner.clone(),
                    )
                });
            }
            if let Some(key) = self.fin_dedup_key(&owner, false) {
                Arc::make_mut(&mut self.fin_dedup)
                    .entry(key)
                    .or_insert_with(|| (finalize_symbol(&owner), owner.clone()));
            }
        }
    }

    fn pre_seed_tbaa(&mut self, bodies: &[Body]) {
        let mut names = BTreeSet::new();
        for fixed in [
            "ts.elem.view",
            "ts.elem.i1",
            "ts.elem.i8",
            "ts.elem.i16",
            "ts.elem.i32",
            "ts.elem.i64",
            "ts.elem.float",
            "ts.elem.double",
            "ts.elem.ptr",
            "ts.array.header",
            "ts.native.ext",
            "ts.wasm.header",
        ] {
            names.insert(fixed.to_string());
        }
        for slot in 0..7u32 {
            names.insert(format!("ts.closure.{slot}"));
        }
        for c in &self.a.class_order {
            names.insert(format!("ts.vtable.{c}"));
        }
        let add_owner_all = |owner: &FieldOwner, out: &mut BTreeSet<String>| match owner {
            FieldOwner::Class(c) => {
                if let Some(info) = self.a.classes.get(c) {
                    let total = info.fields.len() as u32 + info.presence_words + u32::from(info.open);
                    for i in 0..total {
                        out.insert(self.field_tbaa_name(owner, i));
                    }
                }
            }
            FieldOwner::Shape(id) | FieldOwner::Tuple(id) => {
                if let Some(sh) = self.a.shapes.get(*id as usize) {
                    let words = crate::infer::shape_presence_words(self.a, *id);
                    let total = sh.fields.len() as u32 + words + 2;
                    for i in 0..total {
                        out.insert(self.field_tbaa_name(owner, i));
                    }
                }
            }
            FieldOwner::Env(id) => {
                if let Some(env) = self.envs.get(*id as usize) {
                    for i in 0..env.len() as u32 {
                        out.insert(self.field_tbaa_name(owner, i));
                    }
                }
            }
            FieldOwner::Frame(id) => {
                if let Some(fr) = self.frames.get(*id as usize) {
                    for i in 0..fr.len() as u32 {
                        out.insert(self.field_tbaa_name(owner, i));
                    }
                }
            }
            FieldOwner::Cell(_) => {
                out.insert(self.field_tbaa_name(owner, 0));
            }
            FieldOwner::Closure | FieldOwner::Union(_) | FieldOwner::Sum(_) | FieldOwner::Unknown => {}
        };
        let visit_place = |p: &Place, b: &Body, out: &mut BTreeSet<String>| match p {
            Place::Field { owner, index, .. } => {
                out.insert(self.field_tbaa_name(owner, *index));
            }
            Place::Cell(l) => {
                let ty = &b.locals[*l as usize].ty;
                out.insert(self.field_tbaa_name(&FieldOwner::Cell(ty.clone()), 0));
            }
            _ => {}
        };
        let visit_op = |o: &Operand, b: &Body, out: &mut BTreeSet<String>| {
            if let Some(p) = o.place() {
                visit_place(p, b, out);
            }
        };
        for b in bodies {
            for d in &b.locals {
                if d.boxed {
                    names.insert(self.field_tbaa_name(&FieldOwner::Cell(d.ty.clone()), 0));
                }
            }
            for blk in &b.blocks {
                for s in &blk.stmts {
                    match &s.kind {
                        StmtKind::Assign(p, rv) => {
                            visit_place(p, b, &mut names);
                            match rv {
                                RValue::Load(src) => visit_place(src, b, &mut names),
                                RValue::Use(o) | RValue::Unary(_, o) | RValue::Cast { val: o, .. } | RValue::Len(o) => {
                                    visit_op(o, b, &mut names);
                                }
                                RValue::Binary(_, l, r) => {
                                    visit_op(l, b, &mut names);
                                    visit_op(r, b, &mut names);
                                }
                                RValue::Object { shape, fields, .. } => {
                                    add_owner_all(&FieldOwner::Shape(*shape), &mut names);
                                    for f in fields {
                                        visit_op(f, b, &mut names);
                                    }
                                }
                                RValue::New { class, args, .. } => {
                                    add_owner_all(&FieldOwner::Class(class.clone()), &mut names);
                                    for a in args {
                                        visit_op(a, b, &mut names);
                                    }
                                }
                                RValue::Closure { env_shape, env, .. } => {
                                    add_owner_all(&FieldOwner::Env(*env_shape), &mut names);
                                    for e in env {
                                        visit_op(e, b, &mut names);
                                    }
                                }
                                RValue::Call { args, .. } | RValue::Array { items: args, .. } => {
                                    for a in args {
                                        visit_op(a, b, &mut names);
                                    }
                                }
                                _ => {}
                            }
                        }
                        StmtKind::Eval(RValue::Call { args, .. }) => {
                            for a in args {
                                visit_op(a, b, &mut names);
                            }
                        }
                        StmtKind::Dup(o) | StmtKind::Drop(o) => visit_op(o, b, &mut names),
                        _ => {}
                    }
                }
                if let Term::Call { dest, args, .. } = &blk.term {
                    if let Some(p) = dest {
                        visit_place(p, b, &mut names);
                    }
                    for a in args {
                        visit_op(a, b, &mut names);
                    }
                }
            }
        }
        // Also cover frame fields for coroutines.
        for i in 0..self.frames.len() as u32 {
            add_owner_all(&FieldOwner::Frame(i), &mut names);
        }
        let tbaa = Arc::make_mut(&mut self.tbaa);
        for name in names {
            let next = tbaa.len() as u32;
            tbaa.entry(name).or_insert(next);
        }
    }

    fn fork_worker(&self) -> Emitter<'a> {
        Emitter {
            a: self.a,
            strings: self.strings,
            out: String::new(),
            body: String::new(),
            tmp: 0,
            used_rt: BTreeSet::new(),
            function_properties: self.function_properties,
            drains_loop: self.drains_loop,
            sets_exit_code: self.sets_exit_code,
            builds_unknown: self.builds_unknown,
            drains_port: self.drains_port,
            starts_worker_by_value: self.starts_worker_by_value,
            builds_sql_cell: self.builds_sql_cell,
            ffi_pools: std::collections::HashMap::new(),
            sql_cell_tags_written: self.sql_cell_tags_written,
            unknown_tags_written: self.unknown_tags_written,
            globals: String::new(),
            static_closures: BTreeSet::new(),
            intrinsics: BTreeSet::new(),
            word_division_used: false,
            envs: Arc::clone(&self.envs),
            target_attributes: self.target_attributes.clone(),
            env_representative: Arc::clone(&self.env_representative),
            direct_closure_envs: Arc::clone(&self.direct_closure_envs),
            frames: Arc::clone(&self.frames),
            fn_thunks: BTreeSet::new(),
            fn_meta: Vec::new(),
            cyclic: Arc::clone(&self.cyclic),
            witnesses: Arc::clone(&self.witnesses),
            bound_plans: Arc::clone(&self.bound_plans),
            view_plain_only: Arc::clone(&self.view_plain_only),
            view_no_desc: Arc::clone(&self.view_no_desc),
            bound_disp_tables: BTreeSet::new(),
            bound_lookup_fns: BTreeSet::new(),
            bound_desc_fns: BTreeSet::new(),
            iface_const_singletons: BTreeSet::new(),
            views: Arc::clone(&self.views),
            recasts: Arc::clone(&self.recasts),
            live_classes: Arc::clone(&self.live_classes),
            live_shapes: self.live_shapes.as_ref().map(Arc::clone),
            live_bodies: Arc::clone(&self.live_bodies),
            live_builtins: self.live_builtins.clone(),
            live_descs: self.live_descs.clone(),
            layouts: self.layouts.as_ref().map(Arc::clone),
            compact_descs: self.compact_descs.as_ref().map(Arc::clone),
            is_elf: self.is_elf,
            compact_rc: self.compact_rc,
            inline_iface_rc: self.inline_iface_rc,
            desc_id_local: None,
            last_desc_id_bare: None,
            vdrops: BTreeSet::new(),
            desc_types: Arc::clone(&self.desc_types),
            layout_to_desc: Arc::clone(&self.layout_to_desc),
            inline_desc_ids: Arc::clone(&self.inline_desc_ids),
            closure_inline_lid: self.closure_inline_lid,
            desc_tests: BTreeSet::new(),
            static_strings: std::collections::BTreeMap::new(),
            used_strings: BTreeSet::new(),
            fast_math: self.fast_math,
            drops: std::collections::BTreeMap::new(),
            drop_dedup: Arc::clone(&self.drop_dedup),
            fin_dedup: Arc::clone(&self.fin_dedup),
            finalizes: std::collections::BTreeMap::new(),
            into_region: None,
            region_closed: false,
            cells: std::collections::BTreeMap::new(),
            clones: std::collections::BTreeMap::new(),
            clone_roots: Vec::new(),
            clone_exacts: std::collections::BTreeMap::new(),
            unknown_roots: Vec::new(),
            memo_free: std::collections::HashSet::new(),
            shares: std::collections::BTreeMap::new(),
            publishes: std::collections::BTreeMap::new(),
            publish_exacts: std::collections::BTreeMap::new(),
            publish_refusals: std::collections::BTreeMap::new(),
            retains: std::collections::BTreeMap::new(),
            rc_check: self.rc_check,
            used_str_index: self.used_str_index,
            used_str_char_code_at: self.used_str_char_code_at,
            used_promote_unk: false,
            used_promote_obj: false,
            used_promote_head: false,
            used_arr_unk_at: false,
            used_arr_unk_store: false,
            used_arr_unk_push: false,
            used_arr_unk_push_plain: false,
            used_arr_unk_next: false,
            used_arr_view_get: false,
            used_arr_view_set: false,
            used_iter_next_slot: false,
            used_shape_view_ops: false,
            used_rec_match: [false; 4],
            union_tables: std::collections::BTreeSet::new(),
            pending_globals: Vec::new(),
            deferred_globals: std::collections::BTreeMap::new(),
            parallel_worker: true,
            missed_tbaa: BTreeSet::new(),
            order_maps: HashMap::default(),
            switch_tables: HashSet::default(),
            rest_names: HashMap::default(),
            tbaa: Arc::clone(&self.tbaa),
            bigint_slots: std::collections::BTreeSet::new(),
            intl_slots: std::collections::BTreeSet::new(),
            rt_eops_used: std::collections::BTreeSet::new(),
            frame_allocas: Vec::new(),
            integer_storage: Vec::new(),
            integer_returns: Arc::clone(&self.integer_returns),
            frozen_payloads: HashSet::default(),
            plain_unk_arrays: HashSet::default(),
            eops: std::collections::BTreeMap::new(),
            value_ops: std::collections::BTreeMap::new(),
            global_ll: Arc::clone(&self.global_ll),
            thread_globals: Arc::clone(&self.thread_globals),
            lands_in: None,
            invoke: None,
            has_pads: false,
            personality_used: false,
            fast_pads: std::collections::BTreeSet::new(),
            direct_throw_used: false,
            exc_known: None,
            unwinding: Arc::clone(&self.unwinding),
            narrow: Arc::clone(&self.narrow),
            unwind_attr_used: false,
            browser_turn_used: false,
            wasm_ir: String::new(),
            wasm_inits: Arc::clone(&self.wasm_inits),
            wasm_unwinding: Vec::new(),
            napi_inits: Arc::clone(&self.napi_inits),
            napi_unwinding: Vec::new(),
            napi_keys: HashMap::default(),
            napi_settles: HashMap::default(),
            napi_callbacks: HashMap::default(),
            napi_mark: "%mark".to_string(),
            descendants_cache: Arc::clone(&self.descendants_cache),
        }
    }

    fn merge_worker(&mut self, w: Emitter<'a>) {
        debug_assert!(
            w.pending_globals.is_empty(),
            "parallel worker leaked non-deferred pending_globals: {:?}",
            w.pending_globals
        );
        self.used_rt.extend(w.used_rt);
        self.static_closures.extend(w.static_closures);
        self.intrinsics.extend(w.intrinsics);
        self.word_division_used |= w.word_division_used;
        self.vdrops.extend(w.vdrops);
        self.desc_tests.extend(w.desc_tests);
        self.static_strings.extend(w.static_strings);
        self.used_strings.extend(w.used_strings);
        self.drops.extend(w.drops);
        self.finalizes.extend(w.finalizes);
        self.cells.extend(w.cells);
        self.clones.extend(w.clones);
        self.clone_exacts.extend(w.clone_exacts);
        self.shares.extend(w.shares);
        self.publishes.extend(w.publishes);
        self.publish_exacts.extend(w.publish_exacts);
        self.publish_refusals.extend(w.publish_refusals);
        self.retains.extend(w.retains);
        self.union_tables.extend(w.union_tables);
        self.bound_disp_tables.extend(w.bound_disp_tables);
        self.bound_lookup_fns.extend(w.bound_lookup_fns);
        self.bound_desc_fns.extend(w.bound_desc_fns);
        self.iface_const_singletons.extend(w.iface_const_singletons);
        self.order_maps.extend(w.order_maps);
        self.switch_tables.extend(w.switch_tables);
        self.rest_names.extend(w.rest_names);
        self.bigint_slots.extend(w.bigint_slots);
        self.intl_slots.extend(w.intl_slots);
        self.rt_eops_used.extend(w.rt_eops_used);
        self.eops.extend(w.eops);
        self.value_ops.extend(w.value_ops);
        self.personality_used |= w.personality_used;
        self.direct_throw_used |= w.direct_throw_used;
        self.unwind_attr_used |= w.unwind_attr_used;
        self.browser_turn_used |= w.browser_turn_used;
        self.sql_cell_tags_written |= w.sql_cell_tags_written;
        self.unknown_tags_written |= w.unknown_tags_written;
        self.used_promote_unk |= w.used_promote_unk;
        self.used_promote_obj |= w.used_promote_obj;
        self.used_promote_head |= w.used_promote_head;
        self.used_arr_unk_at |= w.used_arr_unk_at;
        self.used_arr_unk_store |= w.used_arr_unk_store;
        self.used_arr_unk_push |= w.used_arr_unk_push;
        self.used_arr_unk_push_plain |= w.used_arr_unk_push_plain;
        self.used_arr_unk_next |= w.used_arr_unk_next;
        self.used_arr_view_get |= w.used_arr_view_get;
        self.used_arr_view_set |= w.used_arr_view_set;
        self.used_iter_next_slot |= w.used_iter_next_slot;
        self.used_shape_view_ops |= w.used_shape_view_ops;
        for i in 0..4 {
            self.used_rec_match[i] |= w.used_rec_match[i];
        }
        self.deferred_globals.extend(w.deferred_globals);
        self.missed_tbaa.extend(w.missed_tbaa);
    }

    fn emit_deferred_or_pending(&mut self, key: String, def: String) {
        if self.parallel_worker {
            self.deferred_globals.entry(key).or_insert(def);
        } else {
            self.pending_globals.push(def);
        }
    }

    // ---------------------------------------------------------- function

    fn function(&mut self, b: &Body) -> String {
        self.integer_storage = crate::integer::storage::locals(b, &self.integer_returns);
        self.body.clear();
        self.frame_allocas.clear();
        self.frozen_payloads.clear();
        self.plain_unk_arrays = compute_plain_unk_arrays(b, self.a.target.ptr_bytes);
        self.tmp = 0;

        let params: Vec<String> = if b.is_entry {
            vec!["i32 %argc".into(), "ptr %argvp".into()]
        } else if b.env_shape.is_some() {
            let mut ps: Vec<String> = b
                .params
                .iter()
                .map(|&p| {
                    let d = &b.locals[p as usize];
                    // The closure ABI is uniform: environment first, then every
                    // number as a double, then the count the caller wrote.
                    let ll = if p == 0 {
                        "ptr"
                    } else if b.argc == Some(p) {
                        "i64"
                    } else if d.ty.is_num() {
                        "double"
                    } else {
                        param_ll(d, b.repr_of(p))
                    };
                    format!("{ll} %arg{p}")
                })
                .collect();
            // Declared whether or not the body reads it, so that one signature
            // answers for every closure: a call site hands over the count it
            // wrote, and a body that has no `arguments` and no default simply
            // does not look.
            //
            // Not on a coroutine's body. That is entered by the scheduler
            // with its frame and nothing else, `t->resume(t->frame)` in
            // `async.c`, and its count went into the frame with its
            // arguments. A native call ignores the parameter nobody passed;
            // a WebAssembly `call_indirect` traps on it.
            if b.argc.is_none() && b.coroutine.is_none() {
                ps.push("i64 %arg.count".into());
            }
            ps
        } else {
            b.params
                .iter()
                .map(|&p| format!("{} %arg{p}", param_ll(&b.locals[p as usize], b.repr_of(p))))
                .collect()
        };
        let ret_ll = if b.is_entry {
            "i32"
        } else if b.coroutine.is_some() {
            "void"
        } else if b.env_shape.is_some() && b.ret.0.is_num() {
            "double"
        } else {
            b.ret.0.ll_ret_repr(b.ret.1)
        };

        // Allocas go in their own entry block so every one dominates every
        // use, which is what mem2reg requires.
        let mut entry = String::new();
        for (i, d) in b.locals.iter().enumerate() {
            // A `void` local is no value at all. A `never` one is a value
            // that cannot exist, which still needs somewhere to be written:
            // the branch binding it is unreachable and has to be well formed,
            // and skipping the alloca left a `load` with no slot under it.
            if d.ty == Ty::Void {
                continue;
            }
            let narrow;
            let ll = if let Some(width) = self.integer_storage[i] {
                narrow = format!("i{}", width.bits);
                narrow.as_str()
            } else if d.boxed { "ptr" } else { d.ty.ll_repr(d.repr) };
            let _ = writeln!(entry, "  {} = alloca {ll}", slot(i as LocalId));
            if d.cached_view {
                let _ = writeln!(entry, "  {} = alloca i64", ta_len_slot(i as LocalId));
                let _ = writeln!(entry, "  {} = alloca ptr", ta_data_slot(i as LocalId));
            }
        }
        for &p in &b.params {
            let d = &b.locals[p as usize];
            // A `void` parameter has no slot to store into: see `load_place`.
            if d.ty == Ty::Void && !d.boxed {
                continue;
            }
            let held = if d.boxed { "ptr" } else { d.ty.ll_repr(b.repr_of(p)) };
            let given = if b.env_shape.is_some() {
                if p == 0 {
                    "ptr"
                } else if b.argc == Some(p) {
                    // The count is an `i64` on both sides. Treating it as the
                    // number it is typed as would narrow a double that was
                    // never one.
                    held
                } else if d.ty.is_num() {
                    "double"
                } else {
                    held
                }
            } else {
                held
            };
            if given == held {
                let _ = writeln!(entry, "  store {held} %arg{p}, ptr {}", slot(p));
            } else {
                // The uniform closure ABI hands over a double where the body
                // holds an integer.
                let cvt = format!("%p{p}");
                let _ = writeln!(entry, "  {cvt} = fptosi double %arg{p} to i64");
                let _ = writeln!(entry, "  store {held} {cvt}, ptr {}", slot(p));
            }
        }
        if b.is_entry {
            // process.argv reads what was passed here, so the runtime has to
            // be handed it before any top-level statement runs.
            self.rt_used("ts_init_argv");
            let _ = writeln!(entry, "  call void @ts_init_argv(i32 %argc, ptr %argvp)");
            // Every wasm module is instantiated before the program's first
            // statement, in the order the loader reached them, which is the
            // order a dependency's body runs in.
            for init in &*self.wasm_inits {
                let _ = writeln!(entry, "  call void @{init}()");
            }
            // And every addon's registration, which is the one thing that has
            // to have happened before a wrapper can resolve its export.
            for init in &*self.napi_inits {
                let _ = writeln!(entry, "  call void @{init}()");
            }
            // Where an `Error` keeps its message, how big one is, and how to
            // count it. Only the compiler knows: subclassing `Error` makes it
            // polymorphic, which puts a vtable pointer in front of the message.
            //
            // Two things read this. Reporting an uncaught throw, which used to
            // take offset zero unconditionally and on a thrown subclass
            // printed the vtable pointer as a string, dumping whatever
            // followed it in memory. And `throw_errno`, which builds an
            // `Error` for a failed file operation and had been laying it out
            // its own way, so catching one read a field that was not there.
            // The program's `null`, which is a singleton this module emits
            // rather than a null pointer, that being `undefined`. A runtime
            // helper answering `T | null` has no other way to spell it, and
            // `Headers.get` is the first that has to.
            self.rt_used("ts_set_null");
            let _ = writeln!(entry, "  call void @ts_set_null(ptr {NULL_VALUE})");
            // Whether a message has to go on the inbox as well as on the
            // receiving loop's queue. `receiveMessageOnPort` is the only thing
            // that reads one and it costs 90 instructions each way, so a
            // program that never asks is told so before its first statement.
            if self.drains_port {
                self.rt_used("ts_port_want_inbox");
                let _ = writeln!(entry, "  call void @ts_port_want_inbox()");
            }
            // Every file an `audioWorklet.addModule` names, under the key the
            // running program looks it up by, with its top level and what lets
            // go of the bindings that top level made: the same pair a worker's
            // file is started with.
            if !self.a.worklet_modules.is_empty() {
                let mut rows = Vec::new();
                for (i, (key, file)) in self.a.worklet_modules.clone().into_iter().enumerate() {
                    let symbol = format!("ts.worklet.key.{i}");
                    self.emit_deferred_or_pending(format!("@{symbol}"), Self::napi_cstr(&symbol, &key));
                    rows.push(format!(
                        "{{ ptr, ptr, ptr }} {{ ptr @{symbol}, ptr @{}, ptr @{} }}",
                        crate::build::worker_body_name(file),
                        crate::build::worker_end_name(file)
                    ));
                }
                let count = rows.len();
                self.emit_deferred_or_pending(
                    "@ts.worklet.modules".to_string(),
                    format!(
                        "@ts.worklet.modules = private constant [{count} x {{ ptr, ptr, ptr }}] [{}]\n",
                        rows.join(", ")
                    ),
                );
                self.rt_used("ts_set_worklet_modules");
                let _ = writeln!(entry, "  call void @ts_set_worklet_modules(ptr @ts.worklet.modules, i64 {count})");
            }
            // And every file a worker handed its file as a value may run,
            // under the path that value comes to, with the same pair.
            if self.starts_worker_by_value && !self.a.worker_files.is_empty() {
                let mut rows = Vec::new();
                for (i, (path, file)) in self.a.worker_files.clone().into_iter().enumerate() {
                    let symbol = format!("ts.worker.file.{i}");
                    self.emit_deferred_or_pending(format!("@{symbol}"), Self::napi_cstr(&symbol, &path));
                    rows.push(format!(
                        "{{ ptr, ptr, ptr }} {{ ptr @{symbol}, ptr @{}, ptr @{} }}",
                        crate::build::worker_body_name(file),
                        crate::build::worker_end_name(file)
                    ));
                }
                let count = rows.len();
                self.emit_deferred_or_pending(
                    "@ts.worker.files".to_string(),
                    format!(
                        "@ts.worker.files = private constant [{count} x {{ ptr, ptr, ptr }}] [{}]\n",
                        rows.join(", ")
                    ),
                );
                self.rt_used("ts_set_worker_files");
                let _ = writeln!(entry, "  call void @ts_set_worker_files(ptr @ts.worker.files, i64 {count})");
            }
            self.rt_used("ts_set_error_layout");
            let (off, name_off, size, vt, ops) = self.error_layout();
            // And the header word a program-built one carries: an `Error`
            // holds its `cause` as an `unknown`, which the collector can
            // follow, so the layout is numbered and traced, and one the
            // runtime builds has to say so the same way or the collector
            // refuses it as a root.
            let kind = self.eager_kind_word(&FieldOwner::Class("Error".into())).unwrap_or(0);
            let _ = writeln!(
                entry,
                "  call void @ts_set_error_layout(i64 {off}, i64 {name_off}, i64 {size}, ptr {vt}, ptr {ops}, i64 {kind})"
            );
            if size != 0 && !self.a.synth_errors.is_empty() {
                let mut layouts = Vec::new();
                for name in &self.a.synth_errors {
                    let size = self.class_size(name);
                    let kind = self.eager_kind_word(&FieldOwner::Class(name.clone())).unwrap_or(0);
                    let symbol = format!("ts.error.name.{name}");
                    self.emit_deferred_or_pending(format!("@{symbol}"), Self::napi_cstr(&symbol, name));
                    layouts.push(format!("{{ ptr, i64, ptr, i64 }} {{ ptr @{symbol}, i64 {size}, ptr @vt.{name}, i64 {kind} }}"));
                }
                let count = layouts.len();
                self.emit_deferred_or_pending(
                    "@ts.error.layouts".to_string(),
                    format!("@ts.error.layouts = private constant [{count} x {{ ptr, i64, ptr, i64 }}] [{}]\n", layouts.join(", ")),
                );
                self.rt_used("ts_set_named_error_layouts");
                let _ = writeln!(entry, "  call void @ts_set_named_error_layouts(ptr @ts.error.layouts, i64 {count})");
            }
            // Where an `Error` keeps its `cause`, for the one the runtime
            // attaches to a failed `fetch`.
            if size != 0 && let Some(info) = self.a.classes.get("Error").cloned()
                && let Some(index) = info.fields.iter().position(|f| f.name == "cause" && f.ty == Ty::Unknown)
            {
                let offsets = self.class_offsets(&info);
                let bias = self.field_bias(&FieldOwner::Class("Error".into())) as usize;
                self.rt_used("ts_set_error_cause");
                let _ = writeln!(entry, "  call void @ts_set_error_cause(i64 {})", offsets[bias + index]);
            }
            // Where an `Error` keeps each optional number, for an error the
            // runtime builds: the absence of one is a spare NaN rather than
            // the zero an allocation starts as, so a field nothing wrote there
            // read as 0. `errno` and `port` are two, and so is any number a
            // program attaches to an error of its own.
            if size != 0 && let Some(info) = self.a.classes.get("Error").cloned() {
                let offsets = self.class_offsets(&info);
                let bias = self.field_bias(&FieldOwner::Class("Error".into())) as usize;
                let at: Vec<String> = info
                    .fields
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| f.ty.inner().is_num() && f.ty.nullish().is_some_and(|n| n.undef))
                    .map(|(index, _)| format!("i64 {}", offsets[bias + index]))
                    .collect();
                if !at.is_empty() {
                    self.emit_deferred_or_pending(
                        "@ts.error.absent".to_string(),
                        format!("@ts.error.absent = private constant [{} x i64] [{}]\n", at.len(), at.join(", ")),
                    );
                    self.rt_used("ts_set_error_absent");
                    let _ = writeln!(entry, "  call void @ts_set_error_absent(ptr @ts.error.absent, i64 {})", at.len());
                }
            }
            // Where one keeps a `stack` the program wrote, which only a
            // program that writes one has: what the runtime prints of an
            // error and what a clone of one carries are that stack.
            if size != 0 && self.a.builtin_error
                && let Some(info) = self.a.classes.get("Error").cloned()
                && let Some(index) = info.fields.iter().position(|f| f.name == "stack")
            {
                let offsets = self.class_offsets(&info);
                let bias = self.field_bias(&FieldOwner::Class("Error".into())) as usize;
                self.rt_used("ts_set_error_stack");
                let _ = writeln!(entry, "  call void @ts_set_error_stack(i64 {})", offsets[bias + index]);
            }
            // Where a system error keeps each of the fields the runtime fills
            // in, in `ERRNO_FIELDS`'s order: `Error`'s own, which every error
            // carries.
            if size != 0
                && let Some(info) = self.a.classes.get("Error").cloned()
                && crate::infer::decl::ERRNO_FIELDS.iter().all(|(name, _)| info.fields.iter().any(|f| f.name == *name))
            {
                // And which of them the program also writes a value of another
                // type into, which makes the field an `unknown` the runtime
                // has to box what it stores in.
                let offsets = self.class_offsets(&info);
                let bias = self.field_bias(&FieldOwner::Class("Error".into())) as usize;
                let (at, cells): (Vec<String>, Vec<String>) = crate::infer::decl::ERRNO_FIELDS
                    .iter()
                    .map(|(name, _)| {
                        let index = info.fields.iter().position(|f| f.name == *name).expect("a system error field");
                        let cell = matches!(info.fields[index].ty.inner(), Ty::Unknown);
                        (format!("i64 {}", offsets[bias + index]), format!("i64 {}", i64::from(cell)))
                    })
                    .unzip();
                self.emit_deferred_or_pending(
                    "@ts.errno.fields".to_string(),
                    format!("@ts.errno.fields = private constant [{} x i64] [{}]\n", at.len(), at.join(", ")),
                );
                self.emit_deferred_or_pending(
                    "@ts.errno.cells".to_string(),
                    format!("@ts.errno.cells = private constant [{} x i64] [{}]\n", cells.len(), cells.join(", ")),
                );
                self.rt_used("ts_set_errno_fields");
                let _ = writeln!(entry, "  call void @ts_set_errno_fields(ptr @ts.errno.fields, ptr @ts.errno.cells, i64 {})", at.len());
            }
            // The same for `CancellationError`, which the runtime builds when
            // a task is cancelled with no reason of its own. It is a subclass,
            // so it has a vtable of its own and a size the base's does not
            // give; only the compiler knows either.
            // How an `unknown` is held: the two boolean singletons, the tags
            // `ty::sum_slots` handed out and the counting operations for one.
            // A helper such as `ts_json_parse` builds the same tagged pointer
            // the emitter builds for a sum, and none of the three is something
            // it could know. Only a program that reaches such a helper pays
            // for it, which is what keeps a hello world from linking the
            // collections through `ts.drop.Unknown`.
            if self.builds_unknown {
                self.rt_used("ts_set_unknown_layout");
                let ops = self.elem_ops_symbol(&Ty::Unknown);
                let tags = self.unknown_tags();
                let _ = writeln!(
                    entry,
                    "  call void @ts_set_unknown_layout(ptr {TRUE_VALUE}, ptr {FALSE_VALUE}, ptr {tags}, ptr {ops})"
                );
            }
            // Which described-box id holds a `bigint`. Every other type in a
            // box is equal to another exactly when it is the same allocation,
            // so the box's word answers for all of them; `10n` and `5n + 5n`
            // are two objects and one value, and only the emitter knows which
            // id said so.
            let big = self.desc_id(&Ty::BigInt);
            if big >= 0 {
                self.rt_used("ts_set_bigint_desc");
                let _ = writeln!(entry, "  call void @ts_set_bigint_desc(i64 {big})");
            }
            // The same for a column value, which `node:sqlite` needs only
            // where a program registers a closure sqlite will call: sqlite
            // calls it, so a cell has to be built where there is no emitted
            // code to build one. Everywhere else they are emitted at the call.
            if self.builds_sql_cell
                && let Some(cell) = self.sql_cell_ty()
            {
                self.rt_used("ts_sqlite_set_cell_layout");
                let ops = self.elem_ops_symbol(&cell);
                let tags = self.sql_cell_tags();
                let _ = writeln!(
                    entry,
                    "  call void @ts_sqlite_set_cell_layout(ptr {tags}, ptr {ops})"
                );
            }
            if let Some((c_off, c_size, c_vt, c_ops)) = self.cancel_layout() {
                self.rt_used("ts_set_cancel_layout");
                let kind = self.eager_kind_word(&FieldOwner::Class("CancellationError".into())).unwrap_or(0);
                let _ = writeln!(
                    entry,
                    "  call void @ts_set_cancel_layout(i64 {c_off}, i64 {c_size}, ptr {c_vt}, ptr {c_ops}, i64 {kind})"
                );
            }
        }
        let pads = crate::mir::pad_blocks(b);
        self.fast_pads = crate::mir::fast_throw_pads(b);
        self.has_pads = !pads.is_empty();
        if self.has_pads {
            let _ = writeln!(entry, "  {EH_SLOT} = alloca {{ ptr, i32 }}");
        }
        // A block nothing reaches has been emptied by `own::unwind::finish_unwind_edges`,
        // so skipping it drops no code and nothing can branch to it: every
        // reference to one is in another unreachable block, which goes too.
        let reachable: HashSet<BlockId> = b.rpo().into_iter().collect();
        let can_return = can_reach_normal_exit(b);
        let (in_loop, any_loop) = loop_blocks(b);
        let entry_init = (b.is_entry || b.is_worker || b.is_module_init) && b.blocks.len() > 32 && !any_loop;
        let large_ctor = b.name.ends_with(".ctor") && b.blocks.len() > 64;
        // Large bodies (>= 64 MIR blocks) suffer superlinear LLVM
        // register-allocation compile time and i-cache bloat when every
        // non-loop release expands into a 4-5 block inline fast path; keep
        // inline fast paths inside loops (`in_loop[i]`) and use compact calls
        // on straight-line branches.
        let bare_name = b.name.trim_start_matches('@');
        let small_view_unbox = bare_name.starts_with("ts.unbox.view.")
            && (b.blocks.len() <= 12
                || bare_name.ends_with(".unwrap")
                || bare_name.contains(".slot."));
        let large_body = b.blocks.len() >= 512;
        for (i, blk) in b.blocks.iter().enumerate() {
            let id = i as BlockId;
            if !reachable.contains(&id)
                && blk.stmts.is_empty()
                && matches!(blk.term, Term::Unreachable)
            {
                continue;
            }
            let _ = writeln!(self.body, "{}:", label(id));
            let fast = pads.contains(&id) && self.fast_pads.contains(&id);
            if pads.contains(&id) {
                self.landing_pad(b, id);
                // The half a direct throw jumps to. Everything above it is
                // about the unwinder's exception object and has no meaning for
                // a throw that never made one.
                if fast {
                    self.line_fmt(format_args!("br label %{}.body", label(id)));
                    let _ = writeln!(self.body, "{}.body:", label(id));
                }
            }
            let prev_compact = self.compact_rc;
            let prev_inline_iface = self.inline_iface_rc;
            self.compact_rc = (b.small && !small_view_unbox)
                || b.cold
                || b.lazy_init
                || entry_init
                || pads.contains(&id)
                || !can_return[i]
                || ((large_ctor || large_body) && !in_loop[i]);
            self.inline_iface_rc = !b.cold
                && !b.lazy_init
                && !entry_init
                && !pads.contains(&id)
                && can_return[i]
                && !((large_ctor || large_body) && !in_loop[i])
                && (!b.small || b.blocks.len() <= 12);
            self.desc_id_local = None;
            self.last_desc_id_bare = None;
            for s in &blk.stmts {
                self.stmt(b, &s.kind);
            }
            self.terminator(b, &blk.term);
            self.desc_id_local = None;
            self.last_desc_id_bare = None;
            self.compact_rc = prev_compact;
            self.inline_iface_rc = prev_inline_iface;
            let _ = fast;
        }
        for a in std::mem::take(&mut self.frame_allocas) {
            let _ = writeln!(entry, "  {a}");
        }
        let _ = writeln!(entry, "  br label %{}", label(ENTRY));

        let body = std::mem::take(&mut self.body);
        // `#0` claims `nounwind`, and for a function with a landing pad that
        // claim is false: LLVM would delete the unwind edge of every `invoke`
        // in it and take the releases with it. `#1` is the same set with the
        // claim dropped.
        // A frame an exception merely passes through needs honest attributes
        // too: `nounwind` there is what lets LLVM delete a caller's unwind
        // edge, and the pad it deletes is where the releases live.
        let unwinds = self.has_pads || self.unwinding.contains(b.name.trim_start_matches('@'));
        let personality = if self.a.target.wasm {
            " personality ptr @__gxx_wasm_personality_v0"
        } else {
            " personality ptr @tsi_personality"
        };
        let (group, eh) = match (unwinds, self.has_pads) {
            (false, _) => ("#0", ""),
            (true, false) => ("#1", ""),
            (true, true) => ("#1", personality),
        };
        let attrs = match (b.cold, b.noinline) {
            (true, _) => format!("cold {group}"),
            (false, true) => format!("noinline {group}"),
            (false, false) => group.to_string(),
        };
        let huge_dispatch = b.blocks.len() > 64
            && (bare_name.starts_with("ts.desc.")
                || bare_name.starts_with("ts.unknown.")
                || bare_name.starts_with("ts.any.")
                || bare_name.starts_with("ts.property.")
                || bare_name.starts_with("ts.described.")
                || bare_name.starts_with("ts.object."));
        let is_described_dispatch = bare_name.starts_with("ts.described.");
        let attrs = if small_view_unbox || is_described_dispatch {
            attrs
        } else if bare_name.starts_with("ts.unbox.view.") {
            format!("optsize {attrs}")
        } else if b.small {
            format!("optsize minsize {attrs}")
        } else if entry_init || huge_dispatch {
            format!("optsize {attrs}")
        } else {
            attrs
        };
        let inline_hint = !b.cold
            && !b.noinline
            && !b.small
            && ((bare_name.starts_with("ts.desc.get.") && b.blocks.len() <= 32)
                || (small_view_unbox && b.blocks.len() <= 24));
        let attrs = if inline_hint {
            format!("inlinehint {attrs}")
        } else {
            attrs
        };
        if self.has_pads {
            self.personality_used = true;
        }
        if unwinds {
            self.unwind_attr_used = true;
        }
        if b.is_entry && self.a.target.wasm {
            return self.wasm_entry(&entry, &body, &attrs, eh);
        }
        if b.is_entry && unwinds {
            return self.native_entry(&entry, &body, &attrs, eh);
        }
        let range = self.integer_returns.get(&b.name)
            .filter(|width| ret_ll == "i64" && b.ret.0.is_num() && !b.returns_bits
                && width.bits > 0 && width.bits < 64)
            .map(|width| {
                let upper = 1i128 << (width.bits - u8::from(width.signed));
                let lower = if width.signed { -upper } else { 0 };
                format!("range(i64 {lower}, {upper}) ")
            }).unwrap_or_default();
        let is_cold_section = self.is_elf
            && !b.is_entry
            && !b.is_worker
            && ((bare_name.starts_with("ts.init.")
                && bare_name != "ts.init.file.0"
                && !bare_name.starts_with("ts.init.file.0."))
                || (bare_name.starts_with("ts.fnadapt.") && b.small));
        let sec = if is_cold_section {
            self.cold_section()
        } else {
            ""
        };
        format!(
            "\ndefine {range}{ret_ll} @{}({}) {attrs}{sec}{eh} {{\nentry:\n{entry}{body}}}\n",
            b.name,
            params.join(", ")
        )
    }

    /// The program's entry under WebAssembly: the body the MIR built, under
    /// a name of its own, and the function wasi-libc's `_start` calls
    /// around it.
    ///
    /// Two things the other model gets for nothing have to be written here.
    /// wasi-libc calls a `main` that takes arguments `__main_argc_argv`,
    /// which is what the linker looks for. And a throw nothing catches has
    /// nowhere to report itself: `ts_throw` on a native target learns there
    /// was no handler when `_Unwind_RaiseException` returns, and a wasm
    /// `throw` with no handler is a trap the engine reports in its own
    /// words, so the wrapper is the one catch-all every program has and
    /// `ts_exc_uncaught` prints what node prints and exits 1.
    fn wasm_entry(&mut self, entry: &str, body: &str, attrs: &str, eh: &str) -> String {
        self.personality_used = true;
        self.unwind_attr_used = true;
        self.rt_used("ts_exc_uncaught");
        let mut out = format!(
            "\ndefine internal i32 @ts.program(i32 %argc, ptr %argvp) {attrs}{eh} {{\nentry:\n{entry}{body}}}\n\
             \ndefine i32 @__main_argc_argv(i32 %argc, ptr %argvp) #1 personality ptr @__gxx_wasm_personality_v0 {{\n\
             entry:\n  %r = invoke i32 @ts.program(i32 %argc, ptr %argvp) noinline to label %ok unwind label %pad\n\
             ok:\n  ret i32 %r\n\
             pad:\n  %cs = catchswitch within none [label %catch] unwind to caller\n\
             catch:\n  %cp = catchpad within %cs [ptr null]\n  %exc = call ptr @llvm.wasm.get.exception(token %cp)\n  catchret from %cp to label %report\n\
             report:\n  call void @ts_exc_uncaught(ptr %exc)\n  unreachable\n}}\n"
        );
        // A page drives the loop a turn at a time through `tsllvm_turn`,
        // and a callback that throws inside one has the same nowhere to
        // report itself that the top level has: the wrapper is the same
        // catch-all, around `runtime/async.c`'s turn, exported by name.
        if self.a.target.browser {
            self.browser_turn_used = true;
            out.push_str(
                "\ndeclare double @tsi_web_turn()\n\
                 define double @tsllvm_turn() #4 personality ptr @__gxx_wasm_personality_v0 {\n\
                 entry:\n  %r = invoke double @tsi_web_turn() to label %ok unwind label %pad\n\
                 ok:\n  ret double %r\n\
                 pad:\n  %cs = catchswitch within none [label %catch] unwind to caller\n\
                 catch:\n  %cp = catchpad within %cs [ptr null]\n  %exc = call ptr @llvm.wasm.get.exception(token %cp)\n  catchret from %cp to label %report\n\
                 report:\n  call void @ts_exc_uncaught(ptr %exc)\n  unreachable\n}\n",
            );
        }
        out
    }

    /// The program's entry on a native target, where anything can reach it
    /// unwinding: the body under a name of its own, and `main` around it
    /// holding the one catch-all the WebAssembly entry has.
    ///
    /// Without it an exception nothing caught was reported from the frame
    /// that threw it, `_Unwind_RaiseException` having found no handler, so
    /// nothing between was unwound: a `finally` on the way out never ran,
    /// which node runs before it reports. With the catch-all the search finds
    /// a handler, the second phase runs every pad between, and the report
    /// comes after.
    ///
    /// The call is `noinline`. Inlined, every call in the program's top level
    /// became an `invoke` of this catch-all, and a value live across an
    /// `invoke` cannot be split around it: a loop whose only call is the cold
    /// fallback beside a devirtualised one kept its accumulator in memory for
    /// every iteration rather than spilling it around the call it never makes.
    fn native_entry(&mut self, entry: &str, body: &str, attrs: &str, eh: &str) -> String {
        self.personality_used = true;
        self.unwind_attr_used = true;
        self.rt_used("ts_exc_uncaught");
        format!(
            "\ndefine internal i32 @ts.program(i32 %argc, ptr %argvp) {attrs}{eh} {{\nentry:\n{entry}{body}}}\n\
             \ndefine i32 @main(i32 %argc, ptr %argvp) #1 personality ptr @tsi_personality {{\n\
             entry:\n  %r = invoke i32 @ts.program(i32 %argc, ptr %argvp) noinline to label %ok unwind label %pad\n\
             ok:\n  ret i32 %r\n\
             pad:\n  %lp = landingpad {{ ptr, i32 }} catch ptr null\n  %exc = extractvalue {{ ptr, i32 }} %lp, 0\n\
             \x20 call void @ts_exc_uncaught(ptr %exc)\n  unreachable\n}}\n"
        )
    }

    /// Which thrown values are an `Error`, for `runtime/except.c`'s
    /// `tsi_error_of`: by the counting operations a class deriving from it
    /// was thrown with, and by the id an `unknown` boxes one under. Only this
    /// side knows the hierarchy, and a value read at an `Error`'s offsets that
    /// is not one is a read past the end of whatever it is.
    fn error_predicates(&mut self) -> String {
        let a = self.a;
        let derived = |c: &str| c == "Error" || crate::infer::Infer::derives_from(a, c, "Error");
        let ops: Vec<String> = self
            .eops
            .iter()
            .filter(|(_, t)| matches!(t, Ty::Class(c) if derived(c)))
            .map(|(sym, _)| sym.clone())
            .collect();
        let descs: Vec<usize> = self
            .desc_types
            .iter()
            .enumerate()
            .filter(|(_, t)| matches!(t, Ty::Class(c) if derived(c)))
            .map(|(i, _)| i)
            .collect();
        let mut out = String::new();
        if !ops.is_empty() {
            let mut body = String::new();
            let mut acc = "false".to_string();
            for (i, sym) in ops.iter().enumerate() {
                let _ = writeln!(body, "  %is{i} = icmp eq ptr %ops, @{sym}");
                let _ = writeln!(body, "  %any{i} = or i1 {acc}, %is{i}");
                acc = format!("%any{i}");
            }
            let _ = write!(
                out,
                "\ndefine hidden i32 @tsi_ops_is_error(ptr %ops) #0 {{\nentry:\n{body}  %r = zext i1 {acc} to i32\n  ret i32 %r\n}}\n"
            );
        }
        if !descs.is_empty() {
            let arms: Vec<String> = descs.iter().map(|i| format!("i64 {i}, label %yes")).collect();
            let _ = write!(
                out,
                "\ndefine hidden i32 @tsi_desc_is_error(i64 %id) #0 {{\nentry:\n  switch i64 %id, label %no [ {} ]\nyes:\n  ret i32 1\nno:\n  ret i32 0\n}}\n",
                arms.join(" ")
            );
        }
        out
    }

    /// `tsi_protect`, which runs a runtime frame's body and then its cleanup
    /// whether the body returned or a throw is passing through. A C
    /// `cleanup` attribute would say the same, and under WebAssembly's
    /// exceptions it does not work: clang gives C `__gcc_personality_v0`,
    /// whose pad there ran the cleanup twice and swallowed the throw. This
    /// pad is the program's own personality on either target.
    fn protect_body(&mut self) -> String {
        self.personality_used = true;
        self.unwind_attr_used = true;
        let (personality, pad) = if self.a.target.wasm {
            self.rt_used("ts_exc_rethrow");
            (
                "__gxx_wasm_personality_v0",
                "pad:\n  %cs = catchswitch within none [label %catch] unwind to caller\n\
                 catch:\n  %cp = catchpad within %cs [ptr null]\n  %exc = call ptr @llvm.wasm.get.exception(token %cp)\n\
                 \x20 catchret from %cp to label %again\n\
                 again:\n  call void %cleanup(ptr %arg)\n  call void @ts_exc_rethrow(ptr %exc)\n  unreachable\n",
            )
        } else {
            (
                "tsi_personality",
                "pad:\n  %lp = landingpad { ptr, i32 } cleanup\n  call void %cleanup(ptr %arg)\n  resume { ptr, i32 } %lp\n",
            )
        };
        format!(
            "\ndefine hidden void @tsi_protect(ptr %body, ptr %cleanup, ptr %arg) #1 personality ptr @{personality} {{\n\
             entry:\n  invoke void %body(ptr %arg) to label %ok unwind label %pad\n\
             ok:\n  call void %cleanup(ptr %arg)\n  ret void\n{pad}}}\n"
        )
    }

    /// `tsi_guard`, the catch-all the loop runs each turn under, which the
    /// runtime calls by that name where it is defined and calls straight
    /// through where it is not. Written here because C cannot write a landing
    /// pad: `runtime/except.c`'s `tsi_guarded` is the other half.
    fn guard_body(&mut self) -> String {
        self.personality_used = true;
        self.unwind_attr_used = true;
        self.rt_used("ts_exc_release");
        let pad = if self.a.target.wasm {
            "pad:\n  %cs = catchswitch within none [label %catch] unwind to caller\n\
             catch:\n  %cp = catchpad within %cs [ptr null]\n  %exc = call ptr @llvm.wasm.get.exception(token %cp)\n\
             \x20 catchret from %cp to label %caught\n\
             caught:\n  call void @ts_exc_release(ptr %exc)\n  ret i32 1\n"
        } else {
            "pad:\n  %lp = landingpad { ptr, i32 } catch ptr null\n  %exc = extractvalue { ptr, i32 } %lp, 0\n\
             \x20 call void @ts_exc_release(ptr %exc)\n  ret i32 1\n"
        };
        let personality =
            if self.a.target.wasm { "__gxx_wasm_personality_v0" } else { "tsi_personality" };
        format!(
            "\ndefine hidden i32 @tsi_guard(ptr %fn, ptr %arg) #1 personality ptr @{personality} {{\n\
             entry:\n  invoke void %fn(ptr %arg) to label %ok unwind label %pad\n\
             ok:\n  ret i32 0\n{pad}}}\n"
        )
    }

    /// A runtime helper that reports its failure instead of raising it.
    ///
    /// The shape is the `invoke`'s exactly, one branch further out: the
    /// destination is written on the way through and not on the way to the
    /// handler, because that is what an unwind edge does and what the release
    /// pass measured. The flag's slot is an `alloca` in the entry block, so a
    /// loop pays no allocation for it.
    fn checked_call(
        &mut self,
        b: &Body,
        twin: &'static str,
        args: &[Operand],
        dest: &Option<Place>,
        ret: BlockId,
        pad: BlockId,
        want: Option<(Ty, Repr)>,
    ) {
        self.direct_throw_used = true;
        self.rt_used(twin);
        // The twin's own signature, so a second row in `rt::CHECKED` needs no
        // second copy of these widths: the flag is its last parameter and the
        // rest line up with what the raising half took.
        let sig = crate::rt::find(twin).expect("a checked twin the runtime declares");
        let flag = self.t();
        self.frame_allocas.push(format!("{flag} = alloca i32"));
        let mut vals: Vec<String> = Vec::new();
        for (a, ll) in args.iter().zip(sig.params) {
            let (v, _) = self.operand(b, a);
            vals.push(format!("{ll} {v}"));
        }
        vals.push(format!("ptr {flag}"));
        let v = self.t();
        self.line_fmt(format_args!("{v} = call {} @{twin}({})", sig.ret, vals.join(", ")));
        let bad = self.t();
        self.line_fmt(format_args!("{bad} = load i32, ptr {flag}"));
        let cond = self.t();
        self.line_fmt(format_args!("{cond} = icmp ne i32 {bad}, 0"));
        let ok = self.cont_label();
        self.line_fmt(format_args!(
            "br i1 {cond}, label %{}.body, label %{ok}",
            label(pad)
        ));
        let _ = writeln!(self.body, "{ok}:");
        if let Some(d) = dest
            && let Some((ty, repr)) = want
        {
            let w = ty.ll_repr(repr).to_string();
            let coerced = self.coerce(&v, sig.ret, &w);
            self.store(b, d, &coerced, &w);
        }
        self.line_fmt(format_args!("br label %{}", label(ret)));
    }

    /// The instruction that opens a block the unwinder enters.
    ///
    /// `cleanup` releases what this frame held and lets the exception carry
    /// on. `catch ptr null` is a catch-all, which is what a JavaScript `catch`
    /// is: it takes everything, so no type ever has to be matched and there is
    /// no LSDA to read.
    fn landing_pad(&mut self, b: &Body, id: BlockId) {
        let catches = crate::mir::pad_catches(b, id);
        let exc = if self.a.target.wasm {
            self.wasm_pad(id)
        } else {
            let lp = self.t();
            let clause = if catches { "catch ptr null" } else { "cleanup" };
            self.line_fmt(format_args!("{lp} = landingpad {{ ptr, i32 }} {clause}"));
            self.line_fmt(format_args!("store {{ ptr, i32 }} {lp}, ptr {EH_SLOT}"));
            if !catches {
                return;
            }
            let exc = self.t();
            self.line_fmt(format_args!("{exc} = extractvalue {{ ptr, i32 }} {lp}, 0"));
            exc
        };
        if !catches {
            return;
        }
        // The handler owns the exception from here. Freeing it now, rather
        // than pairing `__cxa_begin_catch` with `__cxa_end_catch` around the
        // handler body, is what keeps `catch (e) { throw e }` working:
        // libc++abi calls `std::terminate` when a second foreign exception
        // arrives while one is still marked as being handled.
        // `runtime/probes/nested_foreign_catch.sh` measures it.
        self.rt_used("ts_exc_release");
        self.line_fmt(format_args!("call void @ts_exc_release(ptr {exc})"));
    }

    /// The WebAssembly shape of a pad, which is the same pad under the
    /// backend's other exception model.
    ///
    /// The wasm backend has no `landingpad`: an unwind edge lands on a
    /// `catchswitch`, whose one handler is a `catchpad` that takes
    /// everything, and the exception object comes from an intrinsic rather
    /// than from the pad's value. The handler leaves the funclet at once
    /// through `catchret`, so the rest of the block, the releases and the
    /// handler body, is ordinary code outside any funclet and needs no
    /// operand bundle on its calls. What that costs is the `resume`: a frame
    /// that only released what it held raises the same object again through
    /// `ts_exc_rethrow` rather than continuing an unwind already in
    /// progress, and a throw past three cleanup frames is four throws. The
    /// pair stored in the slot is the same one the other model stores, so
    /// nothing after this line differs between the two.
    fn wasm_pad(&mut self, id: BlockId) -> String {
        let l = label(id);
        let cs = self.t();
        self.line_fmt(format_args!("{cs} = catchswitch within none [label %{l}.catch] unwind to caller"));
        let _ = writeln!(self.body, "{l}.catch:");
        let cp = self.t();
        self.line_fmt(format_args!("{cp} = catchpad within {cs} [ptr null]"));
        let exc = self.t();
        self.line_fmt(format_args!("{exc} = call ptr @llvm.wasm.get.exception(token {cp})"));
        let pair = self.t();
        self.line_fmt(format_args!("{pair} = insertvalue {{ ptr, i32 }} {{ ptr null, i32 1 }}, ptr {exc}, 0"));
        self.line_fmt(format_args!("store {{ ptr, i32 }} {pair}, ptr {EH_SLOT}"));
        self.line_fmt(format_args!("catchret from {cp} to label %{l}.pad"));
        let _ = writeln!(self.body, "{l}.pad:");
        exc
    }

    // -------------------------------------------------------- statements

    fn stmt(&mut self, b: &Body, k: &StmtKind) {
        if !matches!(k, StmtKind::StorageLive(_) | StmtKind::StorageDead(_)) {
            self.desc_id_local = None;
            self.last_desc_id_bare = None;
        }
        match k {
            StmtKind::Assign(place, rv) => {
                // `export const isLinux = /^linux/.test(platform)` is a call
                // stored straight into a module binding, and typed by no
                // local it was a `call void` whose answer went nowhere.
                if place_ty(b, place).is_none() && matches!(rv, RValue::Call { .. }) {
                    self.lands_in = Some(self.place_ll(b, place));
                }
                if let Place::Local(l) = place
                    && let Some(r) = b.locals[*l as usize].region
                {
                    let (region, _) = self.operand(b, &Operand::Copy(Place::Local(r)));
                    self.into_region = Some(region);
                    self.region_closed = b.locals[*l as usize].closed;
                }
                let (v, ll) = self.rvalue(b, rv, place_ty(b, place));
                self.lands_in = None;
                self.into_region = None;
                // A void local has no slot, so nothing can be written to it.
                // `Ty::Never` locals DO have a `ptr` alloca slot (line 2465) and
                // may carry a value across contravariant function adapters.
                let void_dest = place_ty(b, place).is_some_and(|(t, _)| t == Ty::Void);
                if ll != "void" && !void_dest {
                    // Store at the destination's type, not the value's. With
                    // opaque pointers an i64 written into a slot holding a
                    // double passes the verifier and reads back as garbage, so
                    // the conversion belongs here rather than at each of the
                    // places that could produce a mismatch.
                    let want = self.place_ll(b, place);
                    // Rounding on the way into an array's payload is a wrong
                    // answer rather than a slow one, and the builder is what
                    // is supposed to have refused it. Reaching here means the
                    // element representation fixpoint missed a write site.
                    // `want` already carries a typed array's store
                    // representation, so a double reaching an `i64` here is an
                    // ordinary array's element and nothing else.
                    assert!(
                        !(matches!(place, Place::Index { .. }) && ll == "double" && want == "i64"),
                        "a double is being truncated into an integer array element"
                    );
                    let v = self.coerce(&v, &ll, &want);
                    self.store(b, place, &v, &want);
                    if let (Place::Local(l), RValue::DescId(_)) = (place, rv)
                        && want == "i64"
                    {
                        self.desc_id_local = self.last_desc_id_bare.take().map(|bare| (*l, bare));
                    }
                    if let (Place::Local(l), RValue::Load(Place::Global(g))) = (place, rv)
                        && b.locals[*l as usize].frozen_of.as_deref() == Some(g.as_str())
                    {
                        self.keep_frozen_payload(g, &v);
                    }
                    if let Place::Local(l) = place
                        && b.locals[*l as usize].cached_view
                    {
                        let tag = self.tbaa("ts.array.header");
                        let lp = self.t();
                        self.line_fmt(format_args!(
                            "{lp} = getelementptr inbounds %TsArray, ptr {v}, i32 0, i32 2"
                        ));
                        let len = self.t();
                        self.line_fmt(format_args!(
                            "{len} = load i64, ptr {lp}{tag}, !range !{MD_RANGE}"
                        ));
                        self.line_fmt(format_args!("store i64 {len}, ptr {}", ta_len_slot(*l)));
                        let data = self.payload_ptr(&v);
                        self.line_fmt(format_args!("store ptr {data}, ptr {}", ta_data_slot(*l)));
                    }
                }
            }
            StmtKind::Eval(rv) => {
                let _ = self.rvalue(b, rv, None);
            }
            StmtKind::Dup(o) => {
                // An object the frame owns outright has nothing to count.
                if names_local(b, o, |d| d.on_stack) {
                    return;
                }
                let (v, _) = self.operand(b, o);
                let ty = counted_ty(b, o);
                // Naming the local holding a cell is the cell itself, which is
                // an allocation whatever it holds. Reading *through* it is the
                // value inside, which is counted by its own type. The two are
                // the same local and only the place tells them apart.
                if names_local(b, o, |d| d.cell) {
                    self.rt_used("ts_obj_dup");
                    self.line_fmt(format_args!("call void @ts_obj_dup(ptr {v})"));
                    return;
                }
                // Everything the compiler lays out shares one increment: the
                // count is at the same place whatever the layout. A tagged sum
                // is the exception, being whichever member it holds.
                self.emit_retain(&v, &ty);
            }
            StmtKind::Drop(o) => {
                if let Some(flag) = o.local().and_then(|l| b.locals[l as usize].drop_flag) {
                    let (f, _) = self.operand(b, &Operand::Copy(Place::Local(flag)));
                    let id = self.label_id();
                    let (go, skip) = (format!("df{id}.go"), format!("df{id}.skip"));
                    self.line_fmt(format_args!("br i1 {f}, label %{go}, label %{skip}"));
                    let _ = writeln!(self.body, "{go}:");
                    self.emit_drop(b, o);
                    self.line_fmt(format_args!("br label %{skip}"));
                    let _ = writeln!(self.body, "{skip}:");
                    return;
                }
                self.emit_drop(b, o);
            }
            // Storage markers carry no code; they exist so the release pass
            // knows where a local's life begins and ends.
            StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
        }
    }

    /// A release, unconditionally: a cell, a frame object's fields, or the
    /// value's own count.
    fn emit_drop(&mut self, b: &Body, o: &Operand) {
        let ty = counted_ty(b, o);
        if names_local(b, o, |d| d.cell) {
            let (v, _) = self.operand(b, o);
            self.emit_cell_release(&v, &ty);
            return;
        }
        if names_local(b, o, |d| d.on_stack) {
            // What its fields hold needs no release, which the planner
            // proved: members of a region, other frame objects, constants.
            if names_local(b, o, |d| d.closed) {
                return;
            }
            // No count to drop, but the fields it holds are still let
            // go here, which is where the local's life ends. A frame
            // array's are its elements.
            if let Ty::Array(elem) = ty.inner()
                && crate::own::table::runtime_counts(elem)
            {
                let (v, _) = self.operand(b, o);
                self.rt_used("ts_array_frame_release");
                self.line_fmt(format_args!("call void @ts_array_frame_release(ptr {v})"));
                return;
            }
            // A described box in the frame: what it holds goes where its
            // owner dies. The owner holds the box or a constant, which the
            // tag tells apart.
            if let Some(tag) = self
                .a
                .tagged_slots(ty.inner())
                .and_then(|slots| slots.into_iter().find(|(_, slot, _)| *slot == crate::ty::SumSlot::Desc))
                .map(|(_, _, tag)| tag)
            {
                let (v, _) = self.operand(b, o);
                let n = self.tmp;
                let z = self.t();
                self.line_fmt(format_args!("{z} = ptrtoint ptr {v} to i64"));
                let t = self.t();
                self.line_fmt(format_args!("{t} = and i64 {z}, 7"));
                let held = self.t();
                self.line_fmt(format_args!("{held} = icmp eq i64 {t}, {tag}"));
                self.line_fmt(format_args!("br i1 {held}, label %fbr{n}, label %fbd{n}"));
                let _ = writeln!(self.body, "fbr{n}:");
                let bare = self.untag(&v);
                self.line_fmt(format_args!("call void @ts.desc.let_go(ptr {bare})"));
                self.line_fmt(format_args!("br label %fbd{n}"));
                let _ = writeln!(self.body, "fbd{n}:");
                return;
            }
            // A witness in the frame: release what it carries without freeing
            // the witness itself.
            if let Ty::Iface(view) = ty.inner() {
                let view = *view;
                let (v, _) = self.operand(b, o);
                let n = self.tmp;
                let is_null = self.t();
                self.line_fmt(format_args!("{is_null} = icmp eq ptr {v}, null"));
                if ty.nullish().is_some_and(|nu| nu.null) {
                    let is_js_null = self.t();
                    self.line_fmt(format_args!("{is_js_null} = icmp eq ptr {v}, {NULL_VALUE}"));
                    let skip = self.t();
                    self.line_fmt(format_args!("{skip} = or i1 {is_null}, {is_js_null}"));
                    self.line_fmt(format_args!("br i1 {skip}, label %fid{n}, label %fir{n}"));
                } else {
                    self.line_fmt(format_args!("br i1 {is_null}, label %fid{n}, label %fir{n}"));
                }
                let _ = writeln!(self.body, "fir{n}:");
                let fkp = self.t();
                self.line_fmt(format_args!("{fkp} = getelementptr inbounds i8, ptr {v}, i64 -4"));
                let fk = self.t();
                self.line_fmt(format_args!("{fk} = load i32, ptr {fkp}"));
                let ftag = self.t();
                self.line_fmt(format_args!("{ftag} = and i32 {fk}, 255"));
                let fplain = self.t();
                self.line_fmt(format_args!("{fplain} = icmp eq i32 {ftag}, {TS_OBJ_PLAIN}"));
                self.line_fmt(format_args!("br i1 {fplain}, label %fip{n}, label %fiw{n}"));
                let _ = writeln!(self.body, "fip{n}:");
                self.emit_iface_release(&v, Some(view));
                self.line_fmt(format_args!("br label %fid{n}"));
                let _ = writeln!(self.body, "fiw{n}:");
                self.line_fmt(format_args!("call void @ts.desc.let_go(ptr {v})"));
                self.line_fmt(format_args!("br label %fid{n}"));
                let _ = writeln!(self.body, "fid{n}:");
                return;
            }
            let Some(owner) = self.layout_of(&ty) else { return };
            let (fields, _) = self.layout_fields(&owner);
            if fields.is_empty() {
                return;
            }
            let (v, _) = self.operand(b, o);
            // The owner holds its storage or nothing: a path that never ran
            // the allocation reaches here with the local still null. Where
            // every path built it the pointer is an alloca and the test folds.
            let n = self.tmp;
            let none = self.t();
            self.line_fmt(format_args!("{none} = icmp eq ptr {v}, null"));
            self.line_fmt(format_args!("br i1 {none}, label %fgd{n}, label %fgr{n}"));
            let _ = writeln!(self.body, "fgr{n}:");
            for (i, fty, cell) in fields {
                let fp = self.field_ptr(&v, i, &owner);
                let fv = self.t();
                self.line_fmt(format_args!("{fv} = load ptr, ptr {fp}"));
                if cell {
                    self.emit_cell_release(&fv, &fty);
                } else {
                    self.emit_release(&fv, &fty);
                }
            }
            self.line_fmt(format_args!("br label %fgd{n}"));
            let _ = writeln!(self.body, "fgd{n}:");
            return;
        }
        let (v, _) = self.operand(b, o);
        self.emit_release(&v, &ty);
    }

    /// Wraps a top-level function so it can be used as a first-class value.
    ///
    /// A closure is called through an environment pointer and passes every
    /// `number` as a `double`, while a named function may hold its parameters
    /// as integers. The thunk is where the two conventions meet.
    /// The table a witness carries: the release for the value it holds, then
    /// one entry per method of the structural type, each already bound to that
    /// value.
    ///
    /// A value satisfies the type by having the methods, and its own layout is
    /// not the type's, so nothing can be read out of it by offset. What the
    /// entries are depends on where the method came from: a layout holds it as
    /// a field and the entry loads and calls it, and a builtin has it in the
    /// api table and the entry calls what that lowers to.
    /// The switch a method reads its `this` through: the object's header
    /// says which layout it is, or which view a witness is of, and each
    /// arm names the table for reading that as this view. A witness of
    /// the view itself is answered as it is. Nothing found stops the
    /// program by name, `undefined` included.
    /// Canonical descriptor type for a non-plain `Ty::Iface` receiver boxed in `TS_OBJ_DESC`.
    fn iface_desc_ty(ty: &Ty) -> Ty {
        match ty.inner() {
            Ty::Any => Ty::Unknown,
            other => other.clone(),
        }
    }

    /// Whether every concrete value flowing into `Ty::Iface(view)` is guaranteed
    /// to be an unwrapped non-closure `TS_OBJ_PLAIN` pointer (never a
    /// `TS_OBJ_DESC`, `Ty::Fn`, or `Ty::Unknown`) — safe for 0-instruction
    /// `ts_iface_identity`.
    fn view_is_plain_only(&self, view: u32) -> bool {
        self.view_plain_only.contains(&view)
    }

    /// Whether `Ty::Iface(view)` never carries a `TS_OBJ_DESC` wrapper (only
    /// unwrapped `TS_OBJ_PLAIN` classes, shapes, and/or `Ty::Fn` closures) —
    /// safe for `@tsi_plain_drop`, `ts_iface_is_wrapped == 0`, and inline
    /// `ts_iface_value`.
    fn view_has_no_desc(&self, view: u32) -> bool {
        self.view_no_desc.contains(&view)
    }

    /// Persistent `rc == 0` rodata `TS_OBJ_DESC` singleton pointer for `Ty::Undef` / `Ty::Module`.
    fn iface_const_singleton(&mut self, did: i64) -> String {
        if did < 0 {
            return "null".to_string();
        }
        self.iface_const_singletons.insert(did);
        format!("getelementptr inbounds ({{ i32, i32, i64, ptr }}, ptr @ts.iface.const.{did}, i32 0, i32 2)")
    }

    /// The switch a method reads its `this` through: unwrapped `TS_OBJ_PLAIN`
    /// layouts and compatible `TS_OBJ_DESC` boxes pass through with zero
    /// allocation, `undefined` returns the rodata absent singleton, and tagged
    /// `unknown` / `Record` values unwrap or box into a 16-byte `TS_OBJ_DESC`.
    fn view_function(&mut self, view: u32, arms: &[crate::mir::ViewArm]) -> String {
        self.rt_used("ts_alloc_raw");
        self.rt_used("ts_obj_dup");
        self.rt_used("ts_view_missing");
        self.rt_used("ts_iface_unwrap");
        let rec_sym = crate::mir::record_witness(view);
        let rec_info = self
            .witnesses
            .get(&rec_sym)
            .map(|t| {
                let recv = Self::iface_desc_ty(&t.receiver);
                (self.desc_id(&recv), recv)
            })
            .filter(|(id, _)| *id >= 0);
        let has_rec = rec_info.is_some();
        if has_rec {
            self.rt_used("ts_map_dup");
        }
        let unk_sym = format!("vt.{view}.unknown");
        let has_unk_table = self.witnesses.contains_key(&unk_sym);
        let unk_dup = if has_unk_table { self.tagged_retain(&Ty::Unknown) } else { None };
        let unk_did = if has_unk_table { self.desc_id(&Ty::Unknown) } else { -1 };
        let has_unk = has_unk_table && unk_dup.is_some() && unk_did >= 0;

        let undef_did = self.desc_id(&Ty::Undef);
        let absent_const = self.iface_const_singleton(undef_did);

        let closure_lid = self.closure_inline_lid.filter(|_| {
            has_unk_table
                || self.witnesses.values().any(|t| {
                    t.view == Some(view) && matches!(t.receiver.inner(), Ty::Fn(_))
                })
        });

        let mut unwrapped_lids: Vec<u32> = arms
            .iter()
            .filter(|arm| {
                !arm.is_view && self.witnesses.get(&arm.table).is_some_and(|t| t.unwrapped)
            })
            .map(|arm| arm.id)
            .collect();
        if let Some(clid) = closure_lid {
            unwrapped_lids.push(clid);
        }
        unwrapped_lids.sort_unstable();
        unwrapped_lids.dedup();
        let plain_ranges = coalesce_lid_ranges(&unwrapped_lids);

        // Non-plain `TS_OBJ_DESC` ids accepted directly by `view` (excluding `Ty::Unknown`,
        // which unwraps first so `TS_OBJ_DESC(Unknown(Foo))` recovers `Foo` if `view` has it).
        let mut direct_desc_ids: Vec<i64> = Vec::new();
        if undef_did >= 0 {
            direct_desc_ids.push(undef_did);
        }
        for table in self.witnesses.values() {
            if table.view == Some(view) && !table.unwrapped {
                let recv = Self::iface_desc_ty(&table.receiver);
                if matches!(recv, Ty::Iface(_) | Ty::Unknown) {
                    continue;
                }
                let did = self.desc_id(&recv);
                if did >= 0 {
                    direct_desc_ids.push(did);
                }
            }
        }
        direct_desc_ids.sort_unstable();
        direct_desc_ids.dedup();

        let fast_wrapper = if !plain_ranges.is_empty()
            && plain_ranges.len() <= 4
            && plain_ranges.iter().all(|(lo, hi)| lo == hi)
        {
            let mut s = "  %kp = getelementptr inbounds i8, ptr %p, i64 -4\n  \
                 %k = load i32, ptr %kp\n  \
                 %key = and i32 %k, 134217727\n"
                .to_string();
            let mut acc = String::new();
            for (i, &(lid, _)) in plain_ranges.iter().enumerate() {
                let pkey = TS_OBJ_PLAIN | ((lid & 524287) << 8);
                let _ = writeln!(s, "  %psame{i} = icmp eq i32 %key, {pkey}");
                if i == 0 {
                    acc = "%psame0".to_string();
                } else {
                    let _ = writeln!(s, "  %any{i} = or i1 {acc}, %psame{i}");
                    acc = format!("%any{i}");
                }
            }
            let _ = writeln!(s, "  br i1 {acc}, label %hit, label %slow");
            format!(
                "\ndefine internal ptr @ts.view.{view}(ptr %p) alwaysinline #0 {{\n\
                 entry:\n  \
                 %pi = ptrtoint ptr %p to i64\n  \
                 %nz = icmp ne i64 %pi, 0\n  \
                 %ptag = and i64 %pi, 7\n  \
                 %aligned = icmp eq i64 %ptag, 0\n  \
                 %ok = and i1 %nz, %aligned\n  \
                 br i1 %ok, label %chk, label %slow\n\
                 chk:\n\
                 {s}\
                 hit:\n  \
                 call void @ts_obj_dup(ptr %p)\n  \
                 ret ptr %p\n\
                 slow:\n  \
                 %r = call ptr @ts.view.{view}.slow(ptr %p)\n  \
                 ret ptr %r\n\
                 }}\n"
            )
        } else if !plain_ranges.is_empty() && plain_ranges.len() <= 3 {
            let mut s = format!(
                "  %kp = getelementptr inbounds i8, ptr %p, i64 -4\n  \
                 %k = load i32, ptr %kp\n  \
                 %ktag = and i32 %k, 255\n  \
                 %is_plain = icmp eq i32 %ktag, {TS_OBJ_PLAIN}\n  \
                 %lid0 = lshr i32 %k, 8\n  \
                 %lid = and i32 %lid0, 524287\n"
            );
            let mut acc = String::new();
            for (i, &(lo, hi)) in plain_ranges.iter().enumerate() {
                if lo == hi {
                    let _ = writeln!(s, "  %in_rng{i} = icmp eq i32 %lid, {lo}");
                } else {
                    let span = hi - lo;
                    if lo == 0 {
                        let _ = writeln!(s, "  %in_rng{i} = icmp ule i32 %lid, {span}");
                    } else {
                        let _ = writeln!(s, "  %off{i} = sub i32 %lid, {lo}");
                        let _ = writeln!(s, "  %in_rng{i} = icmp ule i32 %off{i}, {span}");
                    }
                }
                if i == 0 {
                    acc = "%in_rng0".to_string();
                } else {
                    let _ = writeln!(s, "  %any{i} = or i1 {acc}, %in_rng{i}");
                    acc = format!("%any{i}");
                }
            }
            let _ = writeln!(s, "  %plain_hit = and i1 %is_plain, {acc}");
            let _ = writeln!(s, "  br i1 %plain_hit, label %hit, label %slow");
            format!(
                "\ndefine internal ptr @ts.view.{view}(ptr %p) alwaysinline #0 {{\n\
                 entry:\n  \
                 %pi = ptrtoint ptr %p to i64\n  \
                 %nz = icmp ne i64 %pi, 0\n  \
                 %ptag = and i64 %pi, 7\n  \
                 %aligned = icmp eq i64 %ptag, 0\n  \
                 %ok = and i1 %nz, %aligned\n  \
                 br i1 %ok, label %chk, label %slow\n\
                 chk:\n\
                 {s}\
                 hit:\n  \
                 call void @ts_obj_dup(ptr %p)\n  \
                 ret ptr %p\n\
                 slow:\n  \
                 %r = call ptr @ts.view.{view}.slow(ptr %p)\n  \
                 ret ptr %r\n\
                 }}\n"
            )
        } else if let Some(clid) = closure_lid {
            let pkey = TS_OBJ_PLAIN | ((clid & 524287) << 8);
            format!(
                "\ndefine internal ptr @ts.view.{view}(ptr %p) alwaysinline #0 {{\n\
                 entry:\n  \
                 %pi = ptrtoint ptr %p to i64\n  \
                 %nz = icmp ne i64 %pi, 0\n  \
                 %ptag = and i64 %pi, 7\n  \
                 %aligned = icmp eq i64 %ptag, 0\n  \
                 %ok = and i1 %nz, %aligned\n  \
                 br i1 %ok, label %chk, label %slow\n\
                 chk:\n  \
                 %kp = getelementptr inbounds i8, ptr %p, i64 -4\n  \
                 %k = load i32, ptr %kp\n  \
                 %key = and i32 %k, 134217727\n  \
                 %psame = icmp eq i32 %key, {pkey}\n  \
                 br i1 %psame, label %hit, label %slow\n\
                 hit:\n  \
                 call void @ts_obj_dup(ptr %p)\n  \
                 ret ptr %p\n\
                 slow:\n  \
                 %r = call ptr @ts.view.{view}.slow(ptr %p)\n  \
                 ret ptr %r\n\
                 }}\n"
            )
        } else {
            format!(
                "\ndefine internal ptr @ts.view.{view}(ptr %p) alwaysinline #0 {{\n\
                 entry:\n  \
                 %r = call ptr @ts.view.{view}.slow(ptr %p)\n  \
                 ret ptr %r\n\
                 }}\n"
            )
        };

        let traced_view = self.cyclic.is_traced_iface(view);
        let sec = self.cold_section();
        let mut out = format!(
            "{fast_wrapper}\ndefine internal ptr @ts.view.{view}.slow(ptr %p) cold noinline #0{sec} {{\nentry:\n  %slot = alloca ptr\n"
        );
        let _ = write!(
            out,
            "  %isnull = icmp eq ptr %p, null\n  \
             br i1 %isnull, label %none, label %chk_tag\n\
             none:\n  \
             ret ptr {absent_const}\n\
             chk_tag:\n  \
             %pi = ptrtoint ptr %p to i64\n  \
             %ptag = and i64 %pi, 7\n  \
             %is_tagged = icmp ne i64 %ptag, 0\n  \
             br i1 %is_tagged, label %unwrap, label %read\n\
             read:\n  \
             %kp = getelementptr inbounds i8, ptr %p, i64 -4\n  \
             %k = load i32, ptr %kp\n  \
             %kind = and i32 %k, 255\n  \
             %is_desc = icmp eq i32 %kind, {TS_OBJ_DESC}\n  \
             br i1 %is_desc, label %desc, label %chk_plain\n\
             chk_plain:\n  \
             %is_plain = icmp eq i32 %kind, {TS_OBJ_PLAIN}\n  \
             br i1 %is_plain, label %read.plain, label %missing\n\
             read.plain:\n  \
             %id0 = lshr i32 %k, 8\n  \
             %id = and i32 %id0, 524287\n  \
             br label %lay\n"
        );

        let desc_cases: Vec<String> = direct_desc_ids
            .iter()
            .map(|did| format!("i64 {did}, label %self"))
            .collect();
        let _ = write!(
            out,
            "desc:\n  %did = load i64, ptr %p\n  switch i64 %did, label %unwrap [{}]\n",
            desc_cases.join(" ")
        );

        let mut lay_arms: Vec<String> = Vec::new();
        let mut seen_lay_ids: HashSet<u32> = HashSet::default();
        let mut boxed_lay_blocks = String::new();
        let mut has_unwrapped_lay = false;
        for (n, arm) in arms.iter().enumerate() {
            if arm.is_view {
                continue;
            }
            let lid = arm.id;
            if let Some(table) = self.witnesses.get(&arm.table) {
                if table.unwrapped {
                    if seen_lay_ids.insert(lid) {
                        lay_arms.push(format!("i32 {lid}, label %lay.unwrapped"));
                        has_unwrapped_lay = true;
                    }
                } else {
                    let recv = Self::iface_desc_ty(&table.receiver);
                    let did = self.desc_id(&recv);
                    if did >= 0 && seen_lay_ids.insert(lid) {
                        let btraced = traced_view && self.cyclic.traced_child(&table.receiver).is_some();
                        let bkind = TS_OBJ_DESC | if btraced { TS_TRACED } else { 0 };
                        lay_arms.push(format!("i32 {lid}, label %barm{n}"));
                        let _ = write!(
                            boxed_lay_blocks,
                            "barm{n}:\n  call void @ts_obj_dup(ptr %lay.obj)\n  \
                             %bw{n} = call ptr @ts_alloc_raw(i64 16, i32 {bkind})\n  \
                             store i64 {did}, ptr %bw{n}\n  \
                             %bvp{n} = getelementptr inbounds i8, ptr %bw{n}, i64 8\n  \
                             store ptr %lay.obj, ptr %bvp{n}\n  \
                             ret ptr %bw{n}\n"
                        );
                    }
                }
            }
        }
        if let Some(clid) = closure_lid
            && seen_lay_ids.insert(clid)
        {
            lay_arms.push(format!("i32 {clid}, label %lay.unwrapped"));
            has_unwrapped_lay = true;
        }

        let miss_label = if has_unk { "%lay.miss" } else { "%missing" };
        let non_plain_label = if has_rec { "%unwrap.chk_rec" } else { miss_label };
        let _ = write!(
            out,
            "unwrap:\n  %ukind = call i32 @ts_iface_unwrap(ptr %p, ptr %slot)\n  \
             %inner = load ptr, ptr %slot\n  \
             %iplain = icmp eq i32 %ukind, 1\n  \
             br i1 %iplain, label %unwrap.lay, label {non_plain_label}\n\
             unwrap.lay:\n  \
             %ikp = getelementptr inbounds i8, ptr %inner, i64 -4\n  \
             %ik = load i32, ptr %ikp\n  \
             %iid0 = lshr i32 %ik, 8\n  \
             %iid = and i32 %iid0, 524287\n  \
             br label %lay\n"
        );
        if let Some((rec_did, rec_recv)) = rec_info {
            let rec_traced = traced_view && self.cyclic.traced_child(&rec_recv).is_some();
            let rec_kind = TS_OBJ_DESC | if rec_traced { TS_TRACED } else { 0 };
            let _ = write!(
                out,
                "unwrap.chk_rec:\n  %irec = icmp eq i32 %ukind, 2\n  \
                 br i1 %irec, label %unwrap.rec, label {miss_label}\n\
                 unwrap.rec:\n  \
                 call void @ts_map_dup(ptr %inner)\n  \
                 %rw = call ptr @ts_alloc_raw(i64 16, i32 {rec_kind})\n  \
                 store i64 {rec_did}, ptr %rw\n  \
                 %rvp = getelementptr inbounds i8, ptr %rw, i64 8\n  \
                 store ptr %inner, ptr %rvp\n  \
                 ret ptr %rw\n"
            );
        }
        if has_unk {
            let dup = unk_dup.as_deref().unwrap();
            let counted = self.unknown_counted_tag();
            let unk_traced = traced_view && self.cyclic.traced_child(&Ty::Unknown).is_some();
            let unk_traced_kind = TS_OBJ_DESC | TS_TRACED;
            let _ = write!(
                out,
                "lay.miss:\n  br i1 %is_tagged, label %unwrap.unk, label %lay.miss.not_tag\n\
                 lay.miss.not_tag:\n  \
                 %lm_kp = getelementptr inbounds i8, ptr %p, i64 -4\n  \
                 %lm_k = load i32, ptr %lm_kp\n  \
                 %lm_tag = and i32 %lm_k, 255\n  \
                 %lm_isd = icmp eq i32 %lm_tag, {TS_OBJ_DESC}\n  \
                 br i1 %lm_isd, label %lay.miss.chk_did, label %missing\n\
                 lay.miss.chk_did:\n  \
                 %lm_did = load i64, ptr %p\n  \
                 %lm_unk = icmp eq i64 %lm_did, {unk_did}\n  \
                 br i1 %lm_unk, label %self, label %missing\n"
            );
            if !self.rc_check && counted < 8 {
                let cmp = if self.num_inline() { "icmp sgt" } else { "icmp ne" };
                let (unk_kind_sel, unk_kind_arg) = if unk_traced {
                    (
                        format!(
                            "  %ukind_alloc = select i1 %uneed, i32 {unk_traced_kind}, i32 {TS_OBJ_DESC}\n"
                        ),
                        "%ukind_alloc".to_string(),
                    )
                } else {
                    (String::new(), TS_OBJ_DESC.to_string())
                };
                let _ = write!(
                    out,
                    "unwrap.unk:\n  \
                     %ucnt = icmp uge i64 %ptag, {counted}\n  \
                     %uptr = {cmp} i64 %pi, 0\n  \
                     %uneed = and i1 %uptr, %ucnt\n  \
                     br i1 %uneed, label %unwrap.unk.dup, label %unwrap.unk.alloc\n\
                     unwrap.unk.dup:\n  \
                     call void @{dup}(ptr %p)\n  \
                     br label %unwrap.unk.alloc\n\
                     unwrap.unk.alloc:\n\
                     {unk_kind_sel}  %uw = call ptr @ts_alloc_raw(i64 16, i32 {unk_kind_arg})\n  \
                     store i64 {unk_did}, ptr %uw\n  \
                     %uvp = getelementptr inbounds i8, ptr %uw, i64 8\n  \
                     store ptr %p, ptr %uvp\n  \
                     ret ptr %uw\n"
                );
            } else {
                let uk = if unk_traced { unk_traced_kind } else { TS_OBJ_DESC };
                let _ = write!(
                    out,
                    "unwrap.unk:\n  \
                     call void @{dup}(ptr %p)\n  \
                     %uw = call ptr @ts_alloc_raw(i64 16, i32 {uk})\n  \
                     store i64 {unk_did}, ptr %uw\n  \
                     %uvp = getelementptr inbounds i8, ptr %uw, i64 8\n  \
                     store ptr %p, ptr %uvp\n  \
                     ret ptr %uw\n"
                );
            }
        }
        let _ = write!(
            out,
            "lay:\n  %lay.obj = phi ptr [ %p, %read.plain ], [ %inner, %unwrap.lay ]\n  \
             %lay.id = phi i32 [ %id, %read.plain ], [ %iid, %unwrap.lay ]\n  \
             switch i32 %lay.id, label {miss_label} [{}]\n",
            lay_arms.join(" ")
        );
        out.push_str(&boxed_lay_blocks);
        if has_unwrapped_lay {
            out.push_str("lay.unwrapped:\n  call void @ts_obj_dup(ptr %lay.obj)\n  ret ptr %lay.obj\n");
        }
        out.push_str("self:\n  call void @ts_obj_dup(ptr %p)\n  ret ptr %p\n");
        out.push_str("missing:\n  call void @ts_view_missing(ptr %p)\n  unreachable\n}\n");
        out
    }

    /// Whether `ty` is an immutable plain layout (class whose subclasses are
    /// all immutable, or immutable shape) whose `TS_TRACED` header bit is fixed
    /// at construction.
    fn is_immutable_iface_receiver(&self, ty: &Ty) -> bool {
        match ty.inner() {
            Ty::Class(c) => {
                self.cyclic
                    .of(&FieldOwner::Class(c.clone()))
                    .is_some_and(|id| self.cyclic.is_immutable_id(id as usize))
                    && self.a.class_values(c).iter().all(|sub| {
                        self.cyclic
                            .of(&FieldOwner::Class(sub.clone()))
                            .is_none_or(|id| self.cyclic.is_immutable_id(id as usize))
                    })
            }
            Ty::Shape(s) => self
                .cyclic
                .of(&FieldOwner::Shape(*s))
                .is_some_and(|id| self.cyclic.is_immutable_id(id as usize)),
            _ => false,
        }
    }

    fn fn_thunk(&mut self, name: &str) -> String {
        let Some(sig) = self.a.fns.get(name).cloned() else { return String::new() };
        let mut decls = vec!["ptr %env".to_string()];
        let mut args = Vec::new();
        let mut pre = String::new();
        // The receiver a `this` parameter declared, where a closure's entry
        // takes it: after the environment and ahead of the parameters.
        if sig.receiver.is_some() {
            decls.push("ptr %this".to_string());
            args.push("ptr %this".to_string());
        }
        for (i, (ty, r)) in sig.params.iter().zip(&sig.param_repr).enumerate() {
            let outer = if ty.is_num() { "double" } else { ty.ll_held(Repr::F64) };
            decls.push(format!("{outer} %p{i}"));
            if ty.is_num() && *r == Repr::Int {
                let _ = writeln!(pre, "  %c{i} = fptosi double %p{i} to i64");
                args.push(format!("i64 %c{i}"));
            } else {
                args.push(format!("{outer} %p{i}"));
            }
        }
        // The count the caller wrote, which arrives here as the closure ABI's
        // last parameter and is handed straight on to a body that takes one.
        // It used to be the declared arity written out as a constant, so a
        // call through a closure filled every default in and none of them
        // applied: `const d = f; d("x")` on an `f(a, b = "D")` read the null
        // the call site padded with as a string. `pad_and_count` is the same
        // line at a direct call.
        decls.push("i64 %argcount".to_string());
        if sig.takes_argc() {
            args.push("i64 %argcount".to_string());
        }
        let ret = sig.call_result();
        let ret_outer = if ret.is_num() { "double" } else { ret.ll_ret() };
        let sym = sig.ll_name.trim_start_matches('@').to_string();
        let attrs = if self.unwinding.contains(&sym) {
            self.unwind_attr_used = true;
            "#1"
        } else { "#0" };
        let mut b = String::new();
        let _ = writeln!(
            b,
            "\ndefine internal {ret_outer} @ts.{name}.thunk({}) {attrs} {{\nentry:",
            decls.join(", ")
        );
        b.push_str(&pre);
        if matches!(ret, Ty::Void | Ty::Never) {
            let _ = writeln!(b, "  call void @{sym}({})", args.join(", "));
            let _ = writeln!(b, "  ret void");
        } else {
            let _ = writeln!(
                b,
                "  %r = call {} @{sym}({})",
                ret.ll_repr(sig.ret_repr),
                args.join(", ")
            );
            if ret.is_num() && sig.ret_repr == Repr::Int {
                let _ = writeln!(b, "  %rf = sitofp i64 %r to double\n  ret double %rf");
            } else {
                let _ = writeln!(b, "  ret {ret_outer} %r");
            }
        }
        let _ = writeln!(b, "}}");
        b
    }

    /// A class and everything that derives from it, in declaration order so the
    /// emitted test does not depend on hash iteration.
    /// Whether the program can build one of these.
    ///
    /// An empty set is every class, which is what the paths that do not run
    /// the reachability walk leave behind: they emit what they always did.
    fn live(&self, class: &str) -> bool {
        self.live_classes.is_empty() || self.live_classes.contains(class)
    }

    fn shape_live(&self, id: u32) -> bool {
        self.live_shapes.as_ref().is_none_or(|live| live.contains(&id))
    }

    fn precompute_descendants(&mut self) {
        let mut map: HashMap<String, Vec<String>> = HashMap::default();
        for name in &self.a.class_order {
            if !self.live(name) {
                continue;
            }
            let mut cur = Some(name.as_str());
            while let Some(k) = cur {
                map.entry(k.to_string()).or_default().push(name.clone());
                cur = self.a.classes.get(k).and_then(|c| c.base.as_deref());
            }
        }
        self.descendants_cache = std::sync::Arc::new(map);
    }

    fn has_unwrapped_witnesses(&self) -> bool {
        self.witnesses.values().any(|t| t.unwrapped)
    }

    fn is_non_native_class(&self, c: &str) -> bool {
        self.a.classes.get(c).is_some_and(|ci| ci.native.is_none())
            && crate::infer::Infer::native_of(self.a, c).is_none()
    }

    /// All live shape layouts reachable from `shape` via `Analysis::widened`
    /// (including `shape` itself if live), sorted and deduplicated.
    fn transitive_widened(&self, shape: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut seen: HashSet<u32> = HashSet::default();
        let mut stack = vec![shape];
        seen.insert(shape);
        while let Some(cur) = stack.pop() {
            if self.shape_live(cur) {
                out.push(cur);
            }
            if let Some(ws) = self.a.widened.get(&cur) {
                for &w in ws.iter() {
                    if seen.insert(w) {
                        stack.push(w);
                    }
                }
            }
        }
        out.sort_unstable();
        out
    }

    fn precompute_bound_slots(&mut self) {
        if self.witnesses.is_empty() {
            self.view_plain_only = Arc::new(HashSet::default());
            self.view_no_desc = Arc::new(HashSet::default());
            return;
        }
        let mut by_view: HashMap<u32, Vec<&crate::mir::WitnessTable>> = HashMap::default();
        for table in self.witnesses.values() {
            if let Some(view) = table.view {
                by_view.entry(view).or_default().push(table);
            }
        }
        // `view_has_boxed_desc`: whether `view` can carry a `TS_OBJ_DESC` box.
        // Unwrapped `Ty::Fn(_)` travels as bare `TS_OBJ_PLAIN` (`closure_inline_lid`)
        // when `closure_inline_lid.is_some()`, so it does NOT set this flag.
        // `view_has_fn_or_desc`: also true if `view` has `Ty::Fn(_)` or `Ty::Unknown`,
        // guarding 0-instruction `ts_iface_identity` (`Ty::Fn` needs `ts_closure_identity`).
        let mut view_has_boxed_desc: HashMap<u32, bool> = HashMap::default();
        let mut view_has_fn_or_desc: HashMap<u32, bool> = HashMap::default();
        for (&view, tables) in &by_view {
            let mut has_boxed_desc = self.views.contains_key(&view);
            let mut has_fn = false;
            for table in tables {
                if matches!(table.receiver.inner(), Ty::Fn(_) | Ty::Unknown | Ty::Any) {
                    has_fn = true;
                }
                if !table.unwrapped {
                    has_boxed_desc = true;
                    continue;
                }
                match table.receiver.inner() {
                    Ty::Class(base) => {
                        let mut subs = self.descendants(base);
                        if self.live(base) && !subs.iter().any(|s| s == base) {
                            subs.push(base.clone());
                        }
                        for sub in subs {
                            if !self.is_non_native_class(&sub)
                                || self.layout_id(&FieldOwner::Class(sub)).is_none()
                            {
                                has_boxed_desc = true;
                            }
                        }
                    }
                    Ty::Shape(s) => {
                        for w in self.transitive_widened(*s) {
                            if self.layout_id(&FieldOwner::Shape(w)).is_none() {
                                has_boxed_desc = true;
                            }
                        }
                    }
                    Ty::Fn(_) => {
                        if self.closure_inline_lid.is_none() {
                            has_boxed_desc = true;
                        }
                    }
                    _ => {
                        has_boxed_desc = true;
                    }
                }
            }
            view_has_boxed_desc.insert(view, has_boxed_desc);
            view_has_fn_or_desc.insert(view, has_boxed_desc || has_fn);
        }
        for &view in self.views.keys() {
            view_has_boxed_desc.insert(view, true);
            view_has_fn_or_desc.insert(view, true);
        }
        // Belt-and-suspenders propagation across recast edges.
        loop {
            let mut changed = false;
            for &(from, to) in self.recasts.keys() {
                if view_has_boxed_desc.get(&from).copied().unwrap_or(false) {
                    let entry = view_has_boxed_desc.entry(to).or_insert(false);
                    if !*entry {
                        *entry = true;
                        changed = true;
                    }
                }
                if view_has_fn_or_desc.get(&from).copied().unwrap_or(false) {
                    let entry = view_has_fn_or_desc.entry(to).or_insert(false);
                    if !*entry {
                        *entry = true;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        let no_desc: HashSet<u32> = by_view
            .keys()
            .copied()
            .filter(|v| !view_has_boxed_desc.get(v).copied().unwrap_or(true))
            .collect();
        let plain_only: HashSet<u32> = by_view
            .keys()
            .copied()
            .filter(|v| !view_has_fn_or_desc.get(v).copied().unwrap_or(true))
            .collect();
        self.view_no_desc = Arc::new(no_desc);
        self.view_plain_only = Arc::new(plain_only);

        let mut plans: HashMap<(u32, u32), BoundDispatchPlan> = HashMap::default();
        for (view, tables) in by_view {
            let view_boxed_desc = view_has_boxed_desc.get(&view).copied().unwrap_or(true);
            let view_has_unk = tables
                .iter()
                .any(|t| matches!(t.receiver.inner(), Ty::Unknown | Ty::Any));
            let max_slots = tables
                .iter()
                .map(|t| t.entries.len() + t.properties.len())
                .max()
                .unwrap_or(0);
            let mut candidate_classes: BTreeSet<String> = BTreeSet::new();
            for table in &tables {
                if table.unwrapped
                    && let Ty::Class(base) = table.receiver.inner()
                {
                    if self.live(base) && self.is_non_native_class(base) {
                        candidate_classes.insert(base.clone());
                    }
                    for sub in self.descendants(base) {
                        if self.is_non_native_class(&sub) {
                            candidate_classes.insert(sub);
                        }
                    }
                }
            }
            for slot in 0..max_slots {
                let mut explicit_class: HashMap<&str, Option<String>> = HashMap::default();
                let mut explicit_shape: std::collections::BTreeMap<u32, Option<String>> =
                    std::collections::BTreeMap::new();
                let mut desc_map: std::collections::BTreeMap<i64, String> =
                    std::collections::BTreeMap::new();
                let mut fn_map: std::collections::BTreeMap<i64, String> =
                    std::collections::BTreeMap::new();
                let mut fn_table_count: usize = 0;
                let mut fn_has_none = false;
                let mut unknown_entry: Option<String> = None;
                for table in &tables {
                    let entry = if slot < table.entries.len() {
                        table.entries[slot].clone()
                    } else {
                        table.properties.get(slot - table.entries.len()).and_then(|e| e.clone())
                    };
                    if !table.unwrapped {
                        let recv = Self::iface_desc_ty(&table.receiver);
                        if matches!(recv, Ty::Unknown) && let Some(sym) = &entry {
                            unknown_entry = Some(sym.clone());
                        }
                        if !matches!(recv, Ty::Iface(_)) {
                            let did = self.desc_id(&recv);
                            if did >= 0
                                && let Some(sym) = entry
                            {
                                desc_map.insert(did, sym);
                            }
                        }
                        continue;
                    }
                    match table.receiver.inner() {
                        Ty::Class(c) => {
                            explicit_class.insert(c.as_str(), entry);
                        }
                        Ty::Shape(s) => {
                            explicit_shape.insert(*s, entry);
                        }
                        Ty::Fn(_) => {
                            fn_table_count += 1;
                            let did = self.desc_id(table.receiver.inner());
                            if let Some(sym) = entry {
                                if did >= 0 {
                                    if self.closure_inline_lid.is_some() {
                                        fn_map.insert(did, sym);
                                    } else {
                                        desc_map.insert(did, sym);
                                    }
                                }
                            } else {
                                fn_has_none = true;
                            }
                        }
                        _ => {
                            let recv = Self::iface_desc_ty(&table.receiver);
                            if !matches!(recv, Ty::Iface(_)) {
                                let did = self.desc_id(&recv);
                                if did >= 0
                                    && let Some(sym) = entry
                                {
                                    desc_map.insert(did, sym);
                                }
                            }
                        }
                    }
                }
                let mut plain_entries: std::collections::BTreeMap<u32, Option<String>> =
                    std::collections::BTreeMap::new();
                for sub in &candidate_classes {
                    let mut cur = Some(sub.as_str());
                    while let Some(k) = cur {
                        if let Some(entry) = explicit_class.get(k) {
                            if let Some(lid) = self.layout_id(&FieldOwner::Class(sub.clone())) {
                                plain_entries.insert(lid, entry.clone());
                            }
                            break;
                        }
                        cur = self.a.classes.get(k).and_then(|ci| ci.base.as_deref());
                    }
                }
                for (&s, entry) in &explicit_shape {
                    if self.shape_live(s)
                        && let Some(lid) = self.layout_id(&FieldOwner::Shape(s))
                    {
                        plain_entries.insert(lid, entry.clone());
                    }
                }
                for (&s, entry) in &explicit_shape {
                    for w in self.transitive_widened(s) {
                        if let Some(lid) = self.layout_id(&FieldOwner::Shape(w)) {
                            plain_entries.entry(lid).or_insert_with(|| entry.clone());
                        }
                    }
                }
                let mut fn_entries: Vec<(i64, String)> = Vec::new();
                let mut fn_unknown_entry: Option<String> = None;
                let mut has_fn_plain = false;
                if let Some(clid) = self.closure_inline_lid
                    && (fn_table_count > 0 || view_has_unk)
                {
                    let mut unique_fn_sym: Option<&str> = None;
                    let mut all_same_fn_sym = !fn_has_none && !fn_map.is_empty();
                    for sym in fn_map.values() {
                        match unique_fn_sym {
                            None => unique_fn_sym = Some(sym.as_str()),
                            Some(prev) if prev == sym.as_str() => {}
                            Some(_) => {
                                all_same_fn_sym = false;
                                break;
                            }
                        }
                    }
                    if !view_has_unk && all_same_fn_sym {
                        // Single-target `closure_inline_lid` fast path: dispatches
                        // in 0 branches (Tier 1 Monomorphic) or 1 `and + cmp` (Tier 2).
                        plain_entries.insert(clid, unique_fn_sym.map(str::to_string));
                    } else if !view_has_unk && fn_map.is_empty() {
                        plain_entries.insert(clid, None);
                    } else {
                        fn_entries = fn_map.into_iter().collect();
                        fn_unknown_entry = unknown_entry;
                        has_fn_plain = true;
                    }
                }
                let has_desc = view_boxed_desc || has_fn_plain;
                let desc_entries: Vec<(i64, String)> = desc_map.into_iter().collect();
                let plain_any_some = plain_entries.values().any(|e| e.is_some());
                let has_slow_entries = !desc_entries.is_empty()
                    || !fn_entries.is_empty()
                    || fn_unknown_entry.is_some();
                let plan = if !plain_any_some && !has_slow_entries {
                    BoundDispatchPlan::AlwaysNull
                } else if plain_entries.is_empty() {
                    BoundDispatchPlan::DescOnly {
                        desc_entries,
                        fn_entries,
                        unknown_entry: fn_unknown_entry,
                    }
                } else {
                    let mut by_fn: std::collections::BTreeMap<Option<String>, Vec<u32>> =
                        std::collections::BTreeMap::new();
                    for (&lid, sym) in &plain_entries {
                        by_fn.entry(sym.clone()).or_default().push(lid);
                    }
                    let mut groups: Vec<(Option<String>, Vec<LidRange>, usize)> = by_fn
                        .into_iter()
                        .map(|(sym, lids)| {
                            let count = lids.len();
                            let ranges = coalesce_lid_ranges(&lids);
                            (sym, ranges, count)
                        })
                        .collect();
                    groups.sort_by(|a, b| {
                        b.0.is_some()
                            .cmp(&a.0.is_some())
                            .then_with(|| b.2.cmp(&a.2))
                            .then_with(|| a.0.cmp(&b.0))
                    });
                    let groups: Vec<BoundLidGroup> =
                        groups.into_iter().map(|(s, r, _)| (s, r)).collect();
                    let total_ranges: usize = groups.iter().map(|(_, rs)| rs.len()).sum();
                    if !has_desc
                        && groups.len() == 1
                        && let Some(sym) = &groups[0].0
                    {
                        BoundDispatchPlan::Monomorphic(sym.clone())
                    } else if groups.len() <= 4 && total_ranges <= 8 {
                        BoundDispatchPlan::Oligomorphic {
                            groups,
                            has_desc,
                            has_fn_plain,
                            desc_entries,
                            fn_entries,
                            unknown_entry: fn_unknown_entry,
                        }
                    } else {
                        let min_lid = *plain_entries.keys().next().unwrap();
                        let max_lid = *plain_entries.keys().next_back().unwrap();
                        if max_lid - min_lid <= 256 {
                            let len = (max_lid - min_lid + 1) as usize;
                            let mut entries: Vec<Option<String>> = vec![None; len];
                            for (&lid, sym) in &plain_entries {
                                entries[(lid - min_lid) as usize] = sym.clone();
                            }
                            let has_null = entries.iter().any(|e| e.is_none());
                            BoundDispatchPlan::DenseTable {
                                min_lid,
                                entries,
                                has_null,
                                has_desc,
                                has_fn_plain,
                                desc_entries,
                                fn_entries,
                                unknown_entry: fn_unknown_entry,
                            }
                        } else {
                            let entries: Vec<(u32, String)> = plain_entries
                                .into_iter()
                                .filter_map(|(lid, sym)| sym.map(|s| (lid, s)))
                                .collect();
                            BoundDispatchPlan::SparseSwitch {
                                entries,
                                has_desc,
                                has_fn_plain,
                                desc_entries,
                                fn_entries,
                                unknown_entry: fn_unknown_entry,
                            }
                        }
                    }
                };
                plans.insert((view, slot as u32), plan);
            }
        }
        self.bound_plans = Arc::new(plans);
    }

    fn emit_bound_desc_fn(&mut self, key: &BoundDescKey) -> String {
        let (desc_entries, fn_entries, unknown_entry) =
            match self.bound_plans.get(&(key.view, key.slot)) {
                Some(
                    BoundDispatchPlan::DescOnly {
                        desc_entries,
                        fn_entries,
                        unknown_entry,
                    }
                    | BoundDispatchPlan::Oligomorphic {
                        desc_entries,
                        fn_entries,
                        unknown_entry,
                        ..
                    }
                    | BoundDispatchPlan::DenseTable {
                        desc_entries,
                        fn_entries,
                        unknown_entry,
                        ..
                    }
                    | BoundDispatchPlan::SparseSwitch {
                        desc_entries,
                        fn_entries,
                        unknown_entry,
                        ..
                    },
                ) => (desc_entries.clone(), fn_entries.clone(), unknown_entry.clone()),
                _ => (Vec::new(), Vec::new(), None),
            };
        let desc_tag = self.unknown_slot_tag(crate::ty::SumSlot::Desc);
        let unk_target = unknown_entry.as_deref().zip(desc_tag);
        let has_fn_dispatch =
            self.closure_inline_lid.is_some() && (!fn_entries.is_empty() || unk_target.is_some());
        let sym = bound_desc_sym(key);
        let may_unwind = desc_entries
            .iter()
            .any(|(_, f)| self.unwinding.contains(f.trim_start_matches('@')))
            || fn_entries
                .iter()
                .any(|(_, f)| self.unwinding.contains(f.trim_start_matches('@')))
            || unk_target
                .is_some_and(|(f, _)| self.unwinding.contains(f.trim_start_matches('@')));
        let attrs = if may_unwind {
            self.unwind_attr_used = true;
            "#1"
        } else {
            "#0"
        };
        let mut param_decls = vec!["ptr %w".to_string()];
        let mut desc_call_args = vec!["ptr %data".to_string()];
        let mut fn_call_args = vec!["ptr %w".to_string()];
        let mut unk_call_args = vec!["ptr %u".to_string()];
        for (i, ll) in key.param_lls.iter().enumerate() {
            param_decls.push(format!("{ll} %a{i}"));
            let arg = format!("{ll} %a{i}");
            desc_call_args.push(arg.clone());
            fn_call_args.push(arg.clone());
            unk_call_args.push(arg);
        }
        let params_str = param_decls.join(", ");
        let desc_args_str = desc_call_args.join(", ");
        let fn_args_str = fn_call_args.join(", ");
        let unk_args_str = unk_call_args.join(", ");
        let void = key.ret_ll == "void";
        let absent_ret = if void {
            "  ret void\n".to_string()
        } else {
            format!("  ret {} {}\n", key.ret_ll, key.default_val)
        };
        let sec = self.cold_section();
        if desc_entries.is_empty() && !has_fn_dispatch {
            return format!(
                "\ndefine internal {} @{sym}({params_str}) cold noinline {attrs}{sec} {{\nentry:\n{absent_ret}}}\n",
                key.ret_ll
            );
        }
        let mut body = String::new();
        let _ = write!(
            body,
            "entry:\n  \
             %kp = getelementptr inbounds i8, ptr %w, i64 -4\n  \
             %k = load i32, ptr %kp\n"
        );
        if !desc_entries.is_empty() {
            let not_desc = if has_fn_dispatch { "%not_desc" } else { "%absent" };
            let _ = write!(
                body,
                "  %ktag = and i32 %k, 255\n  \
                 %is_desc = icmp eq i32 %ktag, {TS_OBJ_DESC}\n  \
                 br i1 %is_desc, label %desc_box, label {not_desc}\n"
            );
        } else {
            let _ = writeln!(body, "  br label %not_desc");
        }
        if has_fn_dispatch {
            let clid = self.closure_inline_lid.unwrap();
            let clo_key = TS_OBJ_PLAIN | ((clid & 524287) << 8);
            let _ = write!(
                body,
                "not_desc:\n  \
                 %key = and i32 %k, 134217727\n  \
                 %is_clo = icmp eq i32 %key, {clo_key}\n  \
                 br i1 %is_clo, label %fn_clo, label %absent\n"
            );
            if !fn_entries.is_empty() {
                let mut fn_by_sym: std::collections::BTreeMap<&str, Vec<i64>> =
                    std::collections::BTreeMap::new();
                for (did, f) in &fn_entries {
                    fn_by_sym.entry(f.trim_start_matches('@')).or_default().push(*did);
                }
                let mut fn_cases = Vec::new();
                let mut fn_blocks = String::new();
                for (idx, (f, dids)) in fn_by_sym.into_iter().enumerate() {
                    for did in dids {
                        fn_cases.push(format!("i64 {did}, label %f{idx}"));
                    }
                    if void {
                        let _ = write!(
                            fn_blocks,
                            "f{idx}:\n  call void @{f}({fn_args_str})\n  ret void\n"
                        );
                    } else {
                        let _ = write!(
                            fn_blocks,
                            "f{idx}:\n  %fr{idx} = call {} @{f}({fn_args_str})\n  ret {} %fr{idx}\n",
                            key.ret_ll, key.ret_ll
                        );
                    }
                }
                let default_fn = if unk_target.is_some() { "%fn_unk" } else { "%absent" };
                let _ = write!(
                    body,
                    "fn_clo:\n  \
                     %sp = getelementptr inbounds %TsClosure, ptr %w, i32 0, i32 6\n  \
                     %sd32 = load i32, ptr %sp\n  \
                     %sd = sext i32 %sd32 to i64\n  \
                     switch i64 %sd, label {default_fn} [ {} ]\n\
                     {fn_blocks}",
                    fn_cases.join(" ")
                );
                if let Some((unk_sym, dtag)) = unk_target {
                    let f = unk_sym.trim_start_matches('@');
                    let _ = write!(
                        body,
                        "fn_unk:\n  \
                         %wi = ptrtoint ptr %w to i64\n  \
                         %ut = or i64 %wi, {dtag}\n  \
                         %u = inttoptr i64 %ut to ptr\n"
                    );
                    if void {
                        let _ = write!(body, "  call void @{f}({unk_args_str})\n  ret void\n");
                    } else {
                        let _ = write!(
                            body,
                            "  %ur = call {} @{f}({unk_args_str})\n  ret {} %ur\n",
                            key.ret_ll, key.ret_ll
                        );
                    }
                }
            } else if let Some((unk_sym, dtag)) = unk_target {
                let f = unk_sym.trim_start_matches('@');
                let _ = write!(
                    body,
                    "fn_clo:\n  \
                     %wi = ptrtoint ptr %w to i64\n  \
                     %ut = or i64 %wi, {dtag}\n  \
                     %u = inttoptr i64 %ut to ptr\n"
                );
                if void {
                    let _ = write!(body, "  call void @{f}({unk_args_str})\n  ret void\n");
                } else {
                    let _ = write!(
                        body,
                        "  %ur = call {} @{f}({unk_args_str})\n  ret {} %ur\n",
                        key.ret_ll, key.ret_ll
                    );
                }
            }
        }
        if !desc_entries.is_empty() {
            let mut by_fn: std::collections::BTreeMap<&str, Vec<i64>> =
                std::collections::BTreeMap::new();
            for (did, f) in &desc_entries {
                by_fn.entry(f.trim_start_matches('@')).or_default().push(*did);
            }
            let mut cases = Vec::new();
            let mut blocks = String::new();
            for (idx, (f, dids)) in by_fn.into_iter().enumerate() {
                for did in dids {
                    cases.push(format!("i64 {did}, label %d{idx}"));
                }
                if void {
                    let _ = write!(
                        blocks,
                        "d{idx}:\n  call void @{f}({desc_args_str})\n  ret void\n"
                    );
                } else {
                    let _ = write!(
                        blocks,
                        "d{idx}:\n  %r{idx} = call {} @{f}({desc_args_str})\n  ret {} %r{idx}\n",
                        key.ret_ll, key.ret_ll
                    );
                }
            }
            let _ = write!(
                body,
                "desc_box:\n  \
                 %did = load i64, ptr %w\n  \
                 %dp = getelementptr inbounds i8, ptr %w, i64 8\n  \
                 %data = load ptr, ptr %dp\n  \
                 switch i64 %did, label %absent [ {} ]\n\
                 {blocks}",
                cases.join(" ")
            );
        }
        let _ = write!(body, "absent:\n{absent_ret}");
        format!(
            "\ndefine internal {} @{sym}({params_str}) cold noinline {attrs}{sec} {{\n{body}}}\n",
            key.ret_ll
        )
    }

    fn emit_bound_disp_table(&self, view: u32, slot: u32) -> String {
        let Some(BoundDispatchPlan::DenseTable { entries, .. }) =
            self.bound_plans.get(&(view, slot))
        else {
            return String::new();
        };
        let n = entries.len();
        let elems: Vec<String> = entries
            .iter()
            .map(|e| match e {
                Some(sym) => format!("ptr @{}", sym.trim_start_matches('@')),
                None => "ptr null".to_string(),
            })
            .collect();
        format!(
            "\n@vt.disp.{view}.{slot}.tbl = private unnamed_addr constant [{n} x ptr] [{}]\n",
            elems.join(", ")
        )
    }

    fn emit_bound_lookup_fn(&self, view: u32, slot: u32) -> String {
        let Some(BoundDispatchPlan::SparseSwitch { entries, .. }) =
            self.bound_plans.get(&(view, slot))
        else {
            return String::new();
        };
        let mut by_sym: std::collections::BTreeMap<&str, Vec<u32>> =
            std::collections::BTreeMap::new();
        for (lid, sym) in entries {
            by_sym.entry(sym.trim_start_matches('@')).or_default().push(*lid);
        }
        let mut cases = Vec::new();
        let mut blocks = String::new();
        for (idx, (sym, lids)) in by_sym.into_iter().enumerate() {
            for lid in lids {
                cases.push(format!("i32 {lid}, label %r{idx}"));
            }
            let _ = writeln!(blocks, "r{idx}:\n  ret ptr @{sym}");
        }
        format!(
            "\ndefine internal ptr @ts.bound.lookup.{view}.{slot}(i32 %lid) #0 {{\nentry:\n  switch i32 %lid, label %none [ {} ]\n{blocks}none:\n  ret ptr null\n}}\n",
            cases.join(" ")
        )
    }

    fn descendants(&self, class: &str) -> Vec<String> {
        if !self.descendants_cache.is_empty() {
            return self.descendants_cache.get(class).cloned().unwrap_or_default();
        }
        self.a
            .class_order
            .iter()
            .filter(|name| self.live(name))
            .filter(|name| {
                let mut cur = Some(name.as_str());
                while let Some(k) = cur {
                    if k == class {
                        return true;
                    }
                    cur = self.a.classes.get(k).and_then(|c| c.base.as_deref());
                }
                false
            })
            .cloned()
            .collect()
    }

    /// The alias set for a kind of location, as a `!tbaa` suffix.
    ///
    /// One set per distinct thing a pointer can point at: an array header, an
    /// array's elements of a given type, one field of one class, one property
    /// of one layout. Two names that differ cannot alias, which is true here
    /// because the subset has no way to make a pointer that is both.
    fn tbaa(&mut self, name: &str) -> String {
        if self.parallel_worker {
            return match self.tbaa.get(name) {
                Some(&n) => format!(", !tbaa !{}", tbaa_tag(n)),
                None => {
                    self.missed_tbaa.insert(name.to_string());
                    String::new()
                }
            };
        }
        let tbaa = Arc::make_mut(&mut self.tbaa);
        let next = tbaa.len() as u32;
        let n = *tbaa.entry(name.to_string()).or_insert(next);
        format!(", !tbaa !{}", tbaa_tag(n))
    }

    /// Keyed on what the payload holds rather than on what a read produces, so
    /// a byte array and an `i64` one are different sets and LLVM may reorder
    /// across them.
    fn elem_tbaa(&mut self, b: &Body, base: LocalId) -> String {
        // Every access through a view shares one set, because two views over
        // one buffer are the same bytes read at two widths and this metadata
        // is a tree in which siblings are NoAlias rather than MayAlias. A
        // common parent does not help: only one node does.
        //
        // It costs reordering between two typed arrays of different widths in
        // one loop, and nothing in the ordinary case, two accesses to one
        // typed array having shared a set already. It is also more precise
        // than what it replaces: `number[]` at `Repr::F64` and `Float64Array`
        // both answered `ts.elem.double` and now do not, an `ArrayBuffer`
        // being constructible from a length or another buffer and never over
        // an ordinary array's payload.
        if matches!(b.locals[base as usize].ty.inner(), Ty::TypedArray(_)) {
            return self.tbaa("ts.elem.view");
        }
        let ll = self.elem_store_ll(b, base);
        self.tbaa(&format!("ts.elem.{ll}"))
    }

    fn field_tbaa_name(&self, owner: &FieldOwner, index: u32) -> String {
        match owner {
            // The declaring class names the set, not the static type at the
            // access. A derived instance *is* a base instance: `this.name`
            // inside `Circle` and `s.name` through a `Shape` are the same
            // address, and giving them two sets would let LLVM reorder a write
            // through one past a read through the other. An inherited field
            // keeps its base-class index, so the root of the hierarchy names
            // the whole chain.
            FieldOwner::Class(c) => {
                let mut root = c.clone();
                while let Some(b) = self.a.classes.get(&root).and_then(|i| i.base.clone()) {
                    root = b;
                }
                let info = &self.a.classes[c];
                if info.open && index == info.fields.len() as u32 + info.presence_words {
                    format!("ts.rest.{root}")
                } else if index >= info.fields.len() as u32 && info.presence_words != 0 {
                    format!("ts.presence.{root}.{}", index - info.fields.len() as u32)
                } else {
                    format!("ts.field.{root}.{index}")
                }
            }
            // A tuple layout is an interned shape, from the same table, so the
            // two have to share a naming or one index would mean two sets.
            FieldOwner::Shape(i) | FieldOwner::Tuple(i) => format!("ts.prop.{i}.{index}"),
            FieldOwner::Cell(t) => format!("ts.cell.{}", sanitise_ty(&format!("{t}"))),
            FieldOwner::Env(i) => format!("ts.env.{}.{index}", self.env_representative.get(*i as usize).copied().unwrap_or(*i)),
            FieldOwner::Frame(i) => format!("ts.frame.{i}.{index}"),
            FieldOwner::Closure => format!("ts.closure.{index}"),
            // A union has no fields of its own: its release dispatches on the
            // tag and runs a member's, so nothing asks it for a layout. A
            // closure's three are the runtime's, and its traversal reads them
            // through `%TsClosure` rather than through a field index.
            FieldOwner::Union(_)
            | FieldOwner::Sum(_)
            | FieldOwner::Unknown => {
                unreachable!("a union has no field layout")
            }
        }
    }

    fn field_tbaa(&mut self, owner: &FieldOwner, index: u32) -> String {
        let name = self.field_tbaa_name(owner, index);
        self.tbaa(&name)
    }

    /// A table the runtime owns, remembered so the module declares it.
    ///
    /// The prelude used to carry a hand-written list of these and it had
    /// drifted: `ts_elem_stats` and `ts_elem_fh` were referenced and never
    /// declared, so `async function f(): Promise<Stats>` emitted IR that named
    /// a symbol the module had not heard of and failed at the link. Nothing
    /// caught it because a `Promise<Stats>` built by the runtime names no
    /// symbol here; only one the compiler builds does. Recording what was
    /// asked for is what stops the list and the uses disagreeing again.
    fn rt_eops(&mut self, sym: &str) -> String {
        self.rt_eops_used.insert(sym.trim_start_matches('@').to_string());
        sym.to_string()
    }

    /// The table a container names for its slots, which is the one it walks
    /// its payload with wherever there is one.
    ///
    /// An element type that owns nothing still gets a table here: an `unknown`
    /// holding an array knows only that it is one, so the array itself is the
    /// only thing that can say what its slots mean. Those tables carry neither
    /// `dup` nor `drop`, which is what keeps the payload unwalked, and they go
    /// only to a container: a promise or a stream handed one would call
    /// through the null it holds.
    /// The word a container of this element carries, so the runtime can read a
    /// slot back at the type it holds.
    ///
    /// `rt::any_kind` answers it off the type alone and has no word for a sum,
    /// there being nothing general to say about one. The cell a recursive alias
    /// settles on is the exception: it is `unknown`'s six shapes under
    /// `unknown`'s own tags, so a record of them reads back exactly as a record
    /// of `unknown` does and `ts_json_unknown` walks it unchanged.
    ///
    /// This is the run-time question and `ty::describable` is the type-system
    /// one; they are allowed to differ here. A container of cells carries the
    /// word, and widening one into an `unknown` is still refused, because
    /// `unknown` admits a seventh shape the cell does not.
    fn elem_any_kind(&self, elem: &Ty, int_repr: bool) -> i32 {
        match elem {
            Ty::Sum(i) if self.a.cell_sum == Some(*i) => 1,
            other => crate::rt::any_kind(other, int_repr),
        }
    }

    fn any_ops_symbol(&mut self, elem: &Ty) -> String {
        let sym = self.elem_ops_symbol(elem);
        if sym != "null" {
            return sym;
        }
        match self.elem_any_kind(elem, self.a.elem_repr(elem) == Repr::Int) {
            3 => self.rt_eops("@ts_elem_f64"),
            4 => self.rt_eops("@ts_elem_int"),
            5 => self.rt_eops("@ts_elem_bool"),
            8 => self.rt_eops("@ts_elem_opt_num"),
            1 => self.rt_eops("@ts_elem_nothing"),
            _ => "null".into(),
        }
    }

    fn value_ops_symbol(&mut self, value: &Ty) -> String {
        if value.is_num() && !value.is_opt() { return self.rt_eops("@ts_elem_f64"); }
        if value.is_bool() && !value.is_opt() { return self.rt_eops("@ts_elem_bool"); }
        if crate::own::table::runtime_value_ops(value) {
            return self.elem_ops_symbol(value);
        }
        if let Some(symbol) = self.value_ops.get(value) { return format!("@{symbol}"); }
        let symbol = format!("ts.vops.{}", fnv128_hex(format!("{value:?}").as_bytes()));
        self.value_ops.insert(value.clone(), symbol.clone());
        self.eops.insert(symbol.clone(), value.clone());
        format!("@{symbol}")
    }

    /// The `TsElemOps` constant an array of this element type walks its
    /// payload with, or `null` where the elements are not counted.
    ///
    /// This has to track `own::table::runtime_counts` exactly. An array that releases
    /// what a store never retained frees a value someone else still holds, and
    /// one that retains what it will not release leaks it.
    fn elem_ops_symbol(&mut self, elem: &Ty) -> String {
        if !crate::own::table::runtime_counts(elem) {
            return "null".into();
        }
        if matches!(elem, Ty::Opt(inner, _) if crate::ty::opt_boxed(inner)) {
            return self.rt_eops("@ts_elem_box");
        }
        if let Some(x) = crate::ty::builtin(elem.inner()) {
            return self.rt_eops(x.elem_ops);
        }
        match elem.inner() {
            Ty::Str => self.rt_eops("@ts_elem_str"),
            // A typed array is a `TsArray` whose own element operations are
            // null, so the pair that releases one is the array pair. Without
            // this arm a `Uint8Array[]` had null element operations and
            // released nothing it held, which is what `counting_ops` has always
            // said and this did not.
            Ty::Array(_) | Ty::TypedArray(_) => self.rt_eops("@ts_elem_array"),
            Ty::Iter(_) => self.rt_eops("@ts_elem_iter"),
            Ty::Gen(..) => self.rt_eops("@ts_elem_gen"),
            Ty::AsyncGen(_) => self.rt_eops("@ts_elem_agen"),
            Ty::Statement(_) | Ty::RowIter(_) => self.rt_eops("@ts_elem_sqlite_stmt"),
            Ty::PgStatement(_) => self.rt_eops("@ts_elem_pg_stmt"),
            Ty::ReadableStream(_) => self.rt_eops("@ts_elem_stream"),
            Ty::StreamReader(_) => self.rt_eops("@ts_elem_reader"),
            Ty::StreamController(_) | Ty::TransformController(_) => {
                self.rt_eops("@ts_elem_stream")
            }
            Ty::WritableStream(_) | Ty::WritableController => {
                self.rt_eops("@ts_elem_writable")
            }
            Ty::StreamWriter(_) => self.rt_eops("@ts_elem_writer"),
            Ty::TransformStream(..) | Ty::TextDecoderStream | Ty::TextEncoderStream => {
                self.rt_eops("@ts_elem_transform")
            }
            Ty::Group(_) => self.rt_eops("@ts_elem_group"),
            Ty::Promise(_) => self.rt_eops("@ts_elem_promise"),
            // A record and a map are one runtime object under two types, and
            // only the first is what an `unknown` calls a record: reading a
            // `Map` out of one is the described box. So the pair is shared and
            // the word beside it is not.
            Ty::Dict(_) => self.rt_eops("@ts_elem_rec"),
            Ty::Map(..) | Ty::Set(_) => self.rt_eops("@ts_elem_map"),
            Ty::AsyncLocalStorage(_) => self.rt_eops("@ts_elem_als"),
            Ty::Worker(..) | Ty::MessageChannel(..) => self.rt_eops("@ts_elem_worker"),
            Ty::MessagePort(..) => self.rt_eops("@ts_elem_port"),
            Ty::PortEvent(_) => self.rt_eops("@ts_elem_event"),
            Ty::Fn(_) => self.rt_eops("@ts_elem_closure"),
            Ty::Iface(_) => self.rt_eops("@ts_elem_iface"),
            // A union in a container is counted like any other object the
            // compiler laid out. Without this the element operations were
            // null, so an array of them released nothing it held. A `Sum` and
            // an `unknown` are cells the compiler laid out too, and they were
            // the same leak: a record of them held 67 MB at exit over two
            // hundred thousand parses.
            Ty::Class(_)
            | Ty::Shape(_)
            | Ty::Tuple(_)
            | Ty::Union(_)
            | Ty::Sum(_)
            | Ty::Unknown => {
                let t = elem.inner().clone();
                let sym = eops_symbol(&t);
                self.eops.insert(sym.clone(), t);
                format!("@{sym}")
            }
            _ => "null".into(),
        }
    }

    /// What the runtime needs to read an `Error`'s message and to build one:
    /// the message's byte offset, the object's size, its vtable if it has one,
    /// and the counting operations for it. A size of zero means there is no
    /// `Error` shaped the way the runtime expects, and it falls back to
    /// laying its own out.
    fn error_layout(&mut self) -> (u64, u64, u64, String, String) {
        let Some(info) = self.a.classes.get("Error").cloned() else {
            return (0, 0, 0, "null".into(), "null".into());
        };
        // A program that declares its own `Error` may keep anything in it. Only
        // the shape this runtime knows how to fill in is claimed.
        if info.fields.first().map(|f| (f.name.as_str(), &f.ty)) != Some(("message", &Ty::Str)) {
            return (0, 0, 0, "null".into(), "null".into());
        }
        let offsets = self.class_offsets(&info);
        let bias = self.field_bias(&FieldOwner::Class("Error".into())) as usize;
        let off = offsets[bias];
        // A program that declared its own `Error` need not have a `name`, and
        // an offset of zero says so: nothing else can be there, because the
        // message is.
        let name_off = info
            .fields
            .iter()
            .position(|f| f.name == "name" && f.ty == Ty::Str)
            .map_or(0, |i| offsets[bias + i]);
        let vt = if info.polymorphic { "@vt.Error".to_string() } else { "null".into() };
        let ops = self.elem_ops_symbol(&Ty::Class("Error".into()));
        (off, name_off, self.class_size("Error"), vt, ops)
    }

    /// The tags `unknown`'s six members carry, as a constant the startup call
    /// points at.
    ///
    /// Computed from `ty::sum_slots` rather than written down: it hands them
    /// out by what retaining each member costs, so the numbers would move if
    /// the member list or `rc_before_pointer` did, and a copy in the runtime
    /// would be a second source that could not be checked against this one.
    /// How many callbacks of one signature may be live at once.
    ///
    /// A fixed number, because each is a thunk the emitter wrote and a thunk
    /// knows its own slot: nothing here generates code at run time, which is
    /// what libffi's closure API does and what needs memory that is both
    /// writable and executable. Running out is an error naming the signature,
    /// which is the contract everywhere else here.
    const FFI_SLOTS: usize = 16;

    /// The pool for one C signature: the slots, the thunks that read them, and
    /// a descriptor holding both.
    ///
    /// One set per distinct signature, so two `registerCallback`s of the same
    /// shape share sixteen thunks rather than having sixteen each.
    /// Every Node-API addon the program names: the registration that runs
    /// before its first statement, and one wrapper per export.
    ///
    /// A `.node` file is linked rather than opened, so the image is already
    /// mapped when this runs and registration is a call. What each wrapper is
    /// is the conversions the declaration's signature decided, around one call
    /// through the handle it resolved: no discovery, no dispatch, and nothing
    /// at run time asking what a value is.
    fn napi_module(&mut self) -> String {
        use std::fmt::Write as _;
        if self.a.napi_addons.is_empty() {
            return String::new();
        }
        let mut out = String::new();
        let addons = self.a.napi_addons.clone();
        // In the order the table hands them out, sorted so two builds of the
        // same program emit the same module.
        let mut exports: Vec<(String, u32, String)> = self
            .a
            .napi_fns
            .iter()
            .filter(|(k, _)| self.a.fns.contains_key(*k))
            .map(|(k, (a, n))| (k.clone(), *a, n.clone()))
            .collect();
        exports.sort();
        for a in &addons {
            let id = a.id;
            let path = a.path.to_string_lossy().to_string();
            let _ = write!(out, "{}", Self::napi_cstr(&format!("ts.napi.{id}.path"), &path));
            let _ = write!(out, "{}", Self::napi_cstr(&format!("ts.napi.{id}.name"), &a.display));
            let _ = writeln!(out, "@ts.napi.{id}.exports = internal global ptr null");
            let _ = writeln!(out, "\ndefine internal void @ts.napi.init.{id}() {{");
            let _ = writeln!(out, "entry:");
            let _ = writeln!(
                out,
                "  %e = call ptr @ts_napi_register(ptr @ts.napi.{id}.path, ptr @ts.napi.{id}.name)"
            );
            let _ = writeln!(out, "  store ptr %e, ptr @ts.napi.{id}.exports");
            // Every export this program names, resolved here rather than at
            // the first call. `napi_fns` is exactly the set the program names,
            // so nothing is resolved that nobody wrote; what it costs a call is
            // the load, the compare and the branch that used to be on every one
            // after the first.
            //
            // The mark is taken after the registration, so an export the addon
            // does not have closes back to just past the exports object and
            // stops the program there, naming it, rather than at a call that
            // may be in a branch nothing takes.
            if exports.iter().any(|(_, addon, _)| *addon == id) {
                let _ = writeln!(out, "  %mark = call i64 @ts_napi_scope_open()");
                self.rt_used("ts_napi_scope_open");
                self.rt_used("ts_napi_export");
            }
            for (k, (_, _, name)) in
                exports.iter().filter(|(_, addon, _)| *addon == id).enumerate()
            {
                let sym = format!("ts.napi.{id}.{name}");
                let _ = writeln!(
                    out,
                    "  %h{k} = call ptr @ts_napi_export(ptr %e, ptr @{sym}.name, i64 %mark)"
                );
                let _ = writeln!(out, "  store ptr %h{k}, ptr @{sym}.handle");
            }
            let _ = writeln!(out, "  ret void\n}}\n");
            self.rt_used("ts_napi_register");
            let mut next_inits: Vec<String> = self.napi_inits.to_vec();
            next_inits.push(format!("ts.napi.init.{id}"));
            self.napi_inits = Arc::from(next_inits);
        }
        for (key, addon, name) in exports {
            let Some(sig) = self.a.fns.get(&key).cloned() else { continue };
            out.push_str(&self.napi_wrapper(addon, &name, &sig));
        }
        out
    }

    /// The argument vector a call across this boundary reads.
    ///
    /// An `alloca` in the frame, because what the addon walks through
    /// `napi_get_cb_info` is this array: a runtime helper taking a variadic
    /// list would have to copy it, and the arity is known here.
    fn napi_argv(&mut self, args: &[String]) -> String {
        use std::fmt::Write as _;
        let n = args.len();
        if n == 0 {
            return "ptr null".to_string();
        }
        let v = self.t();
        self.frame_allocas.push(format!("{v} = alloca [{n} x ptr]"));
        for (i, a) in args.iter().enumerate() {
            let p = self.t();
            let mut line = String::new();
            let _ = write!(
                line,
                "{p} = getelementptr inbounds [{n} x ptr], ptr {v}, i64 0, i64 {i}"
            );
            self.line(line);
            self.line_fmt(format_args!("store ptr {a}, ptr {p}"));
        }
        format!("ptr {v}")
    }

    /// A NUL-terminated constant, which is what the runtime reads a path and a
    /// name out of.
    fn napi_cstr(sym: &str, text: &str) -> String {
        let bytes = text.as_bytes();
        format!(
            "@{sym} = private unnamed_addr constant [{} x i8] c\"{}\\00\"\n",
            bytes.len() + 1,
            escape(bytes)
        )
    }

    /// A value this compiler holds, as a handle in the open scope.
    ///
    /// Recursive, because a layout is: an options bag whose fields are numbers
    /// and strings crosses as an object with those fields on it, built here
    /// rather than discovered there. The order is the layout's, which is the
    /// one thing the compiler knows and the addon does not care about.
    fn napi_into(
        &mut self,
        o: &mut String,
        t: &mut usize,
        v: &str,
        ty: &Ty,
        r: Repr,
    ) -> String {
        use std::fmt::Write as _;
        // An absent value is a handle for `undefined`, which is what node gives
        // an omitted argument. `undefined` is the null pointer here and `null`
        // is a singleton this module emits, so the test is against whichever
        // of the two the type admits.
        if let Ty::Opt(inner, n) = ty {
            self.rt_used("ts_napi_undefined");
            // Three shapes, because an optional has three encodings. A pointer
            // is tested against the null pointer and the `null` singleton; a
            // `number` is a spare NaN, there being no bit pattern in a double
            // to spare otherwise; and everything else is a box whose absence
            // is the null pointer and whose value is eight bytes inside it.
            let boxed = crate::ty::opt_boxed(inner);
            let absent = if inner.is_ptr() || boxed {
                napi_absent_test(o, t, v, *n)
            } else {
                let bits = crate::ty::opt_num_absent(*n);
                let raw = napi_tmp(o, t, format!("bitcast double {v} to i64"));
                napi_tmp(o, t, format!("icmp eq i64 {raw}, {bits}"))
            };
            *t += 1;
            let k = *t;
            let _ = writeln!(o, "  br i1 {absent}, label %opt{k}a, label %opt{k}v");
            let _ = writeln!(o, "opt{k}a:");
            let u = napi_tmp(o, t, "call ptr @ts_napi_undefined()".into());
            let _ = writeln!(o, "  br label %opt{k}j");
            let _ = writeln!(o, "opt{k}v:");
            // The value out of its box, where there is one: a `boolean` is a
            // bit in a register and eight bytes in the box.
            let held = if boxed {
                let w = napi_tmp(o, t, format!("load i64, ptr {v}"));
                if inner.is_bool() {
                    napi_tmp(o, t, format!("trunc i64 {w} to i1"))
                } else {
                    napi_tmp(o, t, format!("bitcast i64 {w} to double"))
                }
            } else {
                v.to_string()
            };
            let h = self.napi_into(o, t, &held, inner, r);
            // A block of its own to arrive in, because the conversion above may
            // have branched: a phi names the block control came from, and for
            // anything with a loop or an optional inside it that is not the
            // block the arm started in.
            let _ = writeln!(o, "  br label %opt{k}x\nopt{k}x:\n  br label %opt{k}j");
            let _ = writeln!(o, "opt{k}j:");
            *t += 1;
            let joined = format!("%t{t}");
            let _ = writeln!(
                o,
                "  {joined} = phi ptr [ {u}, %opt{k}a ], [ {h}, %opt{k}x ]"
            );
            return joined;
        }
        match ty.inner() {
            Ty::Num | Ty::NumSet(_) => {
                let d = if r == Repr::Int {
                    napi_tmp(o, t, format!("sitofp i64 {v} to double"))
                } else {
                    v.to_string()
                };
                self.rt_used("ts_napi_from_number");
                napi_tmp(o, t, format!("call ptr @ts_napi_from_number(double {d})"))
            }
            Ty::Bool | Ty::BoolLit(_) => {
                let z = napi_tmp(o, t, format!("zext i1 {v} to i32"));
                self.rt_used("ts_napi_from_bool");
                napi_tmp(o, t, format!("call ptr @ts_napi_from_bool(i32 {z})"))
            }
            // An object the addon made and the program kept, going back in.
            // A handle onto it and no count: the scope did not make it and has
            // no reference to give back.
            Ty::Addon(_) => {
                self.rt_used("ts_napi_handle");
                napi_tmp(o, t, format!("call ptr @ts_napi_handle(ptr {v})"))
            }
            Ty::TypedArray(p) => {
                let kind = napi_bytes_kind(*p);
                self.rt_used("ts_napi_from_bytes");
                napi_tmp(o, t, format!("call ptr @ts_napi_from_bytes(ptr {v}, i32 {kind})"))
            }
            Ty::ArrayBuffer => {
                self.rt_used("ts_napi_from_bytes");
                napi_tmp(o, t, format!("call ptr @ts_napi_from_bytes(ptr {v}, i32 65)"))
            }
            Ty::Array(elem) => {
                let elem = (**elem).clone();
                let er = self.a.elem_repr(&elem);
                let ll = elem.ll_repr(er);
                self.rt_used("ts_napi_array");
                self.rt_used("ts_napi_set_index");
                let lenp = napi_field(o, t, v, 2);
                let n = napi_tmp(o, t, format!("load i64, ptr {lenp}"));
                let d = napi_tmp(o, t, format!("sitofp i64 {n} to double"));
                let arr = napi_tmp(o, t, format!("call ptr @ts_napi_array(double {d})"));
                let datap = napi_field(o, t, v, 5);
                let base = napi_tmp(o, t, format!("load ptr, ptr {datap}"));
                *t += 1;
                let k = *t;
                // A block of its own in front of the header, so the phi has a
                // predecessor to name: a wrapper is written as a walk and does
                // not otherwise know what block it is in.
                let _ = writeln!(o, "  br label %arr{k}p\narr{k}p:\n  br label %arr{k}h");
                let _ = writeln!(o, "arr{k}h:");
                let _ = writeln!(
                    o,
                    "  %arr{k}i = phi i64 [ 0, %arr{k}p ], [ %arr{k}n, %arr{k}t ]"
                );
                let _ = writeln!(o, "  %arr{k}c = icmp slt i64 %arr{k}i, {n}");
                let _ = writeln!(o, "  br i1 %arr{k}c, label %arr{k}b, label %arr{k}e");
                let _ = writeln!(o, "arr{k}b:");
                let slot = napi_tmp(
                    o,
                    t,
                    format!("getelementptr inbounds {ll}, ptr {base}, i64 %arr{k}i"),
                );
                let got = napi_tmp(o, t, format!("load {ll}, ptr {slot}"));
                let h = self.napi_into(o, t, &got, &elem, er);
                let _ = writeln!(
                    o,
                    "  call void @ts_napi_set_index(ptr {arr}, i64 %arr{k}i, ptr {h})"
                );
                // The latch is a block of its own too, because the conversion
                // above may have branched and the phi names the block control
                // actually came from.
                let _ = writeln!(o, "  br label %arr{k}t\narr{k}t:");
                let _ = writeln!(o, "  %arr{k}n = add i64 %arr{k}i, 1");
                let _ = writeln!(o, "  br label %arr{k}h");
                let _ = writeln!(o, "arr{k}e:");
                arr
            }
            // A union, which is a pointer with the member's tag in its low
            // three bits. The switch is on that tag and each arm converts what
            // its member's slot holds, so a `Buffer | string` costs the test
            // and nothing else.
            Ty::Sum(idx) => {
                let members = self.a.sums[*idx as usize].members.clone();
                let slots = crate::ty::sum_slots(&members).unwrap_or_default();
                self.rt_used("ts_napi_undefined");
                let z = napi_tmp(o, t, format!("ptrtoint ptr {v} to i64"));
                let tg = napi_tmp(o, t, format!("and i64 {z}, 7"));
                *t += 1;
                let k = *t;
                let cases: Vec<String> = slots
                    .iter()
                    .enumerate()
                    .map(|(j, (_, _, tag))| format!("i64 {tag}, label %sum{k}m{j}"))
                    .collect();
                let _ = writeln!(
                    o,
                    "  switch i64 {tg}, label %sum{k}d [ {} ]",
                    cases.join(" ")
                );
                let mut incoming: Vec<String> = Vec::new();
                for (j, (mty, slot, _)) in slots.iter().enumerate() {
                    let _ = writeln!(o, "sum{k}m{j}:");
                    let h = match slot {
                        crate::ty::SumSlot::Null => {
                            self.rt_used("ts_napi_null");
                            napi_tmp(o, t, "call ptr @ts_napi_null()".into())
                        }
                        crate::ty::SumSlot::Bool => {
                            let m = napi_tmp(o, t, format!("and i64 {z}, -8"));
                            let b = napi_tmp(
                                o,
                                t,
                                format!(
                                    "icmp eq i64 {m}, ptrtoint (ptr {TRUE_VALUE} to i64)"
                                ),
                            );
                            self.napi_into(o, t, &b, mty, Repr::F64)
                        }
                        crate::ty::SumSlot::Ptr => {
                            let m = napi_tmp(o, t, format!("and i64 {z}, -8"));
                            let p = napi_tmp(o, t, format!("inttoptr i64 {m} to ptr"));
                            self.napi_into(o, t, &p, mty, Repr::F64)
                        }
                        crate::ty::SumSlot::Box => {
                            self.rt_used("ts_num_of_word");
                            let p = napi_tmp(o, t, format!("inttoptr i64 {z} to ptr"));
                            let d = napi_tmp(o, t, format!("call double @ts_num_of_word(ptr {p})"));
                            self.napi_into(o, t, &d, mty, Repr::F64)
                        }
                        // Refused at the import: a described box carries a type
                        // this side named and the addon has no name for it.
                        crate::ty::SumSlot::Desc => {
                            napi_tmp(o, t, "call ptr @ts_napi_undefined()".into())
                        }
                    };
                    let _ = writeln!(
                        o,
                        "  br label %sum{k}x{j}\nsum{k}x{j}:\n  br label %sum{k}j"
                    );
                    incoming.push(format!("[ {h}, %sum{k}x{j} ]"));
                }
                let _ = writeln!(o, "sum{k}d:");
                let u = napi_tmp(o, t, "call ptr @ts_napi_undefined()".into());
                let _ = writeln!(o, "  br label %sum{k}j");
                incoming.push(format!("[ {u}, %sum{k}d ]"));
                let _ = writeln!(o, "sum{k}j:");
                *t += 1;
                let joined = format!("%t{t}");
                let _ = writeln!(o, "  {joined} = phi ptr {}", incoming.join(", "));
                joined
            }
            // An `AbortSignal` the addon can watch, which is an object built
            // here rather than a value converted: there is no `napi_value` for
            // one to convert from.
            Ty::Signal => {
                self.rt_used("ts_napi_from_signal");
                napi_tmp(o, t, format!("call ptr @ts_napi_from_signal(ptr {v})"))
            }
            // A `Date`, which crosses as the milliseconds it holds: that is
            // what node's own `napi_create_date` takes and what a `TsDate` has
            // inside it.
            Ty::Date => {
                self.rt_used("ts_napi_from_date");
                napi_tmp(o, t, format!("call ptr @ts_napi_from_date(ptr {v})"))
            }
            // A `bigint`, which crosses by its count: the same value on both
            // sides and nothing copied.
            Ty::BigInt => {
                self.rt_used("ts_napi_from_bigint");
                napi_tmp(o, t, format!("call ptr @ts_napi_from_bigint(ptr {v})"))
            }
            // A record, which is a `Map<string, T>` here and an object with
            // those keys there. The walk is by slot because the table keeps
            // tombstones, and a dead one answers no key.
            Ty::Dict(val) => {
                let val = (**val).clone();
                let vr = self.a.elem_repr(&val);
                let held = crate::own::table::runtime_counts(&val);
                self.rt_used("ts_napi_object");
                self.rt_used("ts_napi_set_of");
                self.rt_used("ts_napi_dict_len");
                self.rt_used("ts_napi_dict_key");
                self.rt_used("ts_napi_dict_val");
                let obj = napi_tmp(o, t, "call ptr @ts_napi_object()".into());
                let n = napi_tmp(o, t, format!("call i64 @ts_napi_dict_len(ptr {v})"));
                *t += 1;
                let k = *t;
                let _ = writeln!(o, "  br label %rec{k}p\nrec{k}p:\n  br label %rec{k}h");
                let _ = writeln!(o, "rec{k}h:");
                let _ = writeln!(
                    o,
                    "  %rec{k}i = phi i64 [ 0, %rec{k}p ], [ %rec{k}n, %rec{k}t ]"
                );
                let _ = writeln!(o, "  %rec{k}c = icmp slt i64 %rec{k}i, {n}");
                let _ = writeln!(o, "  br i1 %rec{k}c, label %rec{k}b, label %rec{k}e");
                let _ = writeln!(o, "rec{k}b:");
                let key = napi_tmp(
                    o,
                    t,
                    format!("call ptr @ts_napi_dict_key(ptr {v}, i64 %rec{k}i)"),
                );
                let live = napi_tmp(o, t, format!("icmp ne ptr {key}, null"));
                let _ = writeln!(o, "  br i1 {live}, label %rec{k}l, label %rec{k}t");
                let _ = writeln!(o, "rec{k}l:");
                let word = napi_tmp(
                    o,
                    t,
                    format!("call ptr @ts_napi_dict_val(ptr {v}, i64 %rec{k}i)"),
                );
                // What a slot holds: the pointer itself where the value type
                // is counted, and the bits of a double where it is not, which
                // is what `map_store` writes.
                let got = if held {
                    word
                } else {
                    let bits = napi_tmp(o, t, format!("ptrtoint ptr {word} to i64"));
                    match val.ll_repr(Repr::F64) {
                        "double" => napi_tmp(o, t, format!("bitcast i64 {bits} to double")),
                        "i1" => napi_tmp(o, t, format!("icmp ne i64 {bits}, 0")),
                        _ => bits,
                    }
                };
                let h = self.napi_into(o, t, &got, &val, vr);
                let _ = writeln!(
                    o,
                    "  call void @ts_napi_set_of(ptr {obj}, ptr {key}, ptr {h})"
                );
                let _ = writeln!(o, "  br label %rec{k}t\nrec{k}t:");
                let _ = writeln!(o, "  %rec{k}n = add i64 %rec{k}i, 1");
                let _ = writeln!(o, "  br label %rec{k}h");
                let _ = writeln!(o, "rec{k}e:");
                obj
            }
            // A function of the program's, which is what a plugin host is
            // handed. Node-API's own function carries a `void *`, so what
            // crosses is the closure and a callback the emitter wrote for this
            // signature: one function rather than `node:ffi`'s pool of thunks.
            Ty::Fn(f) => {
                let f = (**f).clone();
                let thunk = self.napi_callback_fn(&f);
                let ops = self.elem_ops_symbol(ty.inner());
                self.rt_used("ts_napi_from_fn");
                napi_tmp(
                    o,
                    t,
                    format!("call ptr @ts_napi_from_fn(ptr {thunk}, ptr {v}, ptr {ops})"),
                )
            }
            Ty::Shape(shape) => {
                let shape = *shape;
                self.rt_used("ts_napi_object");
                self.rt_used("ts_napi_set");
                let obj = napi_tmp(o, t, "call ptr @ts_napi_object()".into());
                let fields = self.a.shapes[shape as usize].fields.clone();
                for (i, f) in fields.iter().enumerate() {
                    let ll = self.field_ll(&FieldOwner::Shape(shape), i as u32);
                    *t += 1;
                    let p = format!("%t{t}");
                    let _ = writeln!(
                        o,
                        "  {p} = getelementptr inbounds %S.{shape}, ptr {v}, i32 0, i32 {i}"
                    );
                    *t += 1;
                    let loaded = format!("%t{t}");
                    let _ = writeln!(o, "  {loaded} = load {ll}, ptr {p}");
                    let h = self.napi_into(o, t, &loaded, &f.ty, f.repr);
                    let key = self.napi_key(&f.name);
                    let _ = writeln!(o, "  call void @ts_napi_set(ptr {obj}, ptr {key}, ptr {h})");
                }
                obj
            }
            _ => {
                self.rt_used("ts_napi_from_string");
                napi_tmp(o, t, format!("call ptr @ts_napi_from_string(ptr {v})"))
            }
        }
    }

    /// The other direction: a handle as the value the signature says it is.
    ///
    /// A layout comes back field by field, which is where an accessor's cost
    /// lands: napi-rs declares a getter for every field of a class, so each of
    /// these is a call into the addon rather than a load. What the compiler
    /// buys by knowing the layout is that the walk is emitted here, once, with
    /// no dispatch and nothing asking a value what it is.
    fn napi_from(
        &mut self,
        o: &mut String,
        t: &mut usize,
        v: &str,
        ty: &Ty,
        r: Repr,
    ) -> String {
        use std::fmt::Write as _;
        let mark = self.napi_mark.clone();
        // The other direction: `undefined` and `null` from the addon become
        // whichever of the two the type admits, and anything else is the
        // inner conversion.
        if let Ty::Opt(inner, n) = ty {
            self.rt_used("ts_napi_typeof");
            let boxed = crate::ty::opt_boxed(inner);
            let tag = napi_tmp(o, t, format!("call i32 @ts_napi_typeof(ptr {v})"));
            let lo = napi_tmp(o, t, format!("icmp ule i32 {tag}, 1"));
            *t += 1;
            let k = *t;
            let _ = writeln!(o, "  br i1 {lo}, label %opt{k}a, label %opt{k}v");
            let _ = writeln!(o, "opt{k}a:");
            let _ = writeln!(o, "  br label %opt{k}j");
            let _ = writeln!(o, "opt{k}v:");
            let got = self.napi_from(o, t, v, inner, r);
            // Back into whichever encoding the optional has.
            let h = if boxed {
                self.rt_used("ts_alloc");
                let w = if inner.is_bool() {
                    napi_tmp(o, t, format!("zext i1 {got} to i64"))
                } else {
                    napi_tmp(o, t, format!("bitcast double {got} to i64"))
                };
                let p = napi_tmp(o, t, "call ptr @ts_alloc(i64 8)".into());
                let _ = writeln!(o, "  store i64 {w}, ptr {p}");
                p
            } else {
                got
            };
            let _ = writeln!(o, "  br label %opt{k}x\nopt{k}x:\n  br label %opt{k}j");
            let _ = writeln!(o, "opt{k}j:");
            *t += 1;
            let joined = format!("%t{t}");
            let oll = ty.ll_repr(r);
            let absent = if boxed || inner.is_ptr() {
                if n.undef { "null".to_string() } else { NULL_VALUE.to_string() }
            } else {
                format!("0x{:X}", crate::ty::opt_num_absent(*n))
            };
            let _ = writeln!(
                o,
                "  {joined} = phi {oll} [ {absent}, %opt{k}a ], [ {h}, %opt{k}x ]"
            );
            return joined;
        }
        match ty.inner() {
            Ty::Num | Ty::NumSet(_) => {
                self.rt_used("ts_napi_to_number");
                let d =
                    napi_tmp(o, t, format!("call double @ts_napi_to_number(ptr {v}, i64 {mark})"));
                if r == Repr::Int {
                    napi_tmp(o, t, format!("fptosi double {d} to i64"))
                } else {
                    d
                }
            }
            Ty::Bool | Ty::BoolLit(_) => {
                self.rt_used("ts_napi_to_bool");
                let b = napi_tmp(o, t, format!("call i32 @ts_napi_to_bool(ptr {v}, i64 {mark})"));
                napi_tmp(o, t, format!("trunc i32 {b} to i1"))
            }
            // Out, where the handle dies with the scope and the object does
            // not: what the program holds is the counted object under it.
            Ty::Addon(_) => {
                self.rt_used("ts_napi_take");
                napi_tmp(o, t, format!("call ptr @ts_napi_take(ptr {v}, i64 {mark})"))
            }
            Ty::TypedArray(p) => {
                let kind = napi_bytes_kind(*p);
                self.rt_used("ts_napi_to_bytes");
                napi_tmp(
                    o,
                    t,
                    format!("call ptr @ts_napi_to_bytes(ptr {v}, i32 {kind}, i64 {mark})"),
                )
            }
            Ty::ArrayBuffer => {
                self.rt_used("ts_napi_to_bytes");
                napi_tmp(
                    o,
                    t,
                    format!("call ptr @ts_napi_to_bytes(ptr {v}, i32 65, i64 {mark})"),
                )
            }
            Ty::Array(elem) => {
                let elem = (**elem).clone();
                let er = self.a.elem_repr(&elem);
                let ll = elem.ll_repr(er);
                let (size, _) = elem.layout(er, self.a.target);
                self.rt_used("ts_napi_array_len");
                self.rt_used("ts_napi_index");
                self.rt_used("ts_array_new");
                let d = napi_tmp(
                    o,
                    t,
                    format!("call double @ts_napi_array_len(ptr {v}, i64 {mark})"),
                );
                let n = napi_tmp(o, t, format!("fptosi double {d} to i64"));
                let ops = self.elem_ops_symbol(&elem);
                let arr = napi_tmp(
                    o,
                    t,
                    format!("call ptr @ts_array_new(i64 {size}, i64 {n}, ptr {ops})"),
                );
                let datap = napi_field(o, t, &arr, 5);
                let base = napi_tmp(o, t, format!("load ptr, ptr {datap}"));
                *t += 1;
                let k = *t;
                let _ = writeln!(o, "  br label %aro{k}p\naro{k}p:\n  br label %aro{k}h");
                let _ = writeln!(o, "aro{k}h:");
                let _ = writeln!(
                    o,
                    "  %aro{k}i = phi i64 [ 0, %aro{k}p ], [ %aro{k}n, %aro{k}t ]"
                );
                let _ = writeln!(o, "  %aro{k}c = icmp slt i64 %aro{k}i, {n}");
                let _ = writeln!(o, "  br i1 %aro{k}c, label %aro{k}b, label %aro{k}e");
                let _ = writeln!(o, "aro{k}b:");
                let h = napi_tmp(
                    o,
                    t,
                    format!("call ptr @ts_napi_index(ptr {v}, i64 %aro{k}i, i64 {mark})"),
                );
                let value = self.napi_from(o, t, &h, &elem, er);
                let slot = napi_tmp(
                    o,
                    t,
                    format!("getelementptr inbounds {ll}, ptr {base}, i64 %aro{k}i"),
                );
                let _ = writeln!(o, "  store {ll} {value}, ptr {slot}");
                let _ = writeln!(o, "  br label %aro{k}t\naro{k}t:");
                let _ = writeln!(o, "  %aro{k}n = add i64 %aro{k}i, 1");
                let _ = writeln!(o, "  br label %aro{k}h");
                let _ = writeln!(o, "aro{k}e:");
                arr
            }
            Ty::Shape(shape) => {
                let shape = *shape;
                self.rt_used("ts_alloc");
                self.rt_used("ts_napi_get");
                let size = self.a.shapes[shape as usize].size;
                let obj = napi_tmp(o, t, format!("call ptr @ts_alloc(i64 {size})"));
                if let Some(k) = self.eager_kind_word(&FieldOwner::Shape(shape)) {
                    *t += 1;
                    let kp = format!("%t{t}");
                    let _ = writeln!(o, "  {kp} = getelementptr inbounds i8, ptr {obj}, i64 -4");
                    let _ = writeln!(o, "  store i32 {k}, ptr {kp}");
                }
                let fields = self.a.shapes[shape as usize].fields.clone();
                for (i, f) in fields.iter().enumerate() {
                    let key = self.napi_key(&f.name);
                    let h = napi_tmp(o, t, format!("call ptr @ts_napi_get(ptr {v}, ptr {key}, i64 {mark})"));
                    let value = self.napi_from(o, t, &h, &f.ty, f.repr);
                    let ll = self.field_ll(&FieldOwner::Shape(shape), i as u32);
                    *t += 1;
                    let p = format!("%t{t}");
                    let _ = writeln!(
                        o,
                        "  {p} = getelementptr inbounds %S.{shape}, ptr {obj}, i32 0, i32 {i}"
                    );
                    let _ = writeln!(o, "  store {ll} {value}, ptr {p}");
                }
                // Every field was read, so every one is present. A layout that
                // tracks presence at all only does so for an optional field,
                // and this boundary carries none yet.
                if let Some(slot) = self.presence_slot(&FieldOwner::Shape(shape)) {
                    for w in 0..crate::infer::shape_presence_words(self.a, shape) {
                        *t += 1;
                        let pp = format!("%t{t}");
                        let _ = writeln!(
                            o,
                            "  {pp} = getelementptr inbounds %S.{shape}, ptr {obj}, i32 0, i32 {}",
                            slot + w
                        );
                        let _ = writeln!(o, "  store i32 -1, ptr {pp}");
                    }
                }
                obj
            }
            // The same union coming back, switched on what the value is
            // rather than on a tag it carries: `ts_napi_typeof` is the answer
            // and each member declares which of those it arrives as.
            Ty::Sum(idx) => {
                let idx = *idx;
                let members = self.a.sums[idx as usize].members.clone();
                let slots = crate::ty::sum_slots(&members).unwrap_or_default();
                self.rt_used("ts_napi_typeof");
                self.rt_used("ts_napi_no_member");
                let tg = napi_tmp(o, t, format!("call i32 @ts_napi_typeof(ptr {v})"));
                *t += 1;
                let k = *t;
                let cases: Vec<String> = slots
                    .iter()
                    .enumerate()
                    .filter_map(|(j, (mty, _, _))| {
                        napi_value_tag(mty).map(|n| format!("i32 {n}, label %sun{k}m{j}"))
                    })
                    .collect();
                let _ = writeln!(
                    o,
                    "  switch i32 {tg}, label %sun{k}d [ {} ]",
                    cases.join(" ")
                );
                let mut incoming: Vec<String> = Vec::new();
                for (j, (mty, slot, tag)) in slots.iter().enumerate() {
                    if napi_value_tag(mty).is_none() {
                        continue;
                    }
                    let _ = writeln!(o, "sun{k}m{j}:");
                    // The member, then the same word `SumNew` builds: the
                    // payload with the tag in its low three bits.
                    let word = match slot {
                        crate::ty::SumSlot::Null => "0".to_string(),
                        crate::ty::SumSlot::Bool => {
                            let b = self.napi_from(o, t, v, mty, Repr::F64);
                            let p = napi_tmp(
                                o,
                                t,
                                format!(
                                    "select i1 {b}, ptr {TRUE_VALUE}, ptr {FALSE_VALUE}"
                                ),
                            );
                            napi_tmp(o, t, format!("ptrtoint ptr {p} to i64"))
                        }
                        crate::ty::SumSlot::Ptr => {
                            let p = self.napi_from(o, t, v, mty, Repr::F64);
                            napi_tmp(o, t, format!("ptrtoint ptr {p} to i64"))
                        }
                        crate::ty::SumSlot::Box | crate::ty::SumSlot::Desc => {
                            let d = self.napi_from(o, t, v, mty, Repr::F64);
                            self.rt_used("ts_alloc_raw");
                            let p = napi_tmp(
                                o,
                                t,
                                format!("call ptr @ts_alloc_raw(i64 8, i32 {TS_OBJ_PLAIN})"),
                            );
                            let _ = writeln!(o, "  store double {d}, ptr {p}");
                            napi_tmp(o, t, format!("ptrtoint ptr {p} to i64"))
                        }
                    };
                    let tagged = napi_tmp(o, t, format!("or i64 {word}, {tag}"));
                    let made = napi_tmp(o, t, format!("inttoptr i64 {tagged} to ptr"));
                    let _ = writeln!(
                        o,
                        "  br label %sun{k}x{j}\nsun{k}x{j}:\n  br label %sun{k}j"
                    );
                    incoming.push(format!("[ {made}, %sun{k}x{j} ]"));
                }
                // Nothing the union names, which is a refusal rather than a
                // member: the call never comes back from here, so the block is
                // not a predecessor of the join.
                let _ = writeln!(o, "sun{k}d:");
                let _ = writeln!(
                    o,
                    "  call void @ts_napi_no_member(ptr {v}, i64 {mark})"
                );
                let _ = writeln!(o, "  unreachable");
                let _ = writeln!(o, "sun{k}j:");
                *t += 1;
                let joined = format!("%t{t}");
                let _ = writeln!(o, "  {joined} = phi ptr {}", incoming.join(", "));
                joined
            }
            // A `Date` and a `bigint` coming back, each the mirror of the
            // conversion in.
            Ty::Date => {
                self.rt_used("ts_napi_to_date");
                napi_tmp(o, t, format!("call ptr @ts_napi_to_date(ptr {v}, i64 {mark})"))
            }
            Ty::BigInt => {
                self.rt_used("ts_napi_to_bigint");
                napi_tmp(o, t, format!("call ptr @ts_napi_to_bigint(ptr {v}, i64 {mark})"))
            }
            // A record, built key by key out of the addon's own object.
            Ty::Dict(val) => {
                let val = (**val).clone();
                let held = crate::own::table::runtime_counts(&val);
                let vops = self.elem_ops_symbol(&val);
                self.rt_used("ts_map_new");
                self.rt_used("ts_map_insert");
                self.rt_used("ts_napi_props");
                self.rt_used("ts_napi_prop_key");
                self.rt_used("ts_napi_prop_at");
                self.rt_used("ts_str_drop");
                let map = napi_tmp(
                    o,
                    t,
                    format!("call ptr @ts_map_new(i32 1, ptr null, ptr {vops})"),
                );
                let d = napi_tmp(
                    o,
                    t,
                    format!("call double @ts_napi_props(ptr {v}, i64 {mark})"),
                );
                let n = napi_tmp(o, t, format!("fptosi double {d} to i64"));
                *t += 1;
                let k = *t;
                let _ = writeln!(o, "  br label %reo{k}p\nreo{k}p:\n  br label %reo{k}h");
                let _ = writeln!(o, "reo{k}h:");
                let _ = writeln!(
                    o,
                    "  %reo{k}i = phi i64 [ 0, %reo{k}p ], [ %reo{k}n, %reo{k}t ]"
                );
                let _ = writeln!(o, "  %reo{k}c = icmp slt i64 %reo{k}i, {n}");
                let _ = writeln!(o, "  br i1 %reo{k}c, label %reo{k}b, label %reo{k}e");
                let _ = writeln!(o, "reo{k}b:");
                let key = napi_tmp(
                    o,
                    t,
                    format!(
                        "call ptr @ts_napi_prop_key(ptr {v}, i64 %reo{k}i, i64 {mark})"
                    ),
                );
                let vh = napi_tmp(
                    o,
                    t,
                    format!(
                        "call ptr @ts_napi_prop_at(ptr {v}, i64 %reo{k}i, i64 {mark})"
                    ),
                );
                let got = self.napi_from(o, t, &vh, &val, Repr::F64);
                let slot = napi_tmp(
                    o,
                    t,
                    format!("call ptr @ts_map_insert(ptr {map}, double 0.0, ptr {key})"),
                );
                if held {
                    let _ = writeln!(o, "  store ptr {got}, ptr {slot}");
                } else {
                    let bits = match val.ll_repr(Repr::F64) {
                        "double" => napi_tmp(o, t, format!("bitcast double {got} to i64")),
                        "i1" => napi_tmp(o, t, format!("zext i1 {got} to i64")),
                        _ => got,
                    };
                    let _ = writeln!(o, "  store i64 {bits}, ptr {slot}");
                }
                // The table takes a reference of its own on the key, and this
                // one was made for the insert and nothing else.
                let _ = writeln!(o, "  call void @ts_str_drop(ptr {key})");
                let _ = writeln!(o, "  br label %reo{k}t\nreo{k}t:");
                let _ = writeln!(o, "  %reo{k}n = add i64 %reo{k}i, 1");
                let _ = writeln!(o, "  br label %reo{k}h");
                let _ = writeln!(o, "reo{k}e:");
                map
            }
            // The asynchronous half. What comes back is the addon's promise and
            // what the program holds is one of this loop's, because the
            // conversion between them cannot run until the addon has settled:
            // `ts_napi_promise` joins the two and the walk goes in a function
            // of its own.
            Ty::Promise(inner) => {
                let inner = (**inner).clone();
                let conv = self.napi_settle(&inner);
                let ops = self.elem_ops_symbol(&inner);
                self.rt_used("ts_napi_promise");
                napi_tmp(
                    o,
                    t,
                    format!(
                        "call ptr @ts_napi_promise(ptr {v}, ptr {conv}, ptr {ops}, i64 {mark})"
                    ),
                )
            }
            _ => {
                self.rt_used("ts_napi_to_string");
                napi_tmp(o, t, format!("call ptr @ts_napi_to_string(ptr {v}, i64 {mark})"))
            }
        }
    }

    /// What a promise's value is converted by, as a function of its own.
    ///
    /// Everywhere else on this boundary the walk is written where the crossing
    /// is, which is what makes it monomorphic. A promise is the one place that
    /// cannot be done: the addon settles it in a turn of the loop and the
    /// wrapper that made it returned turns ago, so there is no crossing left
    /// to write the walk at. This is the walk, once per type, entered by
    /// `ts_napi_promise` with a scope already open.
    ///
    /// It answers the value's bits, which is how a promise carries one either
    /// way: `lower::promise` unpacks them with `FromBits` at every await.
    fn napi_settle(&mut self, inner: &Ty) -> String {
        use std::fmt::Write as _;
        // Nothing to convert, and nothing for the promise to hold.
        if matches!(inner.inner(), Ty::Void | Ty::Undef) {
            return "null".to_string();
        }
        let key = format!("{inner:?}");
        if let Some(n) = self.napi_settles.get(&key) {
            return format!("@ts.napi.settle.{n}");
        }
        let n = self.napi_settles.len();
        self.napi_settles.insert(key, n);
        let sym = format!("ts.napi.settle.{n}");
        let mut o = String::new();
        // `#1` for the same reason a wrapper is: a conversion refuses by
        // throwing, and claiming `nounwind` here would let LLVM delete the
        // edge that carries it.
        let _ = writeln!(o, "\ndefine internal i64 @{sym}(ptr %h, i64 %mark) #1 {{");
        let _ = writeln!(o, "entry:");
        let mut t = 0usize;
        let outer = std::mem::replace(&mut self.napi_mark, "%mark".to_string());
        let v = self.napi_from(&mut o, &mut t, "%h", inner, Repr::F64);
        self.napi_mark = outer;
        let bits = match inner.ll_repr(Repr::F64) {
            "double" => napi_tmp(&mut o, &mut t, format!("bitcast double {v} to i64")),
            "ptr" => napi_tmp(&mut o, &mut t, format!("ptrtoint ptr {v} to i64")),
            "i1" => napi_tmp(&mut o, &mut t, format!("zext i1 {v} to i64")),
            _ => v,
        };
        let _ = writeln!(o, "  ret i64 {bits}\n}}\n");
        self.unwind_attr_used = true;
        self.pending_globals.push(o);
        format!("@{sym}")
    }

    /// A function of the program's, as the `napi_callback` an addon calls.
    ///
    /// One per signature rather than one per closure. `node:ffi` needed a pool
    /// of thunks because a C function pointer carries nothing beside it;
    /// Node-API's function carries a `void *`, so what varies between two
    /// closures of one signature travels in that and what this holds is the
    /// conversions, which the signature decides.
    fn napi_callback_fn(&mut self, sig: &crate::ty::FnTy) -> String {
        use std::fmt::Write as _;
        let key = format!("{:?}->{:?}", sig.params, sig.ret);
        if let Some(n) = self.napi_callbacks.get(&key) {
            return format!("@ts.napi.cb.{n}");
        }
        let n = self.napi_callbacks.len();
        self.napi_callbacks.insert(key, n);
        let sym = format!("ts.napi.cb.{n}");
        let mut o = String::new();
        let _ = writeln!(o, "\ndefine internal ptr @{sym}(ptr %env, ptr %info) #1 {{");
        let _ = writeln!(o, "entry:");
        self.rt_used("ts_napi_scope_open");
        self.rt_used("ts_napi_cb_data");
        self.rt_used("ts_napi_cb_arg");
        // The mark is the top of the arena and not a scope of its own. The
        // handles this makes are the addon's, in the scope it called from, and
        // closing here would release the answer along with them; what the mark
        // is for is the other path, where a conversion that refuses closes
        // back to it before it throws.
        let _ = writeln!(o, "  %mark = call i64 @ts_napi_scope_open()");
        let _ = writeln!(o, "  %clo = call ptr @ts_napi_cb_data(ptr %info)");
        let _ = writeln!(o, "  %code = load ptr, ptr %clo, !invariant.load !{MD_EMPTY}");
        let _ =
            writeln!(o, "  %ep = getelementptr inbounds %TsClosure, ptr %clo, i32 0, i32 1");
        let _ = writeln!(o, "  %cenv = load ptr, ptr %ep, !invariant.load !{MD_EMPTY}");
        let outer = std::mem::replace(&mut self.napi_mark, "%mark".to_string());
        let mut t = 0usize;
        // A closure's ABI holds every number as a double, so the conversions
        // ask for that and nothing is widened at the call.
        let mut parts = vec!["ptr %cenv".to_string()];
        let mut owned: Vec<(String, Ty)> = Vec::new();
        for (i, p) in sig.params.iter().enumerate() {
            let h = napi_tmp(
                &mut o,
                &mut t,
                format!("call ptr @ts_napi_cb_arg(ptr %info, i64 {i})"),
            );
            let v = self.napi_from(&mut o, &mut t, &h, p, Repr::F64);
            parts.push(format!("{} {v}", p.ll_repr(Repr::F64)));
            owned.push((v, p.clone()));
        }
        let void = matches!(sig.ret.inner(), Ty::Void | Ty::Undef);
        let ret_ll = if void {
            "void"
        } else if sig.ret.is_num() {
            "double"
        } else {
            sig.ret.ll_ret()
        };
        let answer = if void {
            let _ = writeln!(o, "  call void %code({})", parts.join(", "));
            None
        } else {
            t += 1;
            let r = format!("%t{t}");
            let _ = writeln!(o, "  {r} = call {ret_ll} %code({})", parts.join(", "));
            Some(r)
        };
        let out = match &answer {
            Some(r) => self.napi_into(&mut o, &mut t, r, &sig.ret, Repr::F64),
            None => {
                self.rt_used("ts_napi_undefined");
                napi_tmp(&mut o, &mut t, "call ptr @ts_napi_undefined()".into())
            }
        };
        // What the conversions took, given back. A closure neither owns its
        // arguments nor keeps its answer once the handle has taken its own
        // count, which is `ffi_thunk`'s rule and for the same reason: without
        // it a string argument leaked one reference per call.
        if let Some(r) = &answer {
            self.napi_thunk_release(&mut o, &mut t, r, &sig.ret);
        }
        for (v, ty) in &owned {
            self.napi_thunk_release(&mut o, &mut t, v, ty);
        }
        self.napi_mark = outer;
        let _ = writeln!(o, "  ret ptr {out}\n}}\n");
        self.unwind_attr_used = true;
        self.pending_globals.push(o);
        format!("@{sym}")
    }

    /// One release, written into a buffer that is not the current body.
    ///
    /// `emit_release` is the only place that knows how to let go of a value of
    /// any type, layouts and hierarchies included, and it writes into
    /// `self.body`. A thunk has no body: it is IR the emitter wrote directly,
    /// so the buffer and the temporary counter are lent to it and taken back.
    fn napi_thunk_release(&mut self, o: &mut String, t: &mut usize, v: &str, ty: &Ty) {
        let body = std::mem::take(&mut self.body);
        let tmp = self.tmp;
        let invoke = self.invoke.take();
        self.tmp = *t as u32;
        self.emit_release(v, ty);
        *t = self.tmp as usize;
        self.tmp = tmp;
        self.invoke = invoke;
        let written = std::mem::replace(&mut self.body, body);
        o.push_str(&written);
    }

    /// A field name as the constant the runtime reads it from, once per name.
    fn napi_key(&mut self, name: &str) -> String {
        let n = self.napi_keys.len();
        let sym = match self.napi_keys.get(name) {
            Some(s) => return s.clone(),
            None => format!("@ts.napi.k{n}"),
        };
        self.pending_globals.push(Self::napi_cstr(sym.trim_start_matches('@'), name));
        self.napi_keys.insert(name.to_string(), sym.clone());
        sym
    }

    /// One export, as the function this compiler's own call site goes to.
    ///
    /// The handle is resolved at registration and loaded here. It used to be
    /// resolved on the first call, which left a load, a compare and a branch on
    /// every call after it; what made that necessary was the fear of resolving
    /// an export nothing calls, and `Analysis::napi_fns` is exactly the set the
    /// program does name.
    fn napi_wrapper(&mut self, addon: u32, name: &str, sig: &crate::infer::FnSig) -> String {
        use std::fmt::Write as _;
        let sym = format!("ts.napi.{addon}.{name}");
        let n = sig.params.len();
        let mut o = String::new();
        let _ = write!(o, "{}", Self::napi_cstr(&format!("{sym}.name"), name));
        let _ = writeln!(o, "@{sym}.handle = internal global ptr null");
        let params: Vec<String> = sig
            .params
            .iter()
            .zip(&sig.param_repr)
            .enumerate()
            .map(|(i, (t, r))| format!("{} %arg{i}", t.ll_repr(*r)))
            .collect();
        let void_ret = matches!(sig.ret.inner(), Ty::Void | Ty::Undef);
        let ret_ll = if void_ret { "void" } else { sig.ret.ll_repr(sig.ret_repr) };
        // `#1` rather than `#0`: a call into an addon can throw, so claiming
        // `nounwind` here is what would let LLVM delete the unwind edge of the
        // `try` around it along with the releases on it. The seed below is the
        // other half, for the callers.
        let _ = writeln!(o, "\ndefine internal {ret_ll} @{sym}({}) #1 {{", params.join(", "));
        let _ = writeln!(o, "entry:");
        // The argument vector, in the entry block so it dominates every use.
        if n > 0 {
            let _ = writeln!(o, "  %argv = alloca [{n} x ptr]");
        }
        self.napi_mark = "%mark".to_string();
        let _ = writeln!(o, "  %mark = call i64 @ts_napi_scope_open()");
        let _ = writeln!(o, "  %fn = load ptr, ptr @{sym}.handle");
        self.rt_used("ts_napi_scope_open");
        self.rt_used("ts_napi_scope_close");
        self.rt_used("ts_napi_export");
        self.rt_used("ts_napi_call");
        let mut t = 0usize;
        for (i, (ty, r)) in sig.params.iter().zip(&sig.param_repr).enumerate() {
            let h = self.napi_into(&mut o, &mut t, &format!("%arg{i}"), ty, *r);
            t += 1;
            let slot = format!("%t{t}");
            let _ = writeln!(
                o,
                "  {slot} = getelementptr inbounds [{n} x ptr], ptr %argv, i64 0, i64 {i}"
            );
            let _ = writeln!(o, "  store ptr {h}, ptr {slot}");
        }
        let argv = if n > 0 { "ptr %argv" } else { "ptr null" };
        t += 1;
        let r = format!("%t{t}");
        let _ = writeln!(
            o,
            "  {r} = call ptr @ts_napi_call(ptr %fn, i64 {n}, {argv}, i64 %mark)"
        );
        // The answer, converted before the scope closes: the handle it is in
        // is one of the cells that close releases.
        let answer = if void_ret {
            None
        } else {
            Some(self.napi_from(&mut o, &mut t, &r, &sig.ret, sig.ret_repr))
        };
        let _ = writeln!(o, "  call void @ts_napi_scope_close(i64 %mark)");
        match answer {
            Some(v) => {
                let _ = writeln!(o, "  ret {ret_ll} {v}");
            }
            None => {
                let _ = writeln!(o, "  ret void");
            }
        }
        let _ = writeln!(o, "}}\n");
        // A call into an addon can throw, and a wasm body is not the only
        // thing outside the MIR: without the seed the caller keeps `nounwind`
        // and LLVM deletes the landing pad of the `try` around it along with
        // the releases on it.
        self.napi_unwinding.push(sym);
        self.unwind_attr_used = true;
        o
    }

    fn ffi_pool(&mut self, sig: &crate::ty::ForeignSig) -> String {
        let key = format!("{:?}{:?}", sig.params, sig.ret);
        if let Some(n) = self.ffi_pools.get(&key) {
            return format!("@ffi.pool.{n}");
        }
        let n = self.ffi_pools.len();
        self.ffi_pools.insert(key, n);
        let slots = Self::FFI_SLOTS;
        self.pending_globals.push(format!(
            "@ffi.slots.{n} = internal global [{slots} x ptr] zeroinitializer\n"
        ));
        for k in 0..slots {
            let body = self.ffi_thunk(sig, n, k);
            self.pending_globals.push(body);
        }
        let names: Vec<String> =
            (0..slots).map(|k| format!("ptr @ffi.thunk.{n}.{k}")).collect();
        self.pending_globals.push(format!(
            "@ffi.thunks.{n} = internal unnamed_addr constant [{slots} x ptr] [{}]\n",
            names.join(", ")
        ));
        // The descriptor the runtime is handed: where the closures go, where
        // their thunks are, and how many there are.
        self.pending_globals.push(format!(
            "@ffi.pool.{n} = internal global {{ ptr, ptr, i64 }}              {{ ptr @ffi.slots.{n}, ptr @ffi.thunks.{n}, i64 {slots} }}\n"
        ));
        format!("@ffi.pool.{n}")
    }

    /// One thunk: the C signature on the outside, the closure convention on
    /// the inside, and the slot it reads written into it.
    ///
    /// Everything here is mechanical and that is the point. What libffi does
    /// at every call, reading a signature and laying out the arguments, is
    /// done once here by the compiler that already had the signature.
    fn ffi_thunk(&mut self, sig: &crate::ty::ForeignSig, pool: usize, k: usize) -> String {
        use std::fmt::Write as _;
        let slots = Self::FFI_SLOTS;
        let mut out = String::new();
        let params: Vec<String> =
            sig.params.iter().enumerate().map(|(i, c)| format!("{} %a{i}", c.llvm())).collect();
        let _ = writeln!(
            out,
            "define internal {} @ffi.thunk.{pool}.{k}({}) {{",
            sig.ret.llvm(),
            params.join(", ")
        );
        let _ = writeln!(out, "entry:");
        let _ = writeln!(
            out,
            "  %sp = getelementptr inbounds [{slots} x ptr], ptr @ffi.slots.{pool}, i64 0, i64 {k}"
        );
        let _ = writeln!(out, "  %clo = load ptr, ptr %sp");
        let _ = writeln!(out, "  %code = load ptr, ptr %clo, !invariant.load !{MD_EMPTY}");
        let _ = writeln!(
            out,
            "  %ep = getelementptr inbounds %TsClosure, ptr %clo, i32 0, i32 1"
        );
        let _ = writeln!(out, "  %env = load ptr, ptr %ep, !invariant.load !{MD_EMPTY}");
        let mut args = vec!["ptr %env".to_string()];
        let mut t = 0;
        // What the conversion allocated, so the thunk can give it back. A
        // closure does not own its arguments here, and a `bigint` is a limb
        // array: without this every pointer argument leaked one, which is what
        // `just sanitize` reported from inside `qsort`.
        let mut owned: Vec<String> = Vec::new();
        for (i, c) in sig.params.iter().enumerate() {
            let (v, ll) = Self::ffi_into_ts(&mut out, &mut t, &format!("%a{i}"), *c);
            if ll == "ptr" {
                owned.push(v.clone());
            }
            args.push(format!("{ll} {v}"));
        }
        let ret_ll = crate::ty::CType::ts_ll(sig.ret);
        if ret_ll == "void" {
            let _ = writeln!(out, "  call void %code({})", args.join(", "));
            for v in &owned {
                let _ = writeln!(out, "  call void @ts_bigint_drop(ptr {v})");
            }
            let _ = writeln!(out, "  ret void");
        } else {
            let _ = writeln!(out, "  %r = call {ret_ll} %code({})", args.join(", "));
            let (v, _) = Self::ffi_from_ts(&mut out, &mut t, "%r", sig.ret);
            for a in &owned {
                let _ = writeln!(out, "  call void @ts_bigint_drop(ptr {a})");
            }
            // And the answer, which the closure handed over owned: the C side
            // takes a machine word out of it and the limb array is this
            // thunk's to release.
            if ret_ll == "ptr" {
                let _ = writeln!(out, "  call void @ts_bigint_drop(ptr %r)");
            }
            let _ = writeln!(out, "  ret {} {v}", sig.ret.llvm());
        }
        let _ = writeln!(out, "}}\n");
        // The two conversions reach the bigint helpers, which have to be
        // declared whether or not the program itself calls one.
        if sig.params.iter().chain(std::iter::once(&sig.ret)).any(|c| {
            matches!(
                c,
                crate::ty::CType::I64 | crate::ty::CType::U64 | crate::ty::CType::Pointer
            )
        }) {
            self.rt_used("ts_bigint_from_i64");
            self.rt_used("ts_bigint_to_i64_wrap");
            self.rt_used("ts_bigint_drop");
        }
        out
    }

    /// A C value as the closure convention wants it: every number a double,
    /// a boolean an `i1`, and a 64-bit width a `bigint`.
    fn ffi_into_ts(
        out: &mut String,
        t: &mut usize,
        v: &str,
        c: crate::ty::CType,
    ) -> (String, &'static str) {
        use crate::ty::CType;
        use std::fmt::Write as _;
        let name = |t: &mut usize| {
            *t += 1;
            format!("%c{}", *t)
        };
        match c {
            CType::F64 => (v.to_string(), "double"),
            CType::F32 => {
                let n = name(t);
                let _ = writeln!(out, "  {n} = fpext float {v} to double");
                (n, "double")
            }
            CType::Bool => {
                let n = name(t);
                let _ = writeln!(out, "  {n} = icmp ne i8 {v}, 0");
                (n, "i1")
            }
            CType::I64 | CType::U64 | CType::Pointer => {
                let n = name(t);
                let _ = writeln!(out, "  {n} = call ptr @ts_bigint_from_i64(i64 {v})");
                (n, "ptr")
            }
            other => {
                let n = name(t);
                let op = if matches!(other, CType::U8 | CType::U16 | CType::U32) {
                    "uitofp"
                } else {
                    "sitofp"
                };
                let _ = writeln!(out, "  {n} = {op} {} {v} to double", other.llvm());
                (n, "double")
            }
        }
    }

    /// And back: what the closure answered, as the C type the signature named.
    fn ffi_from_ts(
        out: &mut String,
        t: &mut usize,
        v: &str,
        c: crate::ty::CType,
    ) -> (String, &'static str) {
        use crate::ty::CType;
        use std::fmt::Write as _;
        let name = |t: &mut usize| {
            *t += 1;
            format!("%d{}", *t)
        };
        match c {
            CType::Void => (String::new(), "void"),
            CType::F64 => (v.to_string(), "double"),
            CType::F32 => {
                let n = name(t);
                let _ = writeln!(out, "  {n} = fptrunc double {v} to float");
                (n, "float")
            }
            CType::Bool => {
                let n = name(t);
                let _ = writeln!(out, "  {n} = zext i1 {v} to i8");
                (n, "i8")
            }
            CType::I64 | CType::U64 | CType::Pointer => {
                let n = name(t);
                let _ = writeln!(out, "  {n} = call i64 @ts_bigint_to_i64_wrap(ptr {v})");
                (n, "i64")
            }
            other => {
                let n = name(t);
                let _ = writeln!(out, "  {n} = fptosi double {v} to {}", other.llvm());
                (n, other.llvm())
            }
        }
    }

    /// The interned sum a column value is, if this program has one.
    fn sql_cell_ty(&self) -> Option<Ty> {
        self.a.sum_of(&crate::api::sqlite::output_members()).map(Ty::Sum)
    }

    /// The tags that sum's five members were given, in the order
    /// `api::sqlite::output_members` lists them, which is the order
    /// `runtime/sqlite.c` reads them back in.
    fn sql_cell_tags(&mut self) -> String {
        let sym = "@ts.sqlite.cell.tags";
        if self.sql_cell_tags_written {
            return sym.to_string();
        }
        self.sql_cell_tags_written = true;
        let members = crate::api::sqlite::output_members();
        let slots = crate::ty::sum_slots(&members).expect("a column value fits in a tag");
        let tags: Vec<String> = slots.iter().map(|(_, _, t)| format!("i32 {t}")).collect();
        let def = format!(
            "{sym} = internal unnamed_addr constant [{} x i32] [{}]\n",
            tags.len(),
            tags.join(", ")
        );
        if self.parallel_worker {
            self.deferred_globals.entry(sym.to_string()).or_insert(def);
        } else {
            self.pending_globals.push(def);
        }
        sym.to_string()
    }

    fn unknown_tags(&mut self) -> String {
        let sym = "@ts.unknown.tags";
        if self.unknown_tags_written {
            return sym.to_string();
        }
        self.unknown_tags_written = true;
        // The whole list, described member included, so the runtime is handed
        // the same numbering the emitted code uses.
        //
        // Always `TSI_UNK__N` of them, because the runtime reads that many. The
        // described box is the one member `unknown_members` does not list and a
        // program that boxes nothing does not have, and -1 is what says so: a
        // tag of zero there would file it under `null`'s slot.
        let members = self.a.tagged_members(&Ty::Unknown).unwrap_or_default();
        let slots = crate::ty::sum_slots(&members).expect("`unknown` fits in a tagged pointer");
        let mut tags: Vec<String> =
            slots.iter().map(|(_, _, tag)| format!("i32 {tag}")).collect();
        while tags.len() < crate::ty::UNKNOWN_SLOTS {
            tags.push("i32 -1".to_string());
        }
        let def = format!(
            "{sym} = internal unnamed_addr constant [{} x i32] [{}]\n",
            tags.len(),
            tags.join(", ")
        );
        if self.parallel_worker {
            self.deferred_globals.entry(sym.to_string()).or_insert(def);
        } else {
            self.pending_globals.push(def);
        }
        sym.to_string()
    }

    /// The id a described box carries for this type, which is its index in
    /// the program's sorted set of them.
    fn desc_id(&self, ty: &Ty) -> i64 {
        self.desc_types.iter().position(|t| t == ty).map_or(-1, |i| i as i64)
    }

    /// A base-class operand still owns the derived allocation. Resolve its
    /// descriptor from the shared layout number before either emitted code or
    /// a runtime helper boxes it. Non-class descriptors never inspect a header.
    fn desc_live(&self, ty: &Ty) -> bool {
        self.live_descs.as_ref().is_none_or(|live| live.contains(ty))
    }

    fn desc_resolve_body(&self) -> String {
        let mut input = Vec::new();
        let mut layouts = Vec::new();
        let mut results = String::new();
        for (id, ty) in self.desc_types.iter().enumerate() {
            if !self.desc_live(ty) { continue; }
            let Ty::Class(class) = ty else { continue };
            if self.a.classes.get(class).is_some_and(|c| c.polymorphic) {
                input.push(format!("i64 {id}, label %class"));
            }
            if let Some(layout) = self.layout_id(&FieldOwner::Class(class.clone())) {
                layouts.push(format!("i32 {layout}, label %desc{id}"));
                let _ = writeln!(results, "desc{id}:\n  ret i64 {id}");
            }
        }
        if input.is_empty() {
            return "\ndefine hidden i64 @tsi_desc_resolve(ptr %value, i64 %id) #0 {\n  ret i64 %id\n}\n".into();
        }
        format!(
            "\ndefine hidden i64 @tsi_desc_resolve(ptr %value, i64 %id) #0 {{\nentry:\n  %null = icmp eq ptr %value, null\n  br i1 %null, label %keep, label %type\ntype:\n  switch i64 %id, label %keep [ {} ]\nclass:\n  %at = getelementptr inbounds i8, ptr %value, i64 -4\n  %kind = load i32, ptr %at\n  %shifted = lshr i32 %kind, 8\n  %layout = and i32 %shifted, 524287\n  switch i32 %layout, label %keep [ {} ]\n{results}keep:\n  ret i64 %id\n}}\n",
            input.join(" "), layouts.join(" ")
        )
    }

    fn desc_identity_body(&mut self) -> String {
        let mut cases = Vec::new();
        let mut bodies = String::new();
        let desc_types = Arc::clone(&self.desc_types);
        for (id, ty) in desc_types.iter().enumerate() {
            if !self.desc_live(ty) { continue; }
            let helper = match ty {
                Ty::Fn(_) => "ts_closure_identity",
                Ty::Iface(_) => "ts_iface_identity",
                Ty::Unknown | Ty::Any => "ts_unknown_identity",
                _ => continue,
            };
            self.rt_used(helper);
            cases.push(format!("i64 {id}, label %id{id}"));
            let _ = writeln!(bodies, "id{id}:\n  %v{id} = call ptr @{helper}(ptr %value)\n  ret ptr %v{id}");
        }
        format!("\ndefine hidden ptr @tsi_desc_identity(ptr %value, i64 %id) #0 {{\nentry:\n  switch i64 %id, label %keep [ {} ]\n{bodies}keep:\n  ret ptr %value\n}}\n", cases.join(" "))
    }

    fn desc_assignable_body(&self) -> String {
        let mut cases = Vec::new();
        let mut bodies = String::new();
        for (want_id, ty) in self.desc_types.iter().enumerate() {
            if !self.desc_live(ty) { continue; }
            let Ty::Class(base) = ty else { continue };
            let subs: Vec<String> = self.desc_types.iter().enumerate()
                .filter(|(got_id, other)| {
                    *got_id != want_id
                        && self.desc_live(other)
                        && matches!(other, Ty::Class(sub) if crate::infer::Infer::derives_from(self.a, sub, base))
                })
                .map(|(got_id, _)| format!("i64 {got_id}, label %yes"))
                .collect();
            if subs.is_empty() { continue; }
            cases.push(format!("i64 {want_id}, label %w{want_id}"));
            let _ = writeln!(bodies, "w{want_id}:\n  switch i64 %got, label %no [ {} ]", subs.join(" "));
        }
        if cases.is_empty() {
            return "\ndefine hidden i32 @tsi_desc_assignable(i64 %got, i64 %want) #0 {\n  %same = icmp eq i64 %got, %want\n  %res = zext i1 %same to i32\n  ret i32 %res\n}\n".into();
        }
        format!(
            "\ndefine hidden i32 @tsi_desc_assignable(i64 %got, i64 %want) #0 {{\nentry:\n  %same = icmp eq i64 %got, %want\n  br i1 %same, label %yes, label %check\ncheck:\n  switch i64 %want, label %no [ {} ]\n{bodies}yes:\n  ret i32 1\nno:\n  ret i32 0\n}}\n",
            cases.join(" ")
        )
    }

    /// A `TsString` this file wrote for itself, persistent the way an interned
    /// literal is.
    ///
    /// The intern table belongs to the builder and is closed by the time the
    /// described-box helpers are written, and the words `typeof` answers are
    /// decided here rather than there.
    fn static_string(&mut self, text: &str) -> String {
        if let Some(sym) = self.static_strings.get(text) {
            return sym.clone();
        }
        let bytes = text.as_bytes();
        let digest = fnv128_hex(bytes);
        let sym = format!("@ts.desc.word.{digest}");
        let def = format!(
            "@ts.desc.wdata.{digest} = private unnamed_addr constant [{} x i8] c\"{}\\00\"\n{sym} = private unnamed_addr constant %TsString {{ i32 0, i32 0, i64 {}, ptr @ts.desc.wdata.{digest}, ptr null, ptr null, i64 {}, i32 {}, i32 0 }}, align 16\n",
            bytes.len() + 1,
            escape(bytes),
            bytes.len(),
            text.encode_utf16().count(),
            str_hash(bytes) as i32
        );
        if self.parallel_worker {
            self.deferred_globals.entry(sym.clone()).or_insert(def);
        } else {
            self.pending_globals.push(def);
        }
        self.static_strings.insert(text.to_string(), sym.clone());
        sym
    }

    /// The word `typeof` answers for whatever a described box holds.
    ///
    /// A switch rather than a word stored beside the value: which types the
    /// program can box is known here, so the arms are constants and a program
    /// that boxes one type folds to that one.
    /// Register every live `Iface` implementor into `desc_types` and `live_descs`:
    /// - unwrapped `TS_OBJ_PLAIN` receivers (non-native classes + concrete live
    ///   subclasses, shapes + live widened shapes) so `tsi_layout_to_desc[lid]` is
    ///   always `>= 0` when `ts_iface_value` tags a `TS_OBJ_PLAIN` under `TSI_UNK_DESC`;
    /// - non-plain `TS_OBJ_DESC` receivers (`!table.unwrapped`, excluding `Ty::Iface`)
    ///   so every `IfaceNew` / `ViewOf` box carries a live `desc_id` for drop,
    ///   cycle tracing, identity, clone, unwrap, and `@ts.iface.desc.*` dispatch.
    fn ensure_iface_descs(&mut self) -> HashSet<u32> {
        let mut needed: BTreeSet<Ty> = BTreeSet::new();
        let mut unwrapped_shapes: HashSet<u32> = HashSet::default();
        if !self.views.is_empty() {
            needed.insert(Ty::Undef);
        }
        for table in self.witnesses.values() {
            if !table.unwrapped {
                let recv = Self::iface_desc_ty(&table.receiver);
                if !matches!(recv, Ty::Iface(_)) {
                    needed.insert(recv);
                }
                continue;
            }
            match table.receiver.inner() {
                Ty::Class(base) => {
                    if self.live(base) && self.is_non_native_class(base) {
                        needed.insert(Ty::Class(base.clone()));
                    }
                    for sub in self.descendants(base) {
                        if self.is_non_native_class(&sub) {
                            needed.insert(Ty::Class(sub));
                        }
                    }
                }
                Ty::Shape(s) => {
                    for w in self.transitive_widened(*s) {
                        unwrapped_shapes.insert(w);
                        needed.insert(Ty::Shape(w));
                    }
                }
                Ty::Fn(_) => {
                    needed.insert(table.receiver.inner().clone());
                }
                _ => {}
            }
        }
        if needed.is_empty() {
            return unwrapped_shapes;
        }
        let mut desc_vec: Vec<Ty> = self.desc_types.to_vec();
        let mut existing: HashSet<Ty> = desc_vec.iter().cloned().collect();
        let mut appended = false;
        for ty in &needed {
            if existing.insert(ty.clone()) {
                desc_vec.push(ty.clone());
                appended = true;
            }
        }
        if appended {
            self.desc_types = Arc::from(desc_vec);
        }
        if let Some(live) = &self.live_descs {
            let mut live_set = (**live).clone();
            let mut changed = false;
            for ty in needed {
                changed |= live_set.insert(ty);
            }
            if changed {
                self.live_descs = Some(Arc::new(live_set));
            }
        }
        unwrapped_shapes
    }

    fn init_inline_desc_tables(&mut self) {
        let unwrapped_shapes = self.ensure_iface_descs();
        let mut shape_lid_counts: HashMap<u32, usize> = HashMap::default();
        for ty in self.desc_types.iter() {
            if !self.desc_live(ty) { continue; }
            if let Ty::Shape(s) = ty {
                let rep = self.representative(&FieldOwner::Shape(*s));
                if let Some(lid) = self.layout_id(&rep) {
                    *shape_lid_counts.entry(lid).or_default() += 1;
                }
            }
        }
        let mut inline_ids: rustc_hash::FxHashSet<i64> = rustc_hash::FxHashSet::default();
        let mut class_desc_map: HashMap<String, i64> = HashMap::default();
        let mut pairs: Vec<(u32, i64)> = Vec::new();
        let mut mapped_lids: HashSet<u32> = HashSet::default();
        let mut max_lid: usize = 0;
        let mut has_live_fn = false;

        for (idx, ty) in self.desc_types.iter().enumerate() {
            if !self.desc_live(ty) { continue; }
            let did = idx as i64;
            match ty {
                Ty::Class(c) => {
                    if self.a.classes.get(c).is_some_and(|ci| ci.native.is_none())
                        && crate::infer::Infer::native_of(self.a, c).is_none()
                    {
                        if !self.a.unbuilt_classes.contains(c)
                            && let Some(lid) = self.layout_id(&FieldOwner::Class(c.clone()))
                        {
                            inline_ids.insert(did);
                            class_desc_map.insert(c.clone(), did);
                            pairs.push((lid, did));
                            mapped_lids.insert(lid);
                            max_lid = max_lid.max(lid as usize + 1);
                        } else if self.a.unbuilt_classes.contains(c) {
                            inline_ids.insert(did);
                            class_desc_map.insert(c.clone(), did);
                        }
                    }
                }
                Ty::Shape(s)
                    if !self.a.widened_layout(*s) && !self.a.widened.contains_key(s) =>
                {
                    let rep = self.representative(&FieldOwner::Shape(*s));
                    if let Some(lid) = self.layout_id(&rep)
                        && shape_lid_counts.get(&lid).copied() == Some(1)
                    {
                        inline_ids.insert(did);
                        pairs.push((lid, did));
                        mapped_lids.insert(lid);
                        max_lid = max_lid.max(lid as usize + 1);
                    }
                }
                Ty::Shape(s) if unwrapped_shapes.contains(s) => {
                    // Widened shapes stay boxed on `SumNew`, but still need a
                    // `tsi_layout_to_desc[lid]` entry for `ts_iface_value`.
                    let rep = self.representative(&FieldOwner::Shape(*s));
                    if let Some(lid) = self.layout_id(&rep)
                        && mapped_lids.insert(lid)
                    {
                        pairs.push((lid, did));
                        max_lid = max_lid.max(lid as usize + 1);
                    }
                }
                Ty::Fn(_) => {
                    has_live_fn = true;
                }
                _ => {}
            }
        }
        // Map every non-native built subclass to its nearest inlineable ancestor
        // in `desc_types` so polymorphic upcasts resolve without `tsi_desc_resolve`.
        if !class_desc_map.is_empty() {
            for (cname, ci) in &self.a.classes {
                if ci.native.is_some()
                    || self.a.unbuilt_classes.contains(cname)
                    || crate::infer::Infer::native_of(self.a, cname).is_some()
                    || class_desc_map.contains_key(cname)
                {
                    continue;
                }
                let mut cur = ci.base.as_deref();
                let mut found = None;
                while let Some(b) = cur {
                    if let Some(&did) = class_desc_map.get(b) {
                        found = Some(did);
                        break;
                    }
                    cur = self.a.classes.get(b).and_then(|bi| bi.base.as_deref());
                }
                if let Some(did) = found
                    && let Some(lid) = self.layout_id(&FieldOwner::Class(cname.clone()))
                {
                    pairs.push((lid, did));
                    max_lid = max_lid.max(lid as usize + 1);
                }
            }
        }
        let has_fn_or_unk_witness = self
            .witnesses
            .values()
            .any(|t| matches!(t.receiver.inner(), Ty::Fn(_) | Ty::Unknown | Ty::Any));
        let closure_inline_lid = if has_live_fn || has_fn_or_unk_witness {
            let clid = self
                .layout_id(&FieldOwner::Closure)
                .or_else(|| self.cyclic.of(&FieldOwner::Closure))
                .unwrap_or_else(|| {
                    (self.layout_ids() as usize).max(self.cyclic.table.len()).max(1) as u32
                });
            if clid < (1 << 19) {
                max_lid = max_lid.max(clid as usize + 1);
                Some(clid)
            } else {
                None
            }
        } else {
            None
        };
        let mut table = vec![-1i64; max_lid];
        for (lid, did) in pairs {
            table[lid as usize] = did;
        }
        if let Some(clid) = closure_inline_lid {
            debug_assert_eq!(table[clid as usize], -1, "closure inline layout id collided");
            table[clid as usize] = -2;
        }
        self.layout_to_desc = Arc::from(table);
        self.inline_desc_ids = Arc::new(inline_ids);
        self.closure_inline_lid = closure_inline_lid;
    }

    fn has_inline_desc(&self) -> bool {
        !self.inline_desc_ids.is_empty()
            || self.closure_inline_lid.is_some()
            || !self.layout_to_desc.is_empty()
    }

    fn is_inline_desc(&self, ty: &Ty) -> bool {
        if self.inline_desc_ids.is_empty() {
            return false;
        }
        let id = self.desc_id(ty);
        id >= 0 && self.inline_desc_ids.contains(&id)
    }

    fn desc_id_body(&self) -> String {
        if self.layout_to_desc.is_empty() {
            return "\ndefine internal i64 @ts.desc.id(ptr %bare) alwaysinline memory(read) nounwind willreturn #0 {\nentry:\n  %null = icmp eq ptr %bare, null\n  br i1 %null, label %none, label %read\nread:\n  %id = load i64, ptr %bare\n  ret i64 %id\nnone:\n  ret i64 -1\n}\n".into();
        }
        let n = self.layout_to_desc.len();
        let lookup_tail = if self.closure_inline_lid.is_some() {
            "  %is_clo = icmp eq i64 %did, -2\n  br i1 %is_clo, label %clo, label %ret_did\nclo:\n  %sp = getelementptr inbounds %TsClosure, ptr %bare, i32 0, i32 6\n  %sd = load i32, ptr %sp\n  %sd64 = sext i32 %sd to i64\n  ret i64 %sd64\nret_did:\n  ret i64 %did\n"
        } else {
            "  ret i64 %did\n"
        };
        format!(
            "\ndefine internal i64 @ts.desc.id(ptr %bare) alwaysinline memory(read) nounwind willreturn #0 {{\nentry:\n  %null = icmp eq ptr %bare, null\n  br i1 %null, label %none, label %nonnull\nnonnull:\n  %kp = getelementptr inbounds i8, ptr %bare, i64 -4\n  %kind = load i32, ptr %kp\n  %tag = and i32 %kind, 255\n  %plain = icmp eq i32 %tag, {TS_OBJ_PLAIN}\n  br i1 %plain, label %inline, label %boxed\ninline:\n  %sh = lshr i32 %kind, 8\n  %lid = and i32 %sh, 524287\n  %ok = icmp ult i32 %lid, {n}\n  br i1 %ok, label %lookup, label %none\nlookup:\n  %idx = zext i32 %lid to i64\n  %slot = getelementptr inbounds [{n} x i64], ptr @tsi_layout_to_desc, i64 0, i64 %idx\n  %did = load i64, ptr %slot\n{lookup_tail}boxed:\n  %bid = load i64, ptr %bare\n  ret i64 %bid\nnone:\n  ret i64 -1\n}}\n\ndefine internal ptr @ts.desc.unbox(ptr %bare) alwaysinline memory(read) nounwind willreturn #0 {{\nentry:\n  %null = icmp eq ptr %bare, null\n  br i1 %null, label %ret_null, label %nonnull\nnonnull:\n  %kp = getelementptr inbounds i8, ptr %bare, i64 -4\n  %kind = load i32, ptr %kp\n  %tag = and i32 %kind, 255\n  %plain = icmp eq i32 %tag, {TS_OBJ_PLAIN}\n  br i1 %plain, label %ret_bare, label %boxed\nret_bare:\n  ret ptr %bare\nboxed:\n  %slot = getelementptr inbounds i8, ptr %bare, i64 8\n  %val = load ptr, ptr %slot\n  ret ptr %val\nret_null:\n  ret ptr null\n}}\n"
        )
    }

    fn desc_word_body(&mut self) -> String {
        let desc_types = Arc::clone(&self.desc_types);
        let words: Vec<String> = desc_types
            .iter()
            .map(|t| self.static_string(crate::ty::type_of_name(t)))
            .collect();
        let mut arms = String::new();
        let mut labels = Vec::new();
        for (i, w) in words.iter().enumerate() {
            labels.push(format!("i64 {i}, label %w{i}"));
            let _ = write!(arms, "w{i}:\n  ret ptr {w}\n");
        }
        // Nothing reaches the default: every box was written by a widening
        // that named one of these types. It answers what JavaScript answers
        // for an object rather than trapping, an unreachable arm still having
        // to be well formed.
        let fallback = self.static_string("object");
        format!(
            "\ndefine internal ptr @ts.desc.word(ptr %p) #0 {{\nentry:\n               %z = ptrtoint ptr %p to i64\n               %bare = and i64 %z, -8\n               %at = inttoptr i64 %bare to ptr\n               %id = call i64 @ts.desc.id(ptr %at)\n               switch i64 %id, label %other [ {} ]\n{arms}other:\n  ret ptr {fallback}\n}}\n",
            labels.join(" ")
        )
    }

    /// Whether a tagged value is a described box whose type answers the
    /// question: an instance of a class, or a value `typeof` gives a word to.
    ///
    /// A subclass is one of its base, so the class arms are every boxed type
    /// that derives from the one asked about. That is the same hierarchy an
    /// ordinary `instanceof` reads and it is settled here rather than at run
    /// time. The tag test is inside rather than at the call, because reading
    /// the id word out of a value under another tag would read a string's
    /// length.
    fn desc_is_body(&mut self, ask: &crate::mir::DescAsk, tag: u8) -> String {
        let hit_ids: Vec<i64> = self
            .desc_types
            .iter()
            .enumerate()
            .filter(|(_, t)| self.desc_live(t) && match ask {
                crate::mir::DescAsk::Class(class) => match t {
                    Ty::Class(c) => crate::infer::Infer::derives_from(self.a, c, class),
                    _ => false,
                },
                crate::mir::DescAsk::Builtin(want) => {
                    crate::ty::is_builtin_instance(t, want)
                        || matches!((t, want), (Ty::Shape(x), Ty::Shape(y)) if self.a.same_shape_layout(*x, *y))
                }
                crate::mir::DescAsk::Exact(want) => *t == want,
                crate::mir::DescAsk::ArrayBufferView => matches!(t, Ty::TypedArray(_) | Ty::DataView),
                crate::mir::DescAsk::Word(w) => crate::ty::type_of_name(t) == *w,
            })
            .map(|(i, _)| i as i64)
            .collect();
        let sym = desc_is_symbol(ask, tag);
        if hit_ids.is_empty() {
            return format!(
                "\ndefine internal i1 @{sym}(ptr %p) #0 {{\nentry:\n  ret i1 false\n}}\n"
            );
        }
        let hit_set: rustc_hash::FxHashSet<i64> = hit_ids.iter().copied().collect();
        let boxed_ids: Vec<i64> = hit_ids
            .iter()
            .copied()
            .filter(|id| !self.inline_desc_ids.contains(id))
            .collect();
        let mut plain_lids: Vec<u32> = self
            .layout_to_desc
            .iter()
            .enumerate()
            .filter(|(_, did)| **did >= 0 && hit_set.contains(*did))
            .map(|(lid, _)| lid as u32)
            .collect();
        let fn_hit_ids: Vec<i64> = if self.closure_inline_lid.is_some() {
            hit_ids
                .iter()
                .copied()
                .filter(|&id| matches!(self.desc_types.get(id as usize), Some(Ty::Fn(_))))
                .collect()
        } else {
            Vec::new()
        };
        let mut clo_sig_check: Option<(u32, String, String, bool)> = None;
        if let Some(clid) = self.closure_inline_lid
            && !fn_hit_ids.is_empty()
        {
            if matches!(ask, crate::mir::DescAsk::Word("function")) {
                plain_lids.push(clid);
            } else {
                let (clo_tbl_def, clo_body, clo_needs_yes) = if fn_hit_ids.len() <= 3 {
                    let mut s = String::new();
                    let mut acc = String::new();
                    for (i, &id) in fn_hit_ids.iter().enumerate() {
                        let _ = writeln!(s, "  %cm{i} = icmp eq i32 %csd, {id}");
                        if i == 0 {
                            acc = format!("%cm{i}");
                        } else {
                            let _ = writeln!(s, "  %cmo{i} = or i1 {acc}, %cm{i}");
                            acc = format!("%cmo{i}");
                        }
                    }
                    let _ = writeln!(s, "  ret i1 {acc}");
                    (String::new(), s, false)
                } else if fn_hit_ids.len() >= 8
                    && let Some(max_id) = fn_hit_ids.iter().copied().max()
                    && (64..131072).contains(&max_id)
                {
                    let bytes = (max_id as usize / 8) + 1;
                    let mut tbl = vec![0u8; bytes];
                    for &id in &fn_hit_ids {
                        let u = id as usize;
                        tbl[u >> 3] |= 1u8 << (u & 7);
                    }
                    (
                        format!(
                            "\n@{sym}.clo.tbl = internal unnamed_addr constant [{bytes} x i8] c\"{}\"\n",
                            escape(&tbl)
                        ),
                        format!(
                            "  %cin = icmp ule i32 %csd, {max_id}\n  br i1 %cin, label %clo_lut, label %no\nclo_lut:\n  %cidx = zext i32 %csd to i64\n  %cbyte = lshr i64 %cidx, 3\n  %cbit64 = and i64 %cidx, 7\n  %cbit = trunc i64 %cbit64 to i8\n  %cp = getelementptr inbounds [{bytes} x i8], ptr @{sym}.clo.tbl, i64 0, i64 %cbyte\n  %cb = load i8, ptr %cp\n  %csh2 = lshr i8 %cb, %cbit\n  %cres = trunc i8 %csh2 to i1\n  ret i1 %cres\n"
                        ),
                        false,
                    )
                } else {
                    let arms: Vec<String> =
                        fn_hit_ids.iter().map(|&i| format!("i32 {i}, label %yes")).collect();
                    (
                        String::new(),
                        format!("  switch i32 %csd, label %no [ {} ]\n", arms.join(" ")),
                        true,
                    )
                };
                let blk = format!(
                    "check_clo:\n  %csp = getelementptr inbounds %TsClosure, ptr %at, i32 0, i32 6\n  %csd = load i32, ptr %csp\n{clo_body}"
                );
                clo_sig_check = Some((clid, clo_tbl_def, blk, clo_needs_yes));
            }
        }
        let (box_tbl_def, box_check, box_needs_yes) = if boxed_ids.len() >= 8
            && let Some(max_id) = boxed_ids.iter().copied().max()
            && (64..131072).contains(&max_id)
        {
            let bytes = (max_id as usize / 8) + 1;
            let mut tbl = vec![0u8; bytes];
            for &id in &boxed_ids {
                let u = id as usize;
                tbl[u >> 3] |= 1u8 << (u & 7);
            }
            (
                format!(
                    "\n@{sym}.box.tbl = internal unnamed_addr constant [{bytes} x i8] c\"{}\"\n",
                    escape(&tbl)
                ),
                format!(
                    "  %id = load i64, ptr %at\n  %bin = icmp ule i64 %id, {max_id}\n  br i1 %bin, label %box_lut, label %no\nbox_lut:\n  %bbyte = lshr i64 %id, 3\n  %bbit64 = and i64 %id, 7\n  %bbit = trunc i64 %bbit64 to i8\n  %bp = getelementptr inbounds [{bytes} x i8], ptr @{sym}.box.tbl, i64 0, i64 %bbyte\n  %bb = load i8, ptr %bp\n  %bsh = lshr i8 %bb, %bbit\n  %bres = trunc i8 %bsh to i1\n  ret i1 %bres\n"
                ),
                false,
            )
        } else {
            let boxed_arms: Vec<String> =
                boxed_ids.iter().map(|i| format!("i64 {i}, label %yes")).collect();
            (
                String::new(),
                format!(
                    "  %id = load i64, ptr %at\n  switch i64 %id, label %no [ {} ]\n",
                    boxed_arms.join(" ")
                ),
                !boxed_ids.is_empty(),
            )
        };
        if self.layout_to_desc.is_empty() {
            let yes_blk = if box_needs_yes { "yes:\n  ret i1 true\n" } else { "" };
            return format!(
                "{box_tbl_def}\ndefine internal i1 @{sym}(ptr %p) #0 {{\nentry:\n  %z = ptrtoint ptr %p to i64\n  %tag = and i64 %z, 7\n  %is = icmp eq i64 %tag, {tag}\n  br i1 %is, label %read, label %no\nread:\n  %bare = and i64 %z, -8\n  %at = inttoptr i64 %bare to ptr\n{box_check}{yes_blk}no:\n  ret i1 false\n}}\n"
            );
        }
        let has_plain = !plain_lids.is_empty() || clo_sig_check.is_some();
        let (plain_tbl_def, plain_lut_check, plain_switch_check, plain_needs_yes) =
            if plain_lids.len() >= 8
                && let Some(max_lid) = plain_lids.iter().copied().max()
                && (64..131072).contains(&max_lid)
            {
                let bytes = (max_lid as usize / 8) + 1;
                let mut tbl = vec![0u8; bytes];
                for &lid in &plain_lids {
                    let u = lid as usize;
                    tbl[u >> 3] |= 1u8 << (u & 7);
                }
                let mut tbl_def = format!(
                    "\n@{sym}.plain.tbl = internal unnamed_addr constant [{bytes} x i8] c\"{}\"\n",
                    escape(&tbl)
                );
                let (clo_branch, clo_tail, clo_yes) =
                    if let Some((clid, clo_tbl, clo_blk, cy)) = clo_sig_check {
                        tbl_def.push_str(&clo_tbl);
                        (
                            format!(
                                "  %is_clo = icmp eq i32 %lid, {clid}\n  br i1 %is_clo, label %check_clo, label %plain_range\nplain_range:\n"
                            ),
                            clo_blk,
                            cy,
                        )
                    } else {
                        (String::new(), String::new(), false)
                    };
                (
                    tbl_def,
                    Some(format!(
                        "  %sh = lshr i32 %kind, 8\n  %lid = and i32 %sh, 524287\n{clo_branch}  %pin = icmp ule i32 %lid, {max_lid}\n  br i1 %pin, label %plain_lut, label %no\nplain_lut:\n  %pidx = zext i32 %lid to i64\n  %pbyte = lshr i64 %pidx, 3\n  %pbit64 = and i64 %pidx, 7\n  %pbit = trunc i64 %pbit64 to i8\n  %pp = getelementptr inbounds [{bytes} x i8], ptr @{sym}.plain.tbl, i64 0, i64 %pbyte\n  %pb = load i8, ptr %pp\n  %psh = lshr i8 %pb, %pbit\n  %pres = trunc i8 %psh to i1\n  ret i1 %pres\n{clo_tail}"
                    )),
                    String::new(),
                    clo_yes,
                )
            } else if plain_lids.is_empty() {
                if let Some((clid, clo_tbl, clo_blk, cy)) = clo_sig_check {
                    (
                        clo_tbl,
                        Some(format!(
                            "  %csh = lshr i32 %kind, 8\n  %clid = and i32 %csh, 524287\n  %is_clo = icmp eq i32 %clid, {clid}\n  br i1 %is_clo, label %check_clo, label %no\n{clo_blk}"
                        )),
                        String::new(),
                        cy,
                    )
                } else {
                    (String::new(), None, String::new(), false)
                }
            } else {
                let mut plain_arms: Vec<String> = plain_lids
                    .iter()
                    .map(|&lid| {
                        let kind_key = TS_OBJ_PLAIN | (lid << 8);
                        format!("i32 {kind_key}, label %yes")
                    })
                    .collect();
                let mut tbl_def = String::new();
                let mut clo_tail = String::new();
                let mut needs_yes = !plain_lids.is_empty();
                if let Some((clid, clo_tbl, clo_blk, cy)) = clo_sig_check {
                    let clo_key = TS_OBJ_PLAIN | (clid << 8);
                    plain_arms.push(format!("i32 {clo_key}, label %check_clo"));
                    tbl_def.push_str(&clo_tbl);
                    clo_tail = clo_blk;
                    needs_yes |= cy;
                }
                (
                    tbl_def,
                    None,
                    format!(
                        "  %key = and i32 %kind, 134217727\n  switch i32 %key, label %no [ {} ]\n{clo_tail}",
                        plain_arms.join(" ")
                    ),
                    needs_yes,
                )
            };
        match (!has_plain, boxed_ids.is_empty()) {
            (false, true) => {
                let yes_blk = if plain_needs_yes { "yes:\n  ret i1 true\n" } else { "" };
                let body = if let Some(plain_check) = plain_lut_check {
                    format!(
                        "  %ktag = and i32 %kind, 255\n  %plain = icmp eq i32 %ktag, {TS_OBJ_PLAIN}\n  br i1 %plain, label %check_plain, label %no\ncheck_plain:\n{plain_check}"
                    )
                } else {
                    plain_switch_check
                };
                format!(
                    "{plain_tbl_def}\ndefine internal i1 @{sym}(ptr %p) #0 {{\nentry:\n  %z = ptrtoint ptr %p to i64\n  %tag = and i64 %z, 7\n  %is = icmp eq i64 %tag, {tag}\n  br i1 %is, label %read, label %no\nread:\n  %bare = and i64 %z, -8\n  %nz = icmp ne i64 %bare, 0\n  br i1 %nz, label %hdr, label %no\nhdr:\n  %at = inttoptr i64 %bare to ptr\n  %kp = getelementptr inbounds i8, ptr %at, i64 -4\n  %kind = load i32, ptr %kp\n{body}{yes_blk}no:\n  ret i1 false\n}}\n"
                )
            }
            (true, false) => {
                let yes_blk = if box_needs_yes { "yes:\n  ret i1 true\n" } else { "" };
                format!(
                    "{box_tbl_def}\ndefine internal i1 @{sym}(ptr %p) #0 {{\nentry:\n  %z = ptrtoint ptr %p to i64\n  %tag = and i64 %z, 7\n  %is = icmp eq i64 %tag, {tag}\n  br i1 %is, label %read, label %no\nread:\n  %bare = and i64 %z, -8\n  %nz = icmp ne i64 %bare, 0\n  br i1 %nz, label %hdr, label %no\nhdr:\n  %at = inttoptr i64 %bare to ptr\n  %kp = getelementptr inbounds i8, ptr %at, i64 -4\n  %kind = load i32, ptr %kp\n  %ktag = and i32 %kind, 255\n  %plain = icmp eq i32 %ktag, {TS_OBJ_PLAIN}\n  br i1 %plain, label %no, label %boxed\nboxed:\n{box_check}{yes_blk}no:\n  ret i1 false\n}}\n"
                )
            }
            (false, false) => {
                let yes_blk =
                    if plain_needs_yes || box_needs_yes { "yes:\n  ret i1 true\n" } else { "" };
                let plain_check = plain_lut_check.unwrap_or(plain_switch_check);
                format!(
                    "{plain_tbl_def}{box_tbl_def}\ndefine internal i1 @{sym}(ptr %p) #0 {{\nentry:\n  %z = ptrtoint ptr %p to i64\n  %tag = and i64 %z, 7\n  %is = icmp eq i64 %tag, {tag}\n  br i1 %is, label %read, label %no\nread:\n  %bare = and i64 %z, -8\n  %nz = icmp ne i64 %bare, 0\n  br i1 %nz, label %hdr, label %no\nhdr:\n  %at = inttoptr i64 %bare to ptr\n  %kp = getelementptr inbounds i8, ptr %at, i64 -4\n  %kind = load i32, ptr %kp\n  %ktag = and i32 %kind, 255\n  %plain = icmp eq i32 %ktag, {TS_OBJ_PLAIN}\n  br i1 %plain, label %check_plain, label %boxed\ncheck_plain:\n{plain_check}boxed:\n{box_check}{yes_blk}no:\n  ret i1 false\n}}\n"
                )
            }
            (true, true) => format!(
                "\ndefine internal i1 @{sym}(ptr %p) #0 {{\nentry:\n  ret i1 false\n}}\n"
            ),
        }
    }

    /// Whether a described type's wrapped value is traced AND can lie on a cycle.
    fn desc_ty_can_cycle(&self, ty: &Ty) -> bool {
        if self.cyclic.traced_child(ty).is_none() {
            return false;
        }
        match ty.inner() {
            Ty::Class(c) if crate::own::table::native_base(c).is_none() => {
                self.cyclic.is_candidate(&FieldOwner::Class(c.clone()))
                    || self.a.deferred_targets.contains(c)
            }
            Ty::Shape(i) => {
                self.cyclic.is_candidate(&FieldOwner::Shape(*i))
                    || self.a.widened.get(i).is_some_and(|ws| {
                        ws.iter().any(|w| self.cyclic.is_candidate(&FieldOwner::Shape(*w)))
                    })
            }
            Ty::Tuple(items) => self
                .a
                .tuple_shape
                .get(items.as_slice())
                .is_some_and(|i| self.cyclic.is_candidate(&FieldOwner::Tuple(*i))),
            _ => true,
        }
    }

    /// Releasing a described box: the value it holds goes first, through that
    /// type's own release, and then the sixteen bytes.
    ///
    /// The switch is over the same ids `typeof` reads. A boxed type that is
    /// not counted has no arm, so a program boxing only those is a decrement
    /// and a free.
    fn desc_drop_body(&mut self) -> String {
        let saved = std::mem::take(&mut self.body);
        let saved_tmp = std::mem::replace(&mut self.tmp, 0);
        // Only described types whose wrapped value is traced AND can actually
        // lie on a cycle need buffering into `tsi_desc_maybe_buffer`. Non-cyclic
        // classes, shapes, and tuples (even if traced as non-cyclic members of
        // a union) can never close a cycle through a described box.
        let has_cyclic_desc = self.desc_types.iter().enumerate().any(|(i, ty)| {
            !self.inline_desc_ids.contains(&(i as i64))
                && self.desc_live(ty)
                && self.desc_ty_can_cycle(ty)
        });
        let has_plain = self.has_inline_desc() || self.has_unwrapped_witnesses();
        self.rt_used("ts_free");
        let null = self.t();
        self.line_fmt(format_args!("{null} = icmp eq ptr %p, null"));
        self.line_fmt(format_args!("br i1 {null}, label %done, label %nonnull"));
        self.body.push_str("nonnull:\n");
        if has_plain {
            let kpp = self.t();
            self.line_fmt(format_args!("{kpp} = getelementptr inbounds i8, ptr %p, i64 -4"));
            let kind0 = self.t();
            self.line_fmt(format_args!("{kind0} = load i32, ptr {kpp}"));
            let ktag = self.t();
            self.line_fmt(format_args!("{ktag} = and i32 {kind0}, 255"));
            let is_plain = self.t();
            self.line_fmt(format_args!("{is_plain} = icmp eq i32 {ktag}, {TS_OBJ_PLAIN}"));
            self.line_fmt(format_args!("br i1 {is_plain}, label %plain, label %boxed"));
            self.body.push_str("plain:\n");
            if !self.rc_check {
                let hp = self.t();
                self.line_fmt(format_args!("{hp} = getelementptr inbounds i8, ptr %p, i64 -8"));
                let rc = self.t();
                self.line_fmt(format_args!("{rc} = load i32, ptr {hp}"));
                let pers = self.t();
                self.line_fmt(format_args!("{pers} = icmp eq i32 {rc}, 0"));
                self.line_fmt(format_args!("br i1 {pers}, label %done, label %plain_live, !prof !{MD_COLD}"));
                self.body.push_str("plain_live:\n");
                let many = self.t();
                self.line_fmt(format_args!("{many} = icmp sgt i32 {rc}, 1"));
                self.line_fmt(format_args!("br i1 {many}, label %plain_fast, label %plain_slow, !prof !{MD_WARM}"));
                self.body.push_str("plain_fast:\n");
                let less = self.t();
                self.line_fmt(format_args!("{less} = sub i32 {rc}, 1"));
                self.line_fmt(format_args!("store i32 {less}, ptr {hp}"));
                let watched = self.t();
                self.line_fmt(format_args!("{watched} = and i32 {kind0}, {}", (TS_TRACED | TS_BUFFERED) as i32));
                let needs_cycle = self.t();
                self.line_fmt(format_args!("{needs_cycle} = icmp eq i32 {watched}, {}", TS_TRACED as i32));
                self.line_fmt(format_args!("br i1 {needs_cycle}, label %plain_buf, label %done, !prof !{MD_COLD}"));
                self.body.push_str("plain_buf:\n");
                if let Some(clid) = self.closure_inline_lid {
                    let sh = self.t();
                    self.line_fmt(format_args!("{sh} = lshr i32 {kind0}, 8"));
                    let lid = self.t();
                    self.line_fmt(format_args!("{lid} = and i32 {sh}, 524287"));
                    let is_clo = self.t();
                    self.line_fmt(format_args!("{is_clo} = icmp eq i32 {lid}, {clid}"));
                    self.line_fmt(format_args!(
                        "br i1 {is_clo}, label %plain_buf_clo, label %plain_buf_obj"
                    ));
                    self.body.push_str("plain_buf_clo:\n");
                    self.line("call void @tsi_closure_maybe_buffer(ptr %p)");
                    self.line("br label %done");
                    self.body.push_str("plain_buf_obj:\n");
                }
                self.rt_used("tsi_cycle_candidate");
                self.line_fmt(format_args!("call void @tsi_cycle_candidate(ptr {hp})"));
                self.line("br label %done");
                self.body.push_str("plain_slow:\n");
            }
            self.line("tail call void @tsi_plain_drop(ptr %p)");
            self.line("ret void");
            self.body.push_str("boxed:\n");
        }
        self.line("tail call void @tsi_desc_boxed_drop(ptr %p)");
        self.line("ret void");
        self.body.push_str("done:\n");
        self.line("ret void");
        let drop_body = std::mem::take(&mut self.body);
        self.tmp = 0;

        let last = self.emit_obj_release("%p", true);
        if has_cyclic_desc {
            self.line("%header = getelementptr inbounds i8, ptr %p, i64 -8");
            self.rt_used("tsi_cycle_free");
            self.line_fmt(format_args!("br i1 {last}, label %free, label %alive"));
            self.body.push_str("alive:\n");
            let kp = self.t();
            self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr %header, i64 4"));
            let kind = self.t();
            self.line_fmt(format_args!("{kind} = load i32, ptr {kp}"));
            let watched = self.t();
            self.line_fmt(format_args!(
                "{watched} = and i32 {kind}, {}",
                (TS_TRACED | TS_BUFFERED) as i32
            ));
            let needs_buf = self.t();
            self.line_fmt(format_args!(
                "{needs_buf} = icmp eq i32 {watched}, {}",
                TS_TRACED as i32
            ));
            self.line_fmt(format_args!(
                "br i1 {needs_buf}, label %check_rc, label %done, !prof !{MD_COLD}"
            ));
            self.body.push_str("check_rc:\n");
            let rc = self.t();
            self.line_fmt(format_args!("{rc} = load i32, ptr %header"));
            let counted = self.t();
            self.line_fmt(format_args!("{counted} = icmp sgt i32 {rc}, 0"));
            self.line_fmt(format_args!(
                "br i1 {counted}, label %maybe_buf, label %done, !prof !{MD_WARM}"
            ));
            self.body.push_str("maybe_buf:\n");
            self.line("call void @tsi_desc_maybe_buffer(ptr %p)");
            self.line("br label %done");
        } else {
            self.line_fmt(format_args!("br i1 {last}, label %free, label %done"));
        }
        self.body.push_str("free:\n");
        self.line("call void @ts.desc.let_go(ptr %p)");
        if has_cyclic_desc {
            let kpf = self.t();
            self.line_fmt(format_args!("{kpf} = getelementptr inbounds i8, ptr %p, i64 -4"));
            let kindf = self.t();
            self.line_fmt(format_args!("{kindf} = load i32, ptr {kpf}"));
            let held = self.t();
            self.line_fmt(format_args!("{held} = icmp slt i32 {kindf}, 0"));
            self.line_fmt(format_args!(
                "br i1 {held}, label %buffered, label %unbuffered, !prof !{MD_COLD}"
            ));
            self.body.push_str("buffered:\n");
            self.line("call void @tsi_cycle_free(ptr %header)");
            self.line("br label %done");
            self.body.push_str("unbuffered:\n");
        }
        self.line("call void @ts_free(ptr %p, i64 16)");
        self.line("br label %done");
        self.body.push_str("done:\n");
        self.line("ret void");
        let boxed_body = std::mem::replace(&mut self.body, saved);
        self.tmp = saved_tmp;
        let boxed_drop = format!(
            "\ndefine hidden void @tsi_desc_boxed_drop(ptr %p) noinline #0 {{\nentry:\n{boxed_body}}}\n"
        );
        let drop = format!(
            "\ndefine internal void @ts.desc.drop(ptr %p) #0 {{\nentry:\n{drop_body}}}\n\
             \ndefine hidden void @tsi_desc_drop(ptr %p) #0 {{\nentry:\n  tail call void @ts.desc.drop(ptr %p)\n  ret void\n}}\n"
        );
        let plain_drop = if !has_plain {
            String::new()
        } else {
            self.plain_drop_body()
        };
        drop + &boxed_drop + &plain_drop + &self.desc_let_go_body()
    }

    /// Hidden non-weak runtime hooks for `TS_OBJ_DESC` interface values
    /// (overriding the weak stubs in `runtime/fallback.c`):
    /// - `@tsi_iface_desc_to_unknown(ptr %p) -> ptr`
    /// - `@tsi_iface_desc_is_wrapped(ptr %p) -> i32`
    /// - `@tsi_iface_desc_unwrap(ptr %p, ptr %out) -> i32`
    fn iface_desc_hooks_body(&mut self) -> String {
        let mut out = String::new();
        out.push_str(&self.iface_desc_to_unknown_body());
        out.push_str(&self.iface_desc_is_wrapped_body());
        out.push_str(&self.iface_desc_unwrap_body());
        out
    }

    fn iface_desc_to_unknown_body(&mut self) -> String {
        let Some(slots) = self.a.tagged_slots(&Ty::Unknown) else {
            return "\ndefine hidden ptr @tsi_iface_desc_to_unknown(ptr %p) #0 {\nentry:\n  ret ptr null\n}\n"
                .to_string();
        };
        let str_tag = slots
            .iter()
            .find_map(|(m, s, tag)| (*s == crate::ty::SumSlot::Ptr && *m == Ty::Str).then_some(*tag));
        let arr_tag = slots.iter().find_map(|(m, s, tag)| {
            (*s == crate::ty::SumSlot::Ptr && matches!(m, Ty::Array(_))).then_some(*tag)
        });
        let rec_tag = slots.iter().find_map(|(m, s, tag)| {
            (*s == crate::ty::SumSlot::Ptr && matches!(m, Ty::Dict(_))).then_some(*tag)
        });
        let num_tag = slots
            .iter()
            .find_map(|(_, s, tag)| (*s == crate::ty::SumSlot::Box).then_some(*tag));
        let bool_tag = slots
            .iter()
            .find_map(|(_, s, tag)| (*s == crate::ty::SumSlot::Bool).then_some(*tag));
        let desc_tag = slots
            .iter()
            .find_map(|(_, s, tag)| (*s == crate::ty::SumSlot::Desc).then_some(*tag));

        // Collect live `table.value` adapters for non-plain receivers whose
        // conversion to `unknown` may wrap/flatten (e.g. `Sum`, `Union`,
        // `Array<T != unknown>`, `Dict<T != unknown>`, `Module`).
        let mut value_fn_by_did: HashMap<i64, String> = HashMap::default();
        for table in self.witnesses.values() {
            if !table.unwrapped
                && let Some(v) = &table.value
            {
                let recv = Self::iface_desc_ty(&table.receiver);
                if !matches!(recv, Ty::Iface(_)) {
                    let did = self.desc_id(&recv);
                    if did >= 0 {
                        value_fn_by_did
                            .entry(did)
                            .or_insert_with(|| v.trim_start_matches('@').to_string());
                    }
                }
            }
        }

        let desc_types = Arc::clone(&self.desc_types);
        let inline_desc_ids = Arc::clone(&self.inline_desc_ids);

        let mut cases: Vec<String> = Vec::new();
        let mut used_unk = false;
        let mut used_undef = false;
        let mut used_jsnull = false;
        let mut used_str = false;
        let mut used_arr = false;
        let mut used_rec = false;
        let mut used_num = false;
        let mut used_bool = false;
        let mut vfn_arms: Vec<(i64, String)> = Vec::new();
        let mut may_unwind = false;

        for (idx, ty) in desc_types.iter().enumerate() {
            let did = idx as i64;
            if !self.desc_live(ty) || inline_desc_ids.contains(&did) {
                continue;
            }
            match ty {
                Ty::Unknown | Ty::Any => {
                    used_unk = true;
                    cases.push(format!("i64 {did}, label %ret_unk"));
                }
                Ty::Undef => {
                    used_undef = true;
                    cases.push(format!("i64 {did}, label %ret_undef"));
                }
                Ty::Null => {
                    used_jsnull = true;
                    cases.push(format!("i64 {did}, label %ret_jsnull"));
                }
                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) if str_tag.is_some() => {
                    used_str = true;
                    cases.push(format!("i64 {did}, label %ret_str"));
                }
                Ty::Array(e) if **e == Ty::Unknown && arr_tag.is_some() => {
                    used_arr = true;
                    cases.push(format!("i64 {did}, label %ret_arr"));
                }
                Ty::Dict(v) if **v == Ty::Unknown && rec_tag.is_some() => {
                    used_rec = true;
                    cases.push(format!("i64 {did}, label %ret_rec"));
                }
                Ty::Array(_) | Ty::Dict(_) | Ty::Sum(_) | Ty::Union(_) | Ty::Module(_) => {
                    if let Some(vfn) = value_fn_by_did.get(&did) {
                        if self.unwinding.contains(vfn.as_str()) {
                            may_unwind = true;
                        }
                        cases.push(format!("i64 {did}, label %vfn_{did}"));
                        vfn_arms.push((did, vfn.clone()));
                    } else if matches!(ty, Ty::Array(_)) && arr_tag.is_some() {
                        used_arr = true;
                        cases.push(format!("i64 {did}, label %ret_arr"));
                    } else if matches!(ty, Ty::Dict(_)) && rec_tag.is_some() {
                        used_rec = true;
                        cases.push(format!("i64 {did}, label %ret_rec"));
                    }
                }
                Ty::Num | Ty::NumSet(_) if num_tag.is_some() => {
                    used_num = true;
                    cases.push(format!("i64 {did}, label %ret_num"));
                }
                Ty::Bool | Ty::BoolLit(_) if bool_tag.is_some() => {
                    used_bool = true;
                    cases.push(format!("i64 {did}, label %ret_bool"));
                }
                _ => {}
            }
        }

        let attrs = if may_unwind {
            self.unwind_attr_used = true;
            "#1"
        } else {
            "#0"
        };

        let saved = std::mem::take(&mut self.body);
        let saved_tmp = std::mem::replace(&mut self.tmp, 0);

        if cases.is_empty() {
            self.line("br label %other");
        } else {
            self.line("%did = load i64, ptr %p");
            self.line("%vp = getelementptr inbounds i8, ptr %p, i64 8");
            self.line_fmt(format_args!(
                "switch i64 %did, label %other [ {} ]",
                cases.join(" ")
            ));
        }

        if used_unk {
            let unk_dup = self.tagged_retain(&Ty::Unknown);
            self.body.push_str("ret_unk:\n");
            self.line("%u = load ptr, ptr %vp");
            if let Some(dup) = unk_dup {
                self.line_fmt(format_args!("call void @{dup}(ptr %u)"));
            }
            self.line("ret ptr %u");
        }
        if used_undef {
            self.body.push_str("ret_undef:\n");
            self.line("ret ptr null");
        }
        if used_jsnull {
            self.body.push_str("ret_jsnull:\n");
            self.line_fmt(format_args!("ret ptr {NULL_VALUE}"));
        }
        if used_str {
            let tag = str_tag.unwrap();
            self.rt_used("ts_str_dup");
            self.body.push_str("ret_str:\n");
            self.line("%s = load ptr, ptr %vp");
            self.line("%snull = icmp eq ptr %s, null");
            self.line("br i1 %snull, label %ret_null, label %ret_str_ok");
            self.body.push_str("ret_str_ok:\n");
            self.line("call void @ts_str_dup(ptr %s)");
            self.line("%si = ptrtoint ptr %s to i64");
            self.line_fmt(format_args!("%st = or i64 %si, {tag}"));
            self.line("%sr = inttoptr i64 %st to ptr");
            self.line("ret ptr %sr");
        }
        if used_arr {
            let tag = arr_tag.unwrap();
            self.rt_used("ts_array_dup");
            self.body.push_str("ret_arr:\n");
            self.line("%a = load ptr, ptr %vp");
            self.line("%anull = icmp eq ptr %a, null");
            self.line("br i1 %anull, label %ret_null, label %ret_arr_ok");
            self.body.push_str("ret_arr_ok:\n");
            self.line("call void @ts_array_dup(ptr %a)");
            self.line("%ai = ptrtoint ptr %a to i64");
            self.line_fmt(format_args!("%at = or i64 %ai, {tag}"));
            self.line("%ar = inttoptr i64 %at to ptr");
            self.line("ret ptr %ar");
        }
        if used_rec {
            let tag = rec_tag.unwrap();
            self.rt_used("ts_map_dup");
            self.body.push_str("ret_rec:\n");
            self.line("%m = load ptr, ptr %vp");
            self.line("%mnull = icmp eq ptr %m, null");
            self.line("br i1 %mnull, label %ret_null, label %ret_rec_ok");
            self.body.push_str("ret_rec_ok:\n");
            self.line("call void @ts_map_dup(ptr %m)");
            self.line("%mi = ptrtoint ptr %m to i64");
            self.line_fmt(format_args!("%mt = or i64 %mi, {tag}"));
            self.line("%mr = inttoptr i64 %mt to ptr");
            self.line("ret ptr %mr");
        }
        for (did, vfn) in vfn_arms {
            let _ = writeln!(self.body, "vfn_{did}:");
            self.line_fmt(format_args!("%vv_{did} = load ptr, ptr %vp"));
            self.line_fmt(format_args!("%vr_{did} = call ptr @{vfn}(ptr %vv_{did}, i64 0)"));
            self.line_fmt(format_args!("ret ptr %vr_{did}"));
        }
        if used_num {
            let tag = num_tag.unwrap();
            self.body.push_str("ret_num:\n");
            self.line("%d = load double, ptr %vp");
            let w = self.num_word("%d");
            let nt = self.t();
            let nr = self.t();
            self.line_fmt(format_args!("{nt} = or i64 {w}, {tag}"));
            self.line_fmt(format_args!("{nr} = inttoptr i64 {nt} to ptr"));
            self.line_fmt(format_args!("ret ptr {nr}"));
        }
        if used_bool {
            let tag = bool_tag.unwrap();
            self.body.push_str("ret_bool:\n");
            self.line("%bv = load i64, ptr %vp");
            self.line("%bt = icmp ne i64 %bv, 0");
            self.line_fmt(format_args!("%bp = select i1 %bt, ptr {TRUE_VALUE}, ptr {FALSE_VALUE}"));
            self.line("%bi = ptrtoint ptr %bp to i64");
            self.line_fmt(format_args!("%bo = or i64 %bi, {tag}"));
            self.line("%br = inttoptr i64 %bo to ptr");
            self.line("ret ptr %br");
        }
        if used_str || used_arr || used_rec {
            self.body.push_str("ret_null:\n");
            self.line("ret ptr null");
        }
        self.body.push_str("other:\n");
        if let Some(dt) = desc_tag {
            self.rt_used("ts_obj_dup");
            self.line("call void @ts_obj_dup(ptr %p)");
            self.line("%pi = ptrtoint ptr %p to i64");
            self.line_fmt(format_args!("%pt = or i64 %pi, {dt}"));
            self.line("%pr = inttoptr i64 %pt to ptr");
            self.line("ret ptr %pr");
        } else {
            self.line("ret ptr null");
        }

        let body = std::mem::replace(&mut self.body, saved);
        self.tmp = saved_tmp;
        format!("\ndefine hidden ptr @tsi_iface_desc_to_unknown(ptr %p) {attrs} {{\nentry:\n{body}}}\n")
    }

    fn iface_desc_is_wrapped_body(&self) -> String {
        let cases: Vec<String> = self
            .desc_types
            .iter()
            .enumerate()
            .filter(|(_, ty)| {
                self.desc_live(ty)
                    && matches!(ty, Ty::Unknown | Ty::Any | Ty::Symbol | Ty::UniqueSym(_))
            })
            .map(|(id, _)| format!("i64 {id}, label %yes"))
            .collect();
        if cases.is_empty() {
            return "\ndefine hidden i32 @tsi_iface_desc_is_wrapped(ptr %p) #0 {\nentry:\n  ret i32 0\n}\n"
                .to_string();
        }
        format!(
            "\ndefine hidden i32 @tsi_iface_desc_is_wrapped(ptr %p) #0 {{\n\
             entry:\n  \
             %did = load i64, ptr %p\n  \
             switch i64 %did, label %no [ {} ]\n\
             yes:\n  \
             ret i32 1\n\
             no:\n  \
             ret i32 0\n\
             }}\n",
            cases.join(" ")
        )
    }

    fn iface_desc_unwrap_body(&mut self) -> String {
        let mut cases: Vec<String> = Vec::new();
        let mut has_unk = false;
        let mut has_rec = false;
        let mut has_plain = false;
        for (id, ty) in self.desc_types.iter().enumerate() {
            if !self.desc_live(ty) || self.inline_desc_ids.contains(&(id as i64)) {
                continue;
            }
            match ty {
                Ty::Unknown | Ty::Any | Ty::Iface(_) => {
                    has_unk = true;
                    cases.push(format!("i64 {id}, label %unk"));
                }
                Ty::Dict(_) => {
                    has_rec = true;
                    cases.push(format!("i64 {id}, label %rec"));
                }
                Ty::Class(c) if self.is_non_native_class(c) => {
                    has_plain = true;
                    cases.push(format!("i64 {id}, label %plain_chk"));
                }
                Ty::Shape(_) | Ty::Union(_) => {
                    has_plain = true;
                    cases.push(format!("i64 {id}, label %plain_chk"));
                }
                _ => {}
            }
        }
        if cases.is_empty() {
            return "\ndefine hidden i32 @tsi_iface_desc_unwrap(ptr %p, ptr %out) #0 {\nentry:\n  ret i32 0\n}\n"
                .to_string();
        }
        let mut arms = String::new();
        if has_unk {
            self.rt_used("ts_iface_unwrap");
            arms.push_str(
                "unk:\n  %r = tail call i32 @ts_iface_unwrap(ptr %val, ptr %out)\n  ret i32 %r\n",
            );
        }
        if has_rec {
            arms.push_str("rec:\n  store ptr %val, ptr %out\n  ret i32 2\n");
        }
        if has_plain {
            let _ = write!(
                arms,
                "plain_chk:\n  %kp = getelementptr inbounds i8, ptr %val, i64 -4\n  \
                 %k = load i32, ptr %kp\n  \
                 %tag = and i32 %k, 255\n  \
                 %isp = icmp eq i32 %tag, {TS_OBJ_PLAIN}\n  \
                 br i1 %isp, label %plain_ok, label %no\n\
                 plain_ok:\n  store ptr %val, ptr %out\n  ret i32 1\n"
            );
        }
        format!(
            "\ndefine hidden i32 @tsi_iface_desc_unwrap(ptr %p, ptr %out) #0 {{\n\
             entry:\n  \
             %vp = getelementptr inbounds i8, ptr %p, i64 8\n  \
             %val = load ptr, ptr %vp\n  \
             %z = icmp eq ptr %val, null\n  \
             %jn = icmp eq ptr %val, {NULL_VALUE}\n  \
             %bad = or i1 %z, %jn\n  \
             br i1 %bad, label %no, label %chk\n\
             chk:\n  \
             %did = load i64, ptr %p\n  \
             switch i64 %did, label %no [ {} ]\n\
             {arms}\
             no:\n  \
             ret i32 0\n\
             }}\n",
            cases.join(" ")
        )
    }

    /// Single `void (ptr)` release function symbol for `ty` (matching
    /// `emit_release` under `compact_rc = true`), or `None` when releasing `ty`
    /// is a no-op (e.g. a dead builtin or uncounted type).
    fn release_fn_symbol(&mut self, ty: &Ty) -> Option<String> {
        if self.dead_builtin(ty) {
            return None;
        }
        if drop_is(ty, "ts_closure_drop") && !self.rc_check {
            self.rt_used("ts_closure_drop");
            return Some("@ts_closure_drop".into());
        }
        if drop_is(ty, "ts_iface_drop") && !self.rc_check {
            self.rt_used("ts_iface_drop");
            return Some("@ts_iface_drop".into());
        }
        if (drop_is(ty, "ts_array_drop") || drop_is(ty, "ts_map_drop")) && !self.rc_check {
            let drop = if drop_is(ty, "ts_array_drop") { "ts_array_drop" } else { "ts_map_drop" };
            self.rt_used(drop);
            return Some(format!("@{drop}"));
        }
        if let Some((_, drop)) = crate::own::table::counting_ops(ty) {
            self.rt_used(drop);
            return Some(format!("@{drop}"));
        }
        let owner = self.layout_of(ty)?;
        if let FieldOwner::Class(c) = &owner
            && self.a.classes.get(c).is_some_and(|i| i.polymorphic)
            && crate::infer::Infer::has_descendant(self.a, c)
            && !self.cyclic.is_candidate(&owner)
            && !self.a.deferred_targets.contains(c)
        {
            self.vdrops.insert(c.clone());
            return Some(format!("@ts.vdrop.C.{c}"));
        }
        let sym = self.layout_drop(&owner);
        Some(format!("@{sym}"))
    }

    /// Outlined destructor dispatch for `TS_OBJ_PLAIN` objects dropped through
    /// either `unknown` (`@ts.desc.drop`) or unwrapped `Ty::Iface` (`@ts_iface_drop`).
    ///
    /// Entry contract: `%p` still holds its positive/atomic refcount (NOT yet
    /// decremented); each entry in `@ts.plain.drop.tbl` is a full release
    /// function (`@ts.drop.*`, `@ts.vdrop.*`, or `@ts_closure_drop`) that
    /// performs the decrement, cycle-candidate check, field release, and free.
    fn plain_drop_body(&mut self) -> String {
        let layout_to_desc = Arc::clone(&self.layout_to_desc);
        let desc_types = Arc::clone(&self.desc_types);
        let witnesses = Arc::clone(&self.witnesses);
        let mut by_lid: std::collections::BTreeMap<u32, String> = std::collections::BTreeMap::new();
        for (lid, &did) in layout_to_desc.iter().enumerate() {
            if did == -2 {
                self.rt_used("ts_closure_drop");
                by_lid.insert(lid as u32, "@ts_closure_drop".to_string());
            } else if did >= 0 {
                let ty = &desc_types[did as usize];
                if self.desc_live(ty)
                    && crate::mir::rc_managed(ty)
                    && let Some(sym) = self.release_fn_symbol(ty)
                {
                    by_lid.insert(lid as u32, sym);
                }
            }
        }
        for table in witnesses.values() {
            if !table.unwrapped {
                continue;
            }
            match table.receiver.inner() {
                Ty::Class(base) => {
                    let mut subs = self.descendants(base);
                    if self.live(base) && !subs.iter().any(|s| s == base) {
                        subs.push(base.clone());
                    }
                    for sub in subs {
                        if self.is_non_native_class(&sub)
                            && let Some(lid) = self.layout_id(&FieldOwner::Class(sub.clone()))
                        {
                            let sym = self.layout_drop(&FieldOwner::Class(sub));
                            by_lid.insert(lid, format!("@{sym}"));
                        }
                    }
                }
                Ty::Shape(s) => {
                    for w in self.transitive_widened(*s) {
                        if let Some(lid) = self.layout_id(&FieldOwner::Shape(w)) {
                            let sym = self.layout_drop(&FieldOwner::Shape(w));
                            by_lid.insert(lid, format!("@{sym}"));
                        }
                    }
                }
                _ => {}
            }
        }
        if by_lid.is_empty() {
            return "\ndefine hidden void @tsi_plain_drop(ptr %p) noinline #0 {\nentry:\n  ret void\n}\n"
                .to_string();
        }
        let max_lid = *by_lid.keys().next_back().unwrap() as usize;
        let n = max_lid + 1;
        let mut entries = vec!["ptr null".to_string(); n];
        for (lid, sym) in by_lid {
            entries[lid as usize] = format!("ptr {sym}");
        }
        let elems = entries.join(", ");
        format!(
            "\n@ts.plain.drop.tbl = internal unnamed_addr constant [{n} x ptr] [{elems}]\n\
             define hidden void @tsi_plain_drop(ptr %p) noinline #0 {{\n\
             entry:\n  \
             %kp = getelementptr inbounds i8, ptr %p, i64 -4\n  \
             %kind = load i32, ptr %kp\n  \
             %sh = lshr i32 %kind, 8\n  \
             %lid = and i32 %sh, 524287\n  \
             %ok = icmp ult i32 %lid, {n}\n  \
             br i1 %ok, label %lookup, label %done\n\
             lookup:\n  \
             %idx = zext i32 %lid to i64\n  \
             %slot = getelementptr inbounds [{n} x ptr], ptr @ts.plain.drop.tbl, i64 0, i64 %idx\n  \
             %fn = load ptr, ptr %slot\n  \
             %has = icmp ne ptr %fn, null\n  \
             br i1 %has, label %call, label %done\n\
             call:\n  \
             tail call void %fn(ptr %p)\n  \
             ret void\n\
             done:\n  \
             ret void\n\
             }}\n"
        )
    }

    /// Structured-clone dispatch for unwrapped `TS_OBJ_PLAIN` interface values
    /// reached via `ts_clone_iface`.
    fn plain_clone_body(&mut self) -> String {
        let witnesses = Arc::clone(&self.witnesses);
        let mut by_lid: std::collections::BTreeMap<u32, String> = std::collections::BTreeMap::new();
        for table in witnesses.values() {
            if !table.unwrapped {
                continue;
            }
            match table.receiver.inner() {
                Ty::Class(base) => {
                    let mut subs = self.descendants(base);
                    if self.live(base) && !subs.iter().any(|s| s == base) {
                        subs.push(base.clone());
                    }
                    for sub in subs {
                        let ty = Ty::Class(sub.clone());
                        if self.is_non_native_class(&sub)
                            && crate::infer::crossable(self.a, &ty).is_ok()
                            && let Some(lid) = self.layout_id(&FieldOwner::Class(sub))
                        {
                            let sym = self.clone_symbol(&ty);
                            self.clone_roots.push(ty.clone());
                            self.unknown_roots.push(ty);
                            by_lid.insert(lid, sym);
                        }
                    }
                }
                Ty::Shape(s) => {
                    for w in self.transitive_widened(*s) {
                        let ty = Ty::Shape(w);
                        if crate::infer::crossable(self.a, &ty).is_ok()
                            && let Some(lid) = self.layout_id(&FieldOwner::Shape(w))
                        {
                            let sym = self.clone_symbol(&ty);
                            self.clone_roots.push(ty.clone());
                            self.unknown_roots.push(ty);
                            by_lid.insert(lid, sym);
                        }
                    }
                }
                _ => {}
            }
        }
        if by_lid.is_empty() {
            return String::new();
        }
        let max_lid = *by_lid.keys().next_back().unwrap() as usize;
        let n = max_lid + 1;
        let mut entries = vec!["ptr null".to_string(); n];
        for (lid, sym) in by_lid {
            entries[lid as usize] = format!("ptr {sym}");
        }
        let elems = entries.join(", ");
        format!(
            "\n@ts.plain.clone.tbl = internal unnamed_addr constant [{n} x ptr] [{elems}]\n\
             define hidden ptr @tsi_plain_clone(ptr %p, ptr %memo) #0 {{\n\
             entry:\n  \
             %kp = getelementptr inbounds i8, ptr %p, i64 -4\n  \
             %kind = load i32, ptr %kp\n  \
             %sh = lshr i32 %kind, 8\n  \
             %lid = and i32 %sh, 524287\n  \
             %ok = icmp ult i32 %lid, {n}\n  \
             br i1 %ok, label %lookup, label %miss\n\
             lookup:\n  \
             %idx = zext i32 %lid to i64\n  \
             %slot = getelementptr inbounds [{n} x ptr], ptr @ts.plain.clone.tbl, i64 0, i64 %idx\n  \
             %fn = load ptr, ptr %slot\n  \
             %has = icmp ne ptr %fn, null\n  \
             br i1 %has, label %call, label %miss\n\
             call:\n  \
             %r = tail call ptr %fn(ptr %p, ptr %memo)\n  \
             ret ptr %r\n\
             miss:\n  \
             ret ptr null\n\
             }}\n"
        )
    }

    /// What a described box holds, let go: the release its id names. The
    /// box's own drop runs it where the count reaches zero, and a box in the
    /// frame, which has no count, where its owner dies.
    fn desc_let_go_body(&mut self) -> String {
        let desc_types = Arc::clone(&self.desc_types);
        let inline_desc_ids = Arc::clone(&self.inline_desc_ids);
        let mut entries: Vec<String> = desc_types
            .iter()
            .enumerate()
            .map(|(i, t)| {
                if !inline_desc_ids.contains(&(i as i64))
                    && self.desc_live(t)
                    && crate::mir::rc_managed(t)
                    && let Some(sym) = self.release_fn_symbol(t)
                {
                    return format!("ptr {sym}");
                }
                "ptr null".to_string()
            })
            .collect();
        while entries.last().is_some_and(|e| e == "ptr null") {
            entries.pop();
        }
        let plain_branch = if self.has_inline_desc() || self.has_unwrapped_witnesses() {
            format!(
                "  %kp = getelementptr inbounds i8, ptr %p, i64 -4\n  \
                 %kind = load i32, ptr %kp\n  \
                 %ktag = and i32 %kind, 255\n  \
                 %is_plain = icmp eq i32 %ktag, {TS_OBJ_PLAIN}\n  \
                 br i1 %is_plain, label %plain, label %boxed\n\
                 plain:\n  \
                 tail call void @ts.desc.drop(ptr %p)\n  \
                 ret void\n\
                 boxed:\n"
            )
        } else {
            String::new()
        };
        let (tbl_def, boxed_body) = if entries.is_empty() {
            (String::new(), "  br label %done\n".to_string())
        } else {
            let n = entries.len();
            let elems = entries.join(", ");
            (
                format!("\n@ts.desc.let_go.tbl = internal unnamed_addr constant [{n} x ptr] [{elems}]\n"),
                format!(
                    "  %id = load i64, ptr %p\n  \
                     %ok = icmp ult i64 %id, {n}\n  \
                     br i1 %ok, label %lookup, label %done\n\
                     lookup:\n  \
                     %fslot = getelementptr inbounds [{n} x ptr], ptr @ts.desc.let_go.tbl, i64 0, i64 %id\n  \
                     %fn = load ptr, ptr %fslot\n  \
                     %has = icmp ne ptr %fn, null\n  \
                     br i1 %has, label %call, label %done\n\
                     call:\n  \
                     %vslot = getelementptr inbounds i8, ptr %p, i64 8\n  \
                     %v = load ptr, ptr %vslot\n  \
                     tail call void %fn(ptr %v)\n  \
                     ret void\n"
                ),
            )
        };
        format!(
            "{tbl_def}\ndefine internal void @ts.desc.let_go(ptr %p) #0 {{\n\
             entry:\n  \
             %null = icmp eq ptr %p, null\n  \
             br i1 %null, label %done, label %nonnull\n\
             nonnull:\n\
             {plain_branch}\
             {boxed_body}\
             done:\n  \
             ret void\n\
             }}\n"
        )
    }

    /// `CancellationError`'s layout, when the program can reach one.
    fn cancel_layout(&mut self) -> Option<(u64, u64, String, String)> {
        let info = self.a.classes.get("CancellationError").cloned()?;
        let owner = FieldOwner::Class("CancellationError".into());
        let off = self.class_offsets(&info)[self.field_bias(&owner) as usize];
        let vt = if info.polymorphic { "@vt.CancellationError".to_string() } else { "null".into() };
        let ops = self.elem_ops_symbol(&Ty::Class("CancellationError".into()));
        Some((off, self.class_size("CancellationError"), vt, ops))
    }

    /// The layout a counted value of this type has, when the compiler is the
    /// one that laid it out.
    fn layout_of(&self, ty: &Ty) -> Option<FieldOwner> {
        match ty.inner() {
            Ty::Class(c) => Some(FieldOwner::Class(c.clone())),
            Ty::Shape(i) => Some(FieldOwner::Shape(*i)),
            Ty::Union(u) => Some(FieldOwner::Union(*u)),
            Ty::Sum(u) => Some(FieldOwner::Sum(*u)),
            Ty::Unknown => Some(FieldOwner::Unknown),
            Ty::Tuple(items) => {
                self.a.tuple_shape.get(items.as_slice()).copied().map(FieldOwner::Tuple)
            }
            _ => None,
        }
    }

    /// Byte offset of field `index` within `owner` (matching `%C.*`, `%S.*`, `%T.*`, `%Env.*`).
    fn field_byte_offset(&self, owner: &FieldOwner, index: u32) -> Option<u64> {
        let t = self.a.target;
        match owner {
            FieldOwner::Class(c) => {
                let info = self.a.classes.get(c)?;
                let slot = self.struct_slot(owner, index) as usize;
                self.class_offsets(info).get(slot).copied()
            }
            FieldOwner::Shape(i) => {
                let sh = self.a.shapes.get(*i as usize)?;
                let mut lls: Vec<(u64, u64)> =
                    sh.fields.iter().map(|f| ll_layout(f.ty.ll_held(f.repr), t)).collect();
                let words = crate::infer::shape_presence_words(self.a, *i);
                if words > 0 {
                    lls.extend(std::iter::repeat_n(ll_layout("i32", t), words as usize));
                }
                if crate::infer::shape_rest_slot(self.a, *i).is_some() {
                    lls.push(ll_layout("ptr", t));
                }
                struct_layout(lls).0.get(index as usize).copied()
            }
            FieldOwner::Tuple(i) => {
                let sh = self.a.shapes.get(*i as usize)?;
                let lls = sh
                    .fields
                    .iter()
                    .map(|f| ll_layout(f.ty.ll_held(f.repr), t))
                    .chain(std::iter::once(ll_layout("i64", t)));
                struct_layout(lls).0.get(index as usize).copied()
            }
            FieldOwner::Env(i) => {
                let fs = self.envs.get(*i as usize)?;
                struct_layout(fs.iter().map(|f| ll_layout(f.ll, t))).0.get(index as usize).copied()
            }
            FieldOwner::Cell(_) => Some(0),
            _ => None,
        }
    }

    /// Canonical non-recursive signature of releasing a single field `(ty, cell)` under `compact_rc`.
    fn release_sig(&self, ty: &Ty, cell: bool) -> Option<String> {
        if cell {
            return if self.cyclic.of(&FieldOwner::Cell(ty.clone())).is_some() {
                Some(format!("tcell:{}", sanitise_ty(&format!("{ty}"))))
            } else if crate::own::table::runtime_counts(ty) {
                Some(format!("cell:{}", sanitise_ty(&format!("{ty}"))))
            } else {
                Some("cell:plain".to_string())
            };
        }
        if self.dead_builtin(ty) {
            return None;
        }
        if drop_is(ty, "ts_closure_drop") && !self.rc_check {
            return Some("rt:ts_closure_drop".to_string());
        }
        if let Some((_, drop)) = crate::own::table::counting_ops(ty) {
            return Some(format!("rt:{drop}"));
        }
        let owner = self.layout_of(ty)?;
        if let FieldOwner::Class(c) = &owner
            && self.a.classes.get(c).is_some_and(|i| i.polymorphic)
            && crate::infer::Infer::has_descendant(self.a, c)
            && !self.cyclic.is_candidate(&owner)
            && !self.a.deferred_targets.contains(c)
        {
            return Some(format!("vdrop:{c}"));
        }
        Some(format!("drop:{}", drop_symbol(&self.representative(&owner))))
    }

    fn is_rest_slot(&self, owner: &FieldOwner, index: u32) -> bool {
        match owner {
            FieldOwner::Class(c) => crate::infer::class_rest_slot(self.a, c) == Some(index),
            FieldOwner::Shape(i) => crate::infer::shape_rest_slot(self.a, *i) == Some(index),
            _ => false,
        }
    }

    /// Canonical structural key for a `ts.drop.*` helper when it needs no
    /// vtable, deferred, or widened-shape dispatch.
    fn drop_dedup_key(&self, owner: &FieldOwner) -> Option<DropDedupKey> {
        match owner {
            FieldOwner::Class(c) => {
                if crate::infer::Infer::has_descendant(self.a, c)
                    || self.a.deferred_targets.contains(c)
                    || crate::infer::Infer::native_of(self.a, c).is_some()
                {
                    return None;
                }
            }
            FieldOwner::Shape(i) => {
                if self
                    .a
                    .widened
                    .get(i)
                    .is_some_and(|ws| ws.iter().any(|w| w != i && self.shape_live(*w)))
                {
                    return None;
                }
            }
            FieldOwner::Tuple(_) | FieldOwner::Env(_) => {}
            _ => return None,
        }
        let (fields, size) = self.layout_fields(owner);
        let mut sigs = Vec::with_capacity(fields.len());
        for (idx, ty, cell) in fields {
            let off = self.field_byte_offset(owner, idx)?;
            if let Some(mut sig) = self.release_sig(&ty, cell) {
                if !cell && self.is_rest_slot(owner, idx) {
                    sig.push_str(":rest");
                }
                sigs.push((off, sig));
            }
        }
        Some((size, self.cyclic.is_candidate(owner), sigs))
    }

    /// Canonical structural key for a `ts.fin.*` / `ts.rfin.*` helper.
    fn fin_dedup_key(&self, owner: &FieldOwner, in_region: bool) -> Option<FinDedupKey> {
        if !matches!(owner, FieldOwner::Class(_) | FieldOwner::Shape(_) | FieldOwner::Tuple(_) | FieldOwner::Env(_)) {
            return None;
        }
        let (fields, size) = self.layout_fields(owner);
        let mut sigs = Vec::with_capacity(fields.len());
        for (idx, ty, cell) in fields {
            let off = self.field_byte_offset(owner, idx)?;
            if let Some(mut sig) = self.release_sig(&ty, cell) {
                if !cell && self.is_rest_slot(owner, idx) {
                    sig.push_str(":rest");
                }
                sigs.push((off, sig));
            }
        }
        Some((in_region, size, sigs))
    }

    /// The symbol for a layout's release, recorded so the body is written.
    fn layout_drop(&mut self, owner: &FieldOwner) -> String {
        let owner = self.representative(owner);
        if let Some(key) = self.drop_dedup_key(&owner) {
            if let Some((existing, canon)) = self.drop_dedup.get(&key) {
                let sym = existing.clone();
                let canon = canon.clone();
                self.drops.entry(sym.clone()).or_insert(canon);
                return sym;
            }
            let sym = drop_symbol(&owner);
            if !self.parallel_worker {
                Arc::make_mut(&mut self.drop_dedup).insert(key, (sym.clone(), owner.clone()));
            }
            self.drops.insert(sym.clone(), owner);
            return sym;
        }
        let sym = drop_symbol(&owner);
        self.drops.insert(sym.clone(), owner);
        sym
    }

    /// The layout an owner is emitted as: an environment's representative,
    /// and every other owner itself.
    fn representative(&self, owner: &FieldOwner) -> FieldOwner {
        match owner {
            FieldOwner::Env(i) => FieldOwner::Env(self.env_representative.get(*i as usize).copied().unwrap_or(*i)),
            other => other.clone(),
        }
    }

    /// The finaliser a region member of this layout registers, where the
    /// layout has a counted field: what the fields hold, released, and the
    /// block left to the region.
    fn region_finalize(&mut self, owner: &FieldOwner) -> Option<String> {
        let owner = self.representative(owner);
        if self.layout_fields(&owner).0.is_empty() {
            return None;
        }
        if let Some(key) = self.fin_dedup_key(&owner, true) {
            if let Some((existing, canon)) = self.fin_dedup.get(&key) {
                let sym = existing.clone();
                let canon = canon.clone();
                self.finalizes.entry(sym.clone()).or_insert(canon);
                return Some(sym);
            }
            let sym = finalize_symbol(&owner).replacen("ts.fin.", "ts.rfin.", 1);
            if !self.parallel_worker {
                Arc::make_mut(&mut self.fin_dedup).insert(key, (sym.clone(), owner.clone()));
            }
            self.finalizes.insert(sym.clone(), owner);
            return Some(sym);
        }
        let sym = finalize_symbol(&owner).replacen("ts.fin.", "ts.rfin.", 1);
        self.finalizes.insert(sym.clone(), owner);
        Some(sym)
    }

    /// Allocate `size` bytes for a value of `owner` in the region this
    /// assignment's destination names, and register its finaliser.
    fn region_alloc(&mut self, region: &str, size: u64, owner: &FieldOwner) -> String {
        self.rt_used("ts_region_alloc");
        let obj = self.t();
        self.line_fmt(format_args!("{obj} = call ptr @ts_region_alloc(ptr {region}, i64 {size})"));
        if !self.region_closed
            && let Some(fin) = self.region_finalize(owner)
        {
            self.rt_used("ts_region_adopt");
            self.line_fmt(format_args!("call void @ts_region_adopt(ptr {region}, ptr {obj}, ptr @{fin})"));
        }
        obj
    }

    /// The symbol for a layout's finaliser, which is its release with the
    /// count already known to have reached zero.
    fn layout_finalize(&mut self, owner: &FieldOwner) -> String {
        let owner = self.representative(owner);
        if let Some(key) = self.fin_dedup_key(&owner, false) {
            if let Some((existing, canon)) = self.fin_dedup.get(&key) {
                let sym = existing.clone();
                let canon = canon.clone();
                self.finalizes.entry(sym.clone()).or_insert(canon);
                return sym;
            }
            let sym = finalize_symbol(&owner);
            if !self.parallel_worker {
                Arc::make_mut(&mut self.fin_dedup).insert(key, (sym.clone(), owner.clone()));
            }
            self.finalizes.insert(sym.clone(), owner);
            return sym;
        }
        let sym = finalize_symbol(&owner);
        self.finalizes.insert(sym.clone(), owner);
        sym
    }

    /// Release every counted field and hand the block back, without touching
    /// the count.
    ///
    /// Only a class in a hierarchy has one, and only because its release is
    /// the one thing here that cannot be settled statically. The decrement is
    /// the same instruction whichever class this turns out to be, so it is
    /// emitted at the release site; what is left for the vtable is the part
    /// that genuinely differs, and it runs once per object rather than once
    /// per reference.
    fn layout_finalize_body(&mut self, sym: &str, owner: &FieldOwner) -> String {
        // A region member's finaliser releases what its fields hold and
        // leaves the block, which goes with the region.
        let in_region = sym.starts_with("ts.rfin.");
        let (fields, size) = self.layout_fields(owner);
        let saved = std::mem::take(&mut self.body);
        let saved_tmp = std::mem::replace(&mut self.tmp, 0);
        let prev_compact = std::mem::replace(&mut self.compact_rc, true);

        for (i, ty, cell) in fields {
            let fp = self.field_ptr("%p", i, owner);
            let v = self.t();
            self.line_fmt(format_args!("{v} = load ptr, ptr {fp}"));
            if cell {
                self.emit_cell_release(&v, &ty);
            } else if self.is_rest_slot(owner, i) {
                let n = self.tmp;
                let (drop_rest, skip_rest) = (format!("dr{n}"), format!("sr{n}"));
                let has = self.t();
                self.line_fmt(format_args!("{has} = icmp ne ptr {v}, null"));
                self.line_fmt(format_args!(
                    "br i1 {has}, label %{drop_rest}, label %{skip_rest}, !prof !{MD_COLD}"
                ));
                let _ = writeln!(self.body, "{drop_rest}:");
                self.emit_release(&v, &ty);
                self.line_fmt(format_args!("br label %{skip_rest}"));
                let _ = writeln!(self.body, "{skip_rest}:");
            } else if drop_is(&ty, "ts_iface_drop") && !self.rc_check {
                self.emit_iface_release(&v, None);
            } else {
                self.emit_release(&v, &ty);
            }
        }
        if !in_region {
            self.rt_used("ts_free");
            self.line_fmt(format_args!("call void @ts_free(ptr %p, i64 {size})"));
        }
        self.line("ret void");

        let body = std::mem::replace(&mut self.body, saved);
        self.tmp = saved_tmp;
        self.compact_rc = prev_compact;
        format!("\ndefine internal void @{sym}(ptr %p) optsize minsize #0 {{\nentry:\n{body}}}\n")
    }

    /// Release every counted field, then hand the block back.
    ///
    /// The compiler knows the layout, so this is specialised rather than a
    /// descriptor the runtime walks: it inlines, and a layout with no counted
    /// field costs one decrement and a free.
    fn layout_drop_body(&mut self, owner: &FieldOwner) -> String {
        if let FieldOwner::Union(u) = owner {
            return self.union_drop_body(*u);
        }
        if matches!(owner, FieldOwner::Sum(_) | FieldOwner::Unknown) {
            return self.sum_drop_body(owner);
        }
        let sym = drop_symbol(owner);
        let (fields, size) = self.layout_fields(owner);
        // The wider layouts a slot of this one may be holding, each with its
        // own release: the relation put them there by the prefix rule, and
        // releasing one as this layout would free the wrong size and leave
        // the fields past the prefix undropped.
        let wider_ids: Vec<u32> = match owner {
            FieldOwner::Shape(i) => self
                .a
                .widened
                .get(i)
                .map(|v| &**v)
                .unwrap_or(&[])
                .iter()
                .copied()
                .filter(|w| w != i && self.shape_live(*w))
                .collect(),
            _ => Vec::new(),
        };
        let mut seen_lids: HashSet<u32> = HashSet::default();
        let wider: Vec<(u32, u32, String)> = wider_ids
            .into_iter()
            .filter_map(|w| {
                let lid = self.layout_id(&FieldOwner::Shape(w))?;
                seen_lids.insert(lid).then(|| (w, lid, self.layout_drop(&FieldOwner::Shape(w))))
            })
            .collect();
        let saved = std::mem::take(&mut self.body);
        let saved_tmp = std::mem::replace(&mut self.tmp, 0);

        self.rt_used("ts_free");
        if !wider.is_empty() {
            // Which layout this is, from the number every one of them wrote
            // into the header at allocation. A null pointer has no header;
            // the `null` singleton and a stack object read as this layout
            // and are persistent, so the release below does nothing to them.
            // Bits 8 to 26 are the number, and `TS_ID_MASK` in
            // `runtime/rt.h` is what takes the collector's marks off it.
            let null = self.t();
            self.line_fmt(format_args!("{null} = icmp eq ptr %p, null"));
            self.line_fmt(format_args!("br i1 {null}, label %done, label %which"));
            self.body.push_str("which:\n");
            let kp = self.t();
            self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr %p, i64 -4"));
            let kind = self.t();
            self.line_fmt(format_args!("{kind} = load i32, ptr {kp}"));
            let shifted = self.t();
            self.line_fmt(format_args!("{shifted} = lshr i32 {kind}, 8"));
            let tag = self.t();
            self.line_fmt(format_args!("{tag} = and i32 {shifted}, 524287"));
            let arms: Vec<String> = wider.iter().map(|(w, lid, _)| format!("i32 {lid}, label %w{w}")).collect();
            self.line_fmt(format_args!("switch i32 {tag}, label %own [ {} ]", arms.join(" ")));
            for (w, _, d) in &wider {
                let _ = writeln!(self.body, "w{w}:");
                self.line_fmt(format_args!("call void @{d}(ptr %p)"));
                self.line("br label %done");
            }
            self.body.push_str("own:\n");
        }
        // A class a deferred downcast is typed as may be holding its base, or
        // a sibling: `const t = declared() as Iface` is a `Type` until a read
        // asks, and released as an `Iface` it was freed as the bigger block.
        // An object whose vtable is not this class's is released by the
        // exact release in slot zero of its own.
        if let FieldOwner::Class(c) = owner
            && self.a.deferred_targets.contains(c)
            && self.a.classes.get(c).is_some_and(|i| i.polymorphic)
        {
            let null = self.t();
            self.line_fmt(format_args!("{null} = icmp eq ptr %p, null"));
            self.line_fmt(format_args!("br i1 {null}, label %done, label %counted"));
            // The `null` singleton and a frame's object read as persistent and
            // carry no vtable worth the name, so the count is asked first.
            self.body.push_str("counted:\n");
            let h = self.t();
            self.line_fmt(format_args!("{h} = getelementptr inbounds i8, ptr %p, i64 -{TS_HDR}"));
            let rc = self.t();
            self.line_fmt(format_args!("{rc} = load atomic i32, ptr {h} monotonic, align 4"));
            let persistent = self.t();
            self.line_fmt(format_args!("{persistent} = icmp eq i32 {rc}, 0"));
            self.line_fmt(format_args!("br i1 {persistent}, label %done, label %asserted"));
            self.body.push_str("asserted:\n");
            let vp = self.t();
            self.line_fmt(format_args!("{vp} = getelementptr inbounds %C.{c}, ptr %p, i32 0, i32 0"));
            let vt = self.t();
            self.line_fmt(format_args!("{vt} = load ptr, ptr {vp}"));
            let own = self.t();
            if self.live(c) {
                self.line_fmt(format_args!("{own} = icmp eq ptr {vt}, @vt.{c}"));
            } else {
                self.line_fmt(format_args!("{own} = icmp eq ptr {vt}, null"));
            }
            self.line_fmt(format_args!("br i1 {own}, label %as_self, label %as_other"));
            self.body.push_str("as_other:\n");
            let f = self.t();
            self.line_fmt(format_args!("{f} = load ptr, ptr {vt}"));
            self.line_fmt(format_args!("call void {f}(ptr %p)"));
            self.line("br label %done");
            self.body.push_str("as_self:\n");
        }
        // A class the collector watches is released here whatever it was typed
        // as, and what it was typed as may be a base: `catch (e) { if (e
        // instanceof Error) ... }` holds a `Mine extends Error` as an `Error`,
        // and releasing it as one let go of `Error`'s fields and left the
        // subclass's own behind, 296 bytes a turn. Which class it is is its
        // vtable, as it is for the release that is not watched.
        if let FieldOwner::Class(c) = owner
            && self.cyclic.is_candidate(owner)
            && self.a.classes.get(c).is_some_and(|i| i.polymorphic)
            && crate::infer::Infer::has_descendant(self.a, c)
        {
            let derived: Vec<(String, String)> = self
                .descendants(c)
                .into_iter()
                .filter(|d| d != c)
                .map(|d| { let drop = self.layout_drop(&FieldOwner::Class(d.clone())); (d, drop) })
                .collect();
            let null = self.t();
            self.line_fmt(format_args!("{null} = icmp eq ptr %p, null"));
            self.line_fmt(format_args!("br i1 {null}, label %done, label %exact"));
            self.body.push_str("exact:\n");
            // A persistent block has nothing to release and may not be an
            // instance at all: `null` in a slot typed `Error | null` is the
            // null block, whose first word is not a vtable.
            let h = self.t();
            self.line_fmt(format_args!("{h} = getelementptr inbounds i8, ptr %p, i64 -{TS_HDR}"));
            let rc = self.t();
            self.line_fmt(format_args!("{rc} = load i32, ptr {h}"));
            let persistent = self.t();
            self.line_fmt(format_args!("{persistent} = icmp eq i32 {rc}, 0"));
            self.line_fmt(format_args!("br i1 {persistent}, label %done, label %dispatch"));
            self.body.push_str("dispatch:\n");
            let vp = self.t();
            self.line_fmt(format_args!("{vp} = getelementptr inbounds %C.{c}, ptr %p, i32 0, i32 0"));
            let vt = self.t();
            self.line_fmt(format_args!("{vt} = load ptr, ptr {vp}"));
            if derived.len() <= 3 {
                for (i, (d, drop)) in derived.iter().enumerate() {
                    let eq = self.t();
                    self.line_fmt(format_args!("{eq} = icmp eq ptr {vt}, @vt.{d}"));
                    self.line_fmt(format_args!("br i1 {eq}, label %is{i}, label %not{i}"));
                    let _ = writeln!(self.body, "is{i}:");
                    self.line_fmt(format_args!("call void @{drop}(ptr %p)"));
                    self.line("br label %done");
                    let _ = writeln!(self.body, "not{i}:");
                }
            } else {
                // More than a few, and the class's own release is slot zero
                // of its vtable: one load and an indirect call. Naming each
                // one in turn was a compare per subclass on every release,
                // and a syntax tree's base has hundreds of them, which made
                // this one function a fifth of a compiled checker's time.
                // The class's own release finds its own vtable and goes on
                // below, so the call cannot come back here.
                // A class nothing makes has no vtable of its own to compare.
                let own = self.t();
                if self.live(c) {
                    self.line_fmt(format_args!("{own} = icmp eq ptr {vt}, @vt.{c}"));
                } else {
                    self.line_fmt(format_args!("{own} = icmp eq ptr {vt}, null"));
                }
                self.line("br i1 {o}, label %self, label %other".replace("{o}", &own));
                self.body.push_str("other:\n");
                let f = self.t();
                self.line_fmt(format_args!("{f} = load ptr, ptr {vt}"));
                self.line_fmt(format_args!("call void {f}(ptr %p)"));
                self.line("br label %done");
                self.body.push_str("self:\n");
            }
        }
        let last = self.emit_obj_release("%p", false);
        // A release that did not reach zero is the only way a value whose
        // layout can reach itself becomes garbage, so that is where the
        // collector is offered one. Only the layouts `src/cycle.rs` named as
        // candidates have this arm at all; every other release is what it was.
        let keep = if self.cyclic.is_candidate(owner) { "keep" } else { "done" };
        self.line_fmt(format_args!("br i1 {last}, label %free, label %{keep}"));
        if keep == "keep" {
            self.body.push_str("keep:\n");
            let null = self.t();
            self.line_fmt(format_args!("{null} = icmp eq ptr %p, null"));
            self.line("br i1 {n}, label %done, label %live".replace("{n}", &null));
            self.body.push_str("live:\n");
            let h = self.t();
            self.line_fmt(format_args!("{h} = getelementptr inbounds i8, ptr %p, i64 -{TS_HDR}"));
            // Already a candidate, or a count no buffer takes: both read off
            // the header here, the sign bit of the kind word being the
            // buffered flag. Most releases of a node in a tree are of one
            // already waiting, and each was a call doing only this test.
            let kp = self.t();
            self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {h}, i64 4"));
            let kind = self.t();
            self.line_fmt(format_args!("{kind} = load i32, ptr {kp}"));
            let watched = self.t();
            self.line_fmt(format_args!("{watched} = and i32 {kind}, {}", (TS_TRACED | TS_BUFFERED) as i32));
            let needs_cycle = self.t();
            self.line_fmt(format_args!("{needs_cycle} = icmp eq i32 {watched}, {}", TS_TRACED as i32));
            let rc = self.t();
            self.line_fmt(format_args!("{rc} = load i32, ptr {h}"));
            let counted = self.t();
            self.line_fmt(format_args!("{counted} = icmp sgt i32 {rc}, 0"));
            let offer = self.t();
            self.line_fmt(format_args!("{offer} = and i1 {counted}, {needs_cycle}"));
            self.line_fmt(format_args!("br i1 {offer}, label %offer, label %done, !prof !{MD_COLD}"));
            self.body.push_str("offer:\n");
            self.line_fmt(format_args!("call void @tsi_cycle_candidate(ptr {h})"));
            self.line("br label %done");
        }
        self.body.push_str("free:\n");
        let field_count = fields.len();
        let prev_compact = std::mem::replace(&mut self.compact_rc, true);
        for (i, ty, cell) in fields {
            let fp = self.field_ptr("%p", i, owner);
            let v = self.t();
            self.line_fmt(format_args!("{v} = load ptr, ptr {fp}"));
            if cell {
                self.emit_cell_release(&v, &ty);
            } else if self.is_rest_slot(owner, i) {
                let n = self.tmp;
                let (drop_rest, skip_rest) = (format!("dr{n}"), format!("sr{n}"));
                let has = self.t();
                self.line_fmt(format_args!("{has} = icmp ne ptr {v}, null"));
                self.line_fmt(format_args!(
                    "br i1 {has}, label %{drop_rest}, label %{skip_rest}, !prof !{MD_COLD}"
                ));
                let _ = writeln!(self.body, "{drop_rest}:");
                self.emit_release(&v, &ty);
                self.line_fmt(format_args!("br label %{skip_rest}"));
                let _ = writeln!(self.body, "{skip_rest}:");
            } else if drop_is(&ty, "ts_iface_drop") && !self.rc_check {
                self.emit_iface_release(&v, None);
            } else {
                self.emit_release(&v, &ty);
            }
        }
        self.compact_rc = prev_compact;
        // A closure's environment a frame keeps, which no type names.
        let kept: Vec<(u32, u32)> = match owner {
            FieldOwner::Frame(frame) => self
                .frames
                .get(*frame as usize)
                .into_iter()
                .flatten()
                .enumerate()
                .filter_map(|(slot, held)| Some((slot as u32, held.env?)))
                .collect(),
            _ => Vec::new(),
        };
        for (slot, shape) in kept {
            let release = if self.direct_closure_envs.contains(&shape) {
                self.rt_used("ts_closure_drop");
                "ts_closure_drop".to_string()
            } else {
                self.layout_drop(&FieldOwner::Env(shape))
            };
            let fp = self.field_ptr("%p", slot, owner);
            let v = self.t();
            self.line_fmt(format_args!("{v} = load ptr, ptr {fp}"));
            self.line_fmt(format_args!("call void @{release}(ptr {v})"));
        }
        if keep == "keep" {
            // The block only goes back where the collector is not holding it,
            // which the header says. One it is not holding is nearly every
            // one, and its size is this layout's, so it goes straight back.
            let h = self.t();
            self.line_fmt(format_args!("{h} = getelementptr inbounds i8, ptr %p, i64 -{TS_HDR}"));
            let kp = self.t();
            self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr %p, i64 -4"));
            let kind = self.t();
            self.line_fmt(format_args!("{kind} = load i32, ptr {kp}"));
            let held = self.t();
            self.line_fmt(format_args!("{held} = icmp slt i32 {kind}, 0"));
            self.line_fmt(format_args!("br i1 {held}, label %buffered, label %unbuffered, !prof !{MD_COLD}"));
            self.body.push_str("buffered:\n");
            self.line_fmt(format_args!("call void @tsi_cycle_free(ptr {h})"));
            self.line("br label %done");
            self.body.push_str("unbuffered:\n");
            self.rt_used("ts_free");
            self.line_fmt(format_args!("call void @ts_free(ptr %p, i64 {size})"));
        } else {
            self.line_fmt(format_args!("call void @ts_free(ptr %p, i64 {size})"));
        }
        self.line("br label %done");
        self.body.push_str("done:\n");
        self.line("ret void");

        let body = std::mem::replace(&mut self.body, saved);
        self.tmp = saved_tmp;
        let drop_attrs = if field_count >= 3 || self.cyclic.is_candidate(owner) {
            "optsize minsize noinline #0"
        } else {
            "#0"
        };
        format!("\ndefine internal void @{sym}(ptr %p) {drop_attrs} {{\nentry:\n{body}}}\n")
    }

    /// The function that structured-clones a value of this type, as an
    /// operand.
    ///
    /// One shape per kind of value rather than one per type: a string is
    /// shared, an array of uncounted elements is a `memcpy`, an array of
    /// strings is that with each element shared, and everything else is a
    /// walk this emitter writes. `src/infer/ports.rs::crossable` is the half
    /// that decides which types get here at all, so a type with no arm below
    /// is one that was already refused by name.
    fn clone_symbol(&mut self, t: &Ty) -> String {
        // Asked of the optional rather than of what it is optional over: the
        // cell is the value here, and what is inside it is one word.
        if matches!(t, Ty::Opt(inner, _) if crate::ty::opt_boxed(inner)) {
            self.rt_used("ts_clone_box");
            return "@ts_clone_box".into();
        }
        match t.inner() {
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                self.rt_used("ts_clone_str");
                "@ts_clone_str".into()
            }
            Ty::Array(e) if !crate::own::table::runtime_counts(e) => {
                self.rt_used("ts_clone_plain");
                "@ts_clone_plain".into()
            }
            Ty::Array(e) if matches!(e.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => {
                self.rt_used("ts_clone_strs");
                "@ts_clone_strs".into()
            }
            // A typed array is a `TsArray` whose payload is bytes however wide
            // an element is, so an array that owns its payload is the same
            // `memcpy` an uncounted array is. One that *views* a buffer is not:
            // node copies the buffer and views the copy at the same offset, so
            // `byteOffset` survives and two views over one buffer arrive as
            // two views over one copy. `ts_clone_view` tells the two apart,
            // which the object says and the type cannot.
            Ty::TypedArray(_) | Ty::DataView => {
                self.rt_used("ts_clone_view");
                "@ts_clone_view".into()
            }
            // The instant a `Date` holds, which is what the specification
            // copies: everything a program reads off one is arithmetic over
            // that number.
            Ty::Date => {
                self.rt_used("ts_clone_date");
                "@ts_clone_date".into()
            }
            // Immutable, so it is shared rather than copied for the reason a
            // string is.
            Ty::BigInt => {
                self.rt_used("ts_clone_bigint");
                "@ts_clone_bigint".into()
            }
            Ty::RegExp => {
                self.rt_used("ts_clone_regexp");
                "@ts_clone_regexp".into()
            }
            // A file is a blob with two more fields, and the copy carries
            // them: one object, one walk.
            Ty::Blob | Ty::File => {
                self.rt_used("ts_clone_blob");
                "@ts_clone_blob".into()
            }
            Ty::CryptoKey => {
                self.rt_used("ts_clone_cryptokey");
                "@ts_clone_cryptokey".into()
            }
            // The one class a message may hold. Node's clone drops the
            // prototype for this exactly as it does for a class of the
            // program's own; the difference is that there is a shape the copy
            // can be, and `crossable` refuses a subclass so the type at the
            // other end is the one that arrives.
            Ty::Class(c) if c == "Error" => {
                self.rt_used("ts_clone_error");
                "@ts_clone_error".into()
            }
            Ty::ArrayBuffer => {
                self.rt_used("ts_clone_buffer");
                "@ts_clone_buffer".into()
            }
            // The one value that crosses without being copied and the one that
            // may: the bytes are what both threads are meant to read.
            Ty::SharedArrayBuffer => {
                self.rt_used("ts_clone_shared");
                "@ts_clone_shared".into()
            }
            // An `unknown`'s shape is read off the value, and a described box
            // in one goes through `@tsi_desc_clone`.
            Ty::Unknown => {
                self.rt_used("ts_clone_unknown");
                "@ts_clone_unknown".into()
            }
            // Refused where one is present, as node's clone refuses it: the
            // walk carries on with `undefined` in its place and the entry
            // point throws `DataCloneError` once it is over.
            Ty::Fn(_) => {
                self.rt_used("ts_clone_function");
                "@ts_clone_function".into()
            }
            // The value behind a view goes through `@tsi_desc_clone` too,
            // found by the id its table's element operations carry.
            Ty::Iface(_) => {
                self.rt_used("ts_clone_iface");
                "@ts_clone_iface".into()
            }
            other => {
                let sym = clone_symbol_of(other);
                self.clones.insert(sym.clone(), other.clone());
                format!("@{sym}")
            }
        }
    }

    /// The function that hands a value of this type, and everything under it,
    /// to the threads.
    ///
    /// The mirror of `clone_symbol` and deliberately the same shape: what
    /// differs between the two walks is what happens at each node and nothing
    /// else. `null` where the type owns nothing, which is the answer for a
    /// number and for an array of them.
    fn share_symbol(&mut self, t: &Ty) -> String {
        if !crate::own::table::runtime_counts(t) {
            return "null".into();
        }
        match t.inner() {
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                self.rt_used("ts_share_str");
                "@ts_share_str".into()
            }
            // A word where it fits one, with no count to mark; the heap form
            // is a leaf with a count at its first field.
            Ty::BigInt => {
                self.rt_used("ts_share_bigint");
                "@ts_share_bigint".into()
            }
            // A width holds no reference, so the array's own count is the
            // whole of what there is to hand over.
            Ty::TypedArray(_) => {
                self.rt_used("ts_share_array");
                "@ts_share_array".into()
            }
            // Its elements are reached through `eops`, which is exact as far
            // as a string and no further, so this is the one-level walk that
            // already existed.
            Ty::Array(e) if !crate::own::table::runtime_counts(e) || is_str(e) => {
                self.rt_used("ts_share_array");
                "@ts_share_array".into()
            }
            other => {
                let sym = share_symbol_of(other);
                self.shares.insert(sym.clone(), other.clone());
                format!("@{sym}")
            }
        }
    }

    /// The walk for one type, written once every function is emitted.
    ///
    /// Two guards and then the mark, which is the count itself: sharing is one
    /// way, so a count already negative says the walk under it is done. That
    /// is what a memo would otherwise be for, and it is why this one needs
    /// none where the clone beside it does.
    fn layout_share_body(&mut self, sym: &str, ty: &Ty) -> String {
        let saved = std::mem::take(&mut self.body);
        let saved_tmp = std::mem::replace(&mut self.tmp, 0);
        let undef = self.t();
        self.line_fmt(format_args!("{undef} = icmp eq ptr %p, null"));
        self.line_fmt(format_args!("br i1 {undef}, label %done, label %notundef"));
        self.body.push_str("notundef:\n");
        let isnull = self.t();
        self.line_fmt(format_args!("{isnull} = icmp eq ptr %p, {NULL_VALUE}"));
        self.line_fmt(format_args!("br i1 {isnull}, label %done, label %live"));
        self.body.push_str("live:\n");
        match ty {
            Ty::Array(e) => {
                let f = self.share_symbol(e);
                self.rt_used("ts_share_elems");
                self.line_fmt(format_args!("call void @ts_share_elems(ptr %p, ptr {f})"));
                self.line("br label %done");
            }
            other => match self.layout_of(other) {
                Some(owner) => {
                    let (fields, _) = self.layout_fields(&owner);
                    self.rt_used("ts_share_mark");
                    let was = self.t();
                    self.line_fmt(format_args!("{was} = call i32 @ts_share_mark(ptr %p)"));
                    let stop = self.t();
                    self.line_fmt(format_args!("{stop} = icmp ne i32 {was}, 0"));
                    self.line_fmt(format_args!("br i1 {stop}, label %done, label %fields"));
                    self.body.push_str("fields:\n");
                    for (i, fty, _) in fields {
                        let f = self.share_symbol(&fty);
                        if f == "null" {
                            continue;
                        }
                        let fp = self.field_ptr("%p", i, &owner);
                        let v = self.t();
                        self.line_fmt(format_args!("{v} = load ptr, ptr {fp}"));
                        self.line_fmt(format_args!("call void {f}(ptr {v})"));
                    }
                    self.line("br label %done");
                }
                // Refused by `lower::parallel::shareable` before it gets here.
                None => self.line("br label %done"),
            },
        }
        let body = std::mem::replace(&mut self.body, saved);
        self.tmp = saved_tmp;
        format!("\ndefine internal void @{sym}(ptr %p) optsize minsize #0 {{\nentry:\n{body}done:\n  ret void\n}}\n")
    }

    /// The walk `publish` runs over a value of this type, or `null` where the
    /// type owns nothing.
    ///
    /// The mirror of `share_symbol`, and of `clone_symbol` for what that one
    /// does not reach: a class in a hierarchy goes by its vtable, a union by
    /// the layout number its member wrote, a sum by its tag, and a table and a
    /// set by their entries.
    fn publish_symbol(&mut self, t: &Ty) -> String {
        if !crate::own::table::runtime_counts(t) {
            return "null".into();
        }
        if matches!(t, Ty::Opt(inner, _) if crate::ty::opt_boxed(inner)) {
            self.rt_used("ts_publish_mark");
            let sym = "ts.publish.box".to_string();
            self.publishes.insert(sym.clone(), Ty::Undef);
            return format!("@{sym}");
        }
        match t.inner() {
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                self.rt_used("ts_publish_str");
                "@ts_publish_str".into()
            }
            Ty::BigInt => {
                self.rt_used("ts_publish_bigint");
                "@ts_publish_bigint".into()
            }
            other if self.publish_walks(other) => {
                let sym = publish_symbol_of(other);
                self.publishes.insert(sym.clone(), other.clone());
                format!("@{sym}")
            }
            // A value the contract does not allow. Static types say more than
            // a graph holds, so this is refused only where one is present:
            // the walk records it and `publish` throws once it is undone.
            other => {
                let why = match other {
                    Ty::Fn(_) => "Cannot publish a function".to_string(),
                    Ty::Symbol | Ty::UniqueSym(_) => "Cannot publish a symbol".to_string(),
                    Ty::Unknown | Ty::Any => "Cannot publish a value held as `unknown`".to_string(),
                    _ => format!("Cannot publish a {} object", self.a.show(other)),
                };
                let sym = format!("ts.publish.refuse.{}", sanitise_ty(&why));
                if !self.publish_refusals.contains_key(&sym) {
                    let message = self.static_string(&why);
                    self.publish_refusals.insert(sym.clone(), message);
                }
                format!("@{sym}")
            }
        }
    }

    /// Whether a value of this type is one `publish` walks, rather than one it
    /// refuses where it meets it.
    fn publish_walks(&self, t: &Ty) -> bool {
        match t {
            Ty::Array(_) | Ty::Map(..) | Ty::Set(_) | Ty::Dict(_) => true,
            Ty::Class(c) => c != "Error" && !self.a.classes.get(c).is_some_and(|i| i.native.is_some()),
            other => match self.layout_of(other) {
                Some(FieldOwner::Shape(i)) => self.a.shapes.get(i as usize).is_some_and(|sh| !sh.iface && !sh.open),
                Some(FieldOwner::Tuple(_) | FieldOwner::Union(_) | FieldOwner::Sum(_)) => true,
                Some(FieldOwner::Class(_)) => true,
                _ => false,
            },
        }
    }

    /// The walk for one type, written once every function is emitted. The
    /// mark is the walk's own memo: an object already published is a graph
    /// already walked, which is what ends one that reaches itself.
    fn layout_publish_body(&mut self, sym: &str, ty: &Ty, exact: bool) -> String {
        let saved = std::mem::take(&mut self.body);
        let saved_tmp = std::mem::replace(&mut self.tmp, 0);
        let undef = self.t();
        self.line_fmt(format_args!("{undef} = icmp eq ptr %p, null"));
        self.line_fmt(format_args!("br i1 {undef}, label %done, label %notundef"));
        self.body.push_str("notundef:\n");
        let isnull = self.t();
        self.line_fmt(format_args!("{isnull} = icmp eq ptr %p, {NULL_VALUE}"));
        self.line_fmt(format_args!("br i1 {isnull}, label %done, label %live"));
        self.body.push_str("live:\n");
        match ty {
            // An optional boolean's cell, a block with a header and one word.
            Ty::Undef => {
                self.line("call i32 @ts_publish_mark(ptr %p)");
                self.line("br label %done");
            }
            Ty::Array(e) => {
                let f = self.publish_symbol(e);
                self.rt_used("ts_publish_elems");
                self.line_fmt(format_args!("call void @ts_publish_elems(ptr %p, ptr {f})"));
                self.line("br label %done");
            }
            Ty::Map(k, v) => {
                let (fk, fv) = (self.publish_symbol(k), self.publish_symbol(v));
                self.rt_used("ts_publish_map");
                self.line_fmt(format_args!("call void @ts_publish_map(ptr %p, ptr {fk}, ptr {fv})"));
                self.line("br label %done");
            }
            Ty::Dict(v) => {
                let fv = self.publish_symbol(v);
                self.rt_used("ts_publish_map");
                self.rt_used("ts_publish_str");
                self.line_fmt(format_args!("call void @ts_publish_map(ptr %p, ptr @ts_publish_str, ptr {fv})"));
                self.line("br label %done");
            }
            Ty::Set(k) => {
                let fk = self.publish_symbol(k);
                self.rt_used("ts_publish_set");
                self.line_fmt(format_args!("call void @ts_publish_set(ptr %p, ptr {fk})"));
                self.line("br label %done");
            }
            other => match self.layout_of(other) {
                Some(FieldOwner::Union(u)) => {
                    let mut arms: Vec<(u32, Ty)> = Vec::new();
                    for (_, layout, _) in self.a.union_arms(u) {
                        let mut kin: Vec<FieldOwner> = match &layout {
                            FieldOwner::Class(c) => self.hierarchy_of(c).into_iter().map(FieldOwner::Class).collect(),
                            _ => Vec::new(),
                        };
                        if !kin.contains(&layout) {
                            kin.push(layout);
                        }
                        for k in kin {
                            if let Some(id) = self.layout_id(&k)
                                && !arms.iter().any(|(seen, _)| *seen == id)
                            {
                                arms.push((id, self.a.member_ty(&k)));
                            }
                        }
                    }
                    let kp = self.t();
                    self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr %p, i64 -4"));
                    let kind = self.t();
                    self.line_fmt(format_args!("{kind} = load i32, ptr {kp}"));
                    let shifted = self.t();
                    self.line_fmt(format_args!("{shifted} = lshr i32 {kind}, 8"));
                    let tag = self.t();
                    self.line_fmt(format_args!("{tag} = and i32 {shifted}, 524287"));
                    let targets: Vec<String> = arms.iter().map(|(id, _)| format!("i32 {id}, label %pm{id}")).collect();
                    self.line_fmt(format_args!("switch i32 {tag}, label %done [ {} ]", targets.join(" ")));
                    for (id, t) in arms {
                        let _ = writeln!(self.body, "pm{id}:");
                        let f = self.publish_symbol(&t);
                        self.line_fmt(format_args!("call void {f}(ptr %p)"));
                        self.line("br label %done");
                    }
                }
                Some(FieldOwner::Sum(_)) => {
                    let held: Vec<(Ty, crate::ty::SumSlot, u8)> = self
                        .a
                        .tagged_slots(other)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|(m, slot, _)| match slot {
                            crate::ty::SumSlot::Box => true,
                            crate::ty::SumSlot::Ptr => crate::own::table::runtime_counts(m),
                            _ => false,
                        })
                        .collect();
                    let z = self.t();
                    self.line_fmt(format_args!("{z} = ptrtoint ptr %p to i64"));
                    let tag = self.t();
                    self.line_fmt(format_args!("{tag} = and i64 {z}, 7"));
                    let targets: Vec<String> = held.iter().map(|(_, _, t)| format!("i64 {t}, label %ps{t}")).collect();
                    self.line_fmt(format_args!("switch i64 {tag}, label %done [ {} ]", targets.join(" ")));
                    for (m, slot, t) in held {
                        let _ = writeln!(self.body, "ps{t}:");
                        let bare = self.untag("%p");
                        if slot == crate::ty::SumSlot::Box {
                            // One held in the word has no block to hand over.
                            if self.num_inline() {
                                let pz = self.t();
                                self.line_fmt(format_args!("{pz} = ptrtoint ptr %p to i64"));
                                let cell = self.t();
                                self.line_fmt(format_args!("{cell} = icmp sge i64 {pz}, 0"));
                                self.line_fmt(format_args!("br i1 {cell}, label %pc{t}, label %done"));
                                let _ = writeln!(self.body, "pc{t}:");
                            }
                            self.rt_used("ts_publish_mark");
                            self.line_fmt(format_args!("call i32 @ts_publish_mark(ptr {bare})"));
                        } else {
                            let f = self.publish_symbol(&m);
                            self.line_fmt(format_args!("call void {f}(ptr {bare})"));
                        }
                        self.line("br label %done");
                    }
                }
                Some(owner) => {
                    let kin = match &owner {
                        FieldOwner::Class(c) if !exact => self.hierarchy_of(c),
                        _ => Vec::new(),
                    };
                    if !kin.is_empty() {
                        // Which class the value is, by its vtable, and that
                        // class's own walk: a base's fields are a prefix of a
                        // subclass's and the rest would be left unpublished.
                        let FieldOwner::Class(c) = &owner else { unreachable!() };
                        let slotted = kin.len() > 3 && kin.iter().all(|d| self.publish_slot(d));
                        // Published already, which is most of what a walk
                        // over a tree of shared nodes meets: the mark is read
                        // here, before the comparison with every subclass's
                        // vtable that finding the exact walk takes. A count of
                        // zero and the white colour, as `ts_published` reads
                        // them.
                        let hp = self.t();
                        self.line_fmt(format_args!("{hp} = getelementptr inbounds i8, ptr %p, i64 -{TS_HDR}"));
                        let word = self.t();
                        self.line_fmt(format_args!("{word} = load i64, ptr {hp}"));
                        let masked = self.t();
                        self.line_fmt(format_args!("{masked} = and i64 {word}, {}", 0x3000_0000_FFFF_FFFFu64));
                        let marked = self.t();
                        self.line_fmt(format_args!("{marked} = icmp eq i64 {masked}, {}", 0x2000_0000_0000_0000u64));
                        self.line_fmt(format_args!("br i1 {marked}, label %done, label %unmarked"));
                        self.body.push_str("unmarked:\n");
                        let vp = self.t();
                        self.line_fmt(format_args!("{vp} = getelementptr inbounds %C.{c}, ptr %p, i32 0, i32 0"));
                        let vt = self.t();
                        self.line_fmt(format_args!("{vt} = load ptr, ptr {vp}"));
                        if slotted {
                            let wp = self.t();
                            self.line_fmt(format_args!("{wp} = getelementptr inbounds ptr, ptr {vt}, i64 -1"));
                            let walk = self.t();
                            self.line_fmt(format_args!("{walk} = load ptr, ptr {wp}"));
                            self.line_fmt(format_args!("call void {walk}(ptr %p)"));
                            self.line("br label %done");
                        }
                        for (i, d) in kin.iter().enumerate().filter(|_| !slotted) {
                            let sym = publish_exact_symbol_of(d);
                            self.publish_exacts.insert(sym.clone(), d.clone());
                            let last = i + 1 == kin.len();
                            let miss = format!("pk{}_{i}", self.tmp);
                            if !last {
                                let eq = self.t();
                                self.line_fmt(format_args!("{eq} = icmp eq ptr {vt}, @vt.{d}"));
                                let hit = format!("ph{}_{i}", self.tmp);
                                self.line_fmt(format_args!("br i1 {eq}, label %{hit}, label %{miss}"));
                                let _ = writeln!(self.body, "{hit}:");
                            }
                            self.line_fmt(format_args!("call void @{sym}(ptr %p)"));
                            self.line("br label %done");
                            if !last {
                                let _ = writeln!(self.body, "{miss}:");
                            }
                        }
                    } else {
                        let (fields, _) = self.layout_fields(&owner);
                        self.rt_used("ts_publish_mark");
                        let was = self.t();
                        self.line_fmt(format_args!("{was} = call i32 @ts_publish_mark(ptr %p)"));
                        let stop = self.t();
                        self.line_fmt(format_args!("{stop} = icmp ne i32 {was}, 0"));
                        self.line_fmt(format_args!("br i1 {stop}, label %done, label %fields"));
                        self.body.push_str("fields:\n");
                        for (i, fty, _) in fields {
                            let f = self.publish_symbol(&fty);
                            if f == "null" {
                                continue;
                            }
                            let fp = self.field_ptr("%p", i, &owner);
                            let v = self.t();
                            self.line_fmt(format_args!("{v} = load ptr, ptr {fp}"));
                            self.line_fmt(format_args!("call void {f}(ptr {v})"));
                        }
                        self.line("br label %done");
                    }
                }
                // Refused by `infer::publishable` before it gets here.
                None => self.line("br label %done"),
            },
        }
        let body = std::mem::replace(&mut self.body, saved);
        self.tmp = saved_tmp;
        format!("\ndefine internal void @{sym}(ptr %p) optsize minsize #0 {{\nentry:\n{body}done:\n  ret void\n}}\n")
    }

    /// The walk for a type that has one, or `null` for a value that is its own
    /// word.
    ///
    /// A table's key and value slots are eight bytes whatever is in them, so a
    /// number key needs no call at all and the runtime carries the word over.
    fn counted_clone(&mut self, t: &Ty) -> String {
        if crate::own::table::runtime_counts(t) { self.clone_symbol(t) } else { "null".into() }
    }

    /// The walk for one type, written once every function is emitted.
    ///
    /// Two guards before anything else, and both are needed at every call
    /// site rather than at some of them: `undefined` is the null pointer and
    /// `null` is a singleton in read-only memory, so a field typed `T | null`
    /// hands over one of three things and only the third is a value to copy.
    /// Putting them here rather than at the field keeps a call to a clone one
    /// instruction wherever the field cannot be either.
    fn layout_clone_body(&mut self, sym: &str, ty: &Ty, exact: bool) -> String {
        let saved = std::mem::take(&mut self.body);
        let saved_tmp = std::mem::replace(&mut self.tmp, 0);
        let undef = self.t();
        self.line_fmt(format_args!("{undef} = icmp eq ptr %p, null"));
        self.line_fmt(format_args!("br i1 {undef}, label %same, label %notundef"));
        self.body.push_str("notundef:\n");
        let isnull = self.t();
        self.line_fmt(format_args!("{isnull} = icmp eq ptr %p, {NULL_VALUE}"));
        self.line_fmt(format_args!("br i1 {isnull}, label %same, label %live"));
        self.body.push_str("live:\n");
        match ty {
            // An array whose elements are cloned one at a time. The loop is
            // the runtime's, because it is the same loop for every element
            // type and only the call inside it differs.
            Ty::Array(e) => {
                let f = self.clone_symbol(e);
                self.rt_used("ts_clone_elems");
                let out = self.t();
                self.line_fmt(format_args!(
                    "{out} = call ptr @ts_clone_elems(ptr %p, ptr %memo, ptr {f})"
                ));
                self.line_fmt(format_args!("ret ptr {out}"));
            }
            // A table, whose key and value each name a walk or name none: a
            // number is its own word and there is nothing to call for it.
            Ty::Map(k, v) => {
                let kf = self.counted_clone(k);
                let vf = self.counted_clone(v);
                self.rt_used("ts_clone_map");
                let out = self.t();
                self.line_fmt(format_args!(
                    "{out} = call ptr @ts_clone_map(ptr %p, ptr %memo, ptr {kf}, ptr {vf})"
                ));
                self.line_fmt(format_args!("ret ptr {out}"));
            }
            Ty::Dict(v) => {
                self.rt_used("ts_clone_str");
                let vf = self.counted_clone(v);
                self.rt_used("ts_clone_map");
                let out = self.t();
                self.line_fmt(format_args!(
                    "{out} = call ptr @ts_clone_map(ptr %p, ptr %memo, ptr @ts_clone_str, ptr {vf})"
                ));
                self.line_fmt(format_args!("ret ptr {out}"));
            }
            Ty::Set(k) => {
                let kf = self.counted_clone(k);
                self.rt_used("ts_clone_set");
                let out = self.t();
                self.line_fmt(format_args!(
                    "{out} = call ptr @ts_clone_set(ptr %p, ptr %memo, ptr {kf})"
                ));
                self.line_fmt(format_args!("ret ptr {out}"));
            }
            other => match self.layout_of(other) {
                Some(FieldOwner::Union(u)) => {
                    self.published_crosses_as_itself();
                    self.union_clone(u)
                }
                Some(FieldOwner::Sum(_)) => self.sum_clone(other),
                Some(owner) => {
                    self.published_crosses_as_itself();
                    // A class a value of this type may be a *subclass* of goes
                    // through its vtable first, for the reason the release
                    // beside it does. The exact body is the same function with
                    // this test off, which is what stops the dispatch calling
                    // itself for a class that is its own descendant.
                    let kin = match &owner {
                        FieldOwner::Class(c) if !exact => self.hierarchy_of(c),
                        _ => Vec::new(),
                    };
                    if kin.is_empty() {
                        self.record_clone(other, &owner);
                    } else {
                        let FieldOwner::Class(c) = &owner else { unreachable!() };
                        let c = c.clone();
                        self.hierarchy_clone(&c, &kin);
                    }
                }
                // Refused by `crossable` before it reaches here, and a pointer
                // handed back unchanged is the one answer that cannot corrupt
                // anything if that ever stops being true.
                None => self.line("ret ptr %p"),
            },
        }
        let body = std::mem::replace(&mut self.body, saved);
        self.tmp = saved_tmp;
        let sec = self.cold_section();
        format!(
            "\ndefine internal ptr @{sym}(ptr %p, ptr %memo) optsize minsize #0{sec} {{\nentry:\n{body}same:\n  ret ptr %p\n}}\n"
        )
    }

    /// A published object is immutable and immortal, so a message holding one
    /// holds the object itself and the copy stops there: its count is zero
    /// and its colour white, the two header words `runtime/clone.c`'s
    /// `ts_published` reads, tested here in one load.
    fn published_crosses_as_itself(&mut self) {
        if self.a.published.read().unwrap().is_empty() {
            return;
        }
        let hp = self.t();
        self.line_fmt(format_args!("{hp} = getelementptr inbounds i8, ptr %p, i64 -8"));
        let h = self.t();
        self.line_fmt(format_args!("{h} = load i64, ptr {hp}"));
        let masked = self.t();
        // The count is the low word and the colour bits 28 and 29 of the
        // `kind` word above it: zero and white.
        self.line_fmt(format_args!("{masked} = and i64 {h}, {}", 0x3000_0000_FFFF_FFFFu64));
        let published = self.t();
        self.line_fmt(format_args!("{published} = icmp eq i64 {masked}, {}", 0x2000_0000_0000_0000u64));
        let copy = format!("cp{}", self.tmp);
        self.line_fmt(format_args!("br i1 {published}, label %same, label %{copy}"));
        let _ = writeln!(self.body, "{copy}:");
    }

    /// The layouts no clone in this program can reach twice, so their copies
    /// need no memo entry.
    ///
    /// The memo is what makes a structured clone one: two fields holding one
    /// object clone to two fields holding one copy, and an object that reaches
    /// itself terminates. Both are questions about *aliasing*, and a walk that
    /// cannot reach any object twice answers neither. That is the case for
    /// nearly every message: a record whose fields are its own is one node per
    /// field, and the two calls and the hash it pays are for a graph it does
    /// not have.
    ///
    /// A *position* is a place a value of some layout comes from: a root, or a
    /// field of another layout. Counting them is the whole rule. A layout at
    /// two positions may be one object at both, so it is memoised; a layout
    /// reached through an array, a table or a set is memoised whatever its
    /// count, because a container holds as many slots as it likes and two of
    /// them may be one object. A layout whose parent is memoised is memoised
    /// too, two copies of the parent being able to hold one child.
    ///
    /// A cycle needs no case of its own: a layout that reaches itself is a
    /// field of something it is under, which is a second position.
    ///
    /// Conservative in one direction only. Two roots that can never run in one
    /// walk still count as two positions, and two record types with the same
    /// field list are one `Shape` and so one layout. Both answer "memoise",
    /// which is what the copy did before any of this.
    /// Whether a clone from these roots can reach an `unknown`, through the
    /// elements of a container or the fields of a layout.
    fn reaches_unknown(&self, roots: Vec<Ty>) -> bool {
        let mut walked: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut queue: Vec<Ty> = roots;
        while let Some(ty) = queue.pop() {
            let ty = ty.inner().clone();
            // A view's copy is the value behind it by the walk the box of
            // that value's type has, which is the same table.
            if matches!(ty, Ty::Unknown | Ty::Iface(_)) {
                return true;
            }
            if !walked.insert(clone_symbol_of(&ty)) {
                continue;
            }
            match &ty {
                Ty::Array(e) | Ty::Dict(e) | Ty::Set(e) => queue.push((**e).clone()),
                Ty::Map(k, v) => {
                    queue.push((**k).clone());
                    queue.push((**v).clone());
                }
                Ty::Tuple(items) => queue.extend(items.iter().cloned()),
                Ty::Sum(u) => {
                    if let Some(sum) = self.a.sums.get(*u as usize) {
                        queue.extend(sum.members.iter().cloned());
                    }
                }
                Ty::Class(c) if c == "Error" => {}
                other => match self.layout_of(other) {
                    // A union's members are what it can hold, and an
                    // `unknown`'s are anything.
                    Some(FieldOwner::Unknown) => return true,
                    Some(FieldOwner::Union(u)) => {
                        for (_, owner, _) in self.a.union_arms(u) {
                            queue.extend(self.layout_fields(&owner).0.into_iter().map(|(_, t, _)| t));
                        }
                    }
                    Some(FieldOwner::Sum(_) | FieldOwner::Closure) | None => {}
                    Some(owner) => {
                        if let FieldOwner::Class(c) = &owner {
                            queue.extend(self.hierarchy_of(c).into_iter().map(Ty::Class));
                        }
                        queue.extend(self.layout_fields(&owner).0.into_iter().map(|(_, t, _)| t));
                    }
                },
            }
        }
        false
    }

    fn memo_free_layouts(&self) -> std::collections::HashSet<String> {
        use std::collections::{HashMap, HashSet};
        let mut positions: HashMap<String, u32> = HashMap::new();
        let mut container: HashSet<String> = HashSet::new();
        let mut parent: HashMap<String, String> = HashMap::new();
        let mut walked: HashSet<String> = HashSet::new();
        let mut queue: Vec<Ty> = Vec::new();
        for r in &self.clone_roots {
            *positions.entry(clone_symbol_of(r)).or_default() += 1;
            queue.push(r.clone());
        }
        // Under an `unknown` one object may sit at any number of positions.
        for r in &self.unknown_roots {
            container.insert(clone_symbol_of(r));
        }
        while let Some(ty) = queue.pop() {
            let here = clone_symbol_of(&ty);
            if !walked.insert(here.clone()) {
                continue;
            }
            // Each child of this layout, and whether a container holds it: a
            // container has as many slots as it likes, so two of them may be
            // one object whatever the count says.
            let mut children: Vec<(Ty, bool)> = Vec::new();
            match &ty {
                Ty::Array(e) => children.push(((**e).clone(), true)),
                Ty::Map(k, v) => {
                    children.push(((**k).clone(), true));
                    children.push(((**v).clone(), true));
                }
                Ty::Dict(v) => children.push(((**v).clone(), true)),
                Ty::Set(k) => children.push(((**k).clone(), true)),
                // An `Error` is copied by the runtime, message and name, so
                // nothing under it is a position here: its `cause` is an
                // `unknown`, which has no field layout to walk.
                Ty::Class(c) if c == "Error" => {}
                // A walk that reads its shape off the value rather than a
                // layout, and memoises inside `runtime/clone.c`.
                other if matches!(self.layout_of(other), Some(FieldOwner::Unknown)) => {}
                // A union is whichever member the value is, so each member
                // is at this position as well as wherever else it is named,
                // and one object may be reached both ways. Each is memoised.
                other if matches!(self.layout_of(other), Some(FieldOwner::Union(_) | FieldOwner::Sum(_))) => {
                    let members = match self.layout_of(other) {
                        Some(FieldOwner::Union(u)) => {
                            self.a.union_arms(u).into_iter().map(|(_, layout, _)| self.a.member_ty(&layout)).collect()
                        }
                        _ => self.a.tagged_members(other).unwrap_or_default(),
                    };
                    children.extend(members.into_iter().map(|m| (m, true)));
                }
                other => {
                    if let Some(owner) = self.layout_of(other) {
                        // A class a value may be a *subclass* of is copied by
                        // whichever walk its vtable names, so every one of
                        // those layouts is reachable from here and neither end
                        // is at one position. Both are memoised.
                        if let FieldOwner::Class(c) = &owner {
                            for d in self.hierarchy_of(c) {
                                children.push((Ty::Class(d), true));
                            }
                            if !self.hierarchy_of(c).is_empty() {
                                container.insert(here.clone());
                            }
                        }
                        for (_, fty, _) in self.layout_fields(&owner).0 {
                            children.push((fty, false));
                        }
                    }
                }
            }
            for (t, held) in children {
                let t = t.inner().clone();
                if !crate::own::table::runtime_counts(&t) {
                    continue;
                }
                let k = clone_symbol_of(&t);
                if held {
                    container.insert(k.clone());
                } else if !positions.contains_key(&k) {
                    parent.insert(k.clone(), here.clone());
                }
                *positions.entry(k).or_default() += 1;
                queue.push(t);
            }
        }
        // One pass per layout, and a layout whose parent is not yet decided is
        // decided by the pass that reaches the parent. The chain is as deep as
        // the type graph, so the loop runs at most that many times.
        let mut free: HashSet<String> = HashSet::new();
        let keys: Vec<String> = positions.keys().cloned().collect();
        for _ in 0..=keys.len() {
            let mut grew = false;
            for k in &keys {
                if free.contains(k) || positions[k] != 1 || container.contains(k) {
                    continue;
                }
                let ok = match parent.get(k) {
                    None => true,
                    Some(up) => free.contains(up),
                };
                if ok {
                    free.insert(k.clone());
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        free
    }

    /// The classes a value declared as this one may actually be, or nothing
    /// where there is only ever the one layout.
    /// Whether a class's vtable carries its exact publish walk in front of
    /// slot zero: a value of it can be published, which is what
    /// `Analysis::publish_guarded` already answers for the stores.
    fn publish_slot(&self, class: &str) -> bool {
        self.a.classes.get(class).is_some_and(|i| i.polymorphic)
            && self.live(class)
            && self.a.publish_guarded(&Ty::Class(class.to_string()))
    }

    fn hierarchy_of(&self, class: &str) -> Vec<String> {
        if !self.a.classes.get(class).is_some_and(|i| i.polymorphic)
            || !crate::infer::Infer::has_descendant(self.a, class)
        {
            return Vec::new();
        }
        self.descendants(class)
    }

    /// The copy for a class a value of this type may be a subclass of.
    ///
    /// A walk is written from the fields a layout has, and a base's are a
    /// prefix of a subclass's, so a base-typed copy would leave the rest of a
    /// subclass behind and allocate the wrong size for it. Which class the
    /// value *is* is its vtable, which is how the release beside it decides
    /// too, so this is a test per class and then that class's own walk. It is
    /// `dyn Clone`'s question in Rust and it takes the same answer.
    ///
    /// The memo entry is the exact walk's rather than this one's, so it is
    /// made once and under the layout that was actually copied.
    fn hierarchy_clone(&mut self, class: &str, kin: &[String]) {
        let vp = self.t();
        self.line_fmt(format_args!("{vp} = getelementptr inbounds %C.{class}, ptr %p, i32 0, i32 0"));
        let vt = self.t();
        self.line_fmt(format_args!("{vt} = load ptr, ptr {vp}"));
        for (i, d) in kin.iter().enumerate() {
            let sym = clone_exact_symbol_of(d);
            self.clone_exacts.insert(sym.clone(), d.clone());
            let last = i + 1 == kin.len();
            let miss = format!("cm{}_{i}", self.tmp);
            if !last {
                let eq = self.t();
                self.line_fmt(format_args!("{eq} = icmp eq ptr {vt}, @vt.{d}"));
                let hit = format!("ch{}_{i}", self.tmp);
                self.line_fmt(format_args!("br i1 {eq}, label %{hit}, label %{miss}"));
                let _ = writeln!(self.body, "{hit}:");
            }
            let out = self.t();
            self.line_fmt(format_args!("{out} = call ptr @{sym}(ptr %p, ptr %memo)"));
            self.line_fmt(format_args!("ret ptr {out}"));
            if !last {
                let _ = writeln!(self.body, "{miss}:");
            }
        }
    }

    /// The copy of a union of layouts, which is the copy of whichever member
    /// the value is: the layout number in its `kind` word says which, as it
    /// does for the release beside this, and each member is copied by its own
    /// walk into its own layout, so the copy carries the same number.
    fn union_clone(&mut self, union: u32) {
        // A member that is a class is every class under it as well, a value
        // of the union being whichever of them was built.
        let mut arms: Vec<(u32, Ty)> = Vec::new();
        for (_, layout, _) in self.a.union_arms(union) {
            let mut kin: Vec<FieldOwner> = match &layout {
                FieldOwner::Class(c) => self.hierarchy_of(c).into_iter().map(FieldOwner::Class).collect(),
                _ => Vec::new(),
            };
            if !kin.contains(&layout) {
                kin.push(layout);
            }
            for k in kin {
                if let Some(id) = self.layout_id(&k)
                    && !arms.iter().any(|(seen, _)| *seen == id)
                {
                    arms.push((id, self.a.member_ty(&k)));
                }
            }
        }
        let kp = self.t();
        self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr %p, i64 -4"));
        let kind = self.t();
        self.line_fmt(format_args!("{kind} = load i32, ptr {kp}"));
        let shifted = self.t();
        self.line_fmt(format_args!("{shifted} = lshr i32 {kind}, 8"));
        // The top bits of the word are the collector's.
        let tag = self.t();
        self.line_fmt(format_args!("{tag} = and i32 {shifted}, 524287"));
        let targets: Vec<String> = arms.iter().map(|(id, _)| format!("i32 {id}, label %um{id}")).collect();
        // The default is unreachable: the number was written by the
        // allocation of a member and nothing else can be here. It answers
        // `undefined` rather than the pointer it was handed, which would be
        // one object on two threads.
        self.line_fmt(format_args!("switch i32 {tag}, label %umiss [ {} ]", targets.join(" ")));
        self.body.push_str("umiss:\n");
        self.line("ret ptr null");
        for (id, ty) in arms {
            let _ = writeln!(self.body, "um{id}:");
            let f = self.clone_symbol(&ty);
            let out = self.t();
            self.line_fmt(format_args!("{out} = call ptr {f}(ptr %p, ptr %memo)"));
            self.line_fmt(format_args!("ret ptr {out}"));
        }
    }

    /// The copy of a union with no layout in common, which is a word with its
    /// member's tag in the low bits: the member the tag names is copied by its
    /// own walk and the copy takes the same tag. A `number` keeps a cell, so
    /// its copy is a second one, and a member that owns nothing is the word
    /// it was. `infer::ports::carriable` refuses a member no walk copies.
    fn sum_clone(&mut self, sum: &Ty) {
        let held: Vec<(Ty, crate::ty::SumSlot, u8)> = self
            .a
            .tagged_slots(sum)
            .unwrap_or_default()
            .into_iter()
            .filter(|(m, slot, _)| match slot {
                crate::ty::SumSlot::Box => true,
                crate::ty::SumSlot::Ptr => crate::own::table::runtime_counts(m),
                _ => false,
            })
            .collect();
        let z = self.t();
        self.line_fmt(format_args!("{z} = ptrtoint ptr %p to i64"));
        let tag = self.t();
        self.line_fmt(format_args!("{tag} = and i64 {z}, 7"));
        let targets: Vec<String> = held.iter().map(|(_, _, t)| format!("i64 {t}, label %sm{t}")).collect();
        self.line_fmt(format_args!("switch i64 {tag}, label %same [ {} ]", targets.join(" ")));
        for (m, slot, t) in held {
            let _ = writeln!(self.body, "sm{t}:");
            let bare = self.untag("%p");
            let copy = if slot == crate::ty::SumSlot::Box {
                // A copy of its own, which for a number held in the word is
                // the word again.
                let pz = self.t();
                self.line_fmt(format_args!("{pz} = ptrtoint ptr %p to i64"));
                let v = self.num_of_word(&pz);
                let w = self.num_word(&v);
                let cell = self.t();
                self.line_fmt(format_args!("{cell} = inttoptr i64 {w} to ptr"));
                cell
            } else {
                let f = self.clone_symbol(&m);
                let c = self.t();
                self.line_fmt(format_args!("{c} = call ptr {f}(ptr {bare}, ptr %memo)"));
                c
            };
            let word = self.t();
            self.line_fmt(format_args!("{word} = ptrtoint ptr {copy} to i64"));
            let tagged = self.t();
            self.line_fmt(format_args!("{tagged} = or i64 {word}, {t}"));
            let out = self.t();
            self.line_fmt(format_args!("{out} = inttoptr i64 {tagged} to ptr"));
            self.line_fmt(format_args!("ret ptr {out}"));
        }
    }

    /// The body of a record's or a tuple's clone, from the `live` block on.
    ///
    /// The block is copied whole and the counted fields are then written over
    /// with clones of their own. That is what makes an uncounted field free:
    /// a number, a boolean, an optional field's presence word and the padding
    /// between them all travel in the one `memcpy`, and `layout_fields`
    /// already answers with exactly the fields that do not.
    fn record_clone(&mut self, ty: &Ty, owner: &FieldOwner) {
        let (fields, size) = self.layout_fields(owner);
        // A layout no walk in this program can reach twice needs no entry, and
        // `memo_free_layouts` is what proves it: the memo is there for
        // aliasing and a graph with none asks it nothing. Two calls and a hash
        // for a record whose fields are its own, which is most messages.
        let memo = !self.memo_free.contains(&clone_symbol_of(ty));
        if memo {
            self.rt_used("ts_clone_find");
            self.rt_used("ts_clone_add");
            let hit = self.t();
            self.line_fmt(format_args!("{hit} = call ptr @ts_clone_find(ptr %memo, ptr %p)"));
            let seen = self.t();
            self.line_fmt(format_args!("{seen} = icmp ne ptr {hit}, null"));
            self.line_fmt(format_args!("br i1 {seen}, label %again, label %fresh"));
            // A second reference to one object is a second reference to one
            // copy, so the count goes up exactly as it would have on the
            // original.
            self.body.push_str("again:\n");
            self.emit_retain(&hit, ty);
            self.line_fmt(format_args!("ret ptr {hit}"));
            self.body.push_str("fresh:\n");
        }
        let dst = self.t();
        self.rt_used("ts_alloc");
        self.line_fmt(format_args!("{dst} = call ptr @ts_alloc(i64 {size})"));
        if let Some(k) = self.eager_kind_word(owner) {
            let kp = self.t();
            self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {dst}, i64 -4"));
            self.line_fmt(format_args!("store i32 {k}, ptr {kp}"));
        }
        self.line_fmt(format_args!(
            "call void @llvm.memcpy.p0.p0.i64(ptr align 8 {dst}, ptr align 8 %p, i64 {size}, i1 false)"
        ));
        self.intrinsics.insert(
            "declare void @llvm.memcpy.p0.p0.i64(ptr nocapture writeonly, ptr nocapture readonly, i64, i1 immarg)"
                .to_string(),
        );
        // Before the fields, so a value that reaches itself finds the copy
        // half built rather than making a second one for ever.
        if memo {
            self.line_fmt(format_args!("call void @ts_clone_add(ptr %memo, ptr %p, ptr {dst})"));
        }
        for (i, ty, cell) in fields {
            // A cell is a box the closure conversion made, which nothing
            // crossable holds; leaving the copied pointer alone would be a
            // second owner of one cell, so this refuses to be silent about it.
            debug_assert!(!cell, "a crossable layout has no cells in it");
            let src = self.field_ptr("%p", i, owner);
            let v = self.t();
            self.line_fmt(format_args!("{v} = load ptr, ptr {src}"));
            let f = self.clone_symbol(&ty);
            let c = self.t();
            self.line_fmt(format_args!("{c} = call ptr {f}(ptr {v}, ptr %memo)"));
            let dp = self.field_ptr(&dst, i, owner);
            self.line_fmt(format_args!("store ptr {c}, ptr {dp}"));
        }
        self.line_fmt(format_args!("ret ptr {dst}"));
    }

    /// The `kind` word a closure of this lambda is allocated with: the
    /// closure layout's number where the lambda is in a cycle component, and
    /// none otherwise, so a listener that captures a counter is added and
    /// removed without the collector seeing it, as a closure the runtime
    /// builds already is.
    fn closure_kind_word(&self, func: &str) -> Option<u32> {
        if let Some(id) = self.cyclic.of(&FieldOwner::Closure) {
            if self.cyclic.closure_traced(func) {
                Some(TS_OBJ_PLAIN | (id << 8) | TS_TRACED)
            } else if self.cyclic.closure_lazy(func) || self.closure_inline_lid.is_some() {
                Some(TS_OBJ_PLAIN | (id << 8))
            } else {
                None
            }
        } else {
            self.closure_inline_lid.map(|clid| TS_OBJ_PLAIN | (clid << 8))
        }
    }

    /// The `kind` word a value of this layout is allocated with.
    ///
    /// `ts_alloc` writes `TS_OBJ_PLAIN` already, so this is only stored where
    /// it differs: a member of a discriminated union carries which one it is,
    /// a layout the cycle collector can walk carries its number and the bit
    /// that says the number is there, and a layout a narrower slot may hold
    /// carries its number so the slot can release it as what it is. Nothing
    /// else pays for any of the three.
    fn kind_word(&self, owner: &FieldOwner) -> Option<u32> {
        self.kind_word_inner(owner, true)
    }

    /// The `kind` word with `TS_TRACED` set eagerly even for lazy layouts,
    /// used where fields are populated outside guarded MIR stores (clones,
    /// N-API deserialization, runtime-constructed `Error` layouts).
    fn eager_kind_word(&self, owner: &FieldOwner) -> Option<u32> {
        self.kind_word_inner(owner, false)
    }

    fn kind_word_inner(&self, owner: &FieldOwner, allow_lazy: bool) -> Option<u32> {
        let owner = &self.representative(owner);
        let union_member =
            self.a.unions.iter().any(|u| u.members.iter().any(|(_, m)| m == owner));
        let traced = self.cyclic.of(owner);
        // And a layout that may be released through a narrower one, or is
        // the narrower one: `layout_drop_body` reads the number back to run
        // the release the value actually needs.
        let widened = matches!(owner, FieldOwner::Shape(i) if self.a.widened_layout(*i));
        // And every layout and class, now that a method reads its `this`
        // through whichever view its object has: the number is what says
        // which object that is.
        let numbered = matches!(owner, FieldOwner::Shape(_) | FieldOwner::Class(_));
        if !union_member && traced.is_none() && !widened && !numbered {
            return None;
        }
        // One numbering for both, which is what `Analysis::layout_id` is: a
        // shape and a tuple are their own index and a class takes one past
        // every shape, so a layout that is both traced and a union member
        // carries a number that means the same thing to the collector's table
        // and to the tag the builder compares against.
        let id = traced.or_else(|| self.layout_id(owner)).unwrap_or(0);
        // Nineteen bits, `TS_ID_MASK`: the one above them is `TS_OLD`.
        debug_assert!(id < 1 << 19, "layout number {id} does not fit the kind word");
        let lazy = allow_lazy
            && (matches!(owner, FieldOwner::Shape(i) if self.cyclic.is_lazy_shape(*i))
                || matches!(owner, FieldOwner::Class(c) if self.cyclic.is_lazy_class(c))
                || matches!(owner, FieldOwner::Env(e) if self.cyclic.is_guarded_env(*e)));
        let flag = if traced.is_some() && !lazy { TS_TRACED } else { 0 };
        Some(TS_OBJ_PLAIN | (id << 8) | flag)
    }

    /// A closure's one traced child: the environment it captured.
    ///
    /// Read through `%TsClosure` rather than from a field list, because the
    /// other two words are its code and its environment's release and neither
    /// is a reference. A closure the runtime made carries no layout number at
    /// all, so nothing reaches this for one of those.
    fn closure_trace_body(&mut self) -> String {
        self.rt_used("ts_function_property_prototype_child");
        self.rt_used("ts_function_property_map_child");
        let sym = trace_symbol(&FieldOwner::Closure);
        let sec = self.cold_section();
        format!("\ndefine internal void @{sym}(ptr %h, ptr %t) #0{sec} {{\nentry:\n  %object = getelementptr inbounds i8, ptr %h, i64 {TS_HDR}\n  %envslot = getelementptr inbounds %TsClosure, ptr %object, i32 0, i32 1\n  %env = load ptr, ptr %envslot\n  %absent = icmp eq ptr %env, null\n  br i1 %absent, label %properties, label %environment\nenvironment:\n  %header = getelementptr inbounds i8, ptr %env, i64 -{TS_HDR}\n  call void @tsi_trace_push(ptr %t, ptr %header)\n  br label %properties\nproperties:\n  %map = call ptr @ts_function_property_map_child(ptr %object)\n  call void @tsi_trace_push(ptr %t, ptr %map)\n  %prototype = call ptr @ts_function_property_prototype_child(ptr %object)\n  call void @tsi_trace_push(ptr %t, ptr %prototype)\n  ret void\n}}\n")
    }

    /// The environment is always traced; a property map may be untraced.
    fn closure_crelease_body(&mut self) -> String {
        let sym = crelease_symbol(&FieldOwner::Closure);
        let saved = std::mem::take(&mut self.body);
        let saved_tmp = std::mem::replace(&mut self.tmp, 0);
        self.line_fmt(format_args!("%object = getelementptr inbounds i8, ptr %h, i64 {TS_HDR}"));
        self.rt_used("ts_function_property_release_white");
        self.line("call void @ts_function_property_release_white(ptr %object)");
        self.line("ret void");
        let body = std::mem::replace(&mut self.body, saved);
        self.tmp = saved_tmp;
        let sec = self.cold_section();
        format!("\ndefine internal void @{sym}(ptr %h) optsize minsize cold #0{sec} {{\nentry:\n{body}}}\n")
    }

    /// What a value the collector proved unreachable still has to let go of.
    ///
    /// The children the traversal followed are already accounted for: the trial
    /// decrement took the reference this value held to each of them, and every
    /// one is on the same list. What is left is everything else it holds, which
    /// is why a cycle of objects holding strings does not take the strings with
    /// it.
    ///
    /// The block is not freed here. Every doomed value lets go first and the
    /// blocks go back afterwards, because deciding what an array still holds
    /// means reading its elements, and a value freed earlier in the same sweep
    /// is one of the things it would be reading.
    fn layout_cyclic_release_body(&mut self, owner: &FieldOwner) -> String {
        if matches!(owner, FieldOwner::Closure) {
            return self.closure_crelease_body();
        }
        let sym = crelease_symbol(owner);
        let (fields, size) = self.layout_fields(owner);
        let saved = std::mem::take(&mut self.body);
        let saved_tmp = std::mem::replace(&mut self.tmp, 0);
        let prev_compact = std::mem::replace(&mut self.compact_rc, true);

        self.rt_used("ts_free");
        let obj = self.t();
        self.line_fmt(format_args!("{obj} = getelementptr inbounds i8, ptr %h, i64 {TS_HDR}"));
        for (i, ty, cell) in fields {
            let followed = self.cyclic.followed_child(owner, i, &ty, cell).is_some();
            if !cell && followed {
                // The one slot whose value decides rather than its type. A
                // closure the compiler made carries a layout number and the
                // trial decrement took its reference; one the runtime made,
                // which is what `new Promise` hands its `resolve`, carries
                // none and it did not. That is the same question an array
                // already asks of each element, asked here for the same
                // reason.
                let fp = self.field_ptr(&obj, i, owner);
                let v = self.t();
                self.line_fmt(format_args!("{v} = load ptr, ptr {fp}"));
                self.release_unless_doomed(&v, &ty, false);
                continue;
            }
            // A cell the walk goes through is on the same list when doomed,
            // and the trial decrement already took this value's reference.
            if cell && followed {
                let fp = self.field_ptr(&obj, i, owner);
                let v = self.t();
                self.line_fmt(format_args!("{v} = load ptr, ptr {fp}"));
                self.release_unless_doomed(&v, &ty, true);
                continue;
            }
            let fp = self.field_ptr(&obj, i, owner);
            let v = self.t();
            self.line_fmt(format_args!("{v} = load ptr, ptr {fp}"));
            if cell {
                self.emit_cell_release(&v, &ty);
            } else {
                self.emit_release(&v, &ty);
            }
        }
        let _ = size;
        self.line("ret void");

        let body = std::mem::replace(&mut self.body, saved);
        self.tmp = saved_tmp;
        self.compact_rc = prev_compact;
        let sec = self.cold_section();
        format!("\ndefine internal void @{sym}(ptr %h) optsize minsize cold #0{sec} {{\nentry:\n{body}}}\n")
    }

    /// Decode the collector's child metadata without a runtime call. Tagged
    /// values use the same two bits per tag as `tsi_child_of` in the runtime.
    fn child_header(&mut self, value: &str, child: u32) -> String {
        if child == crate::own::cycles::CHILD_HEAD { return value.to_string(); }
        if child == crate::own::cycles::CHILD_OBJECT {
            let header = self.t();
            self.line_fmt(format_args!("{header} = getelementptr inbounds i8, ptr {value}, i64 -{TS_HDR}"));
            return header;
        }
        let word = self.t();
        self.line_fmt(format_args!("{word} = ptrtoint ptr {value} to i64"));
        let tag = self.t();
        self.line_fmt(format_args!("{tag} = and i64 {word}, 7"));
        let twice = self.t();
        self.line_fmt(format_args!("{twice} = shl i64 {tag}, 1"));
        let shift = self.t();
        self.line_fmt(format_args!("{shift} = add i64 {twice}, 2"));
        let shifted = self.t();
        self.line_fmt(format_args!("{shifted} = lshr i64 {child}, {shift}"));
        let kind = self.t();
        self.line_fmt(format_args!("{kind} = and i64 {shifted}, 3"));
        let bare = self.t();
        self.line_fmt(format_args!("{bare} = and i64 {word}, -8"));
        let object = self.t();
        self.line_fmt(format_args!("{object} = icmp eq i64 {kind}, 1"));
        let offset = self.t();
        self.line_fmt(format_args!("{offset} = select i1 {object}, i64 {TS_HDR}, i64 0"));
        let address = self.t();
        self.line_fmt(format_args!("{address} = sub i64 {bare}, {offset}"));
        let pointer = self.t();
        self.line_fmt(format_args!("{pointer} = inttoptr i64 {address} to ptr"));
        let present = self.t();
        self.line_fmt(format_args!("{present} = icmp ne i64 {bare}, 0"));
        let counted = self.t();
        self.line_fmt(format_args!("{counted} = icmp ne i64 {kind}, 0"));
        let active = self.t();
        self.line_fmt(format_args!("{active} = and i1 {present}, {counted}"));
        let header = self.t();
        self.line_fmt(format_args!("{header} = select i1 {active}, ptr {pointer}, ptr null"));
        header
    }

    /// Release a child unless the collection running now doomed it too,
    /// which its colour answers. A cell is released as one.
    fn release_unless_doomed(&mut self, v: &str, ty: &Ty, cell: bool) {
        let null = self.t();
        self.line_fmt(format_args!("{null} = icmp eq ptr {v}, null"));
        let n = self.tmp;
        self.line_fmt(format_args!("br i1 {null}, label %cs{n}, label %ca{n}"));
        let _ = writeln!(self.body, "ca{n}:");
        let (hdr, tagged) = if cell {
            let h = self.t();
            self.line_fmt(format_args!("{h} = getelementptr inbounds i8, ptr {v}, i64 -{TS_HDR}"));
            (h, false)
        } else {
            let child = self.cyclic.traced_child(ty).expect("a potentially traced child");
            (self.child_header(v, child), child & 3 == crate::own::cycles::CHILD_TAGGED)
        };
        if tagged {
            let none = self.t();
            self.line_fmt(format_args!("{none} = icmp eq ptr {hdr}, null"));
            self.line_fmt(format_args!("br i1 {none}, label %cr{n}, label %ck{n}"));
            let _ = writeln!(self.body, "ck{n}:");
        }
        // Doomed is gray, a colour only a value the running collection
        // walked carries, so the header answers without a call.
        let kp = self.t();
        self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {hdr}, i64 4"));
        let kind = self.t();
        self.line_fmt(format_args!("{kind} = load i32, ptr {kp}"));
        let colour = self.t();
        self.line_fmt(format_args!("{colour} = and i32 {kind}, {}", TS_COLOUR_MASK as i32));
        let gray = self.t();
        self.line_fmt(format_args!("{gray} = icmp eq i32 {colour}, {}", TS_GRAY as i32));
        self.line_fmt(format_args!("br i1 {gray}, label %cs{n}, label %cr{n}"));
        let _ = writeln!(self.body, "cr{n}:");
        if cell {
            self.emit_cell_release(v, ty);
        } else {
            self.emit_release(v, ty);
        }
        self.line_fmt(format_args!("br label %cs{n}"));
        let _ = writeln!(self.body, "cs{n}:");
    }

    /// The table the collector indexes by the number in a value's `kind` word.
    ///
    /// Empty for a program with no cyclic layout, which is nearly all of them,
    /// and then the collector's own symbols are weak and resolve to nothing.
    fn trace_table(&mut self) -> String {
        if self.cyclic.is_empty() {
            return String::new();
        }
        let table = self.cyclic.table.clone();
        let mut bodies = String::new();
        let mut field_descs: Vec<String> = Vec::new();
        struct TraceMeta {
            trace_fn: Option<String>,
            crel: String,
            size: u64,
            start: usize,
            count: usize,
            flags: u32,
        }
        let mut meta: Vec<Option<TraceMeta>> = Vec::new();
        let mut crel_dedup: HashMap<CrelDedupKey, String> = HashMap::default();
        for (slot_id, slot) in table.iter().enumerate() {
            match slot {
                Some(owner) => {
                    let flags = u32::from(self.cyclic.is_immutable_id(slot_id));
                    let (fields, size) = self.layout_fields(owner);
                    if matches!(owner, FieldOwner::Closure) {
                        bodies.push_str(&self.layout_cyclic_release_body(owner));
                        bodies.push_str(&self.closure_trace_body());
                        meta.push(Some(TraceMeta {
                            trace_fn: Some(trace_symbol(owner)),
                            crel: crelease_symbol(owner),
                            size,
                            start: 0,
                            count: 0,
                            flags: 0,
                        }));
                    } else {
                        let crel_key: Option<CrelDedupKey> = fields
                            .iter()
                            .map(|(i, ty, cell)| {
                                let off = self.field_byte_offset(owner, *i)?;
                                let followed = self.cyclic.followed_child(owner, *i, ty, *cell);
                                let sig = self.release_sig(ty, *cell).unwrap_or_default();
                                Some((off, followed, sig))
                            })
                            .collect();
                        let crel = if let Some(key) = crel_key {
                            if let Some(existing) = crel_dedup.get(&key) {
                                existing.clone()
                            } else {
                                let sym = crelease_symbol(owner);
                                crel_dedup.insert(key, sym.clone());
                                bodies.push_str(&self.layout_cyclic_release_body(owner));
                                sym
                            }
                        } else {
                            bodies.push_str(&self.layout_cyclic_release_body(owner));
                            crelease_symbol(owner)
                        };
                        let start = field_descs.len();
                        let ll_ty = self.layout_name(owner);
                        for (i, ty, cell) in fields {
                            let Some(child) = self.cyclic.followed_child(owner, i, &ty, cell) else { continue };
                            let idx = self.struct_slot(owner, i);
                            field_descs.push(format!(
                                "{{ i32, i32 }} {{ i32 ptrtoint (ptr getelementptr inbounds ({ll_ty}, ptr null, i32 0, i32 {idx}) to i32), i32 {child} }}"
                            ));
                        }
                        let count = field_descs.len() - start;
                        meta.push(Some(TraceMeta {
                            trace_fn: None,
                            crel,
                            size,
                            start,
                            count,
                            flags,
                        }));
                    }
                }
                None => meta.push(None),
            }
        }
        let total_fields = field_descs.len();
        let mut rows: Vec<String> = Vec::with_capacity(meta.len());
        for entry in meta {
            match entry {
                Some(TraceMeta { trace_fn, crel, size, start, count, flags }) => {
                    let trace_ptr = match trace_fn {
                        Some(sym) => format!("ptr @{sym}"),
                        None => "ptr null".to_string(),
                    };
                    let fields_ptr = if count == 0 {
                        "ptr null".to_string()
                    } else {
                        format!(
                            "ptr getelementptr inbounds ([{total_fields} x {{ i32, i32 }}], ptr @tsi_trace_fields, i64 0, i64 {start})"
                        )
                    };
                    rows.push(format!(
                        "{{ ptr, ptr, i64, ptr, i32, i32 }} {{ {trace_ptr}, ptr @{crel}, i64 {size}, {fields_ptr}, i32 {count}, i32 {flags} }}"
                    ));
                }
                None => rows.push("{ ptr, ptr, i64, ptr, i32, i32 } zeroinitializer".to_string()),
            }
        }
        let fields_global = if total_fields == 0 {
            String::new()
        } else {
            format!(
                "\n@tsi_trace_fields = internal constant [{total_fields} x {{ i32, i32 }}] [{}]\n",
                field_descs.join(", ")
            )
        };
        format!(
            "{bodies}{fields_global}\n@tsi_trace_table = constant [{n} x {{ ptr, ptr, i64, ptr, i32, i32 }}] [{rows}]\n\
             @tsi_trace_count = constant i32 {n}\n",
            n = rows.len(),
            rows = rows.join(", ")
        )
    }

    /// Releasing a union means releasing whichever member it holds, and which
    /// one that is comes from the tag in the object's `kind` word. The members
    /// are separate layouts with separate releases, so this is a switch over
    /// them rather than a field walk.
    ///
    /// The count is not touched here: each member's release does that, so a
    /// union whose count has not reached zero decrements exactly once.
    fn union_drop_body(&mut self, union: u32) -> String {
        let sym = drop_symbol(&FieldOwner::Union(union));
        let members: Vec<FieldOwner> = self
            .a
            .union_arms(union)
            .into_iter()
            .filter_map(|(_, layout, member)| {
                let keep = layout == member
                    || !matches!(layout, FieldOwner::Shape(w) if !self.shape_live(w));
                keep.then_some(layout)
            })
            .collect();
        let drops: Vec<(u32, String)> = members
            .iter()
            .filter_map(|m| self.layout_id(m).map(|id| (id, self.layout_drop(m))))
            .collect();

        let saved = std::mem::take(&mut self.body);
        let saved_tmp = std::mem::replace(&mut self.tmp, 0);

        let null = self.t();
        self.line_fmt(format_args!("{null} = icmp eq ptr %p, null"));
        self.line_fmt(format_args!("br i1 {null}, label %done, label %live"));
        self.body.push_str("live:\n");
        let kp = self.t();
        self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr %p, i64 -4"));
        let kind = self.t();
        self.line_fmt(format_args!("{kind} = load i32, ptr {kp}"));
        // The number alone: a member the cycle collector walks carries a flag
        // above it, and read with that the switch finds no arm and lets go of
        // nothing.
        let shifted = self.t();
        self.line_fmt(format_args!("{shifted} = lshr i32 {kind}, 8"));
        let tag = self.t();
        self.line_fmt(format_args!("{tag} = and i32 {shifted}, 524287"));
        let arms: Vec<String> = drops
            .iter()
            .map(|(m, _)| format!("i32 {m}, label %m{m}"))
            .collect();
        // The default is unreachable: the tag was written by the allocation of
        // a member and nothing else can be here.
        self.line_fmt(format_args!(
            "switch i32 {tag}, label %done [ {} ]",
            arms.join(" ")
        ));
        for (m, d) in &drops {
            let _ = writeln!(self.body, "m{m}:");
            self.line_fmt(format_args!("call void @{d}(ptr %p)"));
            self.line("br label %done");
        }
        self.body.push_str("done:\n");
        self.line("ret void");

        let body = std::mem::replace(&mut self.body, saved);
        self.tmp = saved_tmp;
        format!("\ndefine internal void @{sym}(ptr %p) optsize minsize #0 {{\nentry:\n{body}}}\n")
    }

    /// Releasing a sum is releasing whatever is in its cell and then handing
    /// the cell back.
    ///
    /// Which member is in there comes from the same `kind` word a
    /// discriminated union reads, so this is a switch too. The difference is
    /// that a member here is a value rather than a layout: the arm loads it
    /// and runs that type's release, and every arm then frees the eight bytes,
    /// because the cell is this sum's and not the member's.
    ///
    /// A member that is not counted needs no arm at all, so a
    /// `string | number` is one test and a free.
    fn sum_drop_body(&mut self, owner: &FieldOwner) -> String {
        let sym = drop_symbol(owner);
        let of = match owner {
            FieldOwner::Sum(u) => Ty::Sum(*u),
            _ => Ty::Unknown,
        };
        self.tagged_counting_body(&sym, &of, false)
    }

    /// The retain for a tagged value, as one increment rather than a switch.
    ///
    /// Every `dup` the runtime has is the same three lines: skip a null, skip a
    /// count that says persistent, increment. What separates them is only where
    /// the count sits, and there are two answers, field zero for a value the
    /// runtime lays out and the eight bytes before the pointer for one the
    /// compiler does. So the tag selects an offset and the arms collapse into a
    /// single load and store with no call in them.
    ///
    /// Tags are handed out counted-last, so which members need an increment and
    /// which keep their count behind the pointer are each one comparison rather
    /// than a lookup, and both fold away where the class is empty.
    ///
    /// Usually the first of those is not emitted at all. Every value a sum can
    /// hold that is not counted is either the null pointer or a singleton whose
    /// count reads zero, so the null test and the persistent test already
    /// answer for them, and what is left is the same load, compare and store
    /// every other value in the compiler pays. Only a member that is a pointer
    /// to something uncounted needs the class asked about.
    ///
    /// This is the shape `--rc-check` cannot use: the validation it exists for
    /// lives inside those helpers, so a checked build keeps calling them.
    fn tagged_retain_body(&mut self, sym: &str, all: &[(Ty, crate::ty::SumSlot, u8)]) -> String {
        let (counted, before) = crate::ty::sum_thresholds(all);
        if counted == 8 {
            return format!("\ndefine internal void @{sym}(ptr %p) #0 {{\nentry:\n  ret void\n}}\n");
        }
        // A member below the threshold that is neither a singleton nor the
        // absent pointer holds an address whose first word is not a count, so
        // that one has to be asked about rather than read.
        let ask =
            all.iter().any(|(_, slot, tag)| {
                *tag < counted
                    && !matches!(slot, crate::ty::SumSlot::Null | crate::ty::SumSlot::Bool)
            });

        let z = self.t();
        self.line_fmt(format_args!("{z} = ptrtoint ptr %p to i64"));
        let tag = self.t();
        self.line_fmt(format_args!("{tag} = and i64 {z}, 7"));
        let bare = self.t();
        self.line_fmt(format_args!("{bare} = and i64 {z}, -8"));
        // `undefined` is the null pointer, and a member that is a pointer is
        // allowed to be one, so this is the test every `dup` in the runtime
        // begins with.
        let nn = self.t();
        self.line_fmt(format_args!("{nn} = icmp ne i64 {bare}, 0"));
        // A number held in the word is the one word with the top bit set, and
        // has no count to take.
        let nn = if self.num_inline() && all.iter().any(|(_, slot, _)| *slot == crate::ty::SumSlot::Box) {
            let cell = self.t();
            self.line_fmt(format_args!("{cell} = icmp sge i64 {z}, 0"));
            let both = self.t();
            self.line_fmt(format_args!("{both} = and i1 {nn}, {cell}"));
            both
        } else {
            nn
        };
        let ok = if ask {
            let isc = self.t();
            self.line_fmt(format_args!("{isc} = icmp uge i64 {tag}, {counted}"));
            let both = self.t();
            self.line_fmt(format_args!("{both} = and i1 {isc}, {nn}"));
            both
        } else {
            nn
        };
        self.line_fmt(format_args!("br i1 {ok}, label %live, label %done"));

        self.body.push_str("live:\n");
        // And the same for where the count sits. Where every counted member
        // agrees, which is most sums, this is a constant and folds away.
        let at = if before == 8 {
            bare
        } else if before == counted {
            let at = self.t();
            self.line_fmt(format_args!("{at} = add i64 {bare}, -{TS_HDR}"));
            at
        } else {
            let ish = self.t();
            self.line_fmt(format_args!("{ish} = icmp uge i64 {tag}, {before}"));
            let off = self.t();
            self.line_fmt(format_args!("{off} = select i1 {ish}, i64 -{TS_HDR}, i64 0"));
            let at = self.t();
            self.line_fmt(format_args!("{at} = add i64 {bare}, {off}"));
            at
        };
        let rcp = self.t();
        self.line_fmt(format_args!("{rcp} = inttoptr i64 {at} to ptr"));
        let rc = self.t();
        self.line_fmt(format_args!("{rc} = load i32, ptr {rcp}"));
        // Zero is `TS_RC_PERSISTENT`, which is what a static and a value the
        // escape analysis left on the frame both carry, and neither is counted.
        let pers = self.t();
        self.line_fmt(format_args!("{pers} = icmp eq i32 {rc}, 0"));
        self.line_fmt(format_args!("br i1 {pers}, label %done, label %counted"));

        // A count below zero is one two threads share, held as its negation
        // and taken atomically, as `tsi_rc_dup_read` does: a string a
        // message carried to a worker is one. Adding to it released it.
        self.body.push_str("counted:\n");
        let own = self.t();
        self.line_fmt(format_args!("{own} = icmp sgt i32 {rc}, 0"));
        self.line_fmt(format_args!("br i1 {own}, label %bump, label %shared, !prof !{MD_WARM}"));

        self.body.push_str("bump:\n");
        let next = self.t();
        self.line_fmt(format_args!("{next} = add i32 {rc}, 1"));
        self.line_fmt(format_args!("store i32 {next}, ptr {rcp}"));
        self.line("br label %done");

        self.body.push_str("shared:\n");
        let was = self.t();
        self.line_fmt(format_args!("{was} = atomicrmw sub ptr {rcp}, i32 1 monotonic"));
        self.line("br label %done");

        self.body.push_str("done:\n");
        self.line("ret void");

        format!("\ndefine internal void @{sym}(ptr %p) #0 {{\nentry:\n{}}}\n", self.body)
    }

    /// The release or the retain for a tagged value, as a switch on its tag.
    ///
    /// A sum is a pointer whose low three bits say which member it holds, so
    /// what has to happen is the member's own: a `string` member is a string
    /// and is released as one, and there is no cell of its own to give back.
    /// Only a `number` has one, because it needed all sixty-four bits.
    ///
    /// A member that is not counted has no arm at all, so a
    /// `boolean | undefined` is one test and nothing else.
    fn tagged_counting_body(&mut self, sym: &str, of: &Ty, retain: bool) -> String {
        let slots = self.a.tagged_slots(of).unwrap_or_default();
        let live: Vec<(u8, crate::ty::SumSlot, Ty)> = slots
            .into_iter()
            .filter(|(m, slot, _)| {
                *slot == crate::ty::SumSlot::Box || crate::mir::rc_managed(m)
            })
            .map(|(m, slot, tag)| (tag, slot, m))
            .collect();

        let saved = std::mem::take(&mut self.body);
        let saved_tmp = std::mem::replace(&mut self.tmp, 0);
        let prev_compact = std::mem::replace(&mut self.compact_rc, !retain && *of != Ty::Unknown);

        // A retain is one increment whatever member is inside, so it does not
        // need the switch a release does. Every `dup` in the runtime is the
        // same three lines and differs only in where the count sits, so the
        // tag picks an offset rather than a call and the arms collapse.
        if retain && !self.rc_check {
            let all: Vec<(Ty, crate::ty::SumSlot, u8)> =
                self.a.tagged_slots(of).unwrap_or_default();
            let text = self.tagged_retain_body(sym, &all);
            self.body = saved;
            self.tmp = saved_tmp;
            self.compact_rc = prev_compact;
            return text;
        }

        let skip_inline_early = !retain
            && !self.rc_check
            && self.num_inline()
            && live.iter().any(|(_, slot, _)| *slot == crate::ty::SumSlot::Box);

        if live.is_empty() {
            self.line("br label %done");
        } else {
            let z = if skip_inline_early {
                // `undefined` is 0 and an inline number has its sign bit set
                // (`z < 0`); every valid heap or static pointer has `z > 0`, so
                // one signed compare skips both before touching the tag switch.
                let z = self.t();
                self.line_fmt(format_args!("{z} = ptrtoint ptr %p to i64"));
                let skip = self.t();
                self.line_fmt(format_args!("{skip} = icmp sle i64 {z}, 0"));
                self.line_fmt(format_args!("br i1 {skip}, label %done, label %live"));
                self.body.push_str("live:\n");
                z
            } else {
                let null = self.t();
                self.line_fmt(format_args!("{null} = icmp eq ptr %p, null"));
                self.line_fmt(format_args!("br i1 {null}, label %done, label %live"));
                self.body.push_str("live:\n");
                let z = self.t();
                self.line_fmt(format_args!("{z} = ptrtoint ptr %p to i64"));
                z
            };
            let tag = self.t();
            self.line_fmt(format_args!("{tag} = and i64 {z}, 7"));
            let arms: Vec<String> =
                live.iter().map(|(t, _, _)| format!("i64 {t}, label %held{t}")).collect();
            self.line_fmt(format_args!("switch i64 {tag}, label %done [ {} ]", arms.join(" ")));
            for (t, slot, m) in &live {
                let _ = writeln!(self.body, "held{t}:");
                let bare = self.untag("%p");
                if *slot == crate::ty::SumSlot::Box {
                    // A number held in the word has no cell to count.
                    if self.num_inline() && !skip_inline_early {
                        let cell = self.t();
                        self.line_fmt(format_args!("{cell} = icmp sge i64 {z}, 0"));
                        self.line_fmt(format_args!("br i1 {cell}, label %cell{t}, label %done"));
                        let _ = writeln!(self.body, "cell{t}:");
                    }
                    // The cell holds a `number`, which is not counted; what has
                    // to go back is the eight bytes.
                    if retain {
                        self.rt_used("ts_obj_dup");
                        self.line_fmt(format_args!("call void @ts_obj_dup(ptr {bare})"));
                    } else {
                        self.rt_used("ts_free");
                        let last = self.emit_obj_release(&bare, true);
                        let keep = format!("keep{t}");
                        self.line_fmt(format_args!("br i1 {last}, label %free{t}, label %{keep}"));
                        let _ = writeln!(self.body, "free{t}:");
                        self.line_fmt(format_args!("call void @ts_free(ptr {bare}, i64 8)"));
                        self.line("br label %done");
                        let _ = writeln!(self.body, "{keep}:");
                    }
                } else if *slot == crate::ty::SumSlot::Desc {
                    // The box owns what it describes, so its release is one
                    // function for the whole program rather than an arm per
                    // type here: which type is in there is the box's own
                    // question and is answered by the id it carries.
                    if retain {
                        self.rt_used("ts_obj_dup");
                        self.line_fmt(format_args!("call void @ts_obj_dup(ptr {bare})"));
                    } else if *of == Ty::Unknown {
                        let has_plain = self.has_inline_desc() || self.has_unwrapped_witnesses();
                        let dnull = self.t();
                        self.line_fmt(format_args!("{dnull} = icmp eq ptr {bare}, null"));
                        self.line_fmt(format_args!(
                            "br i1 {dnull}, label %done, label %dnn{t}, !prof !{MD_COLD}"
                        ));
                        let _ = writeln!(self.body, "dnn{t}:");
                        if has_plain {
                            let kpp = self.t();
                            self.line_fmt(format_args!(
                                "{kpp} = getelementptr inbounds i8, ptr {bare}, i64 -4"
                            ));
                            let kind0 = self.t();
                            self.line_fmt(format_args!("{kind0} = load i32, ptr {kpp}"));
                            let ktag = self.t();
                            self.line_fmt(format_args!("{ktag} = and i32 {kind0}, 255"));
                            let is_plain = self.t();
                            self.line_fmt(format_args!(
                                "{is_plain} = icmp eq i32 {ktag}, {TS_OBJ_PLAIN}"
                            ));
                            self.line_fmt(format_args!(
                                "br i1 {is_plain}, label %dplain{t}, label %dboxed{t}, !prof !{MD_WARM}"
                            ));
                            let _ = writeln!(self.body, "dplain{t}:");
                            if !self.rc_check {
                                let hp = self.t();
                                self.line_fmt(format_args!(
                                    "{hp} = getelementptr inbounds i8, ptr {bare}, i64 -{TS_HDR}"
                                ));
                                let rc = self.t();
                                self.line_fmt(format_args!("{rc} = load i32, ptr {hp}"));
                                let many = self.t();
                                self.line_fmt(format_args!("{many} = icmp sgt i32 {rc}, 1"));
                                self.line_fmt(format_args!(
                                    "br i1 {many}, label %dpfast{t}, label %dpnotmany{t}, !prof !{MD_WARM}"
                                ));
                                let _ = writeln!(self.body, "dpfast{t}:");
                                let less = self.t();
                                self.line_fmt(format_args!("{less} = sub i32 {rc}, 1"));
                                self.line_fmt(format_args!("store i32 {less}, ptr {hp}"));
                                let watched = self.t();
                                self.line_fmt(format_args!(
                                    "{watched} = and i32 {kind0}, {}",
                                    (TS_TRACED | TS_BUFFERED) as i32
                                ));
                                let needs_cycle = self.t();
                                self.line_fmt(format_args!(
                                    "{needs_cycle} = icmp eq i32 {watched}, {}",
                                    TS_TRACED as i32
                                ));
                                self.line_fmt(format_args!(
                                    "br i1 {needs_cycle}, label %dpbuf{t}, label %done, !prof !{MD_COLD}"
                                ));
                                let _ = writeln!(self.body, "dpbuf{t}:");
                                if let Some(clid) = self.closure_inline_lid {
                                    let sh = self.t();
                                    self.line_fmt(format_args!("{sh} = lshr i32 {kind0}, 8"));
                                    let lid = self.t();
                                    self.line_fmt(format_args!("{lid} = and i32 {sh}, 524287"));
                                    let is_clo = self.t();
                                    self.line_fmt(format_args!("{is_clo} = icmp eq i32 {lid}, {clid}"));
                                    self.line_fmt(format_args!(
                                        "br i1 {is_clo}, label %dpbufclo{t}, label %dpbufobj{t}"
                                    ));
                                    let _ = writeln!(self.body, "dpbufclo{t}:");
                                    self.line_fmt(format_args!(
                                        "tail call void @tsi_closure_maybe_buffer(ptr {bare})"
                                    ));
                                    self.line("ret void");
                                    let _ = writeln!(self.body, "dpbufobj{t}:");
                                }
                                self.rt_used("tsi_cycle_candidate");
                                self.line_fmt(format_args!(
                                    "tail call void @tsi_cycle_candidate(ptr {hp})"
                                ));
                                self.line("ret void");
                                let _ = writeln!(self.body, "dpnotmany{t}:");
                                let pers = self.t();
                                self.line_fmt(format_args!("{pers} = icmp eq i32 {rc}, 0"));
                                self.line_fmt(format_args!(
                                    "br i1 {pers}, label %done, label %dpslow{t}, !prof !{MD_COLD}"
                                ));
                                let _ = writeln!(self.body, "dpslow{t}:");
                            }
                            self.line_fmt(format_args!("tail call void @tsi_plain_drop(ptr {bare})"));
                            self.line("ret void");
                            let _ = writeln!(self.body, "dboxed{t}:");
                        }
                        self.line_fmt(format_args!("tail call void @tsi_desc_boxed_drop(ptr {bare})"));
                        self.line("ret void");
                        continue;
                    } else {
                        self.line_fmt(format_args!("tail call void @ts.desc.drop(ptr {bare})"));
                        self.line("ret void");
                        continue;
                    }
                } else if retain {
                    self.emit_retain(&bare, m);
                } else if !self.rc_check && *of == Ty::Unknown && m.inner().is_str() {
                    // Most strings dropped through `unknown` are literals
                    // (`rc == 0`) or still held elsewhere (`rc > 1`); handle
                    // both inline so only the last release or a shared count
                    // calls into `ts_str_drop`.
                    self.rt_used("ts_str_drop");
                    let snull = self.t();
                    self.line_fmt(format_args!("{snull} = icmp eq ptr {bare}, null"));
                    self.line_fmt(format_args!("br i1 {snull}, label %done, label %snn{t}"));
                    let _ = writeln!(self.body, "snn{t}:");
                    let src = self.t();
                    self.line_fmt(format_args!("{src} = load i32, ptr {bare}"));
                    let spers = self.t();
                    self.line_fmt(format_args!("{spers} = icmp eq i32 {src}, 0"));
                    self.line_fmt(format_args!("br i1 {spers}, label %done, label %scnt{t}"));
                    let _ = writeln!(self.body, "scnt{t}:");
                    let smany = self.t();
                    self.line_fmt(format_args!("{smany} = icmp sgt i32 {src}, 1"));
                    self.line_fmt(format_args!("br i1 {smany}, label %sfast{t}, label %sslow{t}, !prof !{MD_WARM}"));
                    let _ = writeln!(self.body, "sfast{t}:");
                    let sless = self.t();
                    self.line_fmt(format_args!("{sless} = sub i32 {src}, 1"));
                    self.line_fmt(format_args!("store i32 {sless}, ptr {bare}"));
                    self.line("br label %done");
                    let _ = writeln!(self.body, "sslow{t}:");
                    self.line_fmt(format_args!("call void @ts_str_drop(ptr {bare})"));
                } else if drop_is(m, "ts_iface_drop") && !self.rc_check {
                    let view = match m.inner() {
                        Ty::Iface(v) => Some(*v),
                        _ => None,
                    };
                    self.emit_iface_release(&bare, view);
                } else {
                    self.emit_release(&bare, m);
                }
                self.line("br label %done");
            }
        }
        self.body.push_str("done:\n");
        self.line("ret void");

        let body = std::mem::replace(&mut self.body, saved);
        self.tmp = saved_tmp;
        self.compact_rc = prev_compact;
        let attrs = if sym == "ts.drop.Unknown" { "#0" } else { "optsize minsize #0" };
        format!("\ndefine internal void @{sym}(ptr %p) {attrs} {{\nentry:\n{body}}}\n")
    }

    /// A class in a hierarchy released through a function pointer needs one
    /// that dispatches, because slot zero of the vtable is the exact release
    /// and pointing at that would release a derived instance as a base.
    fn vdrop_body(&mut self, class: &str) -> String {
        let saved = std::mem::take(&mut self.body);
        let saved_tmp = std::mem::replace(&mut self.tmp, 0);
        let prev_compact = std::mem::replace(&mut self.compact_rc, false);
        let v = "%p".to_string();
        let ty = Ty::Class(class.to_string());
        self.emit_release(&v, &ty);
        self.line("ret void");
        let body = std::mem::replace(&mut self.body, saved);
        self.tmp = saved_tmp;
        self.compact_rc = prev_compact;
        format!("\ndefine internal void @ts.vdrop.C.{class}(ptr %p) optsize minsize #0 {{\nentry:\n{body}}}\n")
    }

    /// The counted fields of a layout, by index, and the layout's size.
    fn layout_fields(&self, owner: &FieldOwner) -> (Vec<(u32, Ty, bool)>, u64) {
        let pick = |fs: &[crate::infer::Field]| -> Vec<(u32, Ty, bool)> {
            fs.iter()
                .enumerate()
                .filter(|(_, f)| crate::own::table::runtime_counts(&f.ty))
                .map(|(i, f)| (i as u32, f.ty.clone(), false))
                .collect()
        };
        match owner {
            FieldOwner::Class(c) => match self.a.classes.get(c) {
                Some(info) => {
                    let mut fields = pick(&info.fields);
                    if let Some(rest) = crate::infer::class_rest_slot(self.a, c) {
                        fields.push((rest, crate::infer::rest_ty(), false));
                    }
                    (fields, self.class_size(c))
                }
                None => (Vec::new(), 8),
            },
            FieldOwner::Cell(t) => (vec![(0, t.clone(), false)], 8),
            FieldOwner::Tuple(i) => match self.a.shapes.get(*i as usize) {
                Some(sh) => (pick(&sh.fields), self.layout_size(owner)),
                None => (Vec::new(), 8),
            },
            FieldOwner::Shape(i) => {
                match self.a.shapes.get(*i as usize) {
                    Some(sh) => {
                        let mut fields = pick(&sh.fields);
                        // The record of what the type does not declare is the
                        // value's own, counted as any field holding one is.
                        if let Some(rest) = crate::infer::shape_rest_slot(self.a, *i) {
                            fields.push((rest, crate::infer::rest_ty(), false));
                        }
                        (fields, sh.size)
                    }
                    None => (Vec::new(), 8),
                }
            }
            FieldOwner::Env(i) => {
                let fs = self.envs.get(*i as usize);
                // A cell is an allocation whatever it holds, so it is always
                // released; a plain slot only when its type is counted.
                let fields = fs
                    .map(|fs| {
                        fs.iter()
                            .enumerate()
                            .filter(|(_, f)| f.cell || crate::own::table::runtime_counts(&f.ty))
                            .map(|(i, f)| (i as u32, f.ty.clone(), f.cell))
                            .collect()
                    })
                    .unwrap_or_default();
                (fields, self.layout_size(owner))
            }
            // A parked coroutine's frame owns everything it spilled, so
            // dropping the task releases them. Returning no fields here is
            // what leaked a frame's contents for every `await` that parked.
            FieldOwner::Frame(i) => {
                let fs = self.frames.get(*i as usize);
                let fields = fs
                    .map(|fs| {
                        fs.iter()
                            .enumerate()
                            .filter(|(_, f)| f.cell || crate::own::table::runtime_counts(&f.ty))
                            .map(|(i, f)| (i as u32, f.ty.clone(), f.cell))
                            .collect()
                    })
                    .unwrap_or_default();
                (fields, self.layout_size(owner))
            }
            // The runtime's closure layout has explicit tracing and release
            // code rather than a structural field list.
            FieldOwner::Closure => (Vec::new(), self.layout_size(owner)),
            // A union has no fields of its own: its release dispatches on the
            // tag and runs a member's, so nothing asks it for a layout.
            FieldOwner::Union(_) | FieldOwner::Sum(_) | FieldOwner::Unknown => {
                unreachable!("a union has no field layout")
            }
        }
    }

    fn cell_drop_body(&mut self, sym: &str, inner: &Ty) -> String {
        let saved = std::mem::take(&mut self.body);
        let saved_tmp = std::mem::replace(&mut self.tmp, 0);
        let prev_compact = std::mem::replace(&mut self.compact_rc, true);
        self.rt_used("ts_free");
        let last = self.emit_obj_release("%p", false);
        self.line_fmt(format_args!("br i1 {last}, label %free, label %done"));
        self.body.push_str("free:\n");
        if crate::own::table::runtime_counts(inner) {
            let v = self.t();
            self.line_fmt(format_args!("{v} = load ptr, ptr %p"));
            self.emit_release(&v, inner);
        }
        self.line("call void @ts_free(ptr %p, i64 8)");
        self.line("br label %done");
        self.body.push_str("done:\n");
        self.line("ret void");
        let body = std::mem::replace(&mut self.body, saved);
        self.tmp = saved_tmp;
        self.compact_rc = prev_compact;
        format!("\ndefine internal void @{sym}(ptr %p) optsize minsize #0 {{\nentry:\n{body}}}\n")
    }

    /// One release of a cell already loaded into `v`.
    ///
    /// A cell is eight bytes holding one value of `inner`, shared between a
    /// frame and the lambdas that captured it. Releasing it lets go of what it
    /// holds and then hands the block back.
    fn emit_cell_release(&mut self, v: &str, inner: &Ty) {
        if self.cyclic.traced_cell(inner) {
            let sym = self.layout_drop(&FieldOwner::Cell(inner.clone()));
            self.line_fmt(format_args!("call void @{sym}(ptr {v})"));
            return;
        }
        let sym = format!("ts.drop.Cell.{}", sanitise_ty(&format!("{inner}")));
        self.cells.insert(sym.clone(), inner.clone());
        self.line_fmt(format_args!("call void @{sym}(ptr {v})"));
    }

    /// Whether `ty` is an opaque runtime builtin type that no reachable code
    /// constructs, so every slot holding it is guaranteed null.
    fn dead_builtin(&self, ty: &Ty) -> bool {
        let Some(live) = &self.live_builtins else { return false };
        let inner = ty.inner();
        let base = match inner {
            Ty::Class(c) => crate::own::table::native_base(c),
            _ => None,
        };
        let check = base.as_ref().unwrap_or(inner);
        // Core runtime primitives (`ts_str_drop`, `ts_array_drop`, `ts_region_free`,
        // `ts_bigint_drop`, `ts_symbol_drop`) can be constructed by MIR ops
        // (`RValue::Array`, `RValue::RegionNew`, constants) rather than runtime
        // constructor calls, and carry zero extra code-size overhead.
        if matches!(
            check,
            Ty::RawJson
                | Ty::Arguments
                | Ty::DataView
                | Ty::Region
                | Ty::BigInt
                | Ty::Symbol
                | Ty::UniqueSym(_)
        ) {
            return false;
        }
        let Some(info) = crate::ty::builtin(check) else { return false };
        if live.contains(check) {
            return false;
        }
        // Builtin pairs can share one underlying runtime object and RC pair
        // (e.g. `AbortController`/`AbortSignal`, `Request`/`Response`, `Socket`/`Listener`).
        // If any live builtin shares the same counting pair, values of this type may exist.
        !live.iter().any(|other| crate::ty::builtin(other).is_some_and(|o| o.counts == info.counts))
    }

    /// Lowest tag in `Ty::Unknown` whose member is reference-counted.
    /// Tags below this (`0` = `undefined`/`null`, `1` = `boolean`) are never
    /// heap-counted, so `@ts.dup.Unknown` and `@ts.drop.Unknown` are no-ops.
    fn unknown_counted_tag(&self) -> u8 {
        let slots = self.a.tagged_slots(&Ty::Unknown).unwrap_or_default();
        crate::ty::sum_thresholds(&slots).0
    }

    /// Tag assigned to `want` (e.g. `SumSlot::Box` or `SumSlot::Desc`) in `Ty::Unknown`.
    fn unknown_slot_tag(&self, want: crate::ty::SumSlot) -> Option<u8> {
        let slots = self.a.tagged_slots(&Ty::Unknown)?;
        slots.iter().find_map(|(_, slot, tag)| (*slot == want).then_some(*tag))
    }

    /// Guard a direct `@ts.dup.Unknown` / `@ts.drop.Unknown` call with an
    /// inline non-heap fast-skip for `undefined` (`0`), `null` (tag 0),
    /// `boolean` (tag 1), and 64-bit inline numbers (`ptrtoint < 0`).
    /// For `@ts.dup.Unknown` (outside `compact_rc`), inlines the thread-local
    /// `rc > 0` increment and `rc == 0` persistent skip across all counted tags.
    /// For `@ts.drop.Unknown`, inlines the `TS_OBJ_PLAIN` fast path under the
    /// `Desc` tag: non-traced (or already-buffered) `rc >= 2` decrements inline,
    /// `rc == 0` skips, and `rc == 1` / shared (`rc < 0`) calls `@tsi_plain_drop`
    /// directly without bouncing through `@ts.drop.Unknown` or `@ts.desc.drop`.
    fn emit_unknown_rc_call(&mut self, sym: &str, v: &str, prefix: &str) {
        let slots = self.a.tagged_slots(&Ty::Unknown).unwrap_or_default();
        let (counted, before) = crate::ty::sum_thresholds(&slots);
        if counted == 8 {
            return;
        }
        let n = self.tmp;
        let (tagchk, call, done) = (
            format!("{prefix}t{n}"),
            format!("{prefix}c{n}"),
            format!("{prefix}d{n}"),
        );
        let z = self.t();
        self.line_fmt(format_args!("{z} = ptrtoint ptr {v} to i64"));
        let ptr_like = self.t();
        let cmp = if self.num_inline() { "icmp sgt" } else { "icmp ne" };
        self.line_fmt(format_args!("{ptr_like} = {cmp} i64 {z}, 0"));
        if self.compact_rc {
            self.line_fmt(format_args!(
                "br i1 {ptr_like}, label %{call}, label %{done}"
            ));
            let _ = writeln!(self.body, "{call}:");
            self.line_fmt(format_args!("call void @{sym}(ptr {v})"));
            self.line_fmt(format_args!("br label %{done}"));
            let _ = writeln!(self.body, "{done}:");
            return;
        }
        self.line_fmt(format_args!(
            "br i1 {ptr_like}, label %{tagchk}, label %{done}"
        ));
        let _ = writeln!(self.body, "{tagchk}:");
        let tag = self.t();
        self.line_fmt(format_args!("{tag} = and i64 {z}, 7"));
        let is_counted = self.t();
        self.line_fmt(format_args!("{is_counted} = icmp uge i64 {tag}, {counted}"));
        self.line_fmt(format_args!(
            "br i1 {is_counted}, label %{call}, label %{done}, !prof !{MD_WARM}"
        ));
        let _ = writeln!(self.body, "{call}:");
        if sym == "ts.dup.Unknown" && !self.rc_check {
            let (rcl, fast, slowchk, slow) = (
                format!("{prefix}r{n}"),
                format!("{prefix}f{n}"),
                format!("{prefix}p{n}"),
                format!("{prefix}s{n}"),
            );
            let bare_i = self.t();
            self.line_fmt(format_args!("{bare_i} = and i64 {z}, -8"));
            let bare_nz = self.t();
            self.line_fmt(format_args!("{bare_nz} = icmp ne i64 {bare_i}, 0"));
            self.line_fmt(format_args!(
                "br i1 {bare_nz}, label %{rcl}, label %{done}, !prof !{MD_WARM}"
            ));
            let _ = writeln!(self.body, "{rcl}:");
            let at = if before == 8 {
                bare_i
            } else if before == counted {
                let at = self.t();
                self.line_fmt(format_args!("{at} = add i64 {bare_i}, -{TS_HDR}"));
                at
            } else {
                let ish = self.t();
                self.line_fmt(format_args!("{ish} = icmp uge i64 {tag}, {before}"));
                let off = self.t();
                self.line_fmt(format_args!("{off} = select i1 {ish}, i64 -{TS_HDR}, i64 0"));
                let at = self.t();
                self.line_fmt(format_args!("{at} = add i64 {bare_i}, {off}"));
                at
            };
            let rcp = self.t();
            self.line_fmt(format_args!("{rcp} = inttoptr i64 {at} to ptr"));
            let rc = self.t();
            self.line_fmt(format_args!("{rc} = load i32, ptr {rcp}"));
            let own = self.t();
            self.line_fmt(format_args!("{own} = icmp sgt i32 {rc}, 0"));
            self.line_fmt(format_args!(
                "br i1 {own}, label %{fast}, label %{slowchk}, !prof !{MD_WARM}"
            ));
            let _ = writeln!(self.body, "{fast}:");
            let next = self.t();
            self.line_fmt(format_args!("{next} = add i32 {rc}, 1"));
            self.line_fmt(format_args!("store i32 {next}, ptr {rcp}"));
            self.line_fmt(format_args!("br label %{done}"));
            let _ = writeln!(self.body, "{slowchk}:");
            let shared = self.t();
            self.line_fmt(format_args!("{shared} = icmp slt i32 {rc}, 0"));
            self.line_fmt(format_args!(
                "br i1 {shared}, label %{slow}, label %{done}, !prof !{MD_COLD}"
            ));
            let _ = writeln!(self.body, "{slow}:");
        } else if sym == "ts.drop.Unknown" && !self.rc_check {
            let desc_tag = self
                .has_inline_desc()
                .then(|| self.unknown_slot_tag(crate::ty::SumSlot::Desc))
                .flatten();
            let str_tag = slots
                .iter()
                .find_map(|(m, s, tag)| (*s == crate::ty::SumSlot::Ptr && *m == Ty::Str).then_some(*tag));
            if desc_tag.is_some() || str_tag.is_some() {
                let (chk_tag, str_chk, slow) = (
                    format!("{prefix}g{n}"),
                    format!("{prefix}q{n}"),
                    format!("{prefix}s{n}"),
                );
                let bare_i = self.t();
                self.line_fmt(format_args!("{bare_i} = and i64 {z}, -8"));
                let bare_nz = self.t();
                self.line_fmt(format_args!("{bare_nz} = icmp ne i64 {bare_i}, 0"));
                self.line_fmt(format_args!(
                    "br i1 {bare_nz}, label %{chk_tag}, label %{done}, !prof !{MD_WARM}"
                ));
                let _ = writeln!(self.body, "{chk_tag}:");
                if let Some(dtag) = desc_tag {
                    let (chk, rcl, many_blk, fast, dslow, pdrop) = (
                        format!("{prefix}k{n}"),
                        format!("{prefix}r{n}"),
                        format!("{prefix}m{n}"),
                        format!("{prefix}f{n}"),
                        format!("{prefix}p{n}"),
                        format!("{prefix}pd{n}"),
                    );
                    let not_desc = if str_tag.is_some() { &str_chk } else { &slow };
                    let is_desc = self.t();
                    self.line_fmt(format_args!("{is_desc} = icmp eq i64 {tag}, {dtag}"));
                    self.line_fmt(format_args!("br i1 {is_desc}, label %{chk}, label %{not_desc}"));
                    let _ = writeln!(self.body, "{chk}:");
                    let bare = self.t();
                    self.line_fmt(format_args!("{bare} = inttoptr i64 {bare_i} to ptr"));
                    let kp = self.t();
                    self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {bare}, i64 -4"));
                    let kind = self.t();
                    self.line_fmt(format_args!("{kind} = load i32, ptr {kp}"));
                    let ktag = self.t();
                    self.line_fmt(format_args!("{ktag} = and i32 {kind}, 255"));
                    let is_plain = self.t();
                    self.line_fmt(format_args!("{is_plain} = icmp eq i32 {ktag}, {TS_OBJ_PLAIN}"));
                    self.line_fmt(format_args!(
                        "br i1 {is_plain}, label %{rcl}, label %{slow}, !prof !{MD_WARM}"
                    ));
                    let _ = writeln!(self.body, "{rcl}:");
                    let hp = self.t();
                    self.line_fmt(format_args!("{hp} = getelementptr inbounds i8, ptr {bare}, i64 -{TS_HDR}"));
                    let rc = self.t();
                    self.line_fmt(format_args!("{rc} = load i32, ptr {hp}"));
                    let many = self.t();
                    self.line_fmt(format_args!("{many} = icmp sgt i32 {rc}, 1"));
                    self.line_fmt(format_args!(
                        "br i1 {many}, label %{many_blk}, label %{dslow}, !prof !{MD_WARM}"
                    ));
                    let _ = writeln!(self.body, "{many_blk}:");
                    let watched = self.t();
                    self.line_fmt(format_args!(
                        "{watched} = and i32 {kind}, {}",
                        (TS_TRACED | TS_BUFFERED) as i32
                    ));
                    let needs_cycle = self.t();
                    self.line_fmt(format_args!(
                        "{needs_cycle} = icmp eq i32 {watched}, {}",
                        TS_TRACED as i32
                    ));
                    self.line_fmt(format_args!(
                        "br i1 {needs_cycle}, label %{slow}, label %{fast}, !prof !{MD_COLD}"
                    ));
                    let _ = writeln!(self.body, "{fast}:");
                    let less = self.t();
                    self.line_fmt(format_args!("{less} = sub i32 {rc}, 1"));
                    self.line_fmt(format_args!("store i32 {less}, ptr {hp}"));
                    self.line_fmt(format_args!("br label %{done}"));
                    let _ = writeln!(self.body, "{dslow}:");
                    let pers = self.t();
                    self.line_fmt(format_args!("{pers} = icmp eq i32 {rc}, 0"));
                    self.line_fmt(format_args!(
                        "br i1 {pers}, label %{done}, label %{pdrop}, !prof !{MD_COLD}"
                    ));
                    let _ = writeln!(self.body, "{pdrop}:");
                    self.line_fmt(format_args!("call void @tsi_plain_drop(ptr {bare})"));
                    self.line_fmt(format_args!("br label %{done}"));
                }
                if let Some(stag) = str_tag {
                    let (srcl, slive, sfast) = (
                        format!("{prefix}sr{n}"),
                        format!("{prefix}sl{n}"),
                        format!("{prefix}sf{n}"),
                    );
                    if desc_tag.is_some() {
                        let _ = writeln!(self.body, "{str_chk}:");
                    }
                    let is_str = self.t();
                    self.line_fmt(format_args!("{is_str} = icmp eq i64 {tag}, {stag}"));
                    self.line_fmt(format_args!("br i1 {is_str}, label %{srcl}, label %{slow}"));
                    let _ = writeln!(self.body, "{srcl}:");
                    let sbare = self.t();
                    self.line_fmt(format_args!("{sbare} = inttoptr i64 {bare_i} to ptr"));
                    let src = self.t();
                    self.line_fmt(format_args!("{src} = load i32, ptr {sbare}"));
                    let spers = self.t();
                    self.line_fmt(format_args!("{spers} = icmp eq i32 {src}, 0"));
                    self.line_fmt(format_args!(
                        "br i1 {spers}, label %{done}, label %{slive}, !prof !{MD_WARM}"
                    ));
                    let _ = writeln!(self.body, "{slive}:");
                    let smany = self.t();
                    self.line_fmt(format_args!("{smany} = icmp sgt i32 {src}, 1"));
                    self.line_fmt(format_args!(
                        "br i1 {smany}, label %{sfast}, label %{slow}, !prof !{MD_WARM}"
                    ));
                    let _ = writeln!(self.body, "{sfast}:");
                    let sless = self.t();
                    self.line_fmt(format_args!("{sless} = sub i32 {src}, 1"));
                    self.line_fmt(format_args!("store i32 {sless}, ptr {sbare}"));
                    self.line_fmt(format_args!("br label %{done}"));
                }
                let _ = writeln!(self.body, "{slow}:");
            }
        }
        self.line_fmt(format_args!("call void @{sym}(ptr {v})"));
        self.line_fmt(format_args!("br label %{done}"));
        let _ = writeln!(self.body, "{done}:");
    }

    /// Emit a value-guarded lazy `TS_TRACED` promotion barrier after storing
    /// `val` (of type `ty`) into a followed field of `obj`. For tagged sums
    /// (`Ty::Unknown` / `Ty::Sum`), inlines a non-heap/non-traced-tag fast
    /// skip so inline numbers, `undefined`, `null`, booleans, and strings
    /// avoid the runtime call completely.
    fn emit_lazy_promote_guard(&mut self, obj: &str, val: &str, ty: &Ty, child: u32) {
        if val == "null" || val == NULL_VALUE {
            return;
        }
        if (child & 3) == crate::own::cycles::CHILD_TAGGED {
            let mut traced_mask: u8 = 0;
            for t in 0..8u32 {
                if ((child >> (2 + 2 * t)) & 3) != 0 {
                    traced_mask |= 1u8 << t;
                }
            }
            if traced_mask == 0 {
                return;
            }
            self.rt_used("ts_obj_promote_if_cyclic");
            let n = self.tmp;
            let (call, done) = (format!("lpc{n}"), format!("lpd{n}"));
            let z = self.t();
            self.line_fmt(format_args!("{z} = ptrtoint ptr {val} to i64"));
            let ptr_like = self.t();
            let cmp = if self.num_inline() { "icmp sgt" } else { "icmp ne" };
            self.line_fmt(format_args!("{ptr_like} = {cmp} i64 {z}, 0"));
            let tag = self.t();
            self.line_fmt(format_args!("{tag} = and i64 {z}, 7"));
            let min_t = traced_mask.trailing_zeros() as u8;
            let max_t = 7 - traced_mask.leading_zeros() as u8;
            let contiguous = ((1u16 << (max_t + 1)) - (1u16 << min_t)) as u8 == traced_mask;
            let is_suffix = contiguous
                && (max_t == 7
                    || self
                        .a
                        .tagged_slots(ty.inner())
                        .is_some_and(|slots| slots.iter().all(|(_, _, t)| *t <= max_t)));
            let tag_ok = if min_t == max_t {
                let eq = self.t();
                self.line_fmt(format_args!("{eq} = icmp eq i64 {tag}, {min_t}"));
                eq
            } else if is_suffix {
                let ge = self.t();
                self.line_fmt(format_args!("{ge} = icmp uge i64 {tag}, {min_t}"));
                ge
            } else {
                let sh = self.t();
                self.line_fmt(format_args!("{sh} = lshr i64 {}, {tag}", u64::from(traced_mask)));
                let bit = self.t();
                self.line_fmt(format_args!("{bit} = and i64 {sh}, 1"));
                let nz = self.t();
                self.line_fmt(format_args!("{nz} = icmp ne i64 {bit}, 0"));
                nz
            };
            let need = self.t();
            self.line_fmt(format_args!("{need} = and i1 {ptr_like}, {tag_ok}"));
            let chk = format!("lpk{n}");
            self.line_fmt(format_args!("br i1 {need}, label %{chk}, label %{done}"));
            let _ = writeln!(self.body, "{chk}:");
            let okp = self.t();
            let ok = self.t();
            let otr = self.t();
            let untraced = self.t();
            self.line_fmt(format_args!("{okp} = getelementptr inbounds i8, ptr {obj}, i64 -4"));
            self.line_fmt(format_args!("{ok} = load i32, ptr {okp}"));
            self.line_fmt(format_args!("{otr} = and i32 {ok}, {}", TS_TRACED as i32));
            self.line_fmt(format_args!("{untraced} = icmp eq i32 {otr}, 0"));
            self.line_fmt(format_args!(
                "br i1 {untraced}, label %{call}, label %{done}, !prof !{MD_COLD}"
            ));
            let _ = writeln!(self.body, "{call}:");
            if !self.rc_check && !self.cyclic.is_empty() {
                self.used_promote_unk = true;
                self.line_fmt(format_args!(
                    "call void @ts.promote.unk(ptr {obj}, ptr {val}, i32 {})",
                    child as i32
                ));
            } else {
                self.line_fmt(format_args!(
                    "call void @ts_obj_promote_if_cyclic(ptr {obj}, ptr {val}, i32 {})",
                    child as i32
                ));
            }
            self.line_fmt(format_args!("br label %{done}"));
            let _ = writeln!(self.body, "{done}:");
            return;
        }
        self.rt_used("ts_obj_promote_if_cyclic");
        let n = self.tmp;
        let (chk, call, done) = (format!("lpk{n}"), format!("lpc{n}"), format!("lpd{n}"));
        let nz = self.t();
        self.line_fmt(format_args!("{nz} = icmp ne ptr {val}, null"));
        self.line_fmt(format_args!("br i1 {nz}, label %{chk}, label %{done}"));
        let _ = writeln!(self.body, "{chk}:");
        let okp = self.t();
        let ok = self.t();
        let otr = self.t();
        let untraced = self.t();
        self.line_fmt(format_args!("{okp} = getelementptr inbounds i8, ptr {obj}, i64 -4"));
        self.line_fmt(format_args!("{ok} = load i32, ptr {okp}"));
        self.line_fmt(format_args!("{otr} = and i32 {ok}, {}", TS_TRACED as i32));
        self.line_fmt(format_args!("{untraced} = icmp eq i32 {otr}, 0"));
        self.line_fmt(format_args!(
            "br i1 {untraced}, label %{call}, label %{done}, !prof !{MD_COLD}"
        ));
        let _ = writeln!(self.body, "{call}:");
        if !self.rc_check && !self.cyclic.is_empty() {
            if (child & 3) == crate::own::cycles::CHILD_OBJECT {
                self.used_promote_obj = true;
                self.line_fmt(format_args!(
                    "call void @ts.promote.obj(ptr {obj}, ptr {val}, i32 {})",
                    child as i32
                ));
            } else {
                self.used_promote_head = true;
                self.line_fmt(format_args!(
                    "call void @ts.promote.head(ptr {obj}, ptr {val}, i32 {})",
                    child as i32
                ));
            }
        } else {
            self.line_fmt(format_args!(
                "call void @ts_obj_promote_if_cyclic(ptr {obj}, ptr {val}, i32 {})",
                child as i32
            ));
        }
        self.line_fmt(format_args!("br label %{done}"));
        let _ = writeln!(self.body, "{done}:");
    }

    /// One reference taken, by whatever this type counts with.
    ///
    /// The mirror of `emit_release`, and the reason it exists is the tagged
    /// sum: a retain used to be one increment for everything the compiler laid
    /// out, and a sum is now whichever member it holds.
    fn emit_retain(&mut self, v: &str, ty: &Ty) {
        if self.dead_builtin(ty) {
            return;
        }
        if let Some(sym) = self.tagged_retain(ty) {
            if matches!(ty.inner(), Ty::Unknown) && !self.rc_check {
                self.emit_unknown_rc_call(&sym, v, "ur");
                return;
            }
            self.line_fmt(format_args!("call void @{sym}(ptr {v})"));
            return;
        }
        match crate::own::table::counting_ops(ty) {
            Some((dup, _)) => {
                self.rt_used(dup);
                self.line_fmt(format_args!("call void @{dup}(ptr {v})"));
            }
            None => {
                self.rt_used("ts_obj_dup");
                self.line_fmt(format_args!("call void @ts_obj_dup(ptr {v})"));
            }
        }
    }

    /// The retain for a tagged type, recorded so its body is written.
    fn tagged_retain(&mut self, ty: &Ty) -> Option<String> {
        let of = match ty.inner() {
            Ty::Sum(i) => Ty::Sum(*i),
            Ty::Unknown => Ty::Unknown,
            _ => return None,
        };
        let sym = match &of {
            Ty::Sum(i) => format!("ts.dup.Sum.{i}"),
            _ => "ts.dup.Unknown".to_string(),
        };
        self.retains.insert(sym.clone(), of);
        Some(sym)
    }

    /// The implementations a virtual call could reach, when there are few
    /// enough of them to be worth testing for by name.
    ///
    /// `None` where the set is too wide to unroll: past a handful the compares
    /// cost more than the indirect call saves, and each arm is a copy of the
    /// callee the inliner may take.
    fn speculable(&self, class: &str, slot: u32) -> Option<Vec<String>> {
        const MOST: usize = 3;
        let ci = self.a.classes.get(class)?;
        let member = ci.vslots.get(slot.checked_sub(2)? as usize)?;
        let mut names = crate::infer::Infer::method_impls(self.a, class, member);
        if !self.live_bodies.is_empty() {
            names.retain(|s| self.live_bodies.contains(s.trim_start_matches('@')));
        }
        (!names.is_empty() && names.len() <= MOST).then_some(names)
    }

    /// A chain of compares against the implementations, each arm a direct call.
    ///
    /// The arguments are already evaluated, so they are shared rather than
    /// recomputed per arm. An `invoke` keeps its unwind edge in every arm: the
    /// pad releases what is live at this program point and that is the same
    /// set whichever implementation runs, and it reads through the frame
    /// slots rather than through phis, so extra predecessors cost it nothing.
    fn speculate(
        &mut self,
        f: &str,
        names: &[String],
        parts: &[String],
        ret_ll: &str,
    ) -> (String, String) {
        let n = self.tmp;
        let join = format!("sj{n}");
        let inv = self.invoke.take();
        let void = ret_ll == "void";
        let mut arms: Vec<(String, String)> = Vec::new();
        for (i, name) in names.iter().enumerate() {
            let sym = name.trim_start_matches('@');
            let last = i + 1 == names.len();
            // The last one is whatever is left, so it is not tested for:
            // nothing can add an implementation after the compile.
            let here = if last {
                format!("sn{n}_{}", i - 1)
            } else {
                let eq = self.t();
                self.line_fmt(format_args!("{eq} = icmp eq ptr {f}, @{sym}"));
                let taken = format!("sd{n}_{i}");
                self.line_fmt(format_args!("br i1 {eq}, label %{taken}, label %sn{n}_{i}"));
                let _ = writeln!(self.body, "{taken}:");
                taken
            };
            let args = parts.join(", ");
            match &inv {
                None => {
                    if void {
                        self.line_fmt(format_args!("call void @{sym}({args})"));
                    } else {
                        let t = self.t();
                        self.line_fmt(format_args!("{t} = call {ret_ll} @{sym}({args})"));
                        arms.push((t, here));
                    }
                    self.line_fmt(format_args!("br label %{join}"));
                }
                Some((_, pad)) => {
                    let head = if void {
                        String::new()
                    } else {
                        let t = self.t();
                        arms.push((t.clone(), here));
                        format!("{t} = ")
                    };
                    self.line_fmt(format_args!(
                        "{head}invoke {ret_ll} @{sym}({args}) to label %{join} unwind label %{pad}"
                    ));
                }
            }
            if !last {
                let _ = writeln!(self.body, "sn{n}_{i}:");
            }
        }
        let _ = writeln!(self.body, "{join}:");
        let out = if void {
            String::new()
        } else {
            let t = self.t();
            let phi: Vec<String> =
                arms.iter().map(|(v, l)| format!("[ {v}, %{l} ]")).collect();
            self.line_fmt(format_args!("{t} = phi {ret_ll} {}", phi.join(", ")));
            t
        };
        if let Some((cont, _)) = inv {
            self.line_fmt(format_args!("br label %{cont}"));
            let _ = writeln!(self.body, "{cont}:");
        }
        (out, if void { "void".into() } else { ret_ll.into() })
    }

    fn emit_release(&mut self, v: &str, ty: &Ty) {
        if self.dead_builtin(ty) {
            return;
        }
        if drop_is(ty, "ts_closure_drop") && !self.rc_check {
            if self.compact_rc {
                self.rt_used("ts_closure_drop");
                self.line_fmt(format_args!("call void @ts_closure_drop(ptr {v})"));
                return;
            }
            return self.emit_closure_release(v);
        }
        if drop_is(ty, "ts_iface_drop") && !self.rc_check {
            if self.compact_rc && !self.inline_iface_rc {
                self.rt_used("ts_iface_drop");
                self.line_fmt(format_args!("call void @ts_iface_drop(ptr {v})"));
                return;
            }
            let view = match ty.inner() {
                Ty::Iface(v) => Some(*v),
                _ => None,
            };
            return self.emit_iface_release(v, view);
        }
        if (drop_is(ty, "ts_array_drop") || drop_is(ty, "ts_map_drop")) && !self.rc_check {
            let drop = if drop_is(ty, "ts_array_drop") { "ts_array_drop" } else { "ts_map_drop" };
            if self.compact_rc {
                self.rt_used(drop);
                self.line_fmt(format_args!("call void @{drop}(ptr {v})"));
                return;
            }
            return self.emit_counted_head_release(v, drop);
        }
        if let Some((_, drop)) = crate::own::table::counting_ops(ty) {
            self.rt_used(drop);
            if self.compact_rc {
                self.line_fmt(format_args!("call void @{drop}(ptr {v})"));
                return;
            }
            // An empty slot is the null pointer, and every one of these takes
            // it and does nothing. Asked here instead: a constructor storing
            // into fields its allocation left empty, and a release of an
            // object whose function fields were never filled, made fifteen
            // calls apiece that did nothing.
            let n = self.tmp;
            let (call, done) = (format!("rn{n}"), format!("rz{n}"));
            let null = self.t();
            self.line_fmt(format_args!("{null} = icmp eq ptr {v}, null"));
            self.line_fmt(format_args!("br i1 {null}, label %{done}, label %{call}"));
            let _ = writeln!(self.body, "{call}:");
            self.line_fmt(format_args!("call void @{drop}(ptr {v})"));
            self.line_fmt(format_args!("br label %{done}"));
            let _ = writeln!(self.body, "{done}:");
            return;
        }
        let Some(owner) = self.layout_of(ty) else { return };
        // A class in a hierarchy is released through its vtable: the static
        // type may be a base, and the derived class has more fields and a
        // bigger block. A class with no descendant is not that case however
        // polymorphic it is, because there is one layout it can be, so it
        // takes the ordinary direct release and the count folds with whatever
        // took it.
        if let FieldOwner::Class(c) = &owner {
            // A class the cycle collector watches goes through its own release
            // whatever its hierarchy, that being the one place the buffering
            // is written. There is one of those per program that has any.
            if self.a.classes.get(c).is_some_and(|i| i.polymorphic)
                && crate::infer::Infer::has_descendant(self.a, c)
                && !self.cyclic.is_candidate(&owner)
                && !self.a.deferred_targets.contains(c)
            {
                if self.compact_rc {
                    self.vdrops.insert(c.clone());
                    self.line_fmt(format_args!("call void @ts.vdrop.C.{c}(ptr {v})"));
                    return;
                }
                // The decrement first, and inline. It is the same instruction
                // for every class in the hierarchy, so putting it behind the
                // call cost every release an indirect jump the optimiser
                // cannot see through: it spilled live registers around it and
                // could not pair the increment a borrowed receiver had just
                // done with the decrement here. Now a release that does not
                // free costs no call at all, and only the object's last one
                // reaches the vtable.
                //
                // `ts_obj_release` answers zero for a null pointer and for the
                // `null` singleton, whose header reads as persistent, so
                // neither reaches the load below.
                let last = self.emit_obj_release(v, false);
                let live = format!("vd{}", self.tmp);
                let after = format!("vda{}", self.tmp);
                self.line_fmt(format_args!("br i1 {last}, label %{live}, label %{after}"));
                let _ = writeln!(self.body, "{live}:");
                let vp = self.t();
                self.line_fmt(format_args!("{vp} = getelementptr inbounds %C.{c}, ptr {v}, i32 0, i32 0"));
                let vt = self.t();
                self.line_fmt(format_args!("{vt} = load ptr, ptr {vp}"));
                // Which class this is, by its vtable, when there are few
                // enough to name. The finaliser is small and per-class, so a
                // direct call inlines it and the free folds into the caller;
                // an indirect one is a call the optimiser has to assume the
                // worst about. A program whose objects actually die does this
                // once per object, so it is not the cold path it looks like.
                let kin = self.descendants(c);
                if kin.len() <= 3 {
                    for (i, d) in kin.iter().enumerate() {
                        let fin = self.layout_finalize(&FieldOwner::Class(d.clone()));
                        if i + 1 == kin.len() {
                            self.line_fmt(format_args!("call void @{fin}(ptr {v})"));
                            break;
                        }
                        let eq = self.t();
                        self.line_fmt(format_args!("{eq} = icmp eq ptr {vt}, @vt.{d}"));
                        let hit = format!("fd{}_{i}", self.tmp);
                        let miss = format!("fn{}_{i}", self.tmp);
                        self.line_fmt(format_args!("br i1 {eq}, label %{hit}, label %{miss}"));
                        let _ = writeln!(self.body, "{hit}:");
                        self.line_fmt(format_args!("call void @{fin}(ptr {v})"));
                        self.line_fmt(format_args!("br label %{after}"));
                        let _ = writeln!(self.body, "{miss}:");
                    }
                } else {
                    let fp = self.t();
                    self.line_fmt(format_args!("{fp} = getelementptr inbounds ptr, ptr {vt}, i64 1"));
                    let f = self.t();
                    self.line_fmt(format_args!("{f} = load ptr, ptr {fp}"));
                    self.line_fmt(format_args!("call void {f}(ptr {v})"));
                }
                self.line_fmt(format_args!("br label %{after}"));
                let _ = writeln!(self.body, "{after}:");
                return;
            }
        }
        let sym = self.layout_drop(&owner);
        // Inline `null` / `rc == 0` / `rc > 1 -> dec` fast path for non-compact
        // layouts so hot code skips out-of-line `@ts.drop.*` calls whenever a
        // release does not free. For cyclic candidates this also checks
        // `TS_BUFFERED` and calls `tsi_cycle_candidate` on first offer; for
        // non-cyclic shapes/classes/tuples (with no widened/deferred cyclic
        // runtime target) no cycle buffering is needed at all.
        let is_cyclic = self.cyclic.is_candidate(&owner);
        let inline_non_cyclic = !is_cyclic
            && match &owner {
                FieldOwner::Shape(i) => !self.a.widened.get(i).is_some_and(|ws| {
                    ws.iter().any(|w| self.cyclic.is_candidate(&FieldOwner::Shape(*w)))
                }),
                FieldOwner::Class(c) => {
                    !self.a.deferred_targets.contains(c)
                        && !crate::infer::Infer::has_descendant(self.a, c)
                }
                FieldOwner::Tuple(_) => true,
                _ => false,
            };
        if (is_cyclic || inline_non_cyclic) && !self.rc_check && !self.compact_rc {
            let n = self.tmp;
            let (check, fast, slow, done) =
                (format!("rc{n}"), format!("rf{n}"), format!("rs{n}"), format!("rd{n}"));
            let null = self.t();
            self.line_fmt(format_args!("{null} = icmp eq ptr {v}, null"));
            self.line_fmt(format_args!("br i1 {null}, label %{done}, label %{check}"));
            let _ = writeln!(self.body, "{check}:");
            let h = self.t();
            self.line_fmt(format_args!("{h} = getelementptr inbounds i8, ptr {v}, i64 -{TS_HDR}"));
            let rc = self.t();
            self.line_fmt(format_args!("{rc} = load i32, ptr {h}"));
            // Persistent is nothing to do at all, and a published tree is
            // persistent in every node of it.
            let persistent = self.t();
            self.line_fmt(format_args!("{persistent} = icmp eq i32 {rc}, 0"));
            let counted = format!("rk{n}");
            self.line_fmt(format_args!("br i1 {persistent}, label %{done}, label %{counted}, !prof !{MD_COLD}"));
            let _ = writeln!(self.body, "{counted}:");
            let many = self.t();
            self.line_fmt(format_args!("{many} = icmp sgt i32 {rc}, 1"));
            self.line_fmt(format_args!("br i1 {many}, label %{fast}, label %{slow}, !prof !{MD_WARM}"));
            let _ = writeln!(self.body, "{fast}:");
            let less = self.t();
            self.line_fmt(format_args!("{less} = sub i32 {rc}, 1"));
            self.line_fmt(format_args!("store i32 {less}, ptr {h}"));
            if is_cyclic {
                let offer = format!("ro{n}");
                let kp = self.t();
                self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {h}, i64 4"));
                let kind = self.t();
                self.line_fmt(format_args!("{kind} = load i32, ptr {kp}"));
                let watched = self.t();
                self.line_fmt(format_args!("{watched} = and i32 {kind}, {}", (TS_TRACED | TS_BUFFERED) as i32));
                let needs_cycle = self.t();
                self.line_fmt(format_args!("{needs_cycle} = icmp eq i32 {watched}, {}", TS_TRACED as i32));
                self.line_fmt(format_args!("br i1 {needs_cycle}, label %{offer}, label %{done}, !prof !{MD_COLD}"));
                let _ = writeln!(self.body, "{offer}:");
                self.rt_used("tsi_cycle_candidate");
                self.line_fmt(format_args!("call void @tsi_cycle_candidate(ptr {h})"));
            }
            self.line_fmt(format_args!("br label %{done}"));
            let _ = writeln!(self.body, "{slow}:");
            self.line_fmt(format_args!("call void @{sym}(ptr {v})"));
            self.line_fmt(format_args!("br label %{done}"));
            let _ = writeln!(self.body, "{done}:");
            return;
        }
        if matches!(owner, FieldOwner::Unknown) && !self.rc_check {
            self.emit_unknown_rc_call(&sym, v, "ud");
            return;
        }
        self.line_fmt(format_args!("call void @{sym}(ptr {v})"));
    }

    /// A function's release, inline up to the last one. Most releases of a
    /// function are a callback a field still holds going down by one, or a
    /// function that captures nothing, which is persistent: neither frees,
    /// and each was a call. Only the last release, a count shared across
    /// threads and a first offer to the collector call into the runtime.
    /// Inline fast-path release for compiler-allocated objects whose `TsHeader`
    /// sits 8 bytes before `p` (`TS_OBJ_PLAIN`, `TS_OBJ_DESC`, boxed numbers,
    /// cells, polymorphic classes). Returns an `i1` SSA name that is `true` iff
    /// this release dropped the final reference. Under `--rc-check`, delegates
    /// to `@ts_obj_release` so kind/poison assertions still run.
    fn emit_obj_release(&mut self, p: &str, known_nonnull: bool) -> String {
        if self.rc_check {
            self.rt_used("ts_obj_release");
            let dead = self.t();
            self.line_fmt(format_args!("{dead} = call i32 @ts_obj_release(ptr {p})"));
            let last = self.t();
            self.line_fmt(format_args!("{last} = icmp ne i32 {dead}, 0"));
            return last;
        }
        let n = self.tmp;
        let (chk, nn, loc, npos, sh, merge) = (
            format!("orc{n}"),
            format!("orn{n}"),
            format!("orl{n}"),
            format!("orp{n}"),
            format!("ors{n}"),
            format!("orm{n}"),
        );
        if !known_nonnull {
            self.line_fmt(format_args!("br label %{chk}"));
            let _ = writeln!(self.body, "{chk}:");
            let null = self.t();
            self.line_fmt(format_args!("{null} = icmp eq ptr {p}, null"));
            self.line_fmt(format_args!("br i1 {null}, label %{merge}, label %{nn}"));
            let _ = writeln!(self.body, "{nn}:");
        }
        let h = self.t();
        self.line_fmt(format_args!("{h} = getelementptr inbounds i8, ptr {p}, i64 -{TS_HDR}"));
        let rc = self.t();
        self.line_fmt(format_args!("{rc} = load i32, ptr {h}"));
        let pos = self.t();
        self.line_fmt(format_args!("{pos} = icmp sgt i32 {rc}, 0"));
        self.line_fmt(format_args!("br i1 {pos}, label %{loc}, label %{npos}, !prof !{MD_WARM}"));
        let _ = writeln!(self.body, "{loc}:");
        let next = self.t();
        self.line_fmt(format_args!("{next} = sub i32 {rc}, 1"));
        self.line_fmt(format_args!("store i32 {next}, ptr {h}"));
        let is1 = self.t();
        self.line_fmt(format_args!("{is1} = icmp eq i32 {rc}, 1"));
        self.line_fmt(format_args!("br label %{merge}"));
        let _ = writeln!(self.body, "{npos}:");
        let pers = self.t();
        self.line_fmt(format_args!("{pers} = icmp eq i32 {rc}, 0"));
        self.line_fmt(format_args!("br i1 {pers}, label %{merge}, label %{sh}, !prof !{MD_WARM}"));
        let _ = writeln!(self.body, "{sh}:");
        let was = self.t();
        self.line_fmt(format_args!("{was} = atomicrmw add ptr {h}, i32 1 acq_rel"));
        let sdead = self.t();
        self.line_fmt(format_args!("{sdead} = icmp eq i32 {was}, -1"));
        self.line_fmt(format_args!("br label %{merge}"));
        let _ = writeln!(self.body, "{merge}:");
        let last = self.t();
        if known_nonnull {
            self.line_fmt(format_args!(
                "{last} = phi i1 [ {is1}, %{loc} ], [ false, %{npos} ], [ {sdead}, %{sh} ]"
            ));
        } else {
            self.line_fmt(format_args!(
                "{last} = phi i1 [ false, %{chk} ], [ {is1}, %{loc} ], [ false, %{npos} ], [ {sdead}, %{sh} ]"
            ));
        }
        last
    }

    /// Inline fast-path release for runtime-counted head objects (`TsArray` and
    /// `TsMap`, both starting with `{ int32_t rc; int32_t kind; }`). Persistent
    /// values (`rc == 0`) and single-threaded `rc > 1` values that do not need
    /// cycle buffering skip the runtime call altogether.
    fn emit_counted_head_release(&mut self, v: &str, drop: &'static str) {
        self.rt_used(drop);
        let n = self.tmp;
        let (check, counted, many_blk, fast, slow, done) = (
            format!("hc{n}"),
            format!("hk{n}"),
            format!("hm{n}"),
            format!("hf{n}"),
            format!("hs{n}"),
            format!("hd{n}"),
        );
        let null = self.t();
        self.line_fmt(format_args!("{null} = icmp eq ptr {v}, null"));
        self.line_fmt(format_args!("br i1 {null}, label %{done}, label %{check}"));
        let _ = writeln!(self.body, "{check}:");
        let rc = self.t();
        self.line_fmt(format_args!("{rc} = load i32, ptr {v}"));
        let persistent = self.t();
        self.line_fmt(format_args!("{persistent} = icmp eq i32 {rc}, 0"));
        self.line_fmt(format_args!("br i1 {persistent}, label %{done}, label %{counted}, !prof !{MD_COLD}"));
        let _ = writeln!(self.body, "{counted}:");
        let many = self.t();
        self.line_fmt(format_args!("{many} = icmp sgt i32 {rc}, 1"));
        self.line_fmt(format_args!("br i1 {many}, label %{many_blk}, label %{slow}, !prof !{MD_WARM}"));
        let _ = writeln!(self.body, "{many_blk}:");
        let kp = self.t();
        self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {v}, i64 4"));
        let kind = self.t();
        self.line_fmt(format_args!("{kind} = load i32, ptr {kp}"));
        let watched = self.t();
        self.line_fmt(format_args!("{watched} = and i32 {kind}, {}", (TS_TRACED | TS_BUFFERED) as i32));
        let needs_cycle = self.t();
        self.line_fmt(format_args!("{needs_cycle} = icmp eq i32 {watched}, {}", TS_TRACED as i32));
        self.line_fmt(format_args!("br i1 {needs_cycle}, label %{slow}, label %{fast}, !prof !{MD_COLD}"));
        let _ = writeln!(self.body, "{fast}:");
        let less = self.t();
        self.line_fmt(format_args!("{less} = sub i32 {rc}, 1"));
        self.line_fmt(format_args!("store i32 {less}, ptr {v}"));
        self.line_fmt(format_args!("br label %{done}"));
        let _ = writeln!(self.body, "{slow}:");
        self.line_fmt(format_args!("call void @{drop}(ptr {v})"));
        self.line_fmt(format_args!("br label %{done}"));
        let _ = writeln!(self.body, "{done}:");
    }

    fn emit_closure_release(&mut self, v: &str) {
        self.rt_used("ts_closure_drop");
        let n = self.tmp;
        let (check, counted, fast, offer, slow, done) =
            (format!("cc{n}"), format!("ck{n}"), format!("cf{n}"), format!("co{n}"), format!("cs{n}"), format!("cd{n}"));
        let null = self.t();
        self.line_fmt(format_args!("{null} = icmp eq ptr {v}, null"));
        self.line_fmt(format_args!("br i1 {null}, label %{done}, label %{check}"));
        let _ = writeln!(self.body, "{check}:");
        let h = self.t();
        self.line_fmt(format_args!("{h} = getelementptr inbounds i8, ptr {v}, i64 -{TS_HDR}"));
        let rc = self.t();
        self.line_fmt(format_args!("{rc} = load i32, ptr {h}"));
        let persistent = self.t();
        self.line_fmt(format_args!("{persistent} = icmp eq i32 {rc}, 0"));
        self.line_fmt(format_args!("br i1 {persistent}, label %{done}, label %{counted}, !prof !{MD_COLD}"));
        let _ = writeln!(self.body, "{counted}:");
        let many = self.t();
        self.line_fmt(format_args!("{many} = icmp sgt i32 {rc}, 1"));
        self.line_fmt(format_args!("br i1 {many}, label %{fast}, label %{slow}, !prof !{MD_WARM}"));
        let _ = writeln!(self.body, "{fast}:");
        let less = self.t();
        self.line_fmt(format_args!("{less} = sub i32 {rc}, 1"));
        self.line_fmt(format_args!("store i32 {less}, ptr {h}"));
        let kp = self.t();
        self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {h}, i64 4"));
        let kind = self.t();
        self.line_fmt(format_args!("{kind} = load i32, ptr {kp}"));
        // Offered only where the closure is one the collector traces and is
        // not already waiting in its buffer, the sign bit.
        let watched = self.t();
        self.line_fmt(format_args!("{watched} = and i32 {kind}, {}", (TS_TRACED | TS_BUFFERED) as i32));
        let offered = self.t();
        self.line_fmt(format_args!("{offered} = icmp eq i32 {watched}, {}", TS_TRACED as i32));
        self.line_fmt(format_args!("br i1 {offered}, label %{offer}, label %{done}, !prof !{MD_COLD}"));
        let _ = writeln!(self.body, "{offer}:");
        self.line_fmt(format_args!("call void @tsi_closure_maybe_buffer(ptr {v})"));
        self.line_fmt(format_args!("br label %{done}"));
        let _ = writeln!(self.body, "{slow}:");
        self.line_fmt(format_args!("call void @ts_closure_drop(ptr {v})"));
        self.line_fmt(format_args!("br label %{done}"));
        let _ = writeln!(self.body, "{done}:");
    }

    fn emit_iface_release(&mut self, v: &str, view: Option<u32>) {
        let no_desc = !self.rc_check && view.is_some_and(|vw| self.view_has_no_desc(vw));
        if !no_desc {
            self.rt_used("ts_iface_drop");
        }
        let n = self.tmp;
        let (check, many_blk, not_many, fast, slow, done) = (
            format!("ic{n}"),
            format!("im{n}"),
            format!("ik{n}"),
            format!("if{n}"),
            format!("is{n}"),
            format!("id{n}"),
        );
        let null = self.t();
        self.line_fmt(format_args!("{null} = icmp eq ptr {v}, null"));
        self.line_fmt(format_args!("br i1 {null}, label %{done}, label %{check}"));
        let _ = writeln!(self.body, "{check}:");
        let h = self.t();
        self.line_fmt(format_args!("{h} = getelementptr inbounds i8, ptr {v}, i64 -{TS_HDR}"));
        let rc = self.t();
        self.line_fmt(format_args!("{rc} = load i32, ptr {h}"));
        let many = self.t();
        self.line_fmt(format_args!("{many} = icmp sgt i32 {rc}, 1"));
        let many_target = if self.cyclic.is_empty() { &fast } else { &many_blk };
        self.line_fmt(format_args!(
            "br i1 {many}, label %{many_target}, label %{not_many}, !prof !{MD_WARM}"
        ));
        if !self.cyclic.is_empty() {
            let _ = writeln!(self.body, "{many_blk}:");
            let kp = self.t();
            self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {h}, i64 4"));
            let kind = self.t();
            self.line_fmt(format_args!("{kind} = load i32, ptr {kp}"));
            let watched = self.t();
            self.line_fmt(format_args!("{watched} = and i32 {kind}, {}", (TS_TRACED | TS_BUFFERED) as i32));
            let needs_cycle = self.t();
            self.line_fmt(format_args!("{needs_cycle} = icmp eq i32 {watched}, {}", TS_TRACED as i32));
            self.line_fmt(format_args!("br i1 {needs_cycle}, label %{slow}, label %{fast}, !prof !{MD_COLD}"));
        }
        let _ = writeln!(self.body, "{fast}:");
        let less = self.t();
        self.line_fmt(format_args!("{less} = sub i32 {rc}, 1"));
        self.line_fmt(format_args!("store i32 {less}, ptr {h}"));
        self.line_fmt(format_args!("br label %{done}"));
        let _ = writeln!(self.body, "{not_many}:");
        let persistent = self.t();
        self.line_fmt(format_args!("{persistent} = icmp eq i32 {rc}, 0"));
        self.line_fmt(format_args!("br i1 {persistent}, label %{done}, label %{slow}, !prof !{MD_COLD}"));
        let _ = writeln!(self.body, "{slow}:");
        if no_desc {
            self.line_fmt(format_args!("call void @tsi_plain_drop(ptr {v})"));
        } else {
            self.line_fmt(format_args!("call void @ts_iface_drop(ptr {v})"));
        }
        self.line_fmt(format_args!("br label %{done}"));
        let _ = writeln!(self.body, "{done}:");
    }

    /// The LLVM type held at a place.
    fn place_ll(&self, b: &Body, place: &Place) -> String {
        match place {
            Place::Local(l) => {
                if b.locals[*l as usize].boxed {
                    "ptr".into()
                } else {
                    b.locals[*l as usize].ty.ll_repr(b.repr_of(*l)).into()
                }
            }
            Place::Cell(l) => b.locals[*l as usize].ty.ll_repr(b.repr_of(*l)).into(),
            Place::Field { owner, index, .. } => self.field_ll(owner, *index),
            // A store arrives in the representation the width narrows from,
            // which is not always the one a load produces:
            // `Uint8ClampedArray` reads back as an integer and stores from a
            // double, because rounding half to even needs the fraction that
            // truncating to an integer first would have discarded.
            Place::Index { base, .. } => match b.locals[*base as usize].ty.inner() {
                // A `bigint` arrives as the pointer it is and the store is what
                // narrows it, so the place's type is the value's and not the
                // payload's.
                Ty::TypedArray(p) if p.is_big() => "ptr".into(),
                Ty::TypedArray(p) => p.store_repr().ll().into(),
                _ => self.elem_ll(b, *base).into(),
            },
            Place::Global(g) => self
                .global_ll
                .get(g.as_str())
                .copied()
                .unwrap_or("ptr")
                .into(),
        }
    }

    /// What one element of an array occupies. A `number` element is whichever
    /// of `i64` and `double` the whole program settled on; every other element
    /// type keeps its own shape.
    /// The LLVM type an element *is* once loaded. A typed array holds bytes
    /// and hands back a `number`, so this is wider than what the payload
    /// occupies and `elem_store_ll` is the other half.
    fn elem_ll(&self, b: &Body, base: LocalId) -> &'static str {
        match b.locals[base as usize].ty.inner() {
            Ty::Array(e) => e.ll_repr(self.a.elem_repr(e)),
            // A width is storage and the element is a `number` either way, but
            // which `number` is not the same: an integer width arrives as an
            // `i64` and a float width cannot, there being no `i64` holding 3.7.
            // The `BigInt64Array` pair loads its payload raw. Building the
            // `bigint` from it is the builder's, not this one's: a load is a
            // borrow to the release pass, and a borrow of something freshly
            // allocated is a count that never comes back down.
            Ty::TypedArray(p) if p.is_big() => "i64",
            Ty::TypedArray(p) => p.repr().ll(),
            _ => "ptr",
        }
    }

    /// The width a base indexes at, where it has one.
    fn elem_prim(&self, b: &Body, base: LocalId) -> Option<crate::ty::Prim> {
        match b.locals[base as usize].ty.inner() {
            Ty::TypedArray(p) => Some(*p),
            _ => None,
        }
    }

    /// The LLVM type an element occupies in the payload. The load widens from
    /// it and the store truncates to it, and that truncation is `ToUint8`
    /// exactly, so `a[0] = 300` reads back as 44 without a case for it.
    fn elem_store_ll(&self, b: &Body, base: LocalId) -> &'static str {
        match b.locals[base as usize].ty.inner() {
            Ty::TypedArray(p) => p.ll(),
            _ => self.elem_ll(b, base),
        }
    }

    fn store(&mut self, b: &Body, place: &Place, v: &str, ll: &str) {
        match place {
            Place::Local(l) => {
                if let Some(width) = self.integer_storage[*l as usize] {
                    let v = self.integer_resize(v.to_string(), 64, width.bits as u32, false);
                    self.line_fmt(format_args!("store i{} {v}, ptr {}", width.bits, slot(*l)));
                } else { self.line_fmt(format_args!("store {ll} {v}, ptr {}", slot(*l))); }
            }
            Place::Cell(l) => {
                let cell = self.t();
                self.line_fmt(format_args!("{cell} = load ptr, ptr {}", slot(*l)));
                self.line_fmt(format_args!("store {ll} {v}, ptr {cell}"));
            }
            Place::Field { base, index, owner } => {
                let obj = self.load_base(b, *base);
                let obj = self.block_of(&obj, owner);
                let p = self.field_ptr(&obj, *index, owner);
                let tag = self.field_tbaa(owner, *index);
                if self.narrow_field(owner, *index) {
                    let w = self.integer_resize(v.to_string(), 64, 32, true);
                    self.line_fmt(format_args!("store i32 {w}, ptr {p}{tag}"));
                } else {
                    self.line_fmt(format_args!("store {ll} {v}, ptr {p}{tag}"));
                }
                if ll == "ptr"
                    && let Some(fty) = self.field_ty(owner, *index)
                    && let Some(child) = self.cyclic.store_guard_child(&self.representative(owner), *index, &fty)
                {
                    self.emit_lazy_promote_guard(&obj, v, &fty, child);
                }
                // Writing a property is what makes it one. Doing it here
                // rather than at each of the places that store a field is what
                // makes a constructor, a destructuring assignment and an
                // ordinary `o.x = v` agree without any of them knowing about
                // it. `delete` clears the same bit through `store_presence`.
                self.mark_present(&obj, *index, owner);
                self.forget_absent(&obj, *index, owner, v, ll);
                if let FieldOwner::Tuple(shape) = owner
                    && let Some(fields) = self.a.shapes.get(*shape as usize).map(|s| s.fields.len())
                    && (*index as usize) < fields
                {
                    let length_ptr = self.field_ptr(&obj, fields as u32, owner);
                    let old = self.t();
                    self.line_fmt(format_args!("{old} = load i64, ptr {length_ptr}"));
                    let grows = self.t();
                    self.line_fmt(format_args!("{grows} = icmp ult i64 {old}, {}", index + 1));
                    let length = self.t();
                    self.line_fmt(format_args!("{length} = select i1 {grows}, i64 {}, i64 {old}", index + 1));
                    self.line_fmt(format_args!("store i64 {length}, ptr {length_ptr}"));
                }
            }
            Place::Index { base, index } => {
                if matches!(b.locals[*base as usize].ty.inner(), Ty::Array(elem) if **elem == Ty::Void) {
                    return;
                }
                let arr = self.load_base(b, *base);
                let (idx, ill) = self.operand(b, index);
                let idx = self.to_i64(&idx, &ill);
                let sll = self.elem_store_ll(b, *base);
                let p = self.elem_ptr_of(b, *base, &arr, &idx, sll);
                let tag = self.elem_tbaa(b, *base);
                let v = self.narrow(v, ll, sll, self.elem_prim(b, *base));
                self.line_fmt(format_args!("store {sll} {v}, ptr {p}{tag}"));
            }
            Place::Global(g) => {
                let p = self.global_addr(g);
                self.line_fmt(format_args!("store {ll} {v}, ptr {p}"));
            }
        }
    }

    /// Where a module global is, as an operand. A thread's own global is
    /// asked for through the intrinsic, which is what lets LLVM treat its
    /// address as one value through the body: written bare, every block
    /// recomputed it, and on Darwin that is a call into `_tlv_get_addr`.
    fn global_addr(&mut self, g: &str) -> String {
        if !self.thread_globals.contains(g) {
            return format!("@{g}");
        }
        self.intrinsics.insert("declare ptr @llvm.threadlocal.address.p0(ptr)".into());
        let t = self.t();
        self.line_fmt(format_args!("{t} = call ptr @llvm.threadlocal.address.p0(ptr @{g})"));
        t
    }

    /// The object a field read or an element read hangs off.
    ///
    /// A boxed local holds the cell rather than the value, and `Place::Local`
    /// on one of those is the cell by design: that is what the release pass
    /// counts and what a closure shares. A base is never the cell, so this is
    /// the one read that goes through it. Without it, indexing a captured
    /// array read the cell pointer as a `TsArray` and the program died on the
    /// payload pointer it found there; `.length` was fine, because a variable
    /// read already goes through `Place::Cell`.
    fn load_base(&mut self, b: &Body, l: LocalId) -> String {
        let v = self.load_local(b, l);
        if !b.locals[l as usize].boxed {
            return v;
        }
        let t = self.t();
        self.line_fmt(format_args!("{t} = load ptr, ptr {v}"));
        t
    }

    fn load_local(&mut self, b: &Body, l: LocalId) -> String {
        if let Some(width) = self.integer_storage[l as usize] {
            let t = self.t();
            self.line_fmt(format_args!("{t} = load i{}, ptr {}", width.bits, slot(l)));
            return self.integer_resize(t, width.bits as u32, 64, width.signed);
        }
        let ll = if b.locals[l as usize].boxed {
            "ptr"
        } else {
            b.locals[l as usize].ty.ll_repr(b.repr_of(l))
        };
        let t = self.t();
        let volatile = if b.locals[l as usize].pinned { "volatile " } else { "" };
        self.line_fmt(format_args!("{t} = load {volatile}{ll}, ptr {}", slot(l)));
        t
    }

    /// `TsArray` is `{ i32 rc, i32 kind, i64 len, ptr data, i64 cap,
    /// i64 elem_size, ptr eops }`: the length and the payload pointer are the
    /// two hot fields and they are adjacent, at 8 and 16.
    fn elem_ptr(&mut self, arr: &str, idx: &str, ll: &str) -> String {
        let data = self.payload_ptr(arr);
        let p = self.t();
        self.line_fmt(format_args!("{p} = getelementptr inbounds {ll}, ptr {data}, i64 {idx}"));
        p
    }

    /// An array's payload pointer, read out of its header.
    fn payload_ptr(&mut self, arr: &str) -> String {
        let dp = self.t();
        self.line_fmt(format_args!("{dp} = getelementptr inbounds %TsArray, ptr {arr}, i32 0, i32 5"));
        let tag = self.tbaa("ts.array.header");
        let data = self.t();
        // The payload is never null: an empty array still has a buffer, which
        // is what lets the bounds check fold rather than testing the pointer.
        self.line_fmt(format_args!("{data} = load ptr, ptr {dp}{tag}, !nonnull !{MD_EMPTY}"));
        data
    }

    /// The payload pointer of a frozen binding's array, kept in a slot of the
    /// body's own from the one read of the binding at entry. A frozen array
    /// is never grown, so its payload never moves; read out of the header at
    /// every index it was reloaded on every turn of a loop with a call in it,
    /// the call being free to have replaced it as far as LLVM knows.
    fn keep_frozen_payload(&mut self, global: &str, arr: &str) {
        let slot = frozen_payload_slot(global);
        if self.frozen_payloads.insert(global.to_string()) {
            self.frame_allocas.push(format!("{slot} = alloca ptr"));
        }
        let data = self.payload_ptr(arr);
        self.line_fmt(format_args!("store ptr {data}, ptr {slot}"));
    }

    /// The element pointer for an index through a local, which for one that
    /// names a cached `TypedArray` view or a frozen binding's array is off the
    /// payload the body kept.
    fn elem_ptr_of(&mut self, b: &Body, base: LocalId, arr: &str, idx: &str, ll: &str) -> String {
        if b.locals[base as usize].cached_view {
            let data = self.t();
            self.line_fmt(format_args!(
                "{data} = load ptr, ptr {}, !nonnull !{MD_EMPTY}",
                ta_data_slot(base)
            ));
            let p = self.t();
            self.line_fmt(format_args!("{p} = getelementptr inbounds {ll}, ptr {data}, i64 {idx}"));
            return p;
        }
        let Some(global) = b.locals[base as usize].frozen_of.as_deref() else {
            return self.elem_ptr(arr, idx, ll);
        };
        assert!(self.frozen_payloads.contains(global), "a frozen payload is read before the binding it belongs to");
        let data = self.t();
        self.line_fmt(format_args!("{data} = load ptr, ptr {}, !nonnull !{MD_EMPTY}", frozen_payload_slot(global)));
        let p = self.t();
        self.line_fmt(format_args!("{p} = getelementptr inbounds {ll}, ptr {data}, i64 {idx}"));
        p
    }

    /// The object a class's fields are in. For a class over a runtime value,
    /// `class X extends EventTarget`, the instance is the runtime's value and
    /// the class's own layout is a block it keeps at a fixed offset after its
    /// header (`runtime/event.c`); every other object is its own.
    fn block_of(&mut self, obj: &str, owner: &FieldOwner) -> String {
        let FieldOwner::Class(class) = owner else { return obj.to_string() };
        if crate::infer::Infer::native_of(self.a, class).is_none() {
            return obj.to_string();
        }
        let at = self.t();
        self.line_fmt(format_args!("{at} = getelementptr inbounds i8, ptr {obj}, i64 8"));
        let tag = self.tbaa("ts.native.ext");
        let block = self.t();
        self.line_fmt(format_args!("{block} = load ptr, ptr {at}{tag}, !nonnull !{MD_EMPTY}"));
        block
    }

    fn field_ptr(&mut self, obj: &str, index: u32, owner: &FieldOwner) -> String {
        let ty = self.layout_name(owner);
        let index = self.struct_slot(owner, index);
        let p = self.t();
        self.line_fmt(format_args!(
            "{p} = getelementptr inbounds {ty}, ptr {obj}, i32 0, i32 {index}"
        ));
        p
    }

    /// Lookup strategy for a union's layout-ID-to-discriminant-literal mapping.
    /// Avoids emitting huge sparse rodata tables when layout IDs span > 1024.
    fn union_tag_lookup(&mut self, union: u32) -> UnionTagLookup {
        let mut seen_ids: HashSet<u32> = HashSet::default();
        let mut entries: Vec<(u32, usize)> = Vec::new();
        for (lit, layout, _) in self.a.union_arms(union) {
            let Some(id) = self.layout_id(&layout) else { continue };
            if !seen_ids.insert(id) {
                continue;
            }
            // The builder interns every member's literal before asking
            // for this, so a miss is a bug there rather than a program
            // this cannot compile.
            let si = self
                .strings
                .iter()
                .position(|s| s == &lit)
                .unwrap_or_else(|| unreachable!("union literal {lit} was never interned"));
            self.used_strings.insert(si);
            entries.push((id, si));
        }
        if entries.is_empty() {
            return UnionTagLookup::Empty;
        }
        if entries.iter().all(|&(_, si)| si == entries[0].1) {
            return UnionTagLookup::Single(entries[0].1);
        }
        let min_lid = entries.iter().map(|&(id, _)| id).min().unwrap();
        let max_lid = entries.iter().map(|&(id, _)| id).max().unwrap();
        let span = max_lid - min_lid;
        if span <= 1024 {
            let sym = format!("@ts.union.{union}.tags");
            if self.union_tables.insert(union) {
                let len = (span as usize) + 1;
                let mut slots = vec!["ptr null".to_string(); len];
                for &(id, si) in &entries {
                    slots[(id - min_lid) as usize] = format!("ptr @.str.{si}");
                }
                let def = format!(
                    "{sym} = internal unnamed_addr constant [{len} x ptr] [{}]\n",
                    slots.join(", ")
                );
                self.emit_deferred_or_pending(sym.clone(), def);
            }
            UnionTagLookup::DenseTable { sym, min_lid, span }
        } else {
            let sym = format!("@ts.union.{union}.tag");
            if self.union_tables.insert(union) {
                let mut str_blocks: Vec<usize> = Vec::new();
                let mut arms: Vec<String> = Vec::with_capacity(entries.len());
                for &(id, si) in &entries {
                    let blk = match str_blocks.iter().position(|&x| x == si) {
                        Some(i) => i,
                        None => {
                            let i = str_blocks.len();
                            str_blocks.push(si);
                            i
                        }
                    };
                    arms.push(format!("i32 {id}, label %s{blk}"));
                }
                let mut def = format!(
                    "\ndefine internal ptr {sym}(i32 %lid) #0 {{\nentry:\n  switch i32 %lid, label %def [ {} ]\n",
                    arms.join(" ")
                );
                for (blk, si) in str_blocks.iter().enumerate() {
                    let _ = writeln!(def, "s{blk}:\n  ret ptr @.str.{si}");
                }
                def.push_str("def:\n  ret ptr null\n}\n");
                self.emit_deferred_or_pending(sym.clone(), def);
            }
            UnionTagLookup::SwitchFn(sym)
        }
    }

    /// A class in a hierarchy keeps its vtable pointer in field zero, so every
    /// declared field sits one slot further along.
    /// The byte offset of every field of a class's `%C.` type, the vtable
    /// pointer first where the class has one.
    fn class_offsets(&self, info: &crate::infer::ClassInfo) -> Vec<u64> {
        self.class_layout(info).0
    }

    /// Where each word of a class's layout sits and how big it is, which is
    /// `%C.<name>` exactly: the vtable, the presence words and the fields, a
    /// narrow one in 32 bits.
    fn class_layout(&self, info: &crate::infer::ClassInfo) -> (Vec<u64>, u64) {
        let t = self.a.target;
        let vt = info.polymorphic.then(|| ll_layout("ptr", t));
        let fields: Vec<(u64, u64)> = self.class_field_lls(&info.name).into_iter().map(|ll| ll_layout(ll, t)).collect();
        let presence = std::iter::repeat_n(ll_layout("i32", t), info.presence_words as usize);
        let rest = info.open.then(|| ll_layout("ptr", t));
        struct_layout(vt.into_iter().chain(presence).chain(rest).chain(fields))
    }

    /// The type each declared field of a class is held at in memory.
    fn class_field_lls(&self, class: &str) -> Vec<&'static str> {
        let Some(info) = self.a.classes.get(class) else { return Vec::new() };
        let narrow = self.narrow.get(class);
        info.fields
            .iter()
            .enumerate()
            .map(|(i, f)| if narrow.is_some_and(|n| n.get(i).copied().unwrap_or(false)) { "i32" } else { f.ty.ll_held(f.repr) })
            .collect()
    }

    /// The bytes a class's instance takes, which is what `new` allocates and
    /// the release gives back.
    fn class_size(&self, class: &str) -> u64 {
        self.a.classes.get(class).map_or(8, |info| self.class_layout(info).1)
    }

    /// Whether a field is held in 32 bits.
    fn narrow_field(&self, owner: &FieldOwner, index: u32) -> bool {
        match owner {
            FieldOwner::Class(c) => self.narrow.get(c).is_some_and(|n| n.get(index as usize).copied().unwrap_or(false)),
            _ => false,
        }
    }

    /// `TsIface`, two pointers: the value and its table.
    fn iface_size(&self) -> u64 {
        let t = self.a.target;
        struct_layout([ll_layout("ptr", t), ll_layout("ptr", t)]).1
    }

    /// How many bytes a layout the emitter itself writes the type of takes,
    /// which is what its allocation asks for and what its trace row carries.
    fn layout_size(&self, owner: &FieldOwner) -> u64 {
        let t = self.a.target;
        let of = |lls: Vec<&str>| struct_layout(lls.into_iter().map(|ll| ll_layout(ll, t))).1;
        match owner {
            FieldOwner::Class(c) => self.class_size(c),
            FieldOwner::Shape(i) => self.a.shapes.get(*i as usize).map_or(8, |sh| sh.size),
            // The tuple's fields and the length word after them, as
            // `tuple_layouts` spells the type.
            FieldOwner::Tuple(i) => match self.a.shapes.get(*i as usize) {
                Some(sh) => of(sh.fields.iter().map(|f| f.ty.ll_held(f.repr)).chain(["i64"]).collect()),
                None => 8,
            },
            FieldOwner::Env(i) => match self.envs.get(*i as usize) {
                Some(fs) if !fs.is_empty() => of(fs.iter().map(|f| f.ll).collect()),
                _ => 8,
            },
            FieldOwner::Frame(i) => match self.frames.get(*i as usize) {
                Some(fs) if !fs.is_empty() => of(fs.iter().map(|f| f.ll).collect()),
                _ => 8,
            },
            // `TsClosure`: five pointers and two i32 descriptor fields (`prototype_desc`, `sig_desc`).
            FieldOwner::Closure => of(vec!["ptr", "ptr", "ptr", "ptr", "ptr", "i32", "i32"]),
            FieldOwner::Cell(_) => 8,
            FieldOwner::Union(_) | FieldOwner::Sum(_) | FieldOwner::Unknown => {
                unreachable!("a union has no field layout")
            }
        }
    }

    fn struct_slot(&self, owner: &FieldOwner, index: u32) -> u32 {
        match owner {
            FieldOwner::Class(class) if index >= self.a.classes[class].fields.len() as u32 => {
                let info = &self.a.classes[class];
                let n = info.fields.len() as u32;
                if info.open && index == n + info.presence_words {
                    u32::from(info.polymorphic) + info.presence_words
                } else {
                    assert!(index < n + info.presence_words);
                    u32::from(info.polymorphic) + index - n
                }
            }
            _ => index + self.field_bias(owner),
        }
    }

    fn field_bias(&self, owner: &FieldOwner) -> u32 {
        match owner {
            FieldOwner::Class(c) => {
                self.a.classes.get(c).map_or(0, |i| u32::from(i.polymorphic) + i.presence_words + u32::from(i.open))
            }
            _ => 0,
        }
    }

    /// The physical index of the first presence word. A class family shares
    /// its prefix; structural layouts keep metadata after their fields.
    fn presence_slot(&self, owner: &FieldOwner) -> Option<u32> {
        if let FieldOwner::Class(class) = owner {
            let info = self.a.classes.get(class)?;
            return (info.presence_words != 0).then_some(u32::from(info.polymorphic));
        }
        let FieldOwner::Shape(i) = owner else { return None };
        crate::infer::shape_tracks_presence(self.a, *i)
            .then(|| self.a.shapes.get(*i as usize).map(|sh| sh.fields.len() as u32))
            .flatten()
    }

    /// Set the presence bit for a field that was just written.
    ///
    /// A no-op for a layout that records nothing, which is most of them, and
    /// for a field whose type cannot be `undefined`, which cannot be absent.
    fn mark_present(&mut self, obj: &str, index: u32, owner: &FieldOwner) {
        // A slot of this layout may hold a value of a wider one, whose
        // presence words, list and record are at its own offsets and not at
        // these: the header says which it is, as it does for the release.
        let wider: Vec<(u32, u32)> = match owner {
            FieldOwner::Shape(shape) if self.a.shapes.get(*shape as usize).is_some_and(|sh| (index as usize) < sh.fields.len()) => {
                let mut seen_lids: HashSet<u32> = HashSet::default();
                self.a
                    .widened
                    .get(shape)
                    .iter()
                    .flat_map(|v| v.iter())
                    .copied()
                    .filter(|w| w != shape && self.shape_live(*w) && matches!(self.a.shape_ty(*w), Ty::Shape(_)))
                    .filter(|w| self.optional_field(&FieldOwner::Shape(*w), index) && self.presence_slot(&FieldOwner::Shape(*w)).is_some())
                    .filter_map(|w| {
                        let lid = self.layout_id(&FieldOwner::Shape(w))?;
                        seen_lids.insert(lid).then_some((w, lid))
                    })
                    .collect()
            }
            _ => Vec::new(),
        };
        if wider.is_empty() {
            return self.mark_present_at(obj, index, owner);
        }
        let kp = self.t();
        self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {obj}, i64 -4"));
        let kind = self.t();
        self.line_fmt(format_args!("{kind} = load i32, ptr {kp}"));
        let shifted = self.t();
        self.line_fmt(format_args!("{shifted} = lshr i32 {kind}, 8"));
        let which = self.t();
        self.line_fmt(format_args!("{which} = and i32 {shifted}, 524287"));
        let labels: Vec<String> = wider.iter().map(|_| self.cont_label()).collect();
        let (own, done) = (self.cont_label(), self.cont_label());
        let arms: Vec<String> = wider.iter().zip(&labels).map(|((_, lid), label)| format!("i32 {lid}, label %{label}")).collect();
        self.line_fmt(format_args!("switch i32 {which}, label %{own} [ {} ]", arms.join(" ")));
        for ((w, _), label) in wider.iter().zip(&labels) {
            let _ = writeln!(self.body, "{label}:");
            self.mark_present_at(obj, index, &FieldOwner::Shape(*w));
            self.line_fmt(format_args!("br label %{done}"));
        }
        let _ = writeln!(self.body, "{own}:");
        self.mark_present_at(obj, index, owner);
        self.line_fmt(format_args!("br label %{done}"));
        let _ = writeln!(self.body, "{done}:");
    }

    /// The declared names of an `open` layout as a constant the runtime
    /// reads one out of by its field: each name's length in two bytes of
    /// seven bits and then the name, as `Builder::layout_names` writes the
    /// table the readers take.
    fn rest_names(&mut self, shape: u32) -> (String, usize) {
        if let Some(known) = self.rest_names.get(&shape) {
            return known.clone();
        }
        let mut table: Vec<u8> = Vec::new();
        for field in &self.a.shapes[shape as usize].fields {
            let name = crate::ty::wtf8(&field.name).0;
            table.extend([(name.len() >> 7) as u8, (name.len() & 127) as u8]);
            table.extend(name);
        }
        let symbol = format!("@ts.rest.names.{shape}");
        let def = format!(
            "{symbol} = private unnamed_addr constant [{} x i8] c\"{}\"\n",
            table.len(),
            escape(&table)
        );
        if self.parallel_worker {
            self.deferred_globals.entry(symbol.clone()).or_insert(def);
        } else {
            self.pending_globals.push(def);
        }
        self.rest_names.insert(shape, (symbol.clone(), table.len()));
        (symbol, table.len())
    }

    /// The record an `open` layout's value keeps, or null: loaded for the
    /// runtime, which is what asks whether there is one.
    fn rest_pointer(&mut self, obj: &str, shape: u32) -> Option<String> {
        let rest = crate::infer::shape_rest_slot(self.a, shape)?;
        let rp = self.t();
        self.line_fmt(format_args!("{rp} = getelementptr inbounds %S.{shape}, ptr {obj}, i32 0, i32 {rest}"));
        let held = self.t();
        self.line_fmt(format_args!("{held} = load ptr, ptr {rp}"));
        Some(held)
    }

    fn mark_present_at(&mut self, obj: &str, index: u32, owner: &FieldOwner) {
        let Some(first) = self.presence_slot(owner) else { return };
        let slot = first + index / 32;
        if !self.optional_field(owner, index) {
            return;
        }
        let name = self.layout_name(owner);
        let pp = self.t();
        self.line_fmt(format_args!(
            "{pp} = getelementptr inbounds {name}, ptr {obj}, i32 0, i32 {slot}"
        ));
        let cur = self.t();
        self.line_fmt(format_args!("{cur} = load i32, ptr {pp}"));
        let set = self.t();
        self.line_fmt(format_args!("{set} = or i32 {cur}, {}", 1u32 << (index % 32)));
        self.line_fmt(format_args!("store i32 {set}, ptr {pp}"));
        // A property written for the first time goes to the end of the
        // order, which is the whole of what the list is for: the literal's
        // order cannot say where a later one goes.
        if let FieldOwner::Shape(shape) = owner
            && let Some((slot, words)) = crate::infer::shape_log(self.a, *shape)
        {
            let was = self.t();
            self.line_fmt(format_args!("{was} = and i32 {cur}, {}", 1u32 << (index % 32)));
            let fresh = self.t();
            self.line_fmt(format_args!("{fresh} = icmp eq i32 {was}, 0"));
            let (add, done) = (self.cont_label(), self.cont_label());
            self.line_fmt(format_args!("br i1 {fresh}, label %{add}, label %{done}"));
            let _ = writeln!(self.body, "{add}:");
            let log = self.t();
            self.line_fmt(format_args!("{log} = getelementptr inbounds %S.{shape}, ptr {obj}, i32 0, i32 {slot}"));
            self.rt_used("ts_order_add");
            self.line_fmt(format_args!("call void @ts_order_add(ptr {log}, i32 {}, i32 {})", words * 4, index + 1));
            // And to the end of the record, where the value keeps one: its
            // order is the record's then, the properties its type does not
            // declare standing among the ones it does.
            if let Some(rest) = self.rest_pointer(obj, *shape) {
                let (names, size) = self.rest_names(*shape);
                self.rt_used("ts_rest_note");
                self.line_fmt(format_args!("call void @ts_rest_note(ptr {rest}, ptr {names}, i32 {size}, i32 {index})"));
            }
            self.line_fmt(format_args!("br label %{done}"));
            let _ = writeln!(self.body, "{done}:");
        }
    }

    /// What a layout's own order says about a value built whole: each
    /// property in the order the layout enumerates, where the value has it.
    fn layout_log(&self, shape: u32, present: &crate::mir::Presence, spread: &[(Operand, Vec<(u32, u32)>)]) -> Vec<crate::mir::LogStep> {
        use crate::mir::LogStep;
        let sh = &self.a.shapes[shape as usize];
        let tracks = crate::infer::shape_presence_words(self.a, shape) != 0;
        let order = match sh.key_orders.get(present.order as usize) {
            Some(order) if sh.key_orders.len() > 1 => order.clone(),
            _ => crate::build::json_key_order(sh),
        };
        let mut steps = Vec::new();
        for name in &order {
            let Some(i) = sh.fields.iter().position(|f| &f.name == name) else { continue };
            if !tracks || !sh.fields[i].may_be_absent() || present.word(i / 32) & (1u32 << (i % 32)) != 0 {
                steps.push(LogStep::Key(i as u32));
                continue;
            }
            for (at, (_, carried)) in spread.iter().enumerate() {
                for (from, to) in carried {
                    if *to as usize == i {
                        steps.push(LogStep::Carried { word: at as u32, bit: *from, field: i as u32 });
                    }
                }
            }
        }
        steps
    }

    /// The list an `ordered` layout's new value starts with. What the literal
    /// knows is written as constants, and from the first entry that is the
    /// run's to decide the rest go through the runtime, which keeps each
    /// property where it first appeared.
    fn write_log(&mut self, b: &Body, obj: &str, shape: u32, steps: &[crate::mir::LogStep], spread: &[(Operand, Vec<(u32, u32)>)]) {
        use crate::mir::LogStep;
        let Some((slot, words)) = crate::infer::shape_log(self.a, shape) else { return };
        let cap = words * 4;
        let mut known: Vec<u8> = Vec::new();
        let mut rest = steps;
        while let [LogStep::Key(k), tail @ ..] = rest {
            let entry = (*k + 1) as u8;
            if !known.contains(&entry) {
                known.push(entry);
            }
            rest = tail;
        }
        known.resize(cap as usize, 0);
        for w in 0..words {
            let at = (4 * w) as usize;
            let word = u32::from_le_bytes([known[at], known[at + 1], known[at + 2], known[at + 3]]);
            let pp = self.t();
            self.line_fmt(format_args!("{pp} = getelementptr inbounds %S.{shape}, ptr {obj}, i32 0, i32 {}", slot + w));
            self.line_fmt(format_args!("store i32 {}, ptr {pp}", word as i32));
        }
        if rest.is_empty() {
            return;
        }
        let log = self.t();
        self.line_fmt(format_args!("{log} = getelementptr inbounds %S.{shape}, ptr {obj}, i32 0, i32 {slot}"));
        for step in rest {
            match step {
                LogStep::Key(k) => {
                    self.rt_used("ts_order_add");
                    self.line_fmt(format_args!("call void @ts_order_add(ptr {log}, i32 {cap}, i32 {})", k + 1));
                }
                LogStep::Carried { word, bit, field } => {
                    let (wv, wll) = self.operand(b, &spread[*word as usize].0);
                    let wv = self.coerce(&wv, &wll, "i32");
                    let one = self.t();
                    self.line_fmt(format_args!("{one} = lshr i32 {wv}, {bit}"));
                    let has = self.t();
                    self.line_fmt(format_args!("{has} = and i32 {one}, 1"));
                    let entry = self.t();
                    self.line_fmt(format_args!("{entry} = mul i32 {has}, {}", field + 1));
                    self.rt_used("ts_order_add");
                    self.line_fmt(format_args!("call void @ts_order_add(ptr {log}, i32 {cap}, i32 {entry})"));
                }
                LogStep::Log { first, words: n, map } => {
                    let from = self.t();
                    self.frame_allocas.push(format!("{from} = alloca [{n} x i32], align 4"));
                    for j in 0..*n {
                        let (wv, wll) = self.operand(b, &spread[(first + j) as usize].0);
                        let wv = self.coerce(&wv, &wll, "i32");
                        let pp = self.t();
                        self.line_fmt(format_args!("{pp} = getelementptr inbounds [{n} x i32], ptr {from}, i32 0, i32 {j}"));
                        self.line_fmt(format_args!("store i32 {wv}, ptr {pp}"));
                    }
                    let name = match self.order_maps.get(map) {
                        Some(name) => name.clone(),
                        None => {
                            let name = format!("@ts.order.map.{}", fnv128_hex(map));
                            let def = format!(
                                "{name} = private unnamed_addr constant [{} x i8] c\"{}\"\n",
                                map.len(),
                                escape(map)
                            );
                            if self.parallel_worker {
                                self.deferred_globals.entry(name.clone()).or_insert(def);
                            } else {
                                self.pending_globals.push(def);
                            }
                            self.order_maps.insert(map.clone(), name.clone());
                            name
                        }
                    };
                    self.rt_used("ts_order_copy");
                    self.line_fmt(format_args!(
                        "call void @ts_order_copy(ptr {log}, i32 {cap}, ptr {from}, i32 {}, ptr {name})",
                        n * 4
                    ));
                }
            }
        }
    }

    /// A presence word stored whole, which is what `delete` does: every
    /// property it now says is absent comes out of the order too, so one put
    /// back later goes to the end as node puts it.
    fn forget_absent(&mut self, obj: &str, index: u32, owner: &FieldOwner, v: &str, ll: &str) {
        let FieldOwner::Shape(shape) = owner else { return };
        let Some((slot, words)) = crate::infer::shape_log(self.a, *shape) else { return };
        let Some(first) = self.presence_slot(owner) else { return };
        let presence = crate::infer::shape_presence_words(self.a, *shape);
        if index < first || index >= first + presence {
            return;
        }
        let word = index - first;
        let optional = self.a.shapes[*shape as usize]
            .fields
            .iter()
            .enumerate()
            .filter(|(i, f)| *i as u32 / 32 == word && f.may_be_absent())
            .fold(0u32, |mask, (i, _)| mask | (1u32 << (i % 32)));
        let bits = self.coerce(v, ll, "i32");
        let absent = self.t();
        self.line_fmt(format_args!("{absent} = xor i32 {bits}, -1"));
        let mask = self.t();
        self.line_fmt(format_args!("{mask} = and i32 {absent}, {}", optional as i32));
        let log = self.t();
        self.line_fmt(format_args!("{log} = getelementptr inbounds %S.{shape}, ptr {obj}, i32 0, i32 {slot}"));
        self.rt_used("ts_order_forget");
        self.line_fmt(format_args!("call void @ts_order_forget(ptr {log}, i32 {}, i32 {}, i32 {mask})", words * 4, 32 * word));
        if let Some(rest) = self.rest_pointer(obj, *shape) {
            let (names, size) = self.rest_names(*shape);
            self.rt_used("ts_rest_forget");
            self.line_fmt(format_args!("call void @ts_rest_forget(ptr {rest}, ptr {names}, i32 {size}, i32 {}, i32 {mask})", 32 * word));
        }
    }

    /// Whether the field at this index can be absent, which is what having a
    /// bit is for. The index is the one the MIR names, before any vtable bias.
    fn optional_field(&self, owner: &FieldOwner, index: u32) -> bool {
        let fields = match owner {
            FieldOwner::Shape(i) => match self.a.shapes.get(*i as usize) {
                Some(sh) => &sh.fields,
                None => return false,
            },
            FieldOwner::Class(c) => match self.a.classes.get(c) {
                Some(ci) => &ci.fields,
                None => return false,
            },
            _ => return false,
        };
        fields
            .get(index as usize)
            .is_some_and(crate::infer::Field::may_be_absent)
    }

    fn layout_name(&mut self, owner: &FieldOwner) -> String {
        match owner {
            FieldOwner::Class(c) => format!("%C.{c}"),
            FieldOwner::Shape(i) => format!("%S.{i}"),
            FieldOwner::Tuple(i) => format!("%T.{i}"),
            FieldOwner::Env(i) => format!("%Env.{}", self.env_representative.get(*i as usize).copied().unwrap_or(*i)),
            FieldOwner::Frame(i) => format!("%AFrame.{i}"),
            FieldOwner::Closure => "%TsClosure".to_string(),
            // What the collector walks of one is a counted value, and every
            // value it can walk is a word.
            FieldOwner::Cell(_) => "{ ptr }".to_string(),
            // A union has no fields of its own: its release dispatches on the
            // tag and runs a member's, so nothing asks it for a layout.
            FieldOwner::Union(_) | FieldOwner::Sum(_) | FieldOwner::Unknown => {
                unreachable!("a union has no field layout")
            }
        }
    }

    // ----------------------------------------------------------- values

    fn integer_resize(&mut self, value: String, from: u32, to: u32, signed: bool) -> String {
        if from == to { return value; }
        let op = if from > to { "trunc" } else if signed { "sext" } else { "zext" };
        let out = self.t();
        self.line_fmt(format_args!("{out} = {op} i{from} {value} to i{to}"));
        out
    }

    fn integer_expr(&mut self, expr: &IntegerExpr, args: &[String]) -> String {
        // Keeping the complete upper word lets LLVM recognize a sign-extended
        // machine integer. An i96 product otherwise legalizes into an unsigned
        // multiply plus a separate sign correction instead of one signed mul.
        let width = if expr.width > 64 { 128 } else { expr.width };
        match &expr.op {
            IntegerOp::Words { low, high } => {
                let low = self.integer_resize(args[*low].clone(), 64, width, false);
                if let Some(high) = high {
                    let high = self.integer_resize(args[*high].clone(), 64, width, false);
                    let shifted = self.t();
                    self.line_fmt(format_args!("{shifted} = shl i{width} {high}, 64"));
                    let out = self.t();
                    self.line_fmt(format_args!("{out} = or i{width} {low}, {shifted}"));
                    out
                } else { low }
            }
            IntegerOp::Binary(op, a, b) => {
                let a = self.integer_expr(a, args);
                let b = self.integer_expr(b, args);
                let op = match op {
                    BinOp::Add => "add", BinOp::Sub => "sub", BinOp::Mul => "mul",
                    BinOp::BitAnd => "and", BinOp::BitOr => "or", BinOp::BitXor => "xor",
                    BinOp::Div => "sdiv", BinOp::Rem => "srem",
                    BinOp::Eq => "icmp eq", BinOp::Ne => "icmp ne",
                    BinOp::Lt => "icmp slt", BinOp::Le => "icmp sle",
                    BinOp::Gt => "icmp sgt", BinOp::Ge => "icmp sge",
                    _ => unreachable!("non-modular integer operation"),
                };
                let out = self.t();
                self.line_fmt(format_args!("{out} = {op} i{width} {a}, {b}"));
                if op.starts_with("icmp ") { self.integer_resize(out, 1, width, false) } else { out }
            }
            IntegerOp::UnsignedDivision { remainder, dividend, divisor } => {
                let dividend = self.integer_expr(dividend, args);
                let divisor = self.integer_expr(divisor, args);
                let out = self.t();
                let op = if *remainder { "urem" } else { "udiv" };
                self.line_fmt(format_args!("{out} = {op} i{width} {dividend}, {divisor}"));
                out
            }
            IntegerOp::WordDivision { signed, remainder, dividend, divisor } => {
                self.word_division(*signed, *remainder, dividend, divisor, args)
            }
            IntegerOp::Unary { negate, value } => {
                let value = self.integer_expr(value, args);
                let out = self.t();
                let operation = if *negate { format!("sub i{width} 0, {value}") } else { format!("xor i{width} {value}, -1") };
                self.line_fmt(format_args!("{out} = {operation}"));
                out
            }
            IntegerOp::Shift { right, value } => {
                let from = if value.width > 64 { 128 } else { value.width };
                let value = self.integer_expr(value, args);
                let count = right.unsigned_abs();
                if count >= u64::from(from) { return "0".into(); }
                let out = self.t();
                let op = if *right >= 0 { "lshr" } else { "shl" };
                self.line_fmt(format_args!("{out} = {op} i{from} {value}, {count}"));
                self.integer_resize(out, from, width, false)
            }
            IntegerOp::DynamicShift { right, value, count } => {
                let source_width = if count.width > 64 { 128 } else { count.width };
                let count_width = source_width.max(8);
                let value = self.integer_expr(value, args);
                let count = self.integer_expr(count, args);
                let count = self.integer_resize(count, source_width, count_width, true);
                let negative = self.t();
                self.line_fmt(format_args!("{negative} = icmp slt i{count_width} {count}, 0"));
                let negated = self.t();
                self.line_fmt(format_args!("{negated} = sub i{count_width} 0, {count}"));
                let magnitude = self.t();
                self.line_fmt(format_args!("{magnitude} = select i1 {negative}, i{count_width} {negated}, i{count_width} {count}"));
                let in_range = self.t();
                self.line_fmt(format_args!("{in_range} = icmp ult i{count_width} {magnitude}, {width}"));
                let clamped = self.t();
                self.line_fmt(format_args!("{clamped} = select i1 {in_range}, i{count_width} {magnitude}, i{count_width} {}", width - 1));
                let clamped = self.integer_resize(clamped, count_width, width, false);
                let left = self.t();
                self.line_fmt(format_args!("{left} = shl i{width} {value}, {clamped}"));
                let left_result = self.t();
                self.line_fmt(format_args!("{left_result} = select i1 {in_range}, i{width} {left}, i{width} 0"));
                let right_result = self.t();
                self.line_fmt(format_args!("{right_result} = ashr i{width} {value}, {clamped}"));
                let (negative_result, positive_result) = if *right { (left_result, right_result) } else { (right_result, left_result) };
                let out = self.t();
                self.line_fmt(format_args!("{out} = select i1 {negative}, i{width} {negative_result}, i{width} {positive_result}"));
                out
            }
            IntegerOp::ArithmeticShift { right, value } => {
                let value = self.integer_expr(value, args);
                let out = self.t();
                self.line_fmt(format_args!("{out} = ashr i{width} {value}, {right}"));
                out
            }
            IntegerOp::Truncate(value) => {
                let from = if value.width > 64 { 128 } else { value.width };
                let value = self.integer_expr(value, args);
                self.integer_resize(value, from, width, false)
            }
        }
    }

    /// Returns the LLVM value and its type. `void` means the rvalue produced
    /// nothing, which happens for a call to a helper that returns nothing.
    fn rvalue(&mut self, b: &Body, rv: &RValue, want: Option<(Ty, Repr)>) -> (String, String) {
        match rv {
            RValue::Integer { expr, args, signed } => {
                let args = args.iter().map(|a| self.operand(b, a).0).collect::<Vec<_>>();
                let value = self.integer_expr(expr, &args);
                (self.integer_resize(value, expr.width, 64, *signed), "i64".into())
            }
            RValue::Use(o) => self.operand(b, o),
            // The pool of thunks for one signature, as a pointer to its
            // descriptor. Written once per signature and shared by every
            // registration of it.
            RValue::FfiPool(sig) => (self.ffi_pool(sig), "ptr".into()),
            // The same walk a wrapper's answer takes, emitted where a member
            // read is written. `%mark` there is a name the wrapper had and
            // this does not, so the scope's mark is an operand.
            RValue::NapiInto(x) => {
                let (v, _) = self.operand(b, &x.0);
                let mut out = String::new();
                let mut t = self.tmp as usize;
                let r = self.napi_into(&mut out, &mut t, &v, &x.1, x.2);
                self.tmp = t as u32;
                self.body.push_str(&out);
                (r, "ptr".to_string())
            }
            // The argument vector is an `alloca`, which no runtime helper can
            // take a variadic list for: what the addon reads back through
            // `napi_get_cb_info` is this array and nothing is copied into it.
            RValue::NapiCall(x) => {
                let (f, _) = self.operand(b, &x.0);
                let (recv, _) = self.operand(b, &x.1);
                let (mark, _) = self.operand(b, &x.3);
                let args: Vec<String> =
                    x.2.iter().map(|a| self.operand(b, a).0).collect();
                let n = args.len();
                let argv = self.napi_argv(&args);
                self.rt_used("ts_napi_call_on");
                let out = self.t();
                self.call_line(
                    &format!("{out} = "),
                    &format!(
                        "ptr @ts_napi_call_on(ptr {f}, ptr {recv}, i64 {n}, {argv}, i64 {mark})"
                    ),
                );
                (out, "ptr".to_string())
            }
            RValue::NapiExports(a) => {
                let v = self.t();
                self.line_fmt(format_args!("{v} = load ptr, ptr @ts.napi.{a}.exports"));
                (v, "ptr".to_string())
            }
            RValue::NapiNew(x) => {
                let (cls, _) = self.operand(b, &x.0);
                let (mark, _) = self.operand(b, &x.2);
                let args: Vec<String> = x.1.iter().map(|a| self.operand(b, a).0).collect();
                let argv = self.napi_argv(&args);
                self.rt_used("ts_napi_construct");
                let out = self.t();
                self.call_line(
                    &format!("{out} = "),
                    &format!(
                        "ptr @ts_napi_construct(ptr {cls}, i64 {}, {argv}, i64 {mark})",
                        args.len()
                    ),
                );
                (out, "ptr".to_string())
            }
            RValue::NapiFrom(x) => {
                let (handle, _) = self.operand(b, &x.0);
                let (mark, _) = self.operand(b, &x.3);
                let mut out = String::new();
                // The wrapper's temporaries are numbered from zero and a body's
                // from its own counter, so this borrows the body's and hands it
                // back: two conversions in one function must not collide.
                let mut t = self.tmp as usize;
                let outer = std::mem::replace(&mut self.napi_mark, mark);
                let v = self.napi_from(&mut out, &mut t, &handle, &x.1, x.2);
                self.napi_mark = outer;
                self.tmp = t as u32;
                self.body.push_str(&out);
                (v, x.1.ll_repr(x.2).to_string())
            }
            RValue::Load(p) => self.load_place(b, p),
            // Which member a union holds is the high half of the `kind` word
            // in the eight bytes before the payload, and the answer is the
            // literal that member declares. The literals are a constant table,
            // so this is a load and an index rather than a chain of compares.
            // The layout number out of the header, which is what `UnionTag`
            // reads before it looks the literal up.
            RValue::UnionIndex(value) => {
                let (obj, _) = self.operand(b, value);
                let hdr = self.t();
                self.line_fmt(format_args!("{hdr} = getelementptr inbounds i8, ptr {obj}, i64 -4"));
                let kind = self.t();
                self.line_fmt(format_args!("{kind} = load i32, ptr {hdr}"));
                let shifted = self.t();
                self.line_fmt(format_args!("{shifted} = lshr i32 {kind}, 8"));
                // The top four bits of the word are the collector's, so the
                // layout number is masked out of it rather than shifted out.
                let idx = self.t();
                self.line_fmt(format_args!("{idx} = and i32 {shifted}, 524287"));
                let wide = self.t();
                self.line_fmt(format_args!("{wide} = zext i32 {idx} to i64"));
                (wide, "i64".into())
            }
            RValue::UnionTag { value, union } => {
                match self.union_tag_lookup(*union) {
                    UnionTagLookup::Empty => ("null".into(), "ptr".into()),
                    UnionTagLookup::Single(si) => (format!("@.str.{si}"), "ptr".into()),
                    UnionTagLookup::DenseTable { sym, min_lid, span } => {
                        let (obj, _) = self.operand(b, value);
                        let hdr = self.t();
                        self.line_fmt(format_args!("{hdr} = getelementptr inbounds i8, ptr {obj}, i64 -4"));
                        let kind = self.t();
                        self.line_fmt(format_args!("{kind} = load i32, ptr {hdr}"));
                        let shifted = self.t();
                        self.line_fmt(format_args!("{shifted} = lshr i32 {kind}, 8"));
                        // The top four bits of the word are the collector's, so the
                        // layout number is masked out of it rather than shifted out.
                        let idx = self.t();
                        self.line_fmt(format_args!("{idx} = and i32 {shifted}, 524287"));
                        let off = if min_lid == 0 {
                            idx
                        } else {
                            let o = self.t();
                            self.line_fmt(format_args!("{o} = sub i32 {idx}, {min_lid}"));
                            o
                        };
                        let id = self.label_id();
                        let (ok_lbl, no_lbl, dn_lbl) = (
                            format!("ut{id}.ok"),
                            format!("ut{id}.no"),
                            format!("ut{id}.dn"),
                        );
                        let inb = self.t();
                        self.line_fmt(format_args!("{inb} = icmp ule i32 {off}, {span}"));
                        self.line_fmt(format_args!(
                            "br i1 {inb}, label %{ok_lbl}, label %{no_lbl}, !prof !{MD_WARM}"
                        ));
                        let _ = writeln!(self.body, "{ok_lbl}:");
                        let wide = self.t();
                        self.line_fmt(format_args!("{wide} = zext i32 {off} to i64"));
                        let slot = self.t();
                        self.line_fmt(format_args!(
                            "{slot} = getelementptr inbounds ptr, ptr {sym}, i64 {wide}"
                        ));
                        let loaded = self.t();
                        self.line_fmt(format_args!("{loaded} = load ptr, ptr {slot}"));
                        self.line_fmt(format_args!("br label %{dn_lbl}"));
                        let _ = writeln!(self.body, "{no_lbl}:");
                        self.line_fmt(format_args!("br label %{dn_lbl}"));
                        let _ = writeln!(self.body, "{dn_lbl}:");
                        let out = self.t();
                        self.line_fmt(format_args!(
                            "{out} = phi ptr [ {loaded}, %{ok_lbl} ], [ null, %{no_lbl} ]"
                        ));
                        (out, "ptr".into())
                    }
                    UnionTagLookup::SwitchFn(sym) => {
                        let (obj, _) = self.operand(b, value);
                        let hdr = self.t();
                        self.line_fmt(format_args!("{hdr} = getelementptr inbounds i8, ptr {obj}, i64 -4"));
                        let kind = self.t();
                        self.line_fmt(format_args!("{kind} = load i32, ptr {hdr}"));
                        let shifted = self.t();
                        self.line_fmt(format_args!("{shifted} = lshr i32 {kind}, 8"));
                        // The top four bits of the word are the collector's, so the
                        // layout number is masked out of it rather than shifted out.
                        let idx = self.t();
                        self.line_fmt(format_args!("{idx} = and i32 {shifted}, 524287"));
                        let out = self.t();
                        self.line_fmt(format_args!("{out} = call ptr {sym}(i32 {idx})"));
                        (out, "ptr".into())
                    }
                }
            }
            RValue::IsExactClass { value, base, class } => {
                if !self.live_classes.is_empty() && !self.live_classes.contains(class) {
                    return ("0".into(), "i1".into());
                }
                let (obj, _) = self.operand(b, value);
                let tag = self.tbaa(&format!("ts.vtable.{base}"));
                let vp = self.t();
                self.line_fmt(format_args!(
                    "{vp} = getelementptr inbounds %C.{base}, ptr {obj}, i32 0, i32 0"
                ));
                let vt = self.t();
                self.line_fmt(format_args!("{vt} = load ptr, ptr {vp}{tag}"));
                let eq = self.t();
                self.line_fmt(format_args!("{eq} = icmp eq ptr {vt}, @vt.{class}"));
                (eq, "i1".into())
            }
            RValue::IsInstance { value, base, class } => {
                let (obj, _) = self.operand(b, value);
                let desc = self.descendants(class);
                if desc.is_empty() {
                    return ("false".to_string(), "i1".into());
                }
                if crate::infer::Infer::native_of(self.a, base).is_none()
                    && desc.len() >= 3
                    && let Some((lo, hi)) = self.class_id_range(class)
                {
                    let hdr = self.t();
                    self.line_fmt(format_args!("{hdr} = getelementptr inbounds i8, ptr {obj}, i64 -4"));
                    let kind = self.t();
                    self.line_fmt(format_args!("{kind} = load i32, ptr {hdr}"));
                    let shifted = self.t();
                    self.line_fmt(format_args!("{shifted} = lshr i32 {kind}, 8"));
                    let id = self.t();
                    self.line_fmt(format_args!("{id} = and i32 {shifted}, 524287"));
                    let delta = self.t();
                    self.line_fmt(format_args!("{delta} = sub i32 {id}, {lo}"));
                    let ok = self.t();
                    self.line_fmt(format_args!("{ok} = icmp ule i32 {delta}, {}", hi - lo));
                    return (ok, "i1".into());
                }
                let tag = self.tbaa(&format!("ts.vtable.{base}"));
                let vt = self.t();
                if crate::infer::Infer::native_of(self.a, base).is_some() {
                    // A runtime value the runtime made has no block, and so no
                    // vtable, and is an instance of no program class: a null
                    // block reads as a vtable that matches none of them.
                    let at = self.t();
                    self.line_fmt(format_args!("{at} = getelementptr inbounds i8, ptr {obj}, i64 8"));
                    let ext = self.tbaa("ts.native.ext");
                    let block = self.t();
                    self.line_fmt(format_args!("{block} = load ptr, ptr {at}{ext}"));
                    let has = self.t();
                    self.line_fmt(format_args!("{has} = icmp ne ptr {block}, null"));
                    let n = self.tmp;
                    let (read, none, join) = (format!("ni{n}"), format!("nn{n}"), format!("nj{n}"));
                    self.line_fmt(format_args!("br i1 {has}, label %{read}, label %{none}"));
                    let _ = writeln!(self.body, "{none}:");
                    self.line_fmt(format_args!("br label %{join}"));
                    let _ = writeln!(self.body, "{read}:");
                    let loaded = self.t();
                    self.line_fmt(format_args!("{loaded} = load ptr, ptr {block}{tag}"));
                    self.line_fmt(format_args!("br label %{join}"));
                    let _ = writeln!(self.body, "{join}:");
                    self.line_fmt(format_args!("{vt} = phi ptr [ null, %{none} ], [ {loaded}, %{read} ]"));
                } else {
                    let vp = self.t();
                    self.line_fmt(format_args!(
                        "{vp} = getelementptr inbounds %C.{base}, ptr {obj}, i32 0, i32 0"
                    ));
                    self.line_fmt(format_args!("{vt} = load ptr, ptr {vp}{tag}"));
                }
                // Every class that answers yes is known here, so this is an
                // identity test against their vtables rather than a walk.
                let mut acc: Option<String> = None;
                for c in desc {
                    let eq = self.t();
                    self.line_fmt(format_args!("{eq} = icmp eq ptr {vt}, @vt.{c}"));
                    acc = Some(match acc {
                        None => eq,
                        Some(prev) => {
                            let o = self.t();
                            self.line_fmt(format_args!("{o} = or i1 {prev}, {eq}"));
                            o
                        }
                    });
                }
                (acc.unwrap_or_else(|| "false".to_string()), "i1".into())
            }
            RValue::Len(o) => {
                if let Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) = o
                    && b.locals[*l as usize].cached_view
                {
                    let t = self.t();
                    self.line_fmt(format_args!(
                        "{t} = load i64, ptr {}, !range !{MD_RANGE}",
                        ta_len_slot(*l)
                    ));
                    (t, "i64".into())
                } else {
                    let (v, _) = self.operand(b, o);
                    let p = self.t();
                    self.line_fmt(format_args!(
                        "{p} = getelementptr inbounds %TsArray, ptr {v}, i32 0, i32 2"
                    ));
                    let tag = self.tbaa("ts.array.header");
                    let t = self.t();
                    self.line_fmt(format_args!("{t} = load i64, ptr {p}{tag}, !range !{MD_RANGE}"));
                    (t, "i64".into())
                }
            }
            RValue::Cast { op, val } => {
                let (v, _) = self.operand(b, val);
                let t = self.t();
                match op {
                    CastOp::IntToF64 => {
                        self.line_fmt(format_args!("{t} = sitofp i64 {v} to double"));
                        (t, "double".into())
                    }
                    CastOp::F64ToInt => {
                        self.line_fmt(format_args!("{t} = fptosi double {v} to i64"));
                        (t, "i64".into())
                    }
                }
            }
            RValue::Unary(op, o) => {
                let (v, ll) = self.operand(b, o);
                let t = self.t();
                match op {
                    UnOp::Neg if ll == "double" => {
                        let ff = self.ffast();
                        self.line_fmt(format_args!("{t} = fneg {ff}double {v}"))
                    }
                    UnOp::Neg => self.line_fmt(format_args!("{t} = sub nsw i64 0, {v}")),
                    UnOp::Not => self.line_fmt(format_args!("{t} = xor i1 {v}, true")),
                    UnOp::BitNot => self.line_fmt(format_args!("{t} = xor i64 {v}, -1")),
                    UnOp::Trunc32 => {
                        let n = self.t();
                        self.line_fmt(format_args!("{n} = trunc i64 {v} to i32"));
                        self.line_fmt(format_args!("{t} = sext i32 {n} to i64"));
                    }
                    UnOp::ToUint32 => {
                        let n = self.t();
                        self.line_fmt(format_args!("{n} = trunc i64 {v} to i32"));
                        self.line_fmt(format_args!("{t} = zext i32 {n} to i64"));
                    }
                }
                let out = if matches!(op, UnOp::Not) { "i1".into() } else { ll };
                (t, out)
            }
            RValue::Binary(op, x, y) => self.binary(b, *op, x, y),
            RValue::ConcatN(xs) => self.concat_n(b, xs, "ts_str_concat_n"),
            RValue::AppendN(xs) => self.concat_n(b, xs, "ts_str_append_n"),
            RValue::Call { func, args } => self.call(b, func, args, want),
            RValue::Array { elem, elem_repr, items, on_stack } => {
                self.array(b, elem, *elem_repr, items, *on_stack)
            }
            RValue::New { class, args, on_stack, ctor } => {
                self.new_object(b, class, args, *on_stack, *ctor)
            }
            RValue::NativeNew { class } => {
                let blank = match crate::infer::Infer::native_of(self.a, class) {
                    Some(Ty::Event) => "ts_event_blank",
                    Some(Ty::EventTarget) => "ts_target_new",
                    other => unreachable!("`{class}` extends no runtime value: {other:?}"),
                };
                self.rt_used(blank);
                let value = self.t();
                self.line_fmt(format_args!("{value} = call ptr @{blank}()"));
                // The block is what `new` of the class makes, vtable and all,
                // and the value takes the reference that made it.
                let (block, _) = self.new_object(b, class, &[], false, false);
                self.rt_used("ts_native_attach");
                self.line_fmt(format_args!("call void @ts_native_attach(ptr {value}, ptr {block})"));
                (value, "ptr".into())
            }
            RValue::Closure { func, env, env_shape, kind, function_kind } => {
                let prototype = match function_kind {
                    crate::ty::FunctionKind::Ordinary => want.as_ref().map_or(-2i32, |(ty, _)| {
                        let id = self.desc_id(ty);
                        if id >= 0 && self.desc_live(ty) { id as i32 } else { -2 }
                    }),
                    crate::ty::FunctionKind::Generator => -2,
                    crate::ty::FunctionKind::Arrow | crate::ty::FunctionKind::NonConstructor => -1,
                };
                let sig_desc = if self.closure_inline_lid.is_some() {
                    want.as_ref().map_or(-1i32, |(ty, _)| {
                        let inner = ty.inner();
                        if matches!(inner, Ty::Fn(_)) {
                            let id = self.desc_id(inner);
                            if id >= 0 && self.desc_live(inner) { id as i32 } else { -1 }
                        } else {
                            -1
                        }
                    })
                } else {
                    -1
                };
                if *kind == ClosureKind::Static {
                    assert!(env.is_empty(), "a static closure has no captured environment");
                    let sym = func.trim_start_matches('@');
                    if self.static_closures.insert(sym.to_string()) {
                        let header_kind =
                            self.closure_inline_lid.map_or(0u32, |clid| TS_OBJ_PLAIN | (clid << 8));
                        let def = format!(
                            "@{sym}.value = internal thread_local(localexec) global {{ i32, i32, %TsClosure }} {{ i32 0, i32 {header_kind}, %TsClosure {{ ptr @{sym}, ptr null, ptr null, ptr null, ptr null, i32 {prototype}, i32 {sig_desc} }} }}, align 8\n"
                        );
                        if self.parallel_worker {
                            self.deferred_globals.entry(format!("@{sym}.value")).or_insert(def);
                        } else {
                            self.globals.push_str(&def);
                        }
                    }
                    self.intrinsics.insert("declare ptr @llvm.threadlocal.address.p0(ptr)".into());
                    let at = self.t();
                    self.line_fmt(format_args!("{at} = call ptr @llvm.threadlocal.address.p0(ptr @{sym}.value)"));
                    let value = self.t();
                    self.line_fmt(format_args!("{value} = getelementptr inbounds {{ i32, i32, %TsClosure }}, ptr {at}, i32 0, i32 2"));
                    return (value, "ptr".into());
                }
                let region = self.into_region.take();
                let skip_env =
                    env.is_empty() && !matches!(kind, ClosureKind::Founder | ClosureKind::Class);
                let direct_closure = !skip_env && self.direct_closure_envs.contains(env_shape);
                let envp = if skip_env {
                    "null".to_string()
                } else if direct_closure {
                    let (v, ll) = self.operand(b, &env[0]);
                    let v = self.coerce(&v, &ll, "ptr");
                    if let Some(r) = &region
                        && !self.region_closed
                    {
                        self.rt_used("ts_region_adopt");
                        self.rt_used("ts_closure_drop");
                        self.line_fmt(format_args!(
                            "call void @ts_region_adopt(ptr {r}, ptr {v}, ptr @ts_closure_drop)"
                        ));
                    }
                    v
                } else {
                    let n = self.layout_size(&FieldOwner::Env(*env_shape));
                    let envp = match &region {
                        Some(r) => self.region_alloc(r, n, &FieldOwner::Env(*env_shape)),
                        None => {
                            self.rt_used("ts_alloc");
                            let envp = self.t();
                            self.line_fmt(format_args!("{envp} = call ptr @ts_alloc(i64 {n})"));
                            envp
                        }
                    };
                    if let Some(k) = self.kind_word(&FieldOwner::Env(*env_shape)) {
                        let kp = self.t();
                        self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {envp}, i64 -4"));
                        self.line_fmt(format_args!("store i32 {k}, ptr {kp}"));
                    }
                    let env_rep = self.env_representative.get(*env_shape as usize).copied().unwrap_or(*env_shape);
                    let env_owner = FieldOwner::Env(env_rep);
                    let guard_env = region.is_none() && self.cyclic.is_guarded_env(env_rep);
                    for (i, e) in env.iter().enumerate() {
                        let (v, ll) = self.operand(b, e);
                        let want = self.field_ll(&FieldOwner::Env(*env_shape), i as u32);
                        let v = self.coerce(&v, &ll, &want);
                        let p = self.t();
                        self.line_fmt(format_args!(
                            "{p} = getelementptr inbounds %Env.{env_rep}, ptr {envp}, i32 0, i32 {i}"
                        ));
                        self.line_fmt(format_args!("store {want} {v}, ptr {p}"));
                        if guard_env
                            && want == "ptr"
                            && !matches!(
                                e,
                                Operand::Const(
                                    Const::Undef
                                        | Const::Null
                                        | Const::Bool(_)
                                        | Const::F64(_)
                                        | Const::Int(_)
                                        | Const::Str(_)
                                )
                            )
                            && let Some((slot_ty, child)) = self
                                .envs
                                .get(*env_shape as usize)
                                .and_then(|fs| fs.get(i))
                                .and_then(|slot| {
                                    self.cyclic
                                        .followed_child(&env_owner, i as u32, &slot.ty, slot.cell)
                                        .map(|child| (slot.ty.clone(), child))
                                })
                        {
                            self.emit_lazy_promote_guard(&envp, &v, &slot_ty, child);
                        }
                    }
                    envp
                };
                let clo_size = self.layout_size(&FieldOwner::Closure);
                let clo = match &region {
                    Some(r) => {
                        self.rt_used("ts_region_alloc");
                        let clo = self.t();
                        self.line_fmt(format_args!("{clo} = call ptr @ts_region_alloc(ptr {r}, i64 {clo_size})"));
                        clo
                    }
                    None => {
                        self.rt_used("ts_alloc");
                        let clo = self.t();
                        self.line_fmt(format_args!("{clo} = call ptr @ts_alloc(i64 {clo_size})"));
                        clo
                    }
                };
                // What tells the collector this block is one it may walk, and
                // what tells `ts_closure_drop` to offer it rather than free
                // it. Propagate `TS_TRACED` dynamically from the captured
                // environment so closures with no env or an untraced env skip
                // `tsi_cycle_candidate`/`tsi_cycle_free` until mutated.
                if let Some(k) = self.closure_kind_word(func) {
                    let kp = self.t();
                    self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {clo}, i64 -4"));
                    if (k & TS_TRACED) != 0 && skip_env {
                        let base_k = k & !TS_TRACED;
                        self.line_fmt(format_args!("store i32 {base_k}, ptr {kp}"));
                    } else if (k & TS_TRACED) != 0 && *kind != ClosureKind::Class {
                        let base_k = k & !TS_TRACED;
                        if direct_closure {
                            let id = self.label_id();
                            let (rd, done) = (format!("ctd{id}"), format!("cte{id}"));
                            self.line_fmt(format_args!("store i32 {base_k}, ptr {kp}"));
                            let nz = self.t();
                            self.line_fmt(format_args!("{nz} = icmp ne ptr {envp}, null"));
                            self.line_fmt(format_args!("br i1 {nz}, label %{rd}, label %{done}"));
                            let _ = writeln!(self.body, "{rd}:");
                            let ekp = self.t();
                            self.line_fmt(format_args!("{ekp} = getelementptr inbounds i8, ptr {envp}, i64 -4"));
                            let ek = self.t();
                            self.line_fmt(format_args!("{ek} = load i32, ptr {ekp}"));
                            let etr = self.t();
                            self.line_fmt(format_args!("{etr} = and i32 {ek}, {}", TS_TRACED as i32));
                            let ck = self.t();
                            self.line_fmt(format_args!("{ck} = or i32 {base_k}, {etr}"));
                            self.line_fmt(format_args!("store i32 {ck}, ptr {kp}"));
                            self.line_fmt(format_args!("br label %{done}"));
                            let _ = writeln!(self.body, "{done}:");
                        } else {
                            let ekp = self.t();
                            self.line_fmt(format_args!("{ekp} = getelementptr inbounds i8, ptr {envp}, i64 -4"));
                            let ek = self.t();
                            self.line_fmt(format_args!("{ek} = load i32, ptr {ekp}"));
                            let etr = self.t();
                            self.line_fmt(format_args!("{etr} = and i32 {ek}, {}", TS_TRACED as i32));
                            let ck = self.t();
                            self.line_fmt(format_args!("{ck} = or i32 {base_k}, {etr}"));
                            self.line_fmt(format_args!("store i32 {ck}, ptr {kp}"));
                        }
                    } else {
                        self.line_fmt(format_args!("store i32 {k}, ptr {kp}"));
                    }
                }
                let sym = func.trim_start_matches('@');
                let ctag = self.field_tbaa(&FieldOwner::Closure, 0);
                self.line_fmt(format_args!("store ptr @{sym}, ptr {clo}{ctag}"));
                let pe = self.t();
                self.line_fmt(format_args!(
                    "{pe} = getelementptr inbounds %TsClosure, ptr {clo}, i32 0, i32 1"
                ));
                let etag = self.field_tbaa(&FieldOwner::Closure, 1);
                self.line_fmt(format_args!("store ptr {envp}, ptr {pe}{etag}"));
                // The function type says nothing about what was captured, so
                // the closure carries its environment's release rather than
                // the release being chosen from the type.
                let pd = self.t();
                self.line_fmt(format_args!(
                    "{pd} = getelementptr inbounds %TsClosure, ptr {clo}, i32 0, i32 2"
                ));
                if skip_env {
                    self.line_fmt(format_args!("store ptr null, ptr {pd}"));
                } else if direct_closure {
                    self.rt_used("ts_closure_drop");
                    self.line_fmt(format_args!("store ptr @ts_closure_drop, ptr {pd}"));
                } else {
                    let ed = self.layout_drop(&FieldOwner::Env(*env_shape));
                    if *kind == ClosureKind::Founder {
                        // A family's environment keeps its own release in its
                        // first word and this closure in the slot after it,
                        // unowned. The release every member carries is the
                        // runtime's, which is how the runtime knows one and
                        // takes it out of its slot before it goes.
                        self.rt_used("ts_family_env_drop");
                        self.line_fmt(format_args!("store ptr @{ed}, ptr {envp}"));
                        let slot = self.t();
                        self.line_fmt(format_args!(
                            "{slot} = getelementptr inbounds ptr, ptr {envp}, i64 {}",
                            crate::mir::FAMILY_HEAD
                        ));
                        self.line_fmt(format_args!("store ptr {clo}, ptr {slot}"));
                        self.line_fmt(format_args!("store ptr @ts_family_env_drop, ptr {pd}"));
                    } else {
                        self.line_fmt(format_args!("store ptr @{ed}, ptr {pd}"));
                    }
                }
                let identity = if *kind == ClosureKind::Adapter {
                    let original = if direct_closure {
                        envp.clone()
                    } else {
                        let original = env.first().expect("an adapter captures its original closure");
                        self.operand(b, original).0
                    };
                    self.rt_used("ts_closure_identity");
                    let canonical = self.t();
                    self.line_fmt(format_args!("{canonical} = call ptr @ts_closure_identity(ptr {original})"));
                    canonical
                } else {
                    "null".to_string()
                };
                let pi = self.t();
                self.line_fmt(format_args!("{pi} = getelementptr inbounds %TsClosure, ptr {clo}, i32 0, i32 3"));
                self.line_fmt(format_args!("store ptr {identity}, ptr {pi}"));
                let properties = self.t();
                self.line_fmt(format_args!("{properties} = getelementptr inbounds %TsClosure, ptr {clo}, i32 0, i32 4"));
                self.line_fmt(format_args!("store ptr null, ptr {properties}"));
                let prototype_at = self.t();
                self.line_fmt(format_args!("{prototype_at} = getelementptr inbounds %TsClosure, ptr {clo}, i32 0, i32 5"));
                self.line_fmt(format_args!("store i32 {prototype}, ptr {prototype_at}"));
                let sig_at = self.t();
                self.line_fmt(format_args!("{sig_at} = getelementptr inbounds %TsClosure, ptr {clo}, i32 0, i32 6"));
                self.line_fmt(format_args!("store i32 {sig_desc}, ptr {sig_at}"));
                if *kind == ClosureKind::Class {
                    assert!(!env.is_empty(), "a class environment reserves its self slot");
                    self.line_fmt(format_args!("store ptr {clo}, ptr {envp}"));
                }
                (clo, "ptr".into())
            }
            RValue::Member { of, through, slot, env_shape, func, function_kind } => {
                let prototype = match function_kind {
                    crate::ty::FunctionKind::Ordinary => want.as_ref().map_or(-2, |(ty, _)| {
                        let id = self.desc_id(ty);
                        if id >= 0 && self.desc_live(ty) { id } else { -2 }
                    }),
                    crate::ty::FunctionKind::Generator => -2,
                    crate::ty::FunctionKind::Arrow | crate::ty::FunctionKind::NonConstructor => -1,
                };
                let (held, _) = self.operand(b, of);
                let envp = if *through {
                    let at = self.t();
                    self.line_fmt(format_args!("{at} = getelementptr inbounds %TsClosure, ptr {held}, i32 0, i32 1"));
                    let envp = self.t();
                    let etag = self.field_tbaa(&FieldOwner::Closure, 1);
                    self.line_fmt(format_args!(
                        "{envp} = load ptr, ptr {at}{etag}, !invariant.load !{MD_EMPTY}"
                    ));
                    envp
                } else {
                    held
                };
                // The environment's release is named so that it is emitted:
                // the founder stored it, and nothing else in this body may.
                self.layout_drop(&FieldOwner::Env(*env_shape));
                let kind = self.closure_kind_word(func).unwrap_or(0);
                let kind_arg = if (kind & TS_TRACED) != 0 {
                    let base_k = kind & !TS_TRACED;
                    let ekp = self.t();
                    self.line_fmt(format_args!("{ekp} = getelementptr inbounds i8, ptr {envp}, i64 -4"));
                    let ek = self.t();
                    self.line_fmt(format_args!("{ek} = load i32, ptr {ekp}"));
                    let etr = self.t();
                    self.line_fmt(format_args!("{etr} = and i32 {ek}, {}", TS_TRACED as i32));
                    let ck = self.t();
                    self.line_fmt(format_args!("{ck} = or i32 {base_k}, {etr}"));
                    ck
                } else {
                    kind.to_string()
                };
                let sym = func.trim_start_matches('@');
                self.rt_used("ts_closure_member");
                let clo = self.t();
                self.line_fmt(format_args!(
                    "{clo} = call ptr @ts_closure_member(ptr {envp}, i32 {slot}, ptr @{sym}, i64 {prototype}, i32 {kind_arg})"
                ));
                if self.closure_inline_lid.is_some()
                    && let Some((ty, _)) = want.as_ref()
                    && matches!(ty.inner(), Ty::Fn(_))
                    && self.desc_live(ty.inner())
                {
                    let id = self.desc_id(ty.inner());
                    if id >= 0 {
                        let sig_at = self.t();
                        self.line_fmt(format_args!(
                            "{sig_at} = getelementptr inbounds %TsClosure, ptr {clo}, i32 0, i32 6"
                        ));
                        self.line_fmt(format_args!("store i32 {id}, ptr {sig_at}"));
                    }
                }
                (clo, "ptr".into())
            }
            // Zero-wrapper `Ty::Iface`: `TS_OBJ_PLAIN` passes through with 0
            // instructions; `Ty::Undef` / `Ty::Module` use a persistent `rc == 0`
            // rodata `TS_OBJ_DESC` singleton; every other non-plain receiver is
            // boxed in a standard 16-byte `TS_OBJ_DESC { i64 desc_id, payload }`.
            RValue::IfaceNew { value, vtable, on_stack, unwrapped } => {
                if *unwrapped {
                    let (v, _) = self.operand(b, value);
                    return (v, "ptr".into());
                }
                let table = self.witnesses.get(vtable).cloned();
                let recv = table
                    .as_ref()
                    .map(|t| Self::iface_desc_ty(&t.receiver))
                    .unwrap_or(Ty::Undef);
                let did = self.desc_id(&recv);
                if matches!(recv, Ty::Undef | Ty::Module(_)) {
                    let sym = self.iface_const_singleton(did);
                    return (sym, "ptr".into());
                }
                let (v, ll) = self.operand(b, value);
                if matches!(recv, Ty::Iface(_)) {
                    return (v, "ptr".into());
                }
                let traced = !*on_stack
                    && table.as_ref().is_some_and(|t| {
                        t.view.is_none_or(|vw| self.cyclic.is_traced_iface(vw))
                            && self.cyclic.traced_child(&t.receiver).is_some()
                    });
                let init_kind = TS_OBJ_DESC | if traced { TS_TRACED } else { 0 };
                let w = self.t();
                if *on_stack {
                    let raw = self.t();
                    self.frame_allocas.push(format!("{raw} = alloca [24 x i8], align 16"));
                    self.frame_allocas.push(format!("store i32 0, ptr {raw}"));
                    let kp = self.t();
                    self.frame_allocas.push(format!("{kp} = getelementptr inbounds i8, ptr {raw}, i64 4"));
                    self.frame_allocas.push(format!("store i32 {TS_OBJ_DESC}, ptr {kp}"));
                    self.line_fmt(format_args!("{w} = getelementptr inbounds i8, ptr {raw}, i64 {TS_HDR}"));
                } else {
                    self.rt_used("ts_alloc_raw");
                    self.line_fmt(format_args!(
                        "{w} = call ptr @ts_alloc_raw(i64 16, i32 {init_kind})"
                    ));
                }
                self.line_fmt(format_args!("store i64 {did}, ptr {w}"));
                let slot = self.t();
                self.line_fmt(format_args!("{slot} = getelementptr inbounds i8, ptr {w}, i64 8"));
                match ll.as_str() {
                    "ptr" => self.line_fmt(format_args!("store ptr {v}, ptr {slot}")),
                    "double" => self.line_fmt(format_args!("store double {v}, ptr {slot}")),
                    "i64" => self.line_fmt(format_args!("store i64 {v}, ptr {slot}")),
                    "i1" | "i8" | "i32" => {
                        let ext = self.t();
                        self.line_fmt(format_args!("{ext} = zext {ll} {v} to i64"));
                        self.line_fmt(format_args!("store i64 {ext}, ptr {slot}"));
                    }
                    _ => self.line_fmt(format_args!("store {ll} {v}, ptr {slot}")),
                }
                (w, "ptr".into())
            }
            RValue::ViewOf { value, view } => {
                let (v, _) = self.operand(b, value);
                let w = self.t();
                self.line_fmt(format_args!("{w} = call ptr @ts.view.{view}(ptr {v})"));
                (w, "ptr".into())
            }
            // View-independent `TS_OBJ_PLAIN` / `TS_OBJ_DESC` representation:
            // recasting between interface views is a zero-instruction identity.
            RValue::Recast { value, .. } => {
                let (v, _) = self.operand(b, value);
                (v, "ptr".into())
            }
            // A witness that is not there carries nothing, so the read is a
            // helper rather than a load; plain-only views are already their own
            // canonical identity (0 instructions).
            RValue::IfaceIdentity(o) => {
                let (v, _) = self.operand(b, o);
                if let Some((view, _, _)) = operand_iface_ty(b, o)
                    && self.view_is_plain_only(view)
                {
                    return (v, "ptr".into());
                }
                self.rt_used("ts_iface_identity");
                let t = self.t();
                self.line_fmt(format_args!("{t} = call ptr @ts_iface_identity(ptr {v})"));
                (t, "ptr".into())
            }
            // The same walk `Callee::Bound` makes, stopping at the entry
            // rather than calling it: the table out of field 1 of the witness,
            // and the slot after the ownership and identity header.
            RValue::Tuple { shape, items, length, on_stack } => {
                let obj = self.t();
                if *on_stack {
                    // The frame's, on the terms a frame object has: a zeroed
                    // header that reads as persistent.
                    let raw = self.t();
                    let ty = format!("{{ [8 x i8], %T.{shape} }}");
                    self.frame_allocas.push(format!("{raw} = alloca {ty}, align 16"));
                    self.frame_allocas.push(format!("store [8 x i8] zeroinitializer, ptr {raw}"));
                    self.line_fmt(format_args!("{obj} = getelementptr inbounds {ty}, ptr {raw}, i32 0, i32 1"));
                } else {
                    let size = self.layout_size(&FieldOwner::Tuple(*shape));
                    self.rt_used("ts_alloc");
                    self.line_fmt(format_args!("{obj} = call ptr @ts_alloc(i64 {size})"));
                }
                if let Some(k) = self.kind_word(&FieldOwner::Tuple(*shape)) {
                    let kp = self.t();
                    self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {obj}, i64 -4"));
                    self.line_fmt(format_args!("store i32 {k}, ptr {kp}"));
                }
                for (i, f) in items.iter().enumerate() {
                    let (v, ll) = self.operand(b, f);
                    let p = self.t();
                    self.line_fmt(format_args!(
                        "{p} = getelementptr inbounds %T.{shape}, ptr {obj}, i32 0, i32 {i}"
                    ));
                    self.line_fmt(format_args!("store {ll} {v}, ptr {p}"));
                }
                let (len, _) = self.operand(b, length);
                let p = self.t();
                self.line_fmt(format_args!("{p} = getelementptr inbounds %T.{shape}, ptr {obj}, i32 0, i32 {}", items.len()));
                self.line_fmt(format_args!("store i64 {len}, ptr {p}"));
                (obj, "ptr".into())
            }
            RValue::Object { shape, fields, present, spread, on_stack } => {
                let owner = FieldOwner::Shape(*shape);
                let sh_opt = self.a.shapes.get(*shape as usize);
                let size = sh_opt.map(|s| s.size).unwrap_or(8);
                let kind = self.kind_word(&owner);
                let fully_init = !self.rc_check
                    && !fields.is_empty()
                    && sh_opt.is_some_and(|s| fields.len() == s.fields.len())
                    && self.presence_slot(&owner).is_none()
                    && crate::infer::shape_order_slot(self.a, *shape).is_none()
                    && crate::infer::shape_log(self.a, *shape).is_none()
                    && crate::infer::shape_rest_slot(self.a, *shape).is_none();
                let obj = self.t();
                let mut kind_written = false;
                let mut heap_alloc = false;
                if *on_stack {
                    // The frame's, on the same terms as a frame object of a
                    // class: eight header bytes zeroed once in the entry
                    // block, which read as persistent.
                    let raw = self.t();
                    let ty = format!("{{ [8 x i8], %S.{shape} }}");
                    self.frame_allocas.push(format!("{raw} = alloca {ty}, align 16"));
                    self.frame_allocas.push(format!("store [8 x i8] zeroinitializer, ptr {raw}"));
                    self.line_fmt(format_args!("{obj} = getelementptr inbounds {ty}, ptr {raw}, i32 0, i32 1"));
                } else if let Some(region) = self.into_region.take() {
                    let made = self.region_alloc(&region, size, &owner);
                    self.line_fmt(format_args!("{obj} = getelementptr inbounds i8, ptr {made}, i64 0"));
                } else if fully_init {
                    // Every struct field is stored unconditionally below, so
                    // skip zeroing and set the kind word in `ts_alloc_raw`.
                    self.rt_used("ts_alloc_raw");
                    let k = kind.unwrap_or(TS_OBJ_PLAIN);
                    self.line_fmt(format_args!("{obj} = call ptr @ts_alloc_raw(i64 {size}, i32 {k})"));
                    kind_written = true;
                    heap_alloc = true;
                } else {
                    self.rt_used("ts_alloc");
                    self.line_fmt(format_args!("{obj} = call ptr @ts_alloc(i64 {size})"));
                    heap_alloc = true;
                }
                if !kind_written
                    && let Some(k) = kind
                {
                    let kp = self.t();
                    self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {obj}, i64 -4"));
                    self.line_fmt(format_args!("store i32 {k}, ptr {kp}"));
                }
                let guard_init = heap_alloc && self.cyclic.is_guarded_shape(*shape);
                for (i, f) in fields.iter().enumerate() {
                    let (v, ll) = self.operand(b, f);
                    let want = self.field_ll(&FieldOwner::Shape(*shape), i as u32);
                    let v = self.coerce(&v, &ll, &want);
                    let p = self.t();
                    self.line_fmt(format_args!(
                        "{p} = getelementptr inbounds %S.{shape}, ptr {obj}, i32 0, i32 {i}"
                    ));
                    self.line_fmt(format_args!("store {want} {v}, ptr {p}"));
                    if guard_init
                        && want == "ptr"
                        && !matches!(
                            f,
                            Operand::Const(
                                Const::Undef
                                    | Const::Null
                                    | Const::Bool(_)
                                    | Const::F64(_)
                                    | Const::Int(_)
                                    | Const::Str(_)
                            )
                        )
                        && let Some(fty) = self.field_ty(&owner, i as u32)
                        && let Some(child) = self.cyclic.store_guard_child(&owner, i as u32, &fty)
                    {
                        self.emit_lazy_promote_guard(&obj, &v, &fty, child);
                    }
                }
                // The presence words, after the fields. What the literal wrote
                // outright is a constant; what a spread carried over is the
                // source's own word, one bit at a time because the two layouts
                // order their fields independently.
                if let Some(slot) = self.presence_slot(&FieldOwner::Shape(*shape)) {
                    let sources: Vec<(String, &Vec<(u32, u32)>)> = spread
                        .iter()
                        .map(|(word, carried)| {
                            let (wv, wll) = self.operand(b, word);
                            (self.coerce(&wv, &wll, "i32"), carried)
                        })
                        .collect();
                    let words = crate::infer::shape_presence_words(self.a, *shape);
                    for w in 0..words {
                        let mut bits = format!("{}", present.word(w as usize));
                        for (sw, carried) in &sources {
                            for (from, to) in carried.iter().filter(|(_, to)| to / 32 == w) {
                                let one = self.t();
                                self.line_fmt(format_args!("{one} = lshr i32 {sw}, {from}"));
                                let bit = self.t();
                                self.line_fmt(format_args!("{bit} = and i32 {one}, 1"));
                                let at = self.t();
                                self.line_fmt(format_args!("{at} = shl i32 {bit}, {}", to % 32));
                                let acc = self.t();
                                self.line_fmt(format_args!("{acc} = or i32 {bits}, {at}"));
                                bits = acc;
                            }
                        }
                        let pp = self.t();
                        self.line_fmt(format_args!(
                            "{pp} = getelementptr inbounds %S.{shape}, ptr {obj}, i32 0, i32 {}",
                            slot + w
                        ));
                        self.line_fmt(format_args!("store i32 {bits}, ptr {pp}"));
                    }
                }
                if let Some(slot) = crate::infer::shape_order_slot(self.a, *shape) {
                    let pp = self.t();
                    self.line_fmt(format_args!("{pp} = getelementptr inbounds %S.{shape}, ptr {obj}, i32 0, i32 {slot}"));
                    self.line_fmt(format_args!("store i32 {}, ptr {pp}", present.order));
                }
                if crate::infer::shape_log(self.a, *shape).is_some() {
                    let steps = match &present.log {
                        Some(steps) => steps.clone(),
                        None => self.layout_log(*shape, present, spread),
                    };
                    self.write_log(b, &obj, *shape, &steps, spread);
                }
                // A literal has nothing its type does not declare. The heap
                // block is zeroed and says so already; the frame's is not.
                if let Some(rest) = crate::infer::shape_rest_slot(self.a, *shape).filter(|_| *on_stack) {
                    let pp = self.t();
                    self.line_fmt(format_args!("{pp} = getelementptr inbounds %S.{shape}, ptr {obj}, i32 0, i32 {rest}"));
                    self.line_fmt(format_args!("store ptr null, ptr {pp}"));
                }
                (obj, "ptr".into())
            }
            RValue::NewCell(o) => {
                let (v, ll) = self.operand(b, o);
                self.rt_used("ts_alloc");
                let p = self.t();
                self.line_fmt(format_args!("{p} = call ptr @ts_alloc(i64 8)"));
                // A cell the collector walks says so, and which layout it is,
                // the way any traced block does.
                if let Some((held, _)) = &want
                    && let Some(k) = self.kind_word(&FieldOwner::Cell(held.clone()))
                {
                    let kp = self.t();
                    self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {p}, i64 -4"));
                    self.line_fmt(format_args!("store i32 {k}, ptr {kp}"));
                }
                self.line_fmt(format_args!("store {ll} {v}, ptr {p}"));
                (p, "ptr".into())
            }
            RValue::Box(o, ty) => {
                let (v, ll) = self.operand(b, o);
                if *ty == Ty::Void {
                    return ("null".into(), "ptr".into());
                }
                // A `boolean` has two values and a box for each, so boxing one
                // is choosing which: `@ts.bool.box`, eight bytes a value with
                // the count before it, as an allocated box keeps them.
                if ty.is_bool() {
                    let w = self.t();
                    self.line_fmt(format_args!("{w} = zext i1 {v} to i64"));
                    let p = self.t();
                    self.line_fmt(format_args!(
                        "{p} = getelementptr inbounds [2 x {{ i32, i32, i64 }}], ptr @ts.bool.box, i64 0, i64 {w}, i32 2"
                    ));
                    return (p, "ptr".into());
                }
                let (v, ll) = (self.coerce(&v, &ll, "double"), "double".to_string());
                self.rt_used("ts_alloc");
                let p = self.t();
                self.line_fmt(format_args!("{p} = call ptr @ts_alloc(i64 8)"));
                self.line_fmt(format_args!("store {ll} {v}, ptr {p}"));
                (p, "ptr".into())
            }
            RValue::ToBits(o) => {
                let (v, ll) = self.operand(b, o);
                let t = self.t();
                match ll.as_str() {
                    "double" => self.line_fmt(format_args!("{t} = bitcast double {v} to i64")),
                    "ptr" => self.line_fmt(format_args!("{t} = ptrtoint ptr {v} to i64")),
                    "i1" => self.line_fmt(format_args!("{t} = zext i1 {v} to i64")),
                    _ => return (v, "i64".into()),
                }
                (t, "i64".into())
            }
            RValue::FromBits(o, want) => {
                let (v, _) = self.operand(b, o);
                let ll = want.ll_repr(Repr::F64);
                let t = self.t();
                match ll {
                    "double" => self.line_fmt(format_args!("{t} = bitcast i64 {v} to double")),
                    "ptr" => self.line_fmt(format_args!("{t} = inttoptr i64 {v} to ptr")),
                    "i1" => self.line_fmt(format_args!("{t} = icmp ne i64 {v}, 0")),
                    _ => return (v, "i64".into()),
                }
                (t, ll.into())
            }
            RValue::Unbox(o, ty) => {
                let (v, _) = self.operand(b, o);
                if *ty == Ty::Void {
                    return ("null".into(), "ptr".into());
                }
                if ty.is_bool() {
                    let w = self.t();
                    self.line_fmt(format_args!("{w} = load i64, ptr {v}"));
                    let t = self.t();
                    self.line_fmt(format_args!("{t} = trunc i64 {w} to i1"));
                    return (t, "i1".into());
                }
                let t = self.t();
                self.line_fmt(format_args!("{t} = load double, ptr {v}"));
                (t, "double".into())
            }
            // Eight bytes and a tag. `ts_alloc` writes the header, so the
            // only thing left is to say which member is inside, in the same
            // high bits of `kind` a discriminated union's member carries.
            // A sum is a pointer whose low three bits say which member it
            // holds. A member that is a pointer needs nothing allocated: the
            // value is that pointer with the tag in it, which is free because
            // every block the allocator hands out is sixteen-byte aligned and
            // every payload eight past one. Only a `number` keeps a cell,
            // needing all sixty-four bits.
            RValue::SumNew { tag, slot, value, desc, on_stack } => {
                let (v, ll) = self.operand(b, value);
                let t = i64::from(*tag);
                let word = match slot {
                    // The singleton, unchanged: it is what `null` already is
                    // and its low bits are the tag zero says it has.
                    crate::ty::SumSlot::Null => return (NULL_VALUE.to_string(), "ptr".into()),
                    crate::ty::SumSlot::Bool => {
                        let p = self.t();
                        self.line_fmt(format_args!(
                            "{p} = select i1 {v}, ptr {TRUE_VALUE}, ptr {FALSE_VALUE}"
                        ));
                        let z = self.t();
                        self.line_fmt(format_args!("{z} = ptrtoint ptr {p} to i64"));
                        z
                    }
                    crate::ty::SumSlot::Ptr => {
                        // A `bigint` that fits a word is that word, whose low
                        // bit is where the tag goes, so the slot takes the
                        // heap form: `bigint.h` says which side reads through
                        // the pointer.
                        let v = if value.local().is_some_and(|l| matches!(b.ty_of(l).inner(), Ty::BigInt)) {
                            self.rt_used("ts_bigint_heap");
                            let h = self.t();
                            self.line_fmt(format_args!("{h} = call ptr @ts_bigint_heap(ptr {v})"));
                            h
                        } else {
                            v
                        };
                        let z = self.t();
                        self.line_fmt(format_args!("{z} = ptrtoint ptr {v} to i64"));
                        z
                    }
                    crate::ty::SumSlot::Box => {
                        let v = self.coerce(&v, &ll, "double");
                        self.num_word(&v)
                    }
                    // Sixteen bytes: which type it is, and the value. The box
                    // takes the value over rather than a reference to it, the
                    // operand already having been moved in by `rc.rs`.
                    crate::ty::SumSlot::Desc => {
                        if desc.as_ref().is_some_and(|t| self.is_inline_desc(t)) {
                            // Inline-header `Desc`: the object's own `TS_OBJ_PLAIN`
                            // header carries its `layout_id` (`@tsi_layout_to_desc`),
                            // so zero heap or stack wrapper is needed.
                            let z = self.t();
                            self.line_fmt(format_args!("{z} = ptrtoint ptr {v} to i64"));
                            z
                        } else if self.closure_inline_lid.is_some()
                            && let Some(ty @ Ty::Fn(_)) = desc.as_ref()
                            && self.desc_live(ty)
                            && self.desc_id(ty) >= 0
                        {
                            // Inline `TsClosureRef`: when `sig_desc` matches the
                            // expected `DescId`, tag the closure pointer directly
                            // without allocating a 16-byte `TS_OBJ_DESC` wrapper.
                            let want_id = self.desc_id(ty);
                            let lbl = self.label_id();
                            let (chk, inl, fallback, done) = (
                                format!("cschk{lbl}"),
                                format!("csinl{lbl}"),
                                format!("csbox{lbl}"),
                                format!("csdone{lbl}"),
                            );
                            let nz = self.t();
                            self.line_fmt(format_args!("{nz} = icmp ne ptr {v}, null"));
                            self.line_fmt(format_args!(
                                "br i1 {nz}, label %{chk}, label %{fallback}"
                            ));
                            let _ = writeln!(self.body, "{chk}:");
                            let sp = self.t();
                            self.line_fmt(format_args!(
                                "{sp} = getelementptr inbounds %TsClosure, ptr {v}, i32 0, i32 6"
                            ));
                            let sd = self.t();
                            self.line_fmt(format_args!("{sd} = load i32, ptr {sp}"));
                            let matched = self.t();
                            self.line_fmt(format_args!("{matched} = icmp eq i32 {sd}, {want_id}"));
                            self.line_fmt(format_args!(
                                "br i1 {matched}, label %{inl}, label %{fallback}, !prof !{MD_WARM}"
                            ));
                            let _ = writeln!(self.body, "{inl}:");
                            let zi = self.t();
                            self.line_fmt(format_args!("{zi} = ptrtoint ptr {v} to i64"));
                            self.line_fmt(format_args!("br label %{done}"));
                            let _ = writeln!(self.body, "{fallback}:");
                            let p = self.t();
                            if *on_stack {
                                let raw = self.t();
                                self.frame_allocas
                                    .push(format!("{raw} = alloca [24 x i8], align 16"));
                                self.frame_allocas.push(format!("store i32 0, ptr {raw}"));
                                let kp = self.t();
                                self.frame_allocas.push(format!(
                                    "{kp} = getelementptr inbounds i8, ptr {raw}, i64 4"
                                ));
                                self.frame_allocas
                                    .push(format!("store i32 {TS_OBJ_DESC}, ptr {kp}"));
                                self.line_fmt(format_args!(
                                    "{p} = getelementptr inbounds i8, ptr {raw}, i64 8"
                                ));
                            } else {
                                let init_kind = TS_OBJ_DESC
                                    | if self.desc_ty_can_cycle(ty) { TS_TRACED } else { 0 };
                                self.rt_used("ts_alloc_raw");
                                self.line_fmt(format_args!(
                                    "{p} = call ptr @ts_alloc_raw(i64 16, i32 {init_kind})"
                                ));
                            }
                            self.line_fmt(format_args!("store i64 {want_id}, ptr {p}"));
                            let slot = self.t();
                            self.line_fmt(format_args!(
                                "{slot} = getelementptr inbounds i8, ptr {p}, i64 8"
                            ));
                            self.line_fmt(format_args!("store ptr {v}, ptr {slot}"));
                            let zb = self.t();
                            self.line_fmt(format_args!("{zb} = ptrtoint ptr {p} to i64"));
                            self.line_fmt(format_args!("br label %{done}"));
                            let _ = writeln!(self.body, "{done}:");
                            let z = self.t();
                            self.line_fmt(format_args!(
                                "{z} = phi i64 [ {zi}, %{inl} ], [ {zb}, %{fallback} ]"
                            ));
                            z
                        } else {
                        let id = desc.as_ref().map_or(-1, |t| self.desc_id(t));
                        let id = if matches!(desc, Some(Ty::Class(c)) if self.a.classes.get(c).is_some_and(|c| c.polymorphic)) {
                            let actual = self.t();
                            self.line_fmt(format_args!("{actual} = call i64 @tsi_desc_resolve(ptr {v}, i64 {id})"));
                            actual
                        } else {
                            id.to_string()
                        };
                        let p = self.t();
                        if *on_stack {
                            // The frame's, header written once in the entry
                            // block: a count of zero reads as persistent, and
                            // its owner lets go of what it holds.
                            let raw = self.t();
                            self.frame_allocas.push(format!("{raw} = alloca [24 x i8], align 16"));
                            self.frame_allocas.push(format!("store i32 0, ptr {raw}"));
                            let kp = self.t();
                            self.frame_allocas.push(format!("{kp} = getelementptr inbounds i8, ptr {raw}, i64 4"));
                            self.frame_allocas.push(format!("store i32 {TS_OBJ_DESC}, ptr {kp}"));
                            self.line_fmt(format_args!("{p} = getelementptr inbounds i8, ptr {raw}, i64 8"));
                        } else {
                            let traced = desc.as_ref().is_some_and(|t| self.desc_ty_can_cycle(t));
                            let init_kind = TS_OBJ_DESC | if traced { TS_TRACED } else { 0 };
                            self.rt_used("ts_alloc_raw");
                            self.line_fmt(format_args!(
                                "{p} = call ptr @ts_alloc_raw(i64 16, i32 {init_kind})"
                            ));
                        }
                        self.line_fmt(format_args!("store i64 {id}, ptr {p}"));
                        let slot = self.t();
                        self.line_fmt(format_args!(
                            "{slot} = getelementptr inbounds i8, ptr {p}, i64 8"
                        ));
                        self.line_fmt(format_args!("store ptr {v}, ptr {slot}"));
                        let z = self.t();
                        self.line_fmt(format_args!("{z} = ptrtoint ptr {p} to i64"));
                        z
                        }
                    }
                };
                let tagged = self.t();
                self.line_fmt(format_args!("{tagged} = or i64 {word}, {t}"));
                let out = self.t();
                self.line_fmt(format_args!("{out} = inttoptr i64 {tagged} to ptr"));
                (out, "ptr".into())
            }
            RValue::SumTag(o) => {
                let (v, _) = self.operand(b, o);
                let z = self.t();
                self.line_fmt(format_args!("{z} = ptrtoint ptr {v} to i64"));
                let t = self.t();
                self.line_fmt(format_args!("{t} = and i64 {z}, 7"));
                (t, "i64".into())
            }
            RValue::SumGet { value, ty, slot } => {
                let (v, _) = self.operand(b, value);
                let _ = ty;
                match slot {
                    crate::ty::SumSlot::Null => (NULL_VALUE.to_string(), "ptr".into()),
                    crate::ty::SumSlot::Bool => {
                        let z = self.t();
                        self.line_fmt(format_args!("{z} = ptrtoint ptr {v} to i64"));
                        let m = self.t();
                        self.line_fmt(format_args!("{m} = and i64 {z}, -8"));
                        let t = self.t();
                        self.line_fmt(format_args!(
                            "{t} = icmp eq i64 {m}, ptrtoint (ptr {TRUE_VALUE} to i64)"
                        ));
                        (t, "i1".into())
                    }
                    crate::ty::SumSlot::Ptr => {
                        let bare = self.untag(&v);
                        (bare, "ptr".into())
                    }
                    crate::ty::SumSlot::Box => {
                        let z = self.t();
                        self.line_fmt(format_args!("{z} = ptrtoint ptr {v} to i64"));
                        let t = self.num_of_word(&z);
                        (t, "double".into())
                    }
                    // The value is the second word. What it is has already
                    // been decided by the test that narrowed the box.
                    crate::ty::SumSlot::Desc => {
                        let bare = self.untag(&v);
                        if self.is_inline_desc(ty) {
                            (bare, "ptr".into())
                        } else if !self.layout_to_desc.is_empty()
                            && matches!(
                                ty.inner(),
                                Ty::Class(_)
                                    | Ty::Shape(_)
                                    | Ty::Union(_)
                                    | Ty::Tuple(_)
                                    | Ty::Iface(_)
                                    | Ty::Fn(_)
                                    | Ty::Sum(_)
                                    | Ty::Described
                                    | Ty::Unknown
                                    | Ty::Any
                            )
                        {
                            let t = self.t();
                            self.line_fmt(format_args!("{t} = call ptr @ts.desc.unbox(ptr {bare})"));
                            (t, "ptr".into())
                        } else {
                            let slot = self.t();
                            self.line_fmt(format_args!(
                                "{slot} = getelementptr inbounds i8, ptr {bare}, i64 8"
                            ));
                            let t = self.t();
                            self.line_fmt(format_args!("{t} = load ptr, ptr {slot}"));
                            (t, "ptr".into())
                        }
                    }
                }
            }
            RValue::DescIs { value, ask, tag } => {
                let (v, _) = self.operand(b, value);
                self.desc_tests.insert((ask.clone(), *tag));
                let sym = desc_is_symbol(ask, *tag);
                let t = self.t();
                self.line_fmt(format_args!("{t} = call i1 @{sym}(ptr {v})"));
                (t, "i1".into())
            }
            RValue::DescId(value) => {
                let (v, _) = self.operand(b, value);
                let bare = self.untag(&v);
                self.last_desc_id_bare = Some(bare.clone());
                let t = self.t();
                self.line_fmt(format_args!("{t} = call i64 @ts.desc.id(ptr {bare})"));
                (t, "i64".into())
            }
            RValue::DescWord(value) => {
                let (v, _) = self.operand(b, value);
                let t = self.t();
                self.line_fmt(format_args!("{t} = call ptr @ts.desc.word(ptr {v})"));
                (t, "ptr".into())
            }
            // The same value under another sum's tags. Only the number naming
            // the member changes; what it points at is the same object.
            RValue::SumRetag { value, arms } => {
                let (v, _) = self.operand(b, value);
                let z = self.t();
                self.line_fmt(format_args!("{z} = ptrtoint ptr {v} to i64"));
                let bare = self.t();
                self.line_fmt(format_args!("{bare} = and i64 {z}, -8"));
                let cur = self.t();
                self.line_fmt(format_args!("{cur} = and i64 {z}, 7"));
                let mut acc = cur.clone();
                for (from, to) in arms {
                    let is = self.t();
                    self.line_fmt(format_args!("{is} = icmp eq i64 {cur}, {from}"));
                    let next = self.t();
                    self.line_fmt(format_args!("{next} = select i1 {is}, i64 {to}, i64 {acc}"));
                    acc = next;
                }
                let joined = self.t();
                self.line_fmt(format_args!("{joined} = or i64 {bare}, {acc}"));
                let out = self.t();
                self.line_fmt(format_args!("{out} = inttoptr i64 {joined} to ptr"));
                (out, "ptr".into())
            }
        }
    }

    /// A tagged sum with its tag taken off, as the pointer it holds.
    fn untag(&mut self, v: &str) -> String {
        let z = self.t();
        self.line_fmt(format_args!("{z} = ptrtoint ptr {v} to i64"));
        let m = self.t();
        self.line_fmt(format_args!("{m} = and i64 {z}, -8"));
        let p = self.t();
        self.line_fmt(format_args!("{p} = inttoptr i64 {m} to ptr"));
        p
    }

    /// Whether a number under a tag may be held in the word itself, which is
    /// `TSI_NUM_INLINE` in `runtime/rt.h`: a 32-bit word has no bit to spare.
    fn num_inline(&self) -> bool {
        self.a.target.ptr_bytes == 8
    }

    /// A fresh label, as two names the caller suffixes.
    fn label_id(&mut self) -> String {
        let t = self.t();
        t.trim_start_matches("%t").to_string()
    }

    /// A number as the untagged word a tagged union holds it in, which is
    /// `tsi_num_put`'s encoding: any IEEE-754 f64 whose bottom 4 mantissa bits
    /// are zero (all integers up to ±2^49, all Float32 values, dyadic fractions
    /// like 0.5/0.25/0.125, `-0.0`, `±Infinity`, canonical `NaN`) travels inline
    /// with bit 63 set (`TSI_NUM_MARK`) and bits 62..3 holding `bits >> 1`;
    /// anything else allocates an 8-byte cell.
    fn num_word(&mut self, v: &str) -> String {
        if !self.num_inline() {
            return self.num_cell(v);
        }
        let k = self.label_id();
        let bits = self.t();
        self.line_fmt(format_args!("{bits} = bitcast double {v} to i64"));
        let lo = self.t();
        self.line_fmt(format_args!("{lo} = and i64 {bits}, 15"));
        let ok = self.t();
        self.line_fmt(format_args!("{ok} = icmp eq i64 {lo}, 0"));
        self.line_fmt(format_args!("br i1 {ok}, label %nw{k}i, label %nw{k}c"));
        let _ = writeln!(self.body, "nw{k}i:");
        let sh = self.t();
        self.line_fmt(format_args!("{sh} = lshr i64 {bits}, 1"));
        let word = self.t();
        self.line_fmt(format_args!("{word} = or i64 {sh}, -9223372036854775808"));
        self.line_fmt(format_args!("br label %nw{k}j"));
        let _ = writeln!(self.body, "nw{k}c:");
        let cell = self.num_cell(v);
        self.line_fmt(format_args!("br label %nw{k}j"));
        let _ = writeln!(self.body, "nw{k}j:");
        let out = self.t();
        self.line_fmt(format_args!("{out} = phi i64 [ {word}, %nw{k}i ], [ {cell}, %nw{k}c ]"));
        out
    }

    fn num_cell(&mut self, v: &str) -> String {
        self.rt_used("ts_alloc_raw");
        let p = self.t();
        self.line_fmt(format_args!("{p} = call ptr @ts_alloc_raw(i64 8, i32 {TS_OBJ_PLAIN})"));
        self.line_fmt(format_args!("store double {v}, ptr {p}"));
        let z = self.t();
        self.line_fmt(format_args!("{z} = ptrtoint ptr {p} to i64"));
        z
    }

    /// The number a tagged word holds, either way it holds it.
    fn num_of_word(&mut self, z: &str) -> String {
        if !self.num_inline() {
            let m = self.t();
            self.line_fmt(format_args!("{m} = and i64 {z}, -8"));
            let p = self.t();
            self.line_fmt(format_args!("{p} = inttoptr i64 {m} to ptr"));
            let d = self.t();
            self.line_fmt(format_args!("{d} = load double, ptr {p}"));
            return d;
        }
        let k = self.label_id();
        let inline = self.t();
        self.line_fmt(format_args!("{inline} = icmp slt i64 {z}, 0"));
        self.line_fmt(format_args!("br i1 {inline}, label %nr{k}i, label %nr{k}c"));
        let _ = writeln!(self.body, "nr{k}i:");
        let up = self.t();
        self.line_fmt(format_args!("{up} = shl i64 {z}, 1"));
        let raw = self.t();
        self.line_fmt(format_args!("{raw} = and i64 {up}, -16"));
        let held = self.t();
        self.line_fmt(format_args!("{held} = bitcast i64 {raw} to double"));
        self.line_fmt(format_args!("br label %nr{k}j"));
        let _ = writeln!(self.body, "nr{k}c:");
        let m = self.t();
        self.line_fmt(format_args!("{m} = and i64 {z}, -8"));
        let p = self.t();
        self.line_fmt(format_args!("{p} = inttoptr i64 {m} to ptr"));
        let celled = self.t();
        self.line_fmt(format_args!("{celled} = load double, ptr {p}"));
        self.line_fmt(format_args!("br label %nr{k}j"));
        let _ = writeln!(self.body, "nr{k}j:");
        let out = self.t();
        self.line_fmt(format_args!("{out} = phi double [ {held}, %nr{k}i ], [ {celled}, %nr{k}c ]"));
        out
    }

    fn load_place(&mut self, b: &Body, p: &Place) -> (String, String) {
        match p {
            Place::Local(l) => {
                // A `void` local has no slot and no value: read, it is the
                // `undefined` a `(x: void) => ...` is handed, which is what
                // an adapter passes along for a parameter of that type.
                if b.locals[*l as usize].ty == Ty::Void && !b.locals[*l as usize].boxed {
                    return ("null".into(), "ptr".into());
                }
                let ll = if b.locals[*l as usize].boxed {
                    "ptr"
                } else {
                    b.locals[*l as usize].ty.ll_repr(b.repr_of(*l))
                };
                (self.load_local(b, *l), ll.to_string())
            }
            Place::Cell(l) => {
                if b.locals[*l as usize].ty == Ty::Void {
                    return ("null".into(), "ptr".into());
                }
                let ll = b.locals[*l as usize].ty.ll_repr(b.repr_of(*l));
                let cell = self.t();
                self.line_fmt(format_args!("{cell} = load ptr, ptr {}", slot(*l)));
                let t = self.t();
                self.line_fmt(format_args!("{t} = load {ll}, ptr {cell}"));
                (t, ll.into())
            }
            Place::Field { base, index, owner } => {
                if let FieldOwner::Env(e) = owner
                    && *index == 0
                    && self.direct_closure_envs.contains(e)
                {
                    return (self.load_base(b, *base), "ptr".into());
                }
                let obj = self.load_base(b, *base);
                let obj = self.block_of(&obj, owner);
                let ll = self.field_ll(owner, *index);
                let fp = self.field_ptr(&obj, *index, owner);
                let tag = self.field_tbaa(owner, *index);
                let inv = if matches!(owner, FieldOwner::Closure) && matches!(*index, 0 | 1) {
                    format!(", !invariant.load !{MD_EMPTY}")
                } else {
                    String::new()
                };
                let t = self.t();
                if self.narrow_field(owner, *index) {
                    self.line_fmt(format_args!("{t} = load i32, ptr {fp}{tag}"));
                    return (self.integer_resize(t, 32, 64, true), ll);
                }
                self.line_fmt(format_args!("{t} = load {ll}, ptr {fp}{tag}{inv}"));
                (t, ll)
            }
            Place::Index { base, index } => {
                if matches!(b.locals[*base as usize].ty.inner(), Ty::Array(elem) if **elem == Ty::Void) {
                    return ("null".into(), "ptr".into());
                }
                let arr = self.load_base(b, *base);
                let (idx, ill) = self.operand(b, index);
                let idx = self.to_i64(&idx, &ill);
                let ll = self.elem_ll(b, *base);
                let sll = self.elem_store_ll(b, *base);
                let ep = self.elem_ptr_of(b, *base, &arr, &idx, sll);
                let tag = self.elem_tbaa(b, *base);
                // A frozen binding's array holds what its literal put there,
                // so an element out of one is never null and the test `a[i]!`
                // compiles to folds. That is what lets the load leave the loop:
                // LLVM will not hoist one that a branch guards.
                let nn = if sll == "ptr" && b.locals[*base as usize].nonnull_elems {
                    format!(", !nonnull !{MD_EMPTY}")
                } else {
                    String::new()
                };
                let t = self.t();
                self.line_fmt(format_args!("{t} = load {sll}, ptr {ep}{tag}{nn}"));
                if sll == ll {
                    return (t, ll.into());
                }
                if sll == "half" && self.a.target.wasm {
                    return (self.widen_half(&t), ll.into());
                }
                // Which instruction widens the payload is the width's to say,
                // and it used to be `zext` for everyone because a byte was the
                // only width there was. A signed one has to sign-extend or
                // `new Int8Array(1)` with 255 in it reads 255 rather than -1,
                // and a `float` is not an integer at either end.
                let how = match self.elem_prim(b, *base) {
                    Some(p) if p.is_float() => "fpext",
                    Some(p) if p.is_signed() => "sext",
                    _ => "zext",
                };
                let w = self.t();
                self.line_fmt(format_args!("{w} = {how} {sll} {t} to {ll}"));
                (w, ll.into())
            }
            Place::Global(g) => {
                let ll = self.global_ll.get(g.as_str()).copied().unwrap_or("ptr");
                let p = self.global_addr(g);
                let t = self.t();
                self.line_fmt(format_args!("{t} = load {ll}, ptr {p}"));
                (t, ll.into())
            }
        }
    }

    fn field_ty(&self, owner: &FieldOwner, index: u32) -> Option<Ty> {
        match owner {
            FieldOwner::Class(c) => {
                if let Some(f) = self.a.classes.get(c).and_then(|i| i.fields.get(index as usize)) {
                    Some(f.ty.clone())
                } else if crate::infer::class_rest_slot(self.a, c) == Some(index) {
                    Some(crate::infer::rest_ty())
                } else {
                    None
                }
            }
            FieldOwner::Shape(i) => {
                if let Some(f) = self.a.shapes.get(*i as usize).and_then(|s| s.fields.get(index as usize)) {
                    Some(f.ty.clone())
                } else if crate::infer::shape_rest_slot(self.a, *i) == Some(index) {
                    Some(crate::infer::rest_ty())
                } else {
                    None
                }
            }
            FieldOwner::Env(i) => self
                .envs
                .get(*i as usize)
                .and_then(|fs| fs.get(index as usize))
                .map(|f| f.ty.clone()),
            _ => None,
        }
    }

    fn field_ll(&self, owner: &FieldOwner, index: u32) -> String {
        match owner {
            FieldOwner::Class(c) => match self.a.classes.get(c) {
                Some(info) => match info.fields.get(index as usize) {
                    Some(f) => f.ty.ll_held(f.repr).to_string(),
                    None if index < info.fields.len() as u32 + info.presence_words => "i32".into(),
                    None => "ptr".into(),
                },
                None => "ptr".into(),
            },
            FieldOwner::Shape(i) => match self.a.shapes.get(*i as usize) {
                Some(sh) => match sh.fields.get(index as usize) {
                    Some(f) => f.ty.ll_held(f.repr).to_string(),
                    // The presence word, which the walks that enumerate read
                    // as an ordinary field so they need no machinery of their
                    // own. It sits past the declared fields, which is the only
                    // index that reaches here.
                    None if crate::infer::shape_rest_slot(self.a, *i) == Some(index) => "ptr".into(),
                    None => "i32".into(),
                },
                None => "ptr".into(),
            },
            // A tuple's layout is an interned shape with positional names, so
            // the field types come from the same table. Answering "ptr" here
            // loaded a double as a pointer and stored it back as one.
            FieldOwner::Tuple(i) => match self.a.shapes.get(*i as usize) {
                Some(sh) => match sh.fields.get(index as usize) {
                    Some(f) => f.ty.ll_held(f.repr).to_string(),
                    None => "i64".into(),
                },
                None => "i64".into(),
            },
            // Every captured slot is held in the widest form, so a lambda's
            // view of a capture does not depend on how the frame held it.
            FieldOwner::Env(i) => self
                .envs
                .get(*i as usize)
                .and_then(|fs| fs.get(index as usize))
                .map(|f| f.ll.to_string())
                .unwrap_or_else(|| "ptr".into()),
            FieldOwner::Frame(i) => self
                .frames
                .get(*i as usize)
                .and_then(|fs| fs.get(index as usize))
                .map(|f| f.ll.to_string())
                .unwrap_or_else(|| "ptr".into()),
            FieldOwner::Closure | FieldOwner::Cell(_) => "ptr".into(),
            // A union has no fields of its own: its release dispatches on the
            // tag and runs a member's, so nothing asks it for a layout.
            FieldOwner::Union(_) | FieldOwner::Sum(_) | FieldOwner::Unknown => {
                unreachable!("a union has no field layout")
            }
        }
    }

    /// A value as the sixty-four bits a container keeps it as, whatever it
    /// is: a double's own, a pointer's address, a boolean widened.
    ///
    /// The only other thing a body returns is a number the fixpoint chose to
    /// hold as an integer, and the bits are read back as a double. Packing
    /// the integer itself made `return x * 2` arrive as its own bit pattern:
    /// 6 came out as 3e-323.
    fn to_bits(&mut self, v: &str, ll: &str) -> String {
        let bits = self.t();
        match ll {
            "double" => self.line_fmt(format_args!("{bits} = bitcast double {v} to i64")),
            "ptr" => self.line_fmt(format_args!("{bits} = ptrtoint ptr {v} to i64")),
            "i1" => self.line_fmt(format_args!("{bits} = zext i1 {v} to i64")),
            _ => {
                let d = self.t();
                self.line_fmt(format_args!("{d} = sitofp i64 {v} to double"));
                self.line_fmt(format_args!("{bits} = bitcast double {d} to i64"));
            }
        }
        bits
    }

    fn to_i64(&mut self, v: &str, ll: &str) -> String {
        if ll == "i64" {
            return v.to_string();
        }
        let t = self.t();
        self.line_fmt(format_args!("{t} = fptosi double {v} to i64"));
        t
    }

    fn operand(&mut self, b: &Body, o: &Operand) -> (String, String) {
        match o {
            Operand::Copy(p) | Operand::Move(p) => self.load_place(b, p),
            Operand::Const(c) => (self.constant(c), const_ll(c)),
        }
    }

    fn constant(&mut self, c: &Const) -> String {
        match c {
            Const::Int(i) => i.to_string(),
            Const::F64(bits) => format!("0x{:016X}", bits),
            Const::Bool(v) => v.to_string(),
            Const::Str(i) => self.str_sym(*i as usize),
            Const::Null => NULL_VALUE.into(),
            Const::Undef => "null".into(),
            Const::FnRef(n) => {
                if let Some(helper) = crate::rt::find(n) {
                    self.rt_used(helper.name);
                }
                format!("@{n}")
            }
            Const::Global(n) => {
                // Taking a runtime function's address is still a use of it.
                if let Some(sig) = rt::find(n) {
                    self.rt_used(sig.name);
                }
                if *n == "ts.shape_view_ops" {
                    self.used_shape_view_ops = true;
                }
                format!("@{n}")
            }
            Const::ElemOps(t) => self.elem_ops_symbol(t),
            Const::ValueOps(t) => self.value_ops_symbol(t),
            Const::CloneOf(t) => {
                // Every occurrence of this constant is a *root*: it is the
                // walk a `postMessage` or a `structuredClone` starts at, and
                // nothing else calls one. `memo_free_layouts` counts positions
                // from these.
                self.clone_roots.push(t.inner().clone());
                self.clone_symbol(t)
            }
            Const::ShareOf(t) => self.share_symbol(t),
            Const::PublishOf(t) => self.publish_symbol(t),
            Const::AnyOps(t) => self.any_ops_symbol(t),
            Const::BigIntSlot(i) => {
                let sym = format!("@ts.bigint.{i}");
                if self.bigint_slots.insert(*i) {
                    let def = format!("{sym} = internal global ptr null\n");
                    if self.parallel_worker {
                        self.deferred_globals.entry(sym.clone()).or_insert(def);
                    } else {
                        self.pending_globals.push(def);
                    }
                }
                sym
            }
            Const::IntlSlot(i) => {
                let sym = format!("@ts.intl.{i}");
                if self.intl_slots.insert(*i) {
                    let def = format!("{sym} = internal global ptr null\n");
                    if self.parallel_worker {
                        self.deferred_globals.entry(sym.clone()).or_insert(def);
                    } else {
                        self.pending_globals.push(def);
                    }
                }
                sym
            }
            Const::FrameSize(i) => self.layout_size(&FieldOwner::Frame(*i)).to_string(),
        }
    }

    /// The flags `--fast-math` puts on every floating point instruction.
    fn ffast(&self) -> &'static str {
        if self.fast_math { "reassoc nsz contract arcp " } else { "" }
    }

    /// The pieces of one concatenation, through a stack array.
    ///
    /// The array is an entry-block `alloca` like every other slot here, so a
    /// template literal inside a loop reserves it once rather than growing the
    /// stack per iteration. The runtime borrows what it reads, so nothing is
    /// counted into the array and nothing is released out of it.
    fn concat_n(&mut self, b: &Body, xs: &[Operand], helper: &'static str) -> (String, String) {
        let vals: Vec<String> = xs.iter().map(|x| self.operand(b, x).0).collect();
        let n = vals.len();
        let arr = self.t();
        self.frame_allocas.push(format!("{arr} = alloca [{n} x ptr], align 8"));
        for (i, v) in vals.iter().enumerate() {
            let slot = if i == 0 {
                arr.clone()
            } else {
                let p = self.t();
                self.line_fmt(format_args!(
                    "{p} = getelementptr inbounds [{n} x ptr], ptr {arr}, i64 0, i64 {i}"
                ));
                p
            };
            self.line_fmt(format_args!("store ptr {v}, ptr {slot}, align 8"));
        }
        self.rt_used(helper);
        let t = self.t();
        self.line_fmt(format_args!("{t} = call ptr @{helper}(ptr {arr}, i64 {n})"));
        (t, "ptr".into())
    }

    /// An operand rendered as a double, whatever it arrived as.
    ///
    /// A literal is written out as one; anything else is converted. Only asked
    /// where the other side of an operation is already a double, so a value
    /// that is one comes back untouched and costs nothing.
    fn as_double(&mut self, v: String, ll: &str) -> String {
        if ll == "double" {
            return v;
        }
        if let Ok(n) = v.parse::<i64>() {
            return format!("0x{:016X}", (n as f64).to_bits());
        }
        let t = self.t();
        self.line_fmt(format_args!("{t} = sitofp {ll} {v} to double"));
        t
    }

    fn binary(&mut self, b: &Body, op: BinOp, x: &Operand, y: &Operand) -> (String, String) {
        if op == BinOp::Concat {
            let (a, _) = self.operand(b, x);
            let (c, _) = self.operand(b, y);
            self.rt_used("ts_str_concat");
            let t = self.t();
            self.line_fmt(format_args!("{t} = call ptr @ts_str_concat(ptr {a}, ptr {c})"));
            return (t, "ptr".into());
        }
        let (a, all) = self.operand(b, x);
        let (c, cll) = self.operand(b, y);
        // An optional number compared with `undefined` or `null`. Both are the
        // absence of a value, which for a double is one of its spare NaNs, and
        // a NaN is not equal to itself under `fcmp`: the test has to be on the
        // bits. Every other comparison a double takes part in is numeric, and
        // this is the only one where the two disagree.
        if matches!(op, BinOp::Eq | BinOp::Ne) {
            let absent = |v: &str| {
                if v == "null" {
                    Some(crate::ty::OPT_NUM_UNDEF)
                } else if v == NULL_VALUE {
                    Some(crate::ty::OPT_NUM_NULL)
                } else {
                    None
                }
            };
            let pair = match (all.as_str(), cll.as_str()) {
                ("double", _) => absent(&c).map(|bits| (a.clone(), bits)),
                (_, "double") => absent(&a).map(|bits| (c.clone(), bits)),
                _ => None,
            };
            if let Some((val, bits)) = pair {
                let raw = self.t();
                self.line_fmt(format_args!("{raw} = bitcast double {val} to i64"));
                let t = self.t();
                let how = if op == BinOp::Eq { "eq" } else { "ne" };
                self.line_fmt(format_args!("{t} = icmp {how} i64 {raw}, {bits}"));
                return (t, "i1".into());
            }
        }
        let f = all == "double" || cll == "double";
        let ptr = all == "ptr" || cll == "ptr";
        // One side a double makes the whole operation one, and LLVM will not
        // take an `i64` operand in it: `fcmp oge double %x, 0` does not
        // assemble. It is reached wherever a value the checker knows is a
        // number is held as a double while the constant beside it stayed
        // integral, which is what `const at = m.get(k); if (at !== undefined)
        // xs[at]` produces -- the bounds check compares the index with zero.
        let (a, c) = if f {
            (self.as_double(a, &all), self.as_double(c, &cll))
        } else {
            (a, c)
        };
        let t = self.t();
        let ll = if f {
            "double"
        } else if ptr {
            "ptr"
        } else if all == "i1" {
            "i1"
        } else {
            "i64"
        };

        // `nsw` is what lets the loop machinery recognise an integer
        // induction variable: a counter the analysis proved integral does not
        // wrap, and saying so is the difference between a folded loop and a
        // hundred million iterations.
        let ff = self.ffast();
        let instr = match (op, f) {
            (BinOp::Add, false) => format!("add nsw i64 {a}, {c}"),
            (BinOp::Add, true) => format!("fadd {ff}double {a}, {c}"),
            (BinOp::Sub, false) => format!("sub nsw i64 {a}, {c}"),
            (BinOp::Sub, true) => format!("fsub {ff}double {a}, {c}"),
            (BinOp::Mul, false) => format!("mul nsw i64 {a}, {c}"),
            (BinOp::Mul, true) => format!("fmul {ff}double {a}, {c}"),
            (BinOp::Div, false) => format!("sdiv i64 {a}, {c}"),
            (BinOp::Div, true) => format!("fdiv {ff}double {a}, {c}"),
            (BinOp::Rem, false) => format!("srem i64 {a}, {c}"),
            // `frem` is a call to `fmod` on every target, and the helper is
            // the same call with the whole-number case answered first. For a
            // compile-time finite non-zero integer divisor, inline the range
            // and integrality check so LLVM lowers `srem` to bitmask/multiply.
            (BinOp::Rem, true) => {
                let const_int_rhs = match y {
                    Operand::Const(Const::Int(k))
                        if *k != 0
                            && k.unsigned_abs() < (1u64 << 62)
                            && ((*k as f64) as i64) == *k =>
                    {
                        Some(*k)
                    }
                    Operand::Const(Const::F64(bits)) => {
                        let d = f64::from_bits(*bits);
                        if d.is_finite() && d != 0.0 && d.abs() < (1i64 << 62) as f64 {
                            let k = d as i64;
                            if (k as f64) == d && k != 0 { Some(k) } else { None }
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                if let Some(k) = const_int_rhs {
                    let abs_k_u = k.unsigned_abs();
                    if abs_k_u.is_power_of_two() && abs_k_u <= (1u64 << 52) {
                        self.intrinsics.insert("declare double @llvm.trunc.f64(double)".into());
                        self.intrinsics
                            .insert("declare double @llvm.copysign.f64(double, double)".into());
                        let abs_k = abs_k_u as f64;
                        let inv_k = 1.0f64 / abs_k;
                        let inv_lit = format!("0x{:016X}", inv_k.to_bits());
                        let abs_lit = format!("0x{:016X}", abs_k.to_bits());
                        let q_raw = self.t();
                        let q = self.t();
                        let prod = self.t();
                        let r = self.t();
                        let is_zero = self.t();
                        let signed_zero = self.t();
                        self.line_fmt(format_args!("{q_raw} = fmul double {a}, {inv_lit}"));
                        self.line_fmt(format_args!(
                            "{q} = call double @llvm.trunc.f64(double {q_raw})"
                        ));
                        self.line_fmt(format_args!("{prod} = fmul double {q}, {abs_lit}"));
                        self.line_fmt(format_args!("{r} = fsub double {a}, {prod}"));
                        self.line_fmt(format_args!("{is_zero} = fcmp oeq double {r}, 0.0"));
                        self.line_fmt(format_args!(
                            "{signed_zero} = call double @llvm.copysign.f64(double 0.0, double {a})"
                        ));
                        self.line_fmt(format_args!(
                            "{t} = select i1 {is_zero}, double {signed_zero}, double {r}"
                        ));
                        return (t, "double".into());
                    }
                    self.rt_used("ts_num_rem");
                    self.intrinsics.insert("declare double @llvm.fabs.f64(double)".into());
                    self.intrinsics
                        .insert("declare double @llvm.copysign.f64(double, double)".into());
                    let id = self.tmp;
                    let chk_lbl = format!("rem.chk.{id}");
                    let fast_lbl = format!("rem.fast.{id}");
                    let slow_lbl = format!("rem.slow.{id}");
                    let done_lbl = format!("rem.done.{id}");
                    let abs = self.t();
                    let in_range = self.t();
                    self.line_fmt(format_args!("{abs} = call double @llvm.fabs.f64(double {a})"));
                    self.line_fmt(format_args!(
                        "{in_range} = fcmp olt double {abs}, 0x43E0000000000000"
                    ));
                    self.line_fmt(format_args!(
                        "br i1 {in_range}, label %{chk_lbl}, label %{slow_lbl}, !prof !{MD_WARM}"
                    ));
                    let _ = writeln!(self.body, "{chk_lbl}:");
                    let xi = self.t();
                    let xf = self.t();
                    let is_int = self.t();
                    self.line_fmt(format_args!("{xi} = fptosi double {a} to i64"));
                    self.line_fmt(format_args!("{xf} = sitofp i64 {xi} to double"));
                    self.line_fmt(format_args!("{is_int} = fcmp oeq double {xf}, {a}"));
                    self.line_fmt(format_args!(
                        "br i1 {is_int}, label %{fast_lbl}, label %{slow_lbl}, !prof !{MD_WARM}"
                    ));
                    let _ = writeln!(self.body, "{fast_lbl}:");
                    let ri = self.t();
                    let rf = self.t();
                    let is_z = self.t();
                    let z = self.t();
                    let fast_res = self.t();
                    self.line_fmt(format_args!("{ri} = srem i64 {xi}, {k}"));
                    self.line_fmt(format_args!("{rf} = sitofp i64 {ri} to double"));
                    self.line_fmt(format_args!("{is_z} = icmp eq i64 {ri}, 0"));
                    self.line_fmt(format_args!(
                        "{z} = call double @llvm.copysign.f64(double 0.0, double {a})"
                    ));
                    self.line_fmt(format_args!(
                        "{fast_res} = select i1 {is_z}, double {z}, double {rf}"
                    ));
                    self.line_fmt(format_args!("br label %{done_lbl}"));
                    let _ = writeln!(self.body, "{slow_lbl}:");
                    let slow_res = self.t();
                    self.line_fmt(format_args!(
                        "{slow_res} = call double @ts_num_rem(double {a}, double {c})"
                    ));
                    self.line_fmt(format_args!("br label %{done_lbl}"));
                    let _ = writeln!(self.body, "{done_lbl}:");
                    self.line_fmt(format_args!(
                        "{t} = phi double [ {fast_res}, %{fast_lbl} ], [ {slow_res}, %{slow_lbl} ]"
                    ));
                    return (t, "double".into());
                }
                self.rt_used("ts_num_rem");
                format!("call double @ts_num_rem(double {a}, double {c})")
            }
            (BinOp::BitAnd, _) if all == "i1" => format!("and i1 {a}, {c}"),
            (BinOp::BitOr, _) if all == "i1" => format!("or i1 {a}, {c}"),
            (BinOp::BitXor, _) if all == "i1" => format!("xor i1 {a}, {c}"),
            (BinOp::BitAnd, _) => format!("and i64 {a}, {c}"),
            (BinOp::BitOr, _) => format!("or i64 {a}, {c}"),
            (BinOp::BitXor, _) => format!("xor i64 {a}, {c}"),
            (BinOp::Shl, _) => format!("shl i64 {a}, {c}"),
            (BinOp::Shr, _) => format!("ashr i64 {a}, {c}"),
            (BinOp::UShr, _) => format!("lshr i64 {a}, {c}"),
            (cmp, _) => {
                let pred = match (cmp, f) {
                    (BinOp::Lt, false) => "icmp slt",
                    (BinOp::Le, false) => "icmp sle",
                    (BinOp::Gt, false) => "icmp sgt",
                    (BinOp::Ge, false) => "icmp sge",
                    (BinOp::Eq, false) => "icmp eq",
                    (BinOp::Ne, false) => "icmp ne",
                    (BinOp::Lt, true) => "fcmp olt",
                    (BinOp::Le, true) => "fcmp ole",
                    (BinOp::Gt, true) => "fcmp ogt",
                    (BinOp::Ge, true) => "fcmp oge",
                    (BinOp::Eq, true) => "fcmp oeq",
                    (BinOp::Ne, true) => "fcmp une",
                    _ => unreachable!("not a comparison"),
                };
                // Two booleans compare as booleans. Without this arm the
                // operands were named `i64` while both were `i1`, so
                // `b === false` did not assemble at all; nothing had written
                // one, because every other comparison here is between numbers,
                // strings or pointers.
                let bl = all == "i1" && cll == "i1";
                let opnd_ll = if f {
                    "double"
                } else if ptr {
                    "ptr"
                } else if bl {
                    "i1"
                } else {
                    "i64"
                };
                self.line_fmt(format_args!("{t} = {pred} {opnd_ll} {a}, {c}"));
                return (t, "i1".into());
            }
        };
        self.line_fmt(format_args!("{t} = {instr}"));
        (t, ll.into())
    }

    fn array(
        &mut self,
        b: &Body,
        elem: &Ty,
        elem_repr: Repr,
        items: &[Operand],
        on_stack: bool,
    ) -> (String, String) {
        let ll = if *elem == Ty::Void { "i64" } else { elem.ll_repr(elem_repr) };
        let (size, _) = elem.layout(elem_repr, self.a.target);
        let eops = self.any_ops_symbol(elem);
        let arr = self.t();
        let data = self.t();
        if on_stack {
            // Escape analysis proved the array does not outlive the call it is
            // packed for, so the header and the payload are the frame's. The
            // header is written once, in the entry block: a count of zero
            // reads as persistent, so nothing counts it and nothing frees it,
            // and every other field is a constant of the site. Only the
            // elements are written here, because they change per turn.
            let n = items.len().max(1);
            self.frame_allocas.push(format!("{arr} = alloca %TsArray, align 16"));
            self.frame_allocas.push(format!("{data} = alloca [{n} x {ll}], align 16"));
            let fields = [
                "i32 0".to_string(), format!("i32 {TS_OBJ_ARRAY}"), format!("i64 {}", items.len()),
                format!("i64 {}", items.len()), format!("i64 {size}"), format!("ptr {data}"),
                format!("ptr {eops}"), "ptr null".to_string(),
            ];
            for (i, field) in fields.iter().enumerate() {
                let at = self.t();
                self.frame_allocas.push(format!(
                    "{at} = getelementptr inbounds %TsArray, ptr {arr}, i32 0, i32 {i}"
                ));
                self.frame_allocas.push(format!("store {field}, ptr {at}"));
            }
        } else if let Some(region) = self.into_region.take() {
            self.rt_used("ts_array_new_in");
            self.line_fmt(format_args!(
                "{arr} = call ptr @ts_array_new_in(ptr {region}, i64 {size}, i64 {}, ptr {eops}, i32 {})",
                items.len(),
                i32::from(self.region_closed)
            ));
            if !items.is_empty() {
                let dp = self.t();
                self.line_fmt(format_args!(
                    "{dp} = getelementptr inbounds %TsArray, ptr {arr}, i32 0, i32 5"
                ));
                self.line_fmt(format_args!("{data} = load ptr, ptr {dp}"));
            }
        } else {
            self.rt_used("ts_array_new");
            self.line_fmt(format_args!(
                "{arr} = call ptr @ts_array_new(i64 {size}, i64 {}, ptr {eops})",
                items.len()
            ));
            if !items.is_empty() {
                let dp = self.t();
                self.line_fmt(format_args!(
                    "{dp} = getelementptr inbounds %TsArray, ptr {arr}, i32 0, i32 5"
                ));
                self.line_fmt(format_args!("{data} = load ptr, ptr {dp}"));
            }
        }
        for (i, it) in items.iter().enumerate() {
            let (v, _) = self.operand(b, it);
            let v = if *elem == Ty::Void { "0" } else { &v };
            let p = self.t();
            self.line_fmt(format_args!(
                "{p} = getelementptr inbounds {ll}, ptr {data}, i64 {i}"
            ));
            self.line_fmt(format_args!("store {ll} {v}, ptr {p}"));
        }
        (arr, "ptr".into())
    }

    fn new_object(
        &mut self,
        b: &Body,
        class: &str,
        args: &[Operand],
        on_stack: bool,
        ctor: bool,
    ) -> (String, String) {
        let info = self.a.classes.get(class).cloned();
        let size = if info.is_some() { self.class_size(class) } else { 8 };
        let obj = self.t();
        if on_stack {
            // Escape analysis proved the object does not outlive the frame, so
            // there is nothing to allocate. It still reserves the eight header
            // bytes a heap object has, zeroed: a count of zero means persistent,
            // so a release finds one rather than reading the frame.
            let raw = self.t();
            let ty = format!("{{ [8 x i8], %C.{class} }}");
            self.frame_allocas.push(format!("{raw} = alloca {ty}, align 16"));
            // The header is written once, in the entry block, because it never
            // changes: zero reads as persistent. Nothing counts a frame object,
            // and anything that did would find a count it must leave alone
            // rather than a stack address to hand the allocator.
            self.frame_allocas.push(format!("store [8 x i8] zeroinitializer, ptr {raw}"));
            self.line_fmt(format_args!(
                "{obj} = getelementptr inbounds {ty}, ptr {raw}, i32 0, i32 1"
            ));
            self.line_fmt(format_args!("store %C.{class} zeroinitializer, ptr {obj}"));
            // The layout number goes in the header of a frame object too:
            // a union member is told apart by it wherever it is, and a
            // count of zero already says the frame owns it.
            if let Some(k) = self.kind_word(&FieldOwner::Class(class.to_string())) {
                let kp = self.t();
                self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {obj}, i64 -4"));
                self.line_fmt(format_args!("store i32 {k}, ptr {kp}"));
            }
        } else {
            match self.into_region.take() {
                Some(region) => {
                    let made = self.region_alloc(&region, size, &FieldOwner::Class(class.to_string()));
                    self.line_fmt(format_args!("{obj} = getelementptr inbounds i8, ptr {made}, i64 0"));
                }
                None => {
                    self.rt_used("ts_alloc");
                    self.line_fmt(format_args!("{obj} = call ptr @ts_alloc(i64 {size})"));
                }
            }
            if let Some(k) = self.kind_word(&FieldOwner::Class(class.to_string())) {
                let kp = self.t();
                self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {obj}, i64 -4"));
                self.line_fmt(format_args!("store i32 {k}, ptr {kp}"));
            }
        }
        if info.as_ref().is_some_and(|i| i.polymorphic) {
            let vp = self.t();
            self.line_fmt(format_args!(
                "{vp} = getelementptr inbounds %C.{class}, ptr {obj}, i32 0, i32 0"
            ));
            self.line_fmt(format_args!("store ptr @vt.{class}, ptr {vp}"));
        }
        // Zero is `absent` for a pointer and for the cell a boxed optional
        // holds, which is why the allocation above states most of them. An
        // optional number is neither: it is a double whose absent value is a
        // payload no arithmetic produces, so zero there is an ordinary `0`.
        // `n?: number` nobody assigned therefore read as `0` where node prints
        // `undefined`. Written before the constructor runs, so whatever it
        // does assign still wins.
        let absent: Vec<(u32, u64)> = info
            .as_ref()
            .map(|i| {
                i.fields
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, f)| match &f.ty {
                        Ty::Opt(inner, n) if inner.is_num() => {
                            Some((idx as u32, crate::ty::opt_num_absent(*n)))
                        }
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        for (idx, bits) in absent {
            let p = self.field_ptr(&obj, idx, &FieldOwner::Class(class.to_string()));
            self.line_fmt(format_args!("store double 0x{bits:X}, ptr {p}"));
        }
        if crate::infer::Infer::runs_ctor(self.a, class, ctor) {
            let mut parts = vec![format!("ptr {obj}")];
            for a in args {
                let (v, ll) = self.operand(b, a);
                parts.push(format!("{ll} {v}"));
            }
            self.line_fmt(format_args!("call void @ts.{class}.ctor({})", parts.join(", ")));
        }
        (obj, "ptr".into())
    }

    /// The type a call answers at: that of the local it lands in, or of
    /// the place its statement stores it straight into.
    fn result_ll(&self, want: &Option<(Ty, Repr)>) -> String {
        match (want, &self.lands_in) {
            (Some((ty, repr)), _) => ty.ll_ret_repr(*repr).to_string(),
            (None, Some(place)) => place.clone(),
            (None, None) => "void".to_string(),
        }
    }

    fn emit_bound_invoke_arm(
        &mut self,
        callee: &str,
        arg_str: &str,
        ret_ll: &str,
        inv: &Option<(String, String)>,
        cur_lbl: &str,
        ok_lbl: String,
        join_lbl: &str,
        phi_in: &mut Vec<(String, String)>,
    ) {
        let void = ret_ll == "void";
        match inv {
            None => {
                if void {
                    self.line_fmt(format_args!("call void {callee}({arg_str})"));
                } else {
                    let r = self.t();
                    self.line_fmt(format_args!("{r} = call {ret_ll} {callee}({arg_str})"));
                    phi_in.push((r, cur_lbl.to_string()));
                }
                self.line_fmt(format_args!("br label %{join_lbl}"));
            }
            Some((_, pad)) => {
                if void {
                    self.line_fmt(format_args!(
                        "invoke void {callee}({arg_str}) to label %{join_lbl} unwind label %{pad}"
                    ));
                } else {
                    let r = self.t();
                    self.line_fmt(format_args!(
                        "{r} = invoke {ret_ll} {callee}({arg_str}) to label %{ok_lbl} unwind label %{pad}"
                    ));
                    let _ = writeln!(self.body, "{ok_lbl}:");
                    self.line_fmt(format_args!("br label %{join_lbl}"));
                    phi_in.push((r, ok_lbl));
                }
            }
        }
    }

    #[expect(clippy::too_many_arguments)]
    fn emit_bound_desc_block(
        &mut self,
        bid: u32,
        view: u32,
        slot: u32,
        plain_args: &str,
        param_lls: &[String],
        ret_ll: &str,
        default_val: &str,
        has_desc_entries: bool,
        inv: &Option<(String, String)>,
        desc_lbl: &str,
        join_lbl: &str,
        phi_in: &mut Vec<(String, String)>,
    ) {
        let void = ret_ll == "void";
        let _ = writeln!(self.body, "{desc_lbl}:");
        if !has_desc_entries {
            self.line_fmt(format_args!("br label %{join_lbl}"));
            if !void {
                phi_in.push((default_val.to_string(), desc_lbl.to_string()));
            }
            return;
        }
        let key = BoundDescKey {
            view,
            slot,
            ret_ll: ret_ll.to_string(),
            param_lls: param_lls.to_vec(),
            default_val: default_val.to_string(),
        };
        let callee = format!("@{}", bound_desc_sym(&key));
        self.bound_desc_fns.insert(key);
        self.emit_bound_invoke_arm(
            &callee,
            plain_args,
            ret_ll,
            inv,
            desc_lbl,
            format!("bd{bid}_dok"),
            join_lbl,
            phi_in,
        );
    }

    fn emit_bound_call(
        &mut self,
        b: &Body,
        witness: &Operand,
        view: u32,
        slot: u32,
        args: &[Operand],
        want: &Option<(Ty, Repr)>,
    ) -> (String, String) {
        let ret_ll = self.result_ll(want);
        let ret_ll = ret_ll.as_str();
        let void = ret_ll == "void";
        let default_val = match ret_ll {
            "void" => String::new(),
            "ptr" => "null".to_string(),
            "i1" => "false".to_string(),
            "i64" | "i32" => "0".to_string(),
            "double" => {
                if want
                    .as_ref()
                    .is_some_and(|(t, _)| matches!(t, Ty::Opt(inner, _) if inner.is_num()))
                {
                    format!("0x{:016X}", crate::ty::OPT_NUM_UNDEF)
                } else {
                    "0.0".to_string()
                }
            }
            _ => "zeroinitializer".to_string(),
        };
        if slot == WitnessTable::ALWAYS_NULL_SLOT {
            let _ = self.invoke.take();
            if void {
                return (String::new(), "void".into());
            }
            return (default_val, ret_ll.into());
        }
        let plan = self
            .bound_plans
            .get(&(view, slot))
            .cloned()
            .unwrap_or(BoundDispatchPlan::AlwaysNull);
        if matches!(plan, BoundDispatchPlan::AlwaysNull) {
            let _ = self.invoke.take();
            if void {
                return (String::new(), "void".into());
            }
            return (default_val, ret_ll.into());
        }

        let (w, _) = self.operand(b, witness);
        let mut tail_args: Vec<String> = Vec::with_capacity(args.len());
        let mut param_lls: Vec<String> = Vec::with_capacity(args.len());
        let last = args.len().saturating_sub(1);
        for (i, a) in args.iter().enumerate() {
            let (v, ll) = self.operand(b, a);
            // A bound method's table entry takes every number as a double,
            // matching the closure ABI, and the count the caller wrote last
            // as an `i64`.
            let want_ll = if i == last {
                "i64"
            } else if ll == "i64" {
                "double"
            } else {
                &ll
            };
            let v = self.coerce(&v, &ll, want_ll);
            param_lls.push(want_ll.to_string());
            tail_args.push(format!("{want_ll} {v}"));
        }
        let plain_args = if tail_args.is_empty() {
            format!("ptr {w}")
        } else {
            format!("ptr {w}, {}", tail_args.join(", "))
        };

        match plan {
            BoundDispatchPlan::AlwaysNull => unreachable!(),
            BoundDispatchPlan::Monomorphic(sym) => {
                let sym = sym.trim_start_matches('@');
                if void {
                    self.call_line("", &format!("void @{sym}({plain_args})"));
                    return (String::new(), "void".into());
                }
                let r = self.t();
                self.call_line(&format!("{r} = "), &format!("{ret_ll} @{sym}({plain_args})"));
                (r, ret_ll.into())
            }
            BoundDispatchPlan::DescOnly {
                desc_entries,
                fn_entries,
                unknown_entry,
            } => {
                let has_slow_entries = !desc_entries.is_empty()
                    || (self.closure_inline_lid.is_some()
                        && (!fn_entries.is_empty()
                            || (unknown_entry.is_some()
                                && self.unknown_slot_tag(crate::ty::SumSlot::Desc).is_some())));
                if !has_slow_entries {
                    let _ = self.invoke.take();
                    if void {
                        return (String::new(), "void".into());
                    }
                    return (default_val, ret_ll.into());
                }
                let key = BoundDescKey {
                    view,
                    slot,
                    ret_ll: ret_ll.to_string(),
                    param_lls,
                    default_val,
                };
                let sym = bound_desc_sym(&key);
                self.bound_desc_fns.insert(key);
                if void {
                    self.call_line("", &format!("void @{sym}({plain_args})"));
                    return (String::new(), "void".into());
                }
                let t = self.t();
                self.call_line(&format!("{t} = "), &format!("{ret_ll} @{sym}({plain_args})"));
                (t, ret_ll.into())
            }
            BoundDispatchPlan::Oligomorphic {
                groups,
                has_desc,
                has_fn_plain,
                desc_entries,
                fn_entries,
                unknown_entry,
            } => {
                let has_slow_entries = !desc_entries.is_empty()
                    || (self.closure_inline_lid.is_some()
                        && (!fn_entries.is_empty()
                            || (unknown_entry.is_some()
                                && self.unknown_slot_tag(crate::ty::SumSlot::Desc).is_some())));
                let inv = self.invoke.take();
                self.tmp += 1;
                let bid = self.tmp;
                let join_lbl = format!("bd{bid}_join");
                let desc_lbl = format!("bd{bid}_desc");
                let mut phi_in: Vec<(String, String)> = Vec::new();

                let kp = self.t();
                self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {w}, i64 -4"));
                let k = self.t();
                self.line_fmt(format_args!("{k} = load i32, ptr {kp}"));

                let all_singletons =
                    groups.iter().all(|(_, rs)| rs.iter().all(|(lo, hi)| lo == hi));
                if all_singletons {
                    let key = self.t();
                    self.line_fmt(format_args!("{key} = and i32 {k}, 134217727"));
                    for (i, (target, ranges)) in groups.iter().enumerate() {
                        let is_last = i + 1 == groups.len();
                        if !has_desc && is_last {
                            let cur_lbl = format!("bd{bid}_next_{}", i - 1);
                            match target {
                                Some(sym) => {
                                    let callee = format!("@{}", sym.trim_start_matches('@'));
                                    self.emit_bound_invoke_arm(
                                        &callee,
                                        &plain_args,
                                        ret_ll,
                                        &inv,
                                        &cur_lbl,
                                        format!("bd{bid}_ok_{i}"),
                                        &join_lbl,
                                        &mut phi_in,
                                    );
                                }
                                None => {
                                    self.line_fmt(format_args!("br label %{join_lbl}"));
                                    if !void {
                                        phi_in.push((default_val.clone(), cur_lbl));
                                    }
                                }
                            }
                            continue;
                        }
                        let mut acc = String::new();
                        for (ri, &(lid, _)) in ranges.iter().enumerate() {
                            let want_key = TS_OBJ_PLAIN | ((lid & 524287) << 8);
                            let eq = self.t();
                            self.line_fmt(format_args!("{eq} = icmp eq i32 {key}, {want_key}"));
                            if ri == 0 {
                                acc = eq;
                            } else {
                                let comb = self.t();
                                self.line_fmt(format_args!("{comb} = or i1 {acc}, {eq}"));
                                acc = comb;
                            }
                        }
                        let hit_lbl = format!("bd{bid}_hit_{i}");
                        let miss_lbl = if is_last {
                            desc_lbl.clone()
                        } else {
                            format!("bd{bid}_next_{i}")
                        };
                        self.line_fmt(format_args!(
                            "br i1 {acc}, label %{hit_lbl}, label %{miss_lbl}"
                        ));
                        let _ = writeln!(self.body, "{hit_lbl}:");
                        match target {
                            Some(sym) => {
                                let callee = format!("@{}", sym.trim_start_matches('@'));
                                self.emit_bound_invoke_arm(
                                    &callee,
                                    &plain_args,
                                    ret_ll,
                                    &inv,
                                    &hit_lbl,
                                    format!("bd{bid}_ok_{i}"),
                                    &join_lbl,
                                    &mut phi_in,
                                );
                            }
                            None => {
                                self.line_fmt(format_args!("br label %{join_lbl}"));
                                if !void {
                                    phi_in.push((default_val.clone(), hit_lbl));
                                }
                            }
                        }
                        if !is_last {
                            let _ = writeln!(self.body, "{miss_lbl}:");
                        }
                    }
                } else {
                    let plain_lbl = format!("bd{bid}_plain");
                    let plain_chk_lbl = format!("bd{bid}_pchk");
                    let clo_lid = if has_fn_plain { self.closure_inline_lid } else { None };
                    if has_desc {
                        let ktag = self.t();
                        self.line_fmt(format_args!("{ktag} = and i32 {k}, 255"));
                        let isp = self.t();
                        self.line_fmt(format_args!("{isp} = icmp eq i32 {ktag}, {TS_OBJ_PLAIN}"));
                        self.line_fmt(format_args!(
                            "br i1 {isp}, label %{plain_lbl}, label %{desc_lbl}, !prof !{MD_WARM}"
                        ));
                        let _ = writeln!(self.body, "{plain_lbl}:");
                    }
                    let lid = if groups.len() > 1 || clo_lid.is_some() {
                        let sh = self.t();
                        self.line_fmt(format_args!("{sh} = lshr i32 {k}, 8"));
                        let lid = self.t();
                        self.line_fmt(format_args!("{lid} = and i32 {sh}, 524287"));
                        lid
                    } else {
                        String::new()
                    };
                    if let Some(clid) = clo_lid {
                        let is_clo = self.t();
                        self.line_fmt(format_args!("{is_clo} = icmp eq i32 {lid}, {clid}"));
                        self.line_fmt(format_args!(
                            "br i1 {is_clo}, label %{desc_lbl}, label %{plain_chk_lbl}, !prof !{MD_COLD}"
                        ));
                        let _ = writeln!(self.body, "{plain_chk_lbl}:");
                    }
                    for (i, (target, ranges)) in groups.iter().enumerate() {
                        let is_last = i + 1 == groups.len();
                        if is_last {
                            let cur_lbl = if i == 0 {
                                if clo_lid.is_some() {
                                    plain_chk_lbl.clone()
                                } else {
                                    plain_lbl.clone()
                                }
                            } else {
                                format!("bd{bid}_next_{}", i - 1)
                            };
                            match target {
                                Some(sym) => {
                                    let callee = format!("@{}", sym.trim_start_matches('@'));
                                    self.emit_bound_invoke_arm(
                                        &callee,
                                        &plain_args,
                                        ret_ll,
                                        &inv,
                                        &cur_lbl,
                                        format!("bd{bid}_ok_{i}"),
                                        &join_lbl,
                                        &mut phi_in,
                                    );
                                }
                                None => {
                                    self.line_fmt(format_args!("br label %{join_lbl}"));
                                    if !void {
                                        phi_in.push((default_val.clone(), cur_lbl));
                                    }
                                }
                            }
                            continue;
                        }
                        let mut acc = String::new();
                        for (ri, &(lo, hi)) in ranges.iter().enumerate() {
                            let c = if lo == hi {
                                let eq = self.t();
                                self.line_fmt(format_args!("{eq} = icmp eq i32 {lid}, {lo}"));
                                eq
                            } else {
                                let off = if lo == 0 {
                                    lid.clone()
                                } else {
                                    let d = self.t();
                                    self.line_fmt(format_args!("{d} = sub i32 {lid}, {lo}"));
                                    d
                                };
                                let le = self.t();
                                self.line_fmt(format_args!(
                                    "{le} = icmp ule i32 {off}, {}",
                                    hi - lo
                                ));
                                le
                            };
                            if ri == 0 {
                                acc = c;
                            } else {
                                let comb = self.t();
                                self.line_fmt(format_args!("{comb} = or i1 {acc}, {c}"));
                                acc = comb;
                            }
                        }
                        let hit_lbl = format!("bd{bid}_hit_{i}");
                        let next_lbl = format!("bd{bid}_next_{i}");
                        self.line_fmt(format_args!(
                            "br i1 {acc}, label %{hit_lbl}, label %{next_lbl}"
                        ));
                        let _ = writeln!(self.body, "{hit_lbl}:");
                        match target {
                            Some(sym) => {
                                let callee = format!("@{}", sym.trim_start_matches('@'));
                                self.emit_bound_invoke_arm(
                                    &callee,
                                    &plain_args,
                                    ret_ll,
                                    &inv,
                                    &hit_lbl,
                                    format!("bd{bid}_ok_{i}"),
                                    &join_lbl,
                                    &mut phi_in,
                                );
                            }
                            None => {
                                self.line_fmt(format_args!("br label %{join_lbl}"));
                                if !void {
                                    phi_in.push((default_val.clone(), hit_lbl));
                                }
                            }
                        }
                        let _ = writeln!(self.body, "{next_lbl}:");
                    }
                }
                if has_desc {
                    self.emit_bound_desc_block(
                        bid,
                        view,
                        slot,
                        &plain_args,
                        &param_lls,
                        ret_ll,
                        &default_val,
                        has_slow_entries,
                        &inv,
                        &desc_lbl,
                        &join_lbl,
                        &mut phi_in,
                    );
                }
                let _ = writeln!(self.body, "{join_lbl}:");
                if void {
                    return (String::new(), "void".into());
                }
                let res = self.t();
                let incoming: Vec<String> = phi_in
                    .iter()
                    .map(|(val, lbl)| format!("[ {val}, %{lbl} ]"))
                    .collect();
                self.line_fmt(format_args!("{res} = phi {ret_ll} {}", incoming.join(", ")));
                (res, ret_ll.into())
            }
            BoundDispatchPlan::DenseTable {
                min_lid,
                entries,
                has_null,
                has_desc,
                has_fn_plain,
                desc_entries,
                fn_entries,
                unknown_entry,
            } => {
                let has_slow_entries = !desc_entries.is_empty()
                    || (self.closure_inline_lid.is_some()
                        && (!fn_entries.is_empty()
                            || (unknown_entry.is_some()
                                && self.unknown_slot_tag(crate::ty::SumSlot::Desc).is_some())));
                self.bound_disp_tables.insert((view, slot));
                let n = entries.len();
                let inv = self.invoke.take();
                self.tmp += 1;
                let bid = self.tmp;
                let join_lbl = format!("bd{bid}_join");
                let desc_lbl = format!("bd{bid}_desc");
                let plain_lbl = format!("bd{bid}_plain");
                let load_lbl = format!("bd{bid}_load");
                let pcall_lbl = format!("bd{bid}_pcall");
                let null_lbl = format!("bd{bid}_null");
                let mut phi_in: Vec<(String, String)> = Vec::new();

                let kp = self.t();
                self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {w}, i64 -4"));
                let k = self.t();
                self.line_fmt(format_args!("{k} = load i32, ptr {kp}"));
                if has_desc {
                    let ktag = self.t();
                    self.line_fmt(format_args!("{ktag} = and i32 {k}, 255"));
                    let isp = self.t();
                    self.line_fmt(format_args!("{isp} = icmp eq i32 {ktag}, {TS_OBJ_PLAIN}"));
                    self.line_fmt(format_args!(
                        "br i1 {isp}, label %{plain_lbl}, label %{desc_lbl}, !prof !{MD_WARM}"
                    ));
                    let _ = writeln!(self.body, "{plain_lbl}:");
                }
                let sh = self.t();
                self.line_fmt(format_args!("{sh} = lshr i32 {k}, 8"));
                let lid = self.t();
                self.line_fmt(format_args!("{lid} = and i32 {sh}, 524287"));
                let off = if min_lid == 0 {
                    lid
                } else {
                    let d = self.t();
                    self.line_fmt(format_args!("{d} = sub i32 {lid}, {min_lid}"));
                    d
                };
                let inb = self.t();
                self.line_fmt(format_args!("{inb} = icmp ult i32 {off}, {n}"));
                let miss_target = if has_fn_plain {
                    &desc_lbl
                } else if void {
                    &join_lbl
                } else {
                    &null_lbl
                };
                self.line_fmt(format_args!(
                    "br i1 {inb}, label %{load_lbl}, label %{miss_target}, !prof !{MD_WARM}"
                ));
                let _ = writeln!(self.body, "{load_lbl}:");
                let idx = self.t();
                self.line_fmt(format_args!("{idx} = zext i32 {off} to i64"));
                let slotp = self.t();
                self.line_fmt(format_args!(
                    "{slotp} = getelementptr inbounds [{n} x ptr], ptr @vt.disp.{view}.{slot}.tbl, i64 0, i64 {idx}"
                ));
                let pfn = self.t();
                self.line_fmt(format_args!("{pfn} = load ptr, ptr {slotp}"));
                if has_null {
                    let pnn = self.t();
                    self.line_fmt(format_args!("{pnn} = icmp ne ptr {pfn}, null"));
                    self.line_fmt(format_args!(
                        "br i1 {pnn}, label %{pcall_lbl}, label %{miss_target}"
                    ));
                    let _ = writeln!(self.body, "{pcall_lbl}:");
                    self.emit_bound_invoke_arm(
                        &pfn,
                        &plain_args,
                        ret_ll,
                        &inv,
                        &pcall_lbl,
                        format!("bd{bid}_pok"),
                        &join_lbl,
                        &mut phi_in,
                    );
                } else {
                    self.emit_bound_invoke_arm(
                        &pfn,
                        &plain_args,
                        ret_ll,
                        &inv,
                        &load_lbl,
                        format!("bd{bid}_pok"),
                        &join_lbl,
                        &mut phi_in,
                    );
                }
                if !void && !has_fn_plain {
                    let _ = writeln!(self.body, "{null_lbl}:");
                    self.line_fmt(format_args!("br label %{join_lbl}"));
                    phi_in.push((default_val.clone(), null_lbl));
                }
                if has_desc {
                    self.emit_bound_desc_block(
                        bid,
                        view,
                        slot,
                        &plain_args,
                        &param_lls,
                        ret_ll,
                        &default_val,
                        has_slow_entries,
                        &inv,
                        &desc_lbl,
                        &join_lbl,
                        &mut phi_in,
                    );
                }
                let _ = writeln!(self.body, "{join_lbl}:");
                if void {
                    return (String::new(), "void".into());
                }
                let res = self.t();
                let incoming: Vec<String> = phi_in
                    .iter()
                    .map(|(val, lbl)| format!("[ {val}, %{lbl} ]"))
                    .collect();
                self.line_fmt(format_args!("{res} = phi {ret_ll} {}", incoming.join(", ")));
                (res, ret_ll.into())
            }
            BoundDispatchPlan::SparseSwitch {
                has_desc,
                has_fn_plain,
                desc_entries,
                fn_entries,
                unknown_entry,
                ..
            } => {
                let has_slow_entries = !desc_entries.is_empty()
                    || (self.closure_inline_lid.is_some()
                        && (!fn_entries.is_empty()
                            || (unknown_entry.is_some()
                                && self.unknown_slot_tag(crate::ty::SumSlot::Desc).is_some())));
                self.bound_lookup_fns.insert((view, slot));
                let inv = self.invoke.take();
                self.tmp += 1;
                let bid = self.tmp;
                let join_lbl = format!("bd{bid}_join");
                let desc_lbl = format!("bd{bid}_desc");
                let plain_lbl = format!("bd{bid}_plain");
                let pcall_lbl = format!("bd{bid}_pcall");
                let null_lbl = format!("bd{bid}_null");
                let mut phi_in: Vec<(String, String)> = Vec::new();

                let kp = self.t();
                self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {w}, i64 -4"));
                let k = self.t();
                self.line_fmt(format_args!("{k} = load i32, ptr {kp}"));
                if has_desc {
                    let ktag = self.t();
                    self.line_fmt(format_args!("{ktag} = and i32 {k}, 255"));
                    let isp = self.t();
                    self.line_fmt(format_args!("{isp} = icmp eq i32 {ktag}, {TS_OBJ_PLAIN}"));
                    self.line_fmt(format_args!(
                        "br i1 {isp}, label %{plain_lbl}, label %{desc_lbl}, !prof !{MD_WARM}"
                    ));
                    let _ = writeln!(self.body, "{plain_lbl}:");
                }
                let sh = self.t();
                self.line_fmt(format_args!("{sh} = lshr i32 {k}, 8"));
                let lid = self.t();
                self.line_fmt(format_args!("{lid} = and i32 {sh}, 524287"));
                let pfn = self.t();
                self.line_fmt(format_args!(
                    "{pfn} = call ptr @ts.bound.lookup.{view}.{slot}(i32 {lid})"
                ));
                let pnn = self.t();
                self.line_fmt(format_args!("{pnn} = icmp ne ptr {pfn}, null"));
                let miss_target = if has_fn_plain {
                    &desc_lbl
                } else if void {
                    &join_lbl
                } else {
                    &null_lbl
                };
                self.line_fmt(format_args!(
                    "br i1 {pnn}, label %{pcall_lbl}, label %{miss_target}, !prof !{MD_WARM}"
                ));
                let _ = writeln!(self.body, "{pcall_lbl}:");
                self.emit_bound_invoke_arm(
                    &pfn,
                    &plain_args,
                    ret_ll,
                    &inv,
                    &pcall_lbl,
                    format!("bd{bid}_pok"),
                    &join_lbl,
                    &mut phi_in,
                );
                if !void && !has_fn_plain {
                    let _ = writeln!(self.body, "{null_lbl}:");
                    self.line_fmt(format_args!("br label %{join_lbl}"));
                    phi_in.push((default_val.clone(), null_lbl));
                }
                if has_desc {
                    self.emit_bound_desc_block(
                        bid,
                        view,
                        slot,
                        &plain_args,
                        &param_lls,
                        ret_ll,
                        &default_val,
                        has_slow_entries,
                        &inv,
                        &desc_lbl,
                        &join_lbl,
                        &mut phi_in,
                    );
                }
                let _ = writeln!(self.body, "{join_lbl}:");
                if void {
                    return (String::new(), "void".into());
                }
                let res = self.t();
                let incoming: Vec<String> = phi_in
                    .iter()
                    .map(|(val, lbl)| format!("[ {val}, %{lbl} ]"))
                    .collect();
                self.line_fmt(format_args!("{res} = phi {ret_ll} {}", incoming.join(", ")));
                (res, ret_ll.into())
            }
        }
    }

    fn call(
        &mut self,
        b: &Body,
        func: &Callee,
        args: &[Operand],
        want: Option<(Ty, Repr)>,
    ) -> (String, String) {
        match func {
            Callee::Runtime(name) => {
                // The one substitution the emitter makes: a handler written
                // out at a `throw` knows what was thrown, so it is handed the
                // value and its operations rather than reading back the pair
                // it just stored. `ts_exc_unknown_of` is the same walk with
                // both passed in, and its switch folds because the operations
                // are a constant here.
                if let (Some((v, ops)), "ts_current_exc_unknown") = (&self.exc_known, *name) {
                    let (v, ops) = (v.clone(), ops.clone());
                    self.rt_used("ts_exc_unknown_of");
                    let t = self.t();
                    self.call_line(
                        &format!("{t} = "),
                        &format!("ptr @ts_exc_unknown_of(ptr {v}, ptr {ops})"),
                    );
                    return (t, "ptr".into());
                }
                if *name == "ts_str_char_code_at" && args.len() == 2 {
                    let (s, s_ll) = self.operand(b, &args[0]);
                    let s = self.coerce(&s, &s_ll, "ptr");
                    let (i, i_ll) = self.operand(b, &args[1]);
                    self.used_str_char_code_at = true;
                    let t = self.t();
                    let (callee, arg) = if i_ll == "i64" {
                        ("@ts.str.char_code_at.i", format!("i64 {i}"))
                    } else {
                        let d = self.coerce(&i, &i_ll, "double");
                        ("@ts.str.char_code_at", format!("double {d}"))
                    };
                    self.call_line(
                        &format!("{t} = "),
                        &format!("double {callee}(ptr {s}, {arg})"),
                    );
                    return (t, "double".into());
                }
                if args.len() == 1
                    && self.invoke.is_none()
                    && let Some((view, is_opt, has_null)) = operand_iface_ty(b, &args[0])
                {
                    if *name == "ts_iface_identity" && self.view_is_plain_only(view) {
                        let (w, w_ll) = self.operand(b, &args[0]);
                        let w = self.coerce(&w, &w_ll, "ptr");
                        return (w, "ptr".into());
                    }
                    if self.view_has_no_desc(view) {
                        if *name == "ts_iface_is_wrapped" {
                            if want.as_ref().is_some_and(|(t, _)| *t == Ty::Bool) {
                                return ("false".into(), "i1".into());
                            }
                            return ("0".into(), "i32".into());
                        }
                        if *name == "ts_iface_value"
                            && !self.rc_check
                            && let Some(desc_tag) = self.unknown_slot_tag(crate::ty::SumSlot::Desc)
                        {
                            let _ = (is_opt, has_null);
                            let (w, w_ll) = self.operand(b, &args[0]);
                            let w = self.coerce(&w, &w_ll, "ptr");
                            self.rt_used("ts_obj_dup");
                            let id = self.label_id();
                            let (ent_lbl, tag_lbl, done_lbl) = (
                                format!("ifv{id}.ent"),
                                format!("ifv{id}.tag"),
                                format!("ifv{id}.dn"),
                            );
                            self.line_fmt(format_args!("br label %{ent_lbl}"));
                            let _ = writeln!(self.body, "{ent_lbl}:");
                            let is_null = self.t();
                            let is_js_null = self.t();
                            let skip = self.t();
                            self.line_fmt(format_args!("{is_null} = icmp eq ptr {w}, null"));
                            self.line_fmt(format_args!("{is_js_null} = icmp eq ptr {w}, {NULL_VALUE}"));
                            self.line_fmt(format_args!("{skip} = or i1 {is_null}, {is_js_null}"));
                            self.line_fmt(format_args!(
                                "br i1 {skip}, label %{done_lbl}, label %{tag_lbl}, !prof !{MD_COLD}"
                            ));
                            let _ = writeln!(self.body, "{tag_lbl}:");
                            self.line_fmt(format_args!("call void @ts_obj_dup(ptr {w})"));
                            let u = self.t();
                            let t = self.t();
                            let r = self.t();
                            self.line_fmt(format_args!("{u} = ptrtoint ptr {w} to i64"));
                            self.line_fmt(format_args!("{t} = or i64 {u}, {desc_tag}"));
                            self.line_fmt(format_args!("{r} = inttoptr i64 {t} to ptr"));
                            self.line_fmt(format_args!("br label %{done_lbl}"));
                            let _ = writeln!(self.body, "{done_lbl}:");
                            let out = self.t();
                            self.line_fmt(format_args!(
                                "{out} = phi ptr [ {w}, %{ent_lbl} ], [ {r}, %{tag_lbl} ]"
                            ));
                            return (out, "ptr".into());
                        }
                    }
                }
                if *name == "ts_iface_value"
                    && args.len() == 1
                    && !self.rc_check
                    && !self.compact_rc
                    && let Some(desc_tag) = self.unknown_slot_tag(crate::ty::SumSlot::Desc)
                {
                    let (w, w_ll) = self.operand(b, &args[0]);
                    let w = self.coerce(&w, &w_ll, "ptr");
                    let inv = self.invoke.take();
                    self.rt_used("ts_obj_dup");
                    self.rt_used("ts_iface_value");
                    let id = self.label_id();
                    let (ent_lbl, chk_lbl, plain_lbl, slow_lbl, done_lbl) = (
                        format!("ifv{id}.ent"),
                        format!("ifv{id}.chk"),
                        format!("ifv{id}.pln"),
                        format!("ifv{id}.slw"),
                        format!("ifv{id}.dn"),
                    );
                    self.line_fmt(format_args!("br label %{ent_lbl}"));
                    let _ = writeln!(self.body, "{ent_lbl}:");
                    let is_null = self.t();
                    let is_js_null = self.t();
                    let skip = self.t();
                    self.line_fmt(format_args!("{is_null} = icmp eq ptr {w}, null"));
                    self.line_fmt(format_args!("{is_js_null} = icmp eq ptr {w}, {NULL_VALUE}"));
                    self.line_fmt(format_args!("{skip} = or i1 {is_null}, {is_js_null}"));
                    self.line_fmt(format_args!(
                        "br i1 {skip}, label %{done_lbl}, label %{chk_lbl}, !prof !{MD_COLD}"
                    ));
                    let _ = writeln!(self.body, "{chk_lbl}:");
                    let kp = self.t();
                    let k = self.t();
                    let ktag = self.t();
                    let is_plain = self.t();
                    self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {w}, i64 -4"));
                    self.line_fmt(format_args!("{k} = load i32, ptr {kp}"));
                    self.line_fmt(format_args!("{ktag} = and i32 {k}, 255"));
                    self.line_fmt(format_args!("{is_plain} = icmp eq i32 {ktag}, {TS_OBJ_PLAIN}"));
                    self.line_fmt(format_args!(
                        "br i1 {is_plain}, label %{plain_lbl}, label %{slow_lbl}, !prof !{MD_WARM}"
                    ));
                    let _ = writeln!(self.body, "{plain_lbl}:");
                    self.line_fmt(format_args!("call void @ts_obj_dup(ptr {w})"));
                    let u = self.t();
                    let t = self.t();
                    let r = self.t();
                    self.line_fmt(format_args!("{u} = ptrtoint ptr {w} to i64"));
                    self.line_fmt(format_args!("{t} = or i64 {u}, {desc_tag}"));
                    self.line_fmt(format_args!("{r} = inttoptr i64 {t} to ptr"));
                    self.line_fmt(format_args!("br label %{done_lbl}"));
                    let _ = writeln!(self.body, "{slow_lbl}:");
                    let sr = self.t();
                    let slow_pred = match inv {
                        None => {
                            self.line_fmt(format_args!("{sr} = call ptr @ts_iface_value(ptr {w})"));
                            self.line_fmt(format_args!("br label %{done_lbl}"));
                            slow_lbl
                        }
                        Some((cont, pad)) => {
                            self.line_fmt(format_args!(
                                "{sr} = invoke ptr @ts_iface_value(ptr {w}) to label %{cont} unwind label %{pad}"
                            ));
                            let _ = writeln!(self.body, "{cont}:");
                            self.line_fmt(format_args!("br label %{done_lbl}"));
                            cont
                        }
                    };
                    let _ = writeln!(self.body, "{done_lbl}:");
                    let out = self.t();
                    self.line_fmt(format_args!(
                        "{out} = phi ptr [ {w}, %{ent_lbl} ], [ {r}, %{plain_lbl} ], [ {sr}, %{slow_pred} ]"
                    ));
                    return (out, "ptr".into());
                }
                if *name == "ts_fn_has_properties" && args.len() == 1 && self.invoke.is_none() {
                    let (fn_ptr, fn_ll) = self.operand(b, &args[0]);
                    let fn_ptr = self.coerce(&fn_ptr, &fn_ll, "ptr");
                    let id = self.label_id();
                    let (ent_lbl, chk_lbl, done_lbl) = (
                        format!("fhp{id}.ent"),
                        format!("fhp{id}.chk"),
                        format!("fhp{id}.dn"),
                    );
                    self.line_fmt(format_args!("br label %{ent_lbl}"));
                    let _ = writeln!(self.body, "{ent_lbl}:");
                    let is_null = self.t();
                    let is_js_null = self.t();
                    let is_bad = self.t();
                    self.line_fmt(format_args!("{is_null} = icmp eq ptr {fn_ptr}, null"));
                    self.line_fmt(format_args!(
                        "{is_js_null} = icmp eq ptr {fn_ptr}, {NULL_VALUE}"
                    ));
                    self.line_fmt(format_args!("{is_bad} = or i1 {is_null}, {is_js_null}"));
                    self.line_fmt(format_args!(
                        "br i1 {is_bad}, label %{done_lbl}, label %{chk_lbl}, !prof !{MD_COLD}"
                    ));
                    let _ = writeln!(self.body, "{chk_lbl}:");
                    let idp = self.t();
                    let ident = self.t();
                    let has_id = self.t();
                    let target = self.t();
                    let prp = self.t();
                    let props = self.t();
                    let has_props = self.t();
                    self.line_fmt(format_args!(
                        "{idp} = getelementptr inbounds %TsClosure, ptr {fn_ptr}, i32 0, i32 3"
                    ));
                    self.line_fmt(format_args!("{ident} = load ptr, ptr {idp}"));
                    self.line_fmt(format_args!("{has_id} = icmp ne ptr {ident}, null"));
                    self.line_fmt(format_args!(
                        "{target} = select i1 {has_id}, ptr {ident}, ptr {fn_ptr}"
                    ));
                    self.line_fmt(format_args!(
                        "{prp} = getelementptr inbounds %TsClosure, ptr {target}, i32 0, i32 4"
                    ));
                    self.line_fmt(format_args!("{props} = load ptr, ptr {prp}"));
                    self.line_fmt(format_args!("{has_props} = icmp ne ptr {props}, null"));
                    self.line_fmt(format_args!("br label %{done_lbl}"));
                    let _ = writeln!(self.body, "{done_lbl}:");
                    let res = self.t();
                    self.line_fmt(format_args!(
                        "{res} = phi i1 [ false, %{ent_lbl} ], [ {has_props}, %{chk_lbl} ]"
                    ));
                    if want.as_ref().is_some_and(|(t, _)| *t == Ty::Bool) {
                        return (res, "i1".into());
                    }
                    let zext = self.t();
                    self.line_fmt(format_args!("{zext} = zext i1 {res} to i32"));
                    return (zext, "i32".into());
                }
                if *name == "ts_iter_next_slot" && args.len() == 1 {
                    let (it, it_ll) = self.operand(b, &args[0]);
                    let it = self.coerce(&it, &it_ll, "ptr");
                    self.used_iter_next_slot = true;
                    self.rt_used("ts_iter_next_slot");
                    let t = self.t();
                    self.call_line(
                        &format!("{t} = "),
                        &format!("ptr @ts.iter.next.slot(ptr {it})"),
                    );
                    return (t, "ptr".into());
                }
                if *name == "ts_array_ensure" && args.len() == 2 && self.invoke.is_none() {
                    let (a, a_ll) = self.operand(b, &args[0]);
                    let a = self.coerce(&a, &a_ll, "ptr");
                    let (idx, i_ll) = self.operand(b, &args[1]);
                    let idx = self.coerce(&idx, &i_ll, "i64");
                    let (zero_ll, zero_val, want_es, elem_tag) = if let Some(base) = args[0].local()
                        && matches!(b.locals[base as usize].ty.inner(), Ty::Array(_))
                    {
                        let sll = self.elem_store_ll(b, base);
                        let tag = self.elem_tbaa(b, base);
                        match sll {
                            "ptr" => ("ptr", "null", self.a.target.ptr_bytes, tag),
                            "double" => ("double", "0.0", 8u64, tag),
                            "i64" => ("i64", "0", 8u64, tag),
                            "i1" => ("i8", "0", 1u64, String::new()),
                            _ => ("i64", "0", 8u64, String::new()),
                        }
                    } else {
                        ("i64", "0", 8u64, String::new())
                    };
                    let hdr_tag = self.tbaa("ts.array.header");
                    let id = self.label_id();
                    let (fast_lbl, slow_lbl, done_lbl) = (
                        format!("aef{id}"),
                        format!("aes{id}"),
                        format!("aed{id}"),
                    );
                    let lenp = self.t();
                    let len = self.t();
                    let at_end = self.t();
                    let capp = self.t();
                    let cap = self.t();
                    let has_cap = self.t();
                    let esp = self.t();
                    let es = self.t();
                    let es_ok = self.t();
                    let g1 = self.t();
                    let fast = self.t();
                    self.line_fmt(format_args!("{lenp} = getelementptr inbounds %TsArray, ptr {a}, i32 0, i32 2"));
                    self.line_fmt(format_args!("{len} = load i64, ptr {lenp}{hdr_tag}"));
                    self.line_fmt(format_args!("{at_end} = icmp eq i64 {idx}, {len}"));
                    self.line_fmt(format_args!("{capp} = getelementptr inbounds %TsArray, ptr {a}, i32 0, i32 3"));
                    self.line_fmt(format_args!("{cap} = load i64, ptr {capp}{hdr_tag}"));
                    self.line_fmt(format_args!("{has_cap} = icmp slt i64 {len}, {cap}"));
                    self.line_fmt(format_args!("{esp} = getelementptr inbounds %TsArray, ptr {a}, i32 0, i32 4"));
                    self.line_fmt(format_args!("{es} = load i64, ptr {esp}{hdr_tag}"));
                    self.line_fmt(format_args!("{es_ok} = icmp eq i64 {es}, {want_es}"));
                    self.line_fmt(format_args!("{g1} = and i1 {at_end}, {has_cap}"));
                    self.line_fmt(format_args!("{fast} = and i1 {g1}, {es_ok}"));
                    self.line_fmt(format_args!(
                        "br i1 {fast}, label %{fast_lbl}, label %{slow_lbl}, !prof !{MD_WARM}"
                    ));
                    let _ = writeln!(self.body, "{fast_lbl}:");
                    let datap = self.t();
                    let data = self.t();
                    let ep = self.t();
                    let nlen = self.t();
                    self.line_fmt(format_args!("{datap} = getelementptr inbounds %TsArray, ptr {a}, i32 0, i32 5"));
                    self.line_fmt(format_args!(
                        "{data} = load ptr, ptr {datap}{hdr_tag}, !nonnull !{MD_EMPTY}"
                    ));
                    self.line_fmt(format_args!(
                        "{ep} = getelementptr inbounds {zero_ll}, ptr {data}, i64 {idx}"
                    ));
                    self.line_fmt(format_args!("store {zero_ll} {zero_val}, ptr {ep}{elem_tag}"));
                    self.line_fmt(format_args!("{nlen} = add i64 {len}, 1"));
                    self.line_fmt(format_args!("store i64 {nlen}, ptr {lenp}{hdr_tag}"));
                    self.line_fmt(format_args!("br label %{done_lbl}"));
                    let _ = writeln!(self.body, "{slow_lbl}:");
                    self.rt_used("ts_array_ensure");
                    let sdata = self.t();
                    self.line_fmt(format_args!(
                        "{sdata} = call ptr @ts_array_ensure(ptr {a}, i64 {idx})"
                    ));
                    self.line_fmt(format_args!("br label %{done_lbl}"));
                    let _ = writeln!(self.body, "{done_lbl}:");
                    let out = self.t();
                    self.line_fmt(format_args!(
                        "{out} = phi ptr [ {data}, %{fast_lbl} ], [ {sdata}, %{slow_lbl} ]"
                    ));
                    return (out, "ptr".into());
                }
                if !self.rc_check && self.a.tagged_slots(&Ty::Unknown).is_some() {
                    if matches!(*name, "ts_array_unknown_at" | "ts_array_view_get") && args.len() == 2 {
                        let (a, a_ll) = self.operand(b, &args[0]);
                        let a = self.coerce(&a, &a_ll, "ptr");
                        let (i, i_ll) = self.operand(b, &args[1]);
                        let i = self.coerce(&i, &i_ll, "i64");
                        let _ = self.elem_ops_symbol(&Ty::Unknown);
                        let callee = if *name == "ts_array_unknown_at" {
                            self.used_arr_unk_at = true;
                            self.rt_used("ts_array_unknown_at");
                            "@ts.arr.unk.at"
                        } else {
                            self.used_arr_view_get = true;
                            self.rt_used("ts_array_view_get");
                            "@ts.arr.view.get"
                        };
                        let t = self.t();
                        self.call_line(
                            &format!("{t} = "),
                            &format!("ptr {callee}(ptr {a}, i64 {i})"),
                        );
                        return (t, "ptr".into());
                    }
                    if matches!(*name, "ts_array_store_unknown" | "ts_array_view_set") && args.len() == 3 {
                        let (a, a_ll) = self.operand(b, &args[0]);
                        let a = self.coerce(&a, &a_ll, "ptr");
                        let (i, i_ll) = self.operand(b, &args[1]);
                        let i = self.coerce(&i, &i_ll, "i64");
                        let (v, v_ll) = self.operand(b, &args[2]);
                        let v = self.coerce(&v, &v_ll, "ptr");
                        let _ = self.elem_ops_symbol(&Ty::Unknown);
                        let callee = if *name == "ts_array_store_unknown" {
                            self.used_arr_unk_store = true;
                            self.rt_used("ts_array_store_unknown");
                            "@ts.arr.unk.store"
                        } else {
                            self.used_arr_view_set = true;
                            self.rt_used("ts_array_view_set");
                            "@ts.arr.view.set"
                        };
                        self.call_line("", &format!("void {callee}(ptr {a}, i64 {i}, ptr {v})"));
                        return (String::new(), "void".into());
                    }
                    if *name == "ts_array_push_unknown" && args.len() == 2 {
                        let (a, a_ll) = self.operand(b, &args[0]);
                        let a = self.coerce(&a, &a_ll, "ptr");
                        let (v, v_ll) = self.operand(b, &args[1]);
                        let v = self.coerce(&v, &v_ll, "ptr");
                        let _ = self.elem_ops_symbol(&Ty::Unknown);
                        let is_plain = matches!(
                            &args[0],
                            Operand::Copy(Place::Local(id)) | Operand::Move(Place::Local(id))
                                if self.plain_unk_arrays.contains(id)
                        );
                        self.rt_used("ts_array_push_unknown");
                        let callee = if is_plain {
                            self.used_arr_unk_push_plain = true;
                            "@ts.arr.unk.push.plain"
                        } else {
                            self.used_arr_unk_push = true;
                            "@ts.arr.unk.push"
                        };
                        self.call_line("", &format!("void {callee}(ptr {a}, ptr {v})"));
                        return (String::new(), "void".into());
                    }
                    if *name == "ts_array_unknown_next" && args.len() == 3 {
                        let (a, a_ll) = self.operand(b, &args[0]);
                        let a = self.coerce(&a, &a_ll, "ptr");
                        let (i, i_ll) = self.operand(b, &args[1]);
                        let i = self.coerce(&i, &i_ll, "i64");
                        let (out, out_ll) = self.operand(b, &args[2]);
                        let out = self.coerce(&out, &out_ll, "ptr");
                        let _ = self.elem_ops_symbol(&Ty::Unknown);
                        self.used_arr_unk_next = true;
                        self.rt_used("ts_array_unknown_next");
                        let t = self.t();
                        self.call_line(
                            &format!("{t} = "),
                            &format!("i64 @ts.arr.unk.next(ptr {a}, i64 {i}, ptr {out})"),
                        );
                        return (t, "i64".into());
                    }
                }
                let Some(mut sig) = rt::find(name) else {
                    panic!("internal: no runtime helper named `{name}`")
                };
                let mut parts = Vec::new();
                // A value the region its destination names is to hold comes
                // from the helper's twin that builds it there.
                let mut closed = None;
                if let Some(twin) = sig.own.region
                    && let Some(region) = self.into_region.take()
                {
                    sig = rt::find(twin).unwrap_or_else(|| panic!("internal: no runtime helper named `{twin}`"));
                    parts.push(format!("ptr {region}"));
                    // A twin taking one more than the region and the
                    // arguments takes whether what it makes holds only
                    // members, which leaves it nothing to finalise.
                    if sig.params.len() == args.len() + 2 {
                        closed = Some(self.region_closed);
                    }
                }
                let skip = parts.len();
                self.rt_used(sig.name);
                for (i, a) in args.iter().enumerate() {
                    let i = i + skip;
                    let (v, ll) = self.operand(b, a);
                    let want_ll = sig.params.get(i).copied().unwrap_or(ll.as_str());
                    let v = self.coerce(&v, &ll, want_ll);
                    parts.push(format!("{want_ll} {v}"));
                }
                if let Some(closed) = closed {
                    parts.push(format!("i32 {}", i32::from(closed)));
                }
                if sig.ret == "void" {
                    self.call_line("", &format!("void @{}({})", sig.name, parts.join(", ")));
                    return (String::new(), "void".into());
                }
                let t = self.t();
                self.call_line(
                    &format!("{t} = "),
                    &format!("{} @{}({})", sig.ret, sig.name, parts.join(", ")),
                );
                // The runtime speaks i32 for booleans; the compiler speaks i1.
                if sig.ret == "i32" && want.as_ref().is_some_and(|(t, _)| *t == Ty::Bool) {
                    let c = self.t();
                    self.line_fmt(format_args!("{c} = icmp ne i32 {t}, 0"));
                    return (c, "i1".into());
                }
                (t, sig.ret.into())
            }
            Callee::Static(name) => {
                let ret_ll = self.result_ll(&want);
                let ret_ll = ret_ll.as_str();
                let mut parts = Vec::new();
                for a in args {
                    let (v, ll) = self.operand(b, a);
                    parts.push(format!("{ll} {v}"));
                }
                let sym = name.trim_start_matches('@');
                if let Some(rest) = sym.strip_prefix("ts.rec.match.")
                    && let Ok(n) = rest.parse::<usize>()
                    && (1..=4).contains(&n)
                {
                    self.used_rec_match[n - 1] = true;
                }
                if ret_ll == "void" {
                    self.call_line("", &format!("void @{sym}({})", parts.join(", ")));
                    return (String::new(), "void".into());
                }
                let t = self.t();
                self.call_line(&format!("{t} = "), &format!("{ret_ll} @{sym}({})", parts.join(", ")));
                (t, ret_ll.into())
            }
            Callee::Virtual { recv, class, slot } => {
                let (obj, _) = self.operand(b, recv);
                let obj = self.block_of(&obj, &FieldOwner::Class(class.clone()));
                let vp = self.t();
                self.line_fmt(format_args!(
                    "{vp} = getelementptr inbounds %C.{class}, ptr {obj}, i32 0, i32 0"
                ));
                let vt = self.t();
                self.line_fmt(format_args!("{vt} = load ptr, ptr {vp}"));
                let ep = self.t();
                self.line_fmt(format_args!("{ep} = getelementptr inbounds ptr, ptr {vt}, i64 {slot}"));
                let f = self.t();
                self.line_fmt(format_args!("{f} = load ptr, ptr {ep}"));
                let ret_ll = self.result_ll(&want);
                let ret_ll = ret_ll.as_str();
                let mut parts = Vec::new();
                for a in args {
                    let (v, ll) = self.operand(b, a);
                    parts.push(format!("{ll} {v}"));
                }
                // Every implementation this call could reach is known, so a
                // small set of them is a compare and a direct call rather than
                // a jump the optimiser cannot follow. What that buys is not
                // the branch, which the indirect call predicts just as well;
                // it is that a direct callee inlines, and the two-instruction
                // method bodies this is usually dispatching to disappear.
                //
                // The last arm needs no test. Nothing can add an
                // implementation after the compile, so if it is none of the
                // others it is that one.
                if let Some(names) = self.speculable(class, *slot) {
                    if names.len() == 1 {
                        let sym = names[0].trim_start_matches('@');
                        if ret_ll == "void" {
                            self.call_line("", &format!("void @{sym}({})", parts.join(", ")));
                            return (String::new(), "void".into());
                        }
                        let t = self.t();
                        self.call_line(&format!("{t} = "), &format!("{ret_ll} @{sym}({})", parts.join(", ")));
                        return (t, ret_ll.into());
                    }
                    return self.speculate(&f, &names, &parts, ret_ll);
                }
                if ret_ll == "void" {
                    self.call_line("", &format!("void {f}({})", parts.join(", ")));
                    return (String::new(), "void".into());
                }
                let t = self.t();
                self.call_line(&format!("{t} = "), &format!("{ret_ll} {f}({})", parts.join(", ")));
                (t, ret_ll.into())
            }
            // A method reached through a witness. Zero-wrapper plain receivers
            // dispatch directly via 4-tier `BoundDispatchPlan`; non-plain
            // `TS_OBJ_DESC` receivers dispatch via cold `@ts.iface.desc.*`.
            Callee::Bound { witness, view, slot } => {
                self.emit_bound_call(b, witness, *view, *slot, args, &want)
            }
            // A C function through the address `dlsym` answered.
            //
            // This is `node:ffi`'s whole argument in fifteen lines: the
            // signature was read while compiling, so what is written here is
            // one `call` with the C types on it and the caller's values
            // converted into them by the same `coerce` every other call uses.
            // There is no cif, no trampoline and no per-argument shim, and the
            // instruction is the one the C would have written.
            Callee::Native(sig) => {
                self.emit_native_call(b, sig, args)
            }
            Callee::Foreign { ptr, sig } => {
                let (f, _) = self.operand(b, ptr);
                let mut parts = Vec::new();
                for (a, ct) in args.iter().zip(&sig.params) {
                    let (v, ll) = self.operand(b, a);
                    let v = self.coerce(&v, &ll, ct.llvm());
                    parts.push(format!("{} {v}", ct.llvm()));
                }
                let ret_ll = sig.ret.llvm();
                if ret_ll == "void" {
                    self.call_line("", &format!("void {f}({})", parts.join(", ")));
                    return (String::new(), "void".into());
                }
                let t = self.t();
                self.call_line(&format!("{t} = "), &format!("{ret_ll} {f}({})", parts.join(", ")));
                (t, ret_ll.into())
            }
            Callee::Intrinsic(name, ret) => {
                // One instruction, and it cannot throw, so the builder never
                // gives it an edge. An edge left set here would be picked up
                // by whatever call came next, in whatever block that was.
                assert!(self.invoke.is_none(), "an intrinsic was given an unwind edge");
                // Each takes its operands in the type it answers: the float
                // ones doubles, `smin` and `smax` integers.
                let mut parts = Vec::new();
                for a in args {
                    let (v, ll) = self.operand(b, a);
                    let v = self.coerce(&v, &ll, ret);
                    parts.push(format!("{ret} {v}"));
                }
                self.intrinsics.insert(format!("declare {ret} @{name}({})",
                    vec![*ret; parts.len()].join(", ")));
                let t = self.t();
                self.line_fmt(format_args!("{t} = call {ret} @{name}({})", parts.join(", ")));
                (t, (*ret).into())
            }
            Callee::Closure(_) | Callee::Lambda { .. } => {
                let (f, known) = match func {
                    Callee::Closure(f) => (f, None),
                    Callee::Lambda { func, closure } => (closure, Some(func)),
                    _ => unreachable!(),
                };
                let (clo, _) = self.operand(b, f);
                let code = match known {
                    Some(name) => format!("@{}", name.trim_start_matches('@')),
                    None => {
                        let c = self.t();
                        let ctag = self.field_tbaa(&FieldOwner::Closure, 0);
                        self.line_fmt(format_args!(
                            "{c} = load ptr, ptr {clo}{ctag}, !invariant.load !{MD_EMPTY}"
                        ));
                        c
                    }
                };
                let pe = self.t();
                self.line_fmt(format_args!(
                    "{pe} = getelementptr inbounds %TsClosure, ptr {clo}, i32 0, i32 1"
                ));
                let env = self.t();
                let etag = self.field_tbaa(&FieldOwner::Closure, 1);
                self.line_fmt(format_args!(
                    "{env} = load ptr, ptr {pe}{etag}, !invariant.load !{MD_EMPTY}"
                ));
                let mut parts = vec![format!("ptr {env}")];
                let last = args.len().saturating_sub(1);
                for (i, a) in args.iter().enumerate() {
                    let (v, ll) = self.operand(b, a);
                    // A closure's ABI passes every number as a double, so a
                    // caller holding one as an integer widens at the boundary.
                    // Except the last, which is the count the caller wrote and
                    // is an `i64` on both sides: widening it handed the entry
                    // a double where it declared an integer, and every default
                    // behind a closure read a count it never saw.
                    let want = if i == last {
                        "i64"
                    } else if ll == "i64" {
                        "double"
                    } else {
                        &ll
                    };
                    let v = self.coerce(&v, &ll, want);
                    parts.push(format!("{want} {v}"));
                }
                let ret_ll = want
                    .as_ref()
                    .map(|(t, _)| if t.is_num() { "double" } else { t.ll_ret() })
                    .unwrap_or("void");
                if ret_ll == "void" {
                    self.call_line("", &format!("void {code}({})", parts.join(", ")));
                    return (String::new(), "void".into());
                }
                let t = self.t();
                self.call_line(&format!("{t} = "), &format!("{ret_ll} {code}({})", parts.join(", ")));
                (t, ret_ll.into())
            }
        }
    }

    fn widen_half(&mut self, value: &str) -> String {
        // Wasm's vector-half legalization can give __extendhfsf2 an i64
        // argument where its ABI requires i32. Decode before vectorization.
        let bits = self.t();
        self.line_fmt(format_args!("{bits} = bitcast half {value} to i16"));
        let word = self.t();
        self.line_fmt(format_args!("{word} = zext i16 {bits} to i32"));
        let sign = self.t();
        self.line_fmt(format_args!("{sign} = and i32 {word}, 32768"));
        let sign_bits = self.t();
        self.line_fmt(format_args!("{sign_bits} = shl i32 {sign}, 16"));
        let magnitude = self.t();
        self.line_fmt(format_args!("{magnitude} = and i32 {word}, 32767"));
        let shifted = self.t();
        self.line_fmt(format_args!("{shifted} = shl i32 {magnitude}, 13"));
        let normal = self.t();
        self.line_fmt(format_args!("{normal} = add i32 {shifted}, 939524096"));
        let exceptional = self.t();
        self.line_fmt(format_args!("{exceptional} = or i32 {shifted}, 2139095040"));
        let is_exceptional = self.t();
        self.line_fmt(format_args!("{is_exceptional} = icmp uge i32 {magnitude}, 31744"));
        let biased = self.t();
        self.line_fmt(format_args!("{biased} = select i1 {is_exceptional}, i32 {exceptional}, i32 {normal}"));
        let subnormal = self.t();
        self.line_fmt(format_args!("{subnormal} = icmp ult i32 {magnitude}, 1024"));
        let integer = self.t();
        self.line_fmt(format_args!("{integer} = uitofp i32 {magnitude} to float"));
        let scaled = self.t();
        self.line_fmt(format_args!("{scaled} = fmul float {integer}, 0x3E70000000000000"));
        let subnormal_bits = self.t();
        self.line_fmt(format_args!("{subnormal_bits} = bitcast float {scaled} to i32"));
        let unsigned = self.t();
        self.line_fmt(format_args!("{unsigned} = select i1 {subnormal}, i32 {subnormal_bits}, i32 {biased}"));
        let signed = self.t();
        self.line_fmt(format_args!("{signed} = or i32 {unsigned}, {sign_bits}"));
        let single = self.t();
        self.line_fmt(format_args!("{single} = bitcast i32 {signed} to float"));
        let result = self.t();
        self.line_fmt(format_args!("{result} = fpext float {single} to double"));
        result
    }

    /// Bridge the compiler's types to the runtime's. Booleans are the common
    /// case: i1 inside, i32 across the boundary.
    /// The value on its way into a payload narrower than the register holding
    /// it, which is the reverse of what a load widens and not the same
    /// instruction either.
    ///
    /// A truncation is `ToIntN` exactly, which is why every integer width is
    /// one line. `Uint8ClampedArray` is neither a truncation nor a rounding
    /// but both in an order, so it is the one width that does not appear here.
    fn narrow(&mut self, v: &str, from: &str, to: &str, p: Option<crate::ty::Prim>) -> String {
        // A `bigint` on its way into sixty-four bits is `BigInt.asIntN(64, v)`
        // by another name: the low bits, two's complement, and no refusal for
        // a value that does not fit, which is what a typed array store does at
        // every other width too.
        if p.is_some_and(|p| p.is_big()) {
            self.rt_used("ts_bigint_to_i64_wrap");
            let t = self.t();
            self.line_fmt(format_args!("{t} = call i64 @ts_bigint_to_i64_wrap(ptr {v})"));
            return t;
        }
        if p == Some(crate::ty::Prim::U8C) {
            return self.clamp_byte(v, from);
        }
        if from == to {
            return v.to_string();
        }
        let t = self.t();
        match (from, to) {
            ("i64", "i8" | "i16" | "i32") => self.line_fmt(format_args!("{t} = trunc i64 {v} to {to}")),
            ("double", "float" | "half") => {
                self.line_fmt(format_args!("{t} = fptrunc double {v} to {to}"));
            }
            // Every pair a width can present is above. A store of the wrong
            // shape reads back as garbage and nothing else would report it, so
            // this is a hole rather than a conversion to guess at.
            _ => panic!("no narrowing from {from} to {to}"),
        }
        t
    }

    /// `ToUint8Clamp`: round half to even, then clamp to 0 and 255.
    ///
    /// `llvm.rint` is the rounding because the default floating point
    /// environment rounds to nearest even, which is what the specification
    /// asks for here and is why 2.5 stores 2 while 3.5 stores 4. NaN needs no
    /// case of its own: `fcmp ogt` is false against it, so it takes the zero
    /// the low comparison already selects.
    fn clamp_byte(&mut self, v: &str, from: &str) -> String {
        let d = self.coerce(v, from, "double");
        self.intrinsics.insert("declare double @llvm.rint.f64(double)".into());
        let r = self.t();
        self.line_fmt(format_args!("{r} = call double @llvm.rint.f64(double {d})"));
        let lo = self.t();
        self.line_fmt(format_args!("{lo} = fcmp ogt double {r}, 0.0"));
        let above = self.t();
        self.line_fmt(format_args!("{above} = select i1 {lo}, double {r}, double 0.0"));
        let hi = self.t();
        self.line_fmt(format_args!("{hi} = fcmp olt double {above}, 255.0"));
        let bounded = self.t();
        self.line_fmt(format_args!("{bounded} = select i1 {hi}, double {above}, double 255.0"));
        let out = self.t();
        self.line_fmt(format_args!("{out} = fptoui double {bounded} to i8"));
        out
    }

    /// Lower a direct static C/C++ native call (`Callee::Native`), emitting
    /// `declare @sym(...)` with exact C ABI types & optimization attributes
    /// (`nounwind`, `memory(none/read)`, `willreturn`, `nocapture`, `readonly`,
    /// `zeroext`/`signext`), inline zero-copy slice extraction, and zero-copy
    /// `.rodata` string literals.
    fn emit_native_call(
        &mut self,
        b: &Body,
        sig: &crate::ty::NativeSig,
        args: &[Operand],
    ) -> (String, String) {
        use crate::ty::{NativeFlags, NativeType as N};
        let ptr_bits: u32 = if self.a.target.wasm { 32 } else { 64 };
        let usize_ll = if ptr_bits == 32 { "i32" } else { "i64" };

        // Register module-level `declare` for this symbol (dead-stripped if never emitted).
        let mut decl_params: Vec<String> = Vec::with_capacity(sig.params.len() + 2);
        for p in &sig.params {
            match p.ty {
                N::Slice(_) => {
                    let mut pspec = String::from("ptr");
                    if p.nocapture { pspec.push_str(" nocapture"); }
                    if p.readonly { pspec.push_str(" readonly"); }
                    decl_params.push(pspec);
                    decl_params.push(usize_ll.to_string());
                }
                _ => {
                    let ll = p.ty.llvm_scalar(ptr_bits);
                    let mut pspec = String::from(ll);
                    if let Some(ext) = p.ty.llvm_ext_attr() {
                        pspec.push(' ');
                        pspec.push_str(ext);
                    }
                    if p.ty.is_pointer_param() {
                        if p.nocapture { pspec.push_str(" nocapture"); }
                        if p.readonly { pspec.push_str(" readonly"); }
                    }
                    decl_params.push(pspec);
                }
            }
        }
        let ret_ll = sig.ret.llvm_scalar(ptr_bits);
        let ret_prefix = match sig.ret.llvm_ext_attr() {
            Some(ext) => format!("{ext} {ret_ll}"),
            None => ret_ll.to_string(),
        };
        let mut fn_attrs = String::new();
        if !sig.unwinds() {
            fn_attrs.push_str(" nounwind");
        }
        if sig.flags.has(NativeFlags::PURE) {
            fn_attrs.push_str(" memory(none) willreturn");
        } else if sig.flags.has(NativeFlags::READONLY) {
            fn_attrs.push_str(" memory(read) willreturn");
        }
        let sym = sig.symbol.trim_start_matches('@');
        self.intrinsics.insert(format!(
            "declare {ret_prefix} @{sym}({}){fn_attrs}",
            decl_params.join(", ")
        ));

        // Lower arguments to exact C ABI values.
        let mut call_parts: Vec<String> = Vec::with_capacity(decl_params.len());
        for (a, p) in args.iter().zip(&sig.params) {
            match p.ty {
                N::CStr => {
                    if let Operand::Const(Const::Str(id)) = a {
                        self.used_strings.insert(*id as usize);
                        call_parts.push(format!("ptr @.sdata.{id}"));
                    } else {
                        let (v, ll) = self.operand(b, a);
                        let v = self.coerce(&v, &ll, "ptr");
                        self.intrinsics.insert("declare ptr @tsllvm_str_cstr(ptr) nounwind".into());
                        let c = self.t();
                        self.line_fmt(format_args!("{c} = call ptr @tsllvm_str_cstr(ptr {v})"));
                        call_parts.push(format!("ptr {c}"));
                    }
                }
                N::Slice(_) => {
                    let (len64, raw) = if let Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) = a
                        && b.locals[*l as usize].cached_view
                    {
                        let len64 = self.t();
                        self.line_fmt(format_args!(
                            "{len64} = load i64, ptr {}, !range !{MD_RANGE}",
                            ta_len_slot(*l)
                        ));
                        let raw = self.t();
                        self.line_fmt(format_args!(
                            "{raw} = load ptr, ptr {}, !nonnull !{MD_EMPTY}",
                            ta_data_slot(*l)
                        ));
                        (len64, raw)
                    } else {
                        let (v, ll) = self.operand(b, a);
                        let arr = self.coerce(&v, &ll, "ptr");
                        let tag = self.tbaa("ts.array.header");
                        let lp = self.t();
                        self.line_fmt(format_args!("{lp} = getelementptr inbounds %TsArray, ptr {arr}, i32 0, i32 2"));
                        let len64 = self.t();
                        self.line_fmt(format_args!("{len64} = load i64, ptr {lp}{tag}, !range !{MD_RANGE}"));
                        let dp = self.t();
                        self.line_fmt(format_args!("{dp} = getelementptr inbounds %TsArray, ptr {arr}, i32 0, i32 5"));
                        let raw = self.t();
                        self.line_fmt(format_args!("{raw} = load ptr, ptr {dp}{tag}, !nonnull !{MD_EMPTY}"));
                        (len64, raw)
                    };
                    let empty = self.t();
                    self.line_fmt(format_args!("{empty} = icmp eq i64 {len64}, 0"));
                    let ptr_val = self.t();
                    self.line_fmt(format_args!("{ptr_val} = select i1 {empty}, ptr null, ptr {raw}"));
                    let len_val = if ptr_bits == 32 {
                        let l32 = self.t();
                        self.line_fmt(format_args!("{l32} = trunc i64 {len64} to i32"));
                        l32
                    } else {
                        len64
                    };
                    call_parts.push(format!("ptr {ptr_val}"));
                    call_parts.push(format!("{usize_ll} {len_val}"));
                }
                N::I64 | N::U64 | N::Isize | N::Usize => {
                    let (v, ll) = self.operand(b, a);
                    let bi = self.coerce(&v, &ll, "ptr");
                    self.used_rt.insert("ts_bigint_to_i64_wrap");
                    let i64v = self.t();
                    self.line_fmt(format_args!("{i64v} = call i64 @ts_bigint_to_i64_wrap(ptr {bi})"));
                    let target_ll = p.ty.llvm_scalar(ptr_bits);
                    let out = if target_ll == "i32" {
                        let t32 = self.t();
                        self.line_fmt(format_args!("{t32} = trunc i64 {i64v} to i32"));
                        t32
                    } else {
                        i64v
                    };
                    call_parts.push(format!("{target_ll} {out}"));
                }
                N::RawPtr => {
                    let (v, ll) = self.operand(b, a);
                    let ptr_in = self.coerce(&v, &ll, "ptr");
                    self.intrinsics.insert("declare ptr @tsi_sdk_ptr_in(ptr) nounwind".into());
                    let raw = self.t();
                    self.line_fmt(format_args!("{raw} = call ptr @tsi_sdk_ptr_in(ptr {ptr_in})"));
                    call_parts.push(format!("ptr {raw}"));
                }
                _ => {
                    let (v, ll) = self.operand(b, a);
                    let target_ll = p.ty.llvm_scalar(ptr_bits);
                    let cv = self.coerce_to_native(&v, &ll, p.ty, target_ll);
                    let spec = match p.ty.llvm_ext_attr() {
                        Some(ext) => format!("{target_ll} {ext} {cv}"),
                        None => format!("{target_ll} {cv}"),
                    };
                    call_parts.push(spec);
                }
            }
        }

        // Emit direct `call` / `invoke`.
        if sig.ret == N::Void {
            self.call_line("", &format!("void @{sym}({})", call_parts.join(", ")));
            return (String::new(), "void".into());
        }
        let raw_ret = self.t();
        self.call_line(
            &format!("{raw_ret} = "),
            &format!("{ret_prefix} @{sym}({})", call_parts.join(", ")),
        );

        // Convert return value back to tsllvm's internal LLVM representation.
        match sig.ret {
            N::Bool => (raw_ret, "i1".into()),
            N::I8 | N::I16 | N::I32 => {
                let s = self.t();
                self.line_fmt(format_args!("{s} = sext {ret_ll} {raw_ret} to i64"));
                (s, "i64".into())
            }
            N::U8 | N::U16 | N::U32 => {
                let z = self.t();
                self.line_fmt(format_args!("{z} = zext {ret_ll} {raw_ret} to i64"));
                (z, "i64".into())
            }
            N::I53 => (raw_ret, "i64".into()),
            N::F32 => {
                let d = self.t();
                self.line_fmt(format_args!("{d} = fpext float {raw_ret} to double"));
                (d, "double".into())
            }
            N::F64 => (raw_ret, "double".into()),
            N::I64 | N::Isize => {
                let v64 = if ret_ll == "i32" {
                    let s = self.t();
                    self.line_fmt(format_args!("{s} = sext i32 {raw_ret} to i64"));
                    s
                } else {
                    raw_ret
                };
                self.used_rt.insert("ts_bigint_from_i64");
                let bi = self.t();
                self.line_fmt(format_args!("{bi} = call ptr @ts_bigint_from_i64(i64 {v64})"));
                (bi, "ptr".into())
            }
            N::U64 | N::Usize => {
                let v64 = if ret_ll == "i32" {
                    let z = self.t();
                    self.line_fmt(format_args!("{z} = zext i32 {raw_ret} to i64"));
                    z
                } else {
                    raw_ret
                };
                self.used_rt.insert("ts_bigint_from_u64");
                let bi = self.t();
                self.line_fmt(format_args!("{bi} = call ptr @ts_bigint_from_u64(i64 {v64})"));
                (bi, "ptr".into())
            }
            N::RawPtr => {
                self.intrinsics.insert("declare ptr @tsi_sdk_ptr_out(ptr) nounwind".into());
                let out = self.t();
                self.line_fmt(format_args!("{out} = call ptr @tsi_sdk_ptr_out(ptr {raw_ret})"));
                (out, "ptr".into())
            }
            N::TsStr
            | N::TsTypedArray(_)
            | N::TsStrArray
            | N::TsNumArray
            | N::TsArrayBuffer
            | N::TsExt
            | N::TsPromise(_) => (raw_ret, "ptr".into()),
            N::Void | N::CStr | N::Slice(_) => unreachable!(),
        }
    }

    fn coerce_to_native(
        &mut self,
        v: &str,
        from: &str,
        nt: crate::ty::NativeType,
        to: &str,
    ) -> String {
        if from == to {
            return v.to_string();
        }
        if nt.is_unsigned() && from == "double" && matches!(to, "i8" | "i16" | "i32" | "i64") {
            let t = self.t();
            self.line_fmt(format_args!("{t} = fptoui double {v} to {to}"));
            return t;
        }
        self.coerce(v, from, to)
    }

    fn coerce(&mut self, v: &str, from: &str, to: &str) -> String {
        if from == to {
            return v.to_string();
        }
        // `undefined` arriving where a double is wanted is an optional number's
        // absence, which is one of its spare NaNs rather than the null pointer.
        // Every `undefined` in the program is the same constant, so this is the
        // one place that knows which slot it landed in.
        if v == "null" && to == "double" {
            return format!("0x{:016X}", crate::ty::OPT_NUM_UNDEF);
        }
        let t = self.t();
        match (from, to) {
            ("i1", "i32") => self.line_fmt(format_args!("{t} = zext i1 {v} to i32")),
            ("i32", "i1") => self.line_fmt(format_args!("{t} = icmp ne i32 {v}, 0")),
            ("i64", "double") => self.line_fmt(format_args!("{t} = sitofp i64 {v} to double")),
            ("double", "i64") => self.line_fmt(format_args!("{t} = fptosi double {v} to i64")),
            ("i1", "i64") => self.line_fmt(format_args!("{t} = zext i1 {v} to i64")),
            ("i64", "i32") => self.line_fmt(format_args!("{t} = trunc i64 {v} to i32")),
            ("i32", "i64") => self.line_fmt(format_args!("{t} = sext i32 {v} to i64")),
            ("i32", "double") => self.line_fmt(format_args!("{t} = sitofp i32 {v} to double")),
            ("double", "i32") => self.line_fmt(format_args!("{t} = fptosi double {v} to i32")),
            ("i1", "double") => self.line_fmt(format_args!("{t} = uitofp i1 {v} to double")),
            // The narrow C widths and the single-precision float, which only a
            // foreign call reaches: nothing this compiler holds is an `i8`, an
            // `i16` or a `float`, so these exist to put a `number` into one and
            // take it back out. The signed forms, because `uint8` and the rest
            // are the same bits and what a program does with them is its own.
            ("i1", "i8") => self.line_fmt(format_args!("{t} = zext i1 {v} to i8")),
            ("i8", "i1") => self.line_fmt(format_args!("{t} = icmp ne i8 {v}, 0")),
            ("i64", "i8") => self.line_fmt(format_args!("{t} = trunc i64 {v} to i8")),
            ("i64", "i16") => self.line_fmt(format_args!("{t} = trunc i64 {v} to i16")),
            ("i8", "i64") => self.line_fmt(format_args!("{t} = sext i8 {v} to i64")),
            ("i16", "i64") => self.line_fmt(format_args!("{t} = sext i16 {v} to i64")),
            ("double", "i8") => self.line_fmt(format_args!("{t} = fptosi double {v} to i8")),
            ("double", "i16") => self.line_fmt(format_args!("{t} = fptosi double {v} to i16")),
            ("i8", "double") => self.line_fmt(format_args!("{t} = sitofp i8 {v} to double")),
            ("i16", "double") => self.line_fmt(format_args!("{t} = sitofp i16 {v} to double")),
            ("double", "float") => self.line_fmt(format_args!("{t} = fptrunc double {v} to float")),
            ("float", "double") => self.line_fmt(format_args!("{t} = fpext float {v} to double")),
            ("i64", "float") => self.line_fmt(format_args!("{t} = sitofp i64 {v} to float")),
            ("float", "i64") => self.line_fmt(format_args!("{t} = fptosi float {v} to i64")),
            ("i1", "float") => self.line_fmt(format_args!("{t} = uitofp i1 {v} to float")),
            // Anything else is either a pointer, which needs no conversion
            // under opaque pointers, or void, which is not a value. A scalar
            // pair with no rule is a hole: returning the value unchanged there
            // stores the wrong width and reads back as garbage.
            _ => {
                let scalar =
                    |x: &str| matches!(x, "i1" | "i8" | "i16" | "i32" | "i64" | "double" | "float");
                assert!(
                    !(scalar(from) && scalar(to)),
                    "no conversion from {from} to {to}"
                );
                return v.to_string();
            }
        }
        t
    }

    // ------------------------------------------------------ terminators

    fn terminator(&mut self, b: &Body, t: &Term) {
        match t {
            Term::Goto(x) => self.line_fmt(format_args!("br label %{}", label(*x))),
            Term::If { cond, then, else_ } => {
                let (v, ll) = self.operand(b, cond);
                let v = self.coerce(&v, &ll, "i1");
                let weights = match (b.blocks[*then as usize].unlikely, b.blocks[*else_ as usize].unlikely) {
                    (true, false) => format!(", !prof !{MD_COLD}"),
                    (false, true) => format!(", !prof !{MD_WARM}"),
                    _ => String::new(),
                };
                self.line_fmt(format_args!(
                    "br i1 {v}, label %{}, label %{}{weights}",
                    label(*then),
                    label(*else_)
                ));
            }
            // A parked body returns without settling anything: it has not
            // finished, and the runtime knows to expect it back because
            // `ts_task_park` said so.
            Term::Park => self.line("ret void"),
            // A synchronous generator is driven by `next()` and owns no
            // task: `ts_gen_next` reads the end of the body from the missing
            // yield. Settling here would resolve whatever task was current,
            // which is the caller's, and a `for ... of` over a generator
            // inside an async function resolved that function's promise
            // before its own `throw` could reject it.
            Term::Return(None) if b.is_generator && !b.is_async => self.line("ret void"),
            // `return v` out of one hands the value to the generator, which
            // owns it until the step reporting the end has been read, tagged
            // with its type's operations so a reader holding another type
            // converts it as it would a yielded one.
            Term::Return(Some(o)) if b.is_generator && !b.is_async => {
                let (v, ll) = self.operand(b, o);
                let bits = self.to_bits(&v, &ll);
                let ops = self.value_ops_symbol(&b.ret.0);
                self.rt_used("ts_gen_return");
                self.line_fmt(format_args!("call void @ts_gen_return(i64 {bits}, ptr {ops})"));
                self.line("ret void");
            }
            Term::Return(None) if b.coroutine.is_some() => {
                self.rt_used("ts_task_resolve");
                self.line("call void @ts_task_resolve(i64 0)");
                self.line("ret void");
            }
            Term::Return(Some(o)) if b.coroutine.is_some() => {
                let (v, ll) = self.operand(b, o);
                self.rt_used("ts_task_resolve");
                // The promise carries the value as raw bits, whatever it is.
                let bits = self.to_bits(&v, &ll);
                self.line_fmt(format_args!("call void @ts_task_resolve(i64 {bits})"));
                self.line("ret void");
            }
            Term::Return(None) => {
                if b.is_entry {
                    // Timers and pending promises still have to run before the
                    // process exits. A program that can have neither does not
                    // make the call, and that is what lets the linker drop the
                    // loop: see `drains_loop`.
                    if self.drains_loop {
                        self.rt_used("ts_run_loop");
                        self.line("call void @ts_run_loop()");
                    }
                    // `process.exitCode`, read back only where the program
                    // set it. A hello world neither calls this nor links it.
                    if self.sets_exit_code {
                        self.rt_used("ts_exit_status");
                        let s = self.t();
                        self.line_fmt(format_args!("{s} = call i32 @ts_exit_status()"));
                        self.line_fmt(format_args!("ret i32 {s}"));
                    } else {
                        self.line("ret i32 0");
                    }
                } else if matches!(b.ret.0, Ty::Void | Ty::Never) {
                    self.line("ret void");
                } else {
                    self.line_fmt(format_args!("ret {} zeroinitializer", b.ret.0.ll_repr(b.ret.1)));
                }
            }
            // A `void` return carries no operand whatever the builder put
            // there, and `ret void null` is not IR. A concise-bodied arrow is
            // where this arrives: `(): void => f()` has a body whose value is
            // the void call, so the builder returns it.
            Term::Return(Some(_)) if !b.is_entry && b.ret.0 == Ty::Void => {
                self.line("ret void");
            }
            // A `never` has no value to return, so a body that returns one,
            // `(v: never) => v`, is one no run reaches the end of.
            Term::Return(Some(_)) if !b.is_entry && b.ret.0 == Ty::Never => {
                self.line("unreachable");
            }
            Term::Return(Some(o)) if b.returns_bits => {
                let (v, ll) = self.operand(b, o);
                let bits = self.to_bits(&v, &ll);
                self.line_fmt(format_args!("ret i64 {bits}"));
            }
            Term::Return(Some(o)) => {
                let (v, ll) = self.operand(b, o);
                let want = if b.env_shape.is_some() && b.ret.0.is_num() {
                    "double"
                } else {
                    b.ret.0.ll_repr(b.ret.1)
                };
                let v = self.coerce(&v, &ll, want);
                self.line_fmt(format_args!("ret {want} {v}"));
            }
            Term::Unreachable => self.line("unreachable"),
            Term::Switch { scrutinee, arms, default } => {
                if let Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) = scrutinee
                    && let Some((dst, bare)) = self.desc_id_local.take()
                    && dst == *l
                    && self.try_emit_desc_switch_lut(&bare, arms, *default)
                {
                    return;
                }
                let (v, ll) = self.operand(b, scrutinee);
                if ll == "i64" && self.try_emit_switch_lut(&v, arms, *default) {
                    return;
                }
                let mut cases = String::new();
                for (c, target) in arms {
                    let cv = self.constant(c);
                    let _ = write!(cases, " {ll} {cv}, label %{}", label(*target));
                }
                self.line_fmt(format_args!(
                    "switch {ll} {v}, label %{} [{cases} ]",
                    label(*default)
                ));
            }
            // A throw caught by a `try` in this same function has to be an
            // `invoke`: a plain call cannot reach a landing pad in its own
            // frame. Outside one it leaves, and there is nothing here to
            // release on the way.
            Term::Throw { value, unwind } => {
                let (v, _) = self.operand(b, value);
                // The value's counting operations travel with it, because a
                // rejected promise hands the same value to every `await` of it
                // and each one takes ownership.
                //
                // A literal has no local to read the type off, and a `catch`
                // that binds a name reads the type back out of these to build
                // its tag: without this, `throw "a string"` arrived with no
                // operations at all and was caught as a box holding a string
                // rather than as a string.
                let ops = match value {
                    Operand::Const(Const::Str(_)) => self.rt_eops("@ts_elem_str"),
                    _ => match value.local() {
                        Some(l) => self.elem_ops_symbol(&b.ty_of(l).clone()),
                        None => "null".into(),
                    },
                };
                // A handler in this same frame needs no unwinder at all. The
                // two globals are what `ts_throw` sets before it raises and
                // what the handler reads back, and the pad this would have
                // unwound into is the block the branch goes to, so the same
                // releases run on the way. 290 ns of `_Unwind_RaiseException`
                // and `_Unwind_Find_FDE` becomes two stores and a jump.
                if let Some(u) = unwind.filter(|u| self.fast_pads.contains(u)) {
                    self.direct_throw_used = true;
                    self.line_fmt(format_args!("store ptr {v}, ptr @tsi_exc"));
                    self.line_fmt(format_args!("store ptr {ops}, ptr @tsi_exc_ops"));
                    // The handler written out here rather than jumped to, with
                    // the value and its operations in hand.
                    //
                    // Both are constants at this point and neither is once the
                    // handler is a block two edges reach: LLVM will not
                    // forward a store through a thread-local, and it merged a
                    // duplicate that only differed by which edge reached it
                    // straight back. So the copy has to *differ*, and what
                    // makes it differ is `ts_exc_unknown_of`: the same walk
                    // with the pair passed in, whose switch folds because the
                    // operations are a constant argument.
                    //
                    // Nothing nested: a `throw` inside the handler takes the
                    // shared edge, which bounds this to one copy per site.
                    if self.exc_known.is_none() {
                        let chain = crate::mir::fast_chain(b, u);
                        self.exc_known = Some((v, ops));
                        for c in &chain {
                            for st in &b.blocks[*c as usize].stmts {
                                self.stmt(b, &st.kind);
                            }
                        }
                        let last = *chain.last().expect("a chain holds the pad at least");
                        let term = &b.blocks[last as usize].term;
                        self.terminator(b, term);
                        self.exc_known = None;
                        return;
                    }
                    self.line_fmt(format_args!("br label %{}.body", label(u)));
                    return;
                }
                self.rt_used("ts_throw");
                if let Some(u) = unwind {
                    let cont = self.cont_label();
                    self.line_fmt(format_args!(
                        "invoke void @ts_throw(ptr {v}, ptr {ops}) to label %{cont} unwind label %{}",
                        label(*u)
                    ));
                    let _ = writeln!(self.body, "{cont}:");
                } else {
                    self.line_fmt(format_args!("call void @ts_throw(ptr {v}, ptr {ops})"));
                }
                self.line("unreachable");
            }
            // The frame's releases have run and the exception carries on
            // outward. The unwinder needs back the value the pad was handed,
            // which the pad parked in this function's slot.
            Term::Resume => {
                let r = self.t();
                self.line_fmt(format_args!("{r} = load {{ ptr, i32 }}, ptr {EH_SLOT}"));
                if self.a.target.wasm {
                    // There is no unwind in progress to continue: the pad
                    // caught the exception outright, so this raises the
                    // same object again. `wasm_pad` is why.
                    let e = self.t();
                    self.line_fmt(format_args!("{e} = extractvalue {{ ptr, i32 }} {r}, 0"));
                    self.rt_used("ts_exc_rethrow");
                    self.line_fmt(format_args!("call void @ts_exc_rethrow(ptr {e})"));
                    self.line("unreachable");
                } else {
                    self.line_fmt(format_args!("resume {{ ptr, i32 }} {r}"));
                }
            }
            Term::Call { func, args, dest, ret, unwind } => {
                let want = dest.as_ref().and_then(|d| place_ty(b, d));
                // A helper whose failure is a flag rather than a raise, where
                // the handler is in this same frame. `rt::CHECKED` is the
                // pairing and `mir::fast_throw_pads` is what agreed the pad
                // would be written in two halves for it.
                if let (Callee::Runtime(name), Some(u)) = (func, unwind)
                    && self.fast_pads.contains(u)
                    && let Some(twin) = crate::rt::checked_twin(name)
                {
                    self.checked_call(b, twin, args, dest, *ret, *u, want);
                    return;
                }
                if let Some(u) = unwind {
                    let cont = self.cont_label();
                    self.invoke = Some((cont, label(*u)));
                }
                let (v, ll) = self.call(b, func, args, want);
                // `call` consumes the edge as it writes the instruction. A
                // callee kind that wrote a plain `call` instead would leave it
                // set for the next call in the next block to pick up, which is
                // IR that names a landing pad from a completely unrelated
                // place. Cheap to check and a miscompile to miss.
                assert!(self.invoke.is_none(), "an unwind edge went unused");
                if let Some(d) = dest
                    && ll != "void"
                {
                    let w = self.place_ll(b, d);
                    let v = self.coerce(&v, &ll, &w);
                    self.store(b, d, &v, &w);
                }
                self.line_fmt(format_args!("br label %{}", label(*ret)));
            }
            other => panic!("internal: terminator `{other}` reached the emitter"),
        }
    }

    /// Direct `lid`-indexed switch LUT for `Term::Switch` over `RValue::DescId`:
    /// collapses `@ts.desc.id(bare)` (`tsi_layout_to_desc[lid]`) + `ts.sw.cls[did]`
    /// into a single L1d-hot byte/u16 load `plain_cls[lid]` on the `TS_OBJ_PLAIN`
    /// fast path, falling back to `did_cls[did]` only on boxed `TS_OBJ_DESC` values
    /// (and on `%TsClosure.sig_desc` only when live `Ty::Fn` descriptors split
    /// across multiple switch targets).
    fn try_emit_desc_switch_lut(
        &mut self,
        bare: &str,
        arms: &[(Const, BlockId)],
        default: BlockId,
    ) -> bool {
        if self.layout_to_desc.is_empty()
            || self.layout_to_desc.len() > 8192
            || self.desc_types.len() > 8192
            || arms.len() < 4
        {
            return false;
        }
        let mut max_v: i64 = 0;
        let mut non_default_count: usize = 0;
        let mut unique_targets: Vec<BlockId> = Vec::new();
        let mut target_idx: HashMap<BlockId, usize> = HashMap::default();
        for (c, target) in arms {
            let Const::Int(val) = c else {
                return false;
            };
            if !(0..8192).contains(val) {
                return false;
            }
            if *target != default {
                non_default_count += 1;
                if *val > max_v {
                    max_v = *val;
                }
                if let std::collections::hash_map::Entry::Vacant(entry) = target_idx.entry(*target) {
                    if unique_targets.len() >= 65534 {
                        return false;
                    }
                    unique_targets.push(*target);
                    entry.insert(unique_targets.len());
                }
            }
        }
        if non_default_count < 4 || unique_targets.is_empty() {
            return false;
        }
        let did_len = (max_v + 1) as usize;
        let mut did_cls = vec![0u16; did_len];
        for (c, target) in arms {
            let Const::Int(val) = c else { unreachable!() };
            if *target != default {
                let cls = target_idx[target] as u16;
                let idx = *val as usize;
                if did_cls[idx] != 0 && did_cls[idx] != cls {
                    return false;
                }
                did_cls[idx] = cls;
            }
        }
        for (c, target) in arms {
            let Const::Int(val) = c else { unreachable!() };
            if *target == default && *val <= max_v && did_cls[*val as usize] != 0 {
                return false;
            }
        }

        // Check whether all live `Ty::Fn` descriptors map to a single switch class.
        let mut fn_uniform_cls: Option<u16> = None;
        let mut fn_splits = false;
        if self.closure_inline_lid.is_some() {
            for (idx, ty) in self.desc_types.iter().enumerate() {
                if !self.desc_live(ty) || !matches!(ty, Ty::Fn(_)) {
                    continue;
                }
                let c = did_cls.get(idx).copied().unwrap_or(0);
                match fn_uniform_cls {
                    None => fn_uniform_cls = Some(c),
                    Some(prev) if prev == c => {}
                    Some(_) => {
                        fn_splits = true;
                        break;
                    }
                }
            }
        }
        let needs_clo_fallback = self.closure_inline_lid.is_some() && fn_splits;
        let wide = if needs_clo_fallback {
            unique_targets.len() > 254
        } else {
            unique_targets.len() > 255
        };
        let clo_fallback: u16 = if wide { 65535 } else { 255 };
        let ity = if wide { "i16" } else { "i8" };

        let mut plain_cls: Vec<u16> = Vec::with_capacity(self.layout_to_desc.len());
        for &did in self.layout_to_desc.iter() {
            let cls = if did >= 0 {
                did_cls.get(did as usize).copied().unwrap_or(0)
            } else if did == -2 {
                if needs_clo_fallback {
                    clo_fallback
                } else {
                    fn_uniform_cls.unwrap_or(0)
                }
            } else {
                0
            };
            plain_cls.push(cls);
        }
        while plain_cls.last() == Some(&0) {
            plain_cls.pop();
        }
        let plain_len = plain_cls.len();

        let did_key = if wide {
            let mut raw = Vec::with_capacity(did_len * 2);
            for &cls in &did_cls {
                raw.extend_from_slice(&cls.to_le_bytes());
            }
            let key = format!("@ts.sw.cls16.{}", fnv128_hex(&raw));
            if self.switch_tables.insert(key.clone()) {
                let mut def = format!("{key} = internal unnamed_addr constant [{did_len} x i16] [");
                for (i, &cls) in did_cls.iter().enumerate() {
                    if i > 0 {
                        def.push_str(", ");
                    }
                    let _ = write!(def, "i16 {cls}");
                }
                def.push_str("]\n");
                self.emit_deferred_or_pending(key.clone(), def);
            }
            key
        } else {
            let bytes: Vec<u8> = did_cls.iter().map(|&c| c as u8).collect();
            let key = format!("@ts.sw.cls.{}", fnv128_hex(&bytes));
            if self.switch_tables.insert(key.clone()) {
                let def = format!(
                    "{key} = internal unnamed_addr constant [{did_len} x i8] c\"{}\"\n",
                    escape(&bytes)
                );
                self.emit_deferred_or_pending(key.clone(), def);
            }
            key
        };

        let plain_key = if plain_len == 0 {
            String::new()
        } else if wide {
            let mut raw = Vec::with_capacity(plain_len * 2);
            for &cls in &plain_cls {
                raw.extend_from_slice(&cls.to_le_bytes());
            }
            let key = format!("@ts.sw.lid16.{}", fnv128_hex(&raw));
            if self.switch_tables.insert(key.clone()) {
                let mut def = format!("{key} = internal unnamed_addr constant [{plain_len} x i16] [");
                for (i, &cls) in plain_cls.iter().enumerate() {
                    if i > 0 {
                        def.push_str(", ");
                    }
                    let _ = write!(def, "i16 {cls}");
                }
                def.push_str("]\n");
                self.emit_deferred_or_pending(key.clone(), def);
            }
            key
        } else {
            let bytes: Vec<u8> = plain_cls.iter().map(|&c| c as u8).collect();
            let key = format!("@ts.sw.lid.{}", fnv128_hex(&bytes));
            if self.switch_tables.insert(key.clone()) {
                let def = format!(
                    "{key} = internal unnamed_addr constant [{plain_len} x i8] c\"{}\"\n",
                    escape(&bytes)
                );
                self.emit_deferred_or_pending(key.clone(), def);
            }
            key
        };

        let def_lbl = label(default);
        let id = self.label_id();
        let nn_lbl = format!("dsw{id}.nn");
        let pl_lbl = format!("dsw{id}.pl");
        let plu_lbl = format!("dsw{id}.plu");
        let bx_lbl = format!("dsw{id}.bx");
        let bxl_lbl = format!("dsw{id}.bxl");
        let clo_lbl = format!("dsw{id}.clo");
        let clol_lbl = format!("dsw{id}.clol");
        let sw_lbl = format!("dsw{id}.sw");

        let is_null = self.t();
        self.line_fmt(format_args!("{is_null} = icmp eq ptr {bare}, null"));
        self.line_fmt(format_args!("br i1 {is_null}, label %{def_lbl}, label %{nn_lbl}"));

        let _ = writeln!(self.body, "{nn_lbl}:");
        let kp = self.t();
        let kind = self.t();
        let tag = self.t();
        let is_plain = self.t();
        self.line_fmt(format_args!("{kp} = getelementptr inbounds i8, ptr {bare}, i64 -4"));
        self.line_fmt(format_args!("{kind} = load i32, ptr {kp}"));
        self.line_fmt(format_args!("{tag} = and i32 {kind}, 255"));
        self.line_fmt(format_args!("{is_plain} = icmp eq i32 {tag}, {TS_OBJ_PLAIN}"));

        if plain_len == 0 {
            self.line_fmt(format_args!("br i1 {is_plain}, label %{def_lbl}, label %{bx_lbl}"));
            let _ = writeln!(self.body, "{bx_lbl}:");
            let bid = self.t();
            let bok = self.t();
            self.line_fmt(format_args!("{bid} = load i64, ptr {bare}"));
            self.line_fmt(format_args!("{bok} = icmp ult i64 {bid}, {did_len}"));
            self.line_fmt(format_args!("br i1 {bok}, label %{bxl_lbl}, label %{def_lbl}"));
            let _ = writeln!(self.body, "{bxl_lbl}:");
            let bp = self.t();
            let bcls = self.t();
            self.line_fmt(format_args!(
                "{bp} = getelementptr inbounds [{did_len} x {ity}], ptr {did_key}, i64 0, i64 {bid}"
            ));
            self.line_fmt(format_args!("{bcls} = load {ity}, ptr {bp}"));
            self.emit_cls_dispatch(&bcls, ity, &unique_targets, &def_lbl);
            return true;
        }

        self.line_fmt(format_args!(
            "br i1 {is_plain}, label %{pl_lbl}, label %{bx_lbl}, !prof !{MD_WARM}"
        ));

        let _ = writeln!(self.body, "{pl_lbl}:");
        let sh = self.t();
        let lid = self.t();
        let pok = self.t();
        self.line_fmt(format_args!("{sh} = lshr i32 {kind}, 8"));
        self.line_fmt(format_args!("{lid} = and i32 {sh}, 524287"));
        self.line_fmt(format_args!("{pok} = icmp ult i32 {lid}, {plain_len}"));
        self.line_fmt(format_args!(
            "br i1 {pok}, label %{plu_lbl}, label %{def_lbl}, !prof !{MD_WARM}"
        ));

        let _ = writeln!(self.body, "{plu_lbl}:");
        let lidx = self.t();
        let pp = self.t();
        let pcls = self.t();
        self.line_fmt(format_args!("{lidx} = zext i32 {lid} to i64"));
        self.line_fmt(format_args!(
            "{pp} = getelementptr inbounds [{plain_len} x {ity}], ptr {plain_key}, i64 0, i64 {lidx}"
        ));
        self.line_fmt(format_args!("{pcls} = load {ity}, ptr {pp}"));

        let ccls = if needs_clo_fallback {
            let is_clo = self.t();
            self.line_fmt(format_args!("{is_clo} = icmp eq {ity} {pcls}, {clo_fallback}"));
            self.line_fmt(format_args!(
                "br i1 {is_clo}, label %{clo_lbl}, label %{sw_lbl}, !prof !{MD_COLD}"
            ));
            let _ = writeln!(self.body, "{clo_lbl}:");
            let sp = self.t();
            let sd = self.t();
            let sd64 = self.t();
            let cok = self.t();
            self.line_fmt(format_args!(
                "{sp} = getelementptr inbounds %TsClosure, ptr {bare}, i32 0, i32 6"
            ));
            self.line_fmt(format_args!("{sd} = load i32, ptr {sp}"));
            self.line_fmt(format_args!("{sd64} = sext i32 {sd} to i64"));
            self.line_fmt(format_args!("{cok} = icmp ult i64 {sd64}, {did_len}"));
            self.line_fmt(format_args!("br i1 {cok}, label %{clol_lbl}, label %{def_lbl}"));
            let _ = writeln!(self.body, "{clol_lbl}:");
            let cp = self.t();
            let ccls = self.t();
            self.line_fmt(format_args!(
                "{cp} = getelementptr inbounds [{did_len} x {ity}], ptr {did_key}, i64 0, i64 {sd64}"
            ));
            self.line_fmt(format_args!("{ccls} = load {ity}, ptr {cp}"));
            self.line_fmt(format_args!("br label %{sw_lbl}"));
            Some(ccls)
        } else {
            self.line_fmt(format_args!("br label %{sw_lbl}"));
            None
        };

        let _ = writeln!(self.body, "{bx_lbl}:");
        let bid = self.t();
        let bok = self.t();
        self.line_fmt(format_args!("{bid} = load i64, ptr {bare}"));
        self.line_fmt(format_args!("{bok} = icmp ult i64 {bid}, {did_len}"));
        self.line_fmt(format_args!("br i1 {bok}, label %{bxl_lbl}, label %{def_lbl}"));

        let _ = writeln!(self.body, "{bxl_lbl}:");
        let bp = self.t();
        let bcls = self.t();
        self.line_fmt(format_args!(
            "{bp} = getelementptr inbounds [{did_len} x {ity}], ptr {did_key}, i64 0, i64 {bid}"
        ));
        self.line_fmt(format_args!("{bcls} = load {ity}, ptr {bp}"));
        self.line_fmt(format_args!("br label %{sw_lbl}"));

        let _ = writeln!(self.body, "{sw_lbl}:");
        let cls = self.t();
        if let Some(ccls) = ccls {
            self.line_fmt(format_args!(
                "{cls} = phi {ity} [ {pcls}, %{plu_lbl} ], [ {ccls}, %{clol_lbl} ], [ {bcls}, %{bxl_lbl} ]"
            ));
        } else {
            self.line_fmt(format_args!(
                "{cls} = phi {ity} [ {pcls}, %{plu_lbl} ], [ {bcls}, %{bxl_lbl} ]"
            ));
        }
        self.emit_cls_dispatch(&cls, ity, &unique_targets, &def_lbl);
        true
    }

    fn emit_cls_dispatch(
        &mut self,
        cls: &str,
        ity: &str,
        unique_targets: &[BlockId],
        def_lbl: &str,
    ) {
        if unique_targets.len() == 1 {
            let hit = self.t();
            self.line_fmt(format_args!("{hit} = icmp ne {ity} {cls}, 0"));
            self.line_fmt(format_args!(
                "br i1 {hit}, label %{}, label %{def_lbl}",
                label(unique_targets[0])
            ));
        } else {
            let mut cases = String::new();
            for (idx, target) in unique_targets.iter().enumerate() {
                let _ = write!(cases, " {ity} {}, label %{}", idx + 1, label(*target));
            }
            self.line_fmt(format_args!("switch {ity} {cls}, label %{def_lbl} [{cases} ]"));
        }
    }

    /// Lowers a sparse non-negative `i64` switch into an O(1) rodata lookup:
    /// - 1 unique non-default target (`non_default >= 4`, `64 <= max_v < 131072`,
    ///   non-contiguous): compact 1-bit bitmap `[(max_v / 8 + 1) x i8]`.
    /// - Multi-target (`2 <= K <= 65535`, `max_v < 65536`, `arms.len() >= 8`
    ///   and `>= 16` when `max_v >= 16384`, density < 50%): `[M x i8]` (for
    ///   `K <= 255`) or `[M x i16]` (for `K <= 65535`) class LUT + dense switch.
    ///
    /// Safe to split the edge via `%sw.lut.<id>` because MIR locals live in
    /// entry-block allocas with no cross-block SSA phis.
    fn try_emit_switch_lut(&mut self, v: &str, arms: &[(Const, BlockId)], default: BlockId) -> bool {
        if arms.len() < 4 {
            return false;
        }
        let mut min_v: i64 = i64::MAX;
        let mut max_v: i64 = 0;
        let mut non_default_count: usize = 0;
        let mut unique_targets: Vec<BlockId> = Vec::new();
        let mut target_idx: HashMap<BlockId, usize> = HashMap::default();
        for (c, target) in arms {
            let Const::Int(val) = c else {
                return false;
            };
            if !(0..131072).contains(val) {
                return false;
            }
            if *target != default {
                non_default_count += 1;
                if *val < min_v {
                    min_v = *val;
                }
                if *val > max_v {
                    max_v = *val;
                }
                if let std::collections::hash_map::Entry::Vacant(entry) = target_idx.entry(*target) {
                    if unique_targets.len() >= 65535 {
                        return false;
                    }
                    unique_targets.push(*target);
                    entry.insert(unique_targets.len());
                }
            }
        }
        if unique_targets.is_empty() {
            return false;
        }
        let def_lbl = label(default);
        if unique_targets.len() == 1 {
            if non_default_count < 4
                || max_v < 64
                || (non_default_count as i64) >= (max_v - min_v + 1)
            {
                return false;
            }
            let bytes = (max_v as usize / 8) + 1;
            let mut bitmap = vec![0u8; bytes];
            for (c, target) in arms {
                let Const::Int(val) = c else { unreachable!() };
                if *target != default {
                    let u = *val as usize;
                    bitmap[u >> 3] |= 1u8 << (u & 7);
                }
            }
            for (c, target) in arms {
                let Const::Int(val) = c else { unreachable!() };
                if *target == default && *val <= max_v {
                    let u = *val as usize;
                    if (bitmap[u >> 3] & (1u8 << (u & 7))) != 0 {
                        return false;
                    }
                }
            }
            let key = format!("@ts.sw.bm.{}", fnv128_hex(&bitmap));
            if self.switch_tables.insert(key.clone()) {
                let def = format!(
                    "{key} = internal unnamed_addr constant [{bytes} x i8] c\"{}\"\n",
                    escape(&bitmap)
                );
                self.emit_deferred_or_pending(key.clone(), def);
            }
            let in_range = self.t();
            let lut_lbl = format!("sw.lut.{}", self.tmp);
            self.line_fmt(format_args!("{in_range} = icmp ule i64 {v}, {max_v}"));
            self.line_fmt(format_args!("br i1 {in_range}, label %{lut_lbl}, label %{def_lbl}"));
            let _ = writeln!(self.body, "{lut_lbl}:");
            let byte_idx = self.t();
            let bit_idx64 = self.t();
            let bit_idx = self.t();
            let p = self.t();
            let byte = self.t();
            let shifted = self.t();
            let hit = self.t();
            self.line_fmt(format_args!("{byte_idx} = lshr i64 {v}, 3"));
            self.line_fmt(format_args!("{bit_idx64} = and i64 {v}, 7"));
            self.line_fmt(format_args!("{bit_idx} = trunc i64 {bit_idx64} to i8"));
            self.line_fmt(format_args!(
                "{p} = getelementptr inbounds [{bytes} x i8], ptr {key}, i64 0, i64 {byte_idx}"
            ));
            self.line_fmt(format_args!("{byte} = load i8, ptr {p}"));
            self.line_fmt(format_args!("{shifted} = lshr i8 {byte}, {bit_idx}"));
            self.line_fmt(format_args!("{hit} = trunc i8 {shifted} to i1"));
            self.line_fmt(format_args!(
                "br i1 {hit}, label %{}, label %{def_lbl}",
                label(unique_targets[0])
            ));
            return true;
        }
        if arms.len() < 8 || max_v >= 65536 || (max_v >= 16384 && arms.len() < 16) {
            return false;
        }
        let m = (max_v + 1) as usize;
        if arms.len().saturating_mul(100) / m >= 50 {
            return false;
        }
        if unique_targets.len() <= 255 {
            let mut table = vec![0u8; m];
            for (c, target) in arms {
                let Const::Int(val) = c else { unreachable!() };
                if *target != default {
                    let cls = target_idx[target] as u8;
                    let idx = *val as usize;
                    if table[idx] != 0 && table[idx] != cls {
                        return false;
                    }
                    table[idx] = cls;
                }
            }
            for (c, target) in arms {
                let Const::Int(val) = c else { unreachable!() };
                if *target == default && *val <= max_v && table[*val as usize] != 0 {
                    return false;
                }
            }
            let key = format!("@ts.sw.cls.{}", fnv128_hex(&table));
            if self.switch_tables.insert(key.clone()) {
                let def = format!(
                    "{key} = internal unnamed_addr constant [{m} x i8] c\"{}\"\n",
                    escape(&table)
                );
                self.emit_deferred_or_pending(key.clone(), def);
            }
            let in_bounds = self.t();
            let lut_lbl = format!("sw.lut.{}", self.tmp);
            self.line_fmt(format_args!("{in_bounds} = icmp ult i64 {v}, {m}"));
            self.line_fmt(format_args!("br i1 {in_bounds}, label %{lut_lbl}, label %{def_lbl}"));
            let _ = writeln!(self.body, "{lut_lbl}:");
            let p = self.t();
            let cls = self.t();
            self.line_fmt(format_args!(
                "{p} = getelementptr inbounds [{m} x i8], ptr {key}, i64 0, i64 {v}"
            ));
            self.line_fmt(format_args!("{cls} = load i8, ptr {p}"));
            let mut cases = String::new();
            for (idx, target) in unique_targets.iter().enumerate() {
                let _ = write!(cases, " i8 {}, label %{}", idx + 1, label(*target));
            }
            self.line_fmt(format_args!("switch i8 {cls}, label %{def_lbl} [{cases} ]"));
            true
        } else {
            let mut table = vec![0u16; m];
            for (c, target) in arms {
                let Const::Int(val) = c else { unreachable!() };
                if *target != default {
                    let cls = target_idx[target] as u16;
                    let idx = *val as usize;
                    if table[idx] != 0 && table[idx] != cls {
                        return false;
                    }
                    table[idx] = cls;
                }
            }
            for (c, target) in arms {
                let Const::Int(val) = c else { unreachable!() };
                if *target == default && *val <= max_v && table[*val as usize] != 0 {
                    return false;
                }
            }
            let mut raw = Vec::with_capacity(m * 2);
            for &cls in &table {
                raw.extend_from_slice(&cls.to_le_bytes());
            }
            let key = format!("@ts.sw.cls16.{}", fnv128_hex(&raw));
            if self.switch_tables.insert(key.clone()) {
                let mut def = format!("{key} = internal unnamed_addr constant [{m} x i16] [");
                for (i, &cls) in table.iter().enumerate() {
                    if i > 0 {
                        def.push_str(", ");
                    }
                    let _ = write!(def, "i16 {cls}");
                }
                def.push_str("]\n");
                self.emit_deferred_or_pending(key.clone(), def);
            }
            let in_bounds = self.t();
            let lut_lbl = format!("sw.lut.{}", self.tmp);
            self.line_fmt(format_args!("{in_bounds} = icmp ult i64 {v}, {m}"));
            self.line_fmt(format_args!("br i1 {in_bounds}, label %{lut_lbl}, label %{def_lbl}"));
            let _ = writeln!(self.body, "{lut_lbl}:");
            let p = self.t();
            let cls = self.t();
            self.line_fmt(format_args!(
                "{p} = getelementptr inbounds [{m} x i16], ptr {key}, i64 0, i64 {v}"
            ));
            self.line_fmt(format_args!("{cls} = load i16, ptr {p}"));
            let mut cases = String::new();
            for (idx, target) in unique_targets.iter().enumerate() {
                let _ = write!(cases, " i16 {}, label %{}", idx + 1, label(*target));
            }
            self.line_fmt(format_args!("switch i16 {cls}, label %{def_lbl} [{cases} ]"));
            true
        }
    }
}

/// Tuple layouts, in the index order `infer.rs` assigned them.
fn tuple_layouts(a: &Analysis) -> Vec<(u32, Vec<&'static str>)> {
    let mut out: Vec<(u32, Vec<&'static str>)> = a
        .tuple_shape
        .iter()
        .map(|(tys, i)| (*i, tys.iter().map(|t| t.ll_held(Repr::F64)).chain(std::iter::once("i64")).collect()))
        .collect();
    out.sort_by_key(|(i, _)| *i);
    out
}

fn place_ty(b: &Body, p: &Place) -> Option<(Ty, Repr)> {
    match p {
        Place::Local(l) | Place::Cell(l) => {
            Some((b.locals[*l as usize].ty.clone(), b.repr_of(*l)))
        }
        _ => None,
    }
}

/// Whether the operand names a local outright, rather than reading through it,
/// and that local answers the question asked.
///
/// `Place::Local(l)` and `Place::Cell(l)` both report `l`, so anything that
/// asks only for the local cannot tell "the cell" from "what is in the cell".
fn names_local(b: &Body, o: &Operand, f: impl Fn(&LocalDecl) -> bool) -> bool {
    match o.place() {
        Some(Place::Local(l)) => f(&b.locals[*l as usize]),
        _ => false,
    }
}

/// The type whose count a `Dup` or a `Drop` adjusts.
fn counted_ty(b: &Body, o: &Operand) -> Ty {
    let Some(l) = o.local() else {
        unreachable!("a count adjusted on something that is not a local")
    };
    b.ty_of(l).clone()
}

/// The release function emitted for a layout.
fn trace_symbol(owner: &FieldOwner) -> String {
    format!("ts.trace.{}", drop_symbol(owner).trim_start_matches("ts.drop."))
}

fn crelease_symbol(owner: &FieldOwner) -> String {
    format!("ts.crel.{}", drop_symbol(owner).trim_start_matches("ts.drop."))
}

/// The symbol a type's structured clone is written under.
///
/// By type rather than by layout, unlike a release: an array carries its
/// element type and two arrays with the same runtime shape and different
/// elements clone differently.
fn share_symbol_of(ty: &Ty) -> String {
    match ty {
        Ty::Shape(i) => format!("ts.share.S.{i}"),
        Ty::Class(c) => format!("ts.share.C.{c}"),
        other => format!("ts.share.{}", sanitise_ty(&format!("{other}"))),
    }
}

/// Whether this is one of the three spellings of a string type.
fn is_str(t: &Ty) -> bool {
    matches!(t.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
}

/// The walk for exactly this class, with no test of what the value is.
///
/// A second symbol beside `clone_symbol_of` rather than a flag, because the
/// dispatching one names it: a class is in its own descendant list, so one
/// symbol would be a call to itself.
fn publish_symbol_of(ty: &Ty) -> String {
    match ty {
        Ty::Shape(i) => format!("ts.publish.S.{i}"),
        Ty::Class(c) => format!("ts.publish.C.{c}"),
        other => format!("ts.publish.{}", sanitise_ty(&format!("{other}"))),
    }
}

fn publish_exact_symbol_of(class: &str) -> String {
    format!("ts.publishat.C.{class}")
}

fn clone_exact_symbol_of(class: &str) -> String {
    format!("ts.cloneat.C.{class}")
}

fn clone_symbol_of(ty: &Ty) -> String {
    match ty {
        Ty::Shape(i) => format!("ts.clone.S.{i}"),
        Ty::Class(c) => format!("ts.clone.C.{c}"),
        other => format!("ts.clone.{}", sanitise_ty(&format!("{other}"))),
    }
}

fn drop_symbol(owner: &FieldOwner) -> String {
    match owner {
        FieldOwner::Class(c) => format!("ts.drop.C.{c}"),
        FieldOwner::Shape(i) => format!("ts.drop.S.{i}"),
        FieldOwner::Tuple(i) => format!("ts.drop.T.{i}"),
        FieldOwner::Env(i) => format!("ts.drop.Env.{i}"),
        FieldOwner::Frame(i) => format!("ts.drop.Frame.{i}"),
        // Only for the two names the trace table is written under: a closure's
        // own release is `ts_closure_drop`, which the runtime owns.
        FieldOwner::Closure => "ts.drop.Closure".to_string(),
        FieldOwner::Union(i) => format!("ts.drop.U.{i}"),
        FieldOwner::Sum(i) => format!("ts.drop.Sum.{i}"),
        FieldOwner::Unknown => "ts.drop.Unknown".to_string(),
        // Not `ts.drop.Cell`, which is the release of a cell the collector
        // does not walk.
        FieldOwner::Cell(t) => format!("ts.drop.TCell.{}", sanitise_ty(&format!("{t}"))),
    }
}

/// The symbol for a layout's finaliser, which is its release with the count
/// already spent. Only a class in a hierarchy gets one.
fn finalize_symbol(owner: &FieldOwner) -> String {
    match owner {
        FieldOwner::Class(c) => format!("ts.fin.C.{c}"),
        _ => format!("ts.fin.{}", drop_symbol(owner).trim_start_matches("ts.drop.")),
    }
}

/// The element-operations constant emitted for a compiler-laid-out type.
fn eops_symbol(ty: &Ty) -> String {
    match ty {
        Ty::Class(c) => format!("ts.eops.C.{c}"),
        Ty::Shape(i) => format!("ts.eops.S.{i}"),
        Ty::Union(i) => format!("ts.eops.U.{i}"),
        Ty::Sum(i) => format!("ts.eops.Sum.{i}"),
        Ty::Unknown => "ts.eops.Unknown".to_string(),
        Ty::Tuple(ts) => {
            let parts: Vec<String> = ts.iter().map(|t| format!("{t}")).collect();
            format!("ts.eops.T.{}", sanitise_ty(&parts.join(",")))
        }
        other => unreachable!("no element operations for {other}"),
    }
}

/// A bound method's parameter list, in the form a closure is called with.
pub use crate::ty::sanitise_ty;

fn const_ll(c: &Const) -> String {
    match c {
        Const::Int(_) | Const::FrameSize(_) => "i64".into(),
        Const::F64(_) => "double".into(),
        Const::Bool(_) => "i1".into(),
        Const::Str(_)
        | Const::Null
        | Const::Undef
        | Const::FnRef(_)
        | Const::Global(_)
        | Const::ElemOps(_)
        | Const::ValueOps(_)
        | Const::CloneOf(_)
        | Const::ShareOf(_)
        | Const::PublishOf(_)
        | Const::AnyOps(_)
        | Const::BigIntSlot(_)
        | Const::IntlSlot(_) => "ptr".into(),
    }
}

/// Whether the entry point can still have work outstanding when its last
/// statement finishes, and so has to drain the event loop before it returns.
///
/// That one call is what keeps the poller, the thread pool and every I/O
/// surface reachable from `main`: a hello world linked forty-one kilobytes of
/// runtime it never entered, because `ts_run_loop` roots the lot. A program
/// with no coroutine and no helper that can leave something behind has nothing
/// to drain, and not making the call is what lets the linker drop it.
///
/// The test is inverted deliberately. A helper counts as scheduling unless it
/// is one of the families named here as pure, so a helper added later keeps
/// the loop until somebody has looked at it. The cost of being wrong the other
/// way is a program that exits before its callback runs, which is a divergence
/// rather than a slow build.
pub(crate) fn drains_loop(bodies: &[Body]) -> bool {
    // A coroutine parks and is resumed by the loop, so its presence settles it
    // whatever the body calls. So does a generator, which is driven the same
    // way.
    if bodies.iter().any(|b| b.is_async || b.is_generator || b.coroutine.is_some()) {
        return true;
    }
    for body in bodies {
        for blk in &body.blocks {
            let names = blk
                .stmts
                .iter()
                .filter_map(|s| match &s.kind {
                    StmtKind::Assign(_, RValue::Call { func: Callee::Runtime(n), .. })
                    | StmtKind::Eval(RValue::Call { func: Callee::Runtime(n), .. }) => Some(*n),
                    _ => None,
                })
                .chain(match &blk.term {
                    Term::Call { func: Callee::Runtime(n), .. } => Some(*n),
                    _ => None,
                });
            if names.into_iter().any(|n| !is_pure_helper(n)) {
                return true;
            }
            let has_native_loop = blk
                .stmts
                .iter()
                .any(|s| matches!(
                    &s.kind,
                    StmtKind::Assign(_, RValue::Call { func: Callee::Native(sig), .. })
                    | StmtKind::Eval(RValue::Call { func: Callee::Native(sig), .. })
                    if sig.flags.has(crate::ty::NativeFlags::LOOP)
                ))
                || matches!(
                    &blk.term,
                    Term::Call { func: Callee::Native(sig), .. }
                    if sig.flags.has(crate::ty::NativeFlags::LOOP)
                );
            if has_native_loop {
                return true;
            }
        }
    }
    false
}

/// Whether the program reaches a helper that builds an `unknown`.
///
/// The same shape as `drains_loop` and for the same reason: the answer is a
/// flag in the runtime table rather than a list here, so a helper added later
/// carries it on the line that declares it. Being wrong the permissive way
/// costs a hello world the element operations for a type it never holds; being
/// wrong the other way is a null pointer where the tags should be, which is
/// why the flag is checked by `abi-check` against the helpers that have one.
/// Every type the program puts in a described `unknown` box, sorted.
///
/// The id a box carries is this list's index, so the whole program's set has
/// to be known before the first one is written. That is what makes the
/// dispatch a switch the optimiser can see through rather than a table the
/// runtime walks.
/// Which blocks in `b` can reach a normal exit (`Return`, `Park`, `Yield`)
/// rather than only terminating in `Throw`, `Resume`, or `Unreachable`.
fn can_reach_normal_exit(b: &Body) -> Vec<bool> {
    let n = b.blocks.len();
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut can = vec![false; n];
    let mut work: Vec<usize> = Vec::new();
    for (i, blk) in b.blocks.iter().enumerate() {
        if matches!(blk.term, Term::Return(_) | Term::Park | Term::Yield { .. }) {
            can[i] = true;
            work.push(i);
        }
        for s in blk.term.successors() {
            if (s as usize) < n {
                preds[s as usize].push(i);
            }
        }
    }
    while let Some(cur) = work.pop() {
        for &p in &preds[cur] {
            if !can[p] {
                can[p] = true;
                work.push(p);
            }
        }
    }
    can
}

/// Blocks belonging to any cycle in `b`'s CFG (detected via RPO back-edges),
/// plus whether `b` has any loop at all.
fn loop_blocks(b: &Body) -> (Vec<bool>, bool) {
    let n = b.blocks.len();
    let mut rpo_pos = vec![usize::MAX; n];
    for (pos, id) in b.rpo().into_iter().enumerate() {
        if (id as usize) < n {
            rpo_pos[id as usize] = pos;
        }
    }
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut back_edges: Vec<(usize, usize)> = Vec::new();
    for (u, blk) in b.blocks.iter().enumerate() {
        if rpo_pos[u] == usize::MAX {
            continue;
        }
        for s in blk.term.successors() {
            let v = s as usize;
            if v < n && rpo_pos[v] != usize::MAX {
                preds[v].push(u);
                if rpo_pos[v] <= rpo_pos[u] {
                    back_edges.push((u, v));
                }
            }
        }
    }
    let mut in_loop = vec![false; n];
    if back_edges.is_empty() {
        return (in_loop, false);
    }
    let mut stack: Vec<usize> = Vec::new();
    for (tail, head) in back_edges {
        in_loop[head] = true;
        if !in_loop[tail] {
            in_loop[tail] = true;
            stack.push(tail);
        }
        while let Some(cur) = stack.pop() {
            if cur == head {
                continue;
            }
            for &p in &preds[cur] {
                if !in_loop[p] {
                    in_loop[p] = true;
                    stack.push(p);
                }
            }
        }
    }
    (in_loop, true)
}

pub(crate) fn described_types(
    bodies: &[Body],
    a: &crate::infer::Analysis,
    builder_fresh_descs: &[Ty],
) -> Vec<Ty> {
    // The checker's set as well as the emitted widenings. The two differ over
    // a value that reaches a box without a `SumNew` writing it, which is what
    // a caught exception is: it travels as the value and its counting
    // operations and is boxed in the runtime, where the id has to already
    // exist. A type in one and not the other costs an arm in three switches
    // and nothing else.
    let mut seen: BTreeSet<Ty> = BTreeSet::new();
    let properties = reaches_helper(bodies, |name| name.starts_with("ts_function_property_"));
    for body in bodies {
        for blk in &body.blocks {
            for st in &blk.stmts {
                let rv = match &st.kind {
                    StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
                    _ => continue,
                };
                if properties && matches!(rv, RValue::Closure { function_kind: crate::ty::FunctionKind::Ordinary, .. })
                    && let StmtKind::Assign(Place::Local(local), _) = &st.kind
                {
                    seen.insert(body.ty_of(*local).clone());
                }
                if let RValue::SumNew { desc: Some(t), .. } = rv {
                    seen.insert(t.clone());
                }
            }
        }
    }
    // The builder's ids come first and in its exact order
    // (`Analysis::described_ids` followed by `Builder::fresh_descs`), because
    // `RValue::DescId` switches index directly into both prefixes. Any
    // remaining types only observed after building (such as
    // `ts_function_property_` closures) go after them with their descendants.
    let mut ids = a.described_ids();
    let mut id_set: rustc_hash::FxHashSet<Ty> = ids.iter().cloned().collect();
    for ty in builder_fresh_descs {
        if id_set.insert(ty.clone()) {
            ids.push(ty.clone());
        }
    }
    let fresh: Vec<Ty> = seen.into_iter().filter(|ty| !id_set.contains(ty)).collect();
    for ty in crate::infer::with_descendants(a, fresh) {
        if id_set.insert(ty.clone()) {
            ids.push(ty);
        }
    }
    ids
}

fn ty_eq_hash(t: &Ty) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = rustc_hash::FxHasher::default();
    t.hash(&mut h);
    h.finish()
}

/// The symbol for one question asked of a described box.
fn desc_is_symbol(ask: &crate::mir::DescAsk, tag: u8) -> String {
    match ask {
        crate::mir::DescAsk::Class(c) => format!("ts.desc.is.{c}.{tag}"),
        crate::mir::DescAsk::Exact(t) => format!(
            "ts.desc.exact.{}.{:016x}.{tag}",
            sanitise_ty(&format!("{t}")),
            ty_eq_hash(t),
        ),
        crate::mir::DescAsk::ArrayBufferView => format!("ts.desc.arraybuffer.view.{tag}"),
        // Through `sanitise_ty` because a builtin that carries a type spells
        // itself with angle brackets, which is not a symbol.
        crate::mir::DescAsk::Builtin(t) => format!(
            "ts.desc.is.builtin.{}.{:016x}.{tag}",
            sanitise_ty(&format!("{t}")),
            ty_eq_hash(t),
        ),
        crate::mir::DescAsk::Word(w) => format!("ts.desc.word.is.{w}.{tag}"),
    }
}

pub(crate) fn builds_unknown(bodies: &[Body]) -> bool {
    reaches_helper(bodies, |n| {
        crate::rt::find(n).is_some_and(|r| r.flags.has(crate::rt::Flag::UNKNOWN))
    })
}

/// Whether the program registers a closure `node:sqlite` will call back into,
/// which is the one thing that needs the cell encoding at run time.
pub(crate) fn builds_sql_cell(bodies: &[Body]) -> bool {
    reaches_helper(bodies, |n| {
        crate::rt::find(n).is_some_and(|r| r.flags.has(crate::rt::Flag::SQLCELL))
    })
}

/// The type of every clone a body asks for, which is every `Const::CloneOf`:
/// each is an argument to the runtime helper that makes the copy.
fn clone_roots_in(bodies: &[Body]) -> Vec<Ty> {
    let mut out = Vec::new();
    for body in bodies {
        for blk in &body.blocks {
            let calls = blk
                .stmts
                .iter()
                .filter_map(|s| match &s.kind {
                    StmtKind::Assign(_, RValue::Call { args, .. }) | StmtKind::Eval(RValue::Call { args, .. }) => {
                        Some(args)
                    }
                    _ => None,
                })
                .chain(match &blk.term {
                    Term::Call { args, .. } => Some(args),
                    _ => None,
                });
            for args in calls {
                for a in args {
                    if let Operand::Const(Const::CloneOf(t)) = a {
                        out.push(t.inner().clone());
                    }
                }
            }
        }
    }
    out
}

/// Whether any body calls a runtime helper this says yes to.
///
/// Three questions have the same shape -- does the program build an
/// `unknown`, does it set `process.exitCode`, does it leave work on the loop
/// -- and each used to walk the blocks itself.
pub(crate) fn reaches_helper(bodies: &[Body], want: impl Fn(&str) -> bool) -> bool {
    bodies.iter().any(|body| {
        body.blocks.iter().any(|blk| {
            blk.stmts
                .iter()
                .filter_map(|s| match &s.kind {
                    StmtKind::Assign(_, RValue::Call { func: Callee::Runtime(n), .. })
                    | StmtKind::Eval(RValue::Call { func: Callee::Runtime(n), .. }) => Some(*n),
                    _ => None,
                })
                .chain(match &blk.term {
                    Term::Call { func: Callee::Runtime(n), .. } => Some(*n),
                    _ => None,
                })
                .any(&want)
        })
    })
}

/// Whether a helper can leave work on the loop, from the table rather than
/// from the shape of its name.
///
/// A prefix list was the first attempt and it was wrong within the hour:
/// `ts_set_` was meant for `Set.prototype` and swallowed `ts_set_timeout`, so
/// a program with a timer dropped the loop and never ran its callback. The
/// table carries the answer per helper and `abi-check` holds it against which
/// runtime unit defines each one.
fn is_pure_helper(name: &str) -> bool {
    crate::rt::find(name).is_some_and(|r| !r.flags.has(crate::rt::Flag::LOOP))
}

/// The hash a table looks a string up by, computed where the bytes are known.
///
/// It has to be the number `hash_bytes` in `runtime/collections.c` answers for
/// the same bytes, because a literal carries this one and everything else
/// computes that one, and a table cannot have two opinions about where a key
/// lives. `runtime/tests/hash.c` and `hash_agrees_with_the_runtime` below hold
/// the two against the same vectors.
///
/// Zero is what "not known" means in a string's cached hash, so it is never
/// answered.
pub fn str_hash(bytes: &[u8]) -> u32 {
    const S0: u64 = 0xa076_1d64_78bd_642f;
    const S1: u64 = 0xe703_7ed1_a0b4_28db;
    const S2: u64 = 0x8ebc_6af0_9c88_c6e3;
    fn rd8(p: &[u8]) -> u64 {
        u64::from_le_bytes(p[..8].try_into().expect("eight bytes"))
    }
    fn rd4(p: &[u8]) -> u64 {
        u64::from(u32::from_le_bytes(p[..4].try_into().expect("four bytes")))
    }
    fn mumfold(a: u64, b: u64) -> u64 {
        let r = u128::from(a).wrapping_mul(u128::from(b));
        (r as u64) ^ ((r >> 64) as u64)
    }
    let n = bytes.len();
    let (mut a, b);
    if n >= 8 {
        a = rd8(bytes);
        b = rd8(&bytes[n - 8..]);
        if n > 16 {
            let mut seed = S0;
            let mut q = 0usize;
            let mut left = n;
            while left > 16 {
                seed = mumfold(rd8(&bytes[q..]) ^ S1, rd8(&bytes[q + 8..]) ^ seed);
                q += 16;
                left -= 16;
            }
            a ^= seed;
        }
    } else if n >= 4 {
        a = rd4(bytes);
        b = rd4(&bytes[n - 4..]);
    } else if n > 0 {
        a = (u64::from(bytes[0]) << 16)
            | (u64::from(bytes[n >> 1]) << 8)
            | u64::from(bytes[n - 1]);
        b = 0;
    } else {
        a = 0;
        b = 0;
    }
    let h = mumfold(a ^ S1, b ^ (S2.wrapping_add(n as u64)));
    let h = mumfold(h ^ S0, n as u64);
    let out = (h ^ (h >> 32)) as u32;
    if out == 0 { 1 } else { out }
}

/// Whether a pointer-shaped optional is absent, by whichever of the two
/// absences its type admits.
fn napi_absent_test(o: &mut String, t: &mut usize, v: &str, n: crate::ty::Nullish) -> String {
    let mut acc: Option<String> = None;
    for what in [n.undef.then_some("null"), n.null.then_some(NULL_VALUE)].into_iter().flatten() {
        let one = napi_tmp(o, t, format!("icmp eq ptr {v}, {what}"));
        acc = Some(match acc {
            None => one,
            Some(prev) => napi_tmp(o, t, format!("or i1 {prev}, {one}")),
        });
    }
    acc.expect("an optional admits at least one absence")
}

/// Which of `napi_typedarray_type` a view is, or the `Buffer` tag: node's own
/// `Buffer` is a `Uint8Array` with a name, and Node-API keeps them apart.
/// The numbers are `runtime/napi.h`'s and nothing may reorder them.
fn napi_bytes_kind(p: crate::ty::Prim) -> i32 {
    use crate::ty::Prim;
    match p {
        Prim::U8B => 64,
        Prim::I8 => 0,
        Prim::U8 => 1,
        Prim::U8C => 2,
        Prim::I16 => 3,
        Prim::U16 => 4,
        Prim::I32 => 5,
        Prim::U32 => 6,
        Prim::F32 => 7,
        Prim::F64 => 8,
        Prim::I64 => 9,
        Prim::U64 => 10,
        Prim::F16 => 11,
    }
}

/// A `TsArray` field by index, as a pointer.
fn napi_field(o: &mut String, t: &mut usize, v: &str, at: u32) -> String {
    napi_tmp(o, t, format!("getelementptr inbounds %TsArray, ptr {v}, i32 0, i32 {at}"))
}

/// One numbered temporary in a wrapper, which is written out of a walk rather
/// than out of the MIR and so has no register allocator of its own.
/// Which `TS_NV_*` a value of this type arrives under, which is what a union
/// switches on coming back.
///
/// `None` for a type this boundary has no tag for at all, and the reason a
/// union naming one is refused at the import: two members answering the same
/// tag would be a switch with two cases on one value, which is a wrong answer
/// rather than a slow one.
use crate::ty::napi_value_tag;

fn napi_tmp(o: &mut String, t: &mut usize, line: String) -> String {
    use std::fmt::Write as _;
    *t += 1;
    let name = format!("%t{t}");
    let _ = writeln!(o, "  {name} = {line}");
    name
}

fn escape(bytes: &[u8]) -> String {
    let mut s = String::new();
    for &b in bytes {
        if b.is_ascii_graphic() && b != b'"' && b != b'\\' {
            s.push(b as char);
        } else {
            let _ = write!(s, "\\{b:02X}");
        }
    }
    s
}

/// The layouts every module carries. `rt::check_layouts` compares these
/// against the C the runtime compiles to, because both describe the same bytes.
pub const PRELUDE: &str = r#"
%TsString = type { i32, i32, i64, ptr, ptr, ptr, i64, i32, i32 }
%TsClosure = type { ptr, ptr, ptr, ptr, ptr, i32, i32 }
%TsArray = type { i32, i32, i64, i64, i64, ptr, ptr, ptr }

; An array's payload is uniform and not laid out here, so releasing one walks
; the elements through the pair of counting operations its element type has.
; The runtime defines one constant per type it builds arrays of.
; Each one is declared where it is used rather than listed here, because a
; list here drifted from the uses and produced IR naming a symbol the module
; had never heard of.
%TsElemOps = type { ptr, ptr, i32, i32, i64, i64 }
%TsIface = type { ptr, ptr }

; The bytes an `ArrayBuffer` owns, and the wasm memory that is one under a
; surface of its own. Both are here rather than reached through a helper
; because a wasm load reads the length and the data pointer on every access,
; and a call for each would cost more than the access.
%TsBuffer = type { i32, i32, i64, i64, ptr, ptr, i64, i64, i32, i32, i32, i32, ptr, ptr, ptr }
%TsWasmMemory = type { i32, i32, ptr, i64 }
%TsWasmTable = type { ptr, ptr, ptr, i64, i64, i32 }

; `undefined` is the null pointer and `null` is this singleton, so the two
; compare unequal exactly as they do in JavaScript. It is shaped like a string
; with a count of zero, because a counted local of type `T | null` can hold it
; and releasing it has to be a no-op rather than a write through a one-byte
; global.
; A counted `T | null` can hold this, and a compiler-laid-out value keeps its
; count in the eight bytes before the pointer, so those eight bytes have to
; exist and read as zero. Zero is persistent, so releasing null does nothing.
@ts.null.blk = internal unnamed_addr global { [8 x i8], %TsString } { [8 x i8] zeroinitializer, %TsString { i32 0, i32 0, i64 0, ptr null, ptr null, ptr null, i64 0, i32 0, i32 0 } }, align 16
; `false` and `true` inside a sum. Zero throughout, so a count read at either
; offset says persistent and neither is ever freed or counted.
@ts.false.blk = internal unnamed_addr global { [8 x i8], [16 x i8] } zeroinitializer, align 16
@ts.true.blk = internal unnamed_addr global { [8 x i8], [16 x i8] } zeroinitializer, align 16
; The two boxes a `boolean | undefined` points at, false and then true, each a
; plain object's header with a count of zero and its value after it. Persistent,
; so neither is counted or freed, and a boolean read out of an array or an
; option costs no allocation.
@ts.bool.box = internal unnamed_addr global [2 x { i32, i32, i64 }] [{ i32, i32, i64 } { i32 0, i32 79, i64 0 }, { i32, i32, i64 } { i32 0, i32 79, i64 1 }], align 16
"#;

/// `s[i]` as one function in the module, so it inlines into the caller.
///
/// The fields it reads are `%TsString`'s, which this file also declares: the
/// bytes at 3, the length at 2 and the UTF-16 length at 6. A string whose two
/// lengths agree is all ASCII, so the index is the byte offset and the
/// character is one of the shared ones. Everything else is the runtime's.
fn str_index_thunk() -> String {
    // Two forms, because an index is usually a loop counter held as an integer
    // and turning it into a double to turn it back cost more than the load it
    // guards.
    let int_form = "\ndefine internal ptr @ts.str.index.i(ptr noundef %s, i64 %k) #0 {\nentry:\n  \
     %lenp = getelementptr inbounds %TsString, ptr %s, i32 0, i32 2\n  \
     %len = load i64, ptr %lenp\n  \
     %u16p = getelementptr inbounds %TsString, ptr %s, i32 0, i32 6\n  \
     %u16 = load i64, ptr %u16p\n  \
     %flat = icmp eq i64 %len, %u16\n  \
     %datap = getelementptr inbounds %TsString, ptr %s, i32 0, i32 3\n  \
     %data = load ptr, ptr %datap\n  \
     %has = icmp ne ptr %data, null\n  \
     %inside = icmp ult i64 %k, %len\n  \
     %a1 = and i1 %flat, %has\n  \
     %ok = and i1 %a1, %inside\n  \
     br i1 %ok, label %fast, label %slow\nfast:\n  \
     %bp = getelementptr inbounds i8, ptr %data, i64 %k\n  \
     %b = load i8, ptr %bp\n  \
     %z = zext i8 %b to i64\n  \
     %ascii = icmp ult i64 %z, 128\n  \
     br i1 %ascii, label %shared, label %slow\nshared:\n  \
     %c = getelementptr inbounds [128 x %TsString], ptr @tsi_ascii_strs, i64 0, i64 %z\n  \
     ret ptr %c\nslow:\n  \
     %d = sitofp i64 %k to double\n  \
     %r = call ptr @ts_str_index(ptr %s, double %d)\n  ret ptr %r\n}\n";
    let double_form = "\ndefine internal ptr @ts.str.index(ptr noundef %s, double %i) #0 {\nentry:\n  \
     %k = call i64 @llvm.fptosi.sat.i64.f64(double %i)\n  \
     %back = sitofp i64 %k to double\n  \
     %whole = fcmp oeq double %back, %i\n  \
     %lenp = getelementptr inbounds %TsString, ptr %s, i32 0, i32 2\n  \
     %len = load i64, ptr %lenp\n  \
     %u16p = getelementptr inbounds %TsString, ptr %s, i32 0, i32 6\n  \
     %u16 = load i64, ptr %u16p\n  \
     %flat = icmp eq i64 %len, %u16\n  \
     %datap = getelementptr inbounds %TsString, ptr %s, i32 0, i32 3\n  \
     %data = load ptr, ptr %datap\n  \
     %has = icmp ne ptr %data, null\n  \
     %lo = icmp sge i64 %k, 0\n  \
     %hi = icmp slt i64 %k, %len\n  \
     %a1 = and i1 %whole, %flat\n  \
     %a2 = and i1 %a1, %has\n  \
     %a3 = and i1 %a2, %lo\n  \
     %ok = and i1 %a3, %hi\n  \
     br i1 %ok, label %fast, label %slow\nfast:\n  \
     %bp = getelementptr inbounds i8, ptr %data, i64 %k\n  \
     %b = load i8, ptr %bp\n  \
     %z = zext i8 %b to i64\n  \
     %ascii = icmp ult i64 %z, 128\n  \
     br i1 %ascii, label %shared, label %slow\nshared:\n  \
     %c = getelementptr inbounds [128 x %TsString], ptr @tsi_ascii_strs, i64 0, i64 %z\n  \
     ret ptr %c\nslow:\n  \
     %r = call ptr @ts_str_index(ptr %s, double %i)\n  ret ptr %r\n}\n";
    format!("{int_form}{double_form}")
}

/// `s.charCodeAt(i)` as an inlineable ASCII fast-path thunk, matching
/// `runtime/text.c::ts_str_char_code_at`: flat strings with `len == u16len`
/// are pure ASCII, so the byte at `data[k]` is the exact UTF-16 code unit.
fn str_char_code_at_thunk() -> String {
    let int_form = "\ndefine internal double @ts.str.char_code_at.i(ptr noundef %s, i64 %k) #0 {\nentry:\n  \
     %lenp = getelementptr inbounds %TsString, ptr %s, i32 0, i32 2\n  \
     %len = load i64, ptr %lenp\n  \
     %u16p = getelementptr inbounds %TsString, ptr %s, i32 0, i32 6\n  \
     %u16 = load i64, ptr %u16p\n  \
     %flat = icmp eq i64 %len, %u16\n  \
     %datap = getelementptr inbounds %TsString, ptr %s, i32 0, i32 3\n  \
     %data = load ptr, ptr %datap\n  \
     %has = icmp ne ptr %data, null\n  \
     %inside = icmp ult i64 %k, %len\n  \
     %a1 = and i1 %flat, %has\n  \
     %ok = and i1 %a1, %inside\n  \
     br i1 %ok, label %fast, label %slow\nfast:\n  \
     %bp = getelementptr inbounds i8, ptr %data, i64 %k\n  \
     %b = load i8, ptr %bp\n  \
     %d = uitofp i8 %b to double\n  \
     ret double %d\nslow:\n  \
     %fd = sitofp i64 %k to double\n  \
     %r = call double @ts_str_char_code_at(ptr %s, double %fd)\n  ret double %r\n}\n";
    let double_form = "\ndefine internal double @ts.str.char_code_at(ptr noundef %s, double %i) #0 {\nentry:\n  \
     %k = call i64 @llvm.fptosi.sat.i64.f64(double %i)\n  \
     %back = sitofp i64 %k to double\n  \
     %whole = fcmp oeq double %back, %i\n  \
     %lenp = getelementptr inbounds %TsString, ptr %s, i32 0, i32 2\n  \
     %len = load i64, ptr %lenp\n  \
     %u16p = getelementptr inbounds %TsString, ptr %s, i32 0, i32 6\n  \
     %u16 = load i64, ptr %u16p\n  \
     %flat = icmp eq i64 %len, %u16\n  \
     %datap = getelementptr inbounds %TsString, ptr %s, i32 0, i32 3\n  \
     %data = load ptr, ptr %datap\n  \
     %has = icmp ne ptr %data, null\n  \
     %lo = icmp sge i64 %k, 0\n  \
     %hi = icmp slt i64 %k, %len\n  \
     %a1 = and i1 %whole, %flat\n  \
     %a2 = and i1 %a1, %has\n  \
     %a3 = and i1 %a2, %lo\n  \
     %ok = and i1 %a3, %hi\n  \
     br i1 %ok, label %fast, label %slow\nfast:\n  \
     %bp = getelementptr inbounds i8, ptr %data, i64 %k\n  \
     %b = load i8, ptr %bp\n  \
     %d = uitofp i8 %b to double\n  \
     ret double %d\nslow:\n  \
     %r = call double @ts_str_char_code_at(ptr %s, double %i)\n  ret double %r\n}\n";
    format!("{int_form}{double_form}")
}

fn promote_inline_block(trace_len: usize) -> String {
    format!(
        "promote:\n  \
         %orcp = getelementptr inbounds i8, ptr %obj, i64 -8\n  \
         %orc = load i32, ptr %orcp\n  \
         %orc_pos = icmp sgt i32 %orc, 0\n  \
         br i1 %orc_pos, label %prom_chk, label %done\n\
         prom_chk:\n  \
         %otag = and i32 %ok, 255\n  \
         %o_plain = icmp eq i32 %otag, {TS_OBJ_PLAIN}\n  \
         %oid0 = lshr i32 %ok, 8\n  \
         %oid = and i32 %oid0, 524287\n  \
         %oinb = icmp ult i32 %oid, {trace_len}\n  \
         %o_ok = and i1 %o_plain, %oinb\n  \
         br i1 %o_ok, label %prom_rel, label %done\n\
         prom_rel:\n  \
         %oid64 = zext i32 %oid to i64\n  \
         %relp = getelementptr inbounds {{ ptr, ptr, i64, ptr, i32, i32 }}, ptr @tsi_trace_table, i64 %oid64, i32 1\n  \
         %rel = load ptr, ptr %relp\n  \
         %has_rel = icmp ne ptr %rel, null\n  \
         br i1 %has_rel, label %prom_set, label %done\n\
         prom_set:\n  \
         %nk = or i32 %ok, {TS_TRACED}\n  \
         store i32 %nk, ptr %okp\n  \
         ret void\n"
    )
}

fn promote_unk_thunk(trace_len: usize) -> String {
    let promote = promote_inline_block(trace_len);
    format!(
        "\ndefine internal void @ts.promote.unk(ptr noundef %obj, ptr %val, i32 %child) noinline #0 {{\n\
         entry:\n  \
         %okp = getelementptr inbounds i8, ptr %obj, i64 -4\n  \
         %ok = load i32, ptr %okp\n  \
         %otr = and i32 %ok, {TS_TRACED}\n  \
         %already = icmp ne i32 %otr, 0\n  \
         br i1 %already, label %done, label %chk_slot\n\
         chk_slot:\n  \
         %zi = ptrtoint ptr %val to i64\n  \
         %tag64 = and i64 %zi, 7\n  \
         %tag = trunc i64 %tag64 to i32\n  \
         %sh = shl i32 %tag, 1\n  \
         %sh2 = add i32 %sh, 2\n  \
         %ck0 = lshr i32 %child, %sh2\n  \
         %ck = and i32 %ck0, 3\n  \
         %is_obj = icmp eq i32 %ck, 1\n  \
         br i1 %is_obj, label %chk_bare, label %slow\n\
         chk_bare:\n  \
         %barei = and i64 %zi, -8\n  \
         %bare_z = icmp eq i64 %barei, 0\n  \
         br i1 %bare_z, label %done, label %chk_val\n\
         chk_val:\n  \
         %bare = inttoptr i64 %barei to ptr\n  \
         %vkp = getelementptr inbounds i8, ptr %bare, i64 -4\n  \
         %vk = load i32, ptr %vkp\n  \
         %vtag = and i32 %vk, 255\n  \
         %vtr = and i32 %vk, {TS_TRACED}\n  \
         %vtr_nz = icmp ne i32 %vtr, 0\n  \
         br i1 %vtr_nz, label %chk_traced, label %chk_plain\n\
         chk_traced:\n  \
         %is_plain_tr = icmp eq i32 %vtag, {TS_OBJ_PLAIN}\n  \
         br i1 %is_plain_tr, label %chk_vrc, label %slow\n\
         chk_vrc:\n  \
         %vrcp = getelementptr inbounds i8, ptr %bare, i64 -8\n  \
         %vrc = load i32, ptr %vrcp\n  \
         %vrc_pos = icmp sgt i32 %vrc, 0\n  \
         br i1 %vrc_pos, label %promote, label %done\n\
         chk_plain:\n  \
         %is_plain = icmp eq i32 %vtag, {TS_OBJ_PLAIN}\n  \
         br i1 %is_plain, label %chk_imm, label %slow\n\
         chk_imm:\n  \
         %vid0 = lshr i32 %vk, 8\n  \
         %vid = and i32 %vid0, 524287\n  \
         %inb = icmp ult i32 %vid, {trace_len}\n  \
         br i1 %inb, label %chk_flags, label %slow\n\
         chk_flags:\n  \
         %vid64 = zext i32 %vid to i64\n  \
         %fp = getelementptr inbounds {{ ptr, ptr, i64, ptr, i32, i32 }}, ptr @tsi_trace_table, i64 %vid64, i32 5\n  \
         %flags = load i32, ptr %fp\n  \
         %imm = and i32 %flags, 1\n  \
         %is_imm = icmp ne i32 %imm, 0\n  \
         br i1 %is_imm, label %done, label %slow\n\
         {promote}\
         slow:\n  \
         tail call void @ts_obj_promote_if_cyclic(ptr %obj, ptr %val, i32 %child)\n  \
         ret void\n\
         done:\n  \
         ret void\n\
         }}\n"
    )
}

fn promote_obj_thunk(trace_len: usize) -> String {
    let promote = promote_inline_block(trace_len);
    format!(
        "\ndefine internal void @ts.promote.obj(ptr noundef %obj, ptr %val, i32 %child) noinline #0 {{\n\
         entry:\n  \
         %isnull = icmp eq ptr %val, null\n  \
         br i1 %isnull, label %done, label %chk_obj\n\
         chk_obj:\n  \
         %okp = getelementptr inbounds i8, ptr %obj, i64 -4\n  \
         %ok = load i32, ptr %okp\n  \
         %otr = and i32 %ok, {TS_TRACED}\n  \
         %already = icmp ne i32 %otr, 0\n  \
         br i1 %already, label %done, label %chk_val\n\
         chk_val:\n  \
         %vkp = getelementptr inbounds i8, ptr %val, i64 -4\n  \
         %vk = load i32, ptr %vkp\n  \
         %vtag = and i32 %vk, 255\n  \
         %vtr = and i32 %vk, {TS_TRACED}\n  \
         %vtr_nz = icmp ne i32 %vtr, 0\n  \
         br i1 %vtr_nz, label %chk_traced, label %chk_plain\n\
         chk_traced:\n  \
         %is_plain_tr = icmp eq i32 %vtag, {TS_OBJ_PLAIN}\n  \
         br i1 %is_plain_tr, label %chk_vrc, label %slow\n\
         chk_vrc:\n  \
         %vrcp = getelementptr inbounds i8, ptr %val, i64 -8\n  \
         %vrc = load i32, ptr %vrcp\n  \
         %vrc_pos = icmp sgt i32 %vrc, 0\n  \
         br i1 %vrc_pos, label %promote, label %done\n\
         chk_plain:\n  \
         %is_plain = icmp eq i32 %vtag, {TS_OBJ_PLAIN}\n  \
         br i1 %is_plain, label %chk_imm, label %slow\n\
         chk_imm:\n  \
         %vid0 = lshr i32 %vk, 8\n  \
         %vid = and i32 %vid0, 524287\n  \
         %inb = icmp ult i32 %vid, {trace_len}\n  \
         br i1 %inb, label %chk_flags, label %slow\n\
         chk_flags:\n  \
         %vid64 = zext i32 %vid to i64\n  \
         %fp = getelementptr inbounds {{ ptr, ptr, i64, ptr, i32, i32 }}, ptr @tsi_trace_table, i64 %vid64, i32 5\n  \
         %flags = load i32, ptr %fp\n  \
         %imm = and i32 %flags, 1\n  \
         %is_imm = icmp ne i32 %imm, 0\n  \
         br i1 %is_imm, label %done, label %slow\n\
         {promote}\
         slow:\n  \
         tail call void @ts_obj_promote_if_cyclic(ptr %obj, ptr %val, i32 %child)\n  \
         ret void\n\
         done:\n  \
         ret void\n\
         }}\n"
    )
}

fn promote_head_thunk(trace_len: usize) -> String {
    let promote = promote_inline_block(trace_len);
    format!(
        "\ndefine internal void @ts.promote.head(ptr noundef %obj, ptr %val, i32 %child) noinline #0 {{\n\
         entry:\n  \
         %isnull = icmp eq ptr %val, null\n  \
         br i1 %isnull, label %done, label %chk_obj\n\
         chk_obj:\n  \
         %okp = getelementptr inbounds i8, ptr %obj, i64 -4\n  \
         %ok = load i32, ptr %okp\n  \
         %otr = and i32 %ok, {TS_TRACED}\n  \
         %already = icmp ne i32 %otr, 0\n  \
         br i1 %already, label %done, label %chk_val\n\
         chk_val:\n  \
         %vrc = load i32, ptr %val\n  \
         %vrc_pos = icmp sgt i32 %vrc, 0\n  \
         br i1 %vrc_pos, label %chk_vk, label %done\n\
         chk_vk:\n  \
         %vkp = getelementptr inbounds i8, ptr %val, i64 4\n  \
         %vk = load i32, ptr %vkp\n  \
         %vtr = and i32 %vk, {TS_TRACED}\n  \
         %vtr_nz = icmp ne i32 %vtr, 0\n  \
         br i1 %vtr_nz, label %promote, label %slow\n\
         {promote}\
         slow:\n  \
         tail call void @ts_obj_promote_if_cyclic(ptr %obj, ptr %val, i32 %child)\n  \
         ret void\n\
         done:\n  \
         ret void\n\
         }}\n"
    )
}

fn arr_unk_get_thunk(
    fn_name: &str,
    cold_name: &str,
    ptr_bytes: u64,
    counted: u8,
    num_inline: bool,
    num_tag: Option<u8>,
) -> String {
    let cmp = if num_inline { "icmp sgt" } else { "icmp ne" };
    let dup_part = if counted < 8 {
        format!(
            "  %vi = ptrtoint ptr %v to i64\n  \
             %vptr = {cmp} i64 %vi, 0\n  \
             br i1 %vptr, label %dup_tag, label %ret\n\
             dup_tag:\n  \
             %vtag = and i64 %vi, 7\n  \
             %vcnt = icmp uge i64 %vtag, {counted}\n  \
             br i1 %vcnt, label %dup, label %ret, !prof !{MD_WARM}\n\
             dup:\n  \
             call void @ts.dup.Unknown(ptr %v)\n  \
             br label %ret\n\
             ret:\n  \
             ret ptr %v\n"
        )
    } else {
        "  ret ptr %v\n".to_string()
    };
    let (miss_label, num_fast_blocks) = if let Some(tag) = num_tag.filter(|_| num_inline) {
        let inline_mask = i64::MIN | i64::from(tag);
        (
            "%chk_num",
            format!(
                "chk_num:\n  \
                 %base_ok = and i1 %not_view, %g2\n  \
                 %is_f64 = icmp eq ptr %eops, @ts_elem_f64\n  \
                 %f64_fast = and i1 %base_ok, %is_f64\n  \
                 br i1 %f64_fast, label %hit_f64, label %chk_int\n\
                 hit_f64:\n  \
                 %fdatap = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 5\n  \
                 %fdata = load ptr, ptr %fdatap\n  \
                 %fep = getelementptr inbounds i64, ptr %fdata, i64 %i\n  \
                 %fbits = load i64, ptr %fep\n  \
                 %flo = and i64 %fbits, 15\n  \
                 %finl = icmp eq i64 %flo, 0\n  \
                 br i1 %finl, label %ret_num, label %cold, !prof !{MD_WARM}\n\
                 chk_int:\n  \
                 %is_int = icmp eq ptr %eops, @ts_elem_int\n  \
                 %int_fast = and i1 %base_ok, %is_int\n  \
                 br i1 %int_fast, label %hit_int, label %cold\n\
                 hit_int:\n  \
                 %idatap = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 5\n  \
                 %idata = load ptr, ptr %idatap\n  \
                 %iep = getelementptr inbounds i64, ptr %idata, i64 %i\n  \
                 %iraw = load i64, ptr %iep\n  \
                 %idbl = sitofp i64 %iraw to double\n  \
                 %ibits = bitcast double %idbl to i64\n  \
                 %ilo = and i64 %ibits, 15\n  \
                 %iinl = icmp eq i64 %ilo, 0\n  \
                 br i1 %iinl, label %ret_num, label %cold, !prof !{MD_WARM}\n\
                 ret_num:\n  \
                 %nbits = phi i64 [ %fbits, %hit_f64 ], [ %ibits, %hit_int ]\n  \
                 %nsh = lshr i64 %nbits, 1\n  \
                 %nword = or i64 %nsh, {inline_mask}\n  \
                 %nptr = inttoptr i64 %nword to ptr\n  \
                 ret ptr %nptr\n"
            ),
        )
    } else {
        ("%cold", String::new())
    };
    format!(
        "\ndefine internal ptr @{fn_name}(ptr %a, i64 %i) alwaysinline #1 {{\n\
         entry:\n  \
         %isnull = icmp eq ptr %a, null\n  \
         br i1 %isnull, label %cold, label %chk, !prof !{MD_COLD}\n\
         chk:\n  \
         %kp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 1\n  \
         %kind = load i32, ptr %kp\n  \
         %vbit = and i32 %kind, 8192\n  \
         %not_view = icmp eq i32 %vbit, 0\n  \
         %eopsp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 6\n  \
         %eops = load ptr, ptr %eopsp\n  \
         %is_unk = icmp eq ptr %eops, @ts.eops.Unknown\n  \
         %esp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 4\n  \
         %es = load i64, ptr %esp\n  \
         %is_ptr = icmp eq i64 %es, {ptr_bytes}\n  \
         %lenp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 2\n  \
         %len = load i64, ptr %lenp\n  \
         %inb = icmp ult i64 %i, %len\n  \
         %g1 = and i1 %not_view, %is_unk\n  \
         %g2 = and i1 %is_ptr, %inb\n  \
         %fast = and i1 %g1, %g2\n  \
         br i1 %fast, label %hit, label {miss_label}, !prof !{MD_WARM}\n\
         hit:\n  \
         %datap = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 5\n  \
         %data = load ptr, ptr %datap\n  \
         %ep = getelementptr inbounds ptr, ptr %data, i64 %i\n  \
         %v = load ptr, ptr %ep\n\
         {dup_part}\
         {num_fast_blocks}\
         cold:\n  \
         %r = call ptr @{cold_name}(ptr %a, i64 %i)\n  \
         ret ptr %r\n\
         }}\n"
    )
}

fn arr_unk_set_thunk(
    fn_name: &str,
    cold_name: &str,
    ptr_bytes: u64,
    counted: u8,
    num_inline: bool,
) -> String {
    let cmp = if num_inline { "icmp sgt" } else { "icmp ne" };
    let (ow_body, ap_body) = if counted < 8 {
        (
            format!(
                "  %vi1 = ptrtoint ptr %v to i64\n  \
                 %vptr1 = {cmp} i64 %vi1, 0\n  \
                 br i1 %vptr1, label %ow_vtag, label %ow_store\n\
                 ow_vtag:\n  \
                 %vtag1 = and i64 %vi1, 7\n  \
                 %vcnt1 = icmp uge i64 %vtag1, {counted}\n  \
                 br i1 %vcnt1, label %ow_dup, label %ow_store, !prof !{MD_WARM}\n\
                 ow_dup:\n  \
                 call void @ts.dup.Unknown(ptr %v)\n  \
                 br label %ow_store\n\
                 ow_store:\n  \
                 %datap1 = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 5\n  \
                 %data1 = load ptr, ptr %datap1\n  \
                 %ep1 = getelementptr inbounds ptr, ptr %data1, i64 %i\n  \
                 %old = load ptr, ptr %ep1\n  \
                 store ptr %v, ptr %ep1\n  \
                 %oi = ptrtoint ptr %old to i64\n  \
                 %optr = {cmp} i64 %oi, 0\n  \
                 br i1 %optr, label %ow_otag, label %done\n\
                 ow_otag:\n  \
                 %otag = and i64 %oi, 7\n  \
                 %ocnt = icmp uge i64 %otag, {counted}\n  \
                 br i1 %ocnt, label %ow_drop, label %done, !prof !{MD_WARM}\n\
                 ow_drop:\n  \
                 call void @ts.drop.Unknown(ptr %old)\n  \
                 ret void\n"
            ),
            format!(
                "  %vi2 = ptrtoint ptr %v to i64\n  \
                 %vptr2 = {cmp} i64 %vi2, 0\n  \
                 br i1 %vptr2, label %ap_vtag, label %ap_store\n\
                 ap_vtag:\n  \
                 %vtag2 = and i64 %vi2, 7\n  \
                 %vcnt2 = icmp uge i64 %vtag2, {counted}\n  \
                 br i1 %vcnt2, label %ap_dup, label %ap_store, !prof !{MD_WARM}\n\
                 ap_dup:\n  \
                 call void @ts.dup.Unknown(ptr %v)\n  \
                 br label %ap_store\n\
                 ap_store:\n  \
                 %datap2 = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 5\n  \
                 %data2 = load ptr, ptr %datap2\n  \
                 %ep2 = getelementptr inbounds ptr, ptr %data2, i64 %len\n  \
                 store ptr %v, ptr %ep2\n  \
                 %nlen = add i64 %len, 1\n  \
                 store i64 %nlen, ptr %lenp\n  \
                 ret void\n"
            ),
        )
    } else {
        (
            "  %datap1 = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 5\n  \
             %data1 = load ptr, ptr %datap1\n  \
             %ep1 = getelementptr inbounds ptr, ptr %data1, i64 %i\n  \
             store ptr %v, ptr %ep1\n  \
             ret void\n"
                .to_string(),
            "  %datap2 = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 5\n  \
             %data2 = load ptr, ptr %datap2\n  \
             %ep2 = getelementptr inbounds ptr, ptr %data2, i64 %len\n  \
             store ptr %v, ptr %ep2\n  \
             %nlen = add i64 %len, 1\n  \
             store i64 %nlen, ptr %lenp\n  \
             ret void\n"
                .to_string(),
        )
    };
    let done_block = if counted < 8 { "done:\n  ret void\n" } else { "" };
    format!(
        "\ndefine internal void @{fn_name}(ptr %a, i64 %i, ptr %v) alwaysinline #1 {{\n\
         entry:\n  \
         %isnull = icmp eq ptr %a, null\n  \
         br i1 %isnull, label %cold, label %chk, !prof !{MD_COLD}\n\
         chk:\n  \
         %kp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 1\n  \
         %kind = load i32, ptr %kp\n  \
         %vbit = and i32 %kind, 8192\n  \
         %not_view = icmp eq i32 %vbit, 0\n  \
         %eopsp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 6\n  \
         %eops = load ptr, ptr %eopsp\n  \
         %is_unk = icmp eq ptr %eops, @ts.eops.Unknown\n  \
         %esp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 4\n  \
         %es = load i64, ptr %esp\n  \
         %is_ptr = icmp eq i64 %es, {ptr_bytes}\n  \
         %g1 = and i1 %not_view, %is_unk\n  \
         %fast = and i1 %g1, %is_ptr\n  \
         br i1 %fast, label %len_chk, label %cold, !prof !{MD_WARM}\n\
         len_chk:\n  \
         %lenp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 2\n  \
         %len = load i64, ptr %lenp\n  \
         %inb = icmp ult i64 %i, %len\n  \
         br i1 %inb, label %overwrite, label %chk_append\n\
         overwrite:\n\
         {ow_body}\
         chk_append:\n  \
         %at_end = icmp eq i64 %i, %len\n  \
         %capp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 3\n  \
         %cap = load i64, ptr %capp\n  \
         %has_cap = icmp slt i64 %len, %cap\n  \
         %can_append = and i1 %at_end, %has_cap\n  \
         br i1 %can_append, label %append, label %cold, !prof !{MD_WARM}\n\
         append:\n\
         {ap_body}\
         {done_block}\
         cold:\n  \
         call void @{cold_name}(ptr %a, i64 %i, ptr %v)\n  \
         ret void\n\
         }}\n"
    )
}

fn compute_plain_unk_arrays(b: &Body, ptr_bytes: u64) -> HashSet<LocalId> {
    let has_unk_push = b.blocks.iter().any(|blk| {
        blk.stmts.iter().any(|s| {
            matches!(
                &s.kind,
                StmtKind::Assign(
                    _,
                    RValue::Call { func: Callee::Runtime("ts_array_push_unknown"), .. }
                ) | StmtKind::Eval(RValue::Call {
                    func: Callee::Runtime("ts_array_push_unknown"),
                    ..
                })
            )
        }) || matches!(
            &blk.term,
            Term::Call { func: Callee::Runtime("ts_array_push_unknown"), .. }
        )
    });
    if !has_unk_push {
        return HashSet::default();
    }
    let is_plain_unk_array_new = |id: LocalId, func: &Callee, args: &[Operand]| -> bool {
        matches!(func, Callee::Runtime("ts_array_new"))
            && b.locals
                .get(id as usize)
                .is_some_and(|l| matches!(&l.ty, Ty::Array(e) if matches!(e.as_ref(), Ty::Unknown)))
            && matches!(
                args,
                [
                    Operand::Const(Const::Int(es)),
                    _,
                    Operand::Const(Const::ElemOps(Ty::Unknown) | Const::AnyOps(Ty::Unknown)),
                ] if *es == ptr_bytes as i64
            )
    };
    #[derive(Clone, Copy, Default)]
    struct Info {
        assigns: u32,
        direct_arr: bool,
        alias_of: Option<LocalId>,
        disqualified: bool,
    }
    let mut infos: Vec<Info> = b
        .locals
        .iter()
        .map(|l| Info {
            disqualified: l.boxed || l.cell || l.pinned || l.ty.is_opt(),
            ..Info::default()
        })
        .collect();
    for &p in &b.params {
        if let Some(info) = infos.get_mut(p as usize) {
            info.disqualified = true;
        }
    }
    for (bi, blk) in b.blocks.iter().enumerate() {
        for stmt in &blk.stmts {
            match &stmt.kind {
                StmtKind::Assign(Place::Local(id), rv) => {
                    if bi == ENTRY as usize
                        && matches!(rv, RValue::Use(Operand::Const(Const::Undef)))
                    {
                        continue;
                    }
                    if let Some(info) = infos.get_mut(*id as usize) {
                        info.assigns = info.assigns.saturating_add(1);
                        match rv {
                            RValue::Array { elem: Ty::Unknown, on_stack: false, .. } => {
                                info.direct_arr = true;
                            }
                            RValue::Call { func, args, .. }
                                if is_plain_unk_array_new(*id, func, args) =>
                            {
                                info.direct_arr = true;
                            }
                            RValue::Use(
                                Operand::Copy(Place::Local(src))
                                | Operand::Move(Place::Local(src)),
                            ) => {
                                info.alias_of = Some(*src);
                            }
                            _ => {}
                        }
                    }
                }
                StmtKind::Assign(Place::Cell(id), _) => {
                    if let Some(info) = infos.get_mut(*id as usize) {
                        info.disqualified = true;
                    }
                }
                _ => {}
            }
        }
        match &blk.term {
            Term::Call { dest: Some(Place::Local(id)), func, args, .. } => {
                if let Some(info) = infos.get_mut(*id as usize) {
                    info.assigns = info.assigns.saturating_add(1);
                    if is_plain_unk_array_new(*id, func, args) {
                        info.direct_arr = true;
                    }
                }
            }
            Term::Await { dest: Some(Place::Local(id)), .. } => {
                if let Some(info) = infos.get_mut(*id as usize) {
                    info.assigns = info.assigns.saturating_add(1);
                }
            }
            Term::Call { dest: Some(Place::Cell(id)), .. }
            | Term::Await { dest: Some(Place::Cell(id)), .. } => {
                if let Some(info) = infos.get_mut(*id as usize) {
                    info.disqualified = true;
                }
            }
            _ => {}
        }
    }
    let mut plain = HashSet::default();
    for (i, info) in infos.iter().enumerate() {
        if !info.disqualified && info.assigns == 1 && info.direct_arr {
            plain.insert(i as LocalId);
        }
    }
    let mut changed = true;
    while changed {
        changed = false;
        for (i, info) in infos.iter().enumerate() {
            let id = i as LocalId;
            if !info.disqualified
                && info.assigns == 1
                && !plain.contains(&id)
                && let Some(src) = info.alias_of
                && plain.contains(&src)
            {
                plain.insert(id);
                changed = true;
            }
        }
    }
    plain
}

fn arr_unk_push_body(counted: u8, num_inline: bool) -> String {
    let cmp = if num_inline { "icmp sgt" } else { "icmp ne" };
    if counted < 8 {
        format!(
            "  %vi = ptrtoint ptr %v to i64\n  \
             %vptr = {cmp} i64 %vi, 0\n  \
             br i1 %vptr, label %vtag, label %store\n\
             vtag:\n  \
             %tag = and i64 %vi, 7\n  \
             %cnt = icmp uge i64 %tag, {counted}\n  \
             br i1 %cnt, label %dup, label %store, !prof !{MD_WARM}\n\
             dup:\n  \
             call void @ts.dup.Unknown(ptr %v)\n  \
             br label %store\n\
             store:\n  \
             %datap = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 5\n  \
             %data = load ptr, ptr %datap\n  \
             %ep = getelementptr inbounds ptr, ptr %data, i64 %len\n  \
             store ptr %v, ptr %ep\n  \
             %nlen = add i64 %len, 1\n  \
             store i64 %nlen, ptr %lenp\n  \
             ret void\n"
        )
    } else {
        "  %datap = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 5\n  \
         %data = load ptr, ptr %datap\n  \
         %ep = getelementptr inbounds ptr, ptr %data, i64 %len\n  \
         store ptr %v, ptr %ep\n  \
         %nlen = add i64 %len, 1\n  \
         store i64 %nlen, ptr %lenp\n  \
         ret void\n"
            .to_string()
    }
}

fn arr_unk_push_thunk(
    fn_name: &str,
    cold_name: &str,
    ptr_bytes: u64,
    counted: u8,
    num_inline: bool,
) -> String {
    let push_body = arr_unk_push_body(counted, num_inline);
    format!(
        "\ndefine internal void @{fn_name}(ptr %a, ptr %v) alwaysinline #1 {{\n\
         entry:\n  \
         %isnull = icmp eq ptr %a, null\n  \
         br i1 %isnull, label %cold, label %chk, !prof !{MD_COLD}\n\
         chk:\n  \
         %kp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 1\n  \
         %kind = load i32, ptr %kp\n  \
         %vbit = and i32 %kind, 8192\n  \
         %not_view = icmp eq i32 %vbit, 0\n  \
         %eopsp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 6\n  \
         %eops = load ptr, ptr %eopsp\n  \
         %is_unk = icmp eq ptr %eops, @ts.eops.Unknown\n  \
         %esp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 4\n  \
         %es = load i64, ptr %esp\n  \
         %is_ptr = icmp eq i64 %es, {ptr_bytes}\n  \
         %lenp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 2\n  \
         %len = load i64, ptr %lenp\n  \
         %capp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 3\n  \
         %cap = load i64, ptr %capp\n  \
         %has_cap = icmp slt i64 %len, %cap\n  \
         %g1 = and i1 %not_view, %is_unk\n  \
         %g2 = and i1 %is_ptr, %has_cap\n  \
         %fast = and i1 %g1, %g2\n  \
         br i1 %fast, label %push, label %cold, !prof !{MD_WARM}\n\
         push:\n\
         {push_body}\
         cold:\n  \
         call void @{cold_name}(ptr %a, ptr %v)\n  \
         ret void\n\
         }}\n"
    )
}

fn arr_unk_push_plain_thunk(
    fn_name: &str,
    cold_name: &str,
    counted: u8,
    num_inline: bool,
) -> String {
    let push_body = arr_unk_push_body(counted, num_inline);
    format!(
        "\ndefine internal void @{fn_name}(ptr %a, ptr %v) alwaysinline #1 {{\n\
         entry:\n  \
         %lenp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 2\n  \
         %len = load i64, ptr %lenp\n  \
         %capp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 3\n  \
         %cap = load i64, ptr %capp\n  \
         %has_cap = icmp slt i64 %len, %cap\n  \
         br i1 %has_cap, label %push, label %cold, !prof !{MD_WARM}\n\
         push:\n\
         {push_body}\
         cold:\n  \
         call void @{cold_name}(ptr %a, ptr %v)\n  \
         ret void\n\
         }}\n"
    )
}

fn arr_unk_next_thunk(
    fn_name: &str,
    cold_name: &str,
    ptr_bytes: u64,
    counted: u8,
    num_inline: bool,
    num_tag: Option<u8>,
) -> String {
    let cmp = if num_inline { "icmp sgt" } else { "icmp ne" };
    let dup_part = if counted < 8 {
        format!(
            "  %vi = ptrtoint ptr %v to i64\n  \
             %vptr = {cmp} i64 %vi, 0\n  \
             br i1 %vptr, label %dup_tag, label %store\n\
             dup_tag:\n  \
             %vtag = and i64 %vi, 7\n  \
             %vcnt = icmp uge i64 %vtag, {counted}\n  \
             br i1 %vcnt, label %dup, label %store, !prof !{MD_WARM}\n\
             dup:\n  \
             call void @ts.dup.Unknown(ptr %v)\n  \
             br label %store\n\
             store:\n  \
             store i64 %vi, ptr %out\n  \
             ret i64 1\n"
        )
    } else {
        "  %vi = ptrtoint ptr %v to i64\n  \
         store i64 %vi, ptr %out\n  \
         ret i64 1\n"
            .to_string()
    };
    let (miss_label, num_fast_blocks) = if let Some(tag) = num_tag.filter(|_| num_inline) {
        let inline_mask = i64::MIN | i64::from(tag);
        (
            "%chk_num",
            format!(
                "chk_num:\n  \
                 %base_ok = and i1 %nonneg, %is_ptr\n  \
                 %is_f64 = icmp eq ptr %eops, @ts_elem_f64\n  \
                 %f64_fast = and i1 %base_ok, %is_f64\n  \
                 br i1 %f64_fast, label %hit_f64, label %chk_int\n\
                 hit_f64:\n  \
                 %fdatap = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 5\n  \
                 %fdata = load ptr, ptr %fdatap\n  \
                 %fep = getelementptr inbounds i64, ptr %fdata, i64 %i\n  \
                 %fbits = load i64, ptr %fep\n  \
                 %flo = and i64 %fbits, 15\n  \
                 %finl = icmp eq i64 %flo, 0\n  \
                 br i1 %finl, label %ret_num, label %cold, !prof !{MD_WARM}\n\
                 chk_int:\n  \
                 %is_int = icmp eq ptr %eops, @ts_elem_int\n  \
                 %int_fast = and i1 %base_ok, %is_int\n  \
                 br i1 %int_fast, label %hit_int, label %cold\n\
                 hit_int:\n  \
                 %idatap = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 5\n  \
                 %idata = load ptr, ptr %idatap\n  \
                 %iep = getelementptr inbounds i64, ptr %idata, i64 %i\n  \
                 %iraw = load i64, ptr %iep\n  \
                 %idbl = sitofp i64 %iraw to double\n  \
                 %ibits = bitcast double %idbl to i64\n  \
                 %ilo = and i64 %ibits, 15\n  \
                 %iinl = icmp eq i64 %ilo, 0\n  \
                 br i1 %iinl, label %ret_num, label %cold, !prof !{MD_WARM}\n\
                 ret_num:\n  \
                 %nbits = phi i64 [ %fbits, %hit_f64 ], [ %ibits, %hit_int ]\n  \
                 %nsh = lshr i64 %nbits, 1\n  \
                 %nword = or i64 %nsh, {inline_mask}\n  \
                 store i64 %nword, ptr %out\n  \
                 ret i64 1\n"
            ),
        )
    } else {
        ("%cold", String::new())
    };
    format!(
        "\ndefine internal i64 @{fn_name}(ptr %a, i64 %i, ptr %out) alwaysinline #1 {{\n\
         entry:\n  \
         %isnull = icmp eq ptr %a, null\n  \
         br i1 %isnull, label %cold, label %chk, !prof !{MD_COLD}\n\
         chk:\n  \
         %kp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 1\n  \
         %kind = load i32, ptr %kp\n  \
         %vbit = and i32 %kind, 8192\n  \
         %not_view = icmp eq i32 %vbit, 0\n  \
         br i1 %not_view, label %chk_len, label %cold, !prof !{MD_WARM}\n\
         chk_len:\n  \
         %lenp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 2\n  \
         %len = load i64, ptr %lenp\n  \
         %done = icmp sge i64 %i, %len\n  \
         br i1 %done, label %eof, label %chk_unk\n\
         eof:\n  \
         ret i64 0\n\
         chk_unk:\n  \
         %nonneg = icmp sge i64 %i, 0\n  \
         %eopsp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 6\n  \
         %eops = load ptr, ptr %eopsp\n  \
         %is_unk = icmp eq ptr %eops, @ts.eops.Unknown\n  \
         %esp = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 4\n  \
         %es = load i64, ptr %esp\n  \
         %is_ptr = icmp eq i64 %es, {ptr_bytes}\n  \
         %g1 = and i1 %nonneg, %is_unk\n  \
         %fast = and i1 %g1, %is_ptr\n  \
         br i1 %fast, label %hit, label {miss_label}, !prof !{MD_WARM}\n\
         hit:\n  \
         %datap = getelementptr inbounds %TsArray, ptr %a, i32 0, i32 5\n  \
         %data = load ptr, ptr %datap\n  \
         %ep = getelementptr inbounds ptr, ptr %data, i64 %i\n  \
         %v = load ptr, ptr %ep\n\
         {dup_part}\
         {num_fast_blocks}\
         cold:\n  \
         %r = call i64 @{cold_name}(ptr %a, i64 %i, ptr %out)\n  \
         ret i64 %r\n\
         }}\n"
    )
}

/// Inline fast path for `ts_iter_next_slot` on array-backed iterators
/// (`pos >= 0 && source == NULL && pos < items->len`).
///
/// Prefix layout of `struct TsIter` (`runtime/collections.c`):
/// `{ i32 rc (0), i32 kind (4), ptr items (8), i64 pos (16), i64 drained_end (24), ptr source (32) }`.
fn iter_next_slot_thunk() -> &'static str {
    "\ndefine internal ptr @ts.iter.next.slot(ptr %it) alwaysinline #1 {\n\
     entry:\n  \
     %posp = getelementptr inbounds { i32, i32, ptr, i64, i64, ptr }, ptr %it, i32 0, i32 3\n  \
     %pos = load i64, ptr %posp\n  \
     %srcp = getelementptr inbounds { i32, i32, ptr, i64, i64, ptr }, ptr %it, i32 0, i32 5\n  \
     %src = load ptr, ptr %srcp\n  \
     %nonneg = icmp sge i64 %pos, 0\n  \
     %nosrc = icmp eq ptr %src, null\n  \
     %arr_ok = and i1 %nonneg, %nosrc\n  \
     br i1 %arr_ok, label %chk_len, label %slow\n\
     chk_len:\n  \
     %itemsp = getelementptr inbounds { i32, i32, ptr, i64, i64, ptr }, ptr %it, i32 0, i32 2\n  \
     %arr = load ptr, ptr %itemsp\n  \
     %lenp = getelementptr inbounds %TsArray, ptr %arr, i32 0, i32 2\n  \
     %len = load i64, ptr %lenp\n  \
     %inb = icmp slt i64 %pos, %len\n  \
     br i1 %inb, label %hit, label %slow\n\
     hit:\n  \
     %next = add nsw i64 %pos, 1\n  \
     store i64 %next, ptr %posp\n  \
     %datap = getelementptr inbounds %TsArray, ptr %arr, i32 0, i32 5\n  \
     %data = load ptr, ptr %datap\n  \
     %esp = getelementptr inbounds %TsArray, ptr %arr, i32 0, i32 4\n  \
     %esz = load i64, ptr %esp\n  \
     %off = mul i64 %pos, %esz\n  \
     %slot = getelementptr inbounds i8, ptr %data, i64 %off\n  \
     ret ptr %slot\n\
     slow:\n  \
     %r = tail call ptr @ts_iter_next_slot(ptr %it)\n  \
     ret ptr %r\n\
     }\n"
}

/// Rodata `TsMapViewOps` dispatch table (`@ts.shape_view_ops`) and thin
/// C-ABI `i32` thunks bridging MIR `i64` predicate helpers to the runtime's
/// `int32_t (*)(void *, ...)` signatures.
fn shape_view_ops_def() -> &'static str {
    "\ndefine internal i32 @ts.view_ops.has_own_c(ptr %src, ptr %key) #1 {\n\
     entry:\n  \
     %r = call i64 @ts.view_ops.has_own_str(ptr %src, ptr %key)\n  \
     %res = trunc i64 %r to i32\n  \
     ret i32 %res\n\
     }\n\
     define internal i32 @ts.view_ops.has_in_c(ptr %src, ptr %key) #1 {\n\
     entry:\n  \
     %r = call i64 @ts.view_ops.has_in_str(ptr %src, ptr %key)\n  \
     %res = trunc i64 %r to i32\n  \
     ret i32 %res\n\
     }\n\
     define internal i32 @ts.view_ops.has_sym_c(ptr %src, ptr %sym) #1 {\n\
     entry:\n  \
     %r = call i64 @ts.view_ops.has_sym(ptr %src, ptr %sym)\n  \
     %res = trunc i64 %r to i32\n  \
     ret i32 %res\n\
     }\n\
     @ts.shape_view_ops = internal constant [6 x ptr] [\
     ptr @ts.view_ops.get_str, \
     ptr @ts.view_ops.has_own_c, \
     ptr @ts.view_ops.has_in_c, \
     ptr @ts.view_ops.get_sym, \
     ptr @ts.view_ops.has_sym_c, \
     ptr @ts.view_ops.materialize]\n"
}

/// Inline single-pass matcher `@ts.rec.match.<N>` (`N` in `1..=4`): packs the
/// `N` slot indices (`-1..=3`, each stored as `slot + 1` in 4 bits) into a
/// non-negative `i64` (`bit 16 = 1`), or returns `-1` when `m` is not an
/// inline unpoisoned `Record<string, unknown>`.
fn rec_match_inline_thunk(n: usize) -> String {
    use std::fmt::Write as _;
    let mut s = String::new();
    let _ = write!(s, "\ndefine internal i64 @ts.rec.match.{n}(ptr %m");
    for i in 0..n {
        let _ = write!(s, ", ptr %k{i}");
    }
    let _ = writeln!(s, ") alwaysinline #0 {{");
    let _ = writeln!(s, "entry:");
    let _ = writeln!(s, "  %keys = alloca [{n} x ptr], align 8");
    for i in 0..n {
        let _ = writeln!(s, "  %kp{i} = getelementptr inbounds [{n} x ptr], ptr %keys, i64 0, i64 {i}");
        let _ = writeln!(s, "  store ptr %k{i}, ptr %kp{i}");
    }
    let _ = writeln!(s, "  %slots = alloca [{n} x i64], align 8");
    let _ = writeln!(s, "  %ok = call i32 @ts_record_match_inline(ptr %m, ptr %keys, i64 {n}, ptr %slots)");
    let _ = writeln!(s, "  %hit = icmp ne i32 %ok, 0");
    let _ = writeln!(s, "  br i1 %hit, label %pack, label %miss");
    let _ = writeln!(s, "pack:");
    let mut acc = String::new();
    for i in 0..n {
        let _ = writeln!(s, "  %sp{i} = getelementptr inbounds [{n} x i64], ptr %slots, i64 0, i64 {i}");
        let _ = writeln!(s, "  %s{i} = load i64, ptr %sp{i}");
        let _ = writeln!(s, "  %e{i} = add i64 %s{i}, 1");
        if i == 0 {
            acc = "%e0".to_string();
        } else {
            let shift = i * 4;
            let _ = writeln!(s, "  %sh{i} = shl i64 %e{i}, {shift}");
            let _ = writeln!(s, "  %acc{i} = or i64 {acc}, %sh{i}");
            acc = format!("%acc{i}");
        }
    }
    let _ = writeln!(s, "  %res = or i64 {acc}, 65536");
    let _ = writeln!(s, "  ret i64 %res");
    let _ = writeln!(s, "miss:");
    let _ = writeln!(s, "  ret i64 -1");
    let _ = writeln!(s, "}}");
    s
}

fn drop_is(ty: &Ty, helper: &str) -> bool {
    crate::own::table::counting_ops(ty).is_some_and(|(_, drop)| drop == helper)
}

#[cfg(test)]
mod hash_tests {
    /// The vectors `runtime/tests/hash_test.c` asserts.
    ///
    /// Two implementations of one algorithm drift, and a table that hashes a
    /// literal one way and everything else the other loses keys silently. So
    /// both sides assert the same list and a change to either fails here or
    /// there.
    #[test]
    fn str_hash_agrees_with_the_runtime() {
        let cases: [(&str, u32); 10] = [
            ("", 0x00000001),
            ("a", 0xea58017d),
            ("ab", 0xdd66dd7d),
            ("abc", 0xba9dcc58),
            ("abcd", 0x0d7c4838),
            ("abcdefg", 0xc4cd3c5e),
            ("abcdefgh", 0xf1650c3a),
            ("alpha", 0xeb53db05),
            ("configPath", 0x5ea64429),
            ("the quick brown fox jumps over the lazy dog", 0x71faf079),
        ];
        for (s, want) in cases {
            assert_eq!(super::str_hash(s.as_bytes()), want, "hash of {s:?}");
        }
    }
}
