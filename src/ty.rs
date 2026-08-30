/// The TypeScript-level type. This is what `tsc` would say.
#[derive(Clone, PartialEq, Eq, Debug, Hash)]
pub enum Ty {
    Num,
    Bool,
    Str,
    Void,
    /// The type of the `null` literal.
    Null,
    /// The type of the `undefined` literal, and of a missing value.
    Undef,
    /// The type of a `throw`, and of a function that never returns.
    Never,
    Array(Box<Ty>),
    /// A typed array: a fixed-width view over bytes, and the only container
    /// whose elements are never counted. It is a `TsArray` like any other,
    /// with `elem_size` set from `Prim` and no element operations, so the
    /// runtime needs nothing of its own to allocate or release one.
    TypedArray(Prim),
    Class(String),
    /// A structural object type: an `interface`, a type alias for an object
    /// type, or the type of an object literal. The index is into
    /// `Analysis::shapes`, and shapes with identical field lists are shared.
    Shape(u32),
    Fn(Box<FnTy>),
    /// `T | null`, `T | undefined`, or both. `undefined` is the null pointer
    /// and `null` is a distinct singleton address, so `x === null` and
    /// `x === undefined` give the answers JavaScript gives. Pointer-shaped `T`
    /// costs nothing; `number | null` is boxed, there being no spare bit
    /// pattern in a double.
    Opt(Box<Ty>, Nullish),
    Map(Box<Ty>, Box<Ty>),
    Set(Box<Ty>),
    Promise(Box<Ty>),
    /// What `Map.keys()`, `Set.values()` and friends return. It is iterable
    /// and has `next()`, but deliberately has no array methods, because in
    /// JavaScript calling `.join()` on one is a TypeError.
    Iter(Box<Ty>),
    /// A fixed-length heterogeneous list, e.g. `[string, number]`.
    Tuple(Vec<Ty>),
    /// A string literal type: `"fulfilled"`. Held exactly as a `string` is, so
    /// it costs nothing at run time; what it buys is that the set of values is
    /// known, which is what makes a discriminated union decidable.
    StrLit(String),
    /// A union of string literal types: `"fulfilled" | "rejected"`. Also just a
    /// string at run time. Kept as its own type rather than widened to `string`
    /// because widening would accept `"anything"`, which `tsc` rejects, and a
    /// divergence that accepts too much is still a divergence.
    ///
    /// The members are sorted and deduplicated, so two spellings of the same
    /// union are the same type.
    StrSet(Vec<String>),
    /// A discriminated union of object shapes, tagged by a field whose type is
    /// a string literal in every member. The index is into `Analysis::unions`.
    ///
    /// A value is a pointer to one of the member layouts, and which one it is
    /// lives in the `kind` word of the eight bytes before it, next to the
    /// count. Nothing but a member of a union pays for that: an ordinary shape
    /// is allocated exactly as it was.
    Union(u32),
    /// What a `function*` returns: a suspended state machine that hands back
    /// one value per `next()`. Unlike `Iter`, which is a snapshot the runtime
    /// already built, this is lazy and may never end.
    Gen(Box<Ty>),
    /// What an `async function*` returns. The same state machine, suspending
    /// at `await` as well as at `yield`, so a step is a promise rather than a
    /// value and the scheduler drives the gaps between yields.
    AsyncGen(Box<Ty>),
    /// A console: the pair of streams it writes to, and the group depth it
    /// keeps. The global `console` is one of these over descriptors 1 and 2,
    /// and `new Console(out, err)` is another; both run the same code, which
    /// is what node does rather than keeping a second implementation for the
    /// global one.
    Console,
    /// A standard descriptor, as the stream object node exposes.
    ///
    /// One type for all three rather than node's three classes, which differ
    /// by what the descriptor happens to be connected to: `tty.WriteStream`
    /// for a terminal, `Socket` for a pipe, `SyncWriteStream` for a file. A
    /// program cannot know which it has before it runs, so the split buys
    /// nothing here and the properties that only one of them carries answer
    /// `undefined` instead, which is what reading them through a pipe does in
    /// node too.
    Stdio,
    /// An instant, as the epoch millisecond the specification calls
    /// `[[DateValue]]`. Counted and heap-allocated rather than an unboxed
    /// double, because JavaScript compares two dates by identity:
    /// `new Date(0) === new Date(0)` is false, and a double cannot be two
    /// things. The calendar over it is arithmetic in `runtime/date.c` and the
    /// zone is the operating system's, which is the table node reads too.
    Date,
    /// What `stat` answers: a `struct stat`'s fields as the numbers node
    /// exposes, and the mode tests over them. Counted, and built by the
    /// completion on the loop thread like any other value a pool thread's work
    /// produces.
    Stats,
    /// An open descriptor with an owner. `open` answers one, `close` gives the
    /// descriptor back, and dropping the last reference closes it too, so a
    /// handle cannot outlive its file the way a bare number can.
    FileHandle,
    /// A connected socket, and the listening socket that answers them.
    ///
    /// Two types over one runtime object, exactly as `AbortController` and
    /// `AbortSignal` are: what may be asked of a listener and what may be
    /// asked of a connection do not overlap, and nothing at run time tells
    /// them apart. The distinction is the type checker's, which is what makes
    /// `listener.read()` an error naming it rather than a read of the
    /// backlog.
    Socket,
    Listener,
    /// The Web-standard HTTP surface: what `serve` answers, what a handler is
    /// given, what it answers, and the field list either of those carries.
    ///
    /// `Request` and `Response` are one runtime object under two types for the
    /// same reason `Socket` and `Listener` are: a method and a target belong to
    /// one and a status to the other, and nothing else about them differs
    /// enough to be worth two layouts. What the split buys is that
    /// `response.method` does not compile.
    Server,
    Request,
    Response,
    Headers,
    /// The Encoding Standard's pair, which WinterTC's Minimum Common API
    /// requires. One runtime object under two types again: neither holds
    /// anything a decode does not, and what the split buys is that
    /// `encoder.decode(b)` does not compile.
    TextDecoder,
    TextEncoder,
    /// A `ReadableStream<T>`, which WinterTC requires and which four surfaces
    /// are defined in terms of: `Request.body` and `Response.body`, the
    /// encoding streams, `fetch`, and TC55's `Socket`.
    ///
    /// Its own type rather than a reuse of `AsyncGen`, which it steps like and
    /// is otherwise nothing like: a stream has `getReader`, `cancel`, `locked`,
    /// `tee` and `pipeTo`, and `Response.body` has to *be* a `ReadableStream`
    /// by name for a program that asks. What the two do share is the pair
    /// `for await` lowers to, a promise per step and a question about whether
    /// it was the last, so the loop is an arm in a match rather than a second
    /// lowering.
    ReadableStream(Box<Ty>),
    /// The reader a stream is locked to. An object of its own rather than the
    /// stream under a second type, which is what `Socket` and `Listener` are:
    /// what the second object buys is that a reader which has given its lock
    /// back is finished, and using it again is a `TypeError` rather than a read
    /// that happens to work because the stream never stopped being itself.
    StreamReader(Box<Ty>),
    /// The controller a program's own stream is filled through, which is the
    /// stream under a second type the way `Socket` and `Listener` are: nothing
    /// at run time tells them apart, and what the split buys is that
    /// `controller.getReader()` does not compile.
    StreamController(Box<Ty>),
    /// A `WritableStream<T>`, and the writer that holds its lock. The same
    /// argument from the other end of a pipe: a sink is asked for one chunk at
    /// a time and `desiredSize` is what says whether it wants another.
    ///
    /// The writer is an object of its own for the reason the reader is: one
    /// that has given its lock back is finished with, and using it again is a
    /// `TypeError` rather than a write that happens to work.
    WritableStream(Box<Ty>),
    StreamWriter(Box<Ty>),
    /// The controller a sink is handed, which is the writable under a second
    /// type exactly as a readable's controller is the readable.
    ///
    /// It carries no chunk type because the standard's own does not: `error`
    /// and `signal` are the whole of it, and neither mentions what is written.
    WritableController,
    /// A `TransformStream<In, Out>`: a writable half whose chunks come out of a
    /// readable half, whatever the transformer did with them on the way.
    ///
    /// Its two type arguments are what `pipeThrough` reads: a
    /// `ReadableStream<In>` piped through one answers a `ReadableStream<Out>`,
    /// which is a return type that depends on an argument and so is the one
    /// stream member the table cannot spell.
    TransformStream(Box<Ty>, Box<Ty>),
    /// What a transformer enqueues through, which is the readable half under a
    /// second type. `terminate` is that half's `close` and the other three
    /// members are its controller's, so there is no object here of its own.
    TransformController(Box<Ty>),
    /// The Encoding Standard's two streams, which are a `TransformStream` at
    /// run time and not one by name: `TextDecoderStream` also answers
    /// `encoding`, `fatal` and `ignoreBOM`, which are the decoder's own.
    TextDecoderStream,
    TextEncoderStream,
    /// The WHATWG `URL` and the query it carries, which WinterTC requires and
    /// which a handler cannot route without.
    ///
    /// The two are one object each and the link between them is observable:
    /// `u.searchParams` is the same object every time and mutating it rewrites
    /// the URL's query, so they are not two types over one value the way
    /// `Socket` and `Listener` are.
    Url,
    SearchParams,
    /// `T` or a promise of it, which is what a handler may answer.
    ///
    /// It exists only in `src/api/`, as the return of a callback the table
    /// declares, and no source syntax produces one. What it buys is that
    /// `serve` accepts both `(req) => Response` and the `async` form without
    /// the table needing two signatures for one name, and without the
    /// runtime being told: a `Request` and a `Response` carry a kind word, so
    /// the call site can see which came back.
    ///
    /// A general `A | B` would subsume it and is a much larger thing. This is
    /// the same kind of special-cased union `Opt` and `StrSet` already are.
    Awaitable(Box<Ty>),
    /// `AbortController` and the `AbortSignal` it owns. Two types and one
    /// object: `.signal` is the identity, and nothing at run time tells them
    /// apart, so the distinction is entirely the type checker's.
    Controller,
    Signal,
    /// A scope that owns the tasks started inside it. Leaving the scope waits
    /// for them, and an error in one cancels the rest, so no task outlives the
    /// `taskGroup` that started it.
    Group(Box<Ty>),
}

