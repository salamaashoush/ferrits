//! Reference counting over the MIR.
//!
//! The shape is Perceus, from Reinking, Xie, de Moura and Leijen. The idea it
//! turns on: ownership is passed rather than shared, so most increments and
//! decrements cancel before anything is emitted. A value read for the last time
//! is *moved* into whatever consumes it, and a move needs no counting at all.
//! Only a read that is not the last one has to increment, and only a value that
//! nothing else took has to be released.
//!
//! That makes liveness the whole analysis. Walking a block backwards with the
//! set of locals still wanted afterwards gives, for free:
//!
//!   * the last read of a value, which becomes a move;
//!   * the point a value stops being wanted, which is where its release goes;
//!   * the edges a value dies on, when it is wanted in one successor and not
//!     another, which is where a release has to go on that edge alone.
//!
//! The third is the reason this is a graph pass and not a tree pass. A value
//! live down one arm of a branch and dead down the other has no single point in
//! the source where its release belongs.
//!
//! Two things keep it honest. Every counted local starts as null, and releasing
//! null does nothing, so a release on a path where the local was never assigned
//! is harmless rather than a crash. And a release is only emitted for a type
//! the runtime can actually release; the analysis covers every counted type, so
//! extending the runtime is a matter of widening `runtime_counts` and nothing
//! else.

#![allow(dead_code)]

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::mir::*;
use crate::ty::{Repr, Ty};

#[cfg(test)]
mod borrow_tests;
pub mod returns;

/// Whether a promise of this value carries operations the runtime names.
///
/// A string's or a builtin's, rather than a table of the program's own.
/// Where they are the program's, a promise the runtime made does not carry
/// them until it is told.
pub fn runtime_value_ops(value: &Ty) -> bool {
    !value.is_opt()
        && (value.is_num()
            || value.is_bool()
            || *value == Ty::Str
            || crate::ty::builtin(value).is_some()
            || runtime_counts(value) && counting_ops(value).is_none())
}

/// Whether the runtime knows how to count a value of this type today.
///
/// The analysis below does not consult this: it reasons about every counted
/// type, so that widening this predicate is the only change needed as the
/// runtime grows headers for the rest.
pub fn runtime_counts(ty: &Ty) -> bool {
    if let Ty::Awaitable(inner) = ty.inner() {
        return counting_ops(ty).is_some() && runtime_counts(inner);
    }
    crate::ty::builtin(ty.inner()).is_some()
        || matches!(
        ty.inner(),
        Ty::Str
            | Ty::Array(_)
            | Ty::TypedArray(_)
            | Ty::Iter(_)
            | Ty::Gen(..)
            | Ty::AsyncGen(_)
            | Ty::ReadableStream(_)
            | Ty::StreamReader(_)
            | Ty::StreamController(_)
            | Ty::WritableStream(_)
            | Ty::StreamWriter(_)
            | Ty::TransformStream(..)
            | Ty::TransformController(_)
            | Ty::Statement(_)
            | Ty::PgStatement(_)
            | Ty::RowIter(_)
            | Ty::Group(_)
            | Ty::Map(..)
            | Ty::AsyncLocalStorage(_)
            | Ty::Worker(..)
            | Ty::MessageChannel(..)
            | Ty::MessagePort(..)
            | Ty::PortEvent(_)
            | Ty::Channel(_)
            | Ty::TracingChannel(_)
            | Ty::Dict(_)
            | Ty::Set(_)
            | Ty::Class(_)
            | Ty::Addon(_)
            | Ty::Shape(_)
            // A witness is one object holding the value it views and the
            // table it reads it through, counted like any other layout.
            | Ty::Iface(_)
            // A union is one of its member layouts, so it is counted the way
            // they are. Which one it is comes from the tag, and the release
            // the emitter writes for it is what reads that.
            | Ty::Union(_)
            | Ty::Sum(_)
            | Ty::Unknown
            | Ty::Tuple(_)
            | Ty::Fn(_)
            | Ty::Promise(_)
    ) || matches!(ty, Ty::Opt(inner, _) if crate::ty::opt_boxed(inner))
}

thread_local! {
    /// The classes a program declares over a value the runtime lays out,
    /// `class X extends EventTarget`, with that value's type.
    ///
    /// Such a class's value is the runtime's own object, which keeps what the
    /// class adds beside it, so it is counted the way the runtime counts that
    /// object, and every question below about counting a class asks this
    /// first. It answers from the type alone, which is all the sum encodings
    /// and the emitter's element operations are handed. One compilation runs
    /// on one thread, and tests run several at once, so it is per thread;
    /// `infer::analyze` replaces it at the start of each.
    static NATIVE_CLASSES: std::cell::RefCell<HashMap<String, Ty>> =
        std::cell::RefCell::new(HashMap::default());
}

/// The runtime type a class extends, where it extends one.
pub fn native_base(class: &str) -> Option<Ty> {
    NATIVE_CLASSES.with(|n| n.borrow().get(class).cloned())
}

/// Every class over a runtime value this compilation declares, replacing
/// whatever the last one on this thread declared.
pub(crate) fn set_native_classes(classes: HashMap<String, Ty>) {
    NATIVE_CLASSES.with(|n| *n.borrow_mut() = classes);
}

/// The pair of counting operations for a type the runtime names on its own.
///
/// A class, a structural object and a tuple are absent: their release is a
/// function the emitter writes from the layout, so it names those itself. A
/// class over a runtime value is the exception, being that value.
pub fn counting_ops(ty: &Ty) -> Option<(&'static str, &'static str)> {
    if let Ty::Class(c) = ty.inner()
        && let Some(base) = native_base(c)
    {
        return counting_ops(&base);
    }
    // A `number | undefined` is a pointer to a boxed double, so the outer type
    // is what decides here rather than what it is optional over.
    if matches!(ty, Ty::Opt(inner, _) if crate::ty::opt_boxed(inner)) {
        return Some(("ts_obj_dup", "ts_box_drop"));
    }
    // A builtin object's pair comes from the one row that also holds its
    // surface, so the two cannot disagree about which type they describe.
    if let Some(x) = crate::ty::builtin(ty.inner()) {
        return Some(x.counts);
    }
    match ty.inner() {
        // A handler's answer, the value or a promise of it, which the kind
        // word tells apart. Only a `Response` is declared one.
        Ty::Awaitable(inner) if **inner == Ty::Response => Some(("ts_await_msg_dup", "ts_await_msg_drop")),
        // A literal string type and a set of them are a `string`, which is
        // what `rc_managed` says of them. Leaving them out answered `None`
        // here, and `rc_before_pointer` reads that as a count behind the
        // pointer: a sum holding one then incremented the eight bytes in front
        // of a constant `TsString`, which is another global.
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Some(("ts_str_dup", "ts_str_drop")),
        // A witness holds its value, and letting go of it goes through the
        // table it carries: what that value is, is not known here.
        Ty::Iface(_) => Some(("ts_obj_dup", "ts_iface_drop")),
        // A typed array is a `TsArray` whose element operations are null,
        // so the same release walks nothing and frees the payload.
        Ty::Array(_) | Ty::TypedArray(_) => Some(("ts_array_dup", "ts_array_drop")),
        // An addon's object, whose count is on the `TsNapiObj` itself: what
        // holds it is a program's local rather than a handle in a scope, and
        // the scope that made it has long closed.
        Ty::Addon(_) => Some(("ts_napi_obj_dup", "ts_napi_obj_drop")),
        Ty::Iter(_) => Some(("ts_iter_dup", "ts_iter_drop")),
        Ty::Gen(..) => Some(("ts_gen_dup", "ts_gen_drop")),
        Ty::AsyncGen(_) => Some(("ts_agen_dup", "ts_agen_drop")),
        // The three descriptors outlive every value that names them, so the
        // pair is a no-op and the count never moves.
        // The drop closes the descriptor if `close` did not, which is what
        // makes a handle owned rather than a number that happens to be open.
        // One object under two names, so one pair. The drop deregisters the
        // descriptor before it closes it, which is what keeps the poller from
        // holding a tag whose socket has gone.
        // One object under two names again, and the drop is what frees the
        // bytes a request copied when a handler kept it past its turn.
        // The drop cancels a stream still being filled, which is what stops a
        // connection reading a body the program has stopped looking at.
        // The statement holds the connection that prepared it, so letting go
        // of one is letting go of both: a statement outliving its database
        // would be a use after free inside sqlite rather than anything this
        // pass could see.
        // The same object under both types: what `iterate` answers is the
        // statement, walked, so letting go of one is letting go of it.
        Ty::Statement(_) | Ty::RowIter(_) => {
            Some(("ts_sqlite_stmt_dup", "ts_sqlite_stmt_drop"))
        }
        // The same shape for postgres, and the same reason: the statement
        // holds the connection that prepared it.
        Ty::PgStatement(_) => Some(("ts_pg_stmt_dup", "ts_pg_stmt_drop")),
        Ty::ReadableStream(_) => Some(("ts_stream_dup", "ts_stream_drop")),
        // The drop does not unlock the stream, because the specification says
        // the lock belongs to the reader: letting go of the reader is not
        // letting go of the lock.
        Ty::StreamReader(_) => Some(("ts_reader_dup", "ts_reader_drop")),
        // One object under two names, so one pair: a controller is the stream
        // it fills, and a transformer's controller is the readable half of the
        // transform it feeds.
        Ty::StreamController(_) | Ty::TransformController(_) => {
            Some(("ts_stream_dup", "ts_stream_drop"))
        }
        // The same shape on the writable side: the controller a sink is handed
        // is the writable it writes into.
        Ty::WritableStream(_) | Ty::WritableController => {
            Some(("ts_writable_dup", "ts_writable_drop"))
        }
        Ty::StreamWriter(_) => Some(("ts_writer_dup", "ts_writer_drop")),
        // A `TextDecoderStream` is a transform whose transformer is a decoder,
        // so all three are one object and one pair.
        Ty::TransformStream(..) | Ty::TextDecoderStream | Ty::TextEncoderStream => {
            Some(("ts_transform_dup", "ts_transform_drop"))
        }
        // Two objects rather than one under two names, because the link
        // between them is counted in one direction: the params holds the URL.
        Ty::Group(_) => Some(("ts_group_dup", "ts_group_drop")),
        Ty::Map(..) | Ty::Dict(_) | Ty::Set(_) => Some(("ts_map_dup", "ts_map_drop")),
        // A storage holds no store: what it is, is identity, and the pair is
        // the one that keeps that identity alive.
        Ty::AsyncLocalStorage(_) => Some(("ts_als_dup", "ts_als_drop")),
        // One struct with a listener list at each end, so both ends share the
        // pair. These carry the message types and so are not in
        // `ty::BUILTINS`, which is what used to answer this.
        // A channel is the conversation itself, which is what a worker is too
        // under its thread, so the two count the same way.
        Ty::Worker(..) | Ty::MessageChannel(..) => Some(("ts_worker_dup", "ts_worker_drop")),
        // A port is not the worker: it is the conversation and which end this
        // value stands for, because both ends of a `MessageChannel` are
        // `MessagePort`s and the side cannot be told from the object.
        Ty::MessagePort(..) => Some(("ts_port_dup", "ts_port_drop")),
        Ty::PortEvent(_) => Some(("ts_event_dup", "ts_event_drop")),
        // Both are interned and persistent, so the pair moves a count that
        // never reaches zero. It is still a pair rather than nothing, because
        // `--rc-check` reads what the type says a value costs.
        Ty::Channel(_) => Some(("ts_channel_dup", "ts_channel_drop")),
        Ty::TracingChannel(_) => Some(("ts_tracing_dup", "ts_tracing_drop")),
        Ty::Fn(_) => Some(("ts_obj_dup", "ts_closure_drop")),
        Ty::Promise(_) => Some(("ts_promise_dup", "ts_promise_drop")),
        _ => None,
    }
}

/// Whether a value of this type keeps its count in the eight bytes before its
/// pointer rather than as its first field.
///
/// Which helper a retain would have called is what decides, so an increment
/// written inline and the call it replaces cannot disagree about where to look:
/// every `dup` in the runtime increments field zero and only `ts_obj_dup`
/// reaches back past the pointer.
pub fn rc_before_pointer(ty: &Ty) -> bool {
    match counting_ops(ty) {
        Some((dup, _)) => dup == "ts_obj_dup",
        None => true,
    }
}

/// Locals whose values this pass is responsible for.
fn counted(body: &Body, l: LocalId) -> bool {
    let d = &body.locals[l as usize];
    if d.borrowed {
        return false;
    }
    // A boxed local holds a cell rather than the value. The cell is an
    // allocation whatever it holds, and a lambda that captured the variable
    // shares it, so it is counted like anything else.
    if d.cell {
        return true;
    }
    if d.boxed {
        // A slot a runtime helper handed back points inside something else and
        // is not an allocation of its own.
        return false;
    }
    rc_managed(&d.ty) && runtime_counts(&d.ty)
}

/// A pointer put under a tag: the sum's word is the operand's own pointer with
/// the member in its low bits, the same allocation and no cell, which is what
/// a re-tag is too. Not a `bigint`, which the slot takes in its heap form and
/// may allocate to get there, and not a moved operand, whose reference the
/// sum takes over.
fn sum_view<'r>(body: &Body, rv: &'r RValue) -> Option<&'r Operand> {
    let RValue::SumNew { slot: crate::ty::SumSlot::Ptr, value: value @ Operand::Copy(_), .. } = rv else { return None };
    let l = value.local()?;
    (!matches!(body.ty_of(l).inner(), Ty::BigInt)).then_some(value)
}

/// `produces_owned`, with a pointer put under a tag read as the view it is.
fn owned_here(body: &Body, rv: &RValue) -> bool {
    sum_view(body, rv).is_none() && produces_owned(rv)
}

/// Where a value came from decides whether holding onto it needs an increment.
///
/// Something freshly allocated arrives owned: the caller is the only holder and
/// storing it transfers that. Something read out of a place is borrowed, and
/// the place still holds it, so keeping a second reference has to say so.
fn produces_owned(rv: &RValue) -> bool {
    match rv {
        // The runtime's convention: helpers borrow their arguments and the
        // value they return belongs to the caller.
        // Unless the callee is a twin that answers at +0, `returns.rs`.
        RValue::Call { func, .. } => !returns::answers_borrowed(func),
        RValue::New { .. }
        | RValue::NativeNew { .. }
        | RValue::Array { .. }
        | RValue::Object { .. }
        | RValue::Tuple { .. }
        | RValue::Closure { .. }
        | RValue::NewCell(_)
        | RValue::Box(..)
        // The cell is fresh and the member went into it, so the caller holds
        // the only reference to the one and the cell holds the reference to
        // the other.
        | RValue::SumNew { .. }
        // The witness is fresh and the value it carries went into it, so the
        // caller holds the one and the witness holds the other.
        | RValue::IfaceNew { .. }
        // A view is fresh too; what it carries it took a reference to itself.
        | RValue::ViewOf { .. }
        | RValue::Recast { .. }
        // A family's function comes counted, whether its slot held one or
        // this made it.
        | RValue::Member { .. } => true,
        // Concatenation allocates; the other operators do not produce
        // references at all.
        RValue::Binary(op, ..) => *op == BinOp::Concat,
        RValue::ConcatN(_) | RValue::AppendN(_) => true,
        RValue::Use(o) => o.is_move(),
        // Reading a value back out of the raw bits a promise or a generator
        // handed over. Those come with a reference already taken, because the
        // bits are an integer and nothing in the graph can see that the
        // container is what was keeping the value alive.
        RValue::FromBits(..) => true,
        // What a conversion out of a handle builds is fresh: a string it
        // allocated, an array it filled, bytes it took a count on, or the
        // addon's object with one taken on that. Every one is owned by whoever
        // asked, and this used to say so in a comment while sitting in the
        // borrowing arm: `r.errors` leaked its array, once per read, and only
        // a member read went through here. What a wrapper answers is a `Call`
        // and was never affected.
        RValue::NapiFrom(_) => true,
        // The discriminant is a string literal in read-only memory, whose
        // count is zero and stays zero, so nothing was taken to produce it.
        RValue::UnionTag { .. }
        // A pool of thunks the emitter wrote into the module, which is a
        // static address: nothing was allocated and nothing is counted.
        | RValue::FfiPool(_)
        // A handle in the open scope, which the scope releases: nothing here
        // owns it and nothing here gives it back.
        | RValue::NapiInto(_)
        | RValue::NapiCall(_)
        | RValue::NapiNew(_)
        | RValue::NapiExports(_)
        | RValue::Load(_) | RValue::Len(_) | RValue::Unary(..) | RValue::Cast { .. }
        | RValue::Integer { .. }
        | RValue::IsInstance { .. }
        // The member is still the sum's; reading it takes nothing, exactly as
        // reading a field does, and a re-tag hands back the same object under
        // another number.
        | RValue::SumTag(_) | RValue::SumGet { .. } | RValue::SumRetag { .. }
        // Reading which layout a union holds is a load out of its header.
        | RValue::UnionIndex(_)
        // The box still owns what it describes, so asking which type that is
        // or what `typeof` calls it takes nothing.
        | RValue::DescIs { .. } | RValue::DescWord(_) | RValue::DescId(_)
        // The value is still the witness's; reading it back takes nothing.
        | RValue::IfaceIdentity(_)
        | RValue::Unbox(..) | RValue::ToBits(_) => false,
    }
}

// ------------------------------------------------------------- liveness

