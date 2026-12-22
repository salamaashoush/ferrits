use std::sync::Arc;
/// A variadic heterogeneous tuple `[T0, T1, ...U[]]`.
///
/// Stored at run time as `array` (`Ty::Array(union(T0, T1, U))`) while
/// preserving per-position head types and the trailing rest element type.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OpenTupleTy {
    pub array: Ty,
    pub head: TupleTy,
    pub rest: Ty,
    pub min_len: usize,
}

/// Tuple positions retain optionality separately from their value types.
/// `[number | undefined]` requires one element; `[number?]` also admits none.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Hash, Default)]
pub struct TupleTy(Arc<TupleData>);

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Hash, Default)]
struct TupleData {
    elements: Vec<Ty>,
    required: usize,
}

impl TupleTy {
    pub fn required(elements: Vec<Ty>) -> Self {
        Self(Arc::new(TupleData { required: elements.len(), elements }))
    }

    pub fn push(&mut self, ty: Ty, optional: bool) {
        let data = Arc::make_mut(&mut self.0);
        data.elements.push(ty);
        // A required position after a spread makes preceding optional
        // positions required values which may still contain undefined.
        if !optional { data.required = data.elements.len(); }
    }

    pub fn is_optional(&self, index: usize) -> bool { index >= self.0.required }

    pub fn required_count(&self) -> usize { self.0.required }

    pub fn slice(&self, range: std::ops::Range<usize>) -> Self {
        Self(Arc::new(TupleData {
            required: self.0.required.min(range.end).saturating_sub(range.start),
            elements: self.0.elements[range].to_vec(),
        }))
    }

    pub fn extend(&mut self, other: &Self) {
        let len = self.len();
        let data = Arc::make_mut(&mut self.0);
        if other.0.required > 0 { data.required = len + other.0.required; }
        data.elements.extend_from_slice(&other.0.elements);
    }

    pub fn fmt_with(
        &self, f: &mut std::fmt::Formatter<'_>,
        mut element: impl FnMut(&mut std::fmt::Formatter<'_>, &Ty) -> std::fmt::Result,
    ) -> std::fmt::Result {
        f.write_str("[")?;
        for (i, ty) in self.iter().enumerate() {
            if i > 0 { f.write_str(", ")?; }
            if self.is_optional(i) {
                f.write_str("(")?;
                element(f, &ty.clone().without_undef())?;
                f.write_str(")?")?;
            } else { element(f, ty)?; }
        }
        f.write_str("]")
    }

    pub fn as_slice(&self) -> &[Ty] { &self.0.elements }

    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, Ty> { Arc::make_mut(&mut self.0).elements.iter_mut() }
}

impl std::ops::Deref for TupleTy {
    type Target = [Ty];
    fn deref(&self) -> &[Ty] { &self.0.elements }
}

impl<'a> IntoIterator for &'a TupleTy {
    type Item = &'a Ty;
    type IntoIter = std::slice::Iter<'a, Ty>;
    fn into_iter(self) -> Self::IntoIter { self.0.elements.iter() }
}

impl IntoIterator for TupleTy {
    type Item = Ty;
    type IntoIter = std::vec::IntoIter<Ty>;
    fn into_iter(self) -> Self::IntoIter { Arc::unwrap_or_clone(self.0).elements.into_iter() }
}

impl FromIterator<Ty> for TupleTy {
    fn from_iter<I: IntoIterator<Item = Ty>>(iter: I) -> Self {
        Self::required(iter.into_iter().collect())
    }
}

/// The TypeScript-level type. This is what `tsc` would say.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum Ty {
    Num,
    /// `bigint`. An integer of no fixed width, so it is not a `number` at any
    /// size and JavaScript refuses to mix the two: `1n + 1` is a `TypeError`
    /// rather than 2. Counted, because the value spills to a heap limb array
    /// once it leaves the range a machine word holds.
    BigInt,
    /// `symbol`. A value whose whole content is that it is not any other
    /// value, so the identity is the pointer and two `Symbol("a")` are two
    /// symbols. The description is a label `toString` reads and never a key.
    Symbol,
    /// A `unique symbol`: one symbol, known by the name it keys a property
    /// under. `Symbol.for("s")` is `@@sym:s`, one per registry string, and
    /// `Symbol()` or a `declare const` is `@@unique:<file>:<offset>`, one per
    /// declaration. Held exactly as a `symbol` is; what it buys is that
    /// `[k]` names a slot and `x === k` narrows, the way a string literal
    /// type does for a string.
    UniqueSym(String),
    Bool,
    Str,
    Void,
    /// The type of the `null` literal.
    Null,
    /// The type of the `undefined` literal, and of a missing value.
    Undef,
    /// The type of a `throw`, and of a function that never returns.
    Never,
    Array(Arc<Ty>),
    /// A typed array: a fixed-width view over bytes, and the only container
    /// whose elements are never counted. It is a `TsArray` like any other,
    /// with `elem_size` set from `Prim` and no element operations, so the
    /// runtime needs nothing of its own to allocate or release one.
    TypedArray(Prim),
    /// The bytes a view is a view of, and the only object here that owns a
    /// payload without saying how to read it.
    ///
    /// Resizable and transferable, so what a view caches has to be told when
    /// either happens: the buffer holds a list of its live views and rewrites
    /// their `data` and `len` itself. That is what keeps `a[i]` one load and a
    /// GEP, and it is why the buffer is a type of its own rather than a field
    /// on the arrays that share it.
    ArrayBuffer,
    /// A `SharedArrayBuffer`: the same bytes, readable and writable from more
    /// than one thread at once.
    ///
    /// The same `TsBuffer` underneath with one flag set, which is what decides
    /// three things: the count is atomic, the views are not registered because
    /// the bytes can never move, and `resize` and `transfer` refuse. A type of
    /// its own here because the surface differs, because `postMessage` takes
    /// this one and not the other, and because a program that means to share
    /// memory should have to say so.
    SharedArrayBuffer,
    /// A view that carries no width of its own: every read and write names one
    /// and names its byte order too.
    ///
    /// Separate from `TypedArray` because it is not indexable and not
    /// iterable. `dv[0]` is `undefined` in JavaScript rather than the first
    /// byte, and a type that admitted the subscript would have to answer it.
    DataView,
    Class(String),
    /// An object an addon made, of a class its declarations named.
    ///
    /// Not a `Class`, which is a layout with fields at offsets: what an addon
    /// answers is a property list on the other side of the Node-API boundary,
    /// and reading a member off one is a call rather than a load wherever the
    /// addon declared an accessor, which napi-rs does for every field.
    ///
    /// So it is opaque here and its members are resolved from the declaration:
    /// the key is into `Analysis::classes`, and `src/build/lower/napi.rs`
    /// emits the read. Converting the whole object at the boundary instead
    /// would call every getter a program did not ask for, and `oxc-parser`'s
    /// `ParseResult` has one that serialises an entire syntax tree.
    Addon(String),
    /// A structural object type: an `interface`, a type alias for an object
    /// type, or the type of an object literal. The index is into
    /// `Analysis::shapes`, and shapes with identical field lists are shared.
    Shape(u32),
    Fn(Arc<FnTy>),
    /// A structural type whose members are all methods: what a program writes
    /// to say "anything I can write to" without naming what it is.
    ///
    /// The index is the layout in `Analysis::shapes` that holds the method
    /// list, and no value ever has that layout. A value satisfies one by
    /// having the methods, and its own layout is not this one, so what a slot
    /// of this type holds is a witness: the value and the table of its methods
    /// bound to it.
    ///
    /// The pair is behind a pointer rather than being two words in the slot,
    /// which keeps every local, field and element eight bytes wide. What it
    /// buys over an object of the interface's own layout is identity:
    /// `sink === process.stdout` reads the value out of the witness and
    /// compares that, so it answers what TypeScript answers, where a coercion
    /// is erased and the two are one reference.
    Iface(u32),
    /// `T | null`, `T | undefined`, or both. `undefined` is the null pointer
    /// and `null` is a distinct singleton address, so `x === null` and
    /// `x === undefined` give the answers JavaScript gives. Pointer-shaped `T`
    /// costs nothing; `number | null` is boxed, there being no spare bit
    /// pattern in a double.
    Opt(Arc<Ty>, Nullish),
    Map(Arc<Ty>, Arc<Ty>),
    /// An object whose keys are not known: `{ [k: string]: T }`, and the
    /// `Record<string, T>` that spells the same thing.
    ///
    /// One runtime object with `Map<string, T>`, and a separate type for the
    /// reason `Socket` and `Listener` are separate: what may be asked of the
    /// two does not overlap. A record has no `get`, and `Object.entries` over
    /// it answers its pairs where over a real map it answers nothing, so
    /// conflating them would diverge in both directions at once.
    ///
    /// It is not a `Shape`, and deciding that here is what keeps object
    /// literals monomorphic: a layout is a fixed set of fields at fixed
    /// offsets, and a type whose keys are only known at run time cannot be
    /// one without every field access becoming a search.
    Dict(Arc<Ty>),
    Set(Arc<Ty>),
    Promise(Arc<Ty>),
    /// What `Map.keys()`, `Set.values()` and friends return. It is iterable
    /// and has `next()`, but deliberately has no array methods, because in
    /// JavaScript calling `.join()` on one is a TypeError.
    Iter(Arc<Ty>),
    /// A fixed-length heterogeneous list, e.g. `[string, number]`.
    Tuple(TupleTy),
    /// A homogeneous open tuple's minimum length. The wrapped type is an
    /// array, shared with ordinary array operations and runtime storage.
    /// The minimum constrains assignments without changing object identity.
    ArrayMin(Arc<Ty>, usize),
    /// A variadic heterogeneous tuple `[T0, T1, ...U[]]`, represented at run
    /// time as `array` (`Ty::Array(union(T0, T1, U))`).
    OpenTuple(Arc<OpenTupleTy>),
    Indexed { object: Arc<Ty>, value: Arc<Ty> },
    /// A string literal type: `"fulfilled"`. Held exactly as a `string` is, so
    /// it costs nothing at run time; what it buys is that the set of values is
    /// known, which is what makes a discriminated union decidable.
    StrLit(String),
    /// `true` or `false` as a type of its own.
    ///
    /// Held exactly as a `boolean` is, so it costs nothing at run time; what
    /// it buys is the half of a `boolean` that `&&` and `||` contribute.
    /// `a && b` answers `a` only where `a` was falsy, which for a `boolean` is
    /// `false` and nothing else, and without a type for that the whole of
    /// `boolean` came along: `(!short && long) || plain` read
    /// `boolean | string | undefined` where TypeScript reads
    /// `string | undefined`.
    BoolLit(bool),
    /// A union of string literal types: `"fulfilled" | "rejected"`. Also just a
    /// string at run time. Kept as its own type rather than widened to `string`
    /// because widening would accept `"anything"`, which `tsc` rejects, and a
    /// divergence that accepts too much is still a divergence.
    ///
    /// The members are sorted and deduplicated, so two spellings of the same
    /// union are the same type.
    StrSet(Vec<String>),
    /// A union of numeric literal types: `100 | 101 | 102`. Also just a
    /// `number` at run time, and kept for the reason `StrSet` is: widening it
    /// to `number` would accept `999`, which `tsc` rejects, and a divergence
    /// that accepts too much is still a divergence.
    ///
    /// Integers only. A fractional literal type is refused by name where it is
    /// written: the members are compared for membership and two spellings of
    /// the same fraction are not always the same double, so a set of them
    /// would answer that question by luck.
    ///
    /// A one-member set is a literal type, which is why there is no separate
    /// `NumLit`: `100` and `100 | 100` are the same set and the same type.
    /// The members are sorted and deduplicated, so two spellings of the same
    /// union are the same type.
    NumSet(Vec<i64>),
    /// A discriminated union of object shapes, tagged by a field whose type is
    /// a string literal in every member. The index is into `Analysis::unions`.
    ///
    /// A value is a pointer to one of the member layouts, and which one it is
    /// lives in the `kind` word of the eight bytes before it, next to the
    /// count. Nothing but a member of a union pays for that: an ordinary shape
    /// is allocated exactly as it was.
    Union(u32),
    /// A union whose members have no layout in common: `string | number`,
    /// `string | string[]`, `Map<string, string> | [string, string][]`. The
    /// index is into `Analysis::sums`.
    ///
    /// A value is a pointer to an eight-byte cell holding one member, and
    /// which member lives in the high bits of the `kind` word `ts_alloc`
    /// already writes there. That is the same tag `Union` reads, so the tag
    /// load, the count and the poisoning under `--rc-check` are all the ones
    /// that existed.
    ///
    /// `Union` stays separate because it needs no cell: its members are
    /// objects that carry the tag themselves, so widening into one moves
    /// nothing. This is what the rest costs, and it is why a union of object
    /// types is still built as a `Union` when it can be.
    Sum(u32),
    /// `unknown`: the closed set of shapes a value that came from outside the
    /// program can have. A string, a number, a boolean, `null`, an array of
    /// them or a record of them, which is what `JSON.parse` answers, what a
    /// configuration file holds and what a caller's own parser hands back.
    ///
    /// TypeScript's `unknown` is the top type and admits a `Date` or a class
    /// instance too. Those are a compile error naming the type rather than a
    /// dynamic tier behind every value in the program: what a program does
    /// with an `unknown` is narrow it by `typeof`, `Array.isArray` or
    /// `=== null`, and those six shapes are what those tests can answer.
    ///
    /// Held exactly as a `Sum` is, one cell carrying its member's tag in the
    /// same `kind` word. It is a variant of its own rather than an interned
    /// member list because it is recursive: two of the six are made of it.
    Unknown,
    /// Permissive checking over the same boxed storage as `unknown`.
    Any,
    /// The seventh shape an `unknown` can hold: a value whose type is none of
    /// the other six, held beside the identity of that type.
    ///
    /// Not a type a program can write. It is the member `unknown_member_for`
    /// hands a `Error`, a `Date` or a `Map` when one crosses into an
    /// `unknown`, and what a value of it is at run time is a pointer to
    /// sixteen bytes: the type's compile-time id and the value itself. The id
    /// is what `typeof` and `instanceof` switch on, and what the release
    /// reaches the member's own destructor through.
    ///
    /// The box is what keeps the identity `unknown`'s other members keep. A
    /// copy at the coercion would answer false for `caught === thrown`.
    Described,
    /// A regular expression whose pattern is known where it is written.
    ///
    /// It has no runtime object: what a use of it compiles to is a call to the
    /// matcher emitted for that pattern, which is the whole point. A regular
    /// expression whose pattern is not known is a compile error naming it,
    /// because there is nothing to compile.
    Regex,
    /// What `exec` answers: the groups as an array, carrying where the match
    /// began and what it matched against. An array with two properties on it,
    /// which is what node's is, and which a plain array here cannot be.
    ///
    /// It *is* an array at run time — `runtime/regex.c` puts the `TsArray`
    /// first — so indexing and `length` are the array's own. What it does not
    /// get is an array's methods, because a member this does not name is an
    /// error rather than a guess.
    MatchResult,
    /// What a tagged template hands to its tag: an array of cooked strings
    /// carrying a `.raw` `string[]` past its `TsArray` header. Word-for-word
    /// an `Array<string>` at run time (`TS_ARRAY_TEMPLATE`).
    TemplateStrings,
    /// `arguments`, which is the arguments a call actually passed.
    ///
    /// A `TsArray` of `unknown` at run time, built from the parameter locals
    /// and cut to the count the call appended, so `length`, an index and a
    /// spread are the array's own. A type of its own rather than that array,
    /// because the two are not interchangeable to `tsc`: an `unknown[]` is
    /// not an `IArguments` and an `IArguments` is not an `unknown[]`, and
    /// answering the array would take both programs where `tsc` takes
    /// neither.
    Arguments,
    /// A pattern built at run time, which is an object the runtime holds
    /// rather than a matcher the compiler emitted. See `runtime/regexp.c`.
    RegExp,
    /// A WASI instance: the arguments, the environment and the preopened
    /// directories a module runs with.
    ///
    /// It carries no state of its own at run time. What `new WASI(...)`
    /// settles is process-wide, because the descriptors it opens are this
    /// process's, and what `start` needs beyond that is which module to run,
    /// which is a compile-time question.
    Wasi,
    /// A `node:readline` interface, which is a descriptor, the lines read off
    /// it that nothing has taken yet, and whoever is waiting for one.
    Readline,
    /// `createHash(alg)` and `createHmac(alg, key)`, which are one BoringSSL
    /// context each and one runtime object under two types.
    ///
    /// Separate types for the reason `Socket` and `Listener` are: node gives
    /// `copy` to a `Hash` and not to an `Hmac`, and a keyed digest is not
    /// interchangeable with an unkeyed one wherever one is passed on. What the
    /// split buys is that `createHmac("sha256", k).copy()` does not compile.
    Hash,
    Hmac,
    /// `createCipheriv` and `createDecipheriv`, which are one `EVP_CIPHER_CTX`
    /// under two types for the reason `Hash` and `Hmac` are: what may be asked
    /// of them does not overlap. `getAuthTag` is an encrypt's and `setAuthTag`
    /// a decrypt's, and reading either off the wrong one is a compile error
    /// rather than a state the runtime has to refuse.
    Cipher,
    Decipher,
    /// The certificate, the key and the roots a connection is made from, which
    /// a server holds once for every connection it accepts.
    SecureContext,
    /// node's `Http2Session` binding, nghttp2's state for one connection,
    /// which `lib/node/internal/http2/core.ts` builds `node:http2` over.
    Http2Session,
    /// node's QUIC endpoint and session bindings, a UDP socket and the
    /// ngtcp2 connections on it, which `lib/node/quic.ts` is written over.
    QuicEndpoint,
    QuicSession,
    /// node's `binding.Zlib`, the engine under `lib/node/zlib.ts`'s streams:
    /// one library stream written through a step at a time. A program never
    /// names it; `ferrits:internal/zlib` is lib-only.
    ///
    /// One type over every mode, unlike `Hash` and `Hmac`: what may be asked
    /// of a deflater and an inflater is the same list, and which one it is, is
    /// settled by the call that made it.
    Zlib,
    /// node's `stream_wrap` handle: a descriptor read and written by callbacks,
    /// which `lib/node/internal/stream_wrap.ts` puts a `Socket` over. A child's
    /// piped descriptors are these; `ferrits:internal/stream_wrap` is lib-only.
    StreamWrap,
    /// node's `HTTPParser`: a request or a response parsed out of the bytes a
    /// socket reads, which `lib/node/internal/http/` builds its messages over.
    HttpParser,
    /// An open shared library. `dlclose` is what letting go of the last
    /// reference does, so a symbol resolved out of one cannot outlive the
    /// image it points into.
    Library,
    /// Perceus-counted opaque native resource handle (`ferrits_ext` / `NativeHandle`).
    NativeHandle,
    /// A C function reached through `dlopen`, carrying its C signature.
    ///
    /// The signature and not a `Ty::Fn`, because `int32` and `float64` are
    /// both `number` in TypeScript and the two are not the same instruction.
    /// It is what makes `node:ffi` here cost nothing at run time: node builds
    /// every call through libffi's generic path and measures 15.19 ns against
    /// a C `dlsym` loop's 1.28, and everything that pays for is a signature
    /// this compiler already read.
    ///
    /// A signature the compiler cannot read, one built at run time or fetched
    /// through a computed key, is a compile error naming it. That refusal is
    /// what makes the rest of this safe; the alternative would be a cif built
    /// at run time, which is what was measured and rejected.
    Foreign(Arc<ForeignSig>),
    /// A module's namespace held as a value: `globalThis.process`,
    /// `typeof import("node:fs")`, `import("./m.ts")` resolved, a field of an
    /// object of them. Each module is one value, so the type says everything
    /// and the word holds nothing; a member is the module's own, read and
    /// called as through an import.
    Module(crate::loader::Dep),
    /// `DatabaseSync`: one sqlite connection, opened by a constructor and
    /// belonging to the thread that opened it.
    Database,
    /// What has changed in one database since a session was opened, which is
    /// the session extension's own object.
    Session,
    /// A statement being walked a row at a time, which is what `iterate`
    /// answers: the statement itself, mid-scan.
    ///
    /// Not `Ty::Iter`, which is an index into an array that has already been
    /// built. The whole point of `iterate` over `all` is that the rows are not
    /// built until they are asked for, so a `for...of` over one steps sqlite
    /// and a `break` leaves the rest unread.
    RowIter(Arc<Ty>),
    /// `SQL`: the postgres connections a program's queries share, over the
    /// protocol rather than over libpq. What decides that is in
    /// `NEXT-POSTGRES.md` and it is not speed: libpq reads a row for nothing,
    /// and it has no amalgamation, no send queue of ours to pipeline with, and
    /// a `char *` a field where a column whose type is known while compiling
    /// wants a slot.
    ///
    /// A pool rather than a connection, because one connection is one
    /// conversation and that is the protocol's rule rather than this client's:
    /// a second `Bind` while the first `Execute` is unanswered has nowhere for
    /// its rows to go. `max` defaults to one, so `new SQL(url)` opens exactly
    /// one socket and behaves as it did before there was a pool.
    Sql,
    /// One of that pool's connections, held by the program rather than by a
    /// query: what `reserve` answers and what a transaction body is handed.
    ///
    /// The second type is what makes `begin` possible at all. A transaction is
    /// several statements that have to reach the same session, so it has to
    /// pin a connection for its whole body while the pool keeps handing the
    /// others out, and a type is how the compiler tells the two apart: a query
    /// written on the pool borrows and gives back, and one written on a
    /// connection uses the connection it was written on.
    SqlConn,
    /// A postgres statement, carrying the type of the row it answers, which is
    /// what `Statement` is for sqlite and for the same reason.
    PgStatement(Arc<Ty>),
    /// `StatementSync`, carrying the type of the row it answers.
    ///
    /// That parameter is the whole reason this is not one row in `BUILTINS`.
    /// `db.prepare("SELECT id, name FROM t")` has its column list written in
    /// the source, so the row is a record with `id` and `name` in it and a
    /// program reads a field rather than looking a name up; a statement whose
    /// text the compiler cannot read answers node's own
    /// `Record<string, SQLOutputValue>` instead, and the same members serve
    /// both.
    Statement(Arc<Ty>),
    /// A Web Crypto key: the bytes of a secret one or the `EVP_PKEY` of an
    /// asymmetric one, plus what it is for.
    ///
    /// One type over all of them rather than one per algorithm. What an
    /// operation may be handed is checked at the call by the algorithm the
    /// call names, and the key carries which algorithm it was made for, so a
    /// key used with the wrong one is refused where it is used.
    CryptoKey,
    /// node's own key type, which `crypto` hands out where `crypto.subtle`
    /// hands out a `CryptoKey`.
    ///
    /// The same `TsCryptoKey` underneath, so the same counting pair: a key is
    /// an `EVP_PKEY` or a run of bytes whichever API produced it, and which
    /// surface a program reaches it through is not something the run time has
    /// to know. `Hash` and `Hmac` share a struct for the same reason.
    KeyObject,
    /// A wasm module's linear memory, as the object node hands out for one.
    ///
    /// Not an `ArrayBuffer`, though that is what the bytes are. `memory.grow`
    /// detaches the buffer and answers a new one, so `m.buffer` has to be a
    /// question asked rather than a value stored, and a type with a member is
    /// the only thing that can be asked. See `src/wasm/`.
    WasmMemory,
    /// What a `function*` returns: a suspended state machine that hands back
    /// one value per `next()`. Unlike `Iter`, which is a snapshot the runtime
    /// already built, this is lazy and may never end.
    ///
    /// `Generator<T, TReturn, TNext>`: what each `yield` hands over, what the
    /// body's `return` hands back once, and what `next(v)` sends in to the
    /// `yield` it resumes. Each crosses as bits tagged with its own type's
    /// operations, so a reader holding another type converts where it reads.
    Gen(Arc<Ty>, Arc<Ty>, Arc<Ty>),
    /// What an `async function*` returns. The same state machine, suspending
    /// at `await` as well as at `yield`, so a step is a promise rather than a
    /// value and the scheduler drives the gaps between yields.
    AsyncGen(Arc<Ty>),
    /// A console: the pair of streams it writes to, and the group depth it
    /// keeps. The global `console` is one of these over descriptors 1 and 2,
    /// and `new Console(out, err)` is another; both run the same code, which
    /// is what node does rather than keeping a second implementation for the
    /// global one.
    Console,
    /// A region the compiler made for a graph built and dropped together:
    /// its members carry no count, and releasing this frees all of them.
    Region,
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
    /// What `stat` answers where the call wrote `bigint: true`: the same
    /// object read as `bigint`s, with the bits a `number` drops.
    ///
    /// A type of its own because node's is: `size` is a `number` on one and a
    /// `bigint` on the other, so what a read of it means has to be known where
    /// the read is written. The runtime object and its counting are `Stats`'s.
    BigIntStats,
    /// What `fs.watchFile` answers: a path, the stat its last poll saw, and
    /// the repeating timer that takes the next one.
    ///
    /// Node's own is a poll and not a notification, so this carries no
    /// descriptor: `uv_fs_poll` has none for a poller to hold, which is why
    /// node documents a change as reported up to `interval` late.
    StatWatcher,
    /// What `fs.watch` answers: a kernel watch over a path, shared through the
    /// loop's one `inotify` descriptor, and the listeners its events reach.
    FsWatcher,
    /// One entry of a directory: its name, the directory it was found in, and
    /// the kind `readdir` reported with it. What `readdirSync` answers under
    /// `withFileTypes`.
    ///
    /// Not a `Stats`. `readdir` hands back the kind with the entry, so a
    /// `Dirent` costs nothing beyond the name, where a `Stats` for each would
    /// be a syscall per entry for something the directory already said.
    Dirent,
    /// node's `process_wrap` handle, the child under `lib/node/child_process.ts`'s
    /// `ChildProcess`: a pid, the function its exit is handed to, and the
    /// handles over its piped descriptors. `ferrits:internal/process_wrap` is
    /// lib-only, so a program never names it.
    Process,
    /// What `performance.mark` and `performance.measure` answer, and what the
    /// three `getEntries` members hand back.
    ///
    /// A type rather than a record because node prints
    /// `PerformanceMark { name: 'a', ... }` and a record here prints as a
    /// plain object, so a record would be a divergence in the one printing
    /// that shows it. A builtin type is refused by `console.log` instead,
    /// which is what `Dirent` already does.
    PerfEntry,
    /// What `perf_hooks.monitorEventLoopDelay` answers: a timer on the loop
    /// and a histogram of the gaps between its ticks.
    ///
    /// The name is the one node's types give it. A type rather than a record
    /// for `PerfEntry`'s reason, node printing it as `Histogram { ... }`.
    IntervalHistogram,
    /// What `opendir` answers: a directory read one entry at a time rather
    /// than all at once. `readdir` builds the whole list, which is what a
    /// program that wants the names should ask for; this is what a program
    /// walking a directory of a million entries wants instead, and what
    /// `for await (const entry of dir)` steps.
    Dir,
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
    /// A UDP socket. Not a `Socket`, which is a stream: what may be asked of
    /// the two barely overlaps, and a datagram socket has no peer to report
    /// until one has sent something.
    UdpSocket,
    IncomingMessage,
    /// `dgram.Socket`, which is the same `TsUdp` a `UdpSocket` is and is a
    /// separate type for the same reason `net.Socket` is separate from
    /// `Socket`: a datagram delivered to a listener and one answered to a
    /// caller are two surfaces over one object.
    DgramSocket,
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
    /// Node's own, which is older than that standard and is not it: its label
    /// set is node's, `latin1` is ISO-8859-1 rather than windows-1252, and
    /// `hex` and `base64` are encodings where the standard has no such thing.
    /// One runtime object under all three, so the counting pair is the
    /// coder's.
    StringDecoder,
    /// `AsyncLocalStorage<T>`, whose store is what it carries. A type that
    /// holds another type, so it is not in `BUILTINS` and costs an arm in each
    /// of the five exhaustive matches instead.
    ///
    /// The store is a counted pointer, which is why a `number` one is refused
    /// by name where the constructor is written: a frame holds the value
    /// through the counting operations for its type, and a bare double has
    /// none.
    AsyncLocalStorage(Arc<Ty>),
    /// `AsyncResource`, which is the same context chain under node's other
    /// name: what it holds is the context in force where it was made.
    AsyncResource,
    /// What `setTimeout` and `setInterval` answer and what `clearTimeout`
    /// takes. Node's is an object rather than a number, and so is this one:
    /// a number would have to be looked up in a table the loop does not keep.
    Timeout,
    /// What `setImmediate` answers and what `clearImmediate` takes. Not a
    /// `Timeout`, and that is measured rather than pedantic: node's
    /// `clearTimeout` leaves an immediate alone and its `clearImmediate`
    /// leaves a timer alone, so one type here would accept a call that does
    /// nothing there. `tsc` refuses the pair too, `Immediate` being its own
    /// interface in `@types/node`.
    Immediate,
    /// A worker: a thread of this program, running an entry point the binary
    /// already has.
    ///
    /// Not a handle to something a run time went and made. The specifier
    /// `new Worker("./w.ts")` names was resolved and compiled while this
    /// program was, so what the object holds is a `pthread`, a loop and the
    /// queue at each end of it. See `runtime/worker.c`.
    ///
    /// It carries what crosses each way: what `postMessage` on this handle
    /// takes, and what its `message` listener is handed. A member's signature
    /// is a function of its receiver and of nothing else, so the pair has to
    /// be in the type; `Worker<In, Out>` is `TS2558` under `tsc --strict`,
    /// which the same program has to pass. That is why this holds two types
    /// rather than taking two arguments.
    Worker(Arc<Ty>, Arc<Ty>),
    /// The other end of that conversation, which is what a worker's own file
    /// reaches through `parentPort`.
    ///
    /// The same object as the `Worker` underneath, seen from the other side.
    /// Node has two because it has two heaps; one struct with a listener list
    /// at each end says the same thing and cannot get the pairing wrong.
    ///
    /// The pair is this end's, so it is the `Worker`'s swapped: what the
    /// worker sends is what its parent's listener is handed.
    MessagePort(Arc<Ty>, Arc<Ty>),
    /// A port's `MessageEvent<T>`, whose `data` is what crossed. A socket's
    /// `MessageEvent` is the other one, its `data` being text or bytes by the
    /// socket's `binaryType`; one `TsEvent` holds either, so the two share
    /// the surface and differ in what `data` answers.
    PortEvent(Arc<Ty>),
    /// `new MessageChannel()`: two ports joined to each other with no thread
    /// between them.
    ///
    /// It carries the pair the way a worker does, and the two ends read it
    /// opposite ways round: `port1` sends the first and hears the second, and
    /// `port2` the reverse. What fills it is `src/infer/ports.rs`, off the
    /// annotation on the `message` listener at each end, exactly as a worker's
    /// is; the difference is that a channel has no file to key it by, so it is
    /// keyed by the `new` expression that made it.
    MessageChannel(Arc<Ty>, Arc<Ty>),
    /// A value the page holds, which is what every `ferrits:dom` call takes
    /// and answers ([../../../docs/design/wasm.md](../../../docs/design/wasm.md)).
    ///
    /// A JavaScript value has no shape a module can hold, so what crosses is
    /// an index into a table the page keeps and what this side holds is a
    /// counted object with that index in it, whose drop tells the page to
    /// forget the entry. One type for every interface rather than one per
    /// interface: which interface a handle is, is the TypeScript over it in
    /// `lib/@ferrits/dom/`, where an `Element` is a class holding one of
    /// these, exactly as a `Texture` is a class holding raylib's handle.
    JsValue,
    GpuValue,
    /// Skia's, and the same shape as `GpuValue`: one opaque counted handle
    /// for every kind of thing the shim holds, the kind being a field of the
    /// C struct rather than a type here. A canvas, a path and a gradient are
    /// one type to this compiler and three to `runtime/canvas.c`.
    SkiaValue,
    /// Web Audio's, and the same shape again: a context, a node, a
    /// parameter, a buffer's samples and a periodic wave are one counted
    /// handle to this compiler and five kinds to `runtime/audio.c`.
    AudioValue,
    /// The Web media surfaces', and the same shape once more: a WebCodecs
    /// decoder or encoder is one counted handle to this compiler and a kind
    /// each to the unit that made it, which is `runtime/media.c`'s release.
    MediaValue,
    /// `Blob`, from the File API: immutable bytes and a media type. It keeps
    /// the parts it was made from rather than one run of them, because
    /// `stream()` yields one chunk per part and a program can see that.
    Blob,
    /// `File`, which is a blob with a name and a modification time and nothing
    /// else: the bytes, the media type, the readers and the slice are all the
    /// blob's, and `runtime/blob.c` holds one object for both.
    ///
    /// A type of its own rather than a flag, so that `blob.name` is not a
    /// thing a program can write. That it is *assignable* to a `Blob` is the
    /// other half of the same fact, and `compatible` is where that is said:
    /// a `File` is a `Blob` in the standard and everything that takes one
    /// takes the other.
    File,
    /// A WebSocket, RFC 6455, on either side of the connection. One type for
    /// both because what may be asked of them does not differ: the direction
    /// decides which frames are masked and nothing above the wire can see it.
    WebSocket,
    /// What a listener registered with `addEventListener` is handed: the
    /// event, carrying the name it fired under and nothing else.
    ///
    /// One `TsEvent` under all four surfaces, because what differs between
    /// them is which fields are filled rather than what a value is: the same
    /// argument that gives `Hash` and `Hmac` one `TsHash`.
    Event,
    /// `MessageEvent`, whose `data` is `string | ArrayBuffer | Blob`. Which of
    /// the three it is, is `binaryType`'s answer and the socket's rather than
    /// the message's, so it is settled where the value is read and not where
    /// the type is written.
    MessageEvent,
    /// `CloseEvent`: the code both ends settled on, the reason with it, and
    /// whether the handshake finished rather than the connection dropping.
    CloseEvent,
    /// `ErrorEvent`, which carries a message and the `Error` behind it.
    ErrorEvent,
    /// `CustomEvent`, whose `detail` is whatever the program put in it and so
    /// is an `unknown`. Node types it `any`; `unknown` is the same value and
    /// says what is actually known about it, which is that it has to be
    /// narrowed before it can be read.
    CustomEvent,
    /// The open-set emitter: `addEventListener`, `removeEventListener` and
    /// `dispatchEvent` over names nothing knows in advance.
    ///
    /// Every other emitter here has a closed set, so `src/api/event.rs`
    /// resolves each listener's signature from the name at the call. This one
    /// cannot, and does not have to: the standard says a listener takes one
    /// `Event` whatever the name is, so the open set costs nothing and a
    /// program that wants more narrows with `instanceof`.
    EventTarget,
    /// `new WebSocketServer({ port })`, which is the `ws` package's shape and
    /// the one a WebSocket program in node is written against. It is an
    /// `http.Server` with a hook on its upgrade rather than a second server,
    /// which is why it shares that type's counting pair.
    WsServer,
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
    ReadableStream(Arc<Ty>),
    /// The reader a stream is locked to. An object of its own rather than the
    /// stream under a second type, which is what `Socket` and `Listener` are:
    /// what the second object buys is that a reader which has given its lock
    /// back is finished, and using it again is a `TypeError` rather than a read
    /// that happens to work because the stream never stopped being itself.
    StreamReader(Arc<Ty>),
    /// The controller a program's own stream is filled through, which is the
    /// stream under a second type the way `Socket` and `Listener` are: nothing
    /// at run time tells them apart, and what the split buys is that
    /// `controller.getReader()` does not compile.
    StreamController(Arc<Ty>),
    /// A `WritableStream<T>`, and the writer that holds its lock. The same
    /// argument from the other end of a pipe: a sink is asked for one chunk at
    /// a time and `desiredSize` is what says whether it wants another.
    ///
    /// The writer is an object of its own for the reason the reader is: one
    /// that has given its lock back is finished with, and using it again is a
    /// `TypeError` rather than a write that happens to work.
    WritableStream(Arc<Ty>),
    StreamWriter(Arc<Ty>),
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
    TransformStream(Arc<Ty>, Arc<Ty>),
    /// What a transformer enqueues through, which is the readable half under a
    /// second type. `terminate` is that half's `close` and the other three
    /// members are its controller's, so there is no object here of its own.
    TransformController(Arc<Ty>),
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
    /// Ordered entries, carrying the interned string | File value type.
    FormData(u32),
    /// `Intl.NumberFormat`, which is a locale and a set of digit options
    /// settled once and read on every `format`.
    ///
    /// The options are read where they are written, so what this holds at run
    /// time is thirteen small integers a caller folded: node negotiates the
    /// locale and resolves the options on every construction, 3.3 microseconds
    /// of it against 0.21 to format with the result, and that ratio is what
    /// this type exists to change.
    NumberFormat,
    /// `Intl.ListFormat`, which is a locale and two constants: which of the
    /// three kinds of list it writes and at which of the three lengths.
    ListFormat,
    DurationFormat,
    Locale,
    /// `Intl.PluralRules`, which is CLDR's rule for the locale and the digit
    /// options that decide what `v` and `f` are: `(1).toLocaleString` with a
    /// minimum fraction digit is `other` in English where a bare 1 is `one`.
    PluralRules,
    /// `Intl.Collator`, which is `ucol_*`.
    ///
    /// The surface a table generated out of node could not have reached at
    /// all: `compare` answers an ordering and never a weight, so the sort keys
    /// behind it cannot be read back from the engine. Its options are keywords
    /// on the locale identifier, which is where the standard puts them too.
    Collator,
    /// `Intl.RelativeTimeFormat`, which is a locale and two constants.
    ///
    /// `numeric` is two ICU entry points rather than an option: `"auto"` is
    /// what turns -1 day into `yesterday` where the locale has a word for it,
    /// and falls back to the numeric spelling where it does not.
    RelativeFormat,
    /// `Intl.DisplayNames`, whose six types are four ICU calls: the locale
    /// display names for three of them, `ucurr_getName` for a currency and the
    /// pattern generator's own field names for `dateTimeField`.
    DisplayNames,
    /// `Intl.Segmenter`, which is `ubrk_*`, and the granularity it was built
    /// with: `true` is words.
    ///
    /// The granularity is in the type because the answer's shape depends on
    /// it. A word segment carries `isWordLike` and the other two do not, so
    /// what `segment` returns is a different record, and that is settled while
    /// compiling because the option is written at the call like every other.
    Segmenter(bool),
    /// What `segment(s)` answers: the input, and the boundaries over it.
    ///
    /// Its own type rather than an array, because node's is: it is iterated
    /// and it answers `containing`, and a program that prints one sees an
    /// object. The bool is the segmenter's, for the same reason.
    Segments(bool),
    /// `Intl.DateTimeFormat`, which is a pattern and a zone.
    ///
    /// Two ways in and the standard makes them exclusive: a `dateStyle` is
    /// CLDR's length pattern read whole, which `udat_open` takes as a length,
    /// and the field options are a skeleton `udatpg_getBestPattern` turns into
    /// the locale's own. Both are settled while compiling, so the formatter in
    /// here is built once rather than resolved per construction.
    DateTimeFormat,
    /// What `JSON.rawJSON` answers: text `stringify` writes out verbatim,
    /// which is how a program round-trips a number too large for a double
    /// without losing digits.
    ///
    /// A `TsString` at run time and its own type here, which is the whole of
    /// what the brand is. The specification's brand is a hidden slot on an
    /// object so that `stringify` can tell one from an ordinary object with a
    /// `rawJSON` property; here the type says it, so nothing is stored and the
    /// distinction costs nothing. What a program can see either way is the
    /// same: `typeof` answers `object`, `JSON.isRawJSON` answers true, and
    /// `stringify` writes the text rather than quoting it.
    RawJson,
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
    Awaitable(Arc<Ty>),
    /// `AbortController` and the `AbortSignal` it owns. Two types and one
    /// object: `.signal` is the identity, and nothing at run time tells them
    /// apart, so the distinction is entirely the type checker's.
    Controller,
    Signal,
    /// A scope that owns the tasks started inside it. Leaving the scope waits
    /// for them, and an error in one cancels the rest, so no task outlives the
    /// `taskGroup` that started it.
    Group(Arc<Ty>),
    /// The scope `ferrits:parallel`'s `scope` hands its body, which owns the
    /// tasks `spawn` starts on the pool.
    ///
    /// `Ty::Group` one layer down and not the same thing: that one is
    /// concurrency, its children being tasks on this thread's own loop, and
    /// this one is parallelism. A task here runs on a pool thread and answers
    /// nothing, so the scope carries no element type.
    ParScope,
    /// What a construct that has already been refused answers.
    ///
    /// Not a type a program can write and not one any value has: reaching it
    /// means an error was reported at the declaration, so the build stops
    /// whatever is done with it afterwards. Its only job is to say nothing
    /// more, which is why it is assignable in both directions and why every
    /// operation on it answers itself.
    ///
    /// `Ty::Num` used to be this, and a `number` that is not one is an error
    /// per use naming a type nobody wrote: 58 of the 240 sites Hono reported
    /// were that, 42 of them saying `number`. `tsc` reached the same shape and
    /// spells it `c.errorType = c.newIntrinsicType(TypeFlagsAny, "error")`, an
    /// `any` under a name, for the same reason.
    ///
    /// `Ty::Never` is not a substitute. It is a type a program writes and it
    /// means something: it absorbs the direction a value flows out of, being
    /// assignable to everything, and not the direction one flows in, so
    /// `cannot throw a never` and `never is not usable as a condition` are the
    /// cascade under another name.
    Error,
}