/// A typed array's element width. It decides how many bytes an element takes
/// and nothing else: what a read produces is a `number` like any other, so
/// `Repr` stays the two cases it has always had.
///
/// The store truncates, which is `ToUint8` exactly, so `a[0] = 300` reads back
/// as 44 the way it does under node without a case for it anywhere.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Prim {
    U8,
}

impl Prim {
    /// The LLVM type of one element in the payload, which is not the type the
    /// value has once loaded.
    pub fn ll(self) -> &'static str {
        match self {
            Prim::U8 => "i8",
        }
    }

    pub fn size(self) -> i64 {
        match self {
            Prim::U8 => 1,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Prim::U8 => "Uint8Array",
        }
    }

    pub fn from_name(n: &str) -> Option<Prim> {
        match n {
            "Uint8Array" => Some(Prim::U8),
            _ => None,
        }
    }
}

/// Which of `null` and `undefined` a value may be.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Nullish {
    pub null: bool,
    pub undef: bool,
}

impl Nullish {
    pub const NULL: Nullish = Nullish { null: true, undef: false };
    pub const UNDEF: Nullish = Nullish { null: false, undef: true };
    pub const BOTH: Nullish = Nullish { null: true, undef: true };

    pub fn union(self, o: Nullish) -> Nullish {
        Nullish { null: self.null || o.null, undef: self.undef || o.undef }
    }
    pub fn covers(self, o: Nullish) -> bool {
        (!o.null || self.null) && (!o.undef || self.undef)
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Hash)]
pub struct FnTy {
    pub params: Vec<Ty>,
    pub ret: Ty,
}