/// A read of an interior pointer is a read of what it points into.
///
/// A runtime helper that hands back a slot, as `push`, `Map.get` and `pop` all
/// do, returns an address inside a counted object. The load or store that follows
/// dereferences it, so the object has to be alive at that point and not merely
/// at the call that produced the address. Without this the container's release
/// lands between the two.
fn through_borrows(body: &Body, reads: Vec<LocalId>) -> Vec<LocalId> {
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

/// The local a statement takes ownership of rather than borrowing.
///
/// Perceus's rule, and the reason most counting disappears: a read that
/// nothing wants afterwards is the last one, so the value is handed over
/// instead of shared. The increment the copy would have needed cancels against
/// the release its death would have emitted, and neither is written.
///
/// Only a bare `x = y` qualifies. Anything computed from `y` reads it through
/// an rvalue that may read it more than once, and one value is one release.
fn last_read_move(body: &Body, k: &StmtKind, live: &HashSet<LocalId>) -> Option<LocalId> {
    let StmtKind::Assign(place, RValue::Use(Operand::Copy(Place::Local(src)))) = k else {
        return None;
    };
    let src = *src;
    if !counted(body, src) || live.contains(&src) || body.locals[src as usize].drop_flag.is_some() {
        return None;
    }
    // Moving an interior pointer would leave nothing naming the container it
    // points into, and the container has to outlive every load through it.
    if body.locals[src as usize].borrows.is_some() {
        return None;
    }
    // Whatever this stores into has to keep the value. A reference handed to
    // something that does not hold it belongs to nobody and never comes back.
    match place {
        Place::Local(w) => {
            if *w == src || !counted(body, *w) {
                return None;
            }
        }
        Place::Field { base, .. } | Place::Cell(base) => {
            if *base == src {
                return None;
            }
        }
        Place::Index { base, index } => {
            if *base == src || index.local() == Some(src) {
                return None;
            }
            // A typed array's payload is raw bits at every width, including
            // the two whose elements are counted: the store writes sixty-four
            // of them and the array holds no reference, so handing the value
            // over here hands it to nobody.
            if matches!(body.ty_of(*base).inner(), Ty::TypedArray(_)) {
                return None;
            }
        }
        Place::Global(_) => {}
    }
    Some(src)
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

/// Backward liveness: which counted locals are still wanted on the way out of
/// each block.
pub(crate) fn live_out_sets(body: &Body) -> HashMap<BlockId, HashSet<LocalId>> {
    let n = body.blocks.len();
    let mut live_in: Vec<HashSet<LocalId>> = vec![HashSet::default(); n];
    let mut live_out: Vec<HashSet<LocalId>> = vec![HashSet::default(); n];

    // Reverse postorder reversed is a good order for a backward analysis, and
    // the loop runs to a fixed point regardless.
    let mut order = body.rpo();
    order.reverse();

    let mut changed = true;
    while changed {
        changed = false;
        for &b in &order {
            let mut out = HashSet::default();
            for s in body.successors(b) {
                out.extend(live_in[s as usize].iter().copied());
            }
            let mut cur = out.clone();

            let blk = &body.blocks[b as usize];
            if let Some(w) = terminator_writes(&blk.term) {
                cur.remove(&w);
            }
            for l in through_borrows(body, terminator_reads(&blk.term)) {
                cur.insert(l);
            }
            for st in blk.stmts.iter().rev() {
                let (reads, writes) = statement_effects(&st.kind);
                if let Some(w) = writes {
                    cur.remove(&w);
                }
                for l in through_borrows(body, reads) {
                    cur.insert(l);
                }
            }

            if cur != live_in[b as usize] || out != live_out[b as usize] {
                live_in[b as usize] = cur;
                live_out[b as usize] = out;
                changed = true;
            }
        }
    }

    live_in
        .iter()
        .enumerate()
        .map(|(i, _)| (i as BlockId, live_out[i].clone()))
        .collect()
}

fn live_in_sets(body: &Body) -> HashMap<BlockId, HashSet<LocalId>> {
    // Recomputing the in-sets from the out-sets is one more backward sweep and
    // keeps the two definitions in one place.
    let out = live_out_sets(body);
    let mut ins = HashMap::default();
    for b in 0..body.blocks.len() as BlockId {
        let mut cur = out[&b].clone();
        let blk = &body.blocks[b as usize];
        if let Some(w) = terminator_writes(&blk.term) {
            cur.remove(&w);
        }
        for l in through_borrows(body, terminator_reads(&blk.term)) {
            cur.insert(l);
        }
        for st in blk.stmts.iter().rev() {
            let (reads, writes) = statement_effects(&st.kind);
            if let Some(w) = writes {
                cur.remove(&w);
            }
            for l in through_borrows(body, reads) {
                cur.insert(l);
            }
        }
        ins.insert(b, cur);
    }
    ins
}

// ------------------------------------------------------------ insertion

pub struct Report {
    pub dups: usize,
    pub drops: usize,
    /// Increment and release pairs that cancelled, and so were never emitted.
    /// This is the number Perceus exists to make large.
    pub cancelled: usize,
}

/// What each container slot holds, so a store can release what was there.
///
/// Rule 2 has two halves and only one of them was implemented: a store took a
/// reference for what arrived and left what was already there unreleased. That
/// leaked on every overwrite, without bound, in code as ordinary as
/// `a[i] = s` inside a loop. Doing the other half needs the slot's type, and
/// the layouts are the only thing that knows it.
///
/// A slot the runtime hands back (`push`, `Map.set`) is not in here. Those go
/// through an interior pointer, and whether the slot is fresh or occupied is
/// the helper's business: `ts_map_insert` already releases what it replaces,
/// and `ts_array_push_slot` hands back a slot that was never anything.
#[derive(Default)]
pub struct Slots {
    class: HashMap<String, Vec<Ty>>,
    shape: Vec<Vec<Ty>>,
    env: Vec<Vec<(Ty, bool)>>,
    frame: Vec<Vec<(Ty, bool)>>,
    global: HashMap<String, Ty>,
    /// The module-level bindings whose value cannot change once the program is
    /// running, which is what `mark_global_borrows` is allowed to borrow from.
    ///
    /// A question about the program rather than about one body, which is why
    /// it is computed here: `insert` sees a body at a time, and the assignment
    /// that would make a binding unstable is usually in another one.
    stable: HashSet<String>,
    /// The same question one level in: the bindings whose array still holds
    /// every element it was given, which is what `mark_frozen_element_borrows`
    /// reads one out of. The value is what the literal that wrote it said,
    /// which is what `apply_frozen_facts` answers a `len` with and marks an
    /// element load `!nonnull` from.
    frozen: HashMap<String, Frozen>,
    /// The class fields some body writes after construction, by class and
    /// index. The question `mark_frozen_field_borrows` asks is the other
    /// one: a field written only in a constructor holds one value for the
    /// object's whole life, so a read of it off a parameter the body holds
    /// is that parameter's borrow one level in.
    mutable_fields: HashSet<(String, u32)>,
    /// What each body, and everything it calls, may take out of a container,
    /// which is what lets a borrow stand across a call: `effects.rs`.
    effects: crate::effects::Effects,
    /// The bodies that answer at +0, and what each answer depends on.
    returns: returns::Twins,
}

impl Slots {
    pub fn new(
        a: &crate::infer::Analysis,
        envs: &[Vec<EnvSlot>],
        frames: &[Vec<FrameSlot>],
        globals: &[(String, Ty)],
        bodies: &[Body],
    ) -> Slots {
        let stable = stable_globals(bodies);
        Slots {
            frozen: frozen_globals(bodies, &stable),
            stable,
            mutable_fields: mutable_fields(a, bodies),
            effects: crate::effects::Effects::compute(a, bodies),
            class: a
                .classes
                .iter()
                .map(|(n, i)| (n.clone(), i.fields.iter().map(|f| f.ty.clone()).collect()))
                .collect(),
            shape: a
                .shapes
                .iter()
                .enumerate()
                .map(|(i, sh)| {
                    let mut slots: Vec<Ty> = sh.fields.iter().map(|f| f.ty.clone()).collect();
                    // The record of what the type does not declare is a
                    // counted slot like a field, past words that are not.
                    if let Some(rest) = crate::infer::shape_rest_slot(a, i as u32) {
                        slots.resize(rest as usize, Ty::Num);
                        slots.push(crate::infer::rest_ty());
                    }
                    slots
                })
                .collect(),
            env: envs
                .iter()
                .map(|fs| fs.iter().map(|f| (f.ty.clone(), f.cell)).collect())
                .collect(),
            frame: frames
                .iter()
                .map(|fs| fs.iter().map(|f| (f.ty.clone(), f.cell)).collect())
                .collect(),
            global: globals.iter().cloned().collect(),
            returns: HashMap::default(),
        }
    }

    /// Give every body that can answer at +0 its twin, `returns.rs`, and keep
    /// what each answer depends on for the callers' half.
    pub fn borrowed_returns(&mut self, bodies: &mut Vec<Body>) {
        self.returns = returns::run(bodies, &self.effects);
    }

    pub(crate) fn with_mutable_fields(mut self, fields: HashSet<(String, u32)>) -> Self {
        self.mutable_fields = fields;
        self
    }

    /// Whether a module-level binding still holds what it was given for the
    /// whole of the run.
    fn stable_global(&self, name: &str) -> bool {
        self.stable.contains(name)
    }

    /// Whether the array a module-level binding holds still holds every
    /// element it was given, for the whole of the run.
    fn frozen_global(&self, name: &str) -> bool {
        self.frozen.contains_key(name)
    }

    /// What the literal that made one of those said about it.
    fn frozen_facts(&self, name: &str) -> Frozen {
        self.frozen.get(name).copied().unwrap_or_default()
    }

    /// Whether a class field holds what its constructor gave it for the
    /// object's whole life.
    fn frozen_field(&self, class: &str, index: u32) -> bool {
        !self.mutable_fields.contains(&(class.to_string(), index))
    }

    /// What a store into this place overwrites, where that is a counted value
    /// this pass is responsible for. `None` means there is nothing to release,
    /// either because the slot holds something uncounted or because whatever
    /// owns the slot releases it itself.
    fn overwritten(&self, body: &Body, place: &Place) -> Option<(Ty, bool)> {
        let plain = |t: &Ty| runtime_counts(t).then(|| (t.clone(), false));
        match place {
            Place::Local(_) => None,
            Place::Field { index, owner, .. } => {
                let i = *index as usize;
                match owner {
                    FieldOwner::Class(c) => self.class.get(c).and_then(|f| f.get(i)).and_then(plain),
                    FieldOwner::Shape(s) | FieldOwner::Tuple(s) => {
                        self.shape.get(*s as usize).and_then(|f| f.get(i)).and_then(plain)
                    }
                    FieldOwner::Env(e) => self.slot_of(&self.env, *e, i),
                    FieldOwner::Frame(f) => self.slot_of(&self.frame, *f, i),
                    // Nothing stores through a union: a field is written on
                    // the member layout, which is what narrowing produces.
                    // Neither carries fields: a union's members are their
                    // own layouts and a sum's member is the whole cell. A
                    // closure's three words are written once where it is
                    // built and never again.
                    // A cell is stored into as `Place::Cell`, below.
                    FieldOwner::Union(_)
                    | FieldOwner::Sum(_)
                    | FieldOwner::Unknown
                    | FieldOwner::Closure
                    | FieldOwner::Cell(_) => None,
                }
            }
            // Only an array is stored into by index; a map goes through a slot
            // the runtime hands back.
            Place::Index { base, .. } => match body.ty_of(*base).inner() {
                Ty::Array(elem) => plain(elem),
                _ => None,
            },
            // A cell is an allocation whatever it holds, and assigning the
            // variable replaces its contents. An interior pointer is not a
            // cell: it names a slot inside a container that owns it.
            Place::Cell(l) => {
                let d = &body.locals[*l as usize];
                if d.borrows.is_some() || !d.cell {
                    return None;
                }
                plain(&d.ty)
            }
            Place::Global(name) => self.global.get(name).and_then(plain),
        }
    }

    fn slot_of(&self, table: &[Vec<(Ty, bool)>], i: u32, index: usize) -> Option<(Ty, bool)> {
        let (ty, cell) = table.get(i as usize)?.get(index)?;
        if !*cell && !runtime_counts(ty) {
            return None;
        }
        Some((ty.clone(), *cell))
    }
}

/// The model, in three rules.
///
/// 1. A counted local owns what it holds, and starts holding nothing.
/// 2. Storing into one releases what was there and takes what arrives. A value
///    that arrives borrowed is incremented first; one that arrives owned is
///    not, because whatever produced it already counted it.
/// 3. Every read borrows. After the last read of a local, it lets go.
///
/// Together those never leak and never release twice, whatever the control
/// flow does, because every local's life is bounded by its own last read.
///
/// That is naive reference counting, and it is slow: a value stored and then
/// read once pays an increment and two releases for nothing. The pass that
/// follows cancels those, which is where Perceus gets its speed. Correctness
/// comes first so the cancellation has something to be checked against.
/// Whether the body stores into a slot that holds a counted value.
///
/// Only asked where the body owns no counted local, so it walks a body that
/// was about to be skipped rather than one that was going to be rewritten.
fn overwrites_a_counted_slot(body: &Body, slots: &Slots) -> bool {
    body.blocks.iter().any(|blk| {
        blk.stmts.iter().any(|st| match &st.kind {
            StmtKind::Assign(place, _) => {
                !matches!(place, Place::Local(_)) && slots.overwritten(body, place).is_some()
            }
            _ => false,
        })
    })
}

/// Give direct slot-to-slot copies a local lifetime. Loads borrow from their
/// source owner; the ordinary local rules then retain that value before the
/// destination releases its old value, including when both slots alias.
fn materialize_slot_copies(body: &mut Body, slots: &Slots) {
    for b in 0..body.blocks.len() {
        let stmts = std::mem::take(&mut body.blocks[b].stmts);
        let mut out = Vec::with_capacity(stmts.len());
        for mut st in stmts {
            if let StmtKind::Assign(destination, rv) = &mut st.kind
                && !matches!(destination, Place::Local(_))
            {
                let source = match rv {
                    RValue::Load(place) | RValue::Use(Operand::Copy(place)) => Some(place),
                    _ => None,
                };
                if let Some(source) = source
                    && !matches!(source, Place::Local(_) | Place::Cell(_))
                    && let Some((ty, cell)) = slots.overwritten(body, source)
                {
                    let temp = body.new_temp(ty, Repr::F64);
                    body.locals[temp as usize].cell = cell;
                    body.locals[temp as usize].boxed = cell;
                    out.push(Stmt::new(
                        StmtKind::Assign(Place::Local(temp), RValue::Load(source.clone())),
                        st.span,
                    ));
                    *rv = RValue::Use(Operand::Copy(Place::Local(temp)));
                }
            }
            out.push(st);
        }
        body.blocks[b].stmts = out;
    }
}

pub fn insert(body: &mut Body, slots: &Slots) -> Report {
    materialize_slot_copies(body, slots);
    hold_groups_to_exit(body);
    mark_frame_locals(body);
    mark_borrowed_params(body);
    mark_frozen_field_borrows(body, slots);
    mark_held_field_borrows(body, slots);
    mark_global_borrows(body, slots);
    mark_env_borrows(body);
    mark_frozen_element_borrows(body, slots);
    mark_element_borrows(body);
    mark_slot_borrows(body, &slots.effects);
    mark_sum_borrows(body);
    mark_field_region_borrows(body, &slots.effects);
    mark_chain_borrows(body, &slots.effects);
    mark_persistent_locals(body);
    mark_copy_borrows(body);
    mark_flagged_locals(body);
    returns::mark_answers(body, &slots.effects, &slots.returns);
    let mut report = Report { dups: 0, drops: 0, cancelled: 0 };
    // A body that owns nothing counted usually has nothing to do, and skipping
    // it is most of what makes this pass cheap. It is not enough on its own: a
    // body can own nothing and still *overwrite* something, and `n.kids = []`
    // is that shape exactly -- one statement, no local of its own, and whatever
    // the field held is dropped on the floor. Leaving on the locals alone
    // leaked precisely the value that was replaced.
    if !(0..body.locals.len() as LocalId).any(|l| counted(body, l))
        && !overwrites_a_counted_slot(body, slots)
        // A borrowed parameter the body stores still takes its reference in
        // the rewrite, at the store.
        && !body.params.iter().any(|&p| {
            let d = &body.locals[p as usize];
            d.borrowed && rc_managed(&d.ty) && runtime_counts(&d.ty)
        })
        && !body.blocks.iter().any(|blk| escaping_borrow(body, &blk.term).is_some())
    {
        return report;
    }

    // Every set is computed before anything is rewritten. The operations this
    // pass inserts are themselves reads, so measuring liveness afterwards would
    // measure the pass rather than the program.
    let live_out = live_out_sets(body);
    let live_in = live_in_sets(body);

    // Every block is rewritten against the original program, and nothing is
    // written into another block until all of them are done. Placing a release
    // into a successor as it is decided would let the next block's rewrite read
    // that release as if the program had asked for it, and release again.
    let given = mark_store_moves(body, &live_out);
    let mut pending: Vec<(BlockId, Post)> = Vec::new();
    for b in 0..body.blocks.len() as BlockId {
        if let Some(after) = rewrite_block(body, b, &live_out, slots, &given, &mut report) {
            pending.push((b, after));
        }
    }
    // Edges first, because `place_after_call` interposes blocks and the sets
    // above were measured before it did. Running it first left every edge whose
    // target it had just created invisible here, so a value live across a call
    // that threw was released on the way back and not on the way out: every
    // `await` of a rejecting promise stranded whatever the body was holding.
    insert_edge_drops(body, &live_out, &live_in, &mut report);
    // How many edges arrive at each block, counted once: placing releases
    // neither adds nor removes an arrival at a block that was there, an
    // interposed block taking the place of the call it follows, and asking
    // the body again per call was quadratic in a long one.
    let mut arrivals = vec![0u32; body.blocks.len()];
    for block in &body.blocks {
        for s in block.term.successors() {
            if let Some(count) = arrivals.get_mut(s as usize) {
                *count += 1;
            }
        }
    }
    for (b, post) in pending {
        place_after_call(body, b, post, &arrivals, &mut report);
    }
    seed_locals(body, &mut report);
    cancel_pairs(body, &mut report);
    sink_dups(body, &mut report);
    report
}

/// Every member of a frame group read once more where the body returns.
///
/// A closure in one member's table may reach another member long after the
/// last line that names it, so no member may let go of what it holds before
/// all of them are done. Read at every `return`, each lives to the body's
/// exit, and an exception leaving earlier releases them on the unwind edge as
/// it does anything live there. A member a path never built is null there,
/// which its release tests for.
fn hold_groups_to_exit(body: &mut Body) {
    let members: Vec<LocalId> =
        (0..body.locals.len() as LocalId).filter(|&l| body.locals[l as usize].group.is_some()).collect();
    if members.is_empty() {
        return;
    }
    for blk in &mut body.blocks {
        if !matches!(blk.term, Term::Return(_)) {
            continue;
        }
        let span = blk.span;
        for &m in &members {
            blk.stmts.push(Stmt::new(StmtKind::Eval(RValue::Use(Operand::Copy(Place::Local(m)))), span));
        }
    }
}

/// An increment the same block gives back before anything could look at the
/// count: a constructor inlined into its `new` takes a reference to `this` for
/// its body and releases it at the end, with nothing but its own field stores
/// between. Neither is emitted. What may stand between them is narrow on
/// purpose: no call and no other count moving, since either could release the
/// reference that was keeping the value alive, and no read of the value but
/// as the base of a field, since anything else could hand it on.
fn cancel_pairs(body: &mut Body, report: &mut Report) {
    // A flagged local's release happens only where it owns its value, so an
    // increment cancelled against one would be missing wherever it does not.
    let flagged: HashSet<LocalId> =
        (0..body.locals.len() as LocalId).filter(|l| body.locals[*l as usize].drop_flag.is_some()).collect();
    for block in &mut body.blocks {
        let mut i = 0;
        while i < block.stmts.len() {
            let StmtKind::Dup(Operand::Copy(Place::Local(first)) | Operand::Move(Place::Local(first))) = block.stmts[i].kind
            else {
                i += 1;
                continue;
            };
            let mut aliases = vec![first];
            let mut end = None;
            for j in i + 1..block.stmts.len() {
                match &block.stmts[j].kind {
                    StmtKind::Drop(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) if aliases.contains(l) => {
                        if !flagged.contains(l) {
                            end = Some(j);
                        }
                        break;
                    }
                    StmtKind::Assign(
                        Place::Local(to),
                        RValue::Use(Operand::Copy(Place::Local(from)) | Operand::Move(Place::Local(from))),
                    ) if aliases.contains(from) => aliases.push(*to),
                    StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                    StmtKind::Assign(place, rv) if count_neutral(place, rv, &aliases) => {}
                    _ => break,
                }
            }
            match end {
                Some(j) => {
                    block.stmts.remove(j);
                    block.stmts.remove(i);
                    report.dups -= 1;
                    report.drops -= 1;
                    report.cancelled += 1;
                }
                None => i += 1,
            }
        }
    }
}

/// An increment carried forward to where it is wanted, Swift's retain code
/// motion over this pass's output.
///
/// The pass places an increment where a value starts needing a reference of
/// its own, which for a borrowed parameter a function may return is its
/// first line, and the release on every other way out. `getMergedSymbol`
/// answers its argument on one path and a table's entry on the other, and paid
/// an increment and a release of the argument on the path that answered the
/// entry: a compiled checker spent 146 million instructions in that one
/// function against 9 with no counting at all.
///
/// An increment moves forward past what `count_neutral` allows, which is what
/// `cancel_pairs` already moves it past within a block, and across a branch
/// into each successor that has no other way in, so every path still takes
/// exactly one. Where the paths join again, an increment every one of them
/// carries to the join moves into it. One that meets its value's release
/// before anything needed the reference cancels with it. Calls, returns and
/// releases of anything else stop it where it is: an unwind edge keeps the
/// pairs it was written with.
fn sink_dups(body: &mut Body, report: &mut Report) {
    fn dup_local(st: &Stmt) -> Option<LocalId> {
        match st.kind {
            StmtKind::Dup(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) => Some(l),
            _ => None,
        }
    }
    // Whether an increment of `x` may move past this statement.
    fn passes(st: &Stmt, x: LocalId) -> bool {
        match &st.kind {
            StmtKind::StorageLive(_) | StmtKind::StorageDead(_) | StmtKind::Dup(_) => true,
            StmtKind::Assign(place, rv) => count_neutral(place, rv, &[x]),
            _ => false,
        }
    }
    let goto_of = |body: &Body, b: BlockId| match body.blocks[b as usize].term {
        Term::Goto(s) => Some(s),
        _ => None,
    };
    for _ in 0..16 {
        let mut changed = false;
        // Within a block: to the end, or into the release it meets.
        for b in 0..body.blocks.len() {
            let mut i = 0;
            while i < body.blocks[b].stmts.len() {
                let Some(x) = dup_local(&body.blocks[b].stmts[i]) else {
                    i += 1;
                    continue;
                };
                if body.locals[x as usize].drop_flag.is_some() {
                    i += 1;
                    continue;
                }
                let mut j = i + 1;
                let mut cancel = None;
                while j < body.blocks[b].stmts.len() {
                    let st = &body.blocks[b].stmts[j];
                    if matches!(st.kind, StmtKind::Drop(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) if l == x) {
                        cancel = Some(j);
                        break;
                    }
                    if !passes(st, x) {
                        break;
                    }
                    j += 1;
                }
                if let Some(j) = cancel {
                    body.blocks[b].stmts.remove(j);
                    body.blocks[b].stmts.remove(i);
                    report.dups -= 1;
                    report.drops -= 1;
                    report.cancelled += 1;
                    changed = true;
                    continue;
                }
                // To the end only past something other than increments, so two
                // at the end of a block do not trade places for ever.
                let past = body.blocks[b].stmts[i + 1..j].iter().any(|st| dup_local(st).is_none());
                if j == body.blocks[b].stmts.len() && past {
                    let st = body.blocks[b].stmts.remove(i);
                    body.blocks[b].stmts.push(st);
                    changed = true;
                    continue;
                }
                i += 1;
            }
        }
        let preds = body.predecessors();
        let only_from = |s: BlockId, b: BlockId| {
            preds.get(&s).is_some_and(|ps| ps.iter().all(|p| *p == b)) && s != b
        };
        // Across a branch, into successors with no other way in.
        for b in 0..body.blocks.len() as BlockId {
            if body.blocks[b as usize].stmts.last().and_then(dup_local).is_none() {
                continue;
            }
            if !matches!(body.blocks[b as usize].term, Term::If { .. } | Term::Switch { .. } | Term::Goto(_)) {
                continue;
            }
            let mut succ = body.blocks[b as usize].term.successors();
            succ.sort_unstable();
            succ.dedup();
            if succ.is_empty() || !succ.iter().all(|s| only_from(*s, b)) {
                continue;
            }
            let st = body.blocks[b as usize].stmts.pop().expect("the increment just found");
            for s in &succ {
                body.blocks[*s as usize].stmts.insert(0, st.clone());
            }
            report.dups += succ.len() - 1;
            changed = true;
        }
        // Into a join every way into which carries the same increment.
        let preds = body.predecessors();
        for s in 0..body.blocks.len() as BlockId {
            let Some(ps) = preds.get(&s) else { continue };
            let mut ps = ps.clone();
            ps.sort_unstable();
            ps.dedup();
            if ps.len() < 2 || ps.contains(&s) || !ps.iter().all(|p| goto_of(body, *p) == Some(s)) {
                continue;
            }
            let carried = body.blocks[ps[0] as usize].stmts.last().and_then(dup_local);
            let Some(x) = carried else { continue };
            if !ps.iter().all(|p| body.blocks[*p as usize].stmts.last().and_then(dup_local) == Some(x)) {
                continue;
            }
            let mut st = None;
            for p in &ps {
                st = body.blocks[*p as usize].stmts.pop();
            }
            body.blocks[s as usize].stmts.insert(0, st.expect("an increment from each way in"));
            report.dups -= ps.len() - 1;
            changed = true;
        }
        if !changed {
            break;
        }
    }
}

/// A statement that moves no count and reads none of `aliases` but as the
/// base of a field.
fn count_neutral(place: &Place, rv: &RValue, aliases: &[LocalId]) -> bool {
    if matches!(place, Place::Local(l) if aliases.contains(l)) {
        return false;
    }
    match rv {
        // A lookup as well as a pure helper: it writes nothing a program can
        // reach, so it releases nothing, and a count cannot move under it.
        RValue::Call { func: Callee::Runtime(name), .. } => {
            if !crate::rt::find(name)
                .is_some_and(|r| r.flags.has(crate::rt::Flag::PURE) || r.flags.has(crate::rt::Flag::READONLY))
            {
                return false;
            }
        }
        RValue::Call { func: Callee::Intrinsic(..), .. } => {}
        RValue::Call { .. } | RValue::New { .. } | RValue::NapiFrom(_) | RValue::NapiInto(_) | RValue::NapiCall(_)
        | RValue::NapiNew(_) | RValue::NapiExports(_) => return false,
        RValue::Load(Place::Field { .. }) => return true,
        _ => {}
    }
    let mut reads_alias = false;
    rvalue_reads(rv, &mut |o: &Operand| reads_alias |= o.local().is_some_and(|l| aliases.contains(&l)));
    !reads_alias
}

/// A double live into a landing pad reaches it through a slot of its own.
///
/// A value live across an `invoke` and into its pad has to be in one place on
/// both edges, and for a double on x86-64, which has no callee-saved vector
/// register, that place is the stack. LLVM's allocator cannot split a range
/// around an invoke, so it kept the value in memory everywhere it lived: a
/// loop that never reached the invoke paid a store and a reload a turn, the
/// fast copy of a devirtualised call inside a `try` among them. Written to a
/// slot of its own on every edge into the pad and read back at the top of it,
/// the value is no longer live into the pad, and the allocator splits it like
/// any other.
///
/// A call that cannot unwind loses its edge first: LLVM would drop the edge
/// once it saw the callee, but not the store written for it, and a store on
/// both sides of a branch is one it hoists above the branch, into a loop the
/// pad was never reached from.
pub fn pin_handler_doubles(body: &mut Body, unwinds: &dyn Fn(&Callee) -> bool) {
    let mut pruned = false;
    for block in &mut body.blocks {
        if let Term::Call { func, unwind: unwind @ Some(_), .. } = &mut block.term
            && !unwinds(func)
        {
            *unwind = None;
            pruned = true;
        }
    }
    if pruned {
        clear_unreachable(body);
    }
    let mut pads = std::collections::BTreeSet::new();
    for block in &body.blocks {
        if let Term::Call { unwind: Some(pad), .. } | Term::Throw { unwind: Some(pad), .. } = block.term {
            pads.insert(pad);
        }
    }
    if pads.is_empty() {
        return;
    }
    let live_in = live_in_sets(body);
    let preds = body.predecessors();
    // A local written once holds one value everywhere, so nothing is gained
    // and a loop-invariant would stop being one: only what is written again
    // is handed over.
    let mut writes = vec![0u32; body.locals.len()];
    for block in &body.blocks {
        for stmt in &block.stmts {
            if let Some(l) = statement_effects(&stmt.kind).1 {
                writes[l as usize] += 1;
            }
        }
        if let Some(l) = terminator_writes(&block.term) {
            writes[l as usize] += 1;
        }
    }
    // Two calls in one `try` have a pad each and one handler, so the slot is
    // the handler's and not the pad's: read back from a slot a pad, the
    // handler took whichever was read last, which for the first call
    // throwing was the slot only the second had written.
    let mut slots: HashMap<(BlockId, LocalId), LocalId> = HashMap::default();
    for pad in pads {
        let mut doubles: Vec<LocalId> = live_in
            .get(&pad)
            .into_iter()
            .flatten()
            .copied()
            .filter(|&l| {
                let d = &body.locals[l as usize];
                d.ty.is_num() && !d.ty.is_opt() && d.repr == Repr::F64 && !d.boxed && !d.cell && !d.pinned
                    && writes[l as usize] > 1
            })
            .collect();
        doubles.sort_unstable();
        // Read back where the handler starts: a pad that catches is a run
        // of releases ending in the block that does, and anything but a
        // release ahead of that block would make it a cleanup, which lets
        // the exception go on without freeing it.
        let at = if crate::mir::pad_catches(body, pad) { catching_block(body, pad) } else { pad };
        for l in doubles {
            let shadow = match slots.get(&(at, l)) {
                Some(shadow) => *shadow,
                None => {
                    let shadow = body.new_local(body.locals[l as usize].ty.clone(), Repr::F64, None);
                    body.locals[shadow as usize].pinned = true;
                    let span = body.blocks[at as usize].span;
                    body.blocks[at as usize].stmts.insert(
                        0,
                        Stmt::new(StmtKind::Assign(Place::Local(l), RValue::Use(Operand::Copy(Place::Local(shadow)))), span),
                    );
                    slots.insert((at, l), shadow);
                    shadow
                }
            };
            for &from in preds.get(&pad).into_iter().flatten() {
                let span = body.blocks[from as usize].span;
                body.blocks[from as usize].stmts.push(Stmt::new(
                    StmtKind::Assign(Place::Local(shadow), RValue::Use(Operand::Copy(Place::Local(l)))),
                    span,
                ));
            }
        }
    }
}

/// The block a catching pad's run of releases ends in, which is the one
/// `mir::pad_catches` found marked as catching.
fn catching_block(body: &Body, pad: BlockId) -> BlockId {
    let mut cur = pad;
    for _ in 0..=body.blocks.len() {
        if body.blocks[cur as usize].catches {
            return cur;
        }
        match body.blocks[cur as usize].term {
            Term::Goto(n) => cur = n,
            _ => break,
        }
    }
    pad
}

/// Delete every unwind edge that turned out to have nothing behind it, then
/// put the graph back the way it would have been built without one.
///
/// The builder cannot know which calls need a landing pad, because the answer
/// is whether this frame still owns a counted value at that call, and that is
/// what this pass has just decided. So it records the edge everywhere and the
/// ones that earned nothing are removed here. What is left is that a function
/// with nothing to lose emits exactly the IR it emitted before any of this,
/// keeps `nounwind`, and keeps the optimisation that comes with it.
pub fn finish_unwind_edges(body: &mut Body) {
    prune_unwind_edges(body);
    fuse_calls(body);
    clear_unreachable(body);
    split_shared_pads(body);
}

fn has_drop(b: &Block) -> bool {
    b.stmts.iter().any(|s| matches!(s.kind, StmtKind::Drop(_)))
}

/// An edge straight into the fallback pad releases nothing: where the release
/// pass had something to drop it interposed a block of its own, and that block
/// is the edge's target instead. So a bare edge is one whose frame owned
/// nothing at that call, and it can go. A coroutine's exception goes on to
/// `coro::guard`'s catch-all, which is a frame of its own.
fn prune_unwind_edges(body: &mut Body) {
    let Some(fallback) = body.fallback_pad else { return };
    if body.blocks[fallback as usize].catches || has_drop(&body.blocks[fallback as usize]) {
        return;
    }
    for b in 0..body.blocks.len() as BlockId {
        let u = match &mut body.blocks[b as usize].term {
            Term::Call { unwind, .. } | Term::Await { unwind, .. } => unwind,
            _ => continue,
        };
        if *u == Some(fallback) {
            *u = None;
        }
    }
}

/// A call with no unwind edge left is not a terminator any more.
///
/// The builder ended a block at every call so the release pass would have an
/// edge to hang a drop on. Where no drop landed there, the split has no
/// meaning, and folding it back is what keeps the emitted IR identical to
/// what it was before unwinding existed.
fn fuse_calls(body: &mut Body) {
    // A chain of calls folds into its head in one visit, the block's new
    // terminator being read again until it is not one that folds. Keeping
    // `preds` true as terminators move is what lets one pass do it, where a
    // pass per link of the longest chain was quadratic in a function that
    // prints a wide layout.
    let mut preds = body.predecessors();
    for b in 0..body.blocks.len() as BlockId {
        while let Term::Call { func, args, dest, ret, unwind: None } = &body.blocks[b as usize].term {
            let (ret, func, args, dest) = (*ret, func.clone(), args.clone(), dest.clone());
            if ret == b || preds.get(&ret).map(|p| p.len()) != Some(1) {
                break;
            }
            // A pad is entered by the unwinder, so it is never the normal
            // continuation of anything and must not be folded into one.
            if body.blocks[ret as usize].catches {
                break;
            }
            let call = RValue::Call { func, args };
            let span = body.blocks[b as usize].span;
            let stmt = match dest {
                Some(d) => Stmt::new(StmtKind::Assign(d, call), span),
                None => Stmt::new(StmtKind::Eval(call), span),
            };
            let moved = std::mem::take(&mut body.blocks[ret as usize].stmts);
            let term = std::mem::replace(&mut body.blocks[ret as usize].term, Term::Unreachable);
            let blk = &mut body.blocks[b as usize];
            blk.stmts.push(stmt);
            blk.stmts.extend(moved);
            blk.term = term;
            preds.remove(&ret);
            for s in body.blocks[b as usize].term.successors() {
                if let Some(from) = preds.get_mut(&s) {
                    from.iter_mut().filter(|p| **p == ret).for_each(|p| *p = b);
                }
            }
        }
    }
}

/// A block nothing reaches any more still gets emitted, so empty it. Left
/// alone, a `Resume` stranded by pruning would ask for a landing pad value
/// this function no longer has.
pub(crate) fn clear_unreachable(body: &mut Body) {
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

/// Give a pad its own way in where anything also branches to it.
///
/// Two calls in one `try` share a handler, and the release pass interposes a
/// block on whichever of them has something to drop. That leaves the handler
/// reached by an unwind edge from one and an ordinary branch from the other,
/// which LLVM rejects: a `landingpad` block may be entered only by unwinding.
pub(crate) fn split_shared_pads(body: &mut Body) {
    let pads = crate::mir::pad_blocks(body);
    let plain = crate::mir::plain_branch_targets(body);
    for pad in pads {
        if !plain.contains(&pad) {
            continue;
        }
        let span = body.blocks[pad as usize].span;
        let shim = body.new_block();
        body.blocks[shim as usize].term = Term::Goto(pad);
        body.blocks[shim as usize].span = span;
        for b in 0..body.blocks.len() as BlockId {
            let u = match &mut body.blocks[b as usize].term {
                Term::Call { unwind, .. } | Term::Await { unwind, .. } => unwind,
                Term::Throw { unwind, .. } => unwind,
                _ => continue,
            };
            if *u == Some(pad) {
                *u = Some(shim);
            }
        }
    }
}

/// A value read out of a container's slot and consumed where it was read.
///
/// `m.get(k) as number` reads the cell the table holds and takes the number
/// out of it. The value is the table's for as long as nothing touches the
/// table, and a narrowing touches nothing: it reads the tag and the payload.
/// Counting it put an increment, a release and the two switches behind them
/// on every lookup of `benchmarks/core/map_boxed_values.ts`, which was twice
/// bun's time on a program whose table never changes.
///
/// The seed is a load through a slot a lookup handed back, whose `borrows`
/// names the container. The group is every local the value moves into, and
/// it borrows the container when every assignment into the group is the seed,
/// a move within it or a null; every read of it keeps nothing; and no block
/// the value is live over calls anything but a lookup or a throw, stores
/// through a cell or a global, or reassigns the container. Marking the group
/// `borrows` is what keeps the container alive across every read, exactly as
/// it does for the slot.
fn mark_slot_borrows(body: &mut Body, effects: &crate::effects::Effects) {
    let mut seeds = Vec::new();
    for (b, blk) in body.blocks.iter().enumerate() {
        for (i, st) in blk.stmts.iter().enumerate() {
            let StmtKind::Assign(Place::Local(x), rv) = &st.kind else {
                continue;
            };
            let Some(container) = load_container(body, rv) else { continue };
            if *x == container { continue; }
            if counted(body, *x) && !body.locals[*x as usize].boxed {
                seeds.push((b as BlockId, i, *x, container));
            }
        }
    }
    // Liveness is read once for every seed: a group's locals are never a
    // container and no local borrows one of them, so marking a group changes
    // what is live through it and not whether it is live.
    let live_out = live_out_sets(body);
    let mut index = SlotIndex::of(body, &live_out);
    let groups: Vec<(LocalId, Vec<LocalId>, bool, bool)> = seeds
        .into_iter()
        .filter_map(|(b, at, x, container)| {
            slot_borrow_group(body, b, at, x, container, &live_out, &mut index, effects)
                .map(|(g, own, crossed)| (container, g, own, crossed))
        })
        .collect();
    // A group may read elements out of itself, which take counts of their
    // own; a group borrowing from one of those would be read past the region
    // its container's proof covered, so only the outermost of a chain is a
    // borrow. `page[i]` out of a `page` borrowed from `this.pages` is the
    // shape, and the element is what a lookup answers.
    let members: HashSet<LocalId> = groups.iter().flat_map(|(_, g, _, _)| g.iter().copied()).collect();
    for (container, group, own_proof, crossed) in groups {
        // Nor from an element the straight-line pass already borrowed, for
        // the same reason.
        let element_borrow = body.locals[container as usize].borrowed
            && body.locals[container as usize].borrows.is_some_and(|c| matches!(body.ty_of(c).inner(), Ty::Array(_)));
        // Unless its own proof followed the container back to a holder this
        // frame keeps, every call and store in its region asked about each
        // step of the way: then the container being a borrow too is covered.
        if (members.contains(&container) && !own_proof) || element_borrow {
            continue;
        }
        // Nor where the proof needed the container to be the frame's and an
        // earlier pass already made it a borrow.
        if crossed && (members.contains(&container) || body.locals[container as usize].borrowed) {
            continue;
        }
        for l in group {
            body.locals[l as usize].borrowed = true;
            body.locals[l as usize].borrows = Some(container);
        }
    }
}

fn load_container(body: &Body, rv: &RValue) -> Option<LocalId> {
    match rv {
        RValue::Load(Place::Cell(slot)) => body.locals[*slot as usize].borrows,
        RValue::Load(Place::Index { base, .. }) if matches!(body.ty_of(*base).inner(), Ty::Array(_)) => Some(*base),
        // A field of an object, which holds what it points at until the field
        // is written: `this.chars[this.pos]` was a count up and a count down
        // of the array on every character a scanner read.
        RValue::Load(Place::Field { base, .. }) => Some(*base),
        _ => None,
    }
}

/// A runtime helper that cannot come back and cannot unwind, which is a trap:
/// it runs none of the program's code, so it cannot write what a borrow
/// borrows.
fn trap_call(k: &StmtKind) -> bool {
    let rv = match k {
        StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
        _ => return false,
    };
    let RValue::Call { func: Callee::Runtime(name), .. } = rv else { return false };
    crate::rt::find(name).is_some_and(|r| r.flags.has(crate::rt::Flag::NORETURN) && r.flags.has(crate::rt::Flag::NOUNWIND))
}

/// What the slot borrows of a body ask of it, gathered once: which locals
/// each is copied into, and which blocks mention or carry each. A walk of the
/// whole body per lookup was quadratic in a long one; a group's own blocks
/// are the only ones its questions are about.
struct SlotIndex {
    copies: HashMap<LocalId, Vec<LocalId>>,
    mentioned: HashMap<LocalId, Vec<BlockId>>,
    carried: HashMap<LocalId, Vec<BlockId>>,
    null_only: HashMap<LocalId, bool>,
}

impl SlotIndex {
    fn of(body: &Body, live_out: &HashMap<BlockId, HashSet<LocalId>>) -> Self {
        let mut copies: HashMap<LocalId, Vec<LocalId>> = HashMap::default();
        let mut mentioned: HashMap<LocalId, Vec<BlockId>> = HashMap::default();
        for (bi, blk) in body.blocks.iter().enumerate() {
            let bi = bi as BlockId;
            for st in &blk.stmts {
                if let StmtKind::Assign(Place::Local(y), RValue::Use(o)) = &st.kind
                    && let Some(from) = o.local()
                {
                    copies.entry(from).or_default().push(*y);
                }
                let (reads, write) = statement_effects(&st.kind);
                for l in reads.into_iter().chain(write) {
                    mentioned.entry(l).or_default().push(bi);
                }
            }
            let dest = match &blk.term {
                Term::Call { dest: Some(Place::Local(l)), .. } | Term::Await { dest: Some(Place::Local(l)), .. } => Some(*l),
                _ => None,
            };
            for l in terminator_reads(&blk.term).into_iter().chain(dest) {
                mentioned.entry(l).or_default().push(bi);
            }
        }
        let mut carried: HashMap<LocalId, Vec<BlockId>> = HashMap::default();
        for (b, out) in live_out {
            for l in out {
                carried.entry(*l).or_default().push(*b);
            }
        }
        SlotIndex { copies, mentioned, carried, null_only: HashMap::default() }
    }

    /// The blocks a group is mentioned in, and with `live` the ones it is
    /// carried out of as well, in block order.
    fn blocks(&self, group: &[LocalId], live: bool) -> Vec<BlockId> {
        let mut out: Vec<BlockId> = group.iter()
            .flat_map(|l| self.mentioned.get(l).into_iter().flatten()
                .chain(self.carried.get(l).into_iter().flatten().filter(|_| live)))
            .copied()
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
}

fn slot_borrow_group(
    body: &Body,
    b: BlockId,
    at: usize,
    x: LocalId,
    container: LocalId,
    live_out: &HashMap<BlockId, HashSet<LocalId>>,
    index: &mut SlotIndex,
    effects: &crate::effects::Effects,
) -> Option<(Vec<LocalId>, bool, bool)> {
    let field_seed = matches!(&body.blocks[b as usize].stmts[at].kind,
        StmtKind::Assign(_, RValue::Load(Place::Field { .. })));
    // What would take the value out of its container, which a call may do
    // only where its summary says so. Only where this frame keeps the
    // container: a parameter, which its caller holds for the call, or a
    // counted local of its own. A container borrowed in turn may be freed
    // whole by a call, and that is not a question about its elements.
    let taken_by = match &body.blocks[b as usize].stmts[at].kind {
        StmtKind::Assign(_, RValue::Load(Place::Index { base, .. })) => match body.ty_of(*base).inner() {
            Ty::Array(e) => Some(crate::effects::Effect::Elements(effects.elem_key(e))),
            _ => None,
        },
        StmtKind::Assign(_, RValue::Load(Place::Field { owner, index, .. })) => {
            Some(crate::effects::Effect::Field(effects.field_key(owner, *index)))
        }
        StmtKind::Assign(_, RValue::Load(Place::Cell(slot))) => map_values_of(body, *slot, effects),
        _ => None,
    };
    // And what would take the container out of whatever holds it, followed
    // back to a holder this frame keeps.
    let held = container_provenance(body, container, effects, 0);
    // A chain through a field is a field this region must not write either.
    let chain_fields = held.as_ref().is_some_and(|c| c.iter().any(|e| matches!(e, crate::effects::Effect::Field(_))));
    // A call that may take the container out of its holder still leaves the
    // value where the frame keeps the container itself, which it does unless
    // this same pass makes the container a borrow; the group is then kept
    // only where that did not happen, which is what `own_proof` says.
    let chain_crossed = std::cell::Cell::new(false);
    let call_leaves = |func: &Callee, args: &[Operand]| -> bool {
        let (Some(e), Some(chain)) = (&taken_by, &held) else { return false };
        if args.iter().any(|o| matches!(o, Operand::Move(_))) {
            return false;
        }
        let summary = effects.of_call(body, func, args);
        if summary.may(e) {
            return false;
        }
        if chain.iter().any(|c| summary.may(c)) {
            chain_crossed.set(true);
        }
        true
    };
    let statement_leaves = |k: &StmtKind| -> bool {
        match k {
            StmtKind::Assign(_, RValue::Call { func, args }) | StmtKind::Eval(RValue::Call { func, args }) => {
                call_leaves(func, args)
            }
            _ => false,
        }
    };
    // The group: the seed and every local it moves into, closed over copies.
    let mut group = vec![x];
    let mut next = 0;
    while next < group.len() {
        let from = group[next];
        next += 1;
        for &y in index.copies.get(&from).into_iter().flatten() {
            if group.contains(&y) {
                continue;
            }
            if !counted(body, y) || body.locals[y as usize].boxed || y == container {
                return None;
            }
            group.push(y);
        }
    }

    // Every write into the group is the seed, a move within it or a null, and
    // every read of it keeps nothing.
    for bi in index.blocks(&group, false) {
        let blk = &body.blocks[bi as usize];
        for (i, st) in blk.stmts.iter().enumerate() {
            let (reads, write) = statement_effects(&st.kind);
            let writes_group = write.is_some_and(|w| group.contains(&w));
            let reads_group = reads.iter().any(|l| group.contains(l));
            if !writes_group && !reads_group {
                continue;
            }
            if writes_group {
                let seed = bi == b && i == at
                    || matches!(&st.kind, StmtKind::Assign(Place::Local(_), rv)
                        if load_container(body, rv) == Some(container));
                let ok = seed || matches!(&st.kind,
                    StmtKind::Assign(Place::Local(_), RValue::Use(o))
                        if o.local().is_some_and(|l| group.contains(&l)
                            || *index.null_only.entry(l).or_insert_with(|| null_only(body, l)))
                            || matches!(o, Operand::Const(Const::Undef | Const::Null)));
                if !ok {
                    return None;
                }
                continue;
            }
            // Handed to a call that cannot take it out of its container: the
            // callee borrows what it is handed, and counts what it keeps.
            if !slot_borrow_use_is_safe(&st.kind, &group) && !statement_leaves(&st.kind) {
                return None;
            }
        }
        if terminator_reads(&blk.term).iter().any(|l| group.contains(l))
            && !matches!(&blk.term, Term::Call { func, args, .. } if call_leaves(func, args))
        {
            return None;
        }
        if matches!(&blk.term,
            Term::Call { dest: Some(Place::Local(l)), .. }
            | Term::Await { dest: Some(Place::Local(l)), .. }
                if group.contains(l))
        {
            return None;
        }
    }

    // Every statement the value is held across: where the group is live after
    // it, walking each block backwards from what leaves it. A loop makes the
    // container's own reload reachable from the seed, so reachability alone
    // would refuse every lookup in a loop over a module binding.
    for bi in index.blocks(&group, true) {
        let blk = &body.blocks[bi as usize];
        let mut live: HashSet<_> = live_out.get(&bi).into_iter()
            .flatten().copied().filter(|l| group.contains(l)).collect();
        // An unwind successor may still read the element after a callback
        // mutates its container, even when the normal successor is unreachable.
        if !live.is_empty() && matches!(blk.term, Term::Await { .. } | Term::Yield { .. } | Term::Park) {
            return None;
        }
        if !live.is_empty() && matches!(&blk.term, Term::Call { func, args, .. } if !call_leaves(func, args)) {
            return None;
        }
        for st in blk.stmts.iter().rev() {
            if !live.is_empty() {
                let allocation = matches!(&st.kind,
                    StmtKind::Assign(_, RValue::New { ctor: false, args, .. }) if args.is_empty());
                let unsafe_statement = (statement_calls(&st.kind) && !readonly_call(&st.kind) && !allocation
                        && !(field_seed && trap_call(&st.kind)) && !statement_leaves(&st.kind))
                    // Any field written, for a field's borrow or one whose
                    // container was read out of a field: it may be that
                    // field, through another name.
                    || ((field_seed || chain_fields) && matches!(&st.kind, StmtKind::Assign(Place::Field { .. }, _)))
                    || matches!(&st.kind, StmtKind::Assign(Place::Cell(_) | Place::Global(_), _))
                    || stores_through_index(&st.kind)
                    || matches!(&st.kind, StmtKind::Assign(Place::Local(w), _) if *w == container)
                    || matches!(&st.kind, StmtKind::Dup(o) | StmtKind::Drop(o)
                        if o.local() == Some(container));
                if unsafe_statement {
                    return None;
                }
            }
            let (reads, write) = statement_effects(&st.kind);
            if let Some(w) = write { live.remove(&w); }
            live.extend(reads.into_iter().filter(|l| group.contains(l)));
        }
    }
    // Whether the proof above covered the container's own holder, so that it
    // stands whether or not the container is itself a borrow.
    let own_proof = held.as_ref().is_some_and(|c| !c.is_empty()) && !chain_crossed.get();
    Some((group, own_proof, chain_crossed.get()))
}

/// What would take a container out of what holds it, followed back through
/// copies and loads to a holder this frame keeps: a parameter, which its
/// caller holds for the call, or a counted local of its own. `None` where the
/// chain reaches anything else, or more than one definition. `t.types` read
/// off a parameter is the parameter's, and a call that cannot write `types`
/// cannot take the array from it.
fn container_provenance(
    body: &Body,
    l: LocalId,
    effects: &crate::effects::Effects,
    depth: u32,
) -> Option<Vec<crate::effects::Effect>> {
    if body.params.contains(&l) {
        return Some(Vec::new());
    }
    // A counted local holds what it holds, unless it is a copy or a load,
    // which is what this same pass may yet turn into a borrow: its chain is
    // followed whatever it is today.
    let owns = counted(body, l) && !body.locals[l as usize].borrowed;
    if depth > 8 {
        return owns.then(Vec::new);
    }
    let mut def = None;
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(w), rv) = &st.kind
                && *w == l
            {
                if def.is_some() {
                    return owns.then(Vec::new);
                }
                def = Some(rv);
            }
        }
        if matches!(&blk.term, Term::Call { dest: Some(Place::Local(w)), .. } | Term::Await { dest: Some(Place::Local(w)), .. } if *w == l) {
            return owns.then(Vec::new);
        }
    }
    let Some(def) = def else { return owns.then(Vec::new) };
    match def {
        RValue::Use(Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m))) => {
            container_provenance(body, *m, effects, depth + 1)
        }
        RValue::Load(Place::Field { base, owner, index }) => {
            let mut chain = container_provenance(body, *base, effects, depth + 1)?;
            chain.push(crate::effects::Effect::Field(effects.field_key(owner, *index)));
            Some(chain)
        }
        RValue::Load(Place::Index { base, .. }) => match body.ty_of(*base).inner() {
            Ty::Array(e) => {
                let mut chain = container_provenance(body, *base, effects, depth + 1)?;
                chain.push(crate::effects::Effect::Elements(effects.elem_key(e)));
                Some(chain)
            }
            _ => None,
        },
        RValue::Load(Place::Cell(slot)) => match (map_values_of(body, *slot, effects), body.locals[*slot as usize].borrows) {
            (Some(taken), Some(map)) => {
                let mut chain = container_provenance(body, map, effects, depth + 1)?;
                chain.push(taken);
                Some(chain)
            }
            _ => owns.then(Vec::new),
        },
        _ => owns.then(Vec::new),
    }
}