/// A typed array's element width, which decides three things: how many bytes
/// an element occupies, how a load widens one into a value, and how a store
/// narrows one back.
///
/// It used to decide only the first, because a byte was the only width and a
/// byte's answers are the degenerate ones: the load is a `zext` and the store
/// is a `trunc`, which is `ToUint8` exactly. Neither generalises. A signed
/// width sign-extends, a float width is not an integer at either end, and
/// `Uint8ClampedArray` shares `Uint8Array`'s byte and stores differently.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum Prim {
    I8,
    U8,
    /// The same byte as `U8` under a different store: out of range clamps to 0
    /// or 255 and a fraction rounds half to even, where `U8` wraps modulo 256.
    /// `ll` and `size` cannot tell them apart, which is why neither is what
    /// the store asks.
    U8C,
    /// Node's `Buffer`, which is a `Uint8Array` by every runtime measure and a
    /// surface of its own to the type checker.
    ///
    /// A width rather than a type of its own, because that is what it is: the
    /// payload, the counting, the element operations and every member that
    /// moves bytes are a byte array's, and what differs is which prototypes
    /// the lookup walks and what `console.log` writes. Making it a `Ty` meant
    /// every `TypedArray(_)` arm in the compiler missed it, which is thirty
    /// arms answering the wrong thing rather than one row saying so.
    U8B,
    I16,
    U16,
    I32,
    U32,
    /// Binary16, which is ES2025's `Float16Array`. Two bytes in the payload
    /// and a `number` once loaded, like every other float width; what is its
    /// own is that no scalar type in the language is this narrow, so the load
    /// widens and the store rounds, both to nearest even, which is what
    /// `Math.f16round` answers for the same value.
    F16,
    F32,
    F64,
    /// The `BigInt64Array` pair, whose element is a `bigint` and not a
    /// `number`. Here so that the widths are one list rather than two; what a
    /// program may do with one waits on `Ty::BigInt`.
    I64,
    U64,
}

impl Prim {
    /// Every width, so nothing that has to cover all of them keeps a second
    /// list that can fall behind this one. `DataView` and the surface table
    /// both walk it.
    pub const ALL: [Prim; 13] = [
        Prim::I8,
        Prim::U8,
        Prim::U8C,
        Prim::U8B,
        Prim::I16,
        Prim::U16,
        Prim::I32,
        Prim::U32,
        Prim::F16,
        Prim::F32,
        Prim::F64,
        Prim::I64,
        Prim::U64,
    ];

    /// The LLVM type of one element in the payload, which is not the type the
    /// value has once loaded.
    pub fn ll(self) -> &'static str {
        match self {
            Prim::I8 | Prim::U8 | Prim::U8C | Prim::U8B => "i8",
            Prim::I16 | Prim::U16 => "i16",
            Prim::I32 | Prim::U32 => "i32",
            Prim::F16 => "half",
            Prim::F32 => "float",
            Prim::F64 => "double",
            Prim::I64 | Prim::U64 => "i64",
        }
    }

    pub fn size(self) -> i64 {
        match self {
            Prim::I8 | Prim::U8 | Prim::U8C | Prim::U8B => 1,
            Prim::I16 | Prim::U16 | Prim::F16 => 2,
            Prim::I32 | Prim::U32 | Prim::F32 => 4,
            Prim::F64 | Prim::I64 | Prim::U64 => 8,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Prim::I8 => "Int8Array",
            Prim::U8 => "Uint8Array",
            Prim::U8C => "Uint8ClampedArray",
            Prim::U8B => "Buffer",
            Prim::I16 => "Int16Array",
            Prim::U16 => "Uint16Array",
            Prim::I32 => "Int32Array",
            Prim::U32 => "Uint32Array",
            Prim::F16 => "Float16Array",
            Prim::F32 => "Float32Array",
            Prim::F64 => "Float64Array",
            Prim::I64 => "BigInt64Array",
            Prim::U64 => "BigUint64Array",
        }
    }

    /// Off `name` rather than a second table, so a width cannot be spelled one
    /// way by the resolver and another by the error that reports it.
    pub fn from_name(n: &str) -> Option<Prim> {
        Prim::ALL.into_iter().find(|p| p.name() == n)
    }

    /// Whether a program may name this width yet.
    ///
    /// Every width is now, which is what this is left saying. It stays because
    /// the next one added starts here: a width whose lowerings are not written
    /// is a compile error naming it rather than a byte-shaped answer to a
    /// wider question.
    pub fn built(self) -> bool {
        true
    }

    /// What the runtime calls this width, as the `TsPrim` in `runtime/rt.h`.
    ///
    /// Written out on both sides rather than derived from `ALL`'s order, so
    /// that inserting a width here cannot silently renumber the C. The two
    /// lists name each other and `tests/conformance/typed_widths.ts` is
    /// what fails if they drift: `fill` reads this and a store does not, so a
    /// wrong tag makes the two disagree at one width and nowhere else.
    pub fn tag(self) -> i64 {
        match self {
            Prim::I8 => 0,
            Prim::U8 => 1,
            Prim::U8C => 2,
            Prim::U8B => 11,
            Prim::I16 => 3,
            Prim::U16 => 4,
            Prim::I32 => 5,
            Prim::U32 => 6,
            Prim::F32 => 7,
            Prim::F64 => 8,
            Prim::I64 => 9,
            Prim::U64 => 10,
            Prim::F16 => 12,
        }
    }

    /// Whether the payload holds a float. What a load does either side of this
    /// is not the same instruction, so it is a question and not a size.
    pub fn is_float(self) -> bool {
        matches!(self, Prim::F16 | Prim::F32 | Prim::F64)
    }

    /// Whether a load sign-extends. False for every float width, which
    /// extends by a different instruction and asks this of nothing.
    pub fn is_signed(self) -> bool {
        matches!(self, Prim::I8 | Prim::I16 | Prim::I32 | Prim::I64)
    }

    /// Whether an element is a `bigint`, which is the pair that waits on
    /// `Ty::BigInt` rather than a property of the width.
    pub fn is_big(self) -> bool {
        matches!(self, Prim::I64 | Prim::U64)
    }

    /// What one element is once loaded. A width is storage, so every integer
    /// width answers `number` and only the `BigInt64Array` pair does not.
    pub fn elem_ty(self) -> Ty {
        if self.is_big() { Ty::BigInt } else { Ty::Num }
    }

    /// The representation an element arrives in once loaded. A float width
    /// cannot be held as an `i64`, so this is the one place a width reaches
    /// representation selection rather than stopping at the payload.
    pub fn repr(self) -> Repr {
        // A `bigint` is a pointer, which is the pointer representation here,
        // and neither of the two a `number` uses.
        if self.is_float() || self.is_big() { Repr::F64 } else { Repr::Int }
    }

    /// The representation a value has to be in for the store to narrow it
    /// correctly, which is not always the one a load produces.
    ///
    /// `Uint8ClampedArray` is the pair that differs. It reads back as an
    /// integer like every other byte, and it stores by rounding half to even
    /// and then clamping, so `c[0] = 3.7` is 4 and not 3. Truncating to an
    /// `i64` first throws away the fraction the rounding needs, which is a
    /// wrong answer rather than a lost optimisation.
    pub fn store_repr(self) -> Repr {
        if self.is_float() || self.is_big() || self == Prim::U8C {
            Repr::F64
        } else {
            Repr::Int
        }
    }
}