/// How a `number` is actually held in a machine register.
///
/// TypeScript says `number` and means IEEE-754 double. Most `number`s in real
/// code are integers: loop counters, array indices, lengths, sizes. Holding
/// those as `i64` removes the `fptosi`/`sitofp` round trip on every array
/// index, lets `getelementptr` fold the index arithmetic, and lets LLVM's
/// induction-variable machinery recognise the loop. `Repr` is inferred by a
/// demotion fixpoint in `infer.rs`; it never changes what `Ty` a value has.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, PartialOrd, Ord)]
pub enum Repr {
    Int,
    F64,
}

/// The fixpoint starts at `Int` and only ever demotes, so an unvisited slot
/// begins there.
impl Default for Repr {
    fn default() -> Repr {
        Repr::Int
    }
}

impl Repr {
    pub fn join(self, other: Repr) -> Repr {
        if self == Repr::Int && other == Repr::Int { Repr::Int } else { Repr::F64 }
    }
    pub fn ll(self) -> &'static str {
        match self {
            Repr::Int => "i64",
            Repr::F64 => "double",
        }
    }
}

impl Ty {
    /// True when values of this type are a single pointer, so `T | null` costs
    /// nothing beyond allowing the null pointer.
    pub fn is_ptr(&self) -> bool {
        matches!(
            self,
            Ty::Str
                | Ty::StrLit(_)
                | Ty::StrSet(_)
                | Ty::Union(_)
                | Ty::Array(_)
                | Ty::TypedArray(_)
                | Ty::Class(_)
                | Ty::Shape(_)
                | Ty::Fn(_)
                | Ty::Map(..)
                | Ty::Set(_)
                | Ty::Promise(_)
                | Ty::Iter(_)
                | Ty::Gen(_)
                | Ty::AsyncGen(_)
                | Ty::Controller
                | Ty::Signal
                | Ty::Stats
                | Ty::Date
                | Ty::Stdio
                | Ty::Console
                | Ty::FileHandle
                | Ty::Socket
                | Ty::Listener
                | Ty::Server
                | Ty::Request
                | Ty::Response
                | Ty::Headers
                | Ty::TextDecoder
                | Ty::TextEncoder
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
                | Ty::SearchParams
                | Ty::Awaitable(_)
                | Ty::Group(_)
                | Ty::Tuple(_)
                | Ty::Null
                | Ty::Undef
        )
    }

