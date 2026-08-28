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