/// Which of `null` and `undefined` a value may be.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash, Default)]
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

#[derive(Clone, Debug)]
pub struct FnTy {
    /// Named members of the callable value. They do not change its call ABI.
    pub properties: Option<u32>,
    pub params: Vec<Ty>,
    pub ret: Ty,
    /// A construct signature has a `new` entry.
    /// Its runtime entry returns the newly constructed instance.
    pub construct: bool,
    pub callable_constructor: bool,
    /// An abstract constructor may be used as a base but cannot be invoked.
    pub abstract_construct: bool,
    /// How few arguments a call may pass. `.opt()` is `opt_with(Nullish::UNDEF)`,
    /// so `b?: string` and `b: string | undefined` are one `Ty` and nothing in
    /// `params` tells them apart; only a count kept beside them can.
    ///
    /// It is outside the comparisons below on purpose. `Ty` is a key in
    /// `Analysis::tuple_shape` and `Infer::shape_intern`, so two function types
    /// differing only in their minimum have to intern as one or every layout
    /// they key splits in two.
    pub min_args: usize,
    /// Whether the last parameter is a rest, so the call site packs whatever
    /// is left into it.
    ///
    /// Inside the comparisons below where `min_args` is outside them, because
    /// this one is part of what the type accepts rather than a note about it:
    /// `(a: string, ...r: string[]) => void` takes two arguments and
    /// `(a: string, r: string[]) => void` does not, so a value of one is not a
    /// value of the other and interning them together would let a call pass
    /// through the wrong arity.
    pub rest: bool,
    /// The signatures this type was declared with, where it was declared as an
    /// interface of more than one call signature, as an index into
    /// `Analysis::fn_sets`.
    ///
    /// Outside the comparisons below, where `rest` is inside them. A closure is
    /// one value with one entry, so what a slot holds and what a call passes are
    /// decided by the widest signature alone; the set is what the *call* is
    /// checked against, and two types that agree about the entry have to intern
    /// as one or every layout they key splits in two. `min_args` is outside
    /// them for the same reason.
    pub overloads: Option<u32>,
    /// True for `Function` itself, which is every function and not one shape
    /// of one.
    ///
    /// Outside the comparisons below, where `rest` is inside them, for the
    /// reason `overloads` is: this changes what may be assigned *into* the
    /// type, never what a value of it is. A `Function` and the
    /// `(...unknown[]) => unknown` it is spelled as hold one closure with one
    /// entry, taking the arguments packed into an array and answering a
    /// tagged word, so the two have to intern as one or every layout they key
    /// splits in two. What the flag buys is the direction: any function is a
    /// `Function`, and `tsc` refuses the same function written into a
    /// hand-spelled `(...args: unknown[]) => unknown`, which this compiler
    /// must too.
    pub any: bool,
    /// The receiver the entry takes, ahead of its parameters: a method
    /// written in an object literal, a `function(this: T)`, or a method
    /// member of a type, whose `this` is the object it is called on rather
    /// than the frame it was written in. `None` is an ordinary closure.
    ///
    /// Whether there is one is inside the comparisons below, because it is
    /// part of the ABI: a call through one passes the receiver first, and a
    /// body compiled to take one reads its first parameter as `this`. What
    /// it is, is not: it is the view the body reads `this` through, which
    /// names the same members whichever layout the object is, and a type
    /// naming itself in a member would have no key otherwise.
    pub this_param: Option<Arc<Ty>>,
}

/// Parameter positions shared by call checking, overload selection and
/// argument packing. A rest tuple has a bounded length; a constrained array
/// has a minimum length and an unbounded tail.
#[derive(Clone, Copy)]
pub struct ArgumentTypes<'s> {
    pub params: &'s [Ty],
    pub min_args: usize,
    pub rest: bool,
}

impl<'s> ArgumentTypes<'s> {
    pub fn fixed_count(self) -> usize { self.params.len() - usize::from(self.rest) }

    pub fn rest_type(self) -> Option<&'s Ty> {
        self.params.last().filter(|_| self.rest)
    }

    pub fn argument_type(self, index: usize) -> Option<&'s Ty> {
        let fixed = self.fixed_count();
        if index < fixed { return self.params.get(index); }
        let rest = self.rest_type()?;
        match rest.peel_opt() {
            Ty::OpenTuple(o) => o.head.get(index - fixed).or(Some(&o.rest)),
            Ty::Any => Some(rest),
            _ => match rest.inner() {
                Ty::Array(element) => Some(element),
                Ty::Tuple(parts) => parts.get(index - fixed),
                _ => None,
            },
        }
    }

    pub fn required_count(self) -> usize {
        if let Some(rest) = self.rest_type().filter(|rest| rest.minimum_len() > 0) {
            return self.min_args.max(self.fixed_count() + rest.minimum_len());
        }
        let mut min = self.min_args;
        let fixed = self.fixed_count();
        while min > 0 && min <= fixed && matches!(self.params.get(min - 1), Some(Ty::Void)) {
            min -= 1;
        }
        min
    }

    pub fn maximum_count(self) -> Option<usize> {
        match self.rest_type().map(Ty::inner) {
            Some(Ty::Tuple(parts)) => Some(self.fixed_count() + parts.len()),
            Some(_) => None,
            None => Some(self.params.len()),
        }
    }

    pub fn takes(self, count: usize) -> bool {
        count >= self.required_count() && self.maximum_count().is_none_or(|max| count <= max)
    }

    pub fn positional_count(self) -> usize {
        self.maximum_count().unwrap_or_else(|| self.params.len().max(self.required_count()))
    }
}

impl FnTy {
    pub fn invocation_assignable_to(&self, target: &Self) -> bool {
        (!target.construct || self.construct)
            && (target.construct || !self.construct || self.callable_constructor)
            && (!target.callable_constructor || self.callable_constructor)
            && (!self.abstract_construct || target.abstract_construct)
    }

    pub fn parameter_tuple(&self, start: usize) -> TupleTy {
        let mut tuple = TupleTy::default();
        for (i, ty) in self.params.iter().enumerate().skip(start) {
            let optional = i >= self.min_args;
            tuple.push(if optional { ty.clone().opt() } else { ty.clone() }, optional);
        }
        tuple
    }

    /// The type a hint gives the parameter at this position.
    ///
    /// Past the fixed ones of a rest signature it is the rest's *element*: a
    /// callback written `(a, b) => ...` against a `(...args: T[]) => R` takes two
    /// arguments of `T`, which is what node calls it with. Reading the rest's own
    /// array type there bound `a` to the whole array and `f("abc")` on a
    /// `(a) => a.length` answered 1 where node answers 3.
    pub fn argument_type(&self, i: usize) -> Option<Ty> {
        self.arguments().argument_type(i).cloned()
    }

    pub fn arguments(&self) -> ArgumentTypes<'_> {
        ArgumentTypes { params: &self.params, min_args: self.min_args, rest: self.rest }
    }

    /// A constructor, or a chain of factory calls ending in one.
    pub fn produces_constructor(&self) -> bool {
        self.construct || match self.ret.inner() {
            Ty::Fn(next) => next.produces_constructor(),
            _ => false,
        }
    }

    /// Positions named by the signature, expanding a tuple rest. An array
    /// rest contributes one position whose type also applies beyond it.
    pub fn positional_count(&self) -> usize { self.arguments().positional_count() }

    pub fn unbounded_rest(&self) -> bool {
        self.arguments()
            .rest_type()
            .is_some_and(|t| matches!(t.peel_opt(), Ty::Any) || matches!(t.inner(), Ty::Array(_)))
    }

    pub fn required_count(&self) -> usize { self.arguments().required_count() }

    /// Every parameter required, which is what a type says where nothing has
    /// told it which ones were written with a `?`.
    pub fn new(params: Vec<Ty>, ret: Ty) -> FnTy {
        FnTy { properties: None, min_args: params.len(), params, ret, construct: false, callable_constructor: false, abstract_construct: false, rest: false, overloads: None, any: false, this_param: None }
    }

    /// For a parameter list read off the source, which is the only place that
    /// knows either of these: how few arguments a call may pass, and whether
    /// the last parameter collects the rest of them.
    pub fn with_rest(params: Vec<Ty>, ret: Ty, min_args: usize, rest: bool) -> FnTy {
        FnTy { properties: None, params, ret, construct: false, callable_constructor: false, abstract_construct: false, min_args, rest, overloads: None, any: false, this_param: None }
    }

    /// `(...args: [A, B]) => R` held as the `(a: A, b: B) => R` it is to
    /// TypeScript, so a closure of it takes its arguments one by one rather
    /// than as a tuple built for each call and taken apart in the callee.
    /// That is what a generic `(...args: A) => void` instantiated at a tuple
    /// is, which an emitter's typed listener list is. A tuple with an
    /// optional element stays packed: its length is part of what it says.
    pub fn spread_tuple_rest(mut self) -> FnTy {
        if !self.rest || self.any {
            return self;
        }
        let Some(Ty::Tuple(parts)) = self.params.last() else { return self };
        if parts.required_count() != parts.len() {
            return self;
        }
        let parts = parts.clone();
        let fixed = self.params.len() - 1;
        self.params.pop();
        self.params.extend(parts.as_slice().iter().cloned());
        if self.min_args >= fixed {
            self.min_args = fixed + parts.len();
        }
        self.rest = false;
        self
    }

    /// `Function`: everything in, packed into one array, and a tagged word
    /// out. Every function is assignable to it and a call through one is
    /// checked against nothing, which is what the name means in TypeScript.
    pub fn any_fn() -> FnTy {
        FnTy {
            params: vec![Ty::Array(Arc::new(Ty::Unknown))],
            ret: Ty::Unknown,
            properties: None,
            construct: false, callable_constructor: false, abstract_construct: false,
            min_args: 0,
            rest: true,
            overloads: None,
            any: true,
            this_param: Some(Arc::new(Ty::Any)),
        }
    }

    pub fn any_fn_with_this() -> FnTy {
        Self::any_fn()
    }

    pub fn any_ctor() -> FnTy {
        FnTy {
            params: vec![Ty::Array(Arc::new(Ty::Unknown))],
            ret: Ty::Unknown,
            properties: None,
            construct: true, callable_constructor: false, abstract_construct: false,
            min_args: 0,
            rest: true,
            overloads: None,
            any: true,
            this_param: None,
        }
    }
}

impl FnTy {
    #[expect(clippy::type_complexity)]
    fn storage_key(&self) -> (&[Ty], &Ty, bool, bool, bool, bool, Option<&Ty>, Option<u32>) {
        (&self.params, &self.ret, self.rest, self.construct, self.callable_constructor, self.abstract_construct,
            self.this_param.as_deref(), self.properties)
    }
}

impl PartialEq for FnTy {
    fn eq(&self, other: &FnTy) -> bool {
        self.storage_key() == other.storage_key()
    }
}

impl Eq for FnTy {}

impl std::hash::Hash for FnTy {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.storage_key().hash(state);
    }
}

impl PartialOrd for FnTy {
    fn partial_cmp(&self, o: &FnTy) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for FnTy {
    fn cmp(&self, other: &FnTy) -> std::cmp::Ordering {
        self.storage_key().cmp(&other.storage_key())
    }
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
    /// Whether this type names an entry of a table one reading of the program
    /// numbers as it goes: a layout, a sum or a discriminated union. The next
    /// reading may number the same type differently, so only a type that
    /// names none of them means the same thing to both. A `FormData`'s entry
    /// union is interned first in every reading, so it is not one of them.
    pub fn numbered_by_reading(&self) -> bool {
        self.any_part(&mut |t| matches!(t, Ty::Shape(_) | Ty::Iface(_) | Ty::Sum(_) | Ty::Union(_)))
    }

    /// Whether `f` holds of this type or of any type it is made of.
    pub fn any_part(&self, f: &mut impl FnMut(&Ty) -> bool) -> bool {
        if f(self) {
            return true;
        }
        match self {
            Ty::Array(t) | Ty::Opt(t, _) | Ty::Dict(t) | Ty::Set(t) | Ty::Promise(t) | Ty::Iter(t)
            | Ty::ArrayMin(t, _) | Ty::RowIter(t) | Ty::PgStatement(t) | Ty::Statement(t)
            | Ty::AsyncGen(t) | Ty::AsyncLocalStorage(t)
            | Ty::PortEvent(t) | Ty::ReadableStream(t)
            | Ty::StreamReader(t) | Ty::StreamController(t) | Ty::WritableStream(t)
            | Ty::StreamWriter(t) | Ty::TransformController(t) | Ty::Awaitable(t) | Ty::Group(t) => t.any_part(f),
            Ty::Map(a, b) | Ty::Worker(a, b) | Ty::MessagePort(a, b) | Ty::MessageChannel(a, b)
            | Ty::TransformStream(a, b) | Ty::Indexed { object: a, value: b } => a.any_part(f) || b.any_part(f),
            Ty::Gen(a, b, c) => a.any_part(f) || b.any_part(f) || c.any_part(f),
            Ty::Tuple(ts) => ts.iter().any(|t| t.any_part(f)),
            Ty::OpenTuple(o) => {
                o.array.any_part(f) || o.head.iter().any(|t| t.any_part(f)) || o.rest.any_part(f)
            }
            Ty::Fn(sig) => sig.params.iter().any(|t| t.any_part(f)) || sig.ret.any_part(f),
            _ => false,
        }
    }

    /// Exact intersections for primitive types and their finite literal sets.
    /// Object intersections require declaration/layout metadata instead.
    pub fn intersect_primitive(&self, other: &Self) -> Option<Self> {
        fn base(ty: &Ty) -> Option<u8> {
            Some(match ty {
                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => 0,
                Ty::Num | Ty::NumSet(_) => 1,
                Ty::Bool | Ty::BoolLit(_) => 2,
                Ty::BigInt => 3,
                Ty::Symbol | Ty::UniqueSym(_) => 4,
                _ => return None,
            })
        }
        fn overlap<T: Eq + std::hash::Hash + Ord + Clone>(left: &[T], right: &[T]) -> Vec<T> {
            let right: rustc_hash::FxHashSet<&T> = right.iter().collect();
            let mut values: Vec<T> = left.iter().filter(|value| right.contains(*value)).cloned().collect();
            values.sort_unstable();
            values.dedup();
            values
        }
        if matches!(self, Self::Never) || matches!(other, Self::Never) { return Some(Self::Never); }
        if base(self)? != base(other)? { return Some(Self::Never); }
        Some(match (self, other) {
            (Self::Str, ty) | (ty, Self::Str)
                | (Self::Num, ty) | (ty, Self::Num)
                | (Self::Bool, ty) | (ty, Self::Bool)
                | (Self::Symbol, ty) | (ty, Self::Symbol) => ty.clone(),
            (Self::NumSet(left), Self::NumSet(right)) => {
                let values = overlap(left, right);
                if values.is_empty() { Self::Never } else { Self::NumSet(values) }
            }
            (left, right) if left.string_literals().is_some() => {
                let mut values = overlap(left.string_literals()?, right.string_literals()?);
                match values.len() {
                    0 => Self::Never,
                    1 => Self::StrLit(values.pop().expect("one literal")),
                    _ => Self::StrSet(values),
                }
            }
            _ if self == other => self.clone(),
            // Distinct boolean literals have no common value.
            _ => Self::Never,
        })
    }

    pub fn tuple(elements: Vec<Ty>) -> Ty { Ty::Tuple(TupleTy::required(elements)) }

    /// The finite string values a type names. `never` names no values.
    pub fn string_literals(&self) -> Option<&[String]> {
        match self {
            Ty::StrLit(value) => Some(std::slice::from_ref(value)),
            Ty::StrSet(values) => Some(values),
            Ty::Never => Some(&[]),
            _ => None,
        }
    }

    /// The declared named members, independently of the value's runtime ABI.
    /// A callable still uses a closure, even when its members have a shape.
    pub fn named_shape(&self) -> Option<u32> {
        match self.inner() {
            Ty::Shape(i) | Ty::Iface(i) => Some(*i),
            Ty::Fn(sig) => sig.properties,
            _ => None,
        }
    }

    /// True when values of this type are a single pointer, so `T | null` costs
    /// nothing beyond allowing the null pointer.
    ///
    /// See `opt_boxed`: a `number` is not one of these and still needs no box.
    pub fn is_ptr(&self) -> bool {
        if let Ty::Indexed { object, .. } = self { return object.is_ptr(); }
        // Every builtin object is one, which is the whole of the table.
        //
        // The eight below carry another type, so they have no row in it and
        // have to be named here. `opt_boxed` is what reads this and a type
        // missing from it is answered "not a pointer", which makes
        // `Channel<string> | null` a boxed double holding a pointer: IR that
        // does not verify, which is the good case, or a load of the wrong
        // width, which is not.
        matches!(
            self,
            Ty::Worker(..)
                | Ty::MessagePort(..)
                | Ty::PortEvent(_)
                | Ty::MessageChannel(..)
                | Ty::AsyncLocalStorage(_)
                | Ty::Statement(_)
                | Ty::PgStatement(_)
                | Ty::RowIter(_)
                | Ty::Str
                | Ty::StrLit(_)
                | Ty::StrSet(_)
                | Ty::Iface(_)
                | Ty::Union(_)
                | Ty::Sum(_)
                | Ty::Unknown
                | Ty::Any
                | Ty::Array(_)
                | Ty::ArrayMin(..)
                | Ty::OpenTuple(_)
                | Ty::TypedArray(_)
                | Ty::Class(_)
                | Ty::Addon(_)
                | Ty::Module(_)
                | Ty::Shape(_)
                | Ty::Fn(_)
                | Ty::Map(..)
                | Ty::Dict(_)
                | Ty::Set(_)
                | Ty::Promise(_)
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
                | Ty::Awaitable(_)
                | Ty::Group(_)
                | Ty::Tuple(_)
                | Ty::Null
                | Ty::Undef
                | Ty::Never
        ) || builtin(self).is_some()
    }

    pub fn ll(&self) -> &'static str {
        match self {
            Ty::Num | Ty::NumSet(_) => "double",
            Ty::Bool | Ty::BoolLit(_) => "i1",
            Ty::Void => "void",
            // A `never` is pointer-shaped where a value of it is *held*, and
            // nothing where a function *answers* it. The two are different
            // questions and this is the first: `assertNever(x: never)` has a
            // parameter to take and `const n: never = k` has a slot to write,
            // and neither has a width if this says `void`. What a function
            // returning `never` declares is `ll_ret`'s to say.
            //
            // No value of the type exists, so the slot is never meaningfully
            // read. What it buys is that the code around it is well formed,
            // which is what an exhaustiveness check needs: the branch is
            // unreachable and still has to compile.
            Ty::Never => "ptr",
            // An optional number is a double with two of its NaNs spoken for,
            // so it is held exactly as a number is. See `opt_boxed`.
            Ty::Opt(inner, _) if inner.is_num() => "double",
            _ => "ptr",
        }
    }