    pub fn ll(&self) -> &'static str {
        match self {
            Ty::Num => "double",
            Ty::Bool => "i1",
            Ty::Void => "void",
            Ty::Never => "void",
            _ => "ptr",
        }
    }

    /// LLVM type once representation selection has run.
    pub fn ll_repr(&self, r: Repr) -> &'static str {
        match self {
            Ty::Num => r.ll(),
            other => other.ll(),
        }
    }

    pub fn layout(&self, r: Repr) -> (u64, u64) {
        match self {
            Ty::Bool => (1, 1),
            Ty::Void | Ty::Never => (0, 1),
            Ty::Num => match r {
                Repr::Int | Repr::F64 => (8, 8),
            },
            _ => (8, 8),
        }
    }

    /// The element type of an array, if this is one.
    pub fn into_elem(self) -> Option<Ty> {
        match self {
            Ty::Array(e) => Some(*e),
            _ => None,
        }
    }

    pub fn is_num(&self) -> bool {
        matches!(self, Ty::Num)
    }

    /// The type with any string literal type widened to `string`.
    ///
    /// A literal type has every member `string` has, so looking one up goes
    /// through this rather than every lookup site learning about them.
    pub fn widen_lits(&self) -> Ty {
        match self {
            Ty::StrLit(_) | Ty::StrSet(_) => Ty::Str,
            Ty::Opt(t, n) => Ty::Opt(Box::new(t.widen_lits()), *n),
            other => other.clone(),
        }
    }

    /// Strips the nullish part, leaving the underlying type.
    pub fn inner(&self) -> &Ty {
        match self {
            Ty::Opt(t, _) => t,
            other => other,
        }
    }

    pub fn nullish(&self) -> Option<Nullish> {
        match self {
            Ty::Opt(_, n) => Some(*n),
            Ty::Null => Some(Nullish::NULL),
            Ty::Undef => Some(Nullish::UNDEF),
            _ => None,
        }
    }

    pub fn opt_with(self, n: Nullish) -> Ty {
        match self {
            Ty::Null | Ty::Undef => self,
            Ty::Opt(t, m) => Ty::Opt(t, m.union(n)),
            other => Ty::Opt(Box::new(other), n),
        }
    }

    /// `T | undefined`, which is what a missing lookup produces.
    pub fn opt(self) -> Ty {
        self.opt_with(Nullish::UNDEF)
    }

    pub fn is_opt(&self) -> bool {
        self.nullish().is_some()
    }

    /// Whether a value of type `self` can be used where `want` is expected.
    /// Deliberately narrow: no structural subtyping, no numeric widening.
    pub fn assignable_to(&self, want: &Ty) -> bool {
        if self == want || *self == Ty::Never {
            return true;
        }
        match (self, want) {
            (Ty::Null, w) => w.nullish().is_some_and(|n| n.null),
            (Ty::Undef, w) => w.nullish().is_some_and(|n| n.undef),
            // A literal string is a `string`, and one of a set of them.
            // Nothing goes the other way: widening `string` back to a literal
            // would accept every string where one value was meant.
            (Ty::StrLit(_) | Ty::StrSet(_), Ty::Str) => true,
            (Ty::StrLit(a), Ty::StrSet(w)) => w.contains(a),
            (Ty::StrSet(a), Ty::StrSet(w)) => a.iter().all(|m| w.contains(m)),
            (Ty::Opt(s, sn), Ty::Opt(w, wn)) => wn.covers(*sn) && s.assignable_to(w),
            (s, Ty::Opt(w, _)) => s.assignable_to(w),
            // Either the value or a promise of it, which is the whole of what
            // the type means.
            (Ty::Promise(p), Ty::Awaitable(w)) => p.assignable_to(w),
            (s, Ty::Awaitable(w)) => s.assignable_to(w),
            // A function may answer something more specific than the position
            // asks for. That is ordinary return covariance and it is the only
            // direction that is sound: the parameters have to match exactly,
            // because a caller passes what the target's type promised.
            (Ty::Fn(a), Ty::Fn(b)) if a.params == b.params => a.ret.assignable_to(&b.ret),
            _ => false,
        }
    }
}

