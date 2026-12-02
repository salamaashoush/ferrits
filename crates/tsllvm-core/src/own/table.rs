//! What every operation does with the references it is handed, and how each
//! type is counted. One place, read by every pass that reasons about
//! ownership.

use rustc_hash::FxHashMap as HashMap;

use crate::ty::Ty;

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
    /// and the emitter's element operations are handed. Tests run several
    /// compilations at once, so it is per thread (`infer::analyze` replaces it
    /// at the start of each), and parallel compilation stages snapshot it via
    /// [`native_classes_handle`] and install it on worker threads via
    /// [`with_native_classes`].
    static NATIVE_CLASSES: std::cell::RefCell<std::sync::Arc<HashMap<String, Ty>>> =
        std::cell::RefCell::new(std::sync::Arc::new(HashMap::default()));
}

/// The runtime type a class extends, where it extends one.
pub fn native_base(class: &str) -> Option<Ty> {
    NATIVE_CLASSES.with(|n| n.borrow().get(class).cloned())
}

/// Every class over a runtime value this compilation declares, replacing
/// whatever the last one on this thread declared.
pub(crate) fn set_native_classes(classes: HashMap<String, Ty>) {
    NATIVE_CLASSES.with(|n| *n.borrow_mut() = std::sync::Arc::new(classes));
}

/// Cheap O(1) handle to the current thread's native-class table for
/// propagating into scoped parallel worker threads.
pub fn native_classes_handle() -> std::sync::Arc<HashMap<String, Ty>> {
    NATIVE_CLASSES.with(|n| std::sync::Arc::clone(&n.borrow()))
}

/// Runs `f` on the current thread with `classes` installed as the thread's
/// native-class table, restoring the previous table on return or unwind.
pub fn with_native_classes<R>(
    classes: std::sync::Arc<HashMap<String, Ty>>,
    f: impl FnOnce() -> R,
) -> R {
    struct Guard(Option<std::sync::Arc<HashMap<String, Ty>>>);
    impl Drop for Guard {
        fn drop(&mut self) {
            if let Some(prev) = self.0.take() {
                NATIVE_CLASSES.with(|n| *n.borrow_mut() = prev);
            }
        }
    }
    let prev = NATIVE_CLASSES.with(|n| std::mem::replace(&mut *n.borrow_mut(), classes));
    let _guard = Guard(Some(prev));
    f()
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