    /// LLVM type in return position, where `never` is nothing rather than a
    /// pointer: a function of that type does not return, so there is no value
    /// for the caller to read and `ret void` is what its blocks end with.
    pub fn ll_ret(&self) -> &'static str {
        match self {
            Ty::Never => "void",
            other => other.ll(),
        }
    }

    /// `ll_ret` once representation selection has run: what a body declares
    /// it answers and what a call to it by name or through its class reads.
    /// The two have to be one type, because WebAssembly checks an indirect
    /// call's against the function's and traps where they differ.
    pub fn ll_ret_repr(&self, r: Repr) -> &'static str {
        match self {
            Ty::Never => "void",
            other => other.ll_repr(r),
        }
    }

    /// LLVM type once representation selection has run.
    pub fn ll_repr(&self, r: Repr) -> &'static str {
        match self {
            Ty::Num | Ty::NumSet(_) => r.ll(),
            // An optional number is always the double form: the absence is a
            // NaN, and an `i64` has no room for one.
            other => other.ll(),
        }
    }

    /// The LLVM type a field holds a value of this type as: `ll_repr`, but a
    /// `void` member is the pointer an `undefined` is, as a `void` parameter
    /// is, `void` being an LLVM type only in result position.
    pub fn ll_held(&self, r: Repr) -> &'static str {
        match self {
            Ty::Void => "ptr",
            other => other.ll_repr(r),
        }
    }

    /// The size and alignment of a value held in a field or an element.
    ///
    /// A number is eight bytes under either representation and an optional
    /// number is a double with two NaNs spoken for, so both are eight; a
    /// boolean is a byte. Everything else is a pointer, which is what `ll`
    /// answers for it, and how wide a pointer is belongs to the target: the
    /// same class is sixteen bytes on x86-64 and twelve on wasm32, and the
    /// runtime is compiled for the same target, so the two agree.
    pub fn layout(&self, r: Repr, t: crate::target::Target) -> (u64, u64) {
        match self {
            Ty::Bool | Ty::BoolLit(_) => (1, 1),
            // Runtime containers without element operations use eight-byte slots.
            Ty::Void => (8, 8),
            // `ll()` maps `Ty::Never` to `ptr` (an 8-byte/ptr-sized LLVM struct
            // field), so its layout size/alignment must match `ptr` or `ts_alloc`
            // under-allocates structs carrying a `never` field.
            Ty::Never => (t.ptr_bytes, t.ptr_bytes),
            Ty::Num | Ty::NumSet(_) => match r {
                Repr::Int | Repr::F64 => (8, 8),
            },
            Ty::Opt(inner, _) if inner.is_num() => (8, 8),
            _ => (t.ptr_bytes, t.ptr_bytes),
        }
    }

    /// The element type of an array, if this is one.
    pub fn into_elem(self) -> Option<Ty> {
        match self {
            Ty::Array(e) => Some(Arc::unwrap_or_clone(e)),
            // `arguments` is a `TsArray` of `unknown` under its own name, so a
            // spread of one walks the same payload: `body(self, ...arguments)`
            // in `dual` is the shape that needs it.
            Ty::Arguments => Some(Ty::Unknown),
            _ => None,
        }
    }

    /// A `number`, including the sets of literal ones.
    ///
    /// They are held exactly as a `number` is: the same eight bytes, the same
    /// representation choice, the same arithmetic. What a set adds is which
    /// values a program may write, which is a question for the checker and
    /// nothing below it. Answering `false` here would make `100 | 101` a type
    /// arithmetic refuses.
    pub fn is_num(&self) -> bool {
        matches!(self, Ty::Num | Ty::NumSet(_))
    }

    /// A `string` or a literal type of one, the way `is_bool` reads a boolean.
    pub fn is_str(&self) -> bool {
        matches!(self, Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
    }

    /// A `boolean` or one of the two values of one, which are held the same
    /// way and differ only in what the checker knows about them.
    pub fn is_bool(&self) -> bool {
        matches!(self, Ty::Bool | Ty::BoolLit(_))
    }

    /// The type with any string literal type widened to `string`.
    ///
    /// A literal type has every member `string` has, so looking one up goes
    /// through this rather than every lookup site learning about them.
    pub fn widen_lits(&self) -> Ty {
        match self {
            Ty::StrLit(_) | Ty::StrSet(_) => Ty::Str,
            Ty::NumSet(_) => Ty::Num,
            Ty::BoolLit(_) => Ty::Bool,
            Ty::UniqueSym(_) => Ty::Symbol,
            Ty::Opt(t, n) => t.widen_lits().opt_with(*n),
            other => other.clone(),
        }
    }

    /// Strips the nullish part, leaving the underlying type.
    /// Through an `Opt` and no further, which is what a hint is read through:
    /// `inner` also strips `ArrayMin`, and a reader asking whether the
    /// position wanted a non-empty array has to be able to see one.
    pub fn peel_opt(&self) -> &Ty {
        match self {
            Ty::Opt(t, _) => t.peel_opt(),
            other => other,
        }
    }

    pub fn inner(&self) -> &Ty {
        match self {
            Ty::Any => &Ty::Unknown,
            Ty::Opt(t, _) => t.inner(),
            Ty::ArrayMin(t, _) => t.inner(),
            Ty::OpenTuple(o) => o.array.inner(),
            Ty::Indexed { object, .. } => object.inner(),
            other => other,
        }
    }

    /// The length guaranteed by a tuple or a constrained array. This is a
    /// type constraint, not proof for eliminating runtime bounds checks.
    pub fn minimum_len(&self) -> usize {
        match self {
            Ty::ArrayMin(_, minimum) => *minimum,
            Ty::OpenTuple(o) => o.min_len,
            Ty::Tuple(items) => items.required_count(),
            _ => 0,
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
            Ty::Null if n.undef => Ty::Opt(Arc::new(Ty::Null), Nullish { null: true, undef: true }),
            Ty::Undef if n.null => Ty::Opt(Arc::new(Ty::Null), Nullish { null: true, undef: true }),
            Ty::Null | Ty::Undef => self,
            // `unknown` already admits both: `undefined` is the null pointer
            // it may be and `null` is one of the six shapes. Wrapping it would
            // give one set of values two spellings that compare unequal.
            Ty::Unknown | Ty::Any => self,
            Ty::Opt(t, m) => Ty::Opt(t, m.union(n)),
            other => Ty::Opt(Arc::new(other), n),
        }
    }

    /// A generator of `elem` whose body returns nothing and reads nothing it
    /// is sent, which is every generator whose type said only what it yields.
    pub fn generator(elem: Ty) -> Ty {
        Ty::Gen(Arc::new(elem), Arc::new(Ty::Void), Arc::new(Ty::Unknown))
    }

    /// The `value` of the step a generator returning this ends on: what its
    /// body returned, or `undefined` after that step or where it ran off its
    /// end.
    pub fn generator_end(&self) -> Ty {
        match self {
            Ty::Void | Ty::Undef => Ty::Undef,
            Ty::Unknown | Ty::Any => self.clone(),
            r if r.nullish().is_some_and(|n| n.undef) => r.clone(),
            r => r.clone().opt(),
        }
    }

    /// `T | undefined`, which is what a missing lookup produces.
    pub fn opt(self) -> Ty {
        self.opt_with(Nullish::UNDEF)
    }

    pub fn is_opt(&self) -> bool {
        self.nullish().is_some()
    }

    /// The same type with `undefined` taken out of it, `null` left where it
    /// was. What a default on a parameter proves: the value that arrives may
    /// be absent and the default is what replaces it, so inside the body it
    /// is not.
    pub fn without_undef(self) -> Ty {
        match self {
            Ty::Undef => Ty::Never,
            Ty::Opt(t, n) if n.undef => {
                if n.null { Ty::Opt(t, Nullish::NULL) } else { Arc::unwrap_or_clone(t) }
            }
            other => other,
        }
    }

    /// Whether a value of type `self` can be used where `want` is expected.
    /// Whether a refusal is standing anywhere inside this type.
    ///
    /// `Ty::Error` absorbs, and it has to absorb through whatever carries it or
    /// it is not the recovery type it claims to be: the point of it is that a
    /// construct refused once is not refused again under a name nobody wrote.
    ///
    /// The leaf arm is spelled out rather than left to `_` on purpose. A new
    /// variant that carries a type is a compile error here, which is what stops
    /// this quietly answering `false` for it the way five earlier readers of
    /// the builtin table each did.
    pub fn refused(&self) -> bool {
        match self {
            Ty::Error => true,
            Ty::Indexed { object, value } => object.refused() || value.refused(),
            // The class it names was declared, so nothing about it was refused.
            Ty::Addon(_) => false,
            Ty::Module(_) => false,
            Ty::Array(t)
            | Ty::ArrayMin(t, _)
            | Ty::Opt(t, _)
            | Ty::Dict(t)
            | Ty::Set(t)
            | Ty::Promise(t)
            | Ty::Iter(t)
            | Ty::AsyncGen(t)
            | Ty::AsyncLocalStorage(t)
            | Ty::PortEvent(t)
            | Ty::ReadableStream(t)
            | Ty::StreamReader(t)
            | Ty::StreamController(t)
            | Ty::WritableStream(t)
            | Ty::StreamWriter(t)
            | Ty::TransformController(t)
            | Ty::Awaitable(t)
            // What a statement answers is a type, so a refusal inside it is
            // one here: `Statement` is in this arm rather than the leaf one
            // below for the reason the comment above gives.
            | Ty::Statement(t)
            | Ty::PgStatement(t)
            | Ty::RowIter(t)
            | Ty::Group(t) => t.refused(),
            Ty::Map(k, v) | Ty::TransformStream(k, v) => k.refused() || v.refused(),
            Ty::OpenTuple(o) => {
                o.array.refused() || o.head.iter().any(Ty::refused) || o.rest.refused()
            }
            Ty::Gen(y, r, n) => y.refused() || r.refused() || n.refused(),
            Ty::Tuple(ts) => ts.iter().any(Ty::refused),
            Ty::Fn(f) => f.ret.refused() || f.params.iter().any(Ty::refused),
            Ty::Num
            | Ty::BigInt
            | Ty::Bool
            | Ty::Str
            | Ty::Void
            | Ty::Null
            | Ty::Undef
            | Ty::Never
            | Ty::TypedArray(_)
            | Ty::ArrayBuffer
            | Ty::SharedArrayBuffer
            | Ty::DataView
            | Ty::RawJson
            | Ty::Symbol
            | Ty::UniqueSym(_)
            | Ty::Class(_)
            | Ty::Shape(_)
            | Ty::Iface(_)
            | Ty::StrLit(_)
            | Ty::BoolLit(_)
            | Ty::StrSet(_)
            | Ty::NumSet(_)
            | Ty::Union(_)
            | Ty::Sum(_)
            | Ty::Database
            | Ty::Sql
            | Ty::SqlConn
            | Ty::Library
            | Ty::NativeHandle
            | Ty::Session
            | Ty::Foreign(_)
            | Ty::Unknown
            | Ty::Described
            | Ty::Any
            | Ty::Regex
            | Ty::MatchResult
            | Ty::TemplateStrings
            | Ty::Arguments
            | Ty::RegExp
            | Ty::Wasi
            | Ty::Readline
            | Ty::Hash
            | Ty::Hmac
            | Ty::Cipher
            | Ty::Decipher
            | Ty::SecureContext
            | Ty::Zlib
            | Ty::StreamWrap
            | Ty::HttpParser
            | Ty::CryptoKey
            | Ty::KeyObject
            | Ty::WasmMemory
            | Ty::Console
            | Ty::Region
            | Ty::Stdio
            | Ty::Date
            | Ty::Stats
            | Ty::BigIntStats
            | Ty::StatWatcher
            | Ty::FsWatcher
            | Ty::Dirent
            | Ty::Process
            | Ty::PerfEntry
            | Ty::IntervalHistogram
            | Ty::Dir
            | Ty::FileHandle
            | Ty::Socket
            | Ty::Listener
            | Ty::UdpSocket
            | Ty::IncomingMessage
            | Ty::DgramSocket
            | Ty::Server
            | Ty::Request
            | Ty::Response
            | Ty::Headers
            | Ty::TextDecoder
            | Ty::TextEncoder
            | Ty::StringDecoder
            | Ty::AsyncResource
            | Ty::Timeout
            | Ty::Immediate
            | Ty::Worker(..)
            | Ty::ParScope
            | Ty::MessagePort(..)
            | Ty::MessageChannel(..)
            | Ty::JsValue
            | Ty::GpuValue
            | Ty::SkiaValue
            | Ty::AudioValue
            | Ty::MediaValue
            | Ty::Blob
            | Ty::File
            | Ty::WebSocket
            | Ty::Event
            | Ty::MessageEvent
            | Ty::CloseEvent
            | Ty::ErrorEvent
            | Ty::CustomEvent
            | Ty::EventTarget
            | Ty::WsServer
            | Ty::WritableController
            | Ty::TextDecoderStream
            | Ty::TextEncoderStream
            | Ty::Url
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
            | Ty::Controller
            | Ty::Http2Session
            | Ty::QuicEndpoint
            | Ty::QuicSession
            | Ty::Signal => false,
        }
    }

    /// Deliberately narrow: no structural subtyping, no numeric widening.
    pub fn assignable_to(&self, want: &Ty) -> bool {
        if self == want || *self == Ty::Never {
            return true;
        }
        // A construct already refused says nothing about what may be stored in
        // it or read out of it, in either direction. `tsc`'s own recovery type
        // is an `any` for this reason: an error type that took part in the
        // lattice would report a second error at every use, naming a type
        // nobody wrote.
        //
        // Through whatever carries it, because that is where one arrives: a
        // lambda whose parameters nothing could type is a function type of
        // refusals, and an `async` body that answers one answers a promise of
        // one. Reading only the top said `expected `Promise<<refused>>`, found
        // `void``, which is the same cascade with the recovery type's own name
        // in it.
        if self.refused() || want.refused() {
            return true;
        }
        match (self, want) {
            // Identical tuple slots can admit more missing trailing values
            // without changing representation; the reverse loses an arity guarantee.
            (Ty::Tuple(a), Ty::Tuple(b)) if a.as_slice() == b.as_slice() => {
                a.required_count() >= b.required_count()
            }

            // Erasing a minimum length preserves the array and its aliases.
            (Ty::ArrayMin(a, _), w) if !matches!(w, Ty::ArrayMin(..) | Ty::OpenTuple(_) | Ty::Opt(..) | Ty::Awaitable(_) | Ty::Sum(_)) => a.assignable_to(w),
            // A source must guarantee every required position in the target.
            (Ty::ArrayMin(a, am), Ty::ArrayMin(b, bm)) => am >= bm && a.assignable_to(b),
            (Ty::OpenTuple(a), w) if !matches!(w, Ty::OpenTuple(_) | Ty::ArrayMin(..) | Ty::Opt(..) | Ty::Awaitable(_) | Ty::Sum(_)) => a.array.assignable_to(w),
            (Ty::OpenTuple(a), Ty::ArrayMin(b, bm)) => a.min_len >= *bm && a.array.assignable_to(b),
            (Ty::OpenTuple(a), Ty::OpenTuple(b)) => {
                a.min_len >= b.min_len
                    && a.rest.assignable_to(&b.rest)
                    && (0..a.head.len().max(b.head.len())).all(|i| {
                        let lhs = a.head.get(i).unwrap_or(&a.rest);
                        let rhs = b.head.get(i).unwrap_or(&b.rest);
                        lhs.assignable_to(rhs)
                    })
            }
            (Ty::Tuple(items), Ty::OpenTuple(o)) => {
                items.required_count() >= o.min_len
                    && items.iter().enumerate().all(|(i, t)| t.assignable_to(o.head.get(i).unwrap_or(&o.rest)))
            }
            (Ty::Tuple(items), Ty::ArrayMin(b, minimum)) => {
                items.required_count() >= *minimum
                    && match b.inner() {
                        Ty::Array(e) => items.iter().all(|i| i.assignable_to(e)),
                        _ => false,
                    }
            }

            (Ty::Null, w) => w.nullish().is_some_and(|n| n.null),
            (Ty::Undef, w) => w.nullish().is_some_and(|n| n.undef),
            (Ty::Void, w) if *w != Ty::Undef && w.nullish().is_some_and(|n| n.undef) => true,
            // A `Buffer` is a `Uint8Array`, which `compatible_inner` in the
            // checker already says. Both relations are read, and the builder
            // reads this one: `tagged_member_for` asks it which member of a
            // union a value belongs under, and a `Buffer` that found none was
            // handed through untagged. A sum keeps its tag in the low three
            // bits, so that pointer read back as tag zero, the tag reserved
            // for the values that are not there, and
            // `const c: string | Uint8Array = Buffer.from("hello world")`
            // answered 0 for `c.length` and leaked the buffer.
            (Ty::TypedArray(Prim::U8B), Ty::TypedArray(Prim::U8)) => true,
            // A `File` is a `Blob`: same `TsBlob` header with `name` and
            // `lastModified` beside it, matching `compatible_inner`.
            (Ty::File, Ty::Blob) => true,
            // A `RegExpMatchArray` is an `Array<string>`, and is one here word
            // for word: the array is its first field, and releasing one as an
            // array reaches the rest through `TS_ARRAY_MATCH`.
            (Ty::MatchResult | Ty::TemplateStrings, Ty::Array(e)) if **e == Ty::Str => true,
            // And a list of them is a list of `Uint8Array`s, which is what
            // `Buffer.concat` and node's `readonly Uint8Array[]` parameters
            // take. Sound where array covariance in general is not, because
            // the two are one object with one element layout.
            (Ty::Array(a), Ty::Array(b))
                if matches!((a.inner(), b.inner()), (Ty::TypedArray(Prim::U8B), Ty::TypedArray(Prim::U8))) =>
            {
                true
            }
            // A literal string is a `string`, and one of a set of them.
            // Nothing goes the other way: widening `string` back to a literal
            // would accept every string where one value was meant.
            (Ty::StrLit(_) | Ty::StrSet(_), Ty::Str) => true,
            (Ty::UniqueSym(_), Ty::Symbol) => true,
            // A literal boolean is a `boolean`. Nothing goes the other way:
            // widening `boolean` back would accept `true` where `false` was
            // meant.
            (Ty::BoolLit(_), Ty::Bool) => true,
            (Ty::StrLit(a), Ty::StrSet(w)) => w.contains(a),
            (Ty::StrSet(a), Ty::StrSet(w)) => a.iter().all(|m| w.contains(m)),
            // A set of numeric literals is a `number`, and one of a wider set.
            // Nothing goes the other way, for the reason a string literal does
            // not: widening `number` back would accept every number where
            // three values were meant.
            (Ty::NumSet(_), Ty::Num) => true,
            (Ty::NumSet(a), Ty::NumSet(w)) => a.iter().all(|m| w.contains(m)),
            (Ty::Opt(s, sn), Ty::Opt(w, wn)) => {
                wn.covers(*sn) && (**s == Ty::Null || s.assignable_to(w))
            },
            (s, Ty::Opt(w, _)) => s.assignable_to(w),
            // Either the value or a promise of it, which is the whole of what
            // the type means. A callback answering `Promise<void> | undefined`
            // (e.g. a `ReadableStream` `cancel`) also fits `void | Promise<void>`.
            (Ty::Opt(p, n), Ty::Awaitable(w))
                if !n.null
                    && **w == Ty::Void
                    && matches!(**p, Ty::Promise(ref inner) if **inner == Ty::Void) =>
            {
                true
            }
            (Ty::Promise(p), Ty::Awaitable(w)) => p.assignable_to(w),
            (s, Ty::Awaitable(w)) => s.assignable_to(w),
            // A function may answer something more specific than the position
            // asks for. That is ordinary return covariance and it is the only
            // direction that is sound: the parameters have to match exactly,
            // because a caller passes what the target's type promised.
            (Ty::Fn(a), Ty::Fn(b)) if !a.invocation_assignable_to(b) => false,
            (Ty::Fn(a), Ty::Fn(b)) if b.properties.is_some() && a.properties != b.properties => false,
            (Ty::Fn(a), Ty::Fn(b)) if a.params == b.params => a.ret.assignable_to(&b.ret),
            // `Function` is every function, which is the one place a
            // parameter list need not match. What makes it sound is that a
            // value written into one is adapted rather than reinterpreted:
            // `Builder::convert` wraps it in a thunk that reads the packed
            // arguments back into the shape the body was compiled for. A
            // hand-spelled `(...args: unknown[]) => unknown` is not this and
            // still matches exactly, which is what `tsc` does.
            //
            // Both ways round, because `(...args: any[]) => any` is the other
            // spelling of it and `any` is bivariant in `tsc` at either end:
            // `dual` answers that type and Effect writes the answer into an
            // overload set every time.
            (Ty::Fn(a), Ty::Fn(b)) if a.any || b.any => true,
            _ => false,
        }
    }
}

impl std::fmt::Display for Ty {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Ty::Num => f.write_str("number"),
            Ty::Bool => f.write_str("boolean"),
            // Under the class's own name, because that is what the program
            // wrote and the fact that an addon made it is not something a
            // message should have to explain.
            Ty::Addon(c) => f.write_str(c),
            // Never a type a program wrote. It is one member of an `unknown`,
            // so an `unknown` is what a reader of a message would call it.
            Ty::Described => f.write_str("unknown"),
            Ty::Str => f.write_str("string"),
            Ty::Void => f.write_str("void"),
            Ty::Null => f.write_str("null"),
            Ty::Undef => f.write_str("undefined"),
            Ty::Never => f.write_str("never"),
            // It should never reach a message: every operation on it answers
            // itself, so nothing downstream has anything to report. Spelled
            // out rather than left to a catch-all so that one which does reach
            // a message says where it came from.
            Ty::Error => f.write_str("<refused>"),
            Ty::Array(t) => write!(f, "{t}[]"),
            Ty::Indexed { object, value } => write!(f, "{object} & Record<string, {value}>"),
            // The way the program wrote it, which is a tuple with a rest
            // rather than an array with a promise on it.
            Ty::ArrayMin(t, minimum) => {
                let element = match t.inner() { Ty::Array(e) => e.as_ref(), other => other };
                f.write_str("[")?;
                for _ in 0..*minimum { write!(f, "{element}, ")?; }
                write!(f, "...{element}[]]")
            }
            Ty::OpenTuple(o) => {
                f.write_str("[")?;
                for (i, t) in o.head.iter().enumerate() {
                    if i > 0 { f.write_str(", ")?; }
                    write!(f, "{t}")?;
                }
                if !o.head.is_empty() { f.write_str(", ")?; }
                write!(f, "...{}[]]", o.rest)
            }
            Ty::TypedArray(p) => f.write_str(p.name()),
            Ty::Class(n) => f.write_str(n),
            Ty::Shape(i) => write!(f, "object#{i}"),
            Ty::Iface(i) => write!(f, "interface#{i}"),
            Ty::Opt(t, n) => {
                write!(f, "{t}")?;
                if n.null && **t != Ty::Null {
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
            Ty::Gen(t, r, n) if **r == Ty::Void && **n == Ty::Unknown => write!(f, "Generator<{t}>"),
            Ty::Gen(t, r, n) => write!(f, "Generator<{t}, {r}, {n}>"),
            Ty::AsyncGen(t) => write!(f, "AsyncGenerator<{t}>"),
            Ty::Controller => f.write_str("AbortController"),
            Ty::Signal => f.write_str("AbortSignal"),
            Ty::Stats => f.write_str("Stats"),
            Ty::BigIntStats => f.write_str("BigIntStats"),
            Ty::StatWatcher => f.write_str("StatWatcher"),
            Ty::FsWatcher => f.write_str("FSWatcher"),
            Ty::Dirent => f.write_str("Dirent"),
            Ty::PerfEntry => f.write_str("PerformanceEntry"),
            Ty::IntervalHistogram => f.write_str("IntervalHistogram"),
            Ty::Process => f.write_str("ProcessHandle"),
            Ty::Dir => f.write_str("Dir"),
            Ty::Date => f.write_str("Date"),
            Ty::Stdio => f.write_str("WriteStream"),
            Ty::Console => f.write_str("Console"),
            Ty::Region => f.write_str("Region"),
            Ty::FileHandle => f.write_str("FileHandle"),
            Ty::Socket => f.write_str("Socket"),
            Ty::Listener => f.write_str("Listener"),
            Ty::UdpSocket => f.write_str("UdpSocket"),
            // Node's own names, qualified because `Server` is the HTTP one
            // here and a message naming two different types the same way is
            // worse than a long name.
            Ty::DgramSocket => f.write_str("dgram.Socket"),
            Ty::IncomingMessage => f.write_str("http.IncomingMessage"),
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
            Ty::NumberFormat => f.write_str("Intl.NumberFormat"),
            Ty::ListFormat => f.write_str("Intl.ListFormat"),
            Ty::DurationFormat => f.write_str("Intl.DurationFormat"),
            Ty::Locale => f.write_str("Intl.Locale"),
            Ty::Collator => f.write_str("Intl.Collator"),
            Ty::RelativeFormat => f.write_str("Intl.RelativeTimeFormat"),
            Ty::DisplayNames => f.write_str("Intl.DisplayNames"),
            Ty::DateTimeFormat => f.write_str("Intl.DateTimeFormat"),
            Ty::Segmenter(_) => f.write_str("Intl.Segmenter"),
            Ty::Segments(_) => f.write_str("Segments"),
            Ty::PluralRules => f.write_str("Intl.PluralRules"),
            Ty::RawJson => f.write_str("RawJSON"),
            Ty::SearchParams => f.write_str("URLSearchParams"),
            Ty::FormData(_) => f.write_str("FormData"),
            Ty::Headers => f.write_str("Headers"),
            Ty::TextDecoder => f.write_str("TextDecoder"),
            Ty::StringDecoder => f.write_str("StringDecoder"),
            Ty::AsyncLocalStorage(v) => write!(f, "AsyncLocalStorage<{v}>"),
            Ty::AsyncResource => f.write_str("AsyncResource"),
            Ty::WebSocket => f.write_str("WebSocket"),
            Ty::WsServer => f.write_str("WebSocketServer"),
            Ty::Event => f.write_str("Event"),
            Ty::MessageEvent => f.write_str("MessageEvent"),
            Ty::CloseEvent => f.write_str("CloseEvent"),
            Ty::ErrorEvent => f.write_str("ErrorEvent"),
            Ty::CustomEvent => f.write_str("CustomEvent"),
            Ty::EventTarget => f.write_str("EventTarget"),
            Ty::JsValue => f.write_str("JsValue"),
            Ty::GpuValue => f.write_str("GPUValue"),
            Ty::SkiaValue => f.write_str("SkiaValue"),
            Ty::AudioValue => f.write_str("AudioValue"),
            Ty::MediaValue => f.write_str("MediaValue"),
            Ty::Blob => f.write_str("Blob"),
            Ty::File => f.write_str("File"),
            Ty::Timeout => f.write_str("Timeout"),
            Ty::Immediate => f.write_str("Immediate"),
            Ty::Worker(..) => f.write_str("Worker"),
            Ty::MessagePort(..) => f.write_str("MessagePort"),
            Ty::PortEvent(t) => write!(f, "MessageEvent<{t}>"),
            Ty::MessageChannel(..) => f.write_str("MessageChannel"),
            Ty::TextEncoder => f.write_str("TextEncoder"),
            Ty::Awaitable(t) => write!(f, "{t} | Promise<{t}>"),
            Ty::Group(t) => write!(f, "TaskGroup<{t}>"),
            Ty::ParScope => f.write_str("ParScope"),
            Ty::Dict(v) => write!(f, "Record<string, {v}>"),
            Ty::Union(i) => write!(f, "union#{i}"),
            Ty::Sum(i) => write!(f, "sum#{i}"),
            Ty::Unknown => f.write_str("unknown"),
            Ty::Any => f.write_str("any"),
            Ty::BigInt => f.write_str("bigint"),
            Ty::Symbol => f.write_str("symbol"),
            Ty::UniqueSym(name) => match name.strip_prefix("@@sym:") {
                Some(key) => write!(f, "Symbol.for({key:?})"),
                None => f.write_str("unique symbol"),
            },
            Ty::ArrayBuffer => f.write_str("ArrayBuffer"),
            Ty::SharedArrayBuffer => f.write_str("SharedArrayBuffer"),
            Ty::DataView => f.write_str("DataView"),
            // The two are not one type and printing them as one made every
            // message about the first unfollowable: `const r = /a/` answered
            // "`RegExp` has no property `source`" while `const r: RegExp = /a/`
            // read it. A pattern is what the builder compiled where it was
            // written and a `RegExp` is the object over the same matcher, so
            // they are named apart here and the annotation is what turns one
            // into the other.
            Ty::Regex => f.write_str("pattern"),
            Ty::RegExp => f.write_str("RegExp"),
            Ty::WasmMemory => f.write_str("WebAssembly.Memory"),
            Ty::Wasi => f.write_str("WASI"),
            Ty::Readline => f.write_str("Interface"),
            Ty::Hash => f.write_str("Hash"),
            Ty::Hmac => f.write_str("Hmac"),
            Ty::Cipher => f.write_str("Cipher"),
            Ty::Decipher => f.write_str("Decipher"),
            Ty::CryptoKey => f.write_str("CryptoKey"),
            Ty::KeyObject => f.write_str("KeyObject"),
            Ty::Zlib => f.write_str("ZlibHandle"),
            Ty::StreamWrap => f.write_str("StreamHandle"),
            Ty::HttpParser => f.write_str("HTTPParser"),
            Ty::Database => f.write_str("DatabaseSync"),
            Ty::Library => f.write_str("DynamicLibrary"),
            Ty::NativeHandle => f.write_str("NativeHandle"),
            Ty::Session => f.write_str("Session"),
            Ty::Foreign(sig) => {
                let ps: Vec<&str> = sig.params.iter().map(|p| p.name()).collect();
                write!(f, "({}) => {}", ps.join(", "), sig.ret.name())
            }
            Ty::Module(crate::loader::Dep::Builtin(m)) => write!(f, "typeof import(\"node:{m}\")"),
            Ty::Module(crate::loader::Dep::AnyBuiltin) => write!(f, "a node module"),
            Ty::Module(m) => write!(f, "typeof import({m:?})"),
            Ty::Statement(_) => f.write_str("StatementSync"),
            Ty::Sql => f.write_str("SQL"),
            Ty::SqlConn => f.write_str("SQLConnection"),
            Ty::PgStatement(_) => f.write_str("SQLStatement"),
            Ty::RowIter(e) => write!(f, "Iterator<{e}>"),
            Ty::Http2Session => f.write_str("Http2Session"),
            Ty::QuicEndpoint => f.write_str("QuicEndpoint"),
            Ty::QuicSession => f.write_str("QuicSession"),
            Ty::SecureContext => f.write_str("SecureContext"),
            Ty::MatchResult => f.write_str("RegExpMatchArray"),
            Ty::TemplateStrings => f.write_str("TemplateStringsArray"),
            Ty::Arguments => f.write_str("IArguments"),
            Ty::StrLit(v) => write!(f, "\"{v}\""),
            Ty::BoolLit(v) => write!(f, "{v}"),
            Ty::NumSet(vs) => {
                let mut first = true;
                for v in vs {
                    if !first {
                        f.write_str(" | ")?;
                    }
                    write!(f, "{v}")?;
                    first = false;
                }
                Ok(())
            }
            Ty::StrSet(vs) => {
                for (i, v) in vs.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" | ")?;
                    }
                    write!(f, "\"{v}\"")?;
                }
                Ok(())
            }
            Ty::Tuple(ts) => ts.fmt_with(f, |f, ty| write!(f, "{ty}")),
            Ty::Fn(ft) if ft.any => f.write_str("Function"),
            Ty::Fn(ft) => {
                if ft.properties.is_some() { f.write_str("(")?; }
                if ft.abstract_construct { f.write_str("abstract ")?; }
                if ft.construct { f.write_str("new ")?; }
                f.write_str("(")?;
                if let Some(t) = &ft.this_param {
                    write!(f, "this: {t}")?;
                    if !ft.params.is_empty() {
                        f.write_str(", ")?;
                    }
                }
                let last = ft.params.len().saturating_sub(1);
                for (i, p) in ft.params.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    if ft.rest && i == last {
                        f.write_str("...")?;
                    }
                    write!(f, "{p}")?;
                }
                write!(f, ") => {}", ft.ret)?;
                if let Some(properties) = ft.properties {
                    write!(f, ") & {}", Ty::Shape(properties))?;
                }
                Ok(())
            }
        }
    }
}