/// What takes a value out of the `Map` slot a lookup handed back: a write to
/// a table of that kind of value. `None` for a slot into anything else.
fn map_values_of(body: &Body, slot: LocalId, effects: &crate::effects::Effects) -> Option<crate::effects::Effect> {
    let map = body.locals[slot as usize].borrows?;
    match body.ty_of(map).inner() {
        Ty::Map(_, v) => Some(crate::effects::Effect::MapValues(effects.elem_key(v))),
        _ => None,
    }
}

/// A local that only ever holds `undefined` or `null`, which is what the
/// absent arm of a lookup moves into the result: nothing to count either way.
fn null_only(body: &Body, l: LocalId) -> bool {
    if body.params.contains(&l) || body.blocks.iter().any(|block| matches!(&block.term,
        Term::Call { dest: Some(Place::Local(w)), .. }
        | Term::Await { dest: Some(Place::Local(w)), .. } if *w == l))
    { return false; }
    body.blocks.iter().flat_map(|blk| &blk.stmts).all(|st| match &st.kind {
        StmtKind::Assign(Place::Local(w), rv) if *w == l => {
            matches!(rv, RValue::Use(Operand::Const(Const::Undef | Const::Null)))
        }
        StmtKind::Assign(Place::Cell(w), _) => *w != l,
        _ => true,
    })
}

/// The reads a slot borrow may be put to: what `borrow_use_is_safe` allows,
/// and the questions a narrowing asks of a tagged word.
fn slot_borrow_use_is_safe(k: &StmtKind, group: &[LocalId]) -> bool {
    if borrow_use_is_safe(k, group) {
        return true;
    }
    let StmtKind::Assign(Place::Local(_), rv) = k else { return false };
    match rv {
        RValue::SumTag(o) | RValue::DescIs { value: o, .. } | RValue::DescWord(o)
        | RValue::DescId(o) | RValue::SumGet { value: o, .. } | RValue::UnionIndex(o) => {
            o.local().is_some_and(|l| group.contains(&l))
        }
        RValue::Binary(BinOp::Eq | BinOp::Ne, a, c) => {
            a.local().is_some_and(|l| group.contains(&l)) && matches!(c, Operand::Const(_))
        }
        _ => false,
    }
}

/// A local that names a value under another sum's numbering without keeping it
/// alive.
///
/// Tags belong to a sum rather than to the program, so narrowing a union
/// renumbers its members and a `typeof` test after an earlier one reads a
/// *re-tagged* value rather than the one the parameter holds. That re-tag is
/// the same object: it moves nothing and allocates nothing, it only spells the
/// member differently. Counting it puts an increment and a release around every
/// narrowing, and a chain of `typeof` tests is nothing but narrowings, so
/// `shape(u)` over an `unknown` paid three of each to ask three questions.
///
/// What would make the borrow false is the value going away while the re-tag is
/// live. So the source has to be a parameter that the body never assigns: one
/// arrives held by the caller for the whole call, and an assignment is what
/// would end that. `borrows` then keeps it alive across every read of the
/// re-tag, exactly as it does for a pointer into a container.
/// A payload read can borrow from the same root: the tagged box owns its
/// payload, and neither extracting nor re-tagging it replaces that reference.
fn mark_sum_borrows(body: &mut Body) {
    if body.params.is_empty() {
        return;
    }
    // A parameter the body assigns is no longer what the caller handed over.
    let mut written: HashSet<LocalId> = HashSet::default();
    for b in &body.blocks {
        for st in &b.stmts {
            // A captured parameter is assigned through the cell that holds it,
            // which changes the value just as plainly as naming the local does.
            if let StmtKind::Assign(Place::Local(w) | Place::Cell(w), _) = &st.kind {
                written.insert(*w);
            }
        }
    }
    let root_ok =
        |l: LocalId| body.params.contains(&l) && !written.contains(&l);

    // What each local is assigned, over the whole body rather than one block: a
    // local that is a re-tag on one path and something else on another is not a
    // borrow on either.
    #[derive(Clone, Copy, PartialEq)]
    enum Src {
        /// Only the `undefined` every counted local starts as.
        Empty,
        /// The same object as this local, under another name.
        Same(LocalId),
        Bad,
    }
    let mut src: Vec<Src> = vec![Src::Empty; body.locals.len()];
    for b in &body.blocks {
        for st in &b.stmts {
            let StmtKind::Assign(Place::Local(t), rv) = &st.kind else { continue };
            let from = match rv {
                // The initialiser, which holds nothing and so ends no borrow.
                RValue::Use(Operand::Const(Const::Undef)) => continue,
                RValue::SumRetag { value: o, .. } | RValue::SumGet { value: o, .. }
                    | RValue::Use(o) => o.local(),
                // A temporary read back as itself, which is how the builder
                // carries a converted value from where it was made to the
                // name it is given.
                RValue::Load(Place::Local(m)) => Some(*m),
                _ => sum_view(body, rv).and_then(|o| o.local()),
            };
            let next = match from {
                Some(l) => Src::Same(l),
                None => Src::Bad,
            };
            let slot = &mut src[*t as usize];
            *slot = match *slot {
                Src::Empty => next,
                cur if cur == next => cur,
                _ => Src::Bad,
            };
        }
    }

    // A chain of them is one borrow of the root: the builder puts the re-tag in
    // a temporary and the narrowed name reads that.
    let views = SumViews::of(body);
    let mut group = HashMap::default();
    for l in 0..body.locals.len() as LocalId {
        if !counted(body, l) || body.locals[l as usize].boxed {
            continue;
        }
        let mut cur = l;
        let mut root = None;
        // Bounded by the chain it walks, and a cycle cannot be a borrow.
        for _ in 0..body.locals.len() {
            match src[cur as usize] {
                Src::Same(next) if root_ok(next) => {
                    root = Some(next);
                    break;
                }
                Src::Same(next) if next != cur => cur = next,
                _ => break,
            }
        }
        // Only a chain that began at a re-tag is one: a plain copy of a
        // parameter is what `mark_borrowed_params` already answers, and taking
        // it here would borrow a value the body means to keep.
        if !matches!(src[l as usize], Src::Same(_)) {
            continue;
        }
        let Some(root) = root else { continue };
        if !views.somewhere(l, root) {
            continue;
        }
        group.insert(l, root);
    }
    loop {
        let borrowing = group.keys().copied().collect();
        let kept = retained_locals(body, &borrowing);
        let before = group.len();
        group.retain(|local, _| !kept.contains(local));
        if group.len() == before { break; }
    }
    for (local, root) in group {
        body.locals[local as usize].borrowed = true;
        body.locals[local as usize].borrows = Some(root);
    }
}

/// The body's re-tags and payload reads of a local, and its plain copies,
/// read once rather than once per candidate.
struct SumViews {
    /// The local each `SumRetag` or `SumGet` reads, and the one it writes.
    views: HashMap<LocalId, Vec<LocalId>>,
    /// `t = of` copies, as `(t, of)`.
    copies: HashSet<(LocalId, LocalId)>,
}

impl SumViews {
    fn of(body: &Body) -> Self {
        let mut views: HashMap<LocalId, Vec<LocalId>> = HashMap::default();
        let mut copies = HashSet::default();
        for b in &body.blocks {
            for st in &b.stmts {
                let StmtKind::Assign(Place::Local(t), rv) = &st.kind else { continue };
                match rv {
                    RValue::SumRetag { value: o, .. } | RValue::SumGet { value: o, .. } => {
                        if let Some(root) = o.local() {
                            views.entry(root).or_default().push(*t);
                        }
                    }
                    RValue::Use(o) => {
                        if let Some(of) = o.local() {
                            copies.insert((*t, of));
                        }
                    }
                    RValue::Load(Place::Local(of)) => {
                        copies.insert((*t, *of));
                    }
                    _ => {
                        if let Some(root) = sum_view(body, rv).and_then(|o| o.local()) {
                            views.entry(root).or_default().push(*t);
                        }
                    }
                }
            }
        }
        SumViews { views, copies }
    }

    /// Whether the chain extracts or re-tags a payload held by the root:
    /// `from` is one of root's views, or a copy of one.
    ///
    /// Through any chain of views and copies after the first view: the
    /// builder puts an untag, a tag for the wider sum and the name it is given
    /// in three temporaries, and each is still the root's payload.
    fn somewhere(&self, from: LocalId, root: LocalId) -> bool {
        let Some(first) = self.views.get(&root) else { return false };
        let mut seen: HashSet<LocalId> = first.iter().copied().collect();
        let mut work: Vec<LocalId> = first.clone();
        while let Some(t) = work.pop() {
            if t == from {
                return true;
            }
            let next = self.views.get(&t).into_iter().flatten().copied()
                .chain(self.copies.iter().filter(|(_, of)| *of == t).map(|(to, _)| *to));
            for n in next.collect::<Vec<_>>() {
                if seen.insert(n) {
                    work.push(n);
                }
            }
        }
        false
    }
}

/// A local that names an element of a container without keeping it alive.
///
/// `const p = ps[i]` reads a pointer the array already holds. Counting it costs
/// an increment and a release per turn of the loop around it, and buys nothing
/// while the array itself is alive and still holds that element: the array's
/// own reference is what keeps the object there.
///
/// What makes that false is the array losing the element while the borrow is
/// live, which is a store through an index, or any call, since a call may pop
/// or splice or reassign. So the elision asks for a straight run of statements
/// in one block with neither in it. That is a narrow rule and deliberately so:
/// it is the shape a hot loop has, and it is the shape whose proof is one
/// sentence. `--rc-check` poisons a freed block, so a borrow that outlived its
/// element traps rather than reading rubbish.
fn mark_element_borrows(body: &mut Body) {
    let live_out = live_out_sets(body);
    let preds = predecessor_counts(body);
    let confinement = Confinement::of(body);
    // The locals this pass made borrows. An element of one of those takes a
    // count of its own: the outer borrow's region was proved without its
    // reads, which `borrow_use_is_safe` lets it make.
    let mut marked: HashSet<LocalId> = HashSet::default();
    for b in 0..body.blocks.len() as BlockId {
        for seed in element_borrow_seeds(body, b) {
            if marked.contains(&seed.1) {
                continue;
            }
            let Some(group) = borrow_group(body, b, seed, &live_out, &preds, &confinement) else { continue };
            for l in group {
                body.locals[l as usize].borrowed = true;
                body.locals[l as usize].borrows = Some(seed.1);
                marked.insert(l);
            }
        }
    }
}