impl std::fmt::Display for Ty {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Ty::Num => f.write_str("number"),
            Ty::Bool => f.write_str("boolean"),
            Ty::Str => f.write_str("string"),
            Ty::Void => f.write_str("void"),
            Ty::Null => f.write_str("null"),
            Ty::Undef => f.write_str("undefined"),
            Ty::Never => f.write_str("never"),
            Ty::Array(t) => write!(f, "{t}[]"),
            Ty::TypedArray(p) => f.write_str(p.name()),
            Ty::Class(n) => f.write_str(n),
            Ty::Shape(i) => write!(f, "object#{i}"),
            Ty::Opt(t, n) => {
                write!(f, "{t}")?;
                if n.null {
                    f.write_str(" | null")?;
                }
                if n.undef {
                    f.write_str(" | undefined")?;
                }
                Ok(())
            }
            Ty::Map(k, v) => write!(f, "Map<{k}, {v}>"),
            Ty::Set(t) => write!(f, "Set<{t}>"),
            Ty::Promise(t) => write!(f, "Promise<{t}>"),
            Ty::Iter(t) => write!(f, "IterableIterator<{t}>"),
            Ty::Gen(t) => write!(f, "Generator<{t}>"),
            Ty::AsyncGen(t) => write!(f, "AsyncGenerator<{t}>"),
            Ty::Controller => f.write_str("AbortController"),
            Ty::Signal => f.write_str("AbortSignal"),
            Ty::Stats => f.write_str("Stats"),
            Ty::Date => f.write_str("Date"),
            Ty::Stdio => f.write_str("WriteStream"),
            Ty::Console => f.write_str("Console"),
            Ty::FileHandle => f.write_str("FileHandle"),
            Ty::Socket => f.write_str("Socket"),
            Ty::Listener => f.write_str("Listener"),
            Ty::Server => f.write_str("Server"),
            Ty::Request => f.write_str("Request"),
            Ty::Response => f.write_str("Response"),
            Ty::ReadableStream(e) => write!(f, "ReadableStream<{e}>"),
            Ty::StreamReader(e) => write!(f, "ReadableStreamDefaultReader<{e}>"),
            Ty::StreamController(e) => write!(f, "ReadableStreamDefaultController<{e}>"),
            Ty::WritableStream(e) => write!(f, "WritableStream<{e}>"),
            Ty::StreamWriter(e) => write!(f, "WritableStreamDefaultWriter<{e}>"),
            Ty::WritableController => f.write_str("WritableStreamDefaultController"),
            Ty::TransformStream(i, o) => write!(f, "TransformStream<{i}, {o}>"),
            Ty::TransformController(e) => write!(f, "TransformStreamDefaultController<{e}>"),
            Ty::TextDecoderStream => f.write_str("TextDecoderStream"),
            Ty::TextEncoderStream => f.write_str("TextEncoderStream"),
            Ty::Url => f.write_str("URL"),
            Ty::SearchParams => f.write_str("URLSearchParams"),
            Ty::Headers => f.write_str("Headers"),
            Ty::TextDecoder => f.write_str("TextDecoder"),
            Ty::TextEncoder => f.write_str("TextEncoder"),
            Ty::Awaitable(t) => write!(f, "{t} | Promise<{t}>"),
            Ty::Group(t) => write!(f, "TaskGroup<{t}>"),
            Ty::Union(i) => write!(f, "union#{i}"),
            Ty::StrLit(v) => write!(f, "\"{v}\""),
            Ty::StrSet(vs) => {
                for (i, v) in vs.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" | ")?;
                    }
                    write!(f, "\"{v}\"")?;
                }
                Ok(())
            }
            Ty::Tuple(ts) => {
                f.write_str("[")?;
                for (i, t) in ts.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{t}")?;
                }
                f.write_str("]")
            }
            Ty::Fn(ft) => {
                f.write_str("(")?;
                for (i, p) in ft.params.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{p}")?;
                }
                write!(f, ") => {}", ft.ret)
            }
        }
    }
}