/// Two function types that differ only in whether the entry takes a
/// receiver, answered as the one that does.
///
/// A method written as a member and the same member written as a property
/// are one type to `tsc`, and a slot holding either adapts the other in.
pub fn same_but_receiver(a: &Ty, b: &Ty) -> Option<Ty> {
    let (Ty::Fn(x), Ty::Fn(y)) = (a.inner(), b.inner()) else { return None };
    if a.is_opt() != b.is_opt() || x.this_param.is_some() == y.this_param.is_some() {
        return None;
    }
    let mut z = (**x).clone();
    z.this_param = None;
    let mut w = (**y).clone();
    w.this_param = None;
    (z == w).then(|| if x.this_param.is_some() { a.clone() } else { b.clone() })
}

/// Whether two types are the same word to a closure's ABI.
///
/// Every closure holds one entry, so a value written into a slot of another
/// signature is called through the shape that slot declares. Where the two
/// types are the same word that costs nothing and the value goes in as it is,
/// which is what keeps a listener the same function it was: `removeEventListener`
/// compares identity, and wrapping the value would hand back a second closure
/// over the first.
///
/// Two things make them differ. The LLVM type, a `number` being a double where
/// an `unknown` is a pointer. And whether the pointer is tagged, a cell
/// carrying its member in the low bits reading as an object of that member's
/// type otherwise, which is the same width and not the same value.
pub fn abi_same(a: &Ty, b: &Ty, t: crate::target::Target) -> bool {
    // An interface pointer names a witness carrying data and a dispatch
    // table, whereas a class pointer names the instance itself.
    if matches!(a.inner(), Ty::Iface(_)) || matches!(b.inner(), Ty::Iface(_)) {
        return a == b;
    }
    if let (Ty::Fn(a), Ty::Fn(b)) = (a.inner(), b.inner()) {
        return fn_abi_same(a, b, t);
    }
    // `any` and `unknown` (and `Opt` wrapping either) share the identical
    // `TsValue` tagged representation.
    if matches!(a.inner(), Ty::Unknown) && matches!(b.inner(), Ty::Unknown) {
        return true;
    }
    let tagged = |t: &Ty| matches!(t.inner(), Ty::Sum(_) | Ty::Unknown | Ty::Any);
    if tagged(a) || tagged(b) {
        // Two cells number their members differently, so the same pointer
        // reads as a different member in each: that is what `SumRetag`
        // exists for and it is not something a body can be handed instead of.
        return a == b;
    }
    a.ll_ret() == b.ll_ret()
}

/// Whether two function types are the same entry, so a value of one may be
/// held as the other without an adapter.
///
/// The arity and the rest have to agree, a call site passing what the slot
/// declares, and every parameter and the return have to be the same word.
///
/// On WebAssembly the two have to be the same signature outright. A native
/// call passes its arguments in registers and a body that reads fewer of
/// them, or leaves an answer nobody reads, is the ordinary calling
/// convention; a `call_indirect` checks the callee's type against the
/// call's and traps on any difference. So there a body declaring fewer
/// parameters than the slot passes goes behind an adapter, which keeps its
/// identity through `TsClosureRef.identity` the way every adapter does.
/// Whether a value of one member of a tagged type is the word another member
/// holds, so that moving it between the two is a retag: a function is called
/// through its entry, and two signatures with different entries are two words.
pub fn member_word_same(a: &Ty, b: &Ty, t: crate::target::Target) -> bool {
    match (a, b) {
        (Ty::Fn(x), Ty::Fn(y)) => fn_abi_same(x, y, t),
        _ => true,
    }
}

pub fn fn_abi_same(a: &FnTy, b: &FnTy, t: crate::target::Target) -> bool {
    // Converting a non-constructor function to a constructor type must always
    // go through an adapter that allocates `this` and links the prototype.
    if b.construct && !a.construct {
        return false;
    }
    // A body may declare fewer parameters than the slot passes and the extra
    // ones are simply ignored, which is what a JavaScript callback does and
    // what the calling convention already gives: `t.addEventListener("z", f)`
    // on an `f` written `() => void` is the ordinary way to write one. More
    // than the slot passes is a body reading a register nobody wrote.
    //
    // Not where either packs a rest. There the array sits at a position both
    // sides have to agree about, and a value one short of it takes an element
    // where the whole array was meant.
    let widths = if a.rest || b.rest || t.wasm {
        a.params.len() == b.params.len()
    } else {
        a.params.len() <= b.params.len()
    };
    // Rest containers must agree in layout and element representation, not
    // merely in being pointers. A tuple and an array have different headers.
    let rest_layout = !a.rest
        || !b.rest
        || match (a.params.last(), b.params.last()) {
            (Some(x), Some(y)) if x == y => true,
            (Some(Ty::Array(xe)), Some(Ty::Array(ye))) => {
                matches!(xe.inner(), Ty::Unknown) && matches!(ye.inner(), Ty::Unknown)
            }
            _ => false,
        };
    // A receiver is a parameter ahead of the rest, so an entry taking one
    // and an entry taking none are two ABIs however the parameters agree.
    let this_same = match (&a.this_param, &b.this_param) {
        (None, None) => true,
        (Some(x), Some(y)) => abi_same(x, y, t),
        _ => false,
    };
    this_same
        && a.rest == b.rest
        && rest_layout
        && widths
        && a.params.iter().zip(&b.params).all(|(x, y)| abi_same(x, y, t))
        // A slot that reads nothing takes a body that answers something: the
        // value is left in the register and the caller never looks. That is
        // most callbacks written as an expression, `(c) => heard.push(c.size)`
        // in a `(curr, prev) => void` position being one. Not where what it
        // answers is counted: a promise from an `async` listener, or a string,
        // is a reference nobody would release, so that body gets the adapter
        // that lets it go, whose identity is still the body's.
        && ((matches!(b.ret, Ty::Void | Ty::Never) && !t.wasm && !crate::mir::rc_managed(&a.ret))
            || abi_same(&a.ret, &b.ret, t))
}

/// A builtin object type: a counted runtime pointer carrying no type of its
/// own, so one value is the whole of the variant.
///
/// These were five lines each in four files that could not be read together:
/// `is_ptr` here, `surface_of` in `api`, `runtime_counts` and `counting_ops`
/// in `rc`, `rc_managed` in `mir`, `elem_ops_symbol` in `emit`. Every one of
/// those is a `matches!` or an `Option`, so leaving a type out of one is a
/// leak or a double free rather than a compile error. One row now.
///
/// The name is not here. `Display` keeps its own exhaustive `match`, which is
/// the last place the compiler still refuses to build until a new variant is
/// accounted for, and duplicating the name would mean two answers that could
/// disagree.
pub struct Builtin {
    pub ty: Ty,
    /// The API table's name for its members. `AbortController` has none, and
    /// `AbortSignal` has one holding only its listener: the rest of both is
    /// still arms in `method_on`.
    pub surface: Option<&'static str>,
    /// The counting pair. Rows share one where several types are one runtime
    /// object: a `Request` and a `Response`, a `Socket` and a `Listener`.
    pub counts: (&'static str, &'static str),
    /// The element operations an array of these needs.
    pub elem_ops: &'static str,
}

const fn b(
    ty: Ty,
    surface: Option<&'static str>,
    counts: (&'static str, &'static str),
    elem_ops: &'static str,
) -> Builtin {
    Builtin { ty, surface, counts, elem_ops }
}

/// A C function's signature, as `node:ffi` spells it.
///
/// The names are node's own type strings, and which of them a value is decides
/// the instruction rather than the type: `int32` and `float64` are both
/// `number` to the checker.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct ForeignSig {
    pub params: Vec<CType>,
    pub ret: CType,
    /// The symbol, for the error that names it and for the IR comment.
    pub symbol: String,
}

/// The C types `node:ffi` names. Node's spellings and its aliases both map
/// here, `i32` and `int32` being one type under two names.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum CType {
    Void,
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
    F32,
    F64,
    /// `bool`, which node marshals as a `uint8` and which rejects `true` and
    /// `false`: what crosses is the number.
    Bool,
    /// An address. A program has nothing to do with one but a signature may
    /// name it, and what crosses is a `bigint`.
    Pointer,
}

impl CType {
    /// The name node gives it, for an error and for the IR.
    pub fn name(self) -> &'static str {
        match self {
            CType::Void => "void",
            CType::I8 => "int8",
            CType::U8 => "uint8",
            CType::I16 => "int16",
            CType::U16 => "uint16",
            CType::I32 => "int32",
            CType::U32 => "uint32",
            CType::I64 => "int64",
            CType::U64 => "uint64",
            CType::F32 => "float32",
            CType::F64 => "float64",
            CType::Bool => "bool",
            CType::Pointer => "pointer",
        }
    }

    /// Every spelling node accepts, which is the full name and its alias.
    pub fn parse(name: &str) -> Option<CType> {
        Some(match name {
            "void" => CType::Void,
            "int8" | "i8" | "char" => CType::I8,
            "uint8" | "u8" => CType::U8,
            "int16" | "i16" => CType::I16,
            "uint16" | "u16" => CType::U16,
            "int32" | "i32" => CType::I32,
            "uint32" | "u32" => CType::U32,
            "int64" | "i64" => CType::I64,
            "uint64" | "u64" => CType::U64,
            "float32" | "f32" | "float" => CType::F32,
            "float64" | "f64" | "double" => CType::F64,
            "bool" => CType::Bool,
            "pointer" | "ptr" => CType::Pointer,
            _ => return None,
        })
    }

    /// The LLVM type it crosses as.
    pub fn llvm(self) -> &'static str {
        match self {
            CType::Void => "void",
            CType::I8 | CType::U8 | CType::Bool => "i8",
            CType::I16 | CType::U16 => "i16",
            CType::I32 | CType::U32 => "i32",
            CType::I64 | CType::U64 | CType::Pointer => "i64",
            CType::F32 => "float",
            CType::F64 => "double",
        }
    }

    /// The LLVM type a value of it crosses the closure ABI as, which is not
    /// the same as the C one: every number is a double there, a boolean is an
    /// `i1`, and a 64-bit width is a `bigint` and so a pointer.
    pub fn ts_ll(self) -> &'static str {
        match self {
            CType::Void => "void",
            CType::Bool => "i1",
            CType::I64 | CType::U64 | CType::Pointer => "ptr",
            _ => "double",
        }
    }

    /// Which machine form a value of it is held in here.
    ///
    /// It matters more than it looks. An accumulator over an `int32` return
    /// held as a double cannot live in a register across the call, x86-64
    /// having no callee-saved xmm register, so the loop spills and reloads it
    /// every iteration and pays a `cvtsi2sd` besides: 3.72 ns a call against
    /// the C loop's 1.27, for a call that is otherwise the same instruction.
    /// Answering `Int` for the integer widths is what closes that.
    pub fn repr(self) -> Repr {
        match self {
            CType::F32 | CType::F64 => Repr::F64,
            _ => Repr::Int,
        }
    }

    /// What TypeScript calls a value of it.
    ///
    /// The two 64-bit integer widths are `bigint` and every other integer is a
    /// `number`, which is node's own rule and not a choice here: a `long`
    /// answers `42n` there.
    pub fn ts(self) -> Ty {
        match self {
            CType::Void => Ty::Void,
            CType::I64 | CType::U64 | CType::Pointer => Ty::BigInt,
            CType::Bool => Ty::Bool,
            _ => Ty::Num,
        }
    }

    /// The same in return position, where a `pointer` may be null.
    ///
    /// Node's own declaration says `bigint | null` there and it is right to:
    /// `malloc` can fail, and a program that has to check gets a type that
    /// makes it. In argument position it stays a `bigint`, an address being
    /// something the program already has.
    pub fn ts_ret(self) -> Ty {
        match self {
            CType::Pointer => Ty::BigInt.opt_with(Nullish::NULL),
            other => other.ts(),
        }
    }
}

/// Inner TS type carried by a C-settled `ferrits_promise` (`ts_promise<T>`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum NativePromiseInner {
    Void,
    Num,
    Str,
    TypedArray(Prim),
    StrArray,
    NumArray,
    ArrayBuffer,
    Ext,
}

impl NativePromiseInner {
    pub fn ts(self) -> Ty {
        match self {
            NativePromiseInner::Void => Ty::Void,
            NativePromiseInner::Num => Ty::Num,
            NativePromiseInner::Str => Ty::Str,
            NativePromiseInner::TypedArray(p) => Ty::TypedArray(p),
            NativePromiseInner::StrArray => Ty::Array(Arc::new(Ty::Str)),
            NativePromiseInner::NumArray => Ty::Array(Arc::new(Ty::Num)),
            NativePromiseInner::ArrayBuffer => Ty::ArrayBuffer,
            NativePromiseInner::Ext => Ty::NativeHandle,
        }
    }
}

/// ABI type of a parameter or return value on a static `ferrits:native` C/C++ call.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum NativeType {
    Void,
    Bool,
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    /// Unboxed 64-bit integer held as JS `number` (`Repr::Int` -> LLVM `i64`).
    I53,
    I64,
    U64,
    Isize,
    Usize,
    F32,
    F64,
    /// Raw C `void *` (`bigint | null`).
    RawPtr,
    /// Borrowed NUL-terminated `const char *` (zero-copy for literals & flat strings).
    CStr,
    /// Zero-copy borrowed TypedArray slice; expands to `(T *ptr, size_t len)` at the C ABI.
    Slice(Prim),
    /// Managed `<ferrits.h>` opaque handle types (borrowed in, owned +1 RC out).
    TsStr,
    TsTypedArray(Prim),
    TsStrArray,
    TsNumArray,
    TsArrayBuffer,
    TsExt,
    TsPromise(NativePromiseInner),
}

impl NativeType {
    /// Parse a `ferrits:native` alias name into its `NativeType`.
    pub fn from_alias(name: &str) -> Option<Self> {
        Some(match name {
            "void" => Self::Void,
            "bool" | "boolean" => Self::Bool,
            "i8" => Self::I8,
            "u8" => Self::U8,
            "i16" => Self::I16,
            "u16" => Self::U16,
            "i32" => Self::I32,
            "u32" => Self::U32,
            "i53" => Self::I53,
            "i64" => Self::I64,
            "u64" => Self::U64,
            "isize" => Self::Isize,
            "usize" => Self::Usize,
            "f32" => Self::F32,
            "f64" | "number" => Self::F64,
            "raw_ptr" => Self::RawPtr,
            "cstr" => Self::CStr,
            "u8_slice" => Self::Slice(Prim::U8),
            "i8_slice" => Self::Slice(Prim::I8),
            "u16_slice" => Self::Slice(Prim::U16),
            "i16_slice" => Self::Slice(Prim::I16),
            "u32_slice" => Self::Slice(Prim::U32),
            "i32_slice" => Self::Slice(Prim::I32),
            "u64_slice" => Self::Slice(Prim::U64),
            "i64_slice" => Self::Slice(Prim::I64),
            "f32_slice" => Self::Slice(Prim::F32),
            "f64_slice" => Self::Slice(Prim::F64),
            "ts_str" | "string" => Self::TsStr,
            "ts_u8_array" | "Uint8Array" => Self::TsTypedArray(Prim::U8),
            "ts_i8_array" | "Int8Array" => Self::TsTypedArray(Prim::I8),
            "ts_u16_array" | "Uint16Array" => Self::TsTypedArray(Prim::U16),
            "ts_i16_array" | "Int16Array" => Self::TsTypedArray(Prim::I16),
            "ts_u32_array" | "Uint32Array" => Self::TsTypedArray(Prim::U32),
            "ts_i32_array" | "Int32Array" => Self::TsTypedArray(Prim::I32),
            "ts_u64_array" | "BigUint64Array" => Self::TsTypedArray(Prim::U64),
            "ts_i64_array" | "BigInt64Array" => Self::TsTypedArray(Prim::I64),
            "ts_f32_array" | "Float32Array" => Self::TsTypedArray(Prim::F32),
            "ts_f64_array" | "Float64Array" => Self::TsTypedArray(Prim::F64),
            "ts_str_array" => Self::TsStrArray,
            "ts_num_array" => Self::TsNumArray,
            "ts_arraybuffer" | "ArrayBuffer" => Self::TsArrayBuffer,
            "ts_ext" | "NativeHandle" => Self::TsExt,
            _ => return None,
        })
    }

    pub fn ts(self) -> Ty {
        match self {
            Self::Void => Ty::Void,
            Self::Bool => Ty::Bool,
            Self::I8 | Self::U8 | Self::I16 | Self::U16 | Self::I32 | Self::U32 | Self::I53
            | Self::F32 | Self::F64 => Ty::Num,
            Self::I64 | Self::U64 | Self::Isize | Self::Usize => Ty::BigInt,
            Self::RawPtr => Ty::BigInt.opt_with(Nullish::NULL),
            Self::CStr | Self::TsStr => Ty::Str,
            Self::Slice(p) | Self::TsTypedArray(p) => Ty::TypedArray(p),
            Self::TsStrArray => Ty::Array(Arc::new(Ty::Str)),
            Self::TsNumArray => Ty::Array(Arc::new(Ty::Num)),
            Self::TsArrayBuffer => Ty::ArrayBuffer,
            Self::TsExt => Ty::NativeHandle,
            Self::TsPromise(inner) => Ty::Promise(Arc::new(inner.ts())),
        }
    }

    /// Representation held on the ferrits side (keeps integer widths & `i53` in GPRs).
    pub fn repr(self) -> Repr {
        match self {
            Self::Void | Self::Bool | Self::I8 | Self::U8 | Self::I16 | Self::U16
            | Self::I32 | Self::U32 | Self::I53 => Repr::Int,
            _ => Repr::F64,
        }
    }

    pub fn is_unsigned(self) -> bool {
        matches!(self, Self::U8 | Self::U16 | Self::U32 | Self::U64 | Self::Usize | Self::Bool)
    }

    pub fn is_pointer_param(self) -> bool {
        matches!(
            self,
            Self::RawPtr
                | Self::CStr
                | Self::Slice(_)
                | Self::TsStr
                | Self::TsTypedArray(_)
                | Self::TsStrArray
                | Self::TsNumArray
                | Self::TsArrayBuffer
                | Self::TsExt
                | Self::TsPromise(_)
        )
    }