/// Statements in this block that read an element out of a container, as
/// `(statement index, container)`.
fn element_borrow_seeds(body: &Body, b: BlockId) -> Vec<(usize, LocalId)> {
    let mut out = Vec::new();
    for (i, st) in body.blocks[b as usize].stmts.iter().enumerate() {
        let StmtKind::Assign(Place::Local(p), RValue::Load(Place::Index { base, .. })) = &st.kind
        else {
            continue;
        };
        if counted(body, *p) && !body.locals[*p as usize].boxed {
            out.push((i, *base));
        }
    }
    out
}

/// Every local the seeded value flows into by a bare copy, or `None` where any
/// of them is used in a way the elision cannot account for.
fn borrow_group(
    body: &Body,
    b: BlockId,
    seed: (usize, LocalId),
    live_out: &HashMap<BlockId, HashSet<LocalId>>,
    preds: &[u32],
    confinement: &Confinement,
) -> Option<Vec<LocalId>> {
    let (at, container) = seed;
    let StmtKind::Assign(Place::Local(root), _) = &body.blocks[b as usize].stmts[at].kind else {
        return None;
    };
    let mut group = vec![*root];

    // Whether the region may cross a call. What decides it is the container
    // rather than the callee: nothing outside this body can name it, so no
    // call can pop or splice it, and it is still live where each block ends,
    // so nothing released it while the borrow was open. A hot loop satisfies
    // both, which is the shape this is for: `xs[i].m()` was paying an
    // increment and a decrement a turn for a reference the array held
    // throughout.
    let across_calls = confinement.confined(container);

    // The blocks the borrow is live over, as (block, its last read). One
    // block unless the region crosses a call, and a call ends a block here,
    // so `c.value = c.value + 1` is three of them.
    let mut region: Vec<(BlockId, usize)> = Vec::new();
    let mut cur = b;
    let mut from = at + 1;
    loop {
        if across_calls && !live_out.get(&cur).is_some_and(|s| s.contains(&container)) {
            return None;
        }
        let stmts = &body.blocks[cur as usize].stmts;
        let mut last = if cur == b { at } else { 0 };
        let mut stopped = false;
        for (i, st) in stmts.iter().enumerate().skip(from) {
            // A store through an index may replace the very element being
            // borrowed, and a call may pop, splice or reassign the container
            // unless it provably cannot reach it, or is a lookup that writes
            // nothing.
            if stores_through_index(&st.kind)
                || (statement_calls(&st.kind)
                    && !readonly_call(&st.kind)
                    && !(across_calls && !reads_any(&st.kind, &[container])))
            {
                stopped = true;
                break;
            }
            match &st.kind {
                StmtKind::Assign(Place::Local(q), RValue::Use(o))
                    if o.local().is_some_and(|l| group.contains(&l)) =>
                {
                    if !counted(body, *q) || body.locals[*q as usize].boxed {
                        return None;
                    }
                    group.push(*q);
                    last = i;
                }
                _ => {
                    if reads_any(&st.kind, &group) {
                        if !borrow_use_is_safe(&st.kind, &group) {
                            return None;
                        }
                        last = i;
                    }
                }
            }
            // Reassigning the container releases the array the borrow points
            // into.
            if matches!(&st.kind, StmtKind::Assign(Place::Local(w), _) if *w == container) {
                stopped = true;
                break;
            }
        }
        region.push((cur, last));

        // On into the block the call returns to, when that call is its only
        // way in. A join reached from anywhere else would need the borrow to
        // hold on paths this never looked at.
        if stopped || !across_calls {
            break;
        }
        let Term::Call { args, ret, .. } = &body.blocks[cur as usize].term else { break };
        if args.iter().any(|o| o.local() == Some(container))
            || preds.get(*ret as usize).copied().unwrap_or(2) != 1
            || region.iter().any(|(x, _)| x == ret)
        {
            break;
        }
        cur = *ret;
        from = 0;
    }

    // Every read has to be inside the region just walked. One outside it is
    // past a call this could not follow, or after the container changed.
    if !reads_confined(body, &region, &group, container, across_calls) {
        return None;
    }
    Some(group)
}

/// How many blocks branch to each block.
fn predecessor_counts(body: &Body) -> Vec<u32> {
    let mut n = vec![0u32; body.blocks.len()];
    for blk in &body.blocks {
        for s in blk.term.successors() {
            if let Some(c) = n.get_mut(s as usize) {
                *c += 1;
            }
        }
    }
    n
}

/// Whether anything outside this body could name the container.
///
/// To pop, splice or reassign an array, something has to hold it. So a call
/// cannot disturb one this function made and never let out, and an element
/// borrowed across that call is still the array's to keep alive.
///
/// Every mention of the local has to be one of four shapes: the definition
/// that makes it, an index either way, its length, and an argument to a
/// runtime helper. The last is the one worth stating: the convention is that a
/// helper borrows what it is passed, and one that keeps a reference keeps it
/// by storing through a slot, which is a store this test sees and refuses.
/// Anything else, being copied into a local that escapes included, answers no.
///
/// `--rc-check` poisons a freed block, so a borrow this let through wrongly
/// traps at the read rather than reading rubbish.
///
/// The locals that may name one array are a class: the builder brings one
/// into being through a temporary and a move, so asking only about the name
/// the program wrote would miss where it came from. Every class is judged in
/// one walk of the body; judging each container in a walk of its own was
/// quadratic in a long body.
struct Confinement {
    class: Vec<usize>,
    holds: HashMap<usize, bool>,
}

impl Confinement {
    fn of(body: &Body) -> Self {
        let n = body.locals.len();
        let mut parent: Vec<usize> = (0..n).collect();
        fn root(parent: &mut [usize], mut x: usize) -> usize {
            while parent[x] != x {
                parent[x] = parent[parent[x]];
                x = parent[x];
            }
            x
        }
        for blk in &body.blocks {
            for st in &blk.stmts {
                let StmtKind::Assign(Place::Local(d), RValue::Use(o)) = &st.kind else { continue };
                let Some(src) = o.local() else { continue };
                if (*d as usize) < n && (src as usize) < n {
                    let (a, b) = (root(&mut parent, *d as usize), root(&mut parent, src as usize));
                    parent[a] = b;
                }
            }
        }
        let class: Vec<usize> = (0..n).map(|l| root(&mut parent, l)).collect();
        let mut members: HashMap<usize, Vec<LocalId>> = HashMap::default();
        for (l, c) in class.iter().enumerate() {
            members.entry(*c).or_default().push(l as LocalId);
        }
        // Alive until something disqualifies it; and something must make the
        // container, a parameter's array being someone else's.
        let mut alive: HashMap<usize, bool> = HashMap::default();
        let mut made: HashSet<usize> = HashSet::default();
        for p in &body.params {
            if let Some(c) = class.get(*p as usize) {
                alive.insert(*c, false);
            }
        }
        let class_of = |l: LocalId| class.get(l as usize).copied();
        for blk in &body.blocks {
            for st in &blk.stmts {
                let (reads, write) = statement_effects(&st.kind);
                let mut mentioned: Vec<usize> = reads.iter().filter_map(|l| class_of(*l)).collect();
                mentioned.extend(write.and_then(class_of));
                mentioned.sort_unstable();
                mentioned.dedup();
                for c in mentioned {
                    if !*alive.entry(c).or_insert(true) {
                        continue;
                    }
                    let alias = &members[&c];
                    let names = |l: &LocalId| class_of(*l) == Some(c);
                    let ok = if write.is_some_and(|w| names(&w)) {
                        match &st.kind {
                            StmtKind::Assign(_, RValue::Use(o)) => {
                                matches!(o, Operand::Const(Const::Undef)) || o.local().is_some_and(|l| names(&l))
                            }
                            StmtKind::Assign(_, RValue::Array { .. } | RValue::Call { func: Callee::Runtime(_), .. }) => {
                                made.insert(c);
                                !reads.iter().any(names)
                            }
                            _ => false,
                        }
                    } else {
                        mention_is_confining(&st.kind, alias)
                    };
                    if !ok {
                        alive.insert(c, false);
                    }
                }
            }
            if !matches!(&blk.term, Term::Call { func: Callee::Runtime(_), .. }) {
                for l in terminator_reads(&blk.term) {
                    if let Some(c) = class_of(l) {
                        alive.insert(c, false);
                    }
                }
            }
        }
        let holds = made.into_iter().map(|c| (c, alive.get(&c).copied().unwrap_or(true))).collect();
        Confinement { class, holds }
    }

    fn confined(&self, container: LocalId) -> bool {
        self.class.get(container as usize).and_then(|c| self.holds.get(c)).copied().unwrap_or(false)
    }
}

/// The uses that leave a container unreachable from anywhere else: an index
/// either way, its length, and an argument to a runtime helper.
fn mention_is_confining(k: &StmtKind, alias: &[LocalId]) -> bool {
    let names = |l: LocalId| alias.contains(&l);
    let rv = match k {
        StmtKind::Assign(Place::Index { base, index }, rv) => {
            // Storing into it is fine. Storing it into itself is not.
            return names(*base)
                && !index.local().is_some_and(names)
                && !rvalue_touches(rv, alias);
        }
        StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
        _ => return false,
    };
    match rv {
        RValue::Load(Place::Index { base, index }) => {
            names(*base) && !index.local().is_some_and(names)
        }
        RValue::Len(o) => o.local().is_some_and(names),
        // A helper borrows what it is handed, and one that keeps a reference
        // keeps it by storing through a slot, which is a store this sees.
        RValue::Call { func: Callee::Runtime(_), .. } => true,
        _ => false,
    }
}

/// Whether a statement can run arbitrary code.
fn statement_calls(k: &StmtKind) -> bool {
    let rv = match k {
        StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
        _ => return false,
    };
    // A `new` whose constructor is a call of its own is an allocation, which
    // runs nothing and can take nothing out of anything.
    matches!(rv, RValue::Call { .. } | RValue::New { ctor: true, .. })
}

/// A call to a runtime helper that is a lookup, which `Flag::READONLY` says:
/// it keeps none of its arguments and writes nothing the program can reach,
/// so it neither ends a borrow nor is an unsafe use of one.
fn readonly_call(k: &StmtKind) -> bool {
    let rv = match k {
        StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
        _ => return false,
    };
    let RValue::Call { func: Callee::Runtime(name), .. } = rv else { return false };
    crate::rt::find(name).is_some_and(|r| r.flags.has(crate::rt::Flag::READONLY))
}

fn stores_through_index(k: &StmtKind) -> bool {
    matches!(k, StmtKind::Assign(Place::Index { .. }, _))
}

fn reads_any(k: &StmtKind, group: &[LocalId]) -> bool {
    let (reads, _) = statement_effects(k);
    reads.iter().any(|l| group.contains(l))
}

/// The uses a borrow may be put to: reading one of its fields, writing one, and
/// the handful of reads that answer a question about the value without keeping
/// it. Anything else either keeps the value somewhere the borrow does not cover
/// or hands it to something that might.
fn borrow_use_is_safe(k: &StmtKind, group: &[LocalId]) -> bool {
    match k {
        StmtKind::Assign(Place::Local(_), RValue::Load(Place::Field { base, .. })) => {
            group.contains(base)
        }
        StmtKind::Assign(Place::Field { base, .. }, rv) => {
            group.contains(base) && !rvalue_touches(rv, group)
        }
        // `x instanceof C` loads the vtable pointer and compares it, `typeof`
        // of a union reads the tag beside the payload, and a length is a field
        // of the header. None of the three can outlive the statement.
        StmtKind::Assign(Place::Local(_), RValue::IsInstance { value, .. }) => {
            value.local().is_some_and(|l| group.contains(&l))
        }
        StmtKind::Assign(Place::Local(_), RValue::UnionTag { value, .. }) => {
            value.local().is_some_and(|l| group.contains(&l))
        }
        StmtKind::Assign(Place::Local(_), RValue::Len(o)) => {
            o.local().is_some_and(|l| group.contains(&l))
        }
        // An element read out of it, which takes a count of its own where it
        // is read, as a field read does.
        StmtKind::Assign(Place::Local(_), RValue::Load(Place::Index { base, index })) => {
            group.contains(base) && !index.local().is_some_and(|l| group.contains(&l))
        }
        // A lookup answers a question about what it is handed and keeps none
        // of it, which `m.get(keys[i])` is.
        _ => readonly_call(k),
    }
}

fn rvalue_touches(rv: &RValue, group: &[LocalId]) -> bool {
    let mut hit = false;
    rvalue_reads(rv, &mut |o: &Operand| {
        if o.local().is_some_and(|l| group.contains(&l)) {
            hit = true;
        }
    });
    hit
}

/// Whether every read of the group in the whole body falls inside this block,
/// at or before `last`.
fn reads_confined(
    body: &Body,
    region: &[(BlockId, usize)],
    group: &[LocalId],
    container: LocalId,
    across_calls: bool,
) -> bool {
    let upto = |b: BlockId| region.iter().find(|(x, _)| *x == b).map(|(_, l)| *l);
    for (bi, blk) in body.blocks.iter().enumerate() {
        let here = upto(bi as BlockId);
        for (i, st) in blk.stmts.iter().enumerate() {
            if !reads_any(&st.kind, group) {
                continue;
            }
            if here.is_none_or(|l| i > l) {
                return false;
            }
        }
        let ends = terminator_reads(&blk.term);
        if ends.iter().any(|l| group.contains(l)) {
            // A block in the region may end on a call that reads the borrow.
            // That is the common case rather than a corner: a call that can
            // unwind is a terminator here, so a method call on an element ends
            // its block.
            let ok = across_calls && here.is_some() && !ends.contains(&container);
            if !ok {
                return false;
            }
        }
    }
    true
}

/// A parameter the function only reads.
///
/// The convention is that an argument is borrowed: the caller holds it for the
/// whole call, and its own release lands where the call returns. So the callee
/// needs no reference of its own unless it keeps the value somewhere that
/// outlives the call, which means storing it into a container, building it into
/// an aggregate, returning it, throwing it, or copying it into a local that
/// might do any of those.
///
/// A parameter the body writes is not one of these either. A borrowed local
/// emits no counting at all, so an owned value assigned into one, `p = p +
/// "x"`, was held by nothing and released by nobody: 128 bytes a turn, which
/// `tests/leaks/reassigned_parameter.ts` holds flat. Counted, the write
/// releases what the parameter held and the exit releases what it wrote.
///
/// Every counted parameter was incremented on entry before this. On
/// `09_method_calls`, ten million calls to a one-line method, that was 15 ms
/// against 0.
fn mark_borrowed_params(body: &mut Body) {
    if body.params.is_empty() {
        return;
    }
    let written = written_locals(body);
    let seeds: HashSet<LocalId> =
        body.params.iter().copied().filter(|p| !written.contains(p)).collect();
    let defs = copy_defs(body);
    // A copy of a parameter the body only reads is the parameter's borrow
    // under another name, exactly as a copy of a stable binding's read is.
    let eligible = |l: LocalId| -> bool {
        let d = &body.locals[l as usize];
        !d.borrowed && !d.boxed && !d.cell && !d.on_stack
    };
    let mut group = close_borrow_group(body, &defs, seeds.clone(), eligible);
    // A parameter the body stores or builds into something stays borrowed
    // all the same: the store takes the reference it keeps where it is made
    // (`counted_operand`), so the paths that only read it pay nothing.
    // Owned, it paid an increment on entry and a release on the way out on
    // every path: `writeOrBuffer`'s chunk, encoding and callback, which only
    // the buffered path keeps. Not in a body that suspends, and not one the
    // body moves, awaits or yields, which hand the value over themselves.
    if body.coroutine.is_none() {
        let mut handed: HashSet<LocalId> = HashSet::default();
        for blk in &body.blocks {
            for st in &blk.stmts {
                let mut note = |o: &Operand| {
                    if let Operand::Move(Place::Local(l)) = o {
                        handed.insert(*l);
                    }
                };
                match &st.kind {
                    StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rvalue_reads(rv, &mut note),
                    StmtKind::Dup(o) | StmtKind::Drop(o) => note(o),
                    _ => {}
                }
            }
            match &blk.term {
                Term::Yield { value: o, .. } => {
                    if let Some(l) = o.local() {
                        handed.insert(l);
                    }
                }
                Term::Await { promise, .. } => {
                    if let Some(l) = promise.local() {
                        handed.insert(l);
                    }
                }
                Term::Call { args, .. } => {
                    for a in args {
                        if let Operand::Move(Place::Local(l)) = a {
                            handed.insert(*l);
                        }
                    }
                }
                _ => {}
            }
        }
        for p in seeds.iter().copied() {
            if !handed.contains(&p) && eligible(p) {
                group.insert(p);
            }
        }
        // And every other name for one, `const name = eventName`, which a
        // store keeps as well: a local all of whose definitions copy the
        // borrow is the borrow, and the store takes its reference the same.
        let mut changed = true;
        while changed {
            changed = false;
            for l in 0..body.locals.len() as LocalId {
                if group.contains(&l) || !eligible(l) || handed.contains(&l) || defs[l as usize].is_empty() {
                    continue;
                }
                let joins = defs[l as usize].iter().all(|d| match d {
                    CopyDef::Undef | CopyDef::Null | CopyDef::Persistent => true,
                    CopyDef::Copy(m) => group.contains(m),
                    _ => false,
                }) && defs[l as usize].iter().any(|d| matches!(d, CopyDef::Copy(_)));
                if joins {
                    group.insert(l);
                    changed = true;
                }
            }
        }
    }
    for l in group {
        body.locals[l as usize].borrowed = true;
    }
}

/// The locals a body assigns anywhere, by a statement or by a call answering
/// into one.
fn written_locals(body: &Body) -> HashSet<LocalId> {
    let mut out: HashSet<LocalId> = HashSet::default();
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(l), _) = &st.kind {
                out.insert(*l);
            }
        }
        if let Term::Call { dest: Some(Place::Local(l)), .. }
        | Term::Await { dest: Some(Place::Local(l)), .. } = &blk.term
        {
            out.insert(*l);
        }
    }
    out
}