    /// LLVM extension attribute required by C ABI on narrow integers & `bool`.
    pub fn llvm_ext_attr(self) -> Option<&'static str> {
        match self {
            Self::Bool | Self::U8 | Self::U16 => Some("zeroext"),
            Self::I8 | Self::I16 => Some("signext"),
            _ => None,
        }
    }

    /// Single LLVM scalar/pointer type for non-slice values (`ptr_bits` is 32 or 64).
    pub fn llvm_scalar(self, ptr_bits: u32) -> &'static str {
        match self {
            Self::Void => "void",
            Self::Bool => "i1",
            Self::I8 | Self::U8 => "i8",
            Self::I16 | Self::U16 => "i16",
            Self::I32 | Self::U32 => "i32",
            Self::I53 | Self::I64 | Self::U64 => "i64",
            Self::Isize | Self::Usize => if ptr_bits == 32 { "i32" } else { "i64" },
            Self::F32 => "float",
            Self::F64 => "double",
            Self::RawPtr
            | Self::CStr
            | Self::Slice(_)
            | Self::TsStr
            | Self::TsTypedArray(_)
            | Self::TsStrArray
            | Self::TsNumArray
            | Self::TsArrayBuffer
            | Self::TsExt
            | Self::TsPromise(_) => "ptr",
        }
    }

    /// C parameter type string(s) for compile-time `clang -fsyntax-only` ABI verification.
    pub fn c_param_types(self) -> &'static [&'static str] {
        match self {
            Self::Void => &["void"],
            Self::Bool => &["bool"],
            Self::I8 => &["int8_t"],
            Self::U8 => &["uint8_t"],
            Self::I16 => &["int16_t"],
            Self::U16 => &["uint16_t"],
            Self::I32 => &["int32_t"],
            Self::U32 => &["uint32_t"],
            Self::I53 | Self::I64 => &["int64_t"],
            Self::U64 => &["uint64_t"],
            Self::Isize => &["ptrdiff_t"],
            Self::Usize => &["size_t"],
            Self::F32 => &["float"],
            Self::F64 => &["double"],
            Self::RawPtr => &["void *"],
            Self::CStr => &["const char *"],
            Self::Slice(Prim::U8 | Prim::U8C | Prim::U8B) => &["uint8_t *", "size_t"],
            Self::Slice(Prim::I8) => &["int8_t *", "size_t"],
            Self::Slice(Prim::U16 | Prim::F16) => &["uint16_t *", "size_t"],
            Self::Slice(Prim::I16) => &["int16_t *", "size_t"],
            Self::Slice(Prim::U32) => &["uint32_t *", "size_t"],
            Self::Slice(Prim::I32) => &["int32_t *", "size_t"],
            Self::Slice(Prim::U64) => &["uint64_t *", "size_t"],
            Self::Slice(Prim::I64) => &["int64_t *", "size_t"],
            Self::Slice(Prim::F32) => &["float *", "size_t"],
            Self::Slice(Prim::F64) => &["double *", "size_t"],
            Self::TsStr => &["ferrits_str"],
            Self::TsTypedArray(Prim::U8 | Prim::U8C | Prim::U8B) => &["ferrits_u8_array"],
            Self::TsTypedArray(Prim::I8) => &["ferrits_i8_array"],
            Self::TsTypedArray(Prim::U16 | Prim::F16) => &["ferrits_u16_array"],
            Self::TsTypedArray(Prim::I16) => &["ferrits_i16_array"],
            Self::TsTypedArray(Prim::U32) => &["ferrits_u32_array"],
            Self::TsTypedArray(Prim::I32) => &["ferrits_i32_array"],
            Self::TsTypedArray(Prim::U64) => &["ferrits_u64_array"],
            Self::TsTypedArray(Prim::I64) => &["ferrits_i64_array"],
            Self::TsTypedArray(Prim::F32) => &["ferrits_f32_array"],
            Self::TsTypedArray(Prim::F64) => &["ferrits_f64_array"],
            Self::TsStrArray => &["ferrits_str_array"],
            Self::TsNumArray => &["ferrits_num_array"],
            Self::TsArrayBuffer => &["ferrits_arraybuffer"],
            Self::TsExt => &["ferrits_ext"],
            Self::TsPromise(_) => &["ferrits_promise"],
        }
    }

    pub fn c_ret_type(self) -> &'static str {
        self.c_param_types()[0]
    }
}

/// One parameter of a static `ferrits:native` function.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct NativeParam {
    pub ty: NativeType,
    /// C does not retain the pointer past the call (`nocapture`, no heap escape).
    pub nocapture: bool,
    /// C does not write through the pointer (`readonly`).
    pub readonly: bool,
}

/// Optimization and unwinding contract for a static `ferrits:native` call.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct NativeFlags(pub u16);

impl NativeFlags {
    pub const NONE: Self = Self(0);
    /// Function does not throw / unwind (default ON; cleared by `Throws<T>` or `Callbacks<T>`).
    pub const NOUNWIND: Self = Self(1 << 0);
    /// Function does not re-enter TS callbacks (default ON; cleared by `Callbacks<T>`).
    pub const NO_CALLBACKS: Self = Self(1 << 1);
    /// Pure: `memory(none) willreturn nounwind`.
    pub const PURE: Self = Self(1 << 2);
    /// Readonly: `memory(read) willreturn`.
    pub const READONLY: Self = Self(1 << 3);
    /// Function returns a Promise or drives the event loop (`drains_loop`).
    pub const LOOP: Self = Self(1 << 4);

    pub const DEFAULT: Self = Self(Self::NOUNWIND.0 | Self::NO_CALLBACKS.0);

    pub const fn has(self, flag: Self) -> bool {
        (self.0 & flag.0) != 0
    }

    pub const fn with(self, flag: Self) -> Self {
        Self(self.0 | flag.0)
    }

    pub const fn without(self, flag: Self) -> Self {
        Self(self.0 & !flag.0)
    }
}

/// Static signature of a C/C++ symbol declared in a native package `.d.ts`.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct NativeSig {
    /// Exact C linker symbol name.
    pub symbol: String,
    pub params: Vec<NativeParam>,
    pub ret: NativeType,
    pub flags: NativeFlags,
    /// When `Some`, calling this symbol is a compile-time error with this message (`Refused<Msg>`).
    pub refused: Option<String>,
}

impl NativeSig {
    pub fn unwinds(&self) -> bool {
        !self.flags.has(NativeFlags::NOUNWIND)
    }
}


pub static BUILTINS: &[Builtin] = &[
    b(Ty::Console, Some("Console.prototype"), ("ts_console_dup", "ts_console_drop"), "@ts_elem_console"),
    b(Ty::Region, None, ("ts_region_dup", "ts_region_free"), "@ts_elem_region"),
    b(Ty::Stdio, Some("WriteStream.prototype"), ("ts_stdio_dup", "ts_stdio_drop"), "@ts_elem_stdio"),
    b(Ty::Date, Some("Date.prototype"), ("ts_date_dup", "ts_date_drop"), "@ts_elem_date"),
    b(Ty::Stats, Some("Stats.prototype"), ("ts_stats_dup", "ts_stats_drop"), "@ts_elem_stats"),
    // The same object and the same pair: what `bigint: true` changes is how
    // the fields are read, which is the surface.
    b(Ty::BigIntStats, Some("BigIntStats.prototype"), ("ts_stats_dup", "ts_stats_drop"), "@ts_elem_stats"),
    b(Ty::StatWatcher, Some("StatWatcher.prototype"), ("ts_statwatcher_dup", "ts_statwatcher_drop"), "@ts_elem_statwatcher"),
    b(Ty::FsWatcher, Some("FSWatcher.prototype"), ("ts_fswatcher_dup", "ts_fswatcher_drop"), "@ts_elem_fswatcher"),
    b(Ty::Dirent, Some("Dirent.prototype"), ("ts_dirent_dup", "ts_dirent_drop"), "@ts_elem_dirent"),
    b(Ty::PerfEntry, Some("PerformanceEntry.prototype"), ("ts_perf_entry_dup", "ts_perf_entry_drop"), "@ts_elem_perf_entry"),
    b(Ty::IntervalHistogram, Some("IntervalHistogram.prototype"), ("ts_histogram_dup", "ts_histogram_drop"), "@ts_elem_histogram"),
    b(Ty::Process, Some("ProcessHandle.prototype"), ("ts_process_dup", "ts_process_drop"), "@ts_elem_process"),
    b(Ty::Dir, Some("Dir.prototype"), ("ts_dir_dup", "ts_dir_drop"), "@ts_elem_dir"),
    b(Ty::FileHandle, Some("FileHandle.prototype"), ("ts_fh_dup", "ts_fh_drop"), "@ts_elem_fh"),
    b(Ty::Socket, Some("Socket.prototype"), ("ts_watch_dup", "ts_watch_drop"), "@ts_elem_watch"),
    b(Ty::Listener, Some("Listener.prototype"), ("ts_watch_dup", "ts_watch_drop"), "@ts_elem_watch"),
    b(Ty::UdpSocket, Some("UdpSocket.prototype"), ("ts_udp_dup", "ts_udp_drop"), "@ts_elem_udp"),
    b(Ty::DgramSocket, Some("dgram.Socket.prototype"), ("ts_udp_dup", "ts_udp_drop"), "@ts_elem_udp"),
    b(Ty::IncomingMessage, Some("http.IncomingMessage.prototype"), ("ts_msg_dup", "ts_msg_drop"), "@ts_elem_msg"),
    b(Ty::Server, Some("Server.prototype"), ("ts_http_dup", "ts_http_drop"), "@ts_elem_http"),
    b(Ty::Request, Some("Request.prototype"), ("ts_msg_dup", "ts_msg_drop"), "@ts_elem_msg"),
    b(Ty::Response, Some("Response.prototype"), ("ts_msg_dup", "ts_msg_drop"), "@ts_elem_msg"),
    b(Ty::Headers, Some("Headers.prototype"), ("ts_headers_dup", "ts_headers_drop"), "@ts_elem_headers"),
    b(Ty::TextDecoder, Some("TextDecoder.prototype"), ("ts_coder_dup", "ts_coder_drop"), "@ts_elem_coder"),
    b(Ty::TextEncoder, Some("TextEncoder.prototype"), ("ts_coder_dup", "ts_coder_drop"), "@ts_elem_coder"),
    b(Ty::StringDecoder, Some("StringDecoder.prototype"), ("ts_coder_dup", "ts_coder_drop"), "@ts_elem_coder"),
    b(Ty::AsyncResource, Some("AsyncResource.prototype"), ("ts_async_resource_dup", "ts_async_resource_drop"), "@ts_elem_alsframe"),
    b(Ty::WebSocket, Some("WebSocket.prototype"), ("ts_ws_dup", "ts_ws_drop"), "@ts_elem_ws"),
    b(Ty::WsServer, Some("WebSocketServer.prototype"), ("ts_ws_server_dup", "ts_ws_server_drop"), "@ts_elem_wssrv"),
    b(Ty::Event, Some("Event.prototype"), ("ts_event_dup", "ts_event_drop"), "@ts_elem_event"),
    b(Ty::MessageEvent, Some("MessageEvent.prototype"), ("ts_event_dup", "ts_event_drop"), "@ts_elem_event"),
    b(Ty::CloseEvent, Some("CloseEvent.prototype"), ("ts_event_dup", "ts_event_drop"), "@ts_elem_event"),
    b(Ty::ErrorEvent, Some("ErrorEvent.prototype"), ("ts_event_dup", "ts_event_drop"), "@ts_elem_event"),
    b(Ty::CustomEvent, Some("CustomEvent.prototype"), ("ts_event_dup", "ts_event_drop"), "@ts_elem_event"),
    b(Ty::EventTarget, Some("EventTarget.prototype"), ("ts_target_dup", "ts_target_drop"), "@ts_elem_target"),
    b(Ty::JsValue, Some("JsValue.prototype"), ("ts_js_dup", "ts_js_drop"), "@ts_elem_js"),
    b(Ty::GpuValue, None, ("ts_gpu_dup", "ts_gpu_drop"), "@ts_elem_gpu"),
    b(Ty::SkiaValue, None, ("ts_skia_dup", "ts_skia_drop"), "@ts_elem_skia"),
    b(Ty::AudioValue, None, ("ts_audio_dup", "ts_audio_drop"), "@ts_elem_audio"),
    b(Ty::MediaValue, None, ("ts_media_dup", "ts_media_drop"), "@ts_elem_media"),
    b(Ty::Blob, Some("Blob.prototype"), ("ts_blob_dup", "ts_blob_drop"), "@ts_elem_blob"),
    // The same object and the same pair: a file is a blob with two more
    // fields, and what tells them apart is the surface.
    b(Ty::File, Some("File.prototype"), ("ts_blob_dup", "ts_blob_drop"), "@ts_elem_blob"),
    b(Ty::Timeout, Some("Timeout.prototype"), ("ts_timeout_dup", "ts_timeout_drop"), "@ts_elem_timeout"),
    b(
        Ty::Immediate,
        Some("Immediate.prototype"),
        ("ts_immediate_dup", "ts_immediate_drop"),
        "@ts_elem_immediate",
    ),
    // A parallel scope. Counted like everything else even though nothing but
    // the body can name one: leaving the scope is what *waits*, and the count
    // is what frees, so a scope a program somehow kept holds a struct whose
    // tasks are all finished rather than a dangling wait.
    b(
        Ty::ParScope,
        Some("ParScope.prototype"),
        ("ts_par_scope_dup", "ts_par_scope_drop"),
        "@ts_elem_par_scope",
    ),
    b(Ty::WritableController, Some("WritableStreamDefaultController.prototype"), ("ts_writable_dup", "ts_writable_drop"), "@ts_elem_writable"),
    b(Ty::TextDecoderStream, Some("TextDecoderStream.prototype"), ("ts_transform_dup", "ts_transform_drop"), "@ts_elem_transform"),
    b(Ty::TextEncoderStream, Some("TextEncoderStream.prototype"), ("ts_transform_dup", "ts_transform_drop"), "@ts_elem_transform"),
    b(Ty::Url, Some("URL.prototype"), ("ts_url_dup", "ts_url_drop"), "@ts_elem_url"),
    // A string at run time, so a string's counting and a string's element
    // operations. The surface is `None`: what the specification puts on one is
    // a hidden slot and a `rawJSON` property nobody may read, and neither is a
    // member a program calls.
    b(Ty::RawJson, None, ("ts_str_dup", "ts_str_drop"), "@ts_elem_str"),
    b(Ty::FormData(0), Some("FormData.prototype"), ("ts_formdata_dup", "ts_formdata_drop"), "@ts_elem_formdata"),
    b(Ty::SearchParams, Some("URLSearchParams.prototype"), ("ts_params_dup", "ts_params_drop"), "@ts_elem_params"),
    b(Ty::NumberFormat, Some("Intl.NumberFormat.prototype"), ("ts_intl_number_dup", "ts_intl_number_drop"), "@ts_elem_number_format"),
    b(Ty::ListFormat, Some("Intl.ListFormat.prototype"), ("ts_intl_list_dup", "ts_intl_list_drop"), "@ts_elem_list_format"),
    b(Ty::DurationFormat, Some("Intl.DurationFormat.prototype"), ("ts_intl_duration_dup", "ts_intl_duration_drop"), "@ts_elem_duration_format"),
    b(Ty::Locale, Some("Intl.Locale.prototype"), ("ts_intl_locale_dup", "ts_intl_locale_drop"), "@ts_elem_locale"),
    b(Ty::PluralRules, Some("Intl.PluralRules.prototype"), ("ts_intl_plural_dup", "ts_intl_plural_drop"), "@ts_elem_plural_rules"),
    b(Ty::Collator, Some("Intl.Collator.prototype"), ("ts_intl_collator_dup", "ts_intl_collator_drop"), "@ts_elem_collator"),
    b(Ty::RelativeFormat, Some("Intl.RelativeTimeFormat.prototype"), ("ts_intl_reltime_dup", "ts_intl_reltime_drop"), "@ts_elem_relative_format"),
    b(Ty::DisplayNames, Some("Intl.DisplayNames.prototype"), ("ts_intl_display_dup", "ts_intl_display_drop"), "@ts_elem_display_names"),
    b(Ty::DateTimeFormat, Some("Intl.DateTimeFormat.prototype"), ("ts_intl_datetime_dup", "ts_intl_datetime_drop"), "@ts_elem_date_time_format"),
    b(Ty::Segmenter(false), Some("Intl.Segmenter.prototype"), ("ts_intl_segmenter_dup", "ts_intl_segmenter_drop"), "@ts_elem_segmenter"),
    b(Ty::Segments(false), Some("Segments.prototype"), ("ts_intl_segments_dup", "ts_intl_segments_drop"), "@ts_elem_segments"),
    b(Ty::Controller, None, ("ts_signal_dup", "ts_signal_drop"), "@ts_elem_signal"),
    // The signal's surface is `src/api/signal.rs` and holds its listener and
    // nothing else: an event's listener signature is looked up by surface, so
    // `addEventListener("abort", ...)` needs one. The controller has none,
    // having no events, and both types' other members are still arms.
    b(
        Ty::Signal,
        Some("AbortSignal.prototype"),
        ("ts_signal_dup", "ts_signal_drop"),
        "@ts_elem_signal",
    ),
    b(Ty::RegExp, Some("RegExp.prototype"), ("ts_regexp_dup", "ts_regexp_drop"), "@ts_elem_regexp"),
    b(Ty::BigInt, Some("BigInt.prototype"), ("ts_bigint_dup", "ts_bigint_drop"), "@ts_elem_bigint"),
    b(Ty::Symbol, Some("Symbol.prototype"), ("ts_symbol_dup", "ts_symbol_drop"), "@ts_elem_symbol"),
    b(Ty::UniqueSym(String::new()), Some("Symbol.prototype"), ("ts_symbol_dup", "ts_symbol_drop"), "@ts_elem_symbol"),
    b(Ty::ArrayBuffer, Some("ArrayBuffer.prototype"), ("ts_buffer_dup", "ts_buffer_drop"), "@ts_elem_buffer"),
    b(Ty::SharedArrayBuffer, Some("SharedArrayBuffer.prototype"), ("ts_buffer_dup", "ts_buffer_drop"), "@ts_elem_buffer"),
    // The same `TsArray` a typed array is, under a surface that has no width
    // of its own, so the counting pair is an array's.
    b(Ty::DataView, Some("DataView.prototype"), ("ts_array_dup", "ts_array_drop"), "@ts_elem_array"),
    // The dup is an array's, because the count is at an array's offset; only
    // the release differs, having the subject and the two fields to give back.
    b(Ty::MatchResult, Some("RegExpMatchArray.prototype"), ("ts_array_dup", "ts_match_drop"), "@ts_elem_match"),
    b(Ty::TemplateStrings, Some("TemplateStringsArray.prototype"), ("ts_array_dup", "ts_array_drop"), "@ts_elem_array"),
    // The array `arguments` is, under its own name: the same `TsArray` a
    // `DataView` is held as, so an array of them releases through the array
    // pair.
    b(Ty::Arguments, Some("IArguments.prototype"), ("ts_array_dup", "ts_array_drop"), "@ts_elem_array"),
    b(Ty::WasmMemory, Some("WebAssembly.Memory.prototype"), ("ts_wasm_mem_dup", "ts_wasm_mem_drop"), "@ts_elem_wasm_mem"),
    b(Ty::Wasi, Some("WASI.prototype"), ("ts_wasi_dup", "ts_wasi_drop"), "@ts_elem_wasi"),
    b(Ty::Readline, Some("Interface.prototype"), ("ts_readline_dup", "ts_readline_drop"), "@ts_elem_readline"),
    // One `TsHash` under both, so one counting pair: which context it holds is
    // the object's own business and not the type's.
    b(Ty::Hash, Some("Hash.prototype"), ("ts_hash_dup", "ts_hash_drop"), "@ts_elem_hash"),
    b(Ty::Hmac, Some("Hmac.prototype"), ("ts_hash_dup", "ts_hash_drop"), "@ts_elem_hash"),
    // One `TsCipher` under both, so one counting pair: which direction it goes
    // is the object's own business and not the type's.
    b(Ty::Cipher, Some("Cipher.prototype"), ("ts_cipher_dup", "ts_cipher_drop"), "@ts_elem_cipher"),
    b(Ty::Decipher, Some("Decipher.prototype"), ("ts_cipher_dup", "ts_cipher_drop"), "@ts_elem_cipher"),
    b(Ty::CryptoKey, Some("CryptoKey.prototype"), ("ts_cryptokey_dup", "ts_cryptokey_drop"), "@ts_elem_cryptokey"),
    // One `TsCryptoKey` under both, so one counting pair: which of node's two
    // key APIs handed it over is the surface's business and not the type's.
    b(Ty::KeyObject, Some("KeyObject.prototype"), ("ts_cryptokey_dup", "ts_cryptokey_drop"), "@ts_elem_cryptokey"),
    // The same `TsWatch` a socket and a listener are, so the same pair.
    b(Ty::SecureContext, Some("SecureContext.prototype"), ("ts_tlsctx_dup", "ts_tlsctx_drop"), "@ts_elem_tlsctx"),
    // A zlib stream is the first `Duplex`, and the pair is the duplex's.
    b(Ty::Zlib, Some("ZlibHandle.prototype"), ("ts_zlib_dup", "ts_zlib_drop"), "@ts_elem_zlib"),
    b(Ty::StreamWrap, Some("StreamHandle.prototype"), ("ts_stream_wrap_dup", "ts_stream_wrap_drop"), "@ts_elem_stream_wrap"),
    b(Ty::HttpParser, Some("HTTPParser.prototype"), ("ts_http_parser_dup", "ts_http_parser_drop"), "@ts_elem_http_parser"),
    b(Ty::Database, Some("DatabaseSync.prototype"), ("ts_sqlite_db_dup", "ts_sqlite_db_drop"), "@ts_elem_sqlite_db"),
    b(Ty::Sql, Some("SQL.prototype"), ("ts_pg_pool_dup", "ts_pg_pool_drop"), "@ts_elem_pg_pool"),
    b(Ty::SqlConn, Some("SQLConnection.prototype"), ("ts_pg_dup", "ts_pg_drop"), "@ts_elem_pg"),
    b(Ty::Library, Some("DynamicLibrary.prototype"), ("ts_ffi_dup", "ts_ffi_drop"), "@ts_elem_library"),
    b(Ty::NativeHandle, None, ("ts_ext_dup", "ts_ext_drop"), "@ts_elem_ext"),
    b(Ty::Session, Some("Session.prototype"), ("ts_sqlite_session_dup", "ts_sqlite_session_drop"), "@ts_elem_sqlite_session"),
    b(Ty::Http2Session, Some("Http2Session.prototype"), ("ts_http2_session_dup", "ts_http2_session_drop"), "@ts_elem_http2_session"),
    b(Ty::QuicEndpoint, Some("QuicEndpoint.prototype"), ("ts_quic_endpoint_dup", "ts_quic_endpoint_drop"), "@ts_elem_quic_endpoint"),
    b(Ty::QuicSession, Some("QuicSession.prototype"), ("ts_quic_session_dup", "ts_quic_session_drop"), "@ts_elem_quic_session"),
];

impl Ty {
    /// What a port carries where nothing says: node's `any`.
    pub const UNPAIRED: Ty = Ty::Any;

    /// A worker carrying what crosses each way: what `postMessage` on this
    /// handle takes, and what its `message` listener is handed.
    pub fn worker(to: Ty, from: Ty) -> Ty {
        Ty::Worker(Arc::new(to), Arc::new(from))
    }

    /// The same pair from the worker's own side, which is the parent's
    /// swapped: what the worker sends is what the parent's listener is handed.
    pub fn message_port(to: Ty, from: Ty) -> Ty {
        Ty::MessagePort(Arc::new(to), Arc::new(from))
    }

    /// A channel carrying the pair its two ends read opposite ways round.
    pub fn message_channel(a: Ty, b: Ty) -> Ty {
        Ty::MessageChannel(Arc::new(a), Arc::new(b))
    }
}

/// The row for a type, where it is one of these.
///
/// By discriminant, so it costs nothing and cannot be fooled by a variant that
/// grows a payload later: it would stop matching rather than match wrongly.
#[inline]
fn is_non_builtin_fast(t: &Ty) -> bool {
    matches!(
        t,
        Ty::Num
            | Ty::Bool
            | Ty::Str
            | Ty::Void
            | Ty::Null
            | Ty::Undef
            | Ty::Never
            | Ty::Unknown
            | Ty::Any
            | Ty::Shape(_)
            | Ty::Class(_)
            | Ty::Iface(_)
            | Ty::Fn(_)
            | Ty::Sum(_)
            | Ty::Union(_)
            | Ty::Array(_)
            | Ty::ArrayMin(..)
            | Ty::Tuple(_)
            | Ty::OpenTuple(_)
            | Ty::Opt(..)
            | Ty::StrLit(_)
            | Ty::StrSet(_)
            | Ty::NumSet(_)
            | Ty::BoolLit(_)
            | Ty::Dict(_)
            | Ty::Map(..)
            | Ty::Set(_)
            | Ty::Promise(_)
            | Ty::Iter(_)
            | Ty::Gen(..)
            | Ty::AsyncGen(_)
            | Ty::Module(_)
            | Ty::TypedArray(_)
            | Ty::Indexed { .. }
            | Ty::Error
    )
}

pub fn builtin(t: &Ty) -> Option<&'static Builtin> {
    if is_non_builtin_fast(t) {
        return None;
    }
    static TABLE: std::sync::OnceLock<
        rustc_hash::FxHashMap<std::mem::Discriminant<Ty>, &'static Builtin>,
    > = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut map = rustc_hash::FxHashMap::default();
        for x in BUILTINS.iter() {
            debug_assert!(!is_non_builtin_fast(&x.ty), "builtin {:?} listed in non-builtin fast path", x.ty);
            map.insert(std::mem::discriminant(&x.ty), x);
        }
        map
    });
    table.get(&std::mem::discriminant(t)).copied()
}

/// The `[Symbol.toStringTag]` value of a built-in module or namespace object,
/// matching Node 27.
pub fn builtin_module_to_string_tag(module: &str) -> Option<&'static str> {
    match module {
        "Math" => Some("Math"),
        "JSON" => Some("JSON"),
        "Atomics" => Some("Atomics"),
        "Reflect" => Some("Reflect"),
        "Intl" => Some("Intl"),
        "process" => Some("process"),
        "console" => Some("console"),
        "performance" => Some("Performance"),
        "crypto" => Some("Crypto"),
        "crypto.subtle" => Some("SubtleCrypto"),
        "Temporal" => Some("Temporal"),
        "Temporal.Now" => Some("Temporal.Now"),
        "WebAssembly" => Some("WebAssembly"),
        _ => None,
    }
}

/// The `[Symbol.toStringTag]` value of a built-in instance type, matching Node 27.
///
/// Types without a `Symbol.toStringTag` property in Node (such as `string`,
/// `Date`, `RegExp`, `TextDecoderStream`) return `None`.
pub fn builtin_to_string_tag(ty: &Ty) -> Option<&'static str> {
    match ty.inner() {
        Ty::ArrayBuffer => Some("ArrayBuffer"),
        Ty::SharedArrayBuffer => Some("SharedArrayBuffer"),
        Ty::DataView => Some("DataView"),
        Ty::BigInt => Some("BigInt"),
        Ty::Symbol | Ty::UniqueSym(_) => Some("Symbol"),
        Ty::Map(..) => Some("Map"),
        Ty::Set(_) => Some("Set"),
        Ty::Promise(_) => Some("Promise"),
        Ty::TypedArray(p) => Some(if *p == Prim::U8B { "Uint8Array" } else { p.name() }),
        Ty::Iter(_) => Some("Iterator"),
        Ty::Gen(..) => Some("Generator"),
        Ty::AsyncGen(_) => Some("AsyncGenerator"),
        Ty::Collator => Some("Intl.Collator"),
        Ty::DateTimeFormat => Some("Intl.DateTimeFormat"),
        Ty::DisplayNames => Some("Intl.DisplayNames"),
        Ty::DurationFormat => Some("Intl.DurationFormat"),
        Ty::ListFormat => Some("Intl.ListFormat"),
        Ty::Locale => Some("Intl.Locale"),
        Ty::NumberFormat => Some("Intl.NumberFormat"),
        Ty::PluralRules => Some("Intl.PluralRules"),
        Ty::RelativeFormat => Some("Intl.RelativeTimeFormat"),
        Ty::Segmenter(_) => Some("Intl.Segmenter"),
        Ty::Url => Some("URL"),
        Ty::SearchParams => Some("URLSearchParams"),
        Ty::Headers => Some("Headers"),
        Ty::Request => Some("Request"),
        Ty::Response => Some("Response"),
        Ty::Blob => Some("Blob"),
        Ty::File => Some("File"),
        Ty::FormData(_) => Some("FormData"),
        Ty::Controller => Some("AbortController"),
        Ty::Signal => Some("AbortSignal"),
        Ty::Event => Some("Event"),
        Ty::CustomEvent => Some("CustomEvent"),
        Ty::MessageEvent | Ty::PortEvent(_) => Some("MessageEvent"),
        Ty::CloseEvent => Some("CloseEvent"),
        Ty::ErrorEvent => Some("ErrorEvent"),
        Ty::EventTarget => Some("EventTarget"),
        Ty::TextEncoder => Some("TextEncoder"),
        Ty::TextDecoder => Some("TextDecoder"),
        Ty::ReadableStream(_) => Some("ReadableStream"),
        Ty::StreamReader(_) => Some("ReadableStreamDefaultReader"),
        Ty::StreamController(_) => Some("ReadableStreamDefaultController"),
        Ty::WritableStream(_) => Some("WritableStream"),
        Ty::StreamWriter(_) => Some("WritableStreamDefaultWriter"),
        Ty::WritableController => Some("WritableStreamDefaultController"),
        Ty::TransformStream(..) => Some("TransformStream"),
        Ty::TransformController(_) => Some("TransformStreamDefaultController"),
        Ty::MessageChannel(..) => Some("MessageChannel"),
        Ty::MessagePort(..) => Some("MessagePort"),
        Ty::WebSocket => Some("WebSocket"),
        Ty::WasmMemory => Some("WebAssembly.Memory"),
        Ty::CryptoKey => Some("CryptoKey"),
        Ty::KeyObject => Some("KeyObject"),
        Ty::Console => Some("console"),
        _ => None,
    }
}

/// Runtime helper and return type for a built-in type's `[Symbol.dispose]`
/// or `[Symbol.asyncDispose]` method, matching Node 27.
pub fn builtin_dispose_helper(ty: &Ty, async_dispose: bool) -> Option<(&'static str, Ty)> {
    if async_dispose {
        match ty.inner() {
            Ty::Dir => Some(("ts_dir_close", Ty::Promise(Arc::new(Ty::Void)))),
            Ty::DgramSocket => Some(("ts_udp_close", Ty::Promise(Arc::new(Ty::Void)))),
            Ty::Worker(..) => Some(("ts_worker_terminate", Ty::Promise(Arc::new(Ty::Num)))),
            _ => None,
        }
    } else {
        match ty.inner() {
            Ty::Dir => Some(("ts_dir_close_sync", Ty::Void)),
            Ty::Iter(_) => Some(("ts_iter_close", Ty::Void)),
            Ty::Gen(..) => Some(("ts_gen_close", Ty::Void)),
            Ty::Database => Some(("ts_sqlite_db_close", Ty::Void)),
            Ty::Session => Some(("ts_sqlite_session_close", Ty::Void)),
            Ty::Statement(_) => Some(("ts_sqlite_stmt_close", Ty::Void)),
            Ty::Library => Some(("ts_ffi_close", Ty::Void)),
            _ => None,
        }
    }
}

/// Built-in constructors that expose `[Symbol.species]` in ECMAScript / Node 27.
pub fn builtin_has_species(name: &str) -> bool {
    matches!(
        name,
        "Array"
            | "ArrayBuffer"
            | "SharedArrayBuffer"
            | "Map"
            | "Set"
            | "Promise"
            | "RegExp"
            | "Buffer"
            | "Int8Array"
            | "Uint8Array"
            | "Uint8ClampedArray"
            | "Int16Array"
            | "Uint16Array"
            | "Int32Array"
            | "Uint32Array"
            | "Float16Array"
            | "Float32Array"
            | "Float64Array"
            | "BigInt64Array"
            | "BigUint64Array"
    )
}

/// Whether a constructor returning `ty` exposes `[Symbol.species]` (e.g.
/// `Buffer` imported from `node:buffer`).
pub fn builtin_ty_has_species(ty: &Ty) -> bool {
    matches!(
        ty.inner(),
        Ty::Array(_)
            | Ty::ArrayBuffer
            | Ty::SharedArrayBuffer
            | Ty::Map(..)
            | Ty::Set(_)
            | Ty::Promise(_)
            | Ty::RegExp
            | Ty::TypedArray(_)
    )
}

/// Property names of `Array.prototype[Symbol.unscopables]` in ECMAScript / Node 27,
/// in alphabetical order (matching both `Object.keys` and `Shape` field order).
pub const ARRAY_UNSCOPABLES_KEYS: [&str; 16] = [
    "at",
    "copyWithin",
    "entries",
    "fill",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "flat",
    "flatMap",
    "includes",
    "keys",
    "toReversed",
    "toSorted",
    "toSpliced",
    "values",
];

/// The builtin type a bare name denotes on the right of `instanceof`.
///
/// The surface is what names it, so this is the same row that holds the type's
/// counting pair rather than a second list beside it: a builtin reachable as
/// `Blob.prototype` is one a program may write `instanceof Blob` against, and
/// one whose surface is qualified with the module that exports it, `net.Socket`,
/// is not a bare name at all.
///
/// A typed array's name is its width rather than a surface, which is the same
/// rule the type annotation resolver follows.
pub fn builtin_named(name: &str) -> Option<Ty> {
    // `BigInt` is the one row below whose values are primitives. `typeof 1n`
    // is "bigint" and node answers `1n instanceof BigInt` false, the true case
    // being a wrapper object that does not exist here, so the name is refused
    // rather than answered wrongly.
    if name == "BigInt" {
        return None;
    }
    // `Promise` carries the type it settles on, so it is not one of the rows
    // below and has no surface to find. It is still a name a program writes on
    // the right of `instanceof`, and `x instanceof Promise` is a question the
    // tag already answers: what the value settles on is not part of it. The
    // stand-in is what `is_builtin_instance` matches any promise against, and
    // the narrowing keeps the member rather than this, so
    // `string | Promise<string>` narrows to `Promise<string>`.
    if name == "Promise" {
        return Some(Ty::Promise(Arc::new(Ty::Unknown)));
    }
    if name == "Map" {
        return Some(Ty::Map(Arc::new(Ty::Any), Arc::new(Ty::Any)));
    }
    if name == "Set" {
        return Some(Ty::Set(Arc::new(Ty::Any)));
    }
    // The same, for the two that carry what crosses a port: a worker is a
    // worker whatever it sends, and the pair is the checker's rather than
    // anything the value holds. `is_builtin_instance` matches any pair
    // against these, so the narrowing keeps the member's own.
    if name == "Worker" {
        return Some(Ty::worker(Ty::Unknown, Ty::Unknown));
    }
    if name == "MessagePort" {
        return Some(Ty::message_port(Ty::Unknown, Ty::Unknown));
    }
    if name == "MessageChannel" {
        return Some(Ty::message_channel(Ty::Unknown, Ty::Unknown));
    }
    if name == "ReadableStream" {
        return Some(Ty::ReadableStream(Arc::new(Ty::Unknown)));
    }
    if name == "ReadableStreamDefaultReader" {
        return Some(Ty::StreamReader(Arc::new(Ty::Unknown)));
    }
    if name == "ReadableStreamDefaultController" {
        return Some(Ty::StreamController(Arc::new(Ty::Unknown)));
    }
    if name == "WritableStream" {
        return Some(Ty::WritableStream(Arc::new(Ty::Unknown)));
    }
    if name == "WritableStreamDefaultWriter" {
        return Some(Ty::StreamWriter(Arc::new(Ty::Unknown)));
    }
    if name == "TransformStream" {
        return Some(Ty::TransformStream(Arc::new(Ty::Unknown), Arc::new(Ty::Unknown)));
    }
    if name == "TransformStreamDefaultController" {
        return Some(Ty::TransformController(Arc::new(Ty::Unknown)));
    }
    if name == "Statement" || name == "StatementSync" {
        return Some(Ty::Statement(Arc::new(Ty::Unknown)));
    }
    let want = format!("{name}.prototype");
    BUILTINS
        .iter()
        .find(|b| b.surface == Some(want.as_str()))
        .map(|b| b.ty.clone())
        .or_else(|| Prim::from_name(name).map(Ty::TypedArray))
}

/// The instance type constructed by a global builtin constructor (`RegExp`,
/// `URL`, `Uint8Array`, `File`, `FormData`, `URLSearchParams`, `Date`, etc.).
pub fn builtin_ctor_instance(name: &str) -> Option<Ty> {
    if name == "AbortController" {
        return Some(Ty::Controller);
    }
    builtin_named(name)
}

/// The `'static` constructor name for any builtin constructor accepted by
/// [`builtin_ctor_instance`], without allocating or leaking.
pub fn builtin_ctor_name(name: &str) -> Option<&'static str> {
    if name == "BigInt" {
        return None;
    }
    match name {
        "Promise" => return Some("Promise"),
        "Map" => return Some("Map"),
        "Set" => return Some("Set"),
        "Worker" => return Some("Worker"),
        "MessagePort" => return Some("MessagePort"),
        "MessageChannel" => return Some("MessageChannel"),
        "AbortController" => return Some("AbortController"),
        "ReadableStream" => return Some("ReadableStream"),
        "ReadableStreamDefaultReader" => return Some("ReadableStreamDefaultReader"),
        "ReadableStreamDefaultController" => return Some("ReadableStreamDefaultController"),
        "WritableStream" => return Some("WritableStream"),
        "WritableStreamDefaultWriter" => return Some("WritableStreamDefaultWriter"),
        "TransformStream" => return Some("TransformStream"),
        "TransformStreamDefaultController" => return Some("TransformStreamDefaultController"),
        "Statement" => return Some("Statement"),
        "StatementSync" => return Some("StatementSync"),
        _ => {}
    }
    if let Some(ctor) = BUILTINS.iter().find_map(|b| {
        b.surface
            .and_then(|s| s.strip_suffix(".prototype"))
            .filter(|&n| n == name)
    }) {
        return Some(ctor);
    }
    Prim::from_name(name).map(Prim::name)
}

/// Whether a value of this type answers `instanceof` against that builtin.
///
/// Equality, with the one subtyping JavaScript has here: node's `Buffer` is a
/// subclass of `Uint8Array`, so a `Buffer` is an instance of both and a
/// `Uint8Array` is an instance of only the one it is.
/// The helper that answers `ev instanceof CustomEvent` and the other three.
///
/// One `TsEvent` serves five surfaces, so which of them a value is, is a field
/// on it rather than its type: a listener registered with `addEventListener`
/// on an `EventTarget` is handed an `Event` whatever was dispatched, and this
/// is how it asks. A named helper per surface rather than the number in that
/// field, so `abi-check` holds each of them against the runtime instead of a
/// constant written twice.
pub fn event_subtype_test(named: &Ty) -> Option<&'static str> {
    match named {
        Ty::MessageEvent => Some("ts_event_is_message"),
        Ty::CloseEvent => Some("ts_event_is_close"),
        Ty::ErrorEvent => Some("ts_event_is_error"),
        Ty::CustomEvent => Some("ts_event_is_custom"),
        _ => None,
    }
}

pub fn is_builtin_instance(m: &Ty, named: &Ty) -> bool {
    if let (Ty::TypedArray(Prim::U8B), Ty::TypedArray(Prim::U8)) = (m, named) {
        return true;
    }
    // Payload types belong to the checker; they do not change the brand.
    // File inherits Blob's brand as well as having its own.
    if let (Ty::Promise(_), Ty::Promise(_))
        | (Ty::Map(..), Ty::Map(..))
        | (Ty::Set(_), Ty::Set(_))
        | (Ty::Iter(_), Ty::Iter(_))
        | (Ty::Gen(..), Ty::Gen(..))
        | (Ty::AsyncGen(_), Ty::AsyncGen(_))
        | (Ty::ReadableStream(_), Ty::ReadableStream(_))
        | (Ty::StreamReader(_), Ty::StreamReader(_))
        | (Ty::StreamController(_), Ty::StreamController(_))
        | (Ty::WritableStream(_), Ty::WritableStream(_))
        | (Ty::StreamWriter(_), Ty::StreamWriter(_))
        | (Ty::TransformStream(..), Ty::TransformStream(..))
        | (Ty::TransformController(_), Ty::TransformController(_))
        | (Ty::AsyncLocalStorage(_), Ty::AsyncLocalStorage(_))
        | (Ty::Statement(_), Ty::Statement(_))
        | (Ty::PgStatement(_), Ty::PgStatement(_))
        | (Ty::RowIter(_), Ty::RowIter(_))
        | (Ty::Group(_), Ty::Group(_))
        | (Ty::FormData(_), Ty::FormData(_))
        | (Ty::File, Ty::Blob) = (m, named)
    {
        return true;
    }
    // And the two ends of a port, for the same reason: what crosses is the
    // checker's and no tag at run time holds it.
    if let (Ty::Worker(..), Ty::Worker(..))
    | (Ty::MessagePort(..), Ty::MessagePort(..))
    | (Ty::PortEvent(_), Ty::PortEvent(_) | Ty::MessageEvent)
    | (Ty::MessageChannel(..), Ty::MessageChannel(..)) = (m, named)
    {
        return true;
    }
    // Each event surface is a subclass of `Event`, as each of node's is.
    if *named == Ty::Event && (event_subtype_test(m).is_some() || matches!(m, Ty::PortEvent(_))) {
        return true;
    }
    m == named
}

/// The word `typeof` answers for a value of this type.
///
/// A literal string type and a set of them are `string`: they are held exactly
/// as a `string` is, and a program that asks gets the answer the value has
/// rather than the answer the type annotation looks like. Everything the
/// allocator hands out is `object`, which is what JavaScript says for
/// everything that is not a primitive or a function.
pub fn type_of_name(t: &Ty) -> &'static str {
    match t {
        Ty::Num => "number",
        Ty::BigInt => "bigint",
        Ty::Symbol | Ty::UniqueSym(_) => "symbol",
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => "string",
        Ty::NumSet(_) => "number",
        Ty::BoolLit(_) => "boolean",
        Ty::Bool => "boolean",
        Ty::Undef | Ty::Void | Ty::Never => "undefined",
        Ty::Fn(_) => "function",
        Ty::Module(crate::loader::Dep::Builtin(name))
            if builtin_ctor_name(name).is_some()
                || matches!(
                    *name,
                    "Array"
                        | "Object"
                        | "String"
                        | "Number"
                        | "Boolean"
                        | "Symbol"
                        | "BigInt"
                        | "Function"
                        | "Error"
                        | "Date"
                        | "RegExp"
                        | "Buffer"
                ) =>
        {
            "function"
        }
        _ => "object",
    }
}

/// Whether a value of this type names a record's entry: a string, or a number,
/// which names the property its digits spell.
pub fn record_key(t: &Ty) -> bool {
    !t.is_opt() && matches!(t.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Num | Ty::NumSet(_) | Ty::Error)
}

/// Whether a property of this type carries no state: its type names one
/// value, a module's namespace, so what holds it is decided by the type.
pub fn single_valued(t: &Ty) -> bool {
    matches!(t, Ty::Module(_))
}

/// Whether `got as want` reads a container of `unknown`s out at an element
/// type: `unknown[] as string[]`, which the checker and the builder both ask.
pub fn reads_unknown_slots(got: &Ty, want: &Ty) -> bool {
    match (got, want) {
        (Ty::Array(g), Ty::Array(w)) | (Ty::Dict(g), Ty::Dict(w)) => {
            **g == Ty::Unknown && !matches!(**w, Ty::Unknown | Ty::Any)
        }
        _ => false,
    }
}

/// Whether a type has a `length` of its own rather than one it declares: a
/// string, an array and the values laid out as one.
pub fn has_own_length(t: &Ty) -> bool {
    matches!(
        t,
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Array(_) | Ty::TypedArray(_) | Ty::MatchResult | Ty::TemplateStrings | Ty::Arguments | Ty::Tuple(_)
    )
}

/// Which kind of value a type holds, where it holds exactly one.
///
/// `None` for whatever decides at run time, a sum, an `unknown`, an optional,
/// so two answers that differ name two types no value is in both of.
pub fn value_kind(t: &Ty) -> Option<u8> {
    Some(match t {
        Ty::Num | Ty::NumSet(_) => 0,
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => 1,
        Ty::Bool | Ty::BoolLit(_) => 2,
        Ty::BigInt => 3,
        Ty::Null => 4,
        Ty::Undef | Ty::Void => 5,
        Ty::Array(_) => 6,
        Ty::Tuple(_) => 7,
        Ty::Shape(_) => 8,
        Ty::Date => 9,
        Ty::TypedArray(_) => 10,
        Ty::Class(_) => 11,
        Ty::Map(_, _) => 12,
        Ty::Set(_) => 13,
        Ty::Dict(_) => 14,
        Ty::Fn(_) => 15,
        _ => return None,
    })
}

/// The six shapes an `unknown` can hold whatever the program does, in the
/// order their tags are handed out.
///
/// A seventh, the described box, is appended by `Analysis::tagged_members` for
/// a program that has one, so a program that never boxes narrows against the
/// six it can actually reach.
///
/// `undefined` is not one of them: it is the null pointer, so a value that is
/// absent needs no cell and `u === undefined` is a pointer compare. `null` is,
/// because JavaScript tells the two apart and a program that asks gets the
/// answer it gives.
/// How many slots the runtime's `tsi_unknown_tag` has, which is the six below
/// and the described box. The emitter hands over that many whether or not the
/// program has one, so the two halves cannot disagree about the length.
pub const UNKNOWN_SLOTS: usize = 7;

pub fn unknown_members() -> Vec<Ty> {
    vec![
        Ty::Str,
        Ty::Num,
        Ty::Bool,
        Ty::Null,
        Ty::Array(Arc::new(Ty::Unknown)),
        Ty::Dict(Arc::new(Ty::Unknown)),
    ]
}

/// The shapes an `object` can hold, which are `unknown`'s own less the
/// primitives.
///
/// `object` says a value is not a primitive and says nothing else, so it is
/// the cell `unknown` already is with the four primitive tags taken away, and
/// the described box carrying the rest. Mapping it to `unknown` instead
/// accepts `const x: object = 5`, which `tsc` rejects.
///
/// The list is filtered out of `unknown_members` rather than written again, so
/// a shape added there cannot become one `object` silently declines. The box
/// is unconditional here where `tagged_members` adds it to an `unknown` only
/// for a program that has one: without it this type has two members and admits
/// no class, no `Date` and no object literal, which is most of what `object`
/// means.
pub fn object_members() -> Vec<Ty> {
    non_nullish_members().into_iter()
        .filter(|m| !matches!(m, Ty::Str | Ty::Num | Ty::Bool))
        .collect()
}

/// Members all read by position that disagree about the element.
///
/// A read over these switches on the tag, each member answering its own.
/// Arrays that agree, a `RegExpMatchArray` being an array of strings, are one
/// load and no switch.
pub fn sequence_union(members: &[Ty]) -> bool {
    let element = |m: &Ty| match m {
        Ty::Array(e) => Some((**e).clone()),
        Ty::MatchResult | Ty::TemplateStrings => Some(Ty::Str),
        _ => None,
    };
    let agree = match members.first().and_then(element) {
        Some(first) => members.iter().all(|m| element(m).as_ref() == Some(&first)),
        None => false,
    };
    !members.is_empty()
        && !agree
        && members.iter().all(|m| {
            matches!(m, Ty::Tuple(_) | Ty::Array(_) | Ty::MatchResult | Ty::TemplateStrings | Ty::TypedArray(_))
        })
}

/// Element type of a uniform numeric/bigint typed-array or plain-array union.
///
/// Covers unions like `Uint8ClampedArray | Float16Array` or `ArrayLike<number>`.
pub fn typed_array_union_elem(members: &[Ty]) -> Option<Ty> {
    let elem_of = |m: &Ty| match m {
        Ty::TypedArray(p) => Some(p.elem_ty()),
        Ty::Array(e) if matches!(**e, Ty::Num | Ty::BigInt) => Some((**e).clone()),
        _ => None,
    };
    let first = elem_of(members.first()?)?;
    if members.iter().any(|m| matches!(m, Ty::TypedArray(_)))
        && members.iter().all(|m| elem_of(m).as_ref() == Some(&first))
    {
        Some(first)
    } else {
        None
    }
}