/// The locals this body keeps a value of past the statement that read it.
///
/// Storing into a container, building an aggregate, boxing, returning and
/// throwing all outlive the read, and so does a copy into a local that does
/// any of those. Everything else is a borrow: a call holds its arguments for
/// the length of the call and the caller holds them across it.
///
/// A copy keeps its source only where the copy is itself kept, which is a
/// fixed point over the copies. A copy into a counted local takes a reference
/// of its own where it is made, so what the copy goes on to do is paid for
/// there and says nothing about the source. Reading every copy as a keep put
/// an increment and a release of two strings on every call of a function
/// whose only keep was the message of the error it throws on its cold path,
/// `whole` in `lib/global/temporal/duration.ts`, and that function is called
/// once per field of every duration the library takes.
///
/// `borrowing` is the set being considered for a borrow of its own, and a copy
/// into one of those keeps nothing: it is the same borrow under another name,
/// and its own uses are in this walk too. `mark_borrowed_params` passes an
/// empty set, a parameter arriving borrowed already.
fn retained_locals(body: &Body, borrowing: &HashSet<LocalId>) -> HashSet<LocalId> {
    let mut retained: HashSet<LocalId> = HashSet::default();
    // Each copy `w = o` between locals, to be followed once the direct keeps
    // are known.
    let mut copies: Vec<(LocalId, LocalId)> = Vec::new();
    let note = |o: &Operand, retained: &mut HashSet<LocalId>| {
        if let Some(l) = o.local() {
            retained.insert(l);
        }
    };

    for b in &body.blocks {
        for st in &b.stmts {
            match &st.kind {
                StmtKind::Assign(place, rv) => {
                    if let (Place::Local(w), RValue::Use(_) | RValue::SumRetag { .. }) =
                        (place, rv)
                        && borrowing.contains(w)
                    {
                        continue;
                    }
                    // A pointer put under a tag is followed the way a re-tag
                    // is: a copy into a local, a keep into anything else.
                    if let Some(o) = sum_view(body, rv) {
                        match (place, o.local()) {
                            (Place::Local(w), Some(from)) => {
                                if !borrowing.contains(w) {
                                    copies.push((*w, from));
                                }
                            }
                            _ => note(o, &mut retained),
                        }
                        continue;
                    }
                    // The base of a field or an index is inspected, not kept.
                    // What is stored *into* one is.
                    match rv {
                        RValue::Use(o) => match (place, o.local()) {
                            (Place::Local(w), Some(from)) => copies.push((*w, from)),
                            _ => note(o, &mut retained),
                        },
                        // A re-tag rewrites a pointer's low bits and answers
                        // the same allocation, so storing one into a container
                        // keeps what the operand named. Into a local it is a
                        // view of the same value, which `mark_sum_borrows`
                        // answers and which this follows as a copy.
                        RValue::SumRetag { value: o, .. } => match (place, o.local()) {
                            (Place::Local(w), Some(from)) => copies.push((*w, from)),
                            _ => note(o, &mut retained),
                        },
                        RValue::Load(Place::Local(l)) => {
                            retained.insert(*l);
                        }
                        RValue::New { args: xs, .. }
                        | RValue::Array { items: xs, .. }
                        | RValue::Object { fields: xs, .. }
                        | RValue::Tuple { items: xs, .. }
                        | RValue::Closure { env: xs, .. } => {
                            for x in xs {
                                note(x, &mut retained);
                            }
                        }
                        RValue::NewCell(o)
                        | RValue::Box(o, _)
                        | RValue::SumNew { value: o, .. }
                        | RValue::IfaceNew { value: o, .. }
                        | RValue::ToBits(o) => {
                            note(o, &mut retained)
                        }
                        _ => {}
                    }
                    let _ = place;
                }
                StmtKind::Eval(rv) => match rv {
                    RValue::New { args: xs, .. }
                    | RValue::Array { items: xs, .. }
                    | RValue::Object { fields: xs, .. }
                    | RValue::Tuple { items: xs, .. }
                    | RValue::Closure { env: xs, .. } => {
                        for x in xs {
                            note(x, &mut retained);
                        }
                    }
                    RValue::NewCell(o)
                        | RValue::Box(o, _)
                        | RValue::SumNew { value: o, .. }
                        | RValue::IfaceNew { value: o, .. }
                        | RValue::ToBits(o) => {
                        note(o, &mut retained)
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        // A return or a throw does not keep what it names: `rewrite_block`
        // gives a borrow it hands on an increment of its own right there, so
        // a parameter answered on one path stays borrowed on every other.
    }
    let mut grew = true;
    while grew {
        grew = false;
        for (to, from) in &copies {
            if retained.contains(to) && retained.insert(*from) {
                grew = true;
            }
        }
    }
    retained
}

/// A local every one of whose values the escape analysis kept in the frame.
///
/// Counting one is pure cost: nothing outlives the frame, so the count only
/// ever goes from one to zero, and passing the slot's address to a helper is
/// what stops LLVM promoting the object into registers. `09_method_calls` went
/// from 0 ms to 16 ms on exactly that. What still has to happen where the local
/// dies is releasing the fields it holds.
fn mark_frame_locals(body: &mut Body) {
    let n = body.locals.len();
    // A local is frame-only until something proves otherwise, and one copy from
    // a heap value is enough. The builder routes a `new` through a chain of
    // temporaries before it reaches the named local, so this follows copies to
    // a fixed point rather than looking only at the assignment that allocates.
    let mut heap = vec![false; n];
    let mut assigned = vec![false; n];
    let mut owns = vec![false; n];
    let mut copies: Vec<Vec<LocalId>> = vec![Vec::new(); n];

    for &p in &body.params {
        heap[p as usize] = true;
    }
    for b in &body.blocks {
        for st in &b.stmts {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            let i = *l as usize;
            assigned[i] = true;
            match rv {
                RValue::New { on_stack: true, .. }
                | RValue::Array { on_stack: true, .. }
                | RValue::Object { on_stack: true, .. }
                | RValue::Tuple { on_stack: true, .. } => owns[i] = true,
                RValue::Use(o) => match o.place() {
                    Some(Place::Local(m)) => copies[i].push(*m),
                    _ => heap[i] = true,
                },
                RValue::Load(Place::Local(m)) => copies[i].push(*m),
                _ => heap[i] = true,
            }
        }
        if let Term::Call { dest: Some(Place::Local(l)), .. }
        | Term::Await { dest: Some(Place::Local(l)), .. } = &b.term
        {
            assigned[*l as usize] = true;
            heap[*l as usize] = true;
        }
    }

    for sources in &mut copies {
        sources.sort_unstable();
        sources.dedup();
    }

    // A frame object cannot be a sum's payload. The box takes the pointer and
    // its drop releases what it points at, which for an object in the frame
    // means freeing the frame: `--rc-check` answers `dup of an object with a
    // corrupt kind` and a build without it corrupts the heap quietly. So
    // whatever reaches a `SumNew` is on the heap, and so is the local the
    // allocation was assigned to, which is a copy or two back.
    let mut boxed: Vec<LocalId> = Vec::new();
    for b in &body.blocks {
        for st in &b.stmts {
            let StmtKind::Assign(_, RValue::SumNew { value, .. }) = &st.kind else { continue };
            if let Some(Place::Local(l)) = value.place() {
                boxed.push(*l);
            }
        }
    }
    // Nor a discriminated union's member: a local of the union has no field
    // layout of its own for a frame to hold, and what it holds is released as
    // the union.
    for (i, d) in body.locals.iter().enumerate() {
        if matches!(d.ty.inner(), Ty::Union(_)) && (owns[i] || !copies[i].is_empty()) {
            boxed.push(i as LocalId);
        }
    }
    while let Some(l) = boxed.pop() {
        let i = l as usize;
        if heap[i] {
            continue;
        }
        heap[i] = true;
        boxed.extend(copies[i].iter().copied());
    }

    let mut changed = true;
    while changed {
        changed = false;
        for i in 0..n {
            if heap[i] {
                continue;
            }
            if copies[i].iter().any(|&m| heap[m as usize] || !assigned[m as usize]) {
                heap[i] = true;
                changed = true;
            }
        }
        // One object, one release of what it holds. Every local but the one
        // the `new` was assigned to is an alias, and an alias this cannot name
        // a single owner for takes the whole group to the heap rather than
        // leaving the release with nowhere to go: two owners would each let
        // the fields go, and `pane.r` was released once an iteration and again
        // after the loop.
        for i in 0..n {
            // An owner is a local the `new` was assigned to and nothing else,
            // and an alias names exactly one of them. A local that is both, or
            // one an alias of two, has no single place for the release to go,
            // so the group takes the heap instead.
            let settled = if owns[i] { copies[i].is_empty() } else { copies[i].len() == 1 };
            if heap[i] || settled {
                continue;
            }
            heap[i] = true;
            for &m in &copies[i] {
                heap[m as usize] = true;
            }
            changed = true;
        }
    }
    // An allocation the frame can no longer hold takes the heap in the rvalue
    // as well, because that is what `emit` reads: leaving `stack new` there
    // would put the object in the frame and count it as though it were not.
    let demoted: Vec<LocalId> =
        (0..n).filter(|&i| owns[i] && heap[i]).map(|i| i as LocalId).collect();
    if !demoted.is_empty() {
        for b in &mut body.blocks {
            for st in &mut b.stmts {
                let StmtKind::Assign(Place::Local(l), rv) = &mut st.kind else { continue };
                if !demoted.contains(l) {
                    continue;
                }
                match rv {
                    RValue::New { on_stack, .. }
                    | RValue::Array { on_stack, .. }
                    | RValue::Object { on_stack, .. }
                    | RValue::Tuple { on_stack, .. } => *on_stack = false,
                    _ => {}
                }
            }
        }
    }

    for i in 0..n {
        if !assigned[i] || heap[i] || body.locals[i].boxed {
            continue;
        }
        if owns[i] {
            body.locals[i].on_stack = true;
            continue;
        }
        // An alias names the object and owns nothing. It emits no counting of
        // its own, and reading it counts as reading the owner, so the owner
        // outlives every use rather than only its own last one.
        body.locals[i].borrowed = true;
        body.locals[i].borrows = Some(copies[i][0]);
    }
}

/// Returns the locals whose release has to land where this block's call
/// returns, rather than anywhere inside it.
/// Stores that hand the local's own reference to the container rather than
/// taking a second one.
///
/// `c[i] = p` retains `p` because the container is about to hold it, and `p`
/// dying at the end of the block releases it. Where the only reads of `p`
/// between the two are fields of it, those two are the same reference going in
/// and coming out: the container keeps the object alive across every one of
/// them, so the pair can be neither written nor paid for. What is left is a
/// store, which is what a C programmer would have written.
///
/// The conditions are narrow on purpose, and each one is a way the pair stops
/// being a pair:
///
/// - `p` has to own what it hands over. A borrow does not, and a store of one
///   into a container is what `mark_element_borrows` refuses for that reason:
///   with no reference of its own, `a[i] = a[i]` would leave the slot holding
///   what the old value's release had just freed.
/// - Every later read has to be a field of `p` landing in something uncounted.
///   Anything else is a use that outlives the container's hold on it.
/// - Nothing between may call, store through a place, or touch the container.
///   A call is also an unwind edge, and on that edge the frame releases what it
///   is holding: `p` is live there and no longer owns, so it would be released
///   twice.
///
/// The old occupant is still released after the store, which is what makes
/// `c[i] = p` safe where `p` is already what `c[i]` holds: the count is two on
/// the way in, the store leaves the container holding one of them, and the
/// release takes the other.
fn mark_store_moves(
    body: &Body,
    live_out: &HashMap<BlockId, HashSet<LocalId>>,
) -> HashMap<(BlockId, usize), LocalId> {
    let mut out = HashMap::default();
    for b in 0..body.blocks.len() as BlockId {
        let stmts = &body.blocks[b as usize].stmts;
        let out_live = live_out.get(&b);
        for (i, st) in stmts.iter().enumerate() {
            let StmtKind::Assign(place, RValue::Use(Operand::Copy(Place::Local(l)))) = &st.kind
            else {
                continue;
            };
            let (base, indexed) = match place {
                Place::Index { base, .. } => (*base, true),
                Place::Field { base, .. } => (*base, false),
                _ => continue,
            };
            let l = *l;
            if base == l || !counted(body, l) {
                continue;
            }
            let d = &body.locals[l as usize];
            if d.boxed || d.cell || d.borrowed || d.drop_flag.is_some() {
                continue;
            }
            // A typed array's payload is raw bits and holds no reference, so
            // there is nothing to hand over: the store would leak the value.
            if indexed && matches!(body.ty_of(base).inner(), Ty::TypedArray(_)) {
                continue;
            }
            if out_live.is_some_and(|s| s.contains(&l)) {
                continue;
            }
            if !borrowed_to_the_end(body, b, i, l, base) {
                continue;
            }
            out.insert((b, i), l);
        }
    }
    out
}

/// Whether every use of `l` after statement `i` of block `b` is a field of it,
/// with nothing in between that could let go of what the container holds.
fn borrowed_to_the_end(
    body: &Body,
    b: BlockId,
    i: usize,
    l: LocalId,
    container: LocalId,
) -> bool {
    let block = &body.blocks[b as usize];
    for st in block.stmts.iter().skip(i + 1) {
        match &st.kind {
            // A field of the borrowed value, into something that needs no
            // reference of its own.
            StmtKind::Assign(Place::Local(dst), RValue::Load(Place::Field { base, .. }))
                if *base == l =>
            {
                if counted(body, *dst) {
                    return false;
                }
            }
            // Anything else may not name either the value or the container,
            // and may not be a call or a store: the first opens an unwind edge
            // and the second may replace what the container holds.
            other => {
                if statement_calls(other)
                    || matches!(other, StmtKind::Assign(p, _) if !matches!(p, Place::Local(_)))
                    || matches!(other, StmtKind::Dup(_) | StmtKind::Drop(_))
                    || reads_any(other, &[l, container])
                {
                    return false;
                }
                if let (_, Some(w)) = statement_effects(other)
                    && (w == l || w == container)
                {
                    return false;
                }
            }
        }
    }
    // The terminator runs after every statement. A call there is the same
    // unwind edge, and a read of either is the same use.
    let term = &block.term;
    if matches!(term, Term::Call { .. }) {
        return false;
    }
    let reads = terminator_reads(term);
    !reads.contains(&l) && !reads.contains(&container)
}

/// What a block's terminator leaves for the edges out of it to release.
///
/// The two are placed differently, which is why they are not one list. A value
/// the call borrowed is still this frame's whichever way the call left, so it
/// goes on both edges. A value the call *produced* only exists on the way
/// back: putting its release on the unwind edge would free something the call
/// never returned.
struct Post {
    borrowed: Vec<LocalId>,
    produced: Vec<LocalId>,
    /// A call's answer that arrives at +0 into a counted local still wanted,
    /// which takes its reference where the call returns.
    answered: Option<LocalId>,
}

fn rewrite_block(
    body: &mut Body,
    b: BlockId,
    live_out: &HashMap<BlockId, HashSet<LocalId>>,
    slots: &Slots,
    given: &HashMap<(BlockId, usize), LocalId>,
    report: &mut Report,
) -> Option<Post> {
    let mut live: HashSet<LocalId> = live_out[&b].clone();
    // The locals a store in this block hands to a container. Their release at
    // the end of their life is the reference the container took, so neither is
    // written. Collected before the walk because the walk runs backwards and
    // meets the release first.
    let donated: HashSet<LocalId> = given
        .iter()
        .filter(|((bb, _), _)| *bb == b)
        .map(|(_, l)| *l)
        .collect();

    // The terminator runs after every statement, so its reads are considered
    // first when walking backwards.
    let term_reads = through_borrows(body, terminator_reads(&body.blocks[b as usize].term));
    let term_last: Vec<LocalId> = term_reads
        .iter()
        .copied()
        .filter(|l| counted(body, *l) && !live.contains(l))
        .collect();
    // A call whose result nothing reads still produced one, and the runtime's
    // convention is that it belongs to the caller. The rule that catches this
    // for an ordinary statement is `wanted_after` below; a call that can throw
    // is a terminator rather than a statement, so it never reached that rule
    // and the value was never released at all.
    //
    // Not one the terminator also read: there the local's old value is what
    // dies, the call having written over it, and releasing twice would give
    // back the result as well.
    // The mirror of `term_last`: a terminator that hands its value on gives
    // away the reference it read, and where the local is still live afterwards
    // that reference has to be a fresh one. Only a `throw` whose `try` is in
    // this same frame can be both, a `return` leaving nothing live behind it.
    // Without the dup the catch releases what it was handed and the local's own
    // release then gives back a block that has already gone:
    // `const e = new Error(""); try { throw e } catch {} e.message` is the
    // shape, and `--rc-check` calls it a drop of an object whose count is
    // already negative.
    let mut term_dup: Vec<LocalId> = Vec::new();
    if !terminator_borrows(&body.blocks[b as usize].term) {
        for l in term_reads.iter().copied() {
            if counted(body, l) && live.contains(&l) && !term_dup.contains(&l) {
                term_dup.push(l);
            }
        }
        // A borrow handed on by a `return` or a `throw`, which only a chain's
        // proof allows: the value is still its container's here, and whoever
        // receives it is owed a reference of its own. The operand itself and
        // not what `through_borrows` adds, which is the container kept alive
        // for it and is not handed anywhere.
        // A twin's own answer is the exception: it answers at +0, and its
        // callers take the reference where they need one.
        let twin_answer = body.name.ends_with(returns::SUFFIX)
            && matches!(body.blocks[b as usize].term, Term::Return(_));
        if let Some(l) = escaping_borrow(body, &body.blocks[b as usize].term)
            && !term_dup.contains(&l)
            && !twin_answer
        {
            term_dup.push(l);
        }
    }
    let mut term_made: Vec<LocalId> = Vec::new();
    let mut answered: Option<LocalId> = None;
    let borrowed_answer = matches!(&body.blocks[b as usize].term, Term::Call { func, .. } if returns::answers_borrowed(func));
    if let Some(w) = terminator_writes(&body.blocks[b as usize].term) {
        if borrowed_answer {
            if counted(body, w) && live.contains(&w) {
                answered = Some(w);
            }
        } else if counted(body, w) && !live.contains(&w) && !term_last.contains(&w) {
            term_made.push(w);
        }
        live.remove(&w);
    }
    for l in &term_reads {
        live.insert(*l);
    }

    // A value read for the last time by a terminator that hands it on goes with
    // it. One a call merely borrows has to be released, and that release cannot
    // sit at the end of this block: statements run before the terminator, so it
    // would free the arguments on the way into the call. It belongs where
    // control lands afterwards.
    let mut post_call: Vec<LocalId> = Vec::new();
    if !term_last.is_empty() && terminator_borrows(&body.blocks[b as usize].term) {
        let mut seen: HashSet<LocalId> = HashSet::default();
        for l in term_last {
            if seen.insert(l) {
                post_call.push(l);
            }
        }
    }

    let mut out: Vec<Stmt> = Vec::new();
    // `out` is built backwards and reversed at the end, so what goes in first
    // runs last: immediately before the terminator, which is where the
    // reference it hands on has to exist.
    //
    // A borrow a return hands on reads its container only to keep it alive,
    // through `through_borrows`, and a return gives away only its operand: the
    // container's own reference is released here, after the increment the
    // borrow is given and before the return. Treated as handed on, it was
    // never released at all.
    if escaping_borrow(body, &body.blocks[b as usize].term).is_some() {
        let direct = terminator_reads(&body.blocks[b as usize].term);
        let span = body.blocks[b as usize].span;
        for &l in &term_reads {
            if !direct.contains(&l) && counted(body, l) && !live_out[&b].contains(&l) {
                out.push(Stmt::new(StmtKind::Drop(Operand::Copy(Place::Local(l))), span));
                report.drops += 1;
            }
        }
    }
    for l in term_dup {
        let span = body.blocks[b as usize].span;
        out.push(Stmt::new(StmtKind::Dup(Operand::Copy(Place::Local(l))), span));
    }
    let stmts = std::mem::take(&mut body.blocks[b as usize].stmts);

    let n = stmts.len();
    for (rev, st) in stmts.into_iter().rev().enumerate() {
        let at = n - 1 - rev;
        let hands_over = given.get(&(b, at)).copied();
        let span = st.span;
        let mut st = st;
        // Rule 0: hand the value over where this is its last read, so the pair
        // rules 1 and 3 would have emitted around it is never written at all.
        let moved = last_read_move(body, &st.kind, &live);
        if let Some(src) = moved
            && let StmtKind::Assign(_, RValue::Use(o)) = &mut st.kind
        {
            *o = Operand::Move(Place::Local(src));
        }
        let (reads, writes) = statement_effects(&st.kind);
        let reads = through_borrows(body, reads);

        let mut after: Vec<Stmt> = Vec::new();

        // Rule 3: a read that nothing wants afterwards is the last one. The
        // local being written here is excluded, because its old value is
        // handled by the assignment itself.
        //
        // A statement can read the same local more than once, as `s === s`
        // does. That is still one value and one release.
        let mut released: HashSet<LocalId> = HashSet::default();
        for l in reads.iter().copied() {
            if counted(body, l)
                && !live.contains(&l)
                && Some(l) != writes
                && Some(l) != moved
                && !donated.contains(&l)
                && released.insert(l)
            {
                after.push(Stmt::new(StmtKind::Drop(Operand::Copy(Place::Local(l))), span));
                report.drops += 1;
            }
        }

        // Whether anything reads what this statement stores.
        let wanted_after = writes.is_some_and(|w| live.contains(&w));

        // An aggregate keeps what it is built from, so each counted element it
        // takes needs a reference of its own. This depends on the elements, not
        // on what the aggregate is assigned to: an object holding a string is
        // built the same way whether or not the object itself is counted.
        let mut kept: Vec<Stmt> = Vec::new();
        if let StmtKind::Assign(_, rv) | StmtKind::Eval(rv) = &st.kind
            && sum_view(body, rv).is_none()
        {
            for o in aggregate_elements(rv) {
                if counted_operand(body, &o) {
                    kept.push(Stmt::new(StmtKind::Dup(o), span));
                    report.dups += 1;
                }
            }
        }

        let mut replaced: Option<(LocalId, RValue)> = None;
        if let (Some(w), StmtKind::Assign(Place::Local(_), rv)) = (writes, &st.kind)
            && counted(body, w)
        {
            replaced = Some((w, rv.clone()));
        }

        if let Some(w) = writes {
            live.remove(&w);
        }
        for l in reads {
            live.insert(l);
        }

        // The invariant every rule here maintains: a counted local holds a
        // value exactly while it is live. So the old value only needs releasing
        // when the local was still live on the way in; if it was already dead,
        // rule 3 released it where it died and the local holds nothing.
        // Releasing again would be a second release of the same value.
        let held_before = writes.is_some_and(|w| live.contains(&w));

        match replaced {
            None => {
                // A value stored somewhere other than a local is held by
                // whatever it was stored into. Without the increment the
                // container is left pointing at something the local is about to
                // release, which is a use after free rather than a leak.
                let mut retained: Vec<Stmt> = Vec::new();
                let mut replaces: Option<(LocalId, bool)> = None;
                if let StmtKind::Assign(place, rv) = &st.kind {
                    let container = match place {
                        // A typed array's payload is raw bits at every width,
                        // including the two whose elements are counted: the
                        // store writes sixty-four of them and the array holds
                        // no reference, so retaining one leaks the value.
                        Place::Index { base, .. }
                            if matches!(body.ty_of(*base).inner(), Ty::TypedArray(_)) =>
                        {
                            false
                        }
                        Place::Field { .. }
                        | Place::Index { .. }
                        | Place::Cell(_)
                        | Place::Global(_) => true,
                        Place::Local(_) => false,
                    };
                    if container && !owned_here(body, rv) && hands_over.is_none()
                        && let Some(o) = stored_operand(rv).or_else(|| sum_view(body, rv).cloned())
                        && counted_operand(body, &o)
                    {
                        retained.push(Stmt::new(StmtKind::Dup(o), span));
                        report.dups += 1;
                    }
                    // The other half of rule 2: whatever the slot held is not
                    // held by anything else once this store lands.
                    if container
                        && let Some((ty, cell)) = slots.overwritten(body, place)
                    {
                        let old = body.new_temp(ty, Repr::F64);
                        body.locals[old as usize].cell = cell;
                        body.locals[old as usize].boxed = cell;
                        // Read directly, not counted: this borrows the
                        // slot's value for exactly as long as it takes to
                        // release it, and counting it would cancel out.
                        body.locals[old as usize].borrowed = true;
                        replaces = Some((old, cell));
                    }
                }
                let read_old = replaces.map(|(old, _)| {
                    let place = match &st.kind {
                        StmtKind::Assign(p, _) => p.clone(),
                        _ => unreachable!("a container store is an assignment"),
                    };
                    Stmt::new(StmtKind::Assign(Place::Local(old), RValue::Load(place)), span)
                });
                for s in after.into_iter().rev() {
                    out.push(s);
                }
                // After the store, so `a[i] = a[i]` cannot free what it is
                // about to write, and after the increment above for the same
                // reason.
                if let Some((old, _)) = replaces {
                    out.push(Stmt::new(StmtKind::Drop(Operand::Copy(Place::Local(old))), span));
                    report.drops += 1;
                }
                out.push(st);
                for d in retained {
                    out.push(d);
                }
                for k in kept {
                    out.push(k);
                }
                if let Some(r) = read_old {
                    out.push(r);
                }
            }
            Some((w, rv)) => {
                // The new value is computed into a temporary before the old one
                // is released, so `s = s + x` does not release s while the
                // concatenation still needs it.
                let ty = body.locals[w as usize].ty.clone();
                let repr = body.repr_of(w);
                let tmp = body.new_temp(ty, repr);
                // The temporary stands in for the local, so it holds whatever
                // the local holds: a frame object stays one, and a cell stays a
                // cell rather than becoming the value it points at.
                body.locals[tmp as usize].on_stack = body.locals[w as usize].on_stack;
                body.locals[tmp as usize].boxed = body.locals[w as usize].boxed;
                body.locals[tmp as usize].cell = body.locals[w as usize].cell;

                for s in after.into_iter().rev() {
                    out.push(s);
                }
                // A borrowed value nothing reads is neither taken nor let go.
                let unread_borrow = !wanted_after && !owned_here(body, &rv);
                // Stored and never read: release it at once rather than
                // carrying a value nothing wants to the end of its block.
                if !wanted_after && !unread_borrow {
                    out.push(Stmt::new(
                        StmtKind::Drop(Operand::Copy(Place::Local(w))),
                        span,
                    ));
                    report.drops += 1;
                }
                out.push(Stmt::new(
                    StmtKind::Assign(
                        Place::Local(w),
                        RValue::Use(Operand::Move(Place::Local(tmp))),
                    ),
                    span,
                ));
                // A flagged local says which this definition is instead of
                // taking a count for a borrow: set after the old value's
                // release, which reads the flag it had.
                let flag = body.locals[w as usize].drop_flag;
                // A flagged local owns what it is given unless that is a
                // stable borrow, which it takes without a count; a borrow of
                // anything else is counted here as for any local.
                let flag_borrows = flag.is_some() && stable_borrow(body, &rv, &written_locals(body));
                if let Some(f) = flag {
                    let owns = !flag_borrows && !unread_borrow;
                    out.push(Stmt::new(
                        StmtKind::Assign(Place::Local(f), RValue::Use(Operand::Const(Const::Bool(owns)))),
                        span,
                    ));
                }
                if held_before {
                    out.push(Stmt::new(
                        StmtKind::Drop(Operand::Copy(Place::Local(w))),
                        span,
                    ));
                    report.drops += 1;
                }
                if !flag_borrows && !owned_here(body, &rv) && !unread_borrow {
                    out.push(Stmt::new(
                        StmtKind::Dup(Operand::Copy(Place::Local(tmp))),
                        span,
                    ));
                    report.dups += 1;
                }
                out.push(Stmt::new(StmtKind::Assign(Place::Local(tmp), rv), span));
                for k in kept {
                    out.push(k);
                }
            }
        }
    }

    out.reverse();
    body.blocks[b as usize].stmts = out;
    if post_call.is_empty() && term_made.is_empty() && answered.is_none() {
        None
    } else {
        Some(Post { borrowed: post_call, produced: term_made, answered })
    }
}

/// Put releases on the path a call returns to, rather than before it.
fn place_after_call(body: &mut Body, b: BlockId, post: Post, arrivals: &[u32], report: &mut Report) {
    let (ret, unwind) = match &body.blocks[b as usize].term {
        Term::Call { ret, unwind, .. } | Term::Await { ret, unwind, .. } => (*ret, *unwind),
        // A branch borrows what it tests and continues, which matters only
        // for a cell: `if (failed)` over a captured `let` reads the cell's
        // contents, and the cell itself dies there. Released on every edge
        // out, it was released on none, once per call of the function.
        Term::If { .. } | Term::Switch { .. } => {
            let mut edges: Vec<BlockId> = body.blocks[b as usize].term.successors();
            edges.sort_unstable();
            edges.dedup();
            for edge in edges {
                place_on_edge(body, b, edge, &[], &post.borrowed, arrivals, report);
            }
            return;
        }
        _ => return,
    };
    let Post { borrowed: dying, produced, answered } = post;
    // A call borrows its arguments, so a value whose last read is one of them
    // is still this frame's when the call throws. Releasing it only on the
    // way back leaked it on the way out: `await` of a promise that rejects
    // took the unwind edge every time, and the promise, the error it held and
    // that error's message went with it, once per rejection.
    for edge in std::iter::once(ret).chain(unwind) {
        let mut here = dying.clone();
        if edge == ret {
            here.extend(produced.iter().copied());
        }
        let taken: &[LocalId] = match answered {
            Some(ref a) if edge == ret => std::slice::from_ref(a),
            _ => &[],
        };
        place_on_edge(body, b, edge, taken, &here, arrivals, report);
    }
}

/// Release `dying` on the edge from `b` to `edge`.
///
/// A landing pad is entered by the unwinder and cannot be branched to, so the
/// releases cannot sit in a block in front of one. Where the pad is this
/// call's alone they go at its top; otherwise the new block becomes the
/// unwind target itself and the old pad follows it, which is the same shape
/// `insert_edge_drops` builds and what `prune_unwind_edges` reads back.
fn place_on_edge(
    body: &mut Body,
    b: BlockId,
    edge: BlockId,
    taken: &[LocalId],
    dying: &[LocalId],
    arrivals: &[u32],
    report: &mut Report,
) {
    let span = body.blocks[b as usize].span;
    report.dups += taken.len();
    report.drops += dying.len();
    // The increments first: an answer at +0 may be one of the arguments the
    // call borrowed, and releasing that argument first would free it.
    let drops: Vec<Stmt> = taken
        .iter()
        .map(|l| Stmt::new(StmtKind::Dup(Operand::Copy(Place::Local(*l))), span))
        .chain(dying.iter().map(|l| Stmt::new(StmtKind::Drop(Operand::Copy(Place::Local(*l))), span)))
        .collect();
    if drops.is_empty() {
        return;
    }

    // Where more than one call returns to the same block, each needs its own
    // landing spot or one call's releases run for another's arguments.
    if arrivals.get(edge as usize) == Some(&1) {
        let mut head = drops;
        head.extend(std::mem::take(&mut body.blocks[edge as usize].stmts));
        body.blocks[edge as usize].stmts = head;
        return;
    }
    let shim = body.new_block();
    body.blocks[shim as usize].stmts = drops;
    body.blocks[shim as usize].term = Term::Goto(edge);
    body.blocks[shim as usize].span = span;
    redirect(&mut body.blocks[b as usize].term, edge, shim);
}

/// The locals an aggregate takes and keeps.
///
/// `New` is not among them: a constructor stores through ordinary field
/// assignments, which take their own reference already, so counting here as
/// well would take two for one.
/// The values an aggregate keeps, as the operands they were read through.
///
/// The operand and not the local: reading a captured variable is
/// `Copy(Place::Cell(l))` and naming the cell is `Copy(Place::Local(l))`, and
/// both report `l`. Taking a reference for the first through the second
/// increments the cell as though it were the string inside it, and the count
/// it lands on is the first word of a value that has no count there.
fn aggregate_elements(rv: &RValue) -> Vec<Operand> {
    let xs = match rv {
        RValue::Array { items: xs, .. }
        | RValue::Object { fields: xs, .. }
        | RValue::Tuple { items: xs, .. }
        | RValue::Closure { env: xs, .. } => xs,
        RValue::NewCell(o)
        | RValue::Box(o, _)
        | RValue::SumNew { value: o, .. }
        // The witness holds the value that crossed into it, and its table's
        // first slot is the release for that value.
        | RValue::IfaceNew { value: o, .. } => return vec![o.clone()],
        _ => return Vec::new(),
    };
    xs.iter().filter(|o| o.place().is_some()).cloned().collect()
}

/// The value an rvalue stores verbatim, as the operand it was read through.
fn stored_operand(rv: &RValue) -> Option<Operand> {
    match rv {
        RValue::Use(o) => o.place().map(|_| o.clone()),
        RValue::Load(p @ Place::Local(_)) => Some(Operand::Copy(p.clone())),
        // A re-tag rewrites the low bits of a pointer and hands back the same
        // allocation, so what a container ends up holding is the value the
        // operand named. Without this, `this.f = v` where `v` is one union and
        // the field is another stored a reference nothing had taken, and the
        // caller's release left the field pointing at freed memory.
        RValue::SumRetag { value, .. } => value.place().map(|_| value.clone()),
        _ => None,
    }
}

/// Whether handing this operand's value to an owner needs a reference taken.
///
/// Naming a cell is naming an allocation, which is counted. Reading through
/// one is reading the value inside, which is counted only if its own type is.
fn counted_operand(body: &Body, o: &Operand) -> bool {
    match o.place() {
        Some(Place::Cell(l)) => {
            let d = &body.locals[*l as usize];
            d.cell && runtime_counts(&d.ty)
        }
        // A borrowed parameter handed to an owner takes the reference the
        // owner keeps right there, which is what lets a parameter one cold
        // path stores stay borrowed on every other.
        Some(Place::Local(l)) => {
            let d = &body.locals[*l as usize];
            counted(body, *l)
                || (d.borrowed && !d.boxed && !d.cell && !d.on_stack && rc_managed(&d.ty) && runtime_counts(&d.ty))
        }
        _ => false,
    }
}

/// Whether a terminator merely inspects the values it reads, rather than
/// handing them on to someone who will release them.
/// The borrowed local a `return` or a `throw` hands on, which then needs a
/// reference of its own.
fn escaping_borrow(body: &Body, t: &Term) -> Option<LocalId> {
    let (Term::Return(Some(o)) | Term::Throw { value: o, .. }) = t else { return None };
    let (Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) = o else { return None };
    let d = &body.locals[*l as usize];
    (d.borrowed && !d.boxed && !d.cell && rc_managed(&d.ty) && runtime_counts(&d.ty)).then_some(*l)
}

fn terminator_borrows(t: &Term) -> bool {
    match t {
        // A returned or thrown value goes to whoever catches it.
        Term::Return(_) | Term::Throw { .. } => false,
        // Helpers borrow their arguments, so what they read is still ours.
        Term::Call { .. } | Term::Await { .. } => true,
        Term::If { .. } | Term::Switch { .. } => true,
        _ => true,
    }
}

/// A value wanted in one successor and not another dies on the edge between
/// them, which is a point no statement in either block occupies.
fn insert_edge_drops(
    body: &mut Body,
    live_out: &HashMap<BlockId, HashSet<LocalId>>,
    live_in: &HashMap<BlockId, HashSet<LocalId>>,
    report: &mut Report,
) {
    let counted_locals: Vec<bool> = (0..body.locals.len() as LocalId).map(|l| counted(body, l)).collect();

    let mut edges: Vec<(BlockId, BlockId, Vec<LocalId>)> = Vec::new();
    for b in 0..body.blocks.len() as BlockId {
        // Blocks `place_after_call` interposed are not in the sets, which were
        // measured before it ran. Each holds releases and a branch, so there
        // is nothing there for this pass to find anyway.
        let (Some(out), true) = (live_out.get(&b), live_in.contains_key(&b)) else { continue };
        // What a call produces is not there on the path it threw from. The
        // liveness sets say otherwise, because the destination is live into
        // the block the call returns to and so live out of this one, and a
        // release on the unwind edge then let go of whatever the slot held
        // before: in a loop that is the previous iteration's value, released
        // once on the way out and again on the way round. `readFileSync` in a
        // `try` had this and it was invisible, a string header being a bump
        // block nothing checks; `JSON.parse` answers an array and the double
        // free is immediate.
        let term = &body.blocks[b as usize].term;
        let produced = match term {
            Term::Call { unwind: Some(_), .. } | Term::Await { unwind: Some(_), .. } => {
                terminator_writes(term)
            }
            _ => None,
        };
        let unwind_to = match term {
            Term::Call { unwind, .. } | Term::Await { unwind, .. } => *unwind,
            _ => None,
        };
        // What is live out of the block, in local order so the releases are
        // placed alike from one run to the next; asking every counted local
        // of a long body about every edge was quadratic.
        let mut leaving: Vec<LocalId> =
            out.iter().copied().filter(|l| counted_locals.get(*l as usize).copied().unwrap_or(false)).collect();
        leaving.sort_unstable();
        for s in body.successors(b) {
            let Some(in_s) = live_in.get(&s) else { continue };
            let never_written = if unwind_to == Some(s) { produced } else { None };
            let dying: Vec<LocalId> = leaving
                .iter()
                .copied()
                .filter(|l| !in_s.contains(l))
                .filter(|l| never_written != Some(*l))
                .collect();
            if !dying.is_empty() {
                edges.push((b, s, dying));
            }
        }
    }
    if edges.is_empty() {
        return;
    }

    let preds = body.predecessors();
    // The releases on the edges into one block, shared by their tails. A
    // body's long-lived values are live across most of its calls, so the
    // edges into the one pad an `async` body's calls unwind to each released
    // nearly the same list, written out again for every call: a thousand
    // releases in a body with a hundred awaits. Ordered newest first, a list's
    // tail is the values live longest, and each tail is one block that every
    // list ending in it jumps into.
    let mut chains: HashMap<(BlockId, Vec<LocalId>), BlockId> = HashMap::default();
    for (from, to, mut dying) in edges {
        report.drops += dying.len();
        let span = body.blocks[from as usize].span;

        // Where the edge is the only way in, the releases can go at the top of
        // the target rather than in a block of their own.
        if preds.get(&to).map(|p| p.len() == 1).unwrap_or(false) {
            let mut head: Vec<Stmt> = dying
                .iter()
                .map(|l| Stmt::new(StmtKind::Drop(Operand::Copy(Place::Local(*l))), span))
                .collect();
            head.extend(std::mem::take(&mut body.blocks[to as usize].stmts));
            body.blocks[to as usize].stmts = head;
            continue;
        }
        dying.reverse();
        let mut next = to;
        for k in (0..dying.len()).rev() {
            let key = (to, dying[k..].to_vec());
            next = match chains.get(&key) {
                Some(block) => *block,
                None => {
                    let block = body.new_block();
                    body.blocks[block as usize].stmts =
                        vec![Stmt::new(StmtKind::Drop(Operand::Copy(Place::Local(dying[k]))), span)];
                    body.blocks[block as usize].term = Term::Goto(next);
                    body.blocks[block as usize].span = span;
                    chains.insert(key, block);
                    block
                }
            };
        }
        // An edge enters through a block of its own, which an unwind edge
        // needs, a landing pad being entered only by unwinding.
        let shim = body.new_block();
        body.blocks[shim as usize].term = Term::Goto(next);
        body.blocks[shim as usize].span = span;
        redirect(&mut body.blocks[from as usize].term, to, shim);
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

/// Rule 1: a counted local starts holding nothing, and a parameter starts
/// holding a reference of its own.
///
/// Starting at null is what makes a release on a path where the local was never
/// assigned harmless rather than a crash, since releasing null does nothing.
/// Without it every release would have to prove the local had been written on
/// every path reaching it, which is a second analysis for no gain.
///
/// A parameter is different: it arrives borrowed, because a call does not hand
/// its arguments over. Incrementing on entry makes the callee a real owner, so
/// the same rules apply to it as to anything else and its last read releases
/// what the callee holds rather than what the caller does. Perceus removes most
/// of these again by proving the parameter is only borrowed; until then one
/// increment per counted parameter is the price of being right.
fn seed_locals(body: &mut Body, report: &mut Report) {
    let mut head: Vec<Stmt> = Vec::new();
    let span = body.blocks[ENTRY as usize].span;

    for l in 0..body.locals.len() as LocalId {
        if !counted(body, l) {
            continue;
        }
        if body.params.contains(&l) {
            head.push(Stmt::new(StmtKind::Dup(Operand::Copy(Place::Local(l))), span));
            report.dups += 1;
        } else {
            head.push(Stmt::new(
                StmtKind::Assign(Place::Local(l), RValue::Use(Operand::Const(Const::Undef))),
                span,
            ));
        }
    }
    if head.is_empty() {
        return;
    }
    head.extend(std::mem::take(&mut body.blocks[ENTRY as usize].stmts));
    body.blocks[ENTRY as usize].stmts = head;
}

/// The module-level bindings a body may borrow from rather than count.
///
/// The value in one has to be there for as long as any local that read it is
/// alive, and what makes that true is nothing ever assigning the binding
/// again. Three conditions, and each is a way it stops being true:
///
/// - one assignment in the whole program, because a second is what could let
///   the value go while a borrow of it is live;
/// - that assignment in the module initialiser, which is where a `const` at
///   module level is written and which runs before anything else;
/// - and its block not on a cycle, because one assignment written is not one
///   assignment *run*: `for (…) g = new T()` is a single statement that
///   replaces the value every turn, and a borrow taken before it would name a
///   value the replacement released.
///
/// A binding nothing assigns at all is stable too. It holds null for the whole
/// run, and counting null is a call that does nothing.
/// The class fields written anywhere but their own constructor, and under
/// every class that shares the slot.
///
/// A constructor's writes to its own `this` are construction and count for
/// nothing; a write in any other body, or to another object inside a
/// constructor, is a field that can change under a reader. A subclass lays
/// its base's fields out first, so index `i` of the base is index `i` of
/// every class under it: a write under either name is a write to both, and
/// the answer is filed under the whole hierarchy so a read through the base
/// type sees a store through the subclass.
pub(crate) fn mutable_fields(a: &crate::infer::Analysis, bodies: &[Body]) -> HashSet<(String, u32)> {
    let mut out: HashSet<(String, u32)> = HashSet::default();
    for body in bodies {
        let this = if body.name.ends_with(".ctor") { body.params.first().copied() } else { None };
        let mut wrote = |place: &Place| {
            let Place::Field { base, index, owner: FieldOwner::Class(c) } = place else { return };
            if this == Some(*base) {
                return;
            }
            for name in a.classes.keys() {
                if crate::infer::Infer::derives_from(a, name, c) || crate::infer::Infer::derives_from(a, c, name) {
                    out.insert((name.clone(), *index));
                }
            }
        };
        for blk in &body.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(place, _) = &st.kind {
                    wrote(place);
                }
            }
            if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } = &blk.term {
                wrote(p);
            }
        }
    }
    out
}

fn stable_globals(bodies: &[Body]) -> HashSet<String> {
    let mut writes: HashMap<String, u32> = HashMap::default();
    let mut at_init: HashSet<String> = HashSet::default();
    for body in bodies {
        // A worker's module top level is an initialiser exactly as `main` is:
        // it runs once, before anything else on that thread, and the bindings
        // it writes are that thread's own. Reading `main` alone meant a global
        // a worker's own file bound was never stable, so every read of it took
        // a reference: `benchmarks/threads/map.ts` paid an `ts_array_dup` and
        // an `ts_array_drop` per element of eight million.
        // The teardown writes a null over every binding its worker's files
        // made, and it runs once the thread's loop has drained: every frame
        // that could be borrowing one is gone by then, so its stores say
        // nothing about whether a binding is stable while the program runs.
        if body.is_teardown {
            continue;
        }
        let init = body.name == "main" || body.is_worker;
        let cycles = if init { blocks_on_a_cycle(body) } else { HashSet::default() };
        for (b, blk) in body.blocks.iter().enumerate() {
            let mut wrote = |place: &Place| {
                let Place::Global(g) = place else { return };
                *writes.entry(g.clone()).or_default() += 1;
                if init && !cycles.contains(&(b as BlockId)) {
                    at_init.insert(g.clone());
                }
            };
            for st in &blk.stmts {
                if let StmtKind::Assign(place, _) = &st.kind {
                    wrote(place);
                }
            }
            // A call may answer straight into one, which is a write like any
            // other and is not a statement.
            if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } =
                &blk.term
            {
                wrote(p);
            }
        }
    }
    // Everything a body could name, less the ones a write disqualifies. The
    // set is the complement so that a binding nothing writes at all is in it:
    // one of those holds null for the whole run, which is as stable as a value
    // gets.
    let mut out: HashSet<String> = HashSet::default();
    for body in bodies {
        for blk in &body.blocks {
            for st in &blk.stmts {
                let StmtKind::Assign(_, RValue::Load(Place::Global(g))) = &st.kind else {
                    continue;
                };
                if writes.get(g).copied().unwrap_or(0) <= 1
                    && (!writes.contains_key(g) || at_init.contains(g))
                {
                    out.insert(g.clone());
                }
            }
        }
    }
    out
}

/// The module-level bindings whose *contents* cannot change once the program is
/// running.
///
/// `stable_globals` answers for the binding: nothing assigns it again, so it
/// names the same array for the whole run. This is the question one level in,
/// and it is what makes an element read out of that array alive for the whole
/// run too. Two things take an element away: a store through an index, and a
/// helper that pops, shifts, splices or truncates. So the test is that nothing
/// in the program does either.
///
/// In the *program*, and not in the body holding the read, which is the whole
/// difference between this and `confined`. A binding is reachable from
/// anywhere, and `const r = RECTS; r.pop()` mutates it through a name the
/// binding never had. So every local that may name what a binding holds has to
/// be mentioned in one of the four shapes `leaves_contents_alone` allows, and
/// anything else takes the binding out: a call of any kind, the array stored
/// where something else can reach it, or a store through an index.
///
/// Getting this wrong frees a value the array still points at rather than
/// leaking one, which is what `--rc-check` poisons a block to catch and what
/// `just rc` runs every program under.
fn frozen_globals(bodies: &[Body], stable: &HashSet<String>) -> HashMap<String, Frozen> {
    // What the one write that made the array said about it. Nothing that could
    // change either survives the walk below, so both hold for the whole run.
    let mut made: HashMap<String, Option<Frozen>> = HashMap::default();
    for body in bodies {
        for blk in &body.blocks {
            for st in &blk.stmts {
                let StmtKind::Assign(Place::Global(g), rv) = &st.kind else { continue };
                let f = match rv {
                    RValue::Array { items, elem, .. } => Some(Frozen {
                        len: Some(items.len() as u64),
                        // Every slot holds a value of the element type, and one
                        // that cannot be absent cannot be the null pointer.
                        nonnull: elem.is_ptr()
                            && !elem.is_opt()
                            && !matches!(elem, Ty::Null | Ty::Undef | Ty::Void),
                    }),
                    _ => None,
                };
                // A second write says nothing rather than two things: the two
                // may disagree, and `stable_globals` has refused the binding
                // anyway.
                match made.entry(g.clone()) {
                    std::collections::hash_map::Entry::Occupied(mut e) => {
                        e.insert(None);
                    }
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(f);
                    }
                }
            }
        }
    }

    let mut out: HashMap<String, Frozen> = stable
        .iter()
        .map(|g| (g.clone(), made.get(g).copied().flatten().unwrap_or_default()))
        .collect();
    for body in bodies {
        // Every local that may name what a binding holds, and which bindings
        // those are. A copy either way names the same value, because the
        // builder brings a global into a body through a temporary and a move.
        let mut names: HashMap<LocalId, HashSet<String>> = HashMap::default();
        for blk in &body.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(Place::Local(l), RValue::Load(Place::Global(g))) = &st.kind
                {
                    names.entry(*l).or_default().insert(g.clone());
                }
            }
        }
        if names.is_empty() {
            continue;
        }
        let mut grew = true;
        while grew {
            grew = false;
            for blk in &body.blocks {
                for st in &blk.stmts {
                    let StmtKind::Assign(Place::Local(d), RValue::Use(o)) = &st.kind else {
                        continue;
                    };
                    let Some(src) = o.local() else { continue };
                    for (x, y) in [(*d, src), (src, *d)] {
                        let from: Vec<String> =
                            names.get(&x).into_iter().flatten().cloned().collect();
                        if from.is_empty() {
                            continue;
                        }
                        let to = names.entry(y).or_default();
                        for g in from {
                            grew |= to.insert(g);
                        }
                    }
                }
            }
        }

        let named = |l: LocalId| names.contains_key(&l);
        let spoil = |l: LocalId, out: &mut HashMap<String, Frozen>| {
            for g in names.get(&l).into_iter().flatten() {
                out.remove(g);
            }
        };
        for blk in &body.blocks {
            for st in &blk.stmts {
                let (reads, write) = statement_effects(&st.kind);
                let mentions: Vec<LocalId> =
                    reads.iter().chain(write.iter()).copied().filter(|l| named(*l)).collect();
                if mentions.is_empty() || leaves_contents_alone(&st.kind, &named) {
                    continue;
                }
                for l in mentions {
                    spoil(l, &mut out);
                }
            }
            // A terminator that reads one is a call handed the array, a return
            // of it or a throw of it, and each is a way out of this analysis. A
            // call answering into a place rather than a local is a store like
            // any other, which nothing writes today and which this must not
            // start letting through the day something does.
            let mut ends = terminator_reads(&blk.term);
            if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } =
                &blk.term
            {
                match p {
                    Place::Local(_) | Place::Global(_) => {}
                    Place::Field { base, .. } | Place::Cell(base) => ends.push(*base),
                    Place::Index { base, index } => {
                        ends.push(*base);
                        ends.extend(index.local());
                    }
                }
            }
            for l in ends {
                spoil(l, &mut out);
            }
        }
    }
    out
}