/// The position an index written as a non-negative integer literal names.
pub fn literal_position(e: &oxc_ast::ast::Expression<'_>) -> Option<usize> {
    match e.without_parentheses() {
        oxc_ast::ast::Expression::NumericLiteral(n) if n.value >= 0.0 && n.value.fract() == 0.0 => {
            Some(n.value as usize)
        }
        _ => None,
    }
}

/// An index a switch may write once per arm. Only one arm runs, so the
/// index is evaluated once whatever it is; what it may not hold is a function
/// or a class, whose body would be built once for each arm.
pub fn plain_index(e: &oxc_ast::ast::Expression<'_>) -> bool {
    use oxc_ast::ast::Expression as E;
    match e.without_parentheses() {
        E::NumericLiteral(_)
        | E::StringLiteral(_)
        | E::BooleanLiteral(_)
        | E::NullLiteral(_)
        | E::Identifier(_)
        | E::ThisExpression(_) => true,
        E::StaticMemberExpression(m) => plain_index(&m.object),
        E::PrivateFieldExpression(m) => plain_index(&m.object),
        E::ComputedMemberExpression(m) => plain_index(&m.object) && plain_index(&m.expression),
        E::BinaryExpression(b) => plain_index(&b.left) && plain_index(&b.right),
        E::LogicalExpression(l) => plain_index(&l.left) && plain_index(&l.right),
        E::UnaryExpression(u) => plain_index(&u.argument),
        E::ConditionalExpression(c) => plain_index(&c.test) && plain_index(&c.consequent) && plain_index(&c.alternate),
        E::TSAsExpression(a) => plain_index(&a.expression),
        E::TSNonNullExpression(a) => plain_index(&a.expression),
        E::TSSatisfiesExpression(a) => plain_index(&a.expression),
        _ => false,
    }
}

/// All non-nullish values, the domain of `NonNullable<unknown>` and `{}`.
///
/// Returned in canonical sorted order matching `SumTy::members`, so direct
/// slice comparisons against interned sums agree without re-sorting.
pub fn non_nullish_members() -> Vec<Ty> {
    let mut members: Vec<Ty> = unknown_members()
        .into_iter()
        .filter(|m| !matches!(m, Ty::Null))
        .chain([Ty::Described])
        .collect();
    members.sort();
    members.dedup();
    members
}

/// Whether a tagged type's array tag stands for any array, its record tag for
/// any record, and everything else goes in the described box.
///
/// `unknown` and the `object` that is `unknown` less its primitives are the
/// two of them, and a `Sum` holding the box is the second: nothing a program
/// can write puts `Ty::Described` in a member list, so the box in one is the
/// identity rather than a coincidence. An ordinary sum names its members
/// exactly and a value goes in under the one it is, which is why this is asked
/// rather than assumed. A union of `unknown[]` and `Record<string, unknown>`
/// spelled out by hand is that ordinary sum and must stay one: answering
/// otherwise would let a `Date` into it, which `tsc` rejects.
pub fn shape_tagged(of: &Ty, members: &[Ty]) -> bool {
    *of == Ty::Unknown || members.contains(&Ty::Described)
}

/// Which of `unknown`'s members a value of this type is held as, when the tag
/// falls out of the value's shape.
///
/// The array member stands for any array and the record member for any record:
/// the tag says which of the two shapes it is and nothing about what is
/// inside, and the container itself carries the word that says what its slots
/// hold. So widening one moves nothing, and a
/// `string | number | boolean | string[]` becoming an `unknown` is a change of
/// tag rather than a walk.
/// Whether `member` is `Promise<void>` taking a promise that settles with a
/// value, which it holds as one settling with nothing: a member naming the
/// value is the one that keeps it.
pub fn drops_settled(t: &Ty, member: &Ty) -> bool {
    matches!((t.inner(), member), (Ty::Promise(v), Ty::Promise(w)) if **w == Ty::Void && !matches!(**v, Ty::Void | Ty::Undef | Ty::Never))
}

pub fn unknown_member_for(t: &Ty) -> Option<Ty> {
    match t {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Some(Ty::Str),
        Ty::NumSet(_) => Some(Ty::Num),
        Ty::BoolLit(_) => Some(Ty::Bool),
        Ty::Num => Some(Ty::Num),
        Ty::Bool => Some(Ty::Bool),
        Ty::Null => Some(Ty::Null),
        Ty::Array(e) if describable(e) => Some(Ty::Array(Arc::new(Ty::Unknown))),
        Ty::Tuple(items) if items.iter().all(describable) => Some(Ty::Array(Arc::new(Ty::Unknown))),
        Ty::Dict(_) => Some(Ty::Dict(Arc::new(Ty::Unknown))),
        other if boxable(other) => Some(Ty::Described),
        _ => None,
    }
}

/// Whether a value of this type crosses into an `unknown` as a described box.
///
/// An array and a record are excluded even where their elements have no word
/// to describe them: those two shapes have tags of their own, and a `Date[]`
/// under the described tag would answer `Array.isArray` false where node
/// answers true. A refusal naming the element type is the honest answer there
/// and is the one that was already given.
///
/// A typed array is not one of those two and used to be excluded beside them.
/// `Array.isArray(new Uint8Array(3))` is false in node, which is exactly what
/// the box answers, so the reason did not apply to it and `tsc` takes
/// `const u: unknown = new Uint8Array(3)` where this refused it.
///
/// Everything else the allocator hands out goes in. The payload is one word,
/// so a type that is not a pointer has nothing to put there; the two that are
/// not, `number` and `boolean`, are members in their own right already.
/// Whether a union member is held differently from the value an `unknown`
/// holds for it, so reading one out of an `unknown` is a conversion rather
/// than a copy of the word: a boxed object, a tuple, which an `unknown` holds
/// as an array, and an array or a record whose slots are typed where the
/// `unknown`'s hold cells.
pub fn read_from_unknown_by_conversion(t: &Ty) -> bool {
    match t {
        Ty::Tuple(_) => true,
        Ty::Array(e) | Ty::Dict(e) => !matches!(**e, Ty::Unknown | Ty::Any),
        other => boxable(other),
    }
}

pub fn boxable(t: &Ty) -> bool {
    match t {
        // A tuple is an array to `Array.isArray` and to node, so it crosses
        // as one: its positions become the unknowns of an array.
        Ty::Array(_) | Ty::Dict(_) | Ty::Tuple(_) => false,
        Ty::Sum(_) | Ty::Unknown | Ty::Any | Ty::Described | Ty::Opt(..) => false,
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Num | Ty::NumSet(_) | Ty::Bool
        | Ty::BoolLit(_) => false,
        Ty::Null | Ty::Undef | Ty::Void | Ty::Never => false,
        other => other.is_ptr(),
    }
}

/// Whether a container of this element type can say what its slots hold.
///
/// `rt::any_kind` is the word it would carry and zero means there is none: an
/// array of `Date` has slots nothing can read back as an `unknown`, so it is
/// refused where it is widened rather than where it is read.
pub fn describable(elem: &Ty) -> bool {
    if crate::rt::any_kind(elem, false) == 0 {
        return false;
    }
    match elem.inner() {
        // An array in a slot is never the one being widened, so its own
        // elements have to be ones it already says.
        Ty::Array(e) => describable(e) && !told_where_widened(e),
        // A record reads its values as `unknown`s through the function it is
        // handed where it is widened itself, and one held in an array's slot
        // never is. Its values have to be ones the word alone reads.
        Ty::Dict(e) => describable(e) && !holds_objects(e),
        _ => true,
    }
}

/// Whether an array of this element crosses into an `unknown` as a copy.
///
/// A sum's slots hold its own tags, which no word the container carries can
/// say, so the array is rebuilt of `unknown`s. A record or a class read at
/// another type is the same kind of copy, named in `contract.md`.
pub fn widens_by_copy(elem: &Ty) -> bool {
    matches!(elem.inner(), Ty::Iface(_) | Ty::Tuple(_))
        || (!describable(elem) && (boxable(elem.inner()) || matches!(elem.inner(), Ty::Sum(_) | Ty::BoolLit(_))))
}

/// Whether a value of this type is an object, which has a `constructor`.
pub fn made_by_constructor(t: &Ty) -> bool {
    matches!(
        t,
        Ty::Sum(_) | Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Dict(_) | Ty::Array(_) | Ty::Described
    )
}

/// Whether `for await` walks a value of this type, or `for...of` does.
///
/// That is whether it has `Symbol.asyncIterator` or `Symbol.iterator`. `None`
/// for a type that may declare either for itself, a class or a layout, and
/// for one that has no properties to ask.
pub fn walked(t: &Ty, asynchronous: bool) -> Option<bool> {
    if t.is_opt() {
        return None;
    }
    match t {
        Ty::AsyncGen(_) | Ty::ReadableStream(_) => Some(asynchronous),
        Ty::Array(_) | Ty::Tuple(_) | Ty::Gen(..) | Ty::Iter(_) | Ty::Set(_) | Ty::Map(..) | Ty::TypedArray(_) => {
            Some(!asynchronous)
        }
        // A plain record (`Record<string, T>`) only holds string keys and never
        // carries `Symbol.iterator` or `Symbol.asyncIterator`.
        Ty::Dict(_) => Some(false),
        _ => None,
    }
}

/// Whether an array of this element says what it holds only once told.
///
/// The runtime made the element and gave the array its own operations, which
/// for a typed array read as an array of arrays. `Builder::convert` tells the
/// array where it goes into an `unknown`.
pub fn told_where_widened(elem: &Ty) -> bool {
    matches!(elem.inner(), Ty::TypedArray(_))
}

/// Whether a container of this element holds, at any depth, objects the
/// compiler laid out, which are read by a described id rather than a word.
fn holds_objects(elem: &Ty) -> bool {
    match elem.inner() {
        Ty::Shape(_) | Ty::Class(_) | Ty::Union(_) | Ty::TypedArray(_) => true,
        Ty::Array(e) | Ty::Dict(e) => holds_objects(e),
        _ => false,
    }
}

/// The two doubles that stand for `undefined` and `null` in an optional number.
///
/// A `number | undefined` is a double rather than a pointer to one. There is no
/// spare *value* in a double, which is what this file used to say and why an
/// optional number allocated; but there are spare NaNs. Every NaN is one value
/// to a program, `Number.isNaN` is true for all of them and nothing can print
/// one apart from another, so two payloads no arithmetic produces are free to
/// take. V8 reserves a NaN the same way and for the same reason.
///
/// Neither is the NaN a division by zero makes, which is `0xFFF8` with an empty
/// payload, nor the one the specification names, which is `0x7FF8` with an
/// empty payload.
///
/// Every test against them is on the bits: `fcmp` answers false for a NaN
/// compared with itself, which is the whole point and also the trap.
pub const OPT_NUM_UNDEF: u64 = 0x7FF8_0000_0000_0011;
pub const OPT_NUM_NULL: u64 = 0x7FF8_0000_0000_0012;
/// The third, which `ts_map_slot_read_number` answers for a slot that holds
/// neither a number nor an absence. `runtime/rt.h` names it beside the two.
pub const MAP_NOT_A_NUMBER: u64 = 0x7FF8_0000_0000_0013;

/// Whether `T | null` has to put `T` on the heap to make room for the absence.
///
/// A pointer has the null address and a number has its spare NaNs. Everything
/// else, which is `boolean`, is boxed.
pub fn opt_boxed(inner: &Ty) -> bool {
    inner.is_bool()
}

/// The bits that stand for an absent optional number.
pub fn opt_num_absent(n: Nullish) -> u64 {
    if n.undef { OPT_NUM_UNDEF } else { OPT_NUM_NULL }
}

/// How one member of a sum is held in the single word a value of it is.
///
/// A sum is a pointer whose low three bits say which member it holds. Every
/// block the allocator hands out is sixteen-byte aligned and every payload
/// eight past one, so those bits are always zero and taking them costs nothing.
/// The whole word being zero is `undefined`, which is why no member takes tag
/// zero.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SumSlot {
    /// The member is a pointer, and the value is that pointer with the tag in
    /// it. Nothing is allocated: this is the case that used to cost a cell.
    Ptr,
    /// One bit, in bit three.
    Bool,
    /// Nothing at all: the tag is the whole of it.
    Null,
    /// A `number`, which needs all sixty-four bits and so keeps its cell.
    Box,
    /// A value of a type the tag alone cannot name, in sixteen bytes holding
    /// that type's compile-time id and the value. The box owns the value, so
    /// its release is the id's switch and then the sixteen bytes.
    Desc,
}

/// Each member's slot and tag.
///
/// `None` when the members will not fit: seven tags, because zero is the
/// absence of a value, and a member this cannot hold in a word at all. A sum
/// that does not fit is a compile error naming it rather than a second
/// representation nobody can predict.
pub fn sum_slots(members: &[Ty]) -> Option<Vec<(Ty, SumSlot, u8)>> {
    // Seven tags, because zero belongs to the values that are not there.
    if members.iter().filter(|m| **m != Ty::Null).count() > 7 {
        return None;
    }
    let slot_of = |m: &Ty| match m {
        Ty::Null => Some(SumSlot::Null),
        // A literal boolean is one of the two singletons a `boolean` is, so it
        // shares the slot. A sum naming both of them would want two tags for
        // one; `intern_sum` collapses that pair into `boolean` first.
        Ty::Bool | Ty::BoolLit(_) => Some(SumSlot::Bool),
        // A set of numeric literals is a number and keeps a number's cell.
        // Without it `[string, number] | 204` had no slot for its second
        // member at all, so `sum_slots` answered `None`, the whole type lost
        // its tags and the value was stored bare: `store ptr %t1` on an `i64`.
        // The string half never showed it, `StrLit` and `StrSet` both being
        // pointers already.
        Ty::Num | Ty::NumSet(_) => Some(SumSlot::Box),
        Ty::Described => Some(SumSlot::Desc),
        other if other.is_ptr() => Some(SumSlot::Ptr),
        _ => None,
    };

    // Tags are handed out by what taking a reference to the member costs, in
    // that order, so that both questions a retain asks are a comparison rather
    // than a table. A member whose class is empty costs nothing at all: the
    // comparison folds and the retain is left with the one increment every
    // other value in the compiler pays.
    //
    // Tag zero is the two values that are not there: the null pointer, which is
    // `undefined`, and the singleton the program calls `null`. Both have their
    // low three bits clear already, so `null` needs no encoding at all and a
    // test against it is the same comparison it has always been.
    let class = |m: &Ty, slot: SumSlot| match slot {
        SumSlot::Null | SumSlot::Bool => 0,
        // The cell a `number` keeps and the box a described value keeps are
        // both the allocator's, so their counts sit behind the pointer as
        // every compiler-laid-out value's does.
        SumSlot::Box | SumSlot::Desc => 2,
        SumSlot::Ptr if !crate::mir::rc_managed(m) => 0,
        SumSlot::Ptr => u8::from(crate::own::table::rc_before_pointer(m)) + 1,
    };

    let mut next: u8 = 1;
    let mut tags: Vec<Option<u8>> = vec![None; members.len()];
    for want in 0..=2 {
        for (i, m) in members.iter().enumerate() {
            let slot = slot_of(m)?;
            if slot == SumSlot::Null {
                tags[i] = Some(0);
                continue;
            }
            if class(m, slot) != want || tags[i].is_some() {
                continue;
            }
            tags[i] = Some(next);
            next += 1;
        }
    }

    let mut out = Vec::with_capacity(members.len());
    for (i, m) in members.iter().enumerate() {
        out.push((m.clone(), slot_of(m)?, tags[i]?));
    }
    Some(out)
}

/// What comparing two members held under each tag is, packed one nibble per
/// tag.
///
/// A sum is a pointer with the tag in its low three bits, so two values of one
/// are the same word only when they are the same allocation. Two of the five
/// slots allocate per widening, which made `const a: unknown = 5` and
/// `const b: unknown = 5` two cells and `a === b` false where node answers
/// true. What has to be compared is what the slot holds, and which comparison
/// that is depends only on the tag, so the whole of it fits in a constant the
/// runtime is handed beside the two words.
///
/// The kinds are deliberately coarser than the slots. Every member whose value
/// *is* its word compares as one, whether it is `null`, a boolean singleton or
/// an object, because two of those are equal exactly when their untagged words
/// are. That also makes the table meaningful across two different sums: their
/// tags disagree, their kinds do not.
///
/// Bit 32 is set on every table, so a sum all of whose members compare by
/// their word is still told apart from a type that is not a sum at all. The
/// map reads that bit to decide whether a key needs any of this.
pub const SUM_IS_TAGGED: i64 = 1 << 32;
pub const SUM_KIND_WORD: i64 = 0;
pub const SUM_KIND_STR: i64 = 1;
pub const SUM_KIND_NUM: i64 = 2;
pub const SUM_KIND_DESC: i64 = 3;
pub const SUM_KIND_BIGINT: i64 = 4;
pub const SUM_KIND_FN: i64 = 5;
pub const SUM_KIND_IFACE: i64 = 6;

pub fn sum_kinds(slots: &[(Ty, SumSlot, u8)]) -> i64 {
    let mut table = SUM_IS_TAGGED;
    for (m, slot, tag) in slots {
        let kind = match slot {
            SumSlot::Box => SUM_KIND_NUM,
            SumSlot::Desc => SUM_KIND_DESC,
            SumSlot::Ptr => match m {
                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => SUM_KIND_STR,
                Ty::BigInt => SUM_KIND_BIGINT,
                Ty::Fn(_) => SUM_KIND_FN,
                Ty::Iface(_) => SUM_KIND_IFACE,
                _ => SUM_KIND_WORD,
            },
            SumSlot::Null | SumSlot::Bool => SUM_KIND_WORD,
        };
        table |= kind << (4 * i64::from(*tag));
    }
    table
}

/// The lowest tag whose member has to be counted, and the lowest whose count
/// sits behind the pointer rather than at its first field.
///
/// Eight when the class is empty, which is what makes the comparison against it
/// fold away. `sum_slots` hands tags out in this order so that both are one
/// comparison; nothing else may reorder them.
pub fn sum_thresholds(slots: &[(Ty, SumSlot, u8)]) -> (u8, u8) {
    let mut counted = 8;
    let mut before = 8;
    for (m, slot, tag) in slots {
        let own = matches!(slot, SumSlot::Box | SumSlot::Desc);
        let cnt = own || crate::mir::rc_managed(m);
        if !cnt {
            continue;
        }
        counted = counted.min(*tag);
        if own || crate::own::table::rc_before_pointer(m) {
            before = before.min(*tag);
        }
    }
    (counted, before)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunctionKind {
    Arrow,
    Ordinary,
    Generator,
    NonConstructor,
}

/// A lone surrogate inside one of the compiler's own strings.
///
/// A property name may hold half a surrogate pair, `{ "\uD800": 1 }` being
/// legal JavaScript, and a Rust `String` cannot: it is UTF-8 and a surrogate
/// has no encoding there. So a name carries one as `LONE` followed by its four
/// hex digits, which compares and hashes like any other text while compiling,
/// and `wtf8` writes the real thing where a constant goes into the program:
/// the three bytes the runtime's strings hold one as.
///
/// `LONE` is U+10FFFF, a noncharacter no decoder produces, where the parser's
/// own marker is U+FFFD, which every lossy decoder produces. Text holding
/// U+10FFFF followed by four hex digits naming a surrogate reads as one too;
/// nothing else does.
pub const LONE: char = '\u{10FFFF}';

/// A string literal's value in the spelling above. `flagged` is the parser's
/// word that the value holds its own marker, U+FFFD and four hex digits, with
/// a real U+FFFD written as `fffd`.
pub fn lone_spelled(value: &str, flagged: bool) -> String {
    if !flagged {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find('\u{FFFD}') {
        out.push_str(&rest[..at]);
        let after = &rest[at + '\u{FFFD}'.len_utf8()..];
        let Some(digits) = after.get(..4) else {
            out.push('\u{FFFD}');
            rest = after;
            continue;
        };
        if digits.eq_ignore_ascii_case("fffd") {
            out.push('\u{FFFD}');
        } else {
            out.push(LONE);
            out.push_str(digits);
        }
        rest = &after[4..];
    }
    out.push_str(rest);
    out
}

/// The surrogate `LONE` and the four digits at the head of `text` name.
fn lone_at(text: &str) -> Option<u32> {
    let digits = text.strip_prefix(LONE)?.get(..4)?;
    u32::from_str_radix(digits, 16).ok().filter(|unit| (0xD800..=0xDFFF).contains(unit))
}

/// The bytes a constant is written as, and how many UTF-16 units it is.
pub fn wtf8(text: &str) -> (Vec<u8>, usize) {
    if !text.contains(LONE) {
        return (text.as_bytes().to_vec(), text.encode_utf16().count());
    }
    let (mut bytes, mut units) = (Vec::with_capacity(text.len()), 0);
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if let Some(unit) = lone_at(rest) {
            bytes.extend([0xE0 | (unit >> 12) as u8, 0x80 | ((unit >> 6) & 0x3F) as u8, 0x80 | (unit & 0x3F) as u8]);
            units += 1;
            rest = &rest[LONE.len_utf8() + 4..];
            continue;
        }
        let mut buffer = [0u8; 4];
        bytes.extend(c.encode_utf8(&mut buffer).as_bytes());
        units += c.len_utf16();
        rest = &rest[c.len_utf8()..];
    }
    (bytes, units)
}

/// A property name as `JSON.stringify` writes it, quotes included.
pub fn json_quoted(name: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(name.len() + 2);
    out.push('"');
    let mut rest = name;
    while let Some(c) = rest.chars().next() {
        // Half a pair is written as the escape it is, the way node writes it.
        if let Some(unit) = lone_at(rest) {
            let _ = write!(out, "\\u{unit:04x}");
            rest = &rest[LONE.len_utf8() + 4..];
            continue;
        }
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
        rest = &rest[c.len_utf8()..];
    }
    out.push('"');
    out
}

/// Sanitise a formatted type name into an ASCII identifier fragment for IR
/// symbol names.
pub fn sanitise_ty(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// Runtime N-API value tag for a static type, or `None` if it cannot cross
/// the addon boundary directly.
pub fn napi_value_tag(ty: &Ty) -> Option<i32> {
    Some(match ty.inner() {
        Ty::Null => 1,
        Ty::Bool | Ty::BoolLit(_) => 2,
        Ty::Num | Ty::NumSet(_) => 3,
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => 4,
        Ty::Shape(_) | Ty::Addon(_) | Ty::Dict(_) => 5,
        Ty::Array(_) => 6,
        Ty::Fn(_) => 7,
        Ty::TypedArray(_) | Ty::ArrayBuffer => 10,
        Ty::Date => 11,
        Ty::BigInt => 12,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_lone_surrogate_is_three_bytes_and_one_unit() {
        let name = super::lone_spelled("a\u{FFFD}d800\u{FFFD}fffd", true);
        assert_eq!(name, format!("a{}d800{}", super::LONE, '\u{FFFD}'));
        let (bytes, units) = super::wtf8(&name);
        assert_eq!(bytes, [b'a', 0xED, 0xA0, 0x80, 0xEF, 0xBF, 0xBD]);
        assert_eq!(units, 3);
        assert_eq!(super::json_quoted(&name), "\"a\\ud800\u{FFFD}\"");
        assert_eq!(super::wtf8("\u{FFFD}d800").1, 5);
    }

    use super::{FnTy, Ty};
    use std::sync::Arc;
    use std::collections::{BTreeSet, HashSet};

    #[test]
    fn function_keys_preserve_receiver_slots() {
        let plain = FnTy::new(vec![Ty::Num], Ty::Str);
        let mut method = plain.clone();
        method.this_param = Some(Arc::new(Ty::Unknown));
        let mut viewed = method.clone();
        viewed.this_param = Some(Arc::new(Ty::Str));
        let signatures = [plain, method, viewed];
        let hashed: HashSet<_> = signatures.iter().cloned().collect();
        let ordered: BTreeSet<_> = signatures.into_iter().collect();
        assert_eq!(hashed.len(), 3);
        assert_eq!(ordered.len(), 3);
        assert!(ordered.iter().all(|signature| hashed.contains(signature)));
    }
}