/// The mentions of a module-level container that leave its elements where they
/// are: the load that names it, a copy under another name, an element read, its
/// length, and the counting either side.
///
/// Everything else answers no, and a call of any kind is the one worth stating.
/// `confined` lets a runtime helper through, because the convention is that one
/// borrows what it is handed and the region walk around it sees the calls that
/// could reach the container anyway. Neither holds here: `pop` is a helper, and
/// there is no region, the borrow this licenses lasting to the end of the run.
fn leaves_contents_alone(k: &StmtKind, named: &impl Fn(LocalId) -> bool) -> bool {
    match k {
        StmtKind::Assign(Place::Local(_), rv) => match rv {
            RValue::Load(Place::Global(_)) => true,
            // A copy names the same array, and the closure above has already
            // followed it. Anything read through a place instead of out of a
            // local is not one, and `Operand::local` answers `None` for it, so
            // the test is what the operand *is* rather than what it is not.
            RValue::Use(Operand::Const(_)) => true,
            RValue::Use(o) => o.local().is_some_and(named),
            RValue::Load(Place::Index { base, index }) => {
                named(*base) && !index.local().is_some_and(named)
            }
            RValue::Len(o) => o.local().is_some_and(named),
            _ => false,
        },
        StmtKind::Dup(_) | StmtKind::Drop(_) => true,
        StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => true,
        _ => false,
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

/// One definition of a local, as the little the two frozen passes ask about it.
#[derive(Clone, Copy, PartialEq)]
enum Def<'a> {
    Global(&'a str),
    Element(LocalId),
    Copy(LocalId),
    Undef,
    Other,
}

/// Every definition of every local, as one of those five.
fn frozen_defs(body: &Body) -> Vec<Vec<Def<'_>>> {
    let mut defs: Vec<Vec<Def>> = vec![Vec::new(); body.locals.len()];
    for blk in &body.blocks {
        for st in &blk.stmts {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            defs[*l as usize].push(match rv {
                RValue::Load(Place::Global(g)) => Def::Global(g.as_str()),
                RValue::Load(Place::Index { base, .. }) => Def::Element(*base),
                RValue::Use(Operand::Const(Const::Undef)) => Def::Undef,
                RValue::Use(o) => match o.place() {
                    Some(Place::Local(m)) => Def::Copy(*m),
                    _ => Def::Other,
                },
                _ => Def::Other,
            });
        }
        if let Term::Call { dest: Some(Place::Local(l)), .. }
        | Term::Await { dest: Some(Place::Local(l)), .. } = &blk.term
        {
            defs[*l as usize].push(Def::Other);
        }
    }
    defs
}

/// Whether the definitions above account for every value a local holds, which
/// is the whole of what makes reading them an answer.
///
/// A parameter is the one that bites, and it is not tidiness. What arrives in
/// one is not a definition this can see, so `function f(xs: T[]) { const a =
/// xs[0]; xs = FROZEN; }` read every definition of `xs` as the frozen binding
/// and borrowed an element of the caller's array, which the caller is free to
/// pop. `confined` refuses a parameter for the same reason. A cell and an
/// interior pointer are the same gap by another route: what the local holds is
/// somewhere else, and a store through it is not an assignment to it.
fn value_accounted_for(body: &Body, l: LocalId) -> bool {
    let d = &body.locals[l as usize];
    !d.boxed && !d.cell && !d.on_stack && !body.params.contains(&l)
}

/// The locals that name what a frozen binding holds, and which binding each
/// names: every definition reads one and the same one, and then whatever names
/// the same array by a copy.
fn frozen_containers<'a>(
    body: &Body,
    defs: &[Vec<Def<'a>>],
    slots: &Slots,
) -> HashMap<LocalId, &'a str> {
    let n = body.locals.len() as LocalId;
    let mut out: HashMap<LocalId, &'a str> = HashMap::default();
    for l in 0..n {
        if defs[l as usize].is_empty() || !value_accounted_for(body, l) {
            continue;
        }
        let mut names: Option<&'a str> = None;
        let ok = defs[l as usize].iter().all(|d| match d {
            Def::Undef => true,
            Def::Global(g) => match names {
                Some(seen) => seen == *g,
                None => {
                    names = Some(g);
                    true
                }
            },
            _ => false,
        });
        if let Some(g) = names.filter(|_| ok)
            && slots.frozen_global(g)
        {
            out.insert(l, g);
        }
    }
    if out.is_empty() {
        return out;
    }
    let mut changed = true;
    while changed {
        changed = false;
        for l in 0..n {
            if out.contains_key(&l) || defs[l as usize].is_empty() || !value_accounted_for(body, l)
            {
                continue;
            }
            let mut names: Option<&'a str> = None;
            let joins = defs[l as usize].iter().all(|d| match d {
                Def::Undef => true,
                Def::Copy(m) => match (out.get(m), names) {
                    (Some(g), None) => {
                        names = Some(g);
                        true
                    }
                    (Some(g), Some(seen)) => *g == seen,
                    (None, _) => false,
                },
                _ => false,
            });
            if joins {
                // A local every one of whose definitions is the null a counted
                // local starts as names no binding, and joins as whichever one
                // the copies into it did. It only ever holds null, so it can
                // read as either without saying anything untrue.
                let Some(g) = names else { continue };
                out.insert(l, g);
                changed = true;
            }
        }
    }
    out
}

/// What the literal that wrote a frozen binding said about the array it made.
///
/// Both hold for the whole run for the same reason the borrow above does:
/// nothing in the program can push, pop, splice, truncate or store through an
/// index of it, or `frozen_globals` would not have answered for it.
#[derive(Clone, Copy, Default)]
struct Frozen {
    /// How many elements, where the write was an array literal.
    len: Option<u64>,
    /// Whether the element type admits the null pointer. `Rect[]` does not and
    /// `(Rect | undefined)[]` does.
    nonnull: bool,
}

/// Whether a body may read a module-level binding once, at entry, and hold
/// the value for every read after.
///
/// A stable binding holds one value for the whole run once its initialiser
/// has stored it, and nothing but the initialiser can run while that store
/// is still ahead of it: `main` and a worker's top level are not re-entered.
/// So in any other body the value at entry is the value at every read. Not
/// the initialiser, then, whose store is somewhere inside it, and not a
/// coroutine, whose entry is not one point: `f(); const g = [1]` with an
/// `await` inside `f` reads `g` after the store, and a read hoisted to where
/// `f` began would answer null.
fn loads_globals_once(body: &Body) -> bool {
    !(body.is_entry
        || body.is_worker
        || body.is_teardown
        || body.is_async
        || body.is_generator
        || body.coroutine.is_some())
}

/// Every read of a stable binding in a body, as one load in the entry block
/// and a copy at each place the read was.
///
/// What it buys is in LLVM: a load inside a loop that also holds a call is
/// reloaded every turn, since the call may have stored to the binding as far
/// as the optimiser can tell, and the array's payload pointer behind it is
/// reloaded with it. Loaded once, the binding is one value in every loop of
/// the body, and `apply_frozen_facts` can then hand the emitter the payload
/// beside it. On `benchmarks/core/closure_calls.ts` that is two loads off a
/// turn of seventeen instructions.
pub fn hoist_stable_loads(body: &mut Body, slots: &Slots) -> usize {
    if !loads_globals_once(body) {
        return 0;
    }
    // Which bindings are read, and the type and representation the first
    // read answers into, which every read of one binding shares.
    let mut hoisted: Vec<(String, LocalId)> = Vec::new();
    let mut by_name: HashMap<String, LocalId> = HashMap::default();
    for blk in &body.blocks {
        for st in &blk.stmts {
            let StmtKind::Assign(Place::Local(l), RValue::Load(Place::Global(g))) = &st.kind else {
                continue;
            };
            let d = &body.locals[*l as usize];
            if d.boxed || d.cell || by_name.contains_key(g) || !slots.stable_global(g) {
                continue;
            }
            hoisted.push((g.clone(), *l));
            by_name.insert(g.clone(), *l);
        }
    }
    if hoisted.is_empty() {
        return 0;
    }
    let mut at_entry = Vec::with_capacity(hoisted.len());
    for (g, like) in &hoisted {
        let (ty, repr) = (body.locals[*like as usize].ty.clone(), body.locals[*like as usize].repr);
        let h = body.new_temp(ty, repr);
        by_name.insert(g.clone(), h);
        at_entry.push((g.clone(), h));
    }
    let mut replaced = 0;
    for blk in &mut body.blocks {
        for st in &mut blk.stmts {
            let StmtKind::Assign(Place::Local(l), RValue::Load(Place::Global(g))) = &st.kind else {
                continue;
            };
            let d = &body.locals[*l as usize];
            if d.boxed || d.cell {
                continue;
            }
            let Some(&h) = by_name.get(g) else { continue };
            st.kind = StmtKind::Assign(Place::Local(*l), RValue::Use(Operand::Copy(Place::Local(h))));
            replaced += 1;
        }
    }
    let entry = &mut body.blocks[ENTRY as usize];
    let span = entry.stmts.first().map(|st| st.span).unwrap_or_default();
    for (i, (g, h)) in at_entry.into_iter().enumerate() {
        entry.stmts.insert(i, Stmt::new(StmtKind::Assign(Place::Local(h), RValue::Load(Place::Global(g))), span));
    }
    replaced
}

/// The two things a frozen binding lets the code around it stop doing: check
/// the length of the array, and test an element for null.
///
/// Both matter for one reason, and it is not the compare. LLVM will not hoist a
/// load that a branch guards, so `draw.rect(RECTS[i], colour)` four times a
/// turn reloaded the payload pointer and all four elements every turn, each
/// behind its own bounds check and its own `a[i]!`. Fold both and the loads are
/// unconditional, LICM lifts them out of the loop, and 220 million instructions
/// retired become 90 million and 38 ms become 29. Folding the bounds check
/// alone reaches 170 million and no time at all, the null test after it still
/// standing between the second element and the loop header.
///
/// Neither is written into the MIR twice over: the length becomes a constant
/// the arithmetic around it folds, and the null test folds in LLVM off a
/// `!nonnull` on the load, because in this MIR the local the test reads is the
/// join of the element and the `undefined` the out-of-range arm answers.
///
/// Before the binding is written it holds null, and a `len` of that segfaults
/// where this answers a number. The loader is what makes that unreachable
/// rather than this: a `const` initialised from another file is an ordering
/// constraint it will not break, so nothing reads one of these before the
/// initialiser that wrote it has run.
pub fn apply_frozen_facts(body: &mut Body, slots: &Slots) -> usize {
    let defs = frozen_defs(body);
    let container = frozen_containers(body, &defs, slots);
    if container.is_empty() {
        return 0;
    }
    let facts: HashMap<LocalId, Frozen> =
        container.iter().map(|(l, g)| (*l, slots.frozen_facts(g))).collect();
    let container: Vec<(LocalId, String)> =
        container.into_iter().map(|(l, g)| (l, g.to_string())).collect();

    let mut done = 0;
    for (l, f) in &facts {
        if f.nonnull {
            body.locals[*l as usize].nonnull_elems = true;
            done += 1;
        }
    }
    // The payload pointer is read beside the binding where the binding is
    // read once, which `hoist_stable_loads` has arranged for this body.
    if loads_globals_once(body) {
        for (l, g) in container {
            body.locals[l as usize].frozen_of = Some(g);
        }
    }
    for b in 0..body.blocks.len() {
        for i in 0..body.blocks[b].stmts.len() {
            let StmtKind::Assign(Place::Local(d), RValue::Len(o)) = &body.blocks[b].stmts[i].kind
            else {
                continue;
            };
            let (d, Some(l)) = (*d, o.local()) else { continue };
            let Some(n) = facts.get(&l).and_then(|f| f.len) else { continue };
            let decl = &body.locals[d as usize];
            if decl.ty != Ty::Num {
                continue;
            }
            // A length is a whole number either way, and which of the two the
            // slot holds is what representation selection decided.
            let c = match decl.repr {
                Repr::Int => Const::Int(n as i64),
                Repr::F64 => Const::F64((n as f64).to_bits()),
            };
            body.blocks[b].stmts[i].kind =
                StmtKind::Assign(Place::Local(d), RValue::Use(Operand::Const(c)));
            done += 1;
        }
    }
    done
}

/// A local that names an element of an array a module-level binding holds,
/// without keeping it alive.
///
/// `mark_global_borrows` is this argument one level out: a binding nothing
/// assigns again holds its value for the whole run, so a local that read it
/// needs no reference of its own. An element is in the same position once
/// nothing in the program can take it out of the array, which is what
/// `frozen_globals` answers. `draw.rect(RECTS[i], colour)` is the shape both
/// are for and this is its other half.
///
/// What it does not need is the thing that makes `mark_element_borrows` hard.
/// There is no region to walk and no call to stop at, because the proof is not
/// that the container still holds the element *by the last read*: the array
/// holds it until the program ends. So a borrow may cross a call, a join, a
/// loop, anything at all.
///
/// No local in the group may be kept, for the reason `mark_global_borrows` has:
/// a borrow stored into a container is a reference that container will release
/// and nobody took. A local holding nothing but the null every counted local
/// starts as joins the group, which is what reaches the far side of the bounds
/// check `a[i]!` compiles to: the arm that answers `undefined` is a copy like
/// the arm that answers the element, and a group missing either is a group the
/// join undoes.
fn mark_frozen_element_borrows(body: &mut Body, slots: &Slots) {
    let n = body.locals.len();
    let defs = frozen_defs(body);
    let container = frozen_containers(body, &defs, slots);
    if container.is_empty() {
        return;
    }

    let eligible =
        |l: LocalId| -> bool { !body.locals[l as usize].borrowed && value_accounted_for(body, l) };

    // The elements: a local whose every definition reads one out of a container
    // above, and at least one of them does.
    let mut group: HashSet<LocalId> = HashSet::default();
    for l in 0..n as LocalId {
        if !eligible(l) || defs[l as usize].is_empty() {
            continue;
        }
        let mut read = false;
        let ok = defs[l as usize].iter().all(|d| match d {
            Def::Undef => true,
            Def::Element(b) => {
                read = true;
                container.contains_key(b)
            }
            _ => false,
        });
        if ok && read {
            group.insert(l);
        }
    }
    if group.is_empty() {
        return;
    }
    // A local whose every definition is a copy of one already in the group is
    // the same borrow under another name.
    let mut changed = true;
    while changed {
        changed = false;
        for l in 0..n as LocalId {
            if group.contains(&l) || !eligible(l) || defs[l as usize].is_empty() {
                continue;
            }
            let joins = defs[l as usize].iter().all(|d| match d {
                Def::Undef => true,
                Def::Copy(m) => group.contains(m),
                _ => false,
            });
            if joins {
                group.insert(l);
                changed = true;
            }
        }
    }

    // Anything kept comes out, and takes with it whatever was only in because
    // it was copied there.
    loop {
        let kept = retained_locals(body, &group);
        let bad: Vec<LocalId> = group.iter().copied().filter(|l| kept.contains(l)).collect();
        if bad.is_empty() {
            break;
        }
        for l in bad {
            group.remove(&l);
        }
        if group.is_empty() {
            return;
        }
    }

    for l in group {
        body.locals[l as usize].borrowed = true;
    }
}

/// A local that names what a module-level binding holds, without keeping it
/// alive.
///
/// `draw.rect(r, colour)` reads the `draw` singleton out of a global and the
/// rectangle out of an array that is another one, and the pair around each is
/// pure cost: the binding holds its reference for the whole run, so the value
/// cannot go while a local that read it is alive. That was 1.8 ns a counted
/// argument, and one `draw.rect` was paying it twenty-four times.
///
/// Two things have to hold and both are checked. The binding has to be one
/// `stable_globals` answers for, which is the program-wide half. And no local
/// in the group may be kept: a borrow stored into a container is a reference
/// that container will release and nobody took, which frees a value the global
/// still points at rather than leaking one. `retained_locals` is the same walk
/// `mark_borrowed_params` makes, with one difference that is the whole of what
/// makes this reach anything: a copy into another local of the group does not
/// count as keeping it, because that local is being borrowed too. The builder
/// routes every global read through a temporary, so without that the group
/// would be the temporary alone and the temporary is always copied.
/// A value read out of the environment, held without a reference of its own.
///
/// The same shape as `mark_global_borrows` one rung over, and sound for the
/// same reason: the container outlives every read. There a module binding holds
/// its value for the whole run; here the closure holds the environment for the
/// whole call. Ordinary closure callers keep the closure alive across the
/// call, including reentrant calls that replace its external references.
/// Coroutine frames have a different lifetime; their lowering must make the
/// explicit `Body::env_borrowed` promise before this pass can borrow them.
///
/// Without it a `parFor` capturing an array ran `ts_array_dup` on one header
/// from every slice at once, which is the non-atomic increment the whole
/// counting design rests on not being shared. `--tsan` is what found it and is
/// what holds this.
fn mark_env_borrows(body: &mut Body) {
    if !body.env_borrowed && (body.env_shape.is_none() || body.coroutine.is_some() || body.is_async) {
        return;
    }
    if body.blocks.iter().any(|block| block.stmts.iter().any(|stmt| {
        matches!(&stmt.kind, StmtKind::Assign(Place::Field { owner: FieldOwner::Env(_), .. }, _))
    })) {
        return;
    }
    let n = body.locals.len();
    #[derive(Clone, Copy, PartialEq)]
    enum Def {
        /// One slot of one environment layout, which is the only definition
        /// that may borrow: two slots are two values and a local that is
        /// sometimes one and sometimes the other is neither.
        Slot(u32, u32),
        Copy(LocalId),
        Undef,
        Other,
    }
    let mut defs: Vec<Vec<Def>> = vec![Vec::new(); n];
    for blk in &body.blocks {
        for st in &blk.stmts {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            defs[*l as usize].push(match rv {
                RValue::Load(Place::Field { index, owner: FieldOwner::Env(e), .. }) => {
                    Def::Slot(*e, *index)
                }
                RValue::Use(Operand::Const(Const::Undef)) => Def::Undef,
                RValue::Use(o) => match o.place() {
                    Some(Place::Local(m)) => Def::Copy(*m),
                    _ => Def::Other,
                },
                _ => Def::Other,
            });
        }
        if let Term::Call { dest: Some(Place::Local(l)), .. }
        | Term::Await { dest: Some(Place::Local(l)), .. } = &blk.term
        {
            defs[*l as usize].push(Def::Other);
        }
    }

    // The environment owns the cell itself. Writing the value inside a cell
    // does not replace that reference, so the cell can be borrowed even when
    // another closure changes its contents during this call.
    //
    // Leaving it out was not an option. A captured *parameter* lives in a cell
    // whether the body writes it or not, so `parFor(0, n, (i) => { out[i] = f
    // * i })` inside a function counted `f`'s cell on every slice, which is
    // the same non-atomic increment one rung along.
    let eligible = |l: LocalId| -> bool {
        let d = &body.locals[l as usize];
        !d.borrowed && !d.on_stack && !body.params.contains(&l)
    };

    let mut group: HashSet<LocalId> = HashSet::default();
    for l in 0..n as LocalId {
        if !eligible(l) || defs[l as usize].is_empty() {
            continue;
        }
        let mut slot: Option<(u32, u32)> = None;
        let ok = defs[l as usize].iter().all(|d| match d {
            Def::Undef => true,
            Def::Slot(e, i) => match slot {
                Some(seen) => seen == (*e, *i),
                None => {
                    slot = Some((*e, *i));
                    true
                }
            },
            _ => false,
        });
        if ok && slot.is_some() {
            group.insert(l);
        }
    }
    if group.is_empty() {
        return;
    }

    // A local whose every definition is a copy of one already in the group is
    // the same borrow under another name.
    let mut changed = true;
    while changed {
        changed = false;
        for l in 0..n as LocalId {
            if group.contains(&l) || !eligible(l) || defs[l as usize].is_empty() {
                continue;
            }
            let joins = defs[l as usize].iter().all(|d| match d {
                Def::Undef => true,
                Def::Copy(m) => group.contains(m),
                _ => false,
            });
            if joins {
                group.insert(l);
                changed = true;
            }
        }
    }

    // Anything the body keeps rather than reads comes out, and takes with it
    // whatever was only in because it was copied there. A borrow that outlives
    // the call is the one thing this cannot allow.
    loop {
        let kept = retained_locals(body, &group);
        let bad: Vec<LocalId> = group.iter().copied().filter(|l| kept.contains(l)).collect();
        if bad.is_empty() {
            break;
        }
        for l in bad {
            group.remove(&l);
        }
        if group.is_empty() {
            return;
        }
    }

    for l in group {
        body.locals[l as usize].borrowed = true;
    }
}

/// A local that only ever holds what lives in read-only memory: a string
/// literal, or the discriminant a union's tag answers, and copies of those.
///
/// Such a value's count is zero for the whole run, so an increment of it is
/// a test that does nothing and its release the same. They were still
/// written, because the local holding one was counted like any other:
/// `value.kind === "left"` over a discriminated union read the tag, took a
/// reference to the literal for the comparison and gave it back, an
/// increment, a release and their two tests on every turn of
/// `benchmarks/core/union_narrowing.ts`.
fn mark_persistent_locals(body: &mut Body) {
    let defs = copy_defs(body);
    let eligible = |l: LocalId| -> bool {
        let d = &body.locals[l as usize];
        !d.borrowed && !d.boxed && !d.cell && !d.on_stack && !body.params.contains(&l)
    };
    let seeds: HashSet<LocalId> = (0..body.locals.len() as LocalId)
        .filter(|&l| {
            let ds = &defs[l as usize];
            eligible(l)
                && ds.iter().any(|d| matches!(d, CopyDef::Persistent))
                && ds.iter().all(|d| matches!(d, CopyDef::Persistent | CopyDef::Null | CopyDef::Undef))
        })
        .collect();
    for l in close_borrow_group(body, &defs, seeds, eligible) {
        body.locals[l as usize].borrowed = true;
    }
}

/// A temporary that is a copy of another local and is only read, borrowed
/// from that local rather than counted.
///
/// The builder carries a converted value in a temporary even where the
/// conversion is the identity, `sum | undefined` narrowed to the sum being
/// the same word, so a call argument read off a local was a second counted
/// name for it: an increment where it was made and a release after the
/// call, with the local's own release moved ahead of both. `borrows` keeps
/// the local alive across every read of the copy instead, as it does for an
/// element read out of an array.
///
/// What would make that false is the local changing while the copy is live:
/// an assignment, a move out of it, or a write through its cell. So the
/// local is never moved, never written in a block the copy is live into or
/// out of, and not written after the copy in the block that makes it.
fn mark_copy_borrows(body: &mut Body) {
    let mut defs: Vec<Vec<&RValue>> = vec![Vec::new(); body.locals.len()];
    let mut moved: HashSet<LocalId> = HashSet::default();
    let mut handed: HashSet<LocalId> = HashSet::default();
    let mut by_call: HashSet<LocalId> = HashSet::default();
    for blk in &body.blocks {
        for st in &blk.stmts {
            let mut note = |o: &Operand| {
                if let Operand::Move(Place::Local(l)) = o {
                    moved.insert(*l);
                }
            };
            match &st.kind {
                StmtKind::Assign(place, rv) => {
                    rvalue_reads(rv, &mut note);
                    if let Place::Local(l) = place
                        && !matches!(rv, RValue::Use(Operand::Const(Const::Undef)))
                    {
                        defs[*l as usize].push(rv);
                    }
                }
                StmtKind::Eval(rv) => rvalue_reads(rv, &mut note),
                StmtKind::Dup(o) | StmtKind::Drop(o) => note(o),
                _ => {}
            }
        }
        if let Some(w) = terminator_writes(&blk.term) {
            by_call.insert(w);
        }
        match &blk.term {
            Term::Return(Some(o)) | Term::Yield { value: o, .. } | Term::Throw { value: o, .. } => {
                if let Some(l) = o.local() {
                    handed.insert(l);
                }
            }
            Term::Await { promise, .. } => {
                if let Some(l) = promise.local() {
                    handed.insert(l);
                }
            }
            Term::Call { args, .. } => {
                for a in args {
                    if let Operand::Move(Place::Local(l)) = a {
                        moved.insert(*l);
                    }
                }
            }
            _ => {}
        }
    }
    let mut kept: HashSet<LocalId> = HashSet::default();
    for blk in &body.blocks {
        for st in &blk.stmts {
            let (place, rv) = match &st.kind {
                StmtKind::Assign(place, rv) => (Some(place), rv),
                StmtKind::Eval(rv) => (None, rv),
                _ => continue,
            };
            for o in aggregate_elements(rv) {
                if let Some(l) = o.local() {
                    kept.insert(l);
                }
            }
            if !matches!(place, Some(Place::Local(_)))
                && let Some(o) = stored_operand(rv).or_else(|| sum_view(body, rv).cloned())
                && let Some(l) = o.local()
            {
                kept.insert(l);
            }
        }
    }
    // What a definition copies: a read of a local, or a pointer of one put
    // under a tag, which is the same object.
    let copy_of = |rv: &RValue| -> Option<LocalId> {
        match rv {
            RValue::Use(Operand::Copy(Place::Local(m))) | RValue::Load(Place::Local(m)) => Some(*m),
            _ => sum_view(body, rv).and_then(|o| o.local()),
        }
    };
    // Each `w = copy t` with `w` counted, as `(t, w)`.
    let mut copies_into: Vec<(LocalId, LocalId)> = Vec::new();
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(w), rv) = &st.kind
                && let Some(m) = copy_of(rv)
                && counted(body, *w)
            {
                copies_into.push((m, *w));
            }
        }
    }
    let mut pairs: Vec<(LocalId, LocalId)> = Vec::new();
    for t in 0..body.locals.len() as LocalId {
        let d = &body.locals[t as usize];
        if !counted(body, t) || !d.is_temp || d.boxed || d.cell || d.on_stack || d.borrows.is_some()
            || body.params.contains(&t) || moved.contains(&t) || handed.contains(&t)
            || by_call.contains(&t) || kept.contains(&t)
        {
            continue;
        }
        let [rv] = defs[t as usize].as_slice() else { continue };
        let Some(src) = copy_of(rv) else { continue };
        let sd = &body.locals[src as usize];
        if src == t || sd.boxed || sd.cell || sd.on_stack || moved.contains(&src)
            || !(counted(body, src) || sd.borrowed)
        {
            continue;
        }
        pairs.push((t, src));
    }
    if pairs.is_empty() {
        return;
    }
    let live_out = live_out_sets(body);
    let live_in = live_in_sets(body);
    let mut good = Vec::new();
    'pair: for (t, src) in pairs {
        for (b, blk) in body.blocks.iter().enumerate() {
            let b = b as BlockId;
            let live_at_edges = live_in.get(&b).is_some_and(|s| s.contains(&t))
                || live_out.get(&b).is_some_and(|s| s.contains(&t));
            let mut made_here = false;
            for st in &blk.stmts {
                match &st.kind {
                    StmtKind::Assign(Place::Local(w), _) if *w == t => made_here = true,
                    StmtKind::Assign(Place::Local(w) | Place::Cell(w), _)
                        if *w == src && (live_at_edges || made_here) =>
                    {
                        continue 'pair;
                    }
                    _ => {}
                }
            }
            if terminator_writes(&blk.term) == Some(src) && (live_at_edges || made_here) {
                continue 'pair;
            }
        }
        good.push((t, src));
    }
    // A copy that is copied on into a counted name outside the set is a link
    // in a chain the release pass moves along for nothing, and borrowing it
    // would leave the next link to take a reference of its own. So the set
    // is what remains once every such link is out, to a fixed point.
    loop {
        let names: HashSet<LocalId> = good.iter().map(|(t, _)| *t).collect();
        let before = good.len();
        good.retain(|(t, _)| copies_into.iter().all(|(of, w)| of != t || names.contains(w)));
        if good.len() == before {
            break;
        }
    }
    for (t, src) in good {
        body.locals[t as usize].borrowed = true;
        body.locals[t as usize].borrows = Some(src);
    }
}

/// Whether a definition names a parameter the body never assigns, under any
/// name a copy, an untag, a re-tag or a tag gives it: a borrow alive for the
/// whole call, which a flagged local takes without a count.
fn stable_borrow(body: &Body, rv: &RValue, written: &HashSet<LocalId>) -> bool {
    let from = match rv {
        RValue::Use(Operand::Copy(Place::Local(m))) | RValue::Load(Place::Local(m)) => Some(*m),
        RValue::SumGet { value: Operand::Copy(Place::Local(m)), .. }
        | RValue::SumRetag { value: Operand::Copy(Place::Local(m)), .. } => Some(*m),
        _ => sum_view(body, rv).and_then(|o| o.local()),
    };
    let Some(m) = from else { return false };
    // A captured parameter is assigned through its cell, which changes it as
    // plainly as naming the local does.
    let through_cell = |r: LocalId| {
        body.blocks.iter().any(|blk| blk.stmts.iter().any(|st| matches!(&st.kind, StmtKind::Assign(Place::Cell(w), _) if *w == r)))
    };
    let root = |r: LocalId| {
        body.params.contains(&r) && body.locals[r as usize].borrowed && !written.contains(&r) && !through_cell(r)
    };
    let d = &body.locals[m as usize];
    root(m) || (d.borrowed && d.borrows.is_some_and(root))
}

/// A local some of whose definitions borrow a parameter and the rest are
/// values of its own, which takes a drop flag rather than a count for each
/// borrow.
///
/// Counted, the borrowed definitions paid an increment for a release that
/// was only there because the owned ones needed it: `readableAddChunk`'s
/// `value` is the chunk it was handed, a `Buffer` made from a string, or what
/// a decoder answered, and every `Buffer` pushed paid both. The flag is set
/// where the local is defined and read where it is released, as Rust's is.
///
/// Only a local that is read and nothing else: never moved, kept, returned,
/// thrown or written by a call, so every reference it could hand on is one
/// its reader takes for itself. A borrow is of a parameter the body never
/// assigns, alive for the whole call, or of a view of one. A body that
/// suspends is left alone, its parameters living in a frame of their own.
fn mark_flagged_locals(body: &mut Body) {
    if body.params.is_empty() || body.coroutine.is_some() {
        return;
    }
    let written = written_locals(body);
    let mut moved: HashSet<LocalId> = HashSet::default();
    let mut by_call: HashSet<LocalId> = HashSet::default();
    let mut handed: HashSet<LocalId> = HashSet::default();
    for blk in &body.blocks {
        for st in &blk.stmts {
            let mut note = |o: &Operand| {
                if let Operand::Move(Place::Local(l)) = o {
                    moved.insert(*l);
                }
            };
            match &st.kind {
                StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rvalue_reads(rv, &mut note),
                StmtKind::Dup(o) | StmtKind::Drop(o) => note(o),
                _ => {}
            }
        }
        if let Some(w) = terminator_writes(&blk.term) {
            by_call.insert(w);
        }
        match &blk.term {
            Term::Return(Some(o)) | Term::Yield { value: o, .. } | Term::Throw { value: o, .. } => {
                if let Some(l) = o.local() {
                    handed.insert(l);
                }
            }
            Term::Await { promise, .. } => {
                if let Some(l) = promise.local() {
                    handed.insert(l);
                }
            }
            Term::Call { args, .. } => {
                for a in args {
                    if let Operand::Move(Place::Local(l)) = a {
                        moved.insert(*l);
                    }
                }
            }
            _ => {}
        }
    }
    // What each local is assigned: a borrow of a stable parameter, which
    // takes no count, or anything else, which the local ends up owning once
    // this pass has moved it in or taken a reference for it.
    let mut borrows: Vec<bool> = vec![false; body.locals.len()];
    let mut owns: Vec<bool> = vec![false; body.locals.len()];
    for blk in &body.blocks {
        for st in &blk.stmts {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            if matches!(rv, RValue::Use(Operand::Const(Const::Undef | Const::Null | Const::Str(_)))) {
                continue;
            }
            if stable_borrow(body, rv, &written) {
                borrows[*l as usize] = true;
            } else {
                owns[*l as usize] = true;
            }
        }
    }
    // What the body keeps directly: a value stored into a container, built
    // into an aggregate, or put in a cell. A local that copies it takes a
    // reference of its own where it does, so a copy is not a keep here.
    let mut kept: HashSet<LocalId> = HashSet::default();
    for blk in &body.blocks {
        for st in &blk.stmts {
            let (place, rv) = match &st.kind {
                StmtKind::Assign(place, rv) => (Some(place), rv),
                StmtKind::Eval(rv) => (None, rv),
                _ => continue,
            };
            for o in aggregate_elements(rv) {
                if let Some(l) = o.local() {
                    kept.insert(l);
                }
            }
            if !matches!(place, Some(Place::Local(_)))
                && let Some(o) = stored_operand(rv).or_else(|| sum_view(body, rv).cloned())
                && let Some(l) = o.local()
            {
                kept.insert(l);
            }
        }
    }
    let mut flagged = Vec::new();
    for l in 0..body.locals.len() as LocalId {
        let d = &body.locals[l as usize];
        if !counted(body, l) || d.boxed || d.cell || d.on_stack || d.borrowed || d.borrows.is_some()
            || body.params.contains(&l) || moved.contains(&l) || by_call.contains(&l)
            || handed.contains(&l) || kept.contains(&l)
        {
            continue;
        }
        if borrows[l as usize] && owns[l as usize] {
            flagged.push(l);
        }
    }
    for l in flagged {
        let f = body.new_temp(Ty::Bool, Repr::Int);
        body.locals[l as usize].drop_flag = Some(f);
        let span = body.blocks[0].span;
        body.blocks[0].stmts.insert(0, Stmt::new(
            StmtKind::Assign(Place::Local(f), RValue::Use(Operand::Const(Const::Bool(false)))),
            span,
        ));
    }
}

fn mark_global_borrows(body: &mut Body, slots: &Slots) {
    let defs = copy_defs(body);
    let eligible = |l: LocalId| -> bool {
        let d = &body.locals[l as usize];
        !d.borrowed && !d.boxed && !d.cell && !d.on_stack && !body.params.contains(&l)
    };
    let mut seeds: HashSet<LocalId> = HashSet::default();
    for l in 0..body.locals.len() as LocalId {
        if !eligible(l) || defs[l as usize].is_empty() {
            continue;
        }
        let mut names: Option<&str> = None;
        let ok = defs[l as usize].iter().all(|d| match d {
            CopyDef::Undef => true,
            CopyDef::Global(g) => match names {
                Some(seen) => seen == *g,
                None => {
                    names = Some(g);
                    true
                }
            },
            _ => false,
        });
        if ok && names.is_some_and(|g| slots.stable_global(g)) {
            seeds.insert(l);
        }
    }
    let group = close_borrow_group(body, &defs, seeds, eligible);
    for l in group {
        body.locals[l as usize].borrowed = true;
    }
}

/// A field read off a parameter the body holds, where nothing can replace
/// the field.
///
/// The caller holds every argument for the whole call, so a parameter the
/// body never assigns is alive from entry to exit. A field of it written only
/// by a constructor is alive exactly as long, and a read of it is the same
/// borrow one level in: `this.raw` handed to a call needs no reference of its
/// own, whatever the call does, since the one thing that could end the
/// value's life is a store into the field and no body makes one. Counted, a
/// sprite drawn through `Texture.draw` paid an increment and a release on
/// the texture the raw call beneath it never touched, nineteen instructions
/// of the forty a sprite cost over the table.
///
/// A body that suspends is left alone: its caller holds nothing past the
/// first `await`, and its parameters live in a frame with rules of their
/// own.
fn mark_frozen_field_borrows(body: &mut Body, slots: &Slots) {
    // Constructor stores are exempt from whole-program mutation facts, but
    // construction can still replace a field after an earlier read of it.
    if body.name.ends_with(".ctor") || body.params.is_empty()
        || body.is_async || body.is_generator || body.coroutine.is_some()
    {
        return;
    }
    let written = written_locals(body);
    let mut held: HashSet<LocalId> = body.params.iter().copied().filter(|p| {
        let decl = &body.locals[*p as usize];
        !written.contains(p) && !decl.boxed && !decl.cell
    }).collect();
    if held.is_empty() {
        return;
    }
    let defs = copy_defs(body);
    let uninitialised = uninitialised_reads(body);
    loop {
        let mut changed = false;
        for (l, definitions) in defs.iter().enumerate() {
            let l = l as LocalId;
            let decl = &body.locals[l as usize];
            if held.contains(&l) || body.params.contains(&l) || decl.boxed || decl.cell
                || decl.on_stack || uninitialised.contains(&l)
            { continue; }
            if let [CopyDef::Copy(from)] = definitions.as_slice()
                && held.contains(from)
            { changed |= held.insert(l); }
        }
        if !changed { break; }
    }
    let eligible = |l: LocalId| -> bool {
        let d = &body.locals[l as usize];
        !d.borrowed && !d.boxed && !d.cell && !d.on_stack && !body.params.contains(&l)
    };
    // Every definition of a seed is a read of such a field, or the null a
    // counted local starts as.
    let mut frozen_loads: Vec<u32> = vec![0; body.locals.len()];
    let mut other_defs: Vec<u32> = vec![0; body.locals.len()];
    for blk in &body.blocks {
        for st in &blk.stmts {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            match rv {
                // Neither is a reference this has to account for: `null` owns
                // nothing, so `x === null ? null : x.f` is the field's borrow
                // on one arm and nothing on the other. Counting it as a
                // definition of its own refused every optional handle in
                // `lib/@tsllvm/webgpu`, which is where this shape is written.
                RValue::Use(Operand::Const(Const::Undef | Const::Null)) => {}
                RValue::Load(Place::Field { base, index, owner: FieldOwner::Class(c) })
                    if held.contains(base) && slots.frozen_field(c, *index) =>
                {
                    frozen_loads[*l as usize] += 1;
                }
                _ => other_defs[*l as usize] += 1,
            }
        }
        if let Term::Call { dest: Some(Place::Local(l)), .. }
        | Term::Await { dest: Some(Place::Local(l)), .. } = &blk.term
        {
            other_defs[*l as usize] += 1;
        }
    }
    let seeds: HashSet<LocalId> = (0..body.locals.len() as LocalId)
        .filter(|&l| {
            frozen_loads[l as usize] > 0 && other_defs[l as usize] == 0 && eligible(l) && counted(body, l)
        })
        .collect();
    let group = close_borrow_group(body, &defs, seeds, eligible);
    for l in group {
        body.locals[l as usize].borrowed = true;
    }
}

/// A field read off a local that holds the object, where the field is one a
/// constructor writes and nothing else does.
///
/// `mark_frozen_field_borrows` asks this of a parameter, which holds its
/// object for the whole body and so needs nothing to keep it alive. This asks
/// it of any other local that holds one: an element out of an array, which is
/// what `xs[i].m()` reads a handle off twenty thousand times a frame in
/// `benchmarks/webgpu/animometer.ts`. The object is counted there and the
/// field was counted again on top of it, which is an increment, a call to the
/// release helper and a branch per read of a reference the object already
/// holds.
///
/// What keeps the object alive across the call is `borrows`: `through_borrows`
/// extends an owner's live range to cover every read of what was borrowed out
/// of it, so the object's release lands after the last use of the field
/// rather than before it.
///
/// Every definition of the borrow has to be one of these loads. A local that
/// is also assigned from anywhere else holds something this cannot account
/// for, and `close_borrow_group` takes out whatever is stored rather than
/// read.
fn mark_held_field_borrows(body: &mut Body, slots: &Slots) {
    // The same two guards the parameter form carries, for the same reasons: a
    // constructor may replace a field after an earlier read of it, and a
    // coroutine's locals cross a suspension this cannot reason about.
    if body.name.ends_with(".ctor")
        || body.is_async || body.is_generator || body.coroutine.is_some()
    {
        return;
    }
    let written = written_locals(body);
    let holds = |body: &Body, l: LocalId| -> bool {
        let d = &body.locals[l as usize];
        counted(body, l) && !written.contains(&l) && !d.boxed && !d.cell && !d.on_stack
    };
    let eligible = |l: LocalId| -> bool {
        let d = &body.locals[l as usize];
        !d.borrowed && !d.boxed && !d.cell && !d.on_stack && !body.params.contains(&l)
    };
    // Every definition of each local: the frozen-field loads, by the local
    // they read the field off, and everything else.
    let mut base_of: Vec<Option<LocalId>> = vec![None; body.locals.len()];
    let mut loads: Vec<u32> = vec![0; body.locals.len()];
    let mut others: Vec<u32> = vec![0; body.locals.len()];
    for blk in &body.blocks {
        for st in &blk.stmts {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            match rv {
                RValue::Use(Operand::Const(Const::Undef | Const::Null)) => {}
                RValue::Load(Place::Field { base, index, owner: FieldOwner::Class(c) })
                    if holds(body, *base) && slots.frozen_field(c, *index) =>
                {
                    loads[*l as usize] += 1;
                    match base_of[*l as usize] {
                        Some(b) if b != *base => others[*l as usize] += 1,
                        _ => base_of[*l as usize] = Some(*base),
                    }
                }
                _ => others[*l as usize] += 1,
            }
        }
        if let Term::Call { dest: Some(Place::Local(l)), .. }
        | Term::Await { dest: Some(Place::Local(l)), .. } = &blk.term
        {
            others[*l as usize] += 1;
        }
    }
    let seeds: HashSet<LocalId> = (0..body.locals.len() as LocalId)
        .filter(|&l| {
            loads[l as usize] > 0 && others[l as usize] == 0 && eligible(l) && counted(body, l)
        })
        .collect();
    if seeds.is_empty() {
        return;
    }
    let group = {
        let defs = copy_defs(body);
        let group = close_borrow_group(body, &defs, seeds, eligible);
        // A copy of the borrow borrows what the load did, so the owner is
        // held over its reads as well.
        group
            .into_iter()
            .filter_map(|l| {
                let base = base_of[l as usize].or_else(|| {
                    defs[l as usize].iter().find_map(|d| match d {
                        CopyDef::Copy(m) => base_of[*m as usize],
                        _ => None,
                    })
                })?;
                Some((l, base))
            })
            .collect::<Vec<_>>()
    };
    for (l, base) in group {
        body.locals[l as usize].borrowed = true;
        body.locals[l as usize].borrows = Some(base);
    }
}

/// A local read out of a class field the program writes after construction,
/// borrowed from the object for as long as nothing could write that field.
///
/// `mark_frozen_field_borrows` and `mark_held_field_borrows` need a field no
/// method writes, because their borrow lasts as long as the object does. A
/// field `close()` clears, as `ImageBitmap`'s handle is, can still be read
/// without a reference where the value is dead before anything could replace
/// it: wherever it is live there is no call but a lookup, no store into a
/// field of any object, and no assignment to the local holding the object.
/// `drawImage` asked whether that handle was null, and the question cost an
/// increment and a release per sprite.
///
/// The object has to outlive the value too. A local that counts it is held
/// over the value's reads by `borrows`; a parameter the body never assigns,
/// or a narrowing of one, is the caller's for the whole call. An object held
/// any other way, an element borrowed out of an array for a stretch of its
/// own, is refused rather than reasoned about, which is why this runs after
/// every other borrow has been decided.
fn mark_field_region_borrows(body: &mut Body, fx: &crate::effects::Effects) {
    if body.name.ends_with(".ctor")
        || body.is_async || body.is_generator || body.coroutine.is_some()
    {
        return;
    }
    let written = written_locals(body);
    let eligible = |l: LocalId| -> bool {
        let d = &body.locals[l as usize];
        !d.borrowed && !d.boxed && !d.cell && !d.on_stack && !body.params.contains(&l)
            && counted(body, l)
    };
    // The one object every definition of a seed reads its field off.
    let mut base_of: Vec<Option<LocalId>> = vec![None; body.locals.len()];
    let mut others: Vec<u32> = vec![0; body.locals.len()];
    for blk in &body.blocks {
        for st in &blk.stmts {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            match rv {
                RValue::Use(Operand::Const(Const::Undef | Const::Null)) => {}
                RValue::Load(Place::Field { base, owner: FieldOwner::Class(_), .. }) => {
                    match base_of[*l as usize] {
                        Some(b) if b != *base => others[*l as usize] += 1,
                        _ => base_of[*l as usize] = Some(*base),
                    }
                }
                _ => others[*l as usize] += 1,
            }
        }
        if let Some(l) = terminator_writes(&blk.term) {
            others[l as usize] += 1;
        }
    }
    let defs = copy_defs(body);
    let live_out = live_out_sets(body);
    let mut taken: HashSet<LocalId> = HashSet::default();
    let mut marked: Vec<(LocalId, LocalId)> = Vec::new();
    for seed in 0..body.locals.len() as LocalId {
        let Some(base) = base_of[seed as usize] else { continue };
        if others[seed as usize] != 0 || !eligible(seed) || taken.contains(&seed)
            || !holds_the_object(body, base, &written)
        {
            continue;
        }
        // Every name the value is copied into, where that name holds nothing
        // else.
        let mut group: HashSet<LocalId> = HashSet::default();
        group.insert(seed);
        let mut changed = true;
        while changed {
            changed = false;
            for (l, ds) in defs.iter().enumerate() {
                let l = l as LocalId;
                if group.contains(&l) || taken.contains(&l) || !eligible(l) {
                    continue;
                }
                let mut copies = false;
                let only = ds.iter().all(|d| match d {
                    CopyDef::Copy(m) if group.contains(m) => {
                        copies = true;
                        true
                    }
                    CopyDef::Undef | CopyDef::Null => true,
                    _ => false,
                });
                if only && copies {
                    group.insert(l);
                    changed = true;
                }
            }
        }
        if !field_region_holds(body, &group, base, &live_out, false, fx) {
            continue;
        }
        for &l in &group {
            taken.insert(l);
            marked.push((l, base));
        }
    }
    for (l, base) in marked {
        body.locals[l as usize].borrowed = true;
        body.locals[l as usize].borrows = Some(base);
    }
}

/// A walk up a chain of fields, `for (n = start; n; n = n.parent)`, borrowed
/// from the object it started at.
///
/// `mark_field_region_borrows` wants every definition of a local read off one
/// object, and a walk reads each step off the step before, so every link paid
/// an increment and a release: `getSourceFileOfNode` and the conditional-type
/// walk in `getTypeFromTypeNode` spent all of their counting there. The value
/// in each local is held by a field of the value before it, back to the
/// object the walk began at, so while no field is written and nothing but a
/// lookup is called anywhere one of them is live, every value the walk can
/// name is still held: the root by the frame, each link by the link before.
///
/// The group is the locals defined only by a class field read off a member or
/// off one root, a copy of a member, or a null, closed over all three; the
/// root is an object the frame holds, as `holds_the_object` says, and every
/// member borrows it so that it is live wherever they are.
///
/// A parameter the body reassigns from its own fields is the same walk with
/// the caller holding the root: `if (isFresh(source)) source =
/// source.regularType` in `isTypeRelatedTo` left `source` and `target`
/// counted, an increment each on entry and a release each on the way out of
/// one of a checker's hottest functions. The value it arrived with is the
/// caller's for the whole call, so such a group borrows nothing in the frame.
fn mark_chain_borrows(body: &mut Body, fx: &crate::effects::Effects) {
    if body.name.ends_with(".ctor")
        || body.is_async || body.is_generator || body.coroutine.is_some()
    {
        return;
    }
    let written = written_locals(body);
    // A root no local names: the value a reassigned parameter arrived with.
    const CALLER: LocalId = LocalId::MAX;
    let eligible = |l: LocalId| -> bool {
        let d = &body.locals[l as usize];
        !d.borrowed && !d.boxed && !d.cell && !d.on_stack
            && (!body.params.contains(&l) || written.contains(&l))
            && counted(body, l)
    };
    #[derive(Clone, Copy)]
    enum Def {
        Load(LocalId),
        Copy(LocalId),
        Null,
    }
    let n = body.locals.len();
    let mut defs: Vec<Vec<Def>> = vec![Vec::new(); n];
    let mut other = vec![false; n];
    for blk in &body.blocks {
        for st in &blk.stmts {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            let d = match rv {
                RValue::Use(Operand::Const(Const::Undef | Const::Null)) => Some(Def::Null),
                RValue::Load(Place::Field { base, owner: FieldOwner::Class(_), .. }) => Some(Def::Load(*base)),
                RValue::Use(o) => match o.place() {
                    Some(Place::Local(m)) => Some(Def::Copy(*m)),
                    _ => None,
                },
                RValue::Load(Place::Local(m)) => Some(Def::Copy(*m)),
                _ => None,
            };
            match d {
                Some(d) => defs[*l as usize].push(d),
                None => other[*l as usize] = true,
            }
        }
        if let Some(l) = terminator_writes(&blk.term) {
            other[l as usize] = true;
        }
    }
    // The candidates: eligible, defined only in the three ways, and reading at
    // least one field so that a group is a walk and not a copy.
    let mut member: Vec<bool> = (0..n as LocalId)
        .map(|l| eligible(l) && !other[l as usize] && !defs[l as usize].is_empty())
        .collect();
    // What lies outside a candidate's definitions has to be its one root.
    let mut root: Vec<Option<LocalId>> = vec![None; n];
    let mut changed = true;
    while changed {
        changed = false;
        for l in 0..n {
            if !member[l] {
                continue;
            }
            let mut ok = true;
            let mut outside: Option<LocalId> =
                body.params.contains(&(l as LocalId)).then_some(CALLER);
            for d in &defs[l] {
                let from = match *d {
                    Def::Load(b) | Def::Copy(b) => b,
                    Def::Null => continue,
                };
                if member[from as usize] {
                    continue;
                }
                if !holds_the_object(body, from, &written) || outside.is_some_and(|o| o != from) {
                    ok = false;
                    break;
                }
                outside = Some(from);
            }
            if !ok {
                member[l] = false;
                changed = true;
                continue;
            }
            root[l] = outside;
        }
    }
    // Members joined by a definition are one group, and a group has one root.
    let mut group_of: Vec<Option<usize>> = vec![None; n];
    let mut groups: Vec<(HashSet<LocalId>, Option<LocalId>, bool)> = Vec::new();
    for start in 0..n {
        if !member[start] || group_of[start].is_some() {
            continue;
        }
        let id = groups.len();
        let mut set: HashSet<LocalId> = HashSet::default();
        let mut todo = vec![start as LocalId];
        let mut the_root: Option<LocalId> = None;
        let mut mixed = false;
        let mut loads = false;
        while let Some(l) = todo.pop() {
            if !set.insert(l) {
                continue;
            }
            group_of[l as usize] = Some(id);
            if let Some(r) = root[l as usize] {
                if the_root.is_some_and(|t| t != r) {
                    mixed = true;
                }
                the_root = Some(r);
            }
            for d in &defs[l as usize] {
                match *d {
                    Def::Load(b) => {
                        loads = true;
                        if member[b as usize] { todo.push(b); }
                    }
                    Def::Copy(b) => if member[b as usize] { todo.push(b) },
                    Def::Null => {}
                }
            }
            for (m, ds) in defs.iter().enumerate() {
                if member[m] && ds.iter().any(|d| matches!(*d, Def::Load(b) | Def::Copy(b) if b == l)) {
                    todo.push(m as LocalId);
                }
            }
        }
        groups.push((set, the_root, !mixed && loads));
    }
    let live_out = live_out_sets(body);
    let mut marked: Vec<(LocalId, LocalId)> = Vec::new();
    for (set, the_root, ok) in groups {
        let Some(r) = the_root else { continue };
        if !ok {
            continue;
        }
        if field_region_holds(body, &set, r, &live_out, true, fx) {
            marked.extend(set.into_iter().map(|l| (l, r)));
            continue;
        }
        // The walk without the reads hanging off it. A member nothing else is
        // defined from is a field read for a question, `t.fresh === t`, and
        // not a step of the walk, and its field is one more a call has to
        // leave alone: `freshOf` writing `fresh` ended a walk up `regular`.
        // Such a read is a field read off a member, which the walk allows.
        let feeds = |l: LocalId| {
            set.iter().any(|&m| defs[m as usize].iter().any(|d| matches!(*d, Def::Load(b) | Def::Copy(b) if b == l)))
        };
        let walk: HashSet<LocalId> =
            set.iter().copied().filter(|&l| body.params.contains(&l) || feeds(l)).collect();
        let loads = walk.iter().any(|&l| defs[l as usize].iter().any(|d| matches!(d, Def::Load(_))));
        if loads && walk.len() < set.len() && field_region_holds(body, &walk, r, &live_out, true, fx) {
            marked.extend(walk.into_iter().map(|l| (l, r)));
        }
    }
    for (l, r) in marked {
        body.locals[l as usize].borrowed = true;
        body.locals[l as usize].borrows = (r != CALLER).then_some(r);
    }
}

/// Whether the object in `base` stays alive over any stretch in which the body
/// does not assign `base`: a local counting it, a parameter the body never
/// assigns, or a chain of narrowings and copies of one, which is what
/// `mark_sum_borrows` borrows for the whole call.
fn holds_the_object(body: &Body, base: LocalId, written: &HashSet<LocalId>) -> bool {
    let d = &body.locals[base as usize];
    if d.boxed || d.cell || d.on_stack {
        return false;
    }
    let param = |l: LocalId| {
        let d = &body.locals[l as usize];
        body.params.contains(&l) && !written.contains(&l) && !d.boxed && !d.cell
    };
    if param(base) || (!d.borrowed && counted(body, base)) {
        return true;
    }
    let Some(root) = d.borrows else { return false };
    if !param(root) {
        return false;
    }
    let mut seen: HashSet<LocalId> = HashSet::default();
    let mut todo = vec![base];
    while let Some(l) = todo.pop() {
        if l == root || !seen.insert(l) {
            continue;
        }
        for blk in &body.blocks {
            for st in &blk.stmts {
                let StmtKind::Assign(Place::Local(t), rv) = &st.kind else { continue };
                if *t != l {
                    continue;
                }
                match rv {
                    RValue::Use(Operand::Const(Const::Undef)) => {}
                    RValue::SumGet { value: o, .. } | RValue::SumRetag { value: o, .. }
                    | RValue::Use(o) => match o.place() {
                        Some(Place::Local(from)) => todo.push(*from),
                        _ => return false,
                    },
                    _ => return false,
                }
            }
            if terminator_writes(&blk.term) == Some(l) {
                return false;
            }
        }
    }
    true
}

/// Whether nothing that could replace a field runs anywhere a member of
/// `group` is live, and every read of one keeps nothing.
fn field_region_holds(
    body: &Body,
    group: &HashSet<LocalId>,
    base: LocalId,
    live_out: &HashMap<BlockId, HashSet<LocalId>>,
    escapes: bool,
    fx: &crate::effects::Effects,
) -> bool {
    let in_group = |l: &LocalId| group.contains(l);
    // The fields the group was read through: a call whose summary writes none
    // of them, and moves nothing in, leaves every value the group names where
    // it was. The object they were read off is the frame's either way, so no
    // call can let it go.
    let mut keys: Vec<crate::effects::FieldKey> = Vec::new();
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(l), RValue::Load(Place::Field { owner, index, .. })) = &st.kind
                && group.contains(l)
            {
                let k = fx.field_key(owner, *index);
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
        }
    }
    let call_leaves = |func: &Callee, args: &[Operand]| -> bool {
        if args.iter().any(|o| matches!(o, Operand::Move(_))) {
            return false;
        }
        let summary = fx.of_call(body, func, args);
        !summary.all && !keys.iter().any(|k| summary.may(&crate::effects::Effect::Field(k.clone())))
    };
    let statement_leaves = |k: &StmtKind| match k {
        StmtKind::Assign(_, RValue::Call { func, args }) | StmtKind::Eval(RValue::Call { func, args }) => call_leaves(func, args),
        _ => false,
    };
    // Only whether some member is live is ever asked, so only the members
    // are followed.
    let members: Vec<LocalId> = group.iter().copied().collect();
    for (bi, blk) in body.blocks.iter().enumerate() {
        let mut live: HashSet<LocalId> = match live_out.get(&(bi as BlockId)) {
            Some(out) => members.iter().copied().filter(|l| out.contains(l)).collect(),
            None => HashSet::default(),
        };
        let ends = terminator_reads(&blk.term);
        let read = ends.iter().any(in_group);
        match &blk.term {
            // A branch on the value keeps nothing. A call may write the
            // field whether it is handed the value or the value is live
            // across it, and a return or a throw keeps what it names.
            Term::Goto(_) | Term::If { .. } | Term::Switch { .. } | Term::Unreachable
            | Term::Resume | Term::Park => {}
            // Unless the value may leave with an increment of its own, which
            // `rewrite_block` gives a borrow a return or a throw names.
            Term::Return(_) | Term::Throw { .. } => {
                if read && !escapes {
                    return false;
                }
            }
            Term::Call { func, args, dest, .. } => {
                let into_group = matches!(dest, Some(Place::Local(d)) if group.contains(d));
                if (read || !live.is_empty()) && (into_group || !call_leaves(func, args)) {
                    return false;
                }
            }
            Term::Await { .. } | Term::Yield { .. } => {
                if read || !live.is_empty() {
                    return false;
                }
            }
        }
        if let Some(w) = terminator_writes(&blk.term) {
            live.remove(&w);
        }
        live.extend(ends.into_iter().filter(in_group));
        let last = blk.stmts.len();
        for (si, st) in blk.stmts.iter().enumerate().rev() {
            let (reads, writes) = statement_effects(&st.kind);
            // A runtime helper the block ends unreachable after never comes
            // back: it throws or exits, building nothing but its error first,
            // which is `!` on an absent value and writes no field.
            let traps = si + 1 == last
                && matches!(blk.term, Term::Unreachable)
                && matches!(&st.kind, StmtKind::Eval(RValue::Call { func: Callee::Runtime(_), .. }));
            if !live.is_empty() && !traps && replaces_a_field(&st.kind, base, &keys, fx) && !statement_leaves(&st.kind) {
                return false;
            }
            // A store into another field of a member lets go of what that
            // field held, which no member was read through.
            let other_field = matches!(&st.kind,
                StmtKind::Assign(Place::Field { base: b, owner: owner @ FieldOwner::Class(_), index }, rv)
                    if group.contains(b) && !keys.contains(&fx.field_key(owner, *index)) && !rvalue_touches(rv, &members));
            if reads.iter().any(in_group) && !traps && !other_field && !field_borrow_use_is_safe(&st.kind, group) && !statement_leaves(&st.kind) {
                return false;
            }
            if let Some(w) = writes {
                live.remove(&w);
            }
            live.extend(reads.into_iter().filter(in_group));
        }
    }
    true
}

/// A statement that could write a field of the object a borrow was read off,
/// or let the object go: a call that is not a lookup, a store into any
/// field, and an assignment to the local holding the object.
fn replaces_a_field(k: &StmtKind, base: LocalId, keys: &[crate::effects::FieldKey], fx: &crate::effects::Effects) -> bool {
    if statement_calls(k) && !readonly_call(k) {
        return true;
    }
    match k {
        // Another class's field, or another field of this one, is another
        // slot: what it held going is no reference the group was read
        // through. A structural layout may be read under another view, so
        // any store into one is the field as far as this can tell.
        StmtKind::Assign(Place::Field { owner: owner @ FieldOwner::Class(_), index, .. }, _) => {
            keys.contains(&fx.field_key(owner, *index))
        }
        StmtKind::Assign(Place::Field { .. }, _) => true,
        StmtKind::Assign(Place::Local(w), _) => *w == base,
        StmtKind::Assign(_, RValue::NapiCall(_) | RValue::NapiNew(_))
        | StmtKind::Eval(RValue::NapiCall(_) | RValue::NapiNew(_)) => true,
        _ => false,
    }
}

/// The reads a field borrow may be put to: a copy into another name for the
/// same borrow, and the questions that keep nothing. A field of the value,
/// its class, its tag, its length, a comparison, and a lookup.
fn field_borrow_use_is_safe(k: &StmtKind, group: &HashSet<LocalId>) -> bool {
    let member = |o: &Operand| o.local().is_some_and(|l| group.contains(&l));
    match k {
        StmtKind::Assign(Place::Local(q), RValue::Use(o)) if member(o) => group.contains(q),
        StmtKind::Assign(Place::Local(_), rv) => match rv {
            RValue::Load(Place::Field { base, .. }) => group.contains(base),
            RValue::IsInstance { .. } | RValue::UnionTag { .. } | RValue::SumTag(_)
            | RValue::Len(_) => true,
            // A concatenation takes a reference of its own to whatever part
            // of the result it keeps.
            RValue::Binary(op, _, _) => matches!(
                op,
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Concat
            ),
            _ => readonly_call(k),
        },
        _ => readonly_call(k),
    }
}

/// What each local is assigned from, for the passes that follow a borrow
/// through the copies of it: the global it reads, another local it copies,
/// the null a counted local starts as, or something else.
#[derive(Clone, Copy, PartialEq)]
enum CopyDef<'a> {
    Global(&'a str),
    Copy(LocalId),
    Undef,
    /// A `null` literal, which owns nothing and so joins a borrow rather than
    /// ending it.
    Null,
    /// A value in read-only memory, whose count is zero for the whole run: a
    /// string literal, or the discriminant a union's tag names. Nothing holds
    /// one and nothing can free one, so it joins any borrow as a null does.
    Persistent,
    Other,
}

fn copy_defs(body: &Body) -> Vec<Vec<CopyDef<'_>>> {
    let mut defs: Vec<Vec<CopyDef>> = vec![Vec::new(); body.locals.len()];
    for blk in &body.blocks {
        for st in &blk.stmts {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            if let Some(Place::Local(m)) = sum_view(body, rv).and_then(|o| o.place()) {
                defs[*l as usize].push(CopyDef::Copy(*m));
                continue;
            }
            defs[*l as usize].push(match rv {
                RValue::Load(Place::Global(g)) => CopyDef::Global(g.as_str()),
                RValue::Load(Place::Local(m)) => CopyDef::Copy(*m),
                RValue::Use(Operand::Const(Const::Undef)) => CopyDef::Undef,
                RValue::Use(Operand::Const(Const::Null)) => CopyDef::Null,
                RValue::Use(Operand::Const(Const::Str(_))) | RValue::UnionTag { .. } => CopyDef::Persistent,
                // A literal or a singleton under a tag is still the literal or
                // the singleton, the tag being the word's low bits: the event
                // name `emit("data", ...)` hands an emitter typed by an event
                // map, once a chunk. A described box around one is an
                // allocation of its own, as a module word put in an `unknown`
                // is.
                RValue::SumNew { slot: crate::ty::SumSlot::Ptr, value: Operand::Const(Const::Str(_)), .. }
                | RValue::SumNew { slot: crate::ty::SumSlot::Null | crate::ty::SumSlot::Bool, .. } => CopyDef::Persistent,
                RValue::Use(o) => match o.place() {
                    Some(Place::Local(m)) => CopyDef::Copy(*m),
                    _ => CopyDef::Other,
                },
                _ => CopyDef::Other,
            });
        }
        if let Term::Call { dest: Some(Place::Local(l)), .. }
        | Term::Await { dest: Some(Place::Local(l)), .. } = &blk.term
        {
            defs[*l as usize].push(CopyDef::Other);
        }
    }
    defs
}

/// The borrow a set of seeds is, under every other name the body gives it:
/// a local whose every definition is a copy of one already in the group, or
/// the null a counted local starts as, is the same borrow. Then anything the
/// body keeps rather than reads comes out, and takes with it whatever was in
/// only because it was copied there, since a borrow that outlives the call
/// is the one thing this cannot allow.
fn close_borrow_group(
    body: &Body,
    defs: &[Vec<CopyDef<'_>>],
    seeds: HashSet<LocalId>,
    eligible: impl Fn(LocalId) -> bool,
) -> HashSet<LocalId> {
    let mut group = seeds;
    if group.is_empty() {
        return group;
    }
    let n = body.locals.len() as LocalId;
    let mut changed = true;
    while changed {
        changed = false;
        for l in 0..n {
            if group.contains(&l) || !eligible(l) || defs[l as usize].is_empty() {
                continue;
            }
            let joins = defs[l as usize].iter().all(|d| match d {
                CopyDef::Undef | CopyDef::Null | CopyDef::Persistent => true,
                CopyDef::Copy(m) => group.contains(m),
                _ => false,
            });
            if joins {
                group.insert(l);
                changed = true;
            }
        }
    }
    loop {
        let kept = retained_locals(body, &group);
        let bad: Vec<LocalId> = group.iter().copied().filter(|l| kept.contains(l)).collect();
        if bad.is_empty() {
            return group;
        }
        for l in bad {
            group.remove(&l);
        }
        if group.is_empty() {
            return group;
        }
    }
}
