//! Type compatibility shared by inference and representation adapters.
//! Recursive comparisons reuse assumptions; inference also records boxed types.

use std::sync::Arc;
use crate::infer::check::sub_member;
use crate::infer::{Analysis, Field, Infer, ValueProducer};
use crate::mir::FieldOwner;
use crate::ty::Ty;
use rustc_hash::FxHashSet;
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;

thread_local! {
    /// When set, `any` acts strictly as a top type in subtyping checks
    /// (for type joins in `Infer::subsumes`) rather than a wildcard subtype of
    /// concrete types or `unknown`.
    static STRICT_ANY: Cell<bool> = const { Cell::new(false) };
}

fn strict_any() -> bool {
    STRICT_ANY.with(Cell::get)
}

fn with_strict_any<T>(enabled: bool, f: impl FnOnce() -> T) -> T {
    struct Guard(bool);
    impl Drop for Guard {
        fn drop(&mut self) {
            STRICT_ANY.with(|c| c.set(self.0));
        }
    }
    let prev = STRICT_ANY.with(|c| c.replace(enabled));
    let _guard = Guard(prev);
    f()
}

/// Whether two member types' literal / nominal discriminant fields agree.
/// Prevents shapes with identical runtime layouts but opposing literal tags
/// (e.g. `IteratorYieldResult { done?: false }` vs `IteratorReturnResult { done: true }`)
/// from being conflated across sum slots or tag-remapping passes.
pub(crate) fn discriminants_agree(a: &Analysis, m: &Ty, y: &Ty) -> bool {
    let shape_of = |t: &Ty| match t.inner() {
        Ty::Shape(i) | Ty::Iface(i) => Some(*i),
        _ => None,
    };
    let literal = |t: &Ty| {
        matches!(t.inner(), Ty::BoolLit(_) | Ty::StrLit(_))
            || matches!(t.inner(), Ty::NumSet(v) if v.len() == 1)
    };
    if let (Some(mi), Some(yi)) = (shape_of(m), shape_of(y)) {
        let (Some(from), Some(to)) = (
            a.shapes.get(mi as usize).map(|s| &s.fields),
            a.shapes.get(yi as usize).map(|s| &s.fields),
        ) else {
            return true;
        };
        return from.iter().all(|f| {
            let Some(g) = to.iter().find(|g| g.name == f.name) else { return true };
            if literal(&f.ty) && literal(&g.ty) && f.ty.inner() != g.ty.inner() {
                return false;
            }
            if let (Some(a_tag), Some(b_tag)) = (
                a.shape_tags.get(&(mi, f.name.clone())),
                a.shape_tags.get(&(yi, g.name.clone())),
            ) && a_tag != b_tag
            {
                return false;
            }
            true
        });
    }
    if matches!(m.inner(), Ty::Class(_)) && shape_of(y).is_some() {
        return a.class_discriminants(m, y) != Some(false);
    }
    if shape_of(m).is_some() && matches!(y.inner(), Ty::Class(_)) {
        return a.class_discriminants(y, m) != Some(false);
    }
    true
}

/// Downcast from a local anonymous class (such as a class-factory base like
/// `Schema.Class` / `Schema.Error`) to a subclass whose static `base` chain
/// passes through a shape-synthesised class (`a.shape_classes`). Both sides
/// are non-optional polymorphic classes with matching native backing, so a
/// vtable check against `@vt.<want_cls>` at offset 0 is sound.
pub(crate) fn factory_class_downcast(a: &Analysis, got: &Ty, want: &Ty) -> Option<String> {
    let (Ty::Class(got_cls), Ty::Class(want_cls)) = (got, want) else {
        return None;
    };
    if got_cls == want_cls || !got_cls.starts_with("local.") {
        return None;
    }
    let got_info = a.classes.get(got_cls)?;
    let want_info = a.classes.get(want_cls)?;
    if !got_info.polymorphic
        || !want_info.polymorphic
        || Infer::native_of(a, got_cls) != Infer::native_of(a, want_cls)
    {
        return None;
    }
    let mut cur = want_info.base.as_deref();
    for _ in 0..=a.classes.len() {
        let base = cur?;
        if a.shape_classes.contains(base) {
            return Some(got_cls.clone());
        }
        cur = a.classes.get(base).and_then(|c| c.base.as_deref());
    }
    None
}

pub(crate) fn shapes_same_layout(a: &Analysis, x: u32, y: u32) -> bool {
    let boxed = RefCell::new(BTreeSet::new());
    let assuming = RefCell::new(FxHashSet::default());
    let widened = RefCell::new(FxHashSet::default());
    let viewed = RefCell::new(FxHashSet::default());
    let rel = TypeRelation {
        a,
        boxed: &boxed,
        assuming: &assuming,
        widened: &widened,
        viewed: &viewed,
        no_views: true,
        type_level: true,
        js_erased: false,
    };
    rel.same_layout(x, y, &mut Seen::default())
}

pub(crate) struct TypeRelation<'a> {
    pub a: &'a Analysis,
    pub boxed: &'a RefCell<BTreeSet<Ty>>,
    pub assuming: &'a RefCell<FxHashSet<(Ty, Ty)>>,
    /// `Analysis::widened`, written as the prefix rule answers.
    pub widened: &'a RefCell<FxHashSet<(u32, u32)>>,
    /// The layouts a value of another layout was written into by having
    /// the members and not the offsets: `class FiberImpl implements Fiber`
    /// into a `Fiber`. Such a layout is a view from then on, every value
    /// of it a witness, and the analysis runs again knowing it.
    pub viewed: &'a RefCell<FxHashSet<u32>>,
    /// Whether a view may be made at all. A question about what a value
    /// *is*, a record of the entry or a layout of its own, is asked with
    /// this off, so that the answer is the pointer's and not a view's.
    pub no_views: bool,
    /// A question about types rather than about a value that will cross: a
    /// conditional type's `extends`. There everything is assignable to
    /// `unknown`, as `tsc` has it, whether or not a value of it could be
    /// boxed into one, and nothing is recorded as boxed or viewed, no value
    /// being about to go anywhere.
    pub type_level: bool,
    /// Untyped JS unit: string literal unions erased to `string` share the
    /// exact same `TsStr*` runtime representation as `Ty::Str`.
    pub js_erased: bool,
}

impl TypeRelation<'_> {
    /// Compatibility where `any` is strictly a top type (never a subtype of
    /// concrete types or `unknown`), used by `Infer::subsumes` for type joins.
    pub fn compatible_strict_any(&self, got: &Ty, want: &Ty) -> bool {
        with_strict_any(true, || self.compatible(got, want))
    }

    pub fn compatible(&self, got: &Ty, want: &Ty) -> bool {
        if self.type_level && *want == Ty::Unknown {
            return true;
        }
        let compatible = self.compatible_types(got, want);
        if compatible && !self.type_level {
            self.value_view(got, want);
            // A record of values an `unknown` has a shape for keeps its own
            // slots under the tag, so every reader of a record of `unknown`s
            // asks the table what they are from then on, as it does where
            // the record is widened to one directly.
            // A sum crossing in carries its members across with it, so a
            // record or an array among them is widened as one alone is.
            let check_widen = |g: &Ty| {
                if let Ty::Dict(held) = g
                    && matches!(want.inner(), Ty::Unknown | Ty::Any)
                    && !self.a.records_widened.load(std::sync::atomic::Ordering::Relaxed)
                    && !matches!(**held, Ty::Unknown | Ty::Any)
                    && (2..=8).contains(&crate::rt::any_kind(held.inner(), false))
                {
                    self.a.records_widened.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                // An array the same way, into an `unknown` or into the `object`
                // that is one with its primitives left out.
                if let Ty::Array(held) = g
                    && !self.a.arrays_widened.load(std::sync::atomic::Ordering::Relaxed)
                    && !matches!(**held, Ty::Unknown | Ty::Any)
                    && (2..=9).contains(&crate::rt::any_kind(held.inner(), false))
                    && (*want == Ty::Unknown
                        || matches!(want.inner(), Ty::Array(e) if matches!(e.inner(), Ty::Unknown | Ty::Any))
                        || self.a.tagged_members(want).is_some_and(|ms| ms.contains(&Ty::Array(Arc::new(Ty::Unknown)))))
                {
                    self.a.arrays_widened.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            };
            match got.inner() {
                Ty::Sum(_) if matches!(want.inner(), Ty::Unknown | Ty::Any) => {
                    if let Some(members) = self.a.tagged_members(got.inner()) {
                        for m in &members {
                            check_widen(m);
                        }
                    }
                }
                g @ (Ty::Dict(_) | Ty::Array(_)) => check_widen(g),
                _ => {}
            }
            if matches!(want.inner(), Ty::Iface(_)) && !matches!(got.inner(), Ty::Iface(_)) {
                // Erasing a witness boxes its original receiver, not the interface.
                self.compatible(got, &Ty::Unknown);
            }
            if let (Ty::Fn(from), Ty::Fn(to)) = (got.inner(), want.inner())
                && (from.any || to.any)
            {
                for ty in from.params.iter().chain(&to.params).chain([&from.ret, &to.ret]) {
                    self.compatible(ty, &Ty::Unknown);
                }
            }
        }
        compatible
    }

    /// Whether every slot of a container of this element can be read as an
    /// `unknown`, describing the object types among them on the way.
    fn describes_slots(&self, elem: &Ty) -> bool {
        match elem.inner() {
            Ty::Array(inner) => self.describes_slots(inner),
            object @ (Ty::Shape(_) | Ty::Class(_) | Ty::Union(_) | Ty::TypedArray(_)) => self.compatible(object, &Ty::Unknown),
            _ => true,
        }
    }

    fn value_view(&self, got: &Ty, want: &Ty) {
        let (producer, from, to) = match (got.inner(), want.inner()) {
            (Ty::Promise(from), Ty::Promise(to))
            | (Ty::AsyncGen(from), Ty::AsyncGen(to))
            | (Ty::ReadableStream(from), Ty::ReadableStream(to)) => (ValueProducer::Promise, from, to),
            // What a generator returns crosses the way what it yields does,
            // and what it is sent crosses the other way: the caller holding
            // the wider type is the one writing it.
            (Ty::Gen(from, from_ret, from_sent), Ty::Gen(to, to_ret, to_sent)) => {
                for (from, to) in [(from_ret, to_ret), (to_sent, from_sent)] {
                    if from != to && **from != Ty::Never && **from != Ty::Void {
                        self.a.value_views.write().unwrap().insert((ValueProducer::Generator, (**from).clone(), (**to).clone()));
                        self.compatible(from, &Ty::Unknown);
                    }
                }
                (ValueProducer::Generator, from, to)
            }
            (Ty::Array(from) | Ty::Set(from) | Ty::Iter(from), Ty::Gen(to, to_ret, _)) => {
                if **to_ret != Ty::Undef {
                    self.a.value_views.write().unwrap().insert((ValueProducer::Generator, Ty::Undef, (**to_ret).clone()));
                }
                (ValueProducer::Generator, from, to)
            }
            (Ty::ArrayMin(arr, _), Ty::Gen(to, to_ret, _)) => match arr.inner() {
                Ty::Array(from) => {
                    if **to_ret != Ty::Undef {
                        self.a.value_views.write().unwrap().insert((ValueProducer::Generator, Ty::Undef, (**to_ret).clone()));
                    }
                    (ValueProducer::Generator, from, to)
                }
                _ => return,
            },
            (Ty::OpenTuple(o), Ty::Gen(to, to_ret, _)) => match o.array.inner() {
                Ty::Array(from) => {
                    if **to_ret != Ty::Undef {
                        self.a.value_views.write().unwrap().insert((ValueProducer::Generator, Ty::Undef, (**to_ret).clone()));
                    }
                    (ValueProducer::Generator, from, to)
                }
                _ => return,
            },
            (Ty::Str, Ty::Gen(to, to_ret, _)) => {
                if **to_ret != Ty::Undef {
                    self.a.value_views.write().unwrap().insert((ValueProducer::Generator, Ty::Undef, (**to_ret).clone()));
                }
                if **to != Ty::Str {
                    self.a.value_views.write().unwrap().insert((ValueProducer::Generator, Ty::Str, (**to).clone()));
                    self.compatible(&Ty::Str, &Ty::Unknown);
                }
                return;
            }
            (Ty::Map(k, v), Ty::Gen(to, to_ret, _)) => {
                if **to_ret != Ty::Undef {
                    self.a.value_views.write().unwrap().insert((ValueProducer::Generator, Ty::Undef, (**to_ret).clone()));
                }
                let pair = Ty::tuple(vec![(**k).clone(), (**v).clone()]);
                if pair != **to {
                    self.a.value_views.write().unwrap().insert((ValueProducer::Generator, pair.clone(), (**to).clone()));
                    self.compatible(&pair, &Ty::Unknown);
                }
                return;
            }
            _ => return,
        };
        if from != to && **from != Ty::Never {
            self.a.value_views.write().unwrap().insert((producer, (**from).clone(), (**to).clone()));
            if matches!(got.inner(), Ty::AsyncGen(_)) {
                self.a.generator_views.write().unwrap().insert(((**from).clone(), (**to).clone()));
            }
            self.compatible(from, &Ty::Unknown);
        }
    }

    fn compatible_types(&self, got: &Ty, want: &Ty) -> bool {
        // A `void` value is `undefined` at run time, so it goes where a union
        // admitting `undefined` is wanted: `cb: () => boolean | void`, held as
        // `boolean | undefined`, returning a call that answers nothing is the
        // shape. Not where `undefined` alone is, which the program wrote as
        // such and which `tsc` refuses a `void` for.
        if *got == Ty::Void
            && (*want == Ty::Unknown || (*want != Ty::Undef && want.nullish().is_some_and(|n| n.undef)))
        {
            return true;
        }
        if *want == Ty::Any {
            return with_strict_any(false, || self.compatible(got, &Ty::Unknown));
        }
        if *got == Ty::Any {
            if strict_any() {
                return *want == Ty::Any;
            }
            // A promise read out of an `any` settles through the view each
            // boxed promise has to it, as one read out of an `unknown` does.
            if !self.type_level && matches!(want.inner(), Ty::Promise(_)) {
                self.asserted(&Ty::Unknown, want.inner());
            }
            if !self.type_level {
                self.describe_unboxed_fn_params(want);
            }
            if !self.type_level && !self.no_views {
                self.mark_viewed_interfaces(want);
            }
            return *want != Ty::Never;
        }
        if *got == Ty::Never {
            return true;
        }
        if got.assignable_to(want) {
            return true;
        }
        if !matches!(want.peel_opt(), Ty::Indexed { .. }) && sub_member(self.a, got, want) {
            return true;
        }
        match (got, want) {
            (Ty::Indexed { object: from, value: fv }, Ty::Indexed { object: to, value: tv }) => {
                return self.compatible(from, to) && self.compatible(fv, tv);
            }
            // Unwrap an optional target before stripping the index signature so
            // `Indexed<A, V>` into `Indexed<B, W> | undefined` preserves `fv`.
            (Ty::Indexed { .. }, Ty::Opt(w, _)) => return self.compatible(got, w),
            // Let a tagged union check each member against the full indexed
            // type before stripping to `object`.
            (Ty::Indexed { object, .. }, Ty::Sum(_))
                if !matches!(object.inner(), Ty::Sum(_) | Ty::Unknown) => {}
            (Ty::Indexed { value, .. }, Ty::Dict(want_v)) => return self.compatible(value, want_v),
            (Ty::Indexed { object, .. }, want) => return self.compatible(object, want),
            (Ty::Sum(_), Ty::Indexed { .. }) => {
                return self
                    .a
                    .tagged_members(got)
                    .is_some_and(|ms| !ms.is_empty() && ms.iter().all(|m| self.compatible(m, want)));
            }
            (_, Ty::Indexed { object, value }) => {
                if !self.compatible(got, object) { return false; }
                return match got.inner() {
                    Ty::Shape(shape) | Ty::Iface(shape) => self.a.shapes[*shape as usize].fields.iter()
                        .all(|field| self.compatible(&field.ty, &Ty::Unknown)
                            && (field.name.starts_with("@@") || self.compatible(&field.ty, value))),
                    Ty::Class(c) => self.a.classes.get(c).is_some_and(|ci| {
                        ci.fields.iter().all(|field| {
                            field.name.starts_with('#')
                                || field.name.starts_with("@@")
                                || (self.compatible(&field.ty, &Ty::Unknown)
                                    && self.compatible(&field.ty, value))
                        })
                    }),
                    Ty::Dict(held) => self.compatible(held, value),
                    _ => false,
                };
            }
            _ => {}
        }
        // In JS units, widened primitive values flow into literal/union-of-literal
        // positions (identical runtime representation); preserve distinct string
        // literals (`"texture"` vs `"fill"`, `"webgpu"` vs `"2d"`) so overload
        // selection and discriminated-union matching stay exact.
        if self.js_erased && (!got.is_opt() || want.is_opt()) {
            match (got.inner(), want.inner()) {
                (Ty::Str, Ty::StrSet(_) | Ty::StrLit(_))
                | (Ty::Num, Ty::NumSet(_))
                | (Ty::Bool, Ty::BoolLit(_)) => return true,
                (Ty::StrSet(g), Ty::StrSet(w)) if g.iter().any(|s| w.contains(s)) => return true,
                _ => {}
            }
        }
        // In untyped JS units (`strictNullChecks: false`), `null` / `undefined`
        // and optional values flow into non-optional positions (e.g. `this._x = null`
        // in `destroy()`, `let x = map[k]; fn(x)`). `build/expr.rs` converts
        // absent values to the target's zero/null representation safely.
        if self.js_erased {
            // In JS units, `unknown` (or a sum containing `unknown`/`described`)
            // flowing into `{} | null` (every non-undefined value) drops
            // `undefined` under `strictNullChecks: false`.
            if (matches!(got.inner(), Ty::Unknown)
                || self.a.tagged_members(got.inner()).is_some_and(|ms| {
                    ms.contains(&Ty::Unknown) || ms.contains(&Ty::Described)
                }))
                && let Ty::Opt(wi, wn) = want
                && wn.null
                && self.a.tagged_members(wi).is_some_and(|ms| ms.contains(&Ty::Described))
            {
                return true;
            }
            if !want.is_opt() && !matches!(want, Ty::Never) {
                if *got == Ty::Null && (want.is_num() || want.is_ptr()) {
                    return true;
                }
                if *got == Ty::Undef && (want.is_ptr() || want.is_bool()) {
                    return true;
                }
            }
            if !want.is_opt() {
                if got.is_opt()
                    && !matches!(got.inner(), Ty::Null | Ty::Undef)
                    && !matches!(want, Ty::Void | Ty::Never | Ty::Error | Ty::Null | Ty::Undef)
                    && self.compatible(got.inner(), want)
                {
                    return true;
                }
            } else if got.is_opt()
                && !matches!(got.inner(), Ty::Null | Ty::Undef)
                && self.compatible(got.inner(), want.inner())
            {
                return true;
            }
        }
        // In untyped JS units, a dynamic `Record<string, any>` (from object
        // spreads or incremental property construction) converts into a data
        // layout via `unknown_shape_as` (`from_record` fast path).
        if self.js_erased
            && let Ty::Dict(v) = got.inner()
            && matches!(v.inner(), Ty::Unknown | Ty::Any)
            && let Ty::Shape(si) | Ty::Iface(si) = want.inner()
            && !self.a.shapes[*si as usize].iface
            && (!got.is_opt() || want.is_opt())
        {
            if !self.type_level {
                self.compatible(got, &Ty::Unknown);
            }
            return true;
        }
        // In untyped JS units, an `ArrayBufferView` (`{ buffer, byteLength, byteOffset }`)
        // flowing into a concrete `TypedArray` (erased `as Float32Array`) unboxes
        // through the witness view's underlying value at runtime.
        if self.js_erased
            && let Ty::Shape(si) | Ty::Iface(si) = got.inner()
            && self.a.is_buffer_view(*si)
            && matches!(want.inner(), Ty::TypedArray(_))
            && (!got.is_opt() || want.is_opt())
        {
            if !self.type_level {
                self.viewed.borrow_mut().insert(*si);
                self.compatible(want.inner(), &Ty::Unknown);
            }
            return true;
        }
        // `T | Promise<T>` where the value or a promise of it is wanted: each
        // member is one of the two, and both are the pointer the type holds.
        if let (Ty::Sum(_), Ty::Awaitable(_)) = (got.inner(), want)
            && !got.is_opt()
            && let Some(members) = self.a.tagged_members(got)
        {
            return members.iter().all(|m| m.assignable_to(want));
        }
        // Only a layout can be the one that comes back round, so the rest
        // pays nothing for this.
        // A class too, now that one may go into a layout as a view: a class
        // whose field names the interface it implements comes back round
        // through that field. And a container into `unknown`, which asks the
        // same of each member of its element: a JSON value is a sum holding
        // an array of itself, and Hono's overflowed the stack.
        let cyclic = matches!(
            (got.inner(), want.inner()),
            (Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Dict(_) | Ty::Union(_) | Ty::Sum(_) | Ty::Fn(_), Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Union(_))
                | (Ty::Array(_) | Ty::Dict(_) | Ty::Sum(_), Ty::Unknown)
                | (Ty::Sum(_), Ty::Sum(_) | Ty::Array(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_))
                | (Ty::Array(_), Ty::Array(_))
                | (Ty::Dict(_), Ty::Dict(_))
                | (Ty::Shape(_) | Ty::Iface(_) | Ty::Fn(_), Ty::Dict(_))
        ) || matches!((got.inner(), want.inner()), (Ty::Fn(a), Ty::Fn(b)) if (a.properties.is_some() && b.properties.is_some()) || a.overloads.is_some() || b.overloads.is_some());
        if !cyclic {
            return self.compatible_inner(got, want);
        }
        let key = (got.clone(), want.clone());
        if !self.assuming.borrow_mut().insert(key.clone()) {
            return true;
        }
        let answer = self.compatible_inner(got, want);
        self.assuming.borrow_mut().remove(&key);
        answer
    }

    /// A member the target does not name, held under one that it does.
    ///
    /// `string | Buffer` into `string | Uint8Array` is the case: `tsc` takes
    /// it, node's `Buffer` being a `Uint8Array`, and this used to refuse it
    /// while accepting the same widening outside a union. What makes it sound
    /// is the slot: two members that share one are the same word in the cell,
    /// so the conversion is `SumRetag` renumbering a tag and never a move.
    /// A member whose slot differs is refused here rather than retagged into
    /// a cell that means something else.
    fn member_widens(&self, got: &Ty, want: &Ty, m: &Ty, ys: &[Ty]) -> bool {
        let (Some(f), Some(t)) = (self.a.tagged_slots(got), self.a.tagged_slots(want)) else {
            return false;
        };
        let Some((_, ms, _)) = f.iter().find(|(n, _, _)| n == m) else {
            return false;
        };
        ys.iter().any(|y| {
            (m.assignable_to(y)
                || matches!((m, y), (Ty::Fn(f), Ty::Fn(g)) if crate::ty::fn_abi_same(f, g, self.a.target) && self.compatible(m, y)))
                && t.iter().any(|(n, s, _)| n == y && s == ms)
        })
            || ys.iter().any(|y| self.member_converts(m, y) && t.iter().any(|(n, s, _)| n == y && s == ms))
    }

    /// A member that goes under another by conversion rather than by the
    /// word it is: a layout into a view of it, a subclass into a base.
    /// The builder converts each such member on its way into the cell,
    /// where a retag would have kept a pointer the target cannot read.
    pub(crate) fn member_converts(&self, m: &Ty, y: &Ty) -> bool {
        let layout = |t: &Ty| {
            matches!(t, Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_))
                || matches!(t, Ty::Indexed { object, .. } if matches!(**object, Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_)))
        };
        // A stream held at a wider chunk type is the same stream, read
        // through the view the relation registers for it.
        if let (Ty::ReadableStream(_), Ty::ReadableStream(_)) = (m, y) {
            return m != y && self.compatible(m, y);
        }
        // A function under a signature whose entry is another, a typed one
        // under `Function` above all: what goes under it is the adapter.
        if let (Ty::Fn(f), Ty::Fn(g)) = (m, y) {
            return m != y && !crate::ty::fn_abi_same(f, g, self.a.target) && self.compatible(m, y);
        }
        if matches!(m, Ty::Shape(_) | Ty::Iface(_)) && matches!(y, Ty::Dict(_)) {
            return self.compatible(m, y);
        }
        m != y
            && layout(y)
            && (layout(m) || matches!(y.inner(), Ty::Iface(_)))
            && self.compatible(m, y)
    }

    fn compatible_inner(&self, got: &Ty, want: &Ty) -> bool {
        // A question about types reads a container by what it holds, as
        // `tsc` does: `number[] extends readonly unknown[]`. A value crossing
        // into a slot is held to the slot's own word instead, in the arms
        // below, a container being one object under both names.
        if self.type_level {
            match (got, want) {
                (Ty::Array(a), Ty::Array(b)) | (Ty::Dict(a), Ty::Dict(b)) | (Ty::Set(a), Ty::Set(b)) => {
                    return self.compatible(a, b);
                }
                (Ty::Map(ak, av), Ty::Map(bk, bv)) => return self.compatible(ak, bk) && self.compatible(av, bv),
                (Ty::Class(_) | Ty::Shape(_) | Ty::Iface(_), Ty::Dict(v))
                    if matches!(**v, Ty::Any | Ty::Unknown) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        match (got, want) {
            // `undefined` is assignable to `void` and not the other way round,
            // which is TypeScript's own rule. A `Promise<void>` settles with
            // exactly that value, so `resolve(undefined)` is what tsc accepts
            // beside `resolve()`, and only the second used to compile here.
            (Ty::Undef, Ty::Void) => true,
            // A port's event is one object whatever its `data` is read as:
            // the message in it carries its own type, and `data` is read at
            // the event's by a checked read, so `MessageEvent<Point>` is a
            // `MessageEvent<any>` and a listener of either is the same entry.
            (Ty::PortEvent(_), Ty::PortEvent(_)) => true,
            // A namespace holds no state, so one of node's modules decided as
            // the program runs is any particular one: what it is read as is
            // the type, and the word is the same.
            (Ty::Module(crate::loader::Dep::AnyBuiltin), Ty::Module(_)) => true,
            // The same for the handles: what a pair says is how a message is
            // typed where it is written and read, never how it travels, so a
            // worker paired by its file's listeners is a bare `Worker`.
            (Ty::Worker(..), Ty::Worker(..))
            | (Ty::MessagePort(..), Ty::MessagePort(..))
            | (Ty::MessageChannel(..), Ty::MessageChannel(..)) => true,
            // A `File` is a `Blob` in the standard, and it is one here too:
            // the same object with two more fields, so everything that takes a
            // blob takes a file and needs no conversion to do it. Not the
            // other way round, which is what keeps `blob.name` unwritable.
            (Ty::File, Ty::Blob) => true,
            // A class over a runtime value is that value, with what the class
            // adds kept beside it, so it goes wherever the value goes and
            // needs no conversion to.
            (Ty::Class(c), _) if Infer::native_of(self.a, c)
                .is_some_and(|n| n == *want || (!matches!(want, Ty::Class(_)) && self.compatible(&n, want))) => true,
            // A member of a union is a value of it. Nothing goes the other
            // way: which member a union holds is not known until it narrows.
            // Every property of the literal has to be a value the record
            // holds. The layout is thrown away by the conversion, so what is
            // checked here is the field types and nothing about offsets.
            // Every property has to be a value the record holds. A read of a
            // record answers `V | undefined` here, `noUncheckedIndexedAccess`
            // being the default, so a property that may be absent is one it
            // holds too: `{ all: boolean | undefined }` is a
            // `Record<string, boolean>` read the way this compiler reads one.
            // A record of a narrower value type is one of the wider, which is
            // what `tsc` says and what a table of literals read as
            // `Record<string, string>` needs. Only where the two share a slot,
            // so the map the pointer names is read the same way through either
            // view; the hole this leaves is `tsc`'s own, a write through the
            // wider view storing something the narrower one would not have
            // taken, and it is a wrong string rather than a wrong layout.
            // A record of values an `unknown` has a shape for, where a record
            // of `unknown`s is declared: the same table under the wider
            // name. Its slots are still what it was made with, which is what
            // every reader through the wider name asks it from then on.
            (Ty::Dict(a), Ty::Dict(b))
                if matches!(**b, Ty::Unknown | Ty::Any)
                    && !matches!(**a, Ty::Unknown | Ty::Any)
                    && !self.type_level
                    && ((crate::ty::describable(a) && crate::rt::any_kind(a.inner(), false) != 9)
                        || (self.js_erased
                            && matches!(a.inner(), Ty::Iface(_) | Ty::Shape(_) | Ty::Class(_))
                            && self.compatible(a, &Ty::Unknown))) =>
            {
                self.a.records_widened.store(true, std::sync::atomic::Ordering::Relaxed);
                true
            }
            (Ty::Dict(a), Ty::Dict(b)) => {
                self.compatible(a, b)
                    && (self.same_slot(a, b)
                        || (self.js_erased && !matches!(**b, Ty::Unknown | Ty::Any)))
            }
            (Ty::Gen(a, a_ret, a_sent), Ty::Gen(b, b_ret, b_sent)) => {
                self.compatible(a, b)
                    && self.compatible(a_ret, b_ret)
                    && (self.compatible(b_sent, a_sent)
                        || (**a_sent == Ty::Never && matches!(**b_sent, Ty::Any | Ty::Unknown)))
            }
            (Ty::AsyncGen(a), Ty::AsyncGen(b)) => self.compatible(a, b),
            // A custom structural `AsyncIterable<T>` (with
            // `[Symbol.asyncIterator]()`) or `AsyncIterator<T>` (with `next()`
            // returning a `Promise<IteratorResult>`) where `Ty::AsyncGen` is
            // expected: the builder walks it through an async generator over
            // that protocol.
            (Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_), Ty::AsyncGen(b)) if !self.type_level => {
                if let Some(iter_ty) = self.a.async_iterator_of(got) {
                    match iter_ty.inner() {
                        Ty::AsyncGen(e) => {
                            let ok = self.compatible(e, b);
                            if ok {
                                self.value_view(&iter_ty, want);
                            }
                            ok
                        }
                        Ty::ReadableStream(chunk) => {
                            let ok = self.compatible(chunk, b);
                            if ok {
                                self.value_view(&iter_ty, want);
                            }
                            ok
                        }
                        Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) => {
                            async_iterator_step_types(self.a, &iter_ty)
                                .is_some_and(|(yielded, _)| yielded.iter().all(|v| self.compatible(v, b)))
                        }
                        _ => false,
                    }
                } else {
                    async_iterator_step_types(self.a, got)
                        .is_some_and(|(yielded, _)| yielded.iter().all(|v| self.compatible(v, b)))
                }
            }
            // An array, a `Set`, a `Map`, a string or a builtin's iterator
            // where an `Iterable<T>` or an `Iterator<T>` is declared, which is a
            // generator here: the builder wraps the value's own cursor in one
            // and `value_view` records any element widening for `unpack_tagged`.
            (Ty::Array(e) | Ty::Set(e) | Ty::Iter(e), Ty::Gen(y, r, _)) if !self.type_level => {
                self.compatible(e, y) && self.compatible(&Ty::Undef, r)
            }
            (Ty::ArrayMin(arr, _), Ty::Gen(y, r, _)) if !self.type_level => {
                matches!(arr.inner(), Ty::Array(e) if self.compatible(e, y)) && self.compatible(&Ty::Undef, r)
            }
            (Ty::OpenTuple(o), Ty::Gen(y, r, _)) if !self.type_level => {
                matches!(o.array.inner(), Ty::Array(e) if self.compatible(e, y)) && self.compatible(&Ty::Undef, r)
            }
            (Ty::Tuple(items), Ty::Gen(y, r, _)) if !self.type_level => {
                items.iter().all(|item| self.compatible(item, y)) && self.compatible(&Ty::Undef, r)
            }
            (Ty::Str, Ty::Gen(y, r, _)) if !self.type_level => {
                self.compatible(&Ty::Str, y) && self.compatible(&Ty::Undef, r)
            }
            (Ty::Map(k, v), Ty::Gen(y, r, _)) if !self.type_level => {
                let pair = Ty::tuple(vec![(**k).clone(), (**v).clone()]);
                (!matches!(y.inner(), Ty::Tuple(_)) || pair == **y)
                    && self.compatible(&pair, y)
                    && self.compatible(&Ty::Undef, r)
            }
            // A custom structural `Iterable<T>` (with `[Symbol.iterator]()`) or
            // `Iterator<T>` (with `next()` returning an `IteratorResult`) where
            // `Ty::Gen` is expected: the builder wraps it in a sync protocol
            // generator thunk that steps the iterator lazily.
            (Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_), Ty::Gen(y, r, _)) if !self.type_level => {
                let ret_ok = |rv: &Ty| **r == Ty::Void || self.compatible(rv, r);
                if let Some(iter_ty) = self.a.iterator_of(got) {
                    match iter_ty.inner() {
                        Ty::Gen(ey, er, _) => {
                            let ok = self.compatible(ey, y)
                                && (self.compatible(er, r)
                                    || (**er == Ty::Void && ret_ok(&Ty::Undef))
                                    || **r == Ty::Void);
                            if ok {
                                self.value_view(&iter_ty, want);
                            }
                            ok
                        }
                        Ty::Iter(e) => {
                            let ok = self.compatible(e, y) && ret_ok(&Ty::Undef);
                            if ok {
                                self.value_view(&iter_ty, want);
                            }
                            ok
                        }
                        Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) => {
                            iterator_step_types(self.a, &iter_ty).is_some_and(|(yielded, returned)| {
                                yielded.iter().all(|v| self.compatible(v, y))
                                    && if returned.is_empty() {
                                        ret_ok(&Ty::Undef)
                                    } else {
                                        returned.iter().all(&ret_ok)
                                    }
                            })
                        }
                        _ => false,
                    }
                } else {
                    iterator_step_types(self.a, got).is_some_and(|(yielded, returned)| {
                        yielded.iter().all(|v| self.compatible(v, y))
                            && if returned.is_empty() {
                                ret_ok(&Ty::Undef)
                            } else {
                                returned.iter().all(&ret_ok)
                            }
                    })
                }
            }
            // A `Map` or `Set` whose keys and values share identical runtime
            // storage (or empty `never` maps/sets rebuilt for the target ops),
            // including compatible structural views (`TsIface*`) whose view IDs
            // are validated at `Callee::Bound` dispatch via `aliased_views`.
            (Ty::Map(ak, av), Ty::Map(bk, bv)) => {
                if **ak == Ty::Never {
                    **av == Ty::Never || self.compatible(av, bv)
                } else {
                    self.compatible(ak, bk)
                        && self.collection_elem_compatible(ak, bk)
                        && (**av == Ty::Never
                            || (self.compatible(av, bv) && self.collection_elem_compatible(av, bv)))
                }
            }
            (Ty::Set(a), Ty::Set(b)) => {
                **a == Ty::Never || (self.compatible(a, b) && self.collection_elem_compatible(a, b))
            }
            // A stateless compiled pattern literal where a `RegExp` object is
            // expected: `build/expr.rs` materialises the `TsRegExp*`.
            (Ty::Regex, Ty::RegExp) => true,
            // A stream held at a wider chunk type is the same stream: each
            // read is a promise made with the ops its chunks were written
            // with, so the read converts from the type that wrote it, as a
            // promise held wider does.
            (Ty::ReadableStream(a), Ty::ReadableStream(b)) => self.compatible(a, b),
            // A stream is an `AsyncIterable` of its chunks, which is what
            // `for await` over one already reads it as.
            (Ty::ReadableStream(chunk), Ty::AsyncGen(step)) => self.compatible(chunk, step),
            (Ty::Tuple(a), Ty::Tuple(b)) => {
                a.required_count() >= b.required_count() && a.len() <= b.len()
                    && a.iter().zip(b.iter()).all(|(from, to)| self.compatible(from, to))
            }
            // A tuple is an array of whatever its positions hold, which is
            // what `tsc` says and what `Promise.all` answers into a
            // `Promise<number[]>`. The builder copies the positions into an
            // array where one is wanted, `tuple_array`, so the aliasing a
            // view would carry does not arise.
            (Ty::Tuple(items), Ty::Array(e)) => items.iter().all(|t| self.compatible(t, e)),
            (Ty::Tuple(items), Ty::ArrayMin(b, minimum)) => {
                items.required_count() >= *minimum && self.compatible(got, b)
            }
            (Ty::Tuple(items), Ty::OpenTuple(o)) => {
                items.required_count() >= o.min_len
                    && items.iter().enumerate().all(|(i, t)| {
                        self.compatible(t, o.head.get(i).unwrap_or(&o.rest))
                    })
            }
            (Ty::OpenTuple(a), Ty::OpenTuple(b)) => {
                a.min_len >= b.min_len
                    && self.compatible(&a.rest, &b.rest)
                    && (0..a.head.len().max(b.head.len())).all(|i| {
                        let lhs = a.head.get(i).unwrap_or(&a.rest);
                        let rhs = b.head.get(i).unwrap_or(&b.rest);
                        self.compatible(lhs, rhs)
                    })
            }
            (Ty::ArrayMin(a, am), Ty::ArrayMin(b, bm)) => am >= bm && self.compatible(a, b),
            (Ty::ArrayMin(a, am), Ty::OpenTuple(b)) => {
                *am >= b.min_len
                    && match a.inner() {
                        Ty::Array(elem) => {
                            self.compatible(elem, &b.rest)
                                && b.head.iter().all(|h| self.compatible(elem, h))
                        }
                        _ => false,
                    }
            }
            (Ty::ArrayMin(..) | Ty::OpenTuple(_), Ty::Awaitable(w)) => self.compatible(got, w),
            (Ty::ArrayMin(a, _), w)
                if !matches!(w, Ty::ArrayMin(..) | Ty::OpenTuple(_) | Ty::Opt(..) | Ty::Awaitable(_) | Ty::Sum(_)) =>
            {
                self.compatible(a, w)
            }
            (Ty::OpenTuple(a), Ty::ArrayMin(b, bm)) => {
                a.min_len >= *bm && self.compatible(&a.array, b)
            }
            (Ty::OpenTuple(a), w)
                if !matches!(w, Ty::OpenTuple(_) | Ty::ArrayMin(..) | Ty::Opt(..) | Ty::Awaitable(_) | Ty::Sum(_)) =>
            {
                self.compatible(&a.array, w)
            }
            // Into an `unknown` the same way, as an array of unknowns: an
            // array has a tag of its own there, and a tuple under the described
            // tag answered `Array.isArray` false where node answers true.
            (Ty::Tuple(items), Ty::Unknown) => items.iter().all(|t| self.compatible(t, &Ty::Unknown)),
            (Ty::Shape(i) | Ty::Iface(i), Ty::Dict(v)) => {
                let want = (**v).clone().opt();
                self.a.shapes[*i as usize]
                    .fields
                    .clone()
                    .iter()
                    .all(|f| self.compatible(&f.ty, &want))
            }
            (Ty::Fn(sig), Ty::Dict(v)) if matches!(**v, Ty::Unknown | Ty::Any) => {
                sig.properties.is_some_and(|i| {
                    let want = (**v).clone().opt();
                    self.a.shapes[i as usize]
                        .fields
                        .iter()
                        .all(|f| self.compatible(&f.ty, &want))
                })
            }
            (Ty::Shape(i) | Ty::Iface(i), Ty::Union(u)) => {
                let is_iface = matches!(got, Ty::Iface(_));
                let info = &self.a.unions[*u as usize];
                let tag = info.tag.clone();
                let numeric = info.numeric;
                let members = info.members.clone();
                if members.iter().any(|(lit, o)| match o {
                    FieldOwner::Shape(b) if b == i => {
                        if !is_iface {
                            return true;
                        }
                        if !self.no_views && self.can_demote_union_shape(*b) {
                            self.viewed.borrow_mut().insert(*b);
                            return true;
                        }
                        false
                    }
                    // A layout narrowed out of another union with the same
                    // discriminant (or a standalone layout whose discriminant
                    // field holds that literal) that widens by prefix into
                    // this arm, or satisfies it through a demotable witness
                    // view: `Analysis::union_arms` recovers its discriminant
                    // from that union or `Analysis::shape_tags` and dispatches
                    // its layout id cleanly.
                    FieldOwner::Shape(b) => {
                        let layout = FieldOwner::Shape(*i);
                        let says = self
                            .a
                            .unions
                            .iter()
                            .filter(|other| other.tag == tag && other.numeric == numeric)
                            .find_map(|other| {
                                other.members.iter().find(|(_, mo)| *mo == layout).map(|(l, _)| l.as_str())
                            });
                        let matched = match says {
                            Some(l) => l == lit.as_str(),
                            None => self
                                .a
                                .shapes
                                .get(*i as usize)
                                .and_then(|sh| sh.field(&tag))
                                .and_then(|(_, f)| crate::infer::tag_literal_matching(&f.ty, numeric))
                                .as_deref()
                                == Some(lit.as_str())
                                || self
                                    .a
                                    .shape_tags
                                    .get(&(*i, tag.clone()))
                                    .is_some_and(|l| {
                                        l == lit
                                            && self
                                                .a
                                                .shapes
                                                .get(*i as usize)
                                                .and_then(|sh| sh.field(&tag))
                                                .is_some_and(|(_, f)| numeric == matches!(f.ty, Ty::Num | Ty::NumSet(_)))
                                    }),
                        };
                        if !matched {
                            return false;
                        }
                        if self.widens(*i, *b) {
                            if !is_iface {
                                return true;
                            }
                            if !self.no_views && self.can_demote_union_shape(*b) {
                                self.viewed.borrow_mut().insert(*b);
                                return true;
                            }
                            return false;
                        }
                        if self.views(got, *b, false) {
                            if !self.type_level {
                                let _ = self.compatible(got, &Ty::Unknown);
                            }
                            return true;
                        }
                        false
                    }
                    _ => false,
                }) {
                    return true;
                }
                // Discriminated-union distribution: a shape whose discriminant
                // field is a `StrSet` subset of `u`'s tags satisfies `u` when
                // every tag's corresponding arm shape is satisfied by `sh`.
                if !is_iface
                    && !numeric
                    && let Some(sh) = self.a.shapes.get(*i as usize).cloned()
                    && let Some((_, disc)) = sh.field(&tag)
                    && !disc.ty.is_opt()
                    && let Ty::StrSet(tags) = disc.ty.inner()
                    && !tags.is_empty()
                {
                    return tags.iter().all(|t| {
                        let Some((_, FieldOwner::Shape(arm_shape))) =
                            members.iter().find(|(lit, _)| lit == t)
                        else {
                            return false;
                        };
                        let Some(arm) = self.a.shapes.get(*arm_shape as usize).cloned() else {
                            return false;
                        };
                        if !self.branded(*i, *arm_shape) {
                            return false;
                        }
                        arm.fields.iter().all(|wf| {
                            if wf.name == tag {
                                return true;
                            }
                            match sh.field(&wf.name) {
                                Some((_, gf)) => {
                                    self.compatible(&gf.ty, &wf.ty)
                                        || (matches!(gf.ty, Ty::Unknown | Ty::Any)
                                            && self.asserted(&Ty::Unknown, &wf.ty).is_some())
                                }
                                None => wf.optional || wf.ty.is_opt(),
                            }
                        })
                    });
                }
                false
            }
            // A class is a member the same way a shape is, which is what
            // `type AST = Declaration | Null | ...` needs of every arm.
            // A class that satisfies a shape arm of a demotable union marks
            // that shape viewed so the union demotes to a tagged `Sum` carrying
            // `Iface(b)` for it.
            (Ty::Class(c), Ty::Union(u)) => {
                let info = &self.a.unions[*u as usize];
                if let Some(matched) = info.members.iter().find_map(|(_, o)| match o {
                    FieldOwner::Class(d) if d == c || (self.js_erased && self.a.descends(d, c)) => {
                        Some(None)
                    }
                    FieldOwner::Class(d) if self.class_twins_into(c, d, &mut Seen::default()) => {
                        Some(Some(d.clone()))
                    }
                    _ => None,
                }) {
                    if let Some(d) = matched
                        && !self.type_level
                    {
                        self.a
                            .class_widened
                            .write()
                            .unwrap()
                            .entry(d)
                            .or_default()
                            .insert(c.clone());
                    }
                    return true;
                }
                let tag_field = info.tag.clone();
                let numeric = info.numeric;
                let class_tag = self
                    .a
                    .data_member(got, &tag_field)
                    .and_then(|t| crate::infer::tag_literal_matching(&t, numeric));
                let members = info.members.clone();
                members.iter().any(|(lit, o)| match o {
                    FieldOwner::Shape(b) => {
                        class_tag.as_deref().is_none_or(|t| t == lit.as_str())
                            && self.views(got, *b, false)
                    }
                    _ => false,
                })
            }
            // Every member of one sum has to be a member of the other, and
            // then the value needs no work at all: the tag in its cell is the
            // member's own and means the same thing in both.
            (Ty::Sum(_) | Ty::Unknown, Ty::Sum(_) | Ty::Unknown) => {
                if matches!((got.inner(), want.inner()), (Ty::Sum(_), Ty::Sum(_)))
                    && got.nullish().is_none_or(|gn| want.nullish().is_some_and(|wn| wn.covers(gn)))
                    && self.same_slot(got.inner(), want.inner())
                {
                    return true;
                }
                match (self.a.tagged_members(got), self.a.tagged_members(want)) {
                    (Some(xs), Some(ys)) => {
                        let shape_tagged = crate::ty::shape_tagged(want, &ys);
                        let is_object = ys == crate::ty::object_members();
                        let array_unk = Ty::Array(Arc::new(Ty::Unknown));
                        xs.iter().all(|m| {
                            // `bigint` and `symbol` are primitives, never `object`.
                            if is_object && matches!(m, Ty::BigInt | Ty::Symbol | Ty::UniqueSym(_)) {
                                return false;
                            }
                            ys.contains(m)
                                // `object` names the described box whether or not
                                // anything was put in one; an `unknown` has the
                                // tag only where something was, and where nothing
                                // was no value carries it.
                                || (*m == Ty::Described && *want == Ty::Unknown && self.a.described.is_empty())
                                || (*m == Ty::Undef && *want == Ty::Unknown)
                                || (shape_tagged
                                    && crate::ty::unknown_member_for(m)
                                        .is_some_and(|u| u != Ty::Described && ys.contains(&u))
                                    && self.compatible(m, &Ty::Unknown))
                                // Non-recursive arrays that widen by copy (`RegExp[]`,
                                // `Tuple[]`, `never[]`, `Iface[]`), tuples, `ArrayMin`,
                                // and `OpenTuple` widen into `Array(Unknown)` in any
                                // shape-tagged target (`unknown`, `object`, `{}`).
                                || (shape_tagged
                                    && ys.contains(&array_unk)
                                    && match m {
                                        Ty::Array(e) => {
                                            crate::ty::widens_by_copy(e)
                                                || matches!(e.inner(), Ty::Never | Ty::Fn(_))
                                        }
                                        Ty::Tuple(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_) => true,
                                        _ => false,
                                    }
                                    && self.compatible(m, &Ty::Unknown))
                                // A layout or boxable object under a union's own
                                // tag goes into `unknown`, `object`, or `{}` as a
                                // described box.
                                || (shape_tagged
                                    && *m != Ty::Described
                                    && crate::ty::unknown_member_for(m) == Some(Ty::Described)
                                    && (ys.contains(&Ty::Described) || *want == Ty::Unknown)
                                    && self.compatible(m, want))
                                || self.member_widens(got, want, m, &ys)
                        })
                    }
                    _ => false,
                }
            }
            // An optional goes into an optional whose absence covers it and
            // whose inner type accepts what it holds. `boolean | undefined`
            // into `string | boolean | undefined` is the member widening with
            // the same absence either side, and the absence travels as the
            // null pointer in both.
            (Ty::Opt(gi, gn), Ty::Opt(wi, wn))
                if (!gn.null || wn.null) && (!gn.undef || wn.undef) =>
            {
                self.compatible(gi, wi)
            }
            // An `unknown` holds an array under one tag and a record under
            // another whatever their elements are: the tag says which of the
            // two shapes it is and nothing about what is inside, and the
            // container carries the word that says what its slots mean. So
            // widening one moves nothing, which is what makes a
            // `string | number | boolean | string[]` into an `unknown` a
            // change of tag rather than a walk.
            //
            // A container whose elements have no such word is refused here.
            // Reading one back would have to guess, and the alternative to a
            // divergence is stopping.
            // An object the compiler laid out is told by the id a described
            // box carries, so its type is described here as it is where one
            // object goes in: the array's operations then carry the id.
            (Ty::Array(e), Ty::Unknown) if **e == Ty::Never => true,
            (Ty::Array(e), Ty::Unknown) if crate::ty::widens_by_copy(e) || matches!(e.inner(), Ty::Fn(_)) => {
                if matches!(e.inner(), Ty::Sum(_)) {
                    self.a.tagged_members(e.inner()).is_some_and(|members| members.iter().all(|m| self.compatible(m, &Ty::Unknown)))
                } else {
                    self.compatible(e, &Ty::Unknown)
                }
            }
            (Ty::Array(e), Ty::Unknown) => crate::ty::describable(e) && self.describes_slots(e),
            (Ty::Dict(e), Ty::Unknown) => self.compatible(e, &Ty::Unknown),
            // Everything else the allocator hands out crosses as a described
            // box: sixteen bytes holding the type's compile-time id and the
            // value. The value itself goes in, so `caught === thrown` is the
            // comparison it looks like, and the id is what `typeof` and
            // `instanceof` read back out.
            (g, Ty::Unknown) if crate::ty::boxable(g) => {
                self.boxed.borrow_mut().insert(g.clone());
                match g {
                    Ty::Map(key, value) => {
                        self.compatible(key, &Ty::Unknown);
                        self.compatible(value, &Ty::Unknown);
                    }
                    Ty::Set(key) => { self.compatible(key, &Ty::Unknown); }
                    Ty::Gen(elem, ..) | Ty::Iter(elem) => { self.compatible(elem, &Ty::Unknown); }
                    Ty::Tuple(items) => {
                        for elem in items.iter() { self.compatible(elem, &Ty::Unknown); }
                    }
                    // A boxed promise is awaited as a promise of `unknown`,
                    // which reads what it settles with by the type that
                    // wrote it: this one's has to be among those it asks.
                    Ty::Promise(settles)
                        if !matches!(**settles, Ty::Unknown | Ty::Any | Ty::Never) && self.compatible(settles, &Ty::Unknown) =>
                    {
                        self.a.value_views.write().unwrap().insert((ValueProducer::Promise, (**settles).clone(), Ty::Unknown));
                    }
                    // A boxed constructor returns an instance boxed into `unknown`
                    // when invoked through `FnTy::any_ctor()`.
                    Ty::Fn(f) if f.construct => {
                        let _ = self.compatible(&f.ret, &Ty::Unknown);
                    }
                    _ => {}
                }
                true
            }
            // The same box named as a member, which is what `object` is: a sum
            // of `unknown`'s non-primitive tags, so the arm above is reached
            // through `tagged_members` rather than by the type being `unknown`
            // itself. Without this a class, a `Date` and an object literal are
            // each refused as an `object`, which is most of what it admits.
            (g, Ty::Described) if crate::ty::boxable(g) => {
                self.boxed.borrow_mut().insert(g.clone());
                if let Ty::Fn(f) = g
                    && f.construct
                    && crate::ty::boxable(&f.ret)
                {
                    self.boxed.borrow_mut().insert(f.ret.clone());
                }
                true
            }
            // A member of a tagged type is a value of it, and so is `undefined`
            // for an `unknown`, whose absent case is the null pointer. Nothing
            // goes the other way: which member is in the cell is not known
            // until it narrows.
            (Ty::Undef | Ty::Null, Ty::Unknown) => true,
            // A value that may be absent is one an `unknown` admits: absent is
            // the null pointer there too, and what is present has to fit.
            (Ty::Opt(inner, _), Ty::Unknown) => self.compatible(inner, want),
            // An option into a union that names both halves of it. `number |
            // null` is not a `Sum` here, being a double with a spare NaN, so
            // it reached the arm below and was asked to be one member: it is
            // two, and neither test passed. What has to hold is that each of
            // them is a member, which is the same rule a `Sum` into a wider
            // `Sum` follows one arm up. `unknown` is not here because the arm
            // above already takes it, that one being the closed set of shapes
            // rather than a union a program wrote.
            (Ty::Opt(gi, gn), Ty::Sum(_)) => match self.a.tagged_members(want) {
                Some(ms) => {
                    let has = |t: &Ty| ms.iter().any(|m| m == t);
                    (!gn.null || has(&Ty::Null))
                        && (!gn.undef || has(&Ty::Undef))
                        && (ms.iter().any(|m| self.compatible(gi, m)) || self.compatible(gi, want))
                }
                None => false,
            },
            // One discriminated union into another told apart by the same
            // field: each member goes to the one its literal names there, as
            // itself, by the prefix rule (`{ k: "a"; v: "x" }` into
            // `{ k: "a"; v: string }`), or through a witness view when a field
            // widens representation (in which case the target union demotes to
            // a tagged `Sum` carrying that view in `apply_views`).
            (Ty::Union(u), Ty::Union(v)) if u != v => {
                let (from, to) = (&self.a.unions[*u as usize], &self.a.unions[*v as usize]);
                if from.tag != to.tag || from.numeric != to.numeric {
                    return false;
                }
                let mut view_pairs: Vec<(u32, u32)> = Vec::new();
                let mut class_views: Vec<(String, u32)> = Vec::new();
                let ok = from.members.iter().all(|(lit, member)| match (member, to.member_of(lit)) {
                    (_, Some(target)) if *member == target => true,
                    (FieldOwner::Class(c), Some(FieldOwner::Shape(b))) => {
                        if self.no_views {
                            return false;
                        }
                        if self.a.union_shapes.contains(&b) && !self.can_demote_union_shape(b) {
                            return false;
                        }
                        let Some(sh) = self.a.shapes.get(b as usize) else {
                            return false;
                        };
                        if sh.fields.is_empty()
                            || sh.null_proto
                            || !sh.brands.is_empty()
                            || sh.name.as_deref().is_some_and(|name| name.starts_with("@rec "))
                        {
                            return false;
                        }
                        if self.satisfies_with(&Ty::Class(c.clone()), b, false) {
                            class_views.push((c.clone(), b));
                            true
                        } else {
                            false
                        }
                    }
                    (FieldOwner::Shape(a), Some(FieldOwner::Shape(b))) => {
                        if self.widens(*a, b) {
                            return true;
                        }
                        if self.no_views {
                            return false;
                        }
                        if self.a.union_shapes.contains(&b) && !self.can_demote_union_shape(b) {
                            return false;
                        }
                        let Some(sh) = self.a.shapes.get(b as usize) else {
                            return false;
                        };
                        if sh.fields.is_empty()
                            || sh.null_proto
                            || (!sh.brands.is_empty() && !self.branded(*a, b))
                            || sh.name.as_deref().is_some_and(|name| name.starts_with("@rec "))
                        {
                            return false;
                        }
                        if self.satisfies_with(&Ty::Shape(*a), b, false) {
                            view_pairs.push((*a, b));
                            true
                        } else {
                            false
                        }
                    }
                    _ => false,
                });
                if ok && (!view_pairs.is_empty() || !class_views.is_empty()) && !self.type_level {
                    for (a, b) in view_pairs {
                        self.viewed.borrow_mut().insert(b);
                        self.a.view_sources.write().unwrap().insert((a, b));
                        let _ = self.compatible(&Ty::Shape(a), &Ty::Unknown);
                    }
                    for (c, b) in class_views {
                        self.viewed.borrow_mut().insert(b);
                        self.a.view_classes.write().unwrap().insert((c.clone(), b));
                        let _ = self.compatible(&Ty::Class(c), &Ty::Unknown);
                    }
                }
                ok
            }
            // A discriminated union into something that is not one: every
            // member has to go, each on its own terms, and the builder
            // converts whichever one the tag says is there.
            (Ty::Union(u), w) if !matches!(w, Ty::Union(_)) => {
                let members: Vec<Ty> =
                    self.a.unions[*u as usize].members.iter().map(|(_, o)| self.a.member_ty(o)).collect();
                !members.is_empty() && members.iter().all(|m| self.compatible(m, w))
            }
            // A sum of objects into one layout, class, or discriminated union:
            // every member goes, each on its own terms, as a discriminated
            // union's do. An `instanceof` test over two subclasses narrows to
            // the sum of them, and the base is what both are.
            (Ty::Sum(_), Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Union(_)) => self.a.tagged_members(got).is_some_and(|ms| {
                !ms.is_empty() && ms.iter().all(|m| self.compatible(m, want))
            }),
            // And a sum of things that are walked, into an `AsyncIterable` or
            // `Iterable`: a generator as it is and a stream or collection as
            // the walk over it.
            (Ty::Sum(_), Ty::AsyncGen(_) | Ty::Gen(..)) => self.a.tagged_members(got).is_some_and(|ms| {
                !ms.is_empty() && ms.iter().all(|m| self.compatible(m, want))
            }),
            // A sum of array-like values (e.g. `never[] | [T, ...T[]]` into
            // `T[]`): every member has to fit the target sequence type.
            (Ty::Sum(_), Ty::Array(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_)) => {
                self.a.tagged_members(got).is_some_and(|ms| {
                    !ms.is_empty() && ms.iter().all(|m| self.compatible(m, want))
                })
            }
            (g, Ty::Sum(_) | Ty::Unknown) => match self.a.tagged_members(want) {
                // A sum carrying the described box, `object`, tags a record
                // or an array by its shape as `unknown` does, whatever its
                // slots hold: the container carries that word.
                // A `bigint` and a `symbol` are primitives, and `object` is
                // what is not one. `unknown` boxes either, and so does `{}`,
                // which names every value there is.
                Some(ms) if ms == crate::ty::object_members() && matches!(g, Ty::BigInt | Ty::Symbol | Ty::UniqueSym(_)) => {
                    false
                }
                Some(ms) => {
                    // The described box is where a value the compiler laid
                    // out goes, whatever else among the members would take
                    // it, and going in is what records its type as one the
                    // program boxes: the tag the builder writes is that
                    // member's, and an `unknown` has the member only where
                    // something was recorded.
                    (ms.contains(&Ty::Described) && self.compatible(g, &Ty::Described))
                        || ms.iter().any(|m| !crate::ty::drops_settled(g, m) && self.compatible(g, m))
                        || ms.iter().any(|m| self.compatible(g, m))
                        || (crate::ty::shape_tagged(want, &ms)
                            && crate::ty::unknown_member_for(g).is_some_and(|u| ms.contains(&u))
                            && self.compatible(g, &Ty::Unknown))
                }
                None => false,
            },
            // A value with the methods a structural type names is one of it.
            // The layout is not the value's, so what crosses is a witness: an
            // object of the wanted layout whose fields are those methods bound
            // to the value. `process.stdout` reaching an
            // `interface OutputSink { write(chunk: string): void }` is the
            // shape of it, and the cost is one object and one closure per
            // method at the coercion rather than two words on every value.
            //
            // A layout of data members is not this: it stays what it is, and
            // an options bag pays nothing.
            // A value that may be absent is not one: the witness has to be
            // made from something, and `View | undefined` into a `View` was
            // accepted and then called through the null pointer.
            (g, Ty::Iface(i)) if !matches!(g, Ty::Undef | Ty::Null | Ty::Never | Ty::Described) && g.nullish().is_none() => {
                let ok = self.same_iface(g, *i)
                    || self.satisfies(g, *i)
                    || (self.js_erased
                        && match g.inner() {
                            Ty::Shape(a) | Ty::Iface(a) => self.js_iface_downcast(*a, *i),
                            Ty::Class(c) => self.js_class_to_iface_downcast(c, *i),
                            _ => false,
                        });
                if ok && !self.type_level {
                    match g.inner() {
                        Ty::Shape(a) | Ty::Iface(a) if *a != *i => {
                            self.a.view_sources.write().unwrap().insert((*a, *i));
                        }
                        Ty::Class(c) => {
                            self.a.view_classes.write().unwrap().insert((c.clone(), *i));
                        }
                        _ => {}
                    }
                }
                ok
            }
            // A layout that begins with another layout is one of them, the
            // way a subclass is its base: the fields it shares are at the
            // offsets the narrower type reads, so the pointer needs no work
            // and the value keeps its identity.
            //
            // Everything else structural is refused. A shape here is a fixed
            // set of offsets rather than a set of names, so a type whose
            // fields are the same in a different order is a different layout,
            // and answering it would mean copying the object and losing the
            // identity a caller can observe.
            //
            // And a brand the target carries has to be met: a layout without
            // one is `tsc`'s `provides no match for the signature`, which is
            // the whole of what a brand is for.
            (Ty::Shape(a), Ty::Shape(b)) => {
                self.widens(*a, *b)
                    || self.views(got, *b, false)
                    || (self.js_erased && self.js_iface_downcast(*a, *b))
            }
            // A runtime record is a layout carrying its own name, so that two
            // records with one field list and different enumeration orders
            // stay two types. An array of one is still the same bytes as an
            // array of the structural type with those fields, and an array is
            // invariant, so `cpus()` would not go into a
            // `{ model: string, speed: number, ... }[]` without this. A brand
            // on the target is the one thing a layout may not walk into.
            (Ty::Array(a), Ty::Array(b)) => match (a.inner(), b.inner()) {
                (Ty::Shape(x), Ty::Shape(y))
                    if a.is_opt() == b.is_opt()
                        && self.a.shapes[*y as usize].brands.is_empty()
                        && self.same_layout(*x, *y, &mut Seen::default()) =>
                {
                    true
                }
                // An array of a subclass where an array of its base is wanted,
                // which `tsc` takes because arrays are covariant there. The
                // array crosses as itself: a subclass instance is its base's
                // pointer, and reads through the wider view are sound. A store
                // through it is not, a base instance in an array made for the
                // subclass being read later at the subclass's offsets, so the
                // crossing is recorded and those stores are checked.
                (Ty::Class(x), Ty::Class(y))
                    if !a.is_opt() && !b.is_opt() && x != y && self.a.descends(x, y) =>
                {
                    self.a.covariant.write().unwrap().insert((y.clone(), x.clone()));
                    true
                }
                // `any` is `unknown`'s boxed cell under looser checking, so an
                // array of one is the same bytes as an array of the other.
                // Read as written: `inner` already answers `unknown` for both.
                _ if matches!((&**a, &**b), (Ty::Any, Ty::Unknown) | (Ty::Unknown, Ty::Any)) => {
                    !strict_any() || **b == Ty::Any
                }
                // An empty `never[]` converts into any `T[]` via
                // `array_convert` in `build/expr.rs`, allocating an empty array
                // with `T`'s element ops.
                _ if **a == Ty::Never => true,
                // Arrays with compatible element types cross zero-copy when
                // they share representation (or when widening describable
                // elements to `unknown[]` via `arrays_widened`), and convert
                // element-by-element via `array_convert` otherwise.
                _ if self.compatible(a, b) => true,
                // In JS units, `unknown[]` narrowed element-wise converts via
                // `array_convert` with checked narrowing per element.
                _ if self.js_erased && **a == Ty::Unknown && self.compatible(b, &Ty::Unknown) => true,
                _ => false,
            },
            // A class or a witness into a layout of data members: never a
            // prefix, a class keeping its methods in a table and a witness
            // its value behind one, so a view is the one way in.
            // A record is the same: its keys are what the layout's members
            // read, and only a layout whose properties are all optional can
            // be one, since a record says nothing of which keys it holds.
            (Ty::Module(_), Ty::Shape(b)) => self.views(got, *b, false),
            (Ty::Class(c), Ty::Shape(b)) => {
                self.views(got, *b, false)
                    || (self.js_erased && self.js_class_to_iface_downcast(c, *b))
            }
            (Ty::Iface(a), Ty::Shape(b)) => {
                self.views(got, *b, false) || (self.js_erased && self.js_iface_downcast(*a, *b))
            }
            // In JS units, an interface/shape view can be dynamically downcast
            // to a class that implements it via witness erasure (`ts_iface_value`).
            (Ty::Iface(a) | Ty::Shape(a), Ty::Class(_))
                if self.js_erased
                    && !self.no_views
                    && !self.a.union_shapes.contains(a)
                    && self.satisfies_view(want, *a) =>
            {
                self.viewed.borrow_mut().insert(*a);
                let _ = self.compatible(got, &Ty::Unknown);
                let _ = self.compatible(want, &Ty::Unknown);
                true
            }
            // A typed array flowing into `unknown[]` / `any[]` (e.g.
            // `ArrayLike<unknown>` receiving a `Uint8Array`): `build/expr.rs`
            // copies each element into a boxed `unknown[]`.
            (Ty::TypedArray(prim), Ty::Array(e)) if matches!(e.inner(), Ty::Unknown | Ty::Any) => {
                if !self.type_level && prim.is_big() {
                    let _ = self.compatible(&Ty::BigInt, &Ty::Unknown);
                }
                true
            }
            // In JS units, a TypedArray flowing into a numeric tuple
            // (e.g. `Float32Array` -> `[number, number]`) reads elements 0..len.
            (Ty::TypedArray(_), Ty::Tuple(items))
                if self.js_erased && items.iter().all(|t| t.is_num()) =>
            {
                true
            }
            (Ty::Dict(_), Ty::Shape(b))
                if self.a.shapes[*b as usize]
                    .fields
                    .iter()
                    .all(|f| (f.optional || self.js_erased) && !matches!(f.ty.inner(), Ty::Fn(_))) =>
            {
                self.views(got, *b, false)
            }
            // A class itself (or any callable with attached properties) where a
            // layout of its statics/properties is wanted: a constructor is a
            // function and keeps them nowhere a layout reads, so it goes in as
            // a view too, each member answered by the static or attached
            // property of that name.
            (Ty::Fn(f), Ty::Shape(b))
                if crate::infer::class_constructed(f).is_some() || f.properties.is_some() =>
            {
                self.views(got, *b, false)
                    || (self.js_erased
                        && !self.no_views
                        && !self.a.union_shapes.contains(b)
                        && self.a.shapes.get(*b as usize).is_some_and(|sh| {
                            sh.fields.len() == 1 && sh.fields[0].name == "prototype"
                        })
                        && {
                            self.viewed.borrow_mut().insert(*b);
                            true
                        })
            }
            // One generic class at two sets of arguments that lay out the
            // same: `Context<E, string, {}>` where a `Context<E, string, I>`
            // is declared. Each is a class of its own, and the object of one
            // is read as the other where every field is the same word.
            (Ty::Class(a), Ty::Class(b)) => {
                if self.class_twins(a, b, &mut Seen::default()) {
                    true
                } else if self.class_twins_into(a, b, &mut Seen::default()) {
                    if a != b && !self.type_level {
                        self.a
                            .class_widened
                            .write()
                            .unwrap()
                            .entry(b.clone())
                            .or_default()
                            .insert(a.clone());
                    }
                    true
                } else {
                    self.js_erased
                        && (self.a.descends(b, a) || self.js_structural_class_compat(a, b))
                }
            }
            // A value the runtime lays out where a layout is wanted, a string
            // or an array into a `{ length: number }`: it has the members the
            // table declares for it and no offsets, so a view is the way in
            // for it too.
            (g, Ty::Shape(b)) if g.is_ptr() && crate::api::surface_of(&g.widen_lits()).is_some() => self.views(got, *b, false),
            (g, Ty::Opt(w, _)) => self.compatible(g, w),
            // `never` is the bottom type: nothing ever produces a value of it,
            // so it stands in wherever a value is wanted. `Promise.reject`
            // hands back a `Promise<never>`, and that has to sit in an array
            // of `Promise<number>` the way TypeScript lets it.
            (Ty::Promise(a), Ty::Promise(b)) if **a == Ty::Never || **b == Ty::Never => true,
            (Ty::Promise(a), Ty::Promise(b)) => self.compatible(a, b),
            (Ty::Module(crate::loader::Dep::Builtin(name)), Ty::Fn(b)) if b.construct => {
                let Some(inst) = crate::ty::builtin_ctor_instance(name) else {
                    return false;
                };
                if !self.compatible(&inst, &b.ret) {
                    return false;
                }
                if let Some(want) = b.properties {
                    return self.a.shapes[want as usize].fields.iter().all(|field| {
                        field.optional
                            || field.ty.is_opt()
                            || field.ty == Ty::Unknown
                            || (field.name == "prototype" && self.compatible(&inst, &field.ty))
                            || crate::api::find(name, &field.name).is_some()
                            || crate::api::property(name, &field.name).is_some()
                    });
                }
                true
            }
            (Ty::Fn(a), Ty::Fn(b)) => {
                if !a.invocation_assignable_to(b) {
                    return false;
                }
                if let Some(want) = b.properties
                    && !(self.js_erased && a.properties.is_none())
                {
                    let source = a.properties.map(|got| &self.a.shapes[got as usize]);
                    // The member shape describes names, not offsets into the
                    // closure. A view may omit or reorder source properties.
                    // A member the source has not got reads as `undefined`,
                    // which an optional member and an `unknown` one admit:
                    // `~lambda.in: unknown` is what Effect's `Lambda` marks a
                    // closure with, and no closure carries it.
                    // A class's statics live on the class rather than in the
                    // closure's property bag. Where the wanted type is itself a
                    // class's constructor, a property is read as that class's
                    // static directly. Where the wanted type is a construct or
                    // function type with properties (e.g.
                    // `(new (...args: any[]) => any) & { identifier: string }`),
                    // `build/expr.rs` attaches each static onto the closure's
                    // property bag via `ts_function_property_set`, so the static
                    // must both fit the property type and be boxable into
                    // `unknown`.
                    let statics_read = crate::infer::class_constructed(b).is_some();
                    let a_is_class = crate::infer::class_constructed(a).is_some();
                    if !self.a.shapes[want as usize].fields.iter().all(|field| {
                        // A getter defined on the source answers the member
                        // where it is read, so what it answers is what has to
                        // fit.
                        if let Some((_, getter)) = source.and_then(|shape| shape.accessor(true, &field.name)) {
                            return self.compatible(&getter.ret, &field.ty);
                        }
                        match source.and_then(|shape| shape.field(&field.name)) {
                            Some((_, found)) => self.compatible(&found.ty, &field.ty),
                            None if a.construct
                                && field.name == "prototype"
                                && self.compatible(&a.ret, &field.ty) =>
                            {
                                true
                            }
                            None if a.construct
                                && matches!(
                                    a.ret.inner(),
                                    Ty::Class(class)
                                        if crate::api::find(class, &field.name).is_some()
                                            || crate::api::property(class, &field.name).is_some()
                                ) =>
                            {
                                true
                            }
                            None if statics_read => match static_type(self.a, a, &field.name) {
                                Some(t) => self.compatible(&t, &field.ty),
                                None => field.ty.is_opt(),
                            },
                            None if a_is_class => match static_type(self.a, a, &field.name) {
                                Some(t) => self.compatible(&t, &field.ty) && self.compatible(&t, &Ty::Unknown),
                                None if static_named(self.a, a, &field.name) => false,
                                None => field.ty.is_opt() || field.ty == Ty::Unknown,
                            },
                            None => field.ty.is_opt() || field.ty == Ty::Unknown,
                        }
                    }) {
                        return false;
                    }
                }
                // The source's *required* parameters, not all of them: one
                // with more than the target has is assignable where the extra
                // ones are optional, which is TypeScript's own rule.
                // `Promise<void>`'s `resolve` is exactly that shape, and
                // `new Promise<void>((done) => setTimeout(done, 5))` is the
                // call that showed it: `done` takes an optional value and the
                // position wants a `() => void`.
                // A rest has no upper arity, so a callback of any width fits
                // one: `(a, b) => ...` in a `(...args: T[]) => R` slot is a
                // call node makes and `fn_adapter` is what reads the two
                // arguments back out of the packed array.
                // A union-of-tuples rest parameter (`...args: [A] | [B, C]`)
                // cannot be adapted across differing signatures by `fn_adapter`.
                let sum_rest_tuples = |f: &crate::ty::FnTy| -> Option<Vec<crate::ty::TupleTy>> {
                    let rest = f.arguments().rest_type()?;
                    if !matches!(rest.inner(), Ty::Sum(_)) {
                        return None;
                    }
                    let members = self.a.tagged_members(rest.inner())?;
                    if members.is_empty() {
                        return None;
                    }
                    members
                        .into_iter()
                        .map(|m| match m {
                            Ty::Tuple(parts) => Some(parts),
                            _ => None,
                        })
                        .collect()
                };
                let sum_rest = |f: &crate::ty::FnTy| {
                    matches!(f.arguments().rest_type().map(Ty::inner), Some(Ty::Sum(_)))
                };
                let a_sum = sum_rest(a);
                let b_sum = sum_rest(b);
                let ret_ok = b.ret == Ty::Void
                    || (b.ret == Ty::Bool && self.truthy_bool_ret(&a.ret))
                    // A slot no call can reach, one of whose parameters is
                    // `never`, has no answer to hold a function to: Hono's
                    // `get` at an `E` whose variables have no key.
                    || (0..b.positional_count()).any(|i| b.argument_type(i).is_some_and(|t| t == Ty::Never))
                    // A function that answers nothing where the position
                    // admits `undefined`, `boolean | void` being held as
                    // `boolean | undefined`: the call answers `undefined`
                    // through the adapter, which is what it answers.
                    || (a.ret == Ty::Void && b.ret.nullish().is_some_and(|n| n.undef))
                    // A promise of nothing is only awaited, so a promise
                    // of anything is one: a call through `Function` hands
                    // `() => dispatch(i + 1)` to a `Next`. The promise
                    // carries its own value's counting either way.
                    || matches!((&a.ret, &b.ret), (Ty::Promise(_), Ty::Promise(v)) if **v == Ty::Void)
                    || self.compatible(&a.ret, &b.ret);
                let direct_ok = if a_sum || b_sum {
                    let a_tuples = if a_sum { sum_rest_tuples(a) } else { None };
                    let b_tuples = if b_sum { sum_rest_tuples(b) } else { None };
                    if (a_sum && a_tuples.is_none()) || (b_sum && b_tuples.is_none()) {
                        false
                    } else if a.rest
                        && b.rest
                        && a.arguments().fixed_count() == b.arguments().fixed_count()
                        && a.arguments().rest_type() == b.arguments().rest_type()
                    {
                        (0..a.arguments().fixed_count()).all(|i| match (a.argument_type(i), b.argument_type(i)) {
                            (Some(x), Some(y)) => {
                                let ok = self.compatible(&y, &x) || self.compatible(&x, &y);
                                if ok {
                                    self.value_view(&y, &x);
                                }
                                ok
                            }
                            _ => true,
                        }) && ret_ok
                    } else {
                        let a_fixed = a.arguments().fixed_count();
                        let b_fixed = b.arguments().fixed_count();
                        let a_min = match &a_tuples {
                            Some(ts) => a_fixed + ts.iter().map(|t| t.required_count()).min().unwrap_or(0),
                            None => a.required_count(),
                        };
                        let b_max = match &b_tuples {
                            Some(ts) => b_fixed + ts.iter().map(|t| t.len()).max().unwrap_or(0),
                            None => b.positional_count(),
                        };
                        let pair_ok = |x: &Ty, y: &Ty| {
                            let ok = self.compatible(y, x) || self.compatible(x, y);
                            if ok {
                                self.value_view(y, x);
                            }
                            ok
                        };
                        let arg_at = |f: &crate::ty::FnTy, fixed: usize, tup: Option<&crate::ty::TupleTy>, i: usize| {
                            if let Some(t) = tup {
                                if i < fixed {
                                    f.params.get(i).cloned()
                                } else {
                                    t.get(i - fixed).cloned()
                                }
                            } else {
                                f.argument_type(i)
                            }
                        };
                        let check_combo = |at: Option<&crate::ty::TupleTy>, bt: Option<&crate::ty::TupleTy>| {
                            let a_len = at.map_or_else(|| a.positional_count(), |t| a_fixed + t.len());
                            let b_len = bt.map_or_else(|| b.positional_count(), |t| b_fixed + t.len());
                            (0..a_len.max(b_len)).all(|i| match (arg_at(a, a_fixed, at, i), arg_at(b, b_fixed, bt, i)) {
                                (Some(x), Some(y)) => pair_ok(&x, &y),
                                _ => true,
                            })
                        };
                        let params_ok = match (&a_tuples, &b_tuples) {
                            (Some(ats), Some(bts)) => bts.iter().all(|bt| {
                                ats.iter().any(|at| {
                                    a_fixed + at.required_count() <= b_fixed + bt.len()
                                        && b_fixed + bt.required_count() <= a_fixed + at.len()
                                        && check_combo(Some(at), Some(bt))
                                })
                            }),
                            (Some(ats), None) => ats.iter().all(|at| check_combo(Some(at), None)),
                            (None, Some(bts)) => bts.iter().all(|bt| check_combo(None, Some(bt))),
                            (None, None) => unreachable!(),
                        };
                        (b.unbounded_rest() || a_min <= b_max) && params_ok && ret_ok
                    }
                } else {
                    (b.unbounded_rest() || a.required_count() <= b.positional_count())
                        // Either way round, which is what TypeScript does for a
                        // member declared as a method: `cleanup?(ctx: C<T>)` and
                        // `cleanup?(ctx: C<U>)` are one type there, and the
                        // contravariant reading would refuse every generic
                        // interface passed at another instantiation.
                        && (0..a.positional_count().max(b.positional_count())).all(|i| {
                            // Past what the position declares is a parameter the
                            // call never fills, which JavaScript leaves
                            // `undefined` and TypeScript does not check.
                            // `new Promise<void>((res) => setTimeout(res, 10))`
                            // is the shape: `res` takes an optional value and
                            // `setTimeout`'s callback declares none.
                            match (a.argument_type(i), b.argument_type(i)) {
                                (Some(x), Some(y)) => {
                                    let compatible = self.compatible(&y, &x) || self.compatible(&x, &y);
                                    // Bivariance does not reverse the runtime flow into the implementation.
                                    if compatible { self.value_view(&y, &x); }
                                    compatible
                                }
                                _ => true,
                            }
                        })
                        && ret_ok
                };
                if direct_ok {
                    return true;
                }
                // An overloaded function (such as a `dual` helper) passed to a
                // callback slot, or a non-overloaded implementation assigned to
                // an overloaded target signature.
                let ov_fn = |ov: &crate::infer::Overload, base: &crate::ty::FnTy| {
                    let mut f = crate::ty::FnTy::with_rest(
                        ov.params.clone(),
                        ov.ret.clone(),
                        ov.min_args,
                        ov.rest,
                    );
                    f.this_param = base.this_param.clone();
                    f.construct = base.construct;
                    f.callable_constructor = base.callable_constructor;
                    f.abstract_construct = base.abstract_construct;
                    f.properties = base.properties;
                    Ty::Fn(Arc::new(f))
                };
                if let Some(a_idx) = a.overloads
                    && let Some(a_set) = self.a.fn_sets.get(a_idx as usize)
                    && !a_set.is_empty()
                {
                    let ret_adapt = b.ret == Ty::Void
                        || (b.ret == Ty::Bool && self.truthy_bool_ret(&a.ret))
                        || self.compatible(&a.ret, &b.ret)
                        || (!self.assuming.borrow().contains(&(a.ret.clone(), b.ret.clone()))
                            && self.asserted(&a.ret, &b.ret).is_some());
                    if ret_adapt {
                        if let Some(b_idx) = b.overloads
                            && let Some(b_set) = self.a.fn_sets.get(b_idx as usize)
                            && b_set.len() > 1
                        {
                            return b_set.iter().all(|b_ov| {
                                let bw = ov_fn(b_ov, b);
                                a_set.iter().any(|a_ov| self.compatible(&ov_fn(a_ov, a), &bw))
                            });
                        }
                        if a_set.len() > 1 {
                            return a_set.iter().any(|a_ov| self.compatible(&ov_fn(a_ov, a), want));
                        }
                    }
                }
                if a.overloads.is_none()
                    && let Some(b_idx) = b.overloads
                    && let Some(b_set) = self.a.fn_sets.get(b_idx as usize)
                    && b_set.len() > 1
                {
                    let matching: Vec<&crate::infer::Overload> = b_set
                        .iter()
                        .filter(|b_ov| {
                            if b_ov.rest {
                                a.rest || b_ov.min_args <= a.params.len()
                            } else {
                                (a.rest || b_ov.params.len() <= a.params.len())
                                    && b_ov.params.len() >= a.min_args
                            }
                        })
                        .collect();
                    if !matching.is_empty()
                        && matching.iter().all(|b_ov| self.compatible(got, &ov_fn(b_ov, b)))
                    {
                        return true;
                    }
                }
                false
            }
            _ => false,
        }
    }

    /// Whether a callback returning `ret` may coerce by truthiness into a
    /// `boolean` return slot (such as `Array.prototype.filter`, which `api/`
    /// types as `-> boolean` rather than `-> unknown`).
    ///
    /// In JS units any return type coerces by truthiness. In TypeScript, only
    /// types that can be falsy — primitives, optional/nullable types, `unknown`,
    /// `any`, and sums whose members are all falsy-capable primitives — may
    /// coerce to `boolean`. Non-optional objects, interfaces, classes, shapes,
    /// promises, and sums carrying them (such as `Effect<boolean>` or
    /// `boolean | Effect<boolean>` in `Schedule.while_`) are always truthy and
    /// must not match `-> boolean`.
    fn truthy_bool_ret(&self, ret: &Ty) -> bool {
        if self.js_erased {
            return true;
        }
        match ret {
            Ty::Bool
            | Ty::BoolLit(_)
            | Ty::Num
            | Ty::NumSet(_)
            | Ty::Str
            | Ty::StrLit(_)
            | Ty::BigInt
            | Ty::Null
            | Ty::Undef
            | Ty::Void
            | Ty::Never
            | Ty::Opt(..)
            | Ty::Unknown
            | Ty::Any => true,
            Ty::Sum(id) => self.a.sums.get(*id as usize).is_some_and(|sum| {
                !sum.members.is_empty()
                    && sum.members.iter().all(|m| {
                        matches!(
                            m,
                            Ty::Bool
                                | Ty::BoolLit(_)
                                | Ty::Num
                                | Ty::NumSet(_)
                                | Ty::Str
                                | Ty::StrLit(_)
                                | Ty::BigInt
                                | Ty::Null
                                | Ty::Undef
                                | Ty::Void
                                | Ty::Never
                        )
                    })
            }),
            _ => false,
        }
    }

    /// Whether a value of this type has every method the layout names, in a
    /// form the position can call, and whether each is one a witness can be
    /// built for.
    ///
    /// The second question is the table's: a member the compiler lowers to a
    /// runtime call has a thunk, and one whose lowering is control flow does
    /// not. Asking it here is what makes the refusal one error at the
    /// assignment rather than a later one naming a symbol.
    /// Two instantiations of one interface, which are two layouts holding the
    /// same fields in the same order.
    ///
    /// `instantiate` reserves a layout per set of arguments rather than
    /// interning one, so `EffectIterator<A>` and `EffectIterator<B>` are two
    /// indices carrying one name. The `Shape` arm already reads that pair
    /// structurally; an interface reached the witness above it instead, and
    /// `satisfies` wants every member to be a method and answers no at the
    /// first data field. Every `Effect` carrying an `@@iterator` therefore
    /// disagreed with every other about it, which is 1,221 of Effect's field
    /// disagreements and the largest single one.
    ///
    /// The same test the layout rule makes, so what it licenses is what a
    /// slot already licenses: the fields line up by name and each pair shares
    /// a slot, and the pointer is reused rather than converted.
    /// Whether a value of another layout goes into layout `b` as a view:
    /// it has every member `b` names, at the types `b` names them, and `b`
    /// is a layout a view can stand for, which is one no union tags. A
    /// member of function type may be the value's method, which the view's
    /// slot calls on it: `interface P { m: () => number }` takes a class
    /// with `m()` as `tsc` does. Answering yes makes `b` a view for the
    /// whole program, which the next pass of the analysis reads.
    /// In JS units, a super-interface (`Element`, `BatchableElement`, `GCable`,
    /// `ConvertedFillStyle`) may flow into a stricter sub-interface
    /// (`SVGElement`, `BatchableQuadElement`, `Renderable`, `ConvertedStrokeStyle`)
    /// after runtime checks without TS type guards. Promoting both shapes to
    /// witness views routes the conversion through `RValue::Recast` / `IfaceNew`.
    fn js_iface_downcast(&self, from: u32, to: u32) -> bool {
        if self.no_views || from == to {
            return false;
        }
        let (Some(sa), Some(sb)) = (self.a.shapes.get(from as usize), self.a.shapes.get(to as usize)) else {
            return false;
        };
        if sa.fields.is_empty()
            || sb.fields.len() <= sa.fields.len()
            || sb.null_proto
            || !sb.brands.is_empty()
            || sb.name.as_deref().is_some_and(|name| name.starts_with("@rec "))
            || self.a.union_shapes.contains(&to)
        {
            return false;
        }
        let total_req = sa.fields.iter().filter(|fa| !fa.optional).count();
        let shared_req = sa
            .fields
            .iter()
            .filter(|fa| !fa.optional && sb.field(&fa.name).is_some())
            .count();
        let shares_any = sa.fields.iter().any(|fa| sb.field(&fa.name).is_some());
        let required_ok = if total_req == 0 {
            shares_any
        } else {
            shared_req >= 1 && shared_req * 2 >= total_req
        };
        if !required_ok || !shares_any {
            return false;
        }
        self.viewed.borrow_mut().insert(to);
        if !self.a.union_shapes.contains(&from) {
            self.viewed.borrow_mut().insert(from);
        }
        true
    }

    /// In JS units, two non-native sibling classes implementing the same role
    /// (e.g. `CanvasGraphicsContext` stored into `Record<string, GpuGraphicsContext>`
    /// where TS source wrote `as any`) share the same RC heap-object pointer layout.
    fn js_structural_class_compat(&self, a: &str, b: &str) -> bool {
        if Infer::native_of(self.a, a).is_some() || Infer::native_of(self.a, b).is_some() {
            return false;
        }
        let (Some(ca), Some(cb)) = (self.a.classes.get(a), self.a.classes.get(b)) else {
            return false;
        };
        let subset = |sub: &crate::infer::ClassInfo, sup: &crate::infer::ClassInfo| {
            let pub_fields: Vec<&str> = sub
                .fields
                .iter()
                .filter(|f| !f.name.starts_with('#') && !f.name.starts_with('_'))
                .map(|f| f.name.as_str())
                .collect();
            let pub_methods: Vec<&str> = sub
                .methods
                .keys()
                .filter(|m| !m.starts_with('#') && !m.starts_with('_'))
                .map(String::as_str)
                .collect();
            let total = pub_fields.len() + pub_methods.len();
            total >= 2
                && pub_fields.iter().all(|f| sup.field(f).is_some() || sup.getters.contains_key(*f))
                && pub_methods.iter().all(|m| sup.methods.contains_key(*m))
        };
        subset(ca, cb) || subset(cb, ca)
    }

    /// In JS units, a class instance (e.g. `Shader`) may flow into an interface
    /// extending that class (e.g. `interface TextureShader extends Shader`)
    /// after runtime checks or defaults. Promoting the target to a witness view
    /// routes property reads through the witness table.
    fn js_class_to_iface_downcast(&self, class: &str, to: u32) -> bool {
        if self.no_views {
            return false;
        }
        let (Some(ci), Some(sb)) = (self.a.classes.get(class), self.a.shapes.get(to as usize)) else {
            return false;
        };
        if sb.fields.is_empty()
            || sb.null_proto
            || !sb.brands.is_empty()
            || sb.name.as_deref().is_some_and(|name| name.starts_with("@rec "))
            || self.a.union_shapes.contains(&to)
        {
            return false;
        }
        let public_fields: Vec<&Field> = ci
            .fields
            .iter()
            .filter(|f| {
                !f.name.starts_with('#')
                    && !f.name.starts_with('_')
                    && !f.optional
                    && self.a.class_member_visible(class, &f.name)
            })
            .collect();
        let shares_field = public_fields.iter().any(|f| sb.field(&f.name).is_some());
        let shares_method = ci.methods.keys().any(|m| sb.field(m).is_some());
        if !shares_field && !shares_method {
            return false;
        }
        if !public_fields.iter().all(|f| sb.field(&f.name).is_some()) {
            return false;
        }
        self.viewed.borrow_mut().insert(to);
        true
    }

    pub(crate) fn views(&self, got: &Ty, b: u32, narrowing: bool) -> bool {
        self.views_in(got, b, narrowing, &mut FxHashSet::default())
    }

    fn views_in(
        &self,
        got: &Ty,
        b: u32,
        narrowing: bool,
        seen: &mut FxHashSet<(Ty, Ty)>,
    ) -> bool {
        self.views_in_with(got, b, narrowing, false, seen, &mut FxHashSet::default())
    }

    fn views_in_with(
        &self,
        got: &Ty,
        b: u32,
        narrowing: bool,
        already_iface: bool,
        seen: &mut FxHashSet<(Ty, Ty)>,
        view_seen: &mut FxHashSet<(Ty, Ty)>,
    ) -> bool {
        if self.no_views {
            return false;
        }
        let Some(sh) = self.a.shapes.get(b as usize) else { return false };
        if sh.fields.is_empty()
            || sh.null_proto
            || (!sh.brands.is_empty()
                && !match got.inner() {
                    Ty::Shape(a) | Ty::Iface(a) => self.branded_with(*a, b, narrowing, seen),
                    Ty::Fn(f) => f.properties.is_some_and(|a| self.branded_with(a, b, narrowing, seen)),
                    _ => false,
                })
            || sh.name.as_deref().is_some_and(|name| name.starts_with("@rec "))
        {
            return false;
        }
        // A member of a discriminated union is told apart by the layout
        // number in its header, which a witness has not got. Allow viewing `b`
        // only when every union holding `b` (and every `Sum` containing one of
        // those unions) can safely demote to a tagged `Sum` in `apply_views_with`.
        if !already_iface
            && !sh.iface
            && !self.a.viewed.contains(&b)
            && !self.viewed.borrow().contains(&b)
            && self.a.union_shapes.contains(&b)
            && !self.can_demote_union_shape(b)
        {
            return false;
        }
        if !self.satisfies_with_in_views(got, b, narrowing, seen, view_seen) {
            return false;
        }
        self.viewed.borrow_mut().insert(b);
        match got.inner() {
            Ty::Shape(from) | Ty::Iface(from) if !self.type_level && *from != b => {
                self.a.view_sources.write().unwrap().insert((*from, b));
            }
            Ty::Class(class) if !self.type_level => {
                self.a.view_classes.write().unwrap().insert((class.clone(), b));
            }
            _ => {}
        }
        true
    }

    /// Whether marking union-member shape `b` as viewed allows every
    /// discriminated union containing `b` (and every `Sum` holding such a
    /// union) to demote to a tagged `Ty::Sum` within the seven-slot limit.
    fn can_demote_union_shape(&self, b: u32) -> bool {
        if !self.a.union_shapes.contains(&b) {
            return true;
        }
        let already = self.viewed.borrow();
        let mut b_demoted: Vec<(u32, Vec<Ty>)> = Vec::new();
        let indexed_unions = self.a.shape_unions.get(&b);
        let check_union = |v: u32, b_demoted: &mut Vec<(u32, Vec<Ty>)>| -> bool {
            let Some(u) = self.a.unions.get(v as usize) else {
                return true;
            };
            if !u.members.iter().any(|(_, m)| *m == FieldOwner::Shape(b)) {
                return true;
            }
            let mut members: Vec<Ty> = u
                .members
                .iter()
                .map(|(_, m)| match m {
                    FieldOwner::Shape(i) if *i == b || already.contains(i) => Ty::Iface(*i),
                    other => self.a.member_ty(other),
                })
                .collect();
            members.sort();
            members.dedup();
            if crate::ty::sum_slots(&members).is_none() {
                return false;
            }
            b_demoted.push((v, members));
            true
        };
        if let Some(vs) = indexed_unions {
            for &v in vs {
                if !check_union(v, &mut b_demoted) {
                    return false;
                }
            }
        } else if self.a.shape_unions.is_empty() {
            for v in 0..self.a.unions.len() as u32 {
                if !check_union(v, &mut b_demoted) {
                    return false;
                }
            }
        }
        if b_demoted.is_empty() {
            return true;
        }
        let mut other_demoted: rustc_hash::FxHashMap<u32, Option<Vec<Ty>>> =
            rustc_hash::FxHashMap::default();
        let check_sum = |s: &crate::infer::SumInfo,
                             other_demoted: &mut rustc_hash::FxHashMap<u32, Option<Vec<Ty>>>|
         -> bool {
            if !s
                .members
                .iter()
                .any(|m| matches!(m, Ty::Union(v) if b_demoted.iter().any(|(id, _)| id == v)))
            {
                return true;
            }
            if crate::ty::sum_slots(&s.members).is_none() {
                return true;
            }
            let has_desc = s.members.contains(&Ty::Described);
            let mut flat: Vec<Ty> = Vec::new();
            for m in &s.members {
                match m {
                    Ty::Union(v) => {
                        let demoted_members: Option<&[Ty]> =
                            if let Some((_, members)) = b_demoted.iter().find(|(id, _)| id == v) {
                                Some(members.as_slice())
                            } else {
                                other_demoted
                                    .entry(*v)
                                    .or_insert_with(|| {
                                        let u = self.a.unions.get(*v as usize)?;
                                        if !u.members.iter().any(|(_, m)| {
                                            matches!(m, FieldOwner::Shape(i) if already.contains(i))
                                        }) {
                                            return None;
                                        }
                                        let mut members: Vec<Ty> = u
                                            .members
                                            .iter()
                                            .map(|(_, m)| match m {
                                                FieldOwner::Shape(i) if already.contains(i) => {
                                                    Ty::Iface(*i)
                                                }
                                                other => self.a.member_ty(other),
                                            })
                                            .collect();
                                        members.sort();
                                        members.dedup();
                                        crate::ty::sum_slots(&members).map(|_| members)
                                    })
                                    .as_deref()
                            };
                        if let Some(members) = demoted_members {
                            for dm in members {
                                if has_desc
                                    && matches!(dm, Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_))
                                    && crate::ty::boxable(dm)
                                {
                                    flat.push(Ty::Described);
                                } else {
                                    flat.push(dm.clone());
                                }
                            }
                        } else {
                            flat.push(m.clone());
                        }
                    }
                    Ty::Shape(i) if *i == b || already.contains(i) => {
                        if has_desc {
                            flat.push(Ty::Described);
                        } else {
                            flat.push(Ty::Iface(*i));
                        }
                    }
                    other => flat.push(other.clone()),
                }
            }
            flat.sort();
            flat.dedup();
            if crate::ty::sum_slots(&flat).is_none() {
                let mut collapsed: Vec<Ty> = flat
                    .into_iter()
                    .map(|m| {
                        if matches!(m, Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_))
                            && crate::ty::boxable(&m)
                        {
                            Ty::Described
                        } else {
                            m
                        }
                    })
                    .collect();
                collapsed.sort();
                collapsed.dedup();
                if crate::ty::sum_slots(&collapsed).is_none() {
                    return false;
                }
            }
            true
        };
        if self.a.union_sums_indexed || !self.a.union_sums.is_empty() || self.a.sums.is_empty() {
            let mut visited_sums: rustc_hash::FxHashSet<u32> = rustc_hash::FxHashSet::default();
            for &(v, _) in &b_demoted {
                if let Some(sum_ids) = self.a.union_sums.get(&v) {
                    for &sid in sum_ids {
                        if visited_sums.insert(sid)
                            && let Some(s) = self.a.sums.get(sid as usize)
                            && !check_sum(s, &mut other_demoted)
                        {
                            return false;
                        }
                    }
                }
            }
        } else {
            for s in &self.a.sums {
                if !check_sum(s, &mut other_demoted) {
                    return false;
                }
            }
        }
        true
    }

    /// Whether shape `s` may be treated as a witness view for erased interface
    /// assertions (`Primitive` / `Effect` / structural interfaces with methods),
    /// allowing `apply_views` to convert it to `Ty::Iface(s)` for runtime
    /// unboxing via `ts_iface_value`.
    /// Mark method-bearing structural interfaces narrowed out of `any`/`unknown`
    /// (directly, inside a union, or as a function's return type) as `viewed`
    /// (`Ty::Iface`) so they are held behind a witness rather than copied into
    /// a closed struct (`Ty::Shape`), which would strip subtype fields,
    /// prototypes, and function identity (e.g. `Context.Service` / `Reference`).
    /// Unboxing `unknown`/`any` into a typed function builds an adapter that
    /// boxes every parameter back into `unknown` when calling an erased target,
    /// matching the `(Ty::Fn(from), Ty::Fn(to))` rule in `compatible`.
    /// Recording those parameter types in `self.boxed` ensures `settle_key_logs`
    /// keeps them described and open/ordered so excess properties survive
    /// `unknown -> Fn -> unknown` round-trips.
    pub(crate) fn describe_unboxed_fn_params(&self, want: &Ty) {
        let describe_fn = |sig: &crate::ty::FnTy| {
            for p in sig.params.iter().chain(sig.this_param.as_deref()) {
                let _ = self.compatible(p, &Ty::Unknown);
            }
            if let Some(ov_idx) = sig.overloads
                && let Some(ovs) = self.a.fn_sets.get(ov_idx as usize)
            {
                for ov in ovs {
                    for p in &ov.params {
                        let _ = self.compatible(p, &Ty::Unknown);
                    }
                }
            }
        };
        match want.inner() {
            Ty::Fn(sig) => describe_fn(sig),
            Ty::Sum(_) => {
                for m in self.members_of(want.inner()) {
                    if let Ty::Fn(sig) = m.inner() {
                        describe_fn(sig);
                    }
                }
            }
            _ => {}
        }
    }

    fn mark_viewed_interfaces(&self, want: &Ty) {
        let mut stack = vec![want.clone()];
        let mut visited = FxHashSet::default();
        while let Some(cur) = stack.pop() {
            if !visited.insert(cur.clone()) {
                continue;
            }
            match cur.inner() {
                Ty::Shape(w) if self.can_view_interface(*w) => {
                    self.viewed.borrow_mut().insert(*w);
                }
                Ty::Sum(id) => {
                    if let Some(sum) = self.a.sums.get(*id as usize) {
                        for m in &sum.members {
                            stack.push(m.clone());
                        }
                    }
                }
                Ty::Union(id) => {
                    if let Some(u) = self.a.unions.get(*id as usize) {
                        for (_, owner) in &u.members {
                            stack.push(self.a.member_ty(owner));
                        }
                    }
                }
                Ty::Fn(sig) => {
                    stack.push(sig.ret.clone());
                    stack.extend(sig.params.iter().cloned());
                    if let Some(this_ty) = sig.this_param.as_deref() {
                        stack.push(this_ty.clone());
                    }
                    if let Some(ov_idx) = sig.overloads
                        && let Some(ovs) = self.a.fn_sets.get(ov_idx as usize)
                    {
                        for ov in ovs {
                            stack.push(ov.ret.clone());
                            stack.extend(ov.params.iter().cloned());
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn can_view_interface(&self, s: u32) -> bool {
        self.a.viewed.contains(&s)
            || self.viewed.borrow().contains(&s)
            || (!self.no_views
                && self.a.shapes.get(s as usize).is_some_and(|sh| {
                    !sh.fields.is_empty()
                        && !sh.null_proto
                        && !sh.name.as_deref().is_some_and(|name| name.starts_with("@rec "))
                        && (sh.iface || sh.fields.iter().any(|f| matches!(f.ty.inner(), Ty::Fn(_))))
                })
                && (!self.a.union_shapes.contains(&s) || self.can_demote_union_shape(s)))
    }

    /// A result promised by a generic signature can require narrower field
    /// reads than its runtime entry returns. Keep the object behind a view;
    /// each getter checks and converts its field, and writes go back to it.
    pub(crate) fn narrowing_view(&self, got: &Ty, want: &Ty) -> bool {
        self.narrowing_view_in(got, want, &mut FxHashSet::default())
    }

    fn narrowing_view_in(
        &self,
        got: &Ty,
        want: &Ty,
        seen: &mut FxHashSet<(Ty, Ty)>,
    ) -> bool {
        self.narrowing_view_rec(got, want, seen, &mut FxHashSet::default())
    }

    fn narrowing_view_rec(
        &self,
        got: &Ty,
        want: &Ty,
        seen: &mut FxHashSet<(Ty, Ty)>,
        view_seen: &mut FxHashSet<(Ty, Ty)>,
    ) -> bool {
        self.value_view(got, want);
        if matches!(got.inner(), Ty::Unknown | Ty::Any) && !self.type_level && !self.no_views {
            self.mark_viewed_interfaces(want);
            return matches!(want.inner(), Ty::Shape(w) if self.viewed.borrow().contains(w));
        }
        // Generic factory call returning a function (directly or in an
        // overload union, e.g. `Context.Service<Self, Shape>()`): keep
        // method-bearing interfaces returned by the instantiated function as
        // `Ty::Iface` witnesses rather than closed struct copies.
        if matches!(want.inner(), Ty::Fn(_))
            && (matches!(got.inner(), Ty::Fn(_))
                || matches!(got.inner(), Ty::Sum(id) if self.a.sums[*id as usize].members.iter().any(|m| matches!(m.inner(), Ty::Fn(_)))))
            && !self.type_level
            && !self.no_views
        {
            self.mark_viewed_interfaces(want);
            return false;
        }
        let (Ty::Shape(shape) | Ty::Iface(shape)) = want.inner() else {
            if !self.type_level && !self.no_views {
                self.propagate_narrowing_views(got, want, seen, view_seen);
            }
            return false;
        };
        if !matches!(got.inner(), Ty::Shape(_) | Ty::Class(_) | Ty::Iface(_) | Ty::Dict(_))
            || got == want
            || !discriminants_agree(self.a, got, want)
        {
            return false;
        }
        let key = (got.clone(), want.clone());
        if !view_seen.insert(key.clone()) {
            return true;
        }
        let ok = self.views_in_with(
            got,
            *shape,
            true,
            matches!(want.inner(), Ty::Iface(_)),
            seen,
            view_seen,
        );
        view_seen.remove(&key);
        ok
    }

    /// Propagate narrowing views into nested shapes, interfaces, unions, sums,
    /// and containers when a generic result (such as `Exit<unknown, unknown>`)
    /// narrows to a more specific instantiation (`Exit<A, SchemaError>`).
    fn propagate_narrowing_views(
        &self,
        got: &Ty,
        want: &Ty,
        seen: &mut FxHashSet<(Ty, Ty)>,
        view_seen: &mut FxHashSet<(Ty, Ty)>,
    ) {
        if self.type_level || self.no_views || got == want {
            return;
        }
        if matches!(got.inner(), Ty::Unknown | Ty::Any) {
            self.mark_viewed_interfaces(want);
            return;
        }
        if matches!(got.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Dict(_))
            && matches!(want.inner(), Ty::Shape(_) | Ty::Iface(_))
        {
            let pure_prefix = matches!(
                (got.inner(), want.inner()),
                (Ty::Shape(a), Ty::Shape(b))
                    if self.widens(*a, *b)
                        && self.a.shapes[*b as usize].fields.iter().all(|wf| {
                            self.a.shapes[*a as usize]
                                .field(&wf.name)
                                .is_some_and(|(_, gf)| self.compatible(&gf.ty, &wf.ty))
                        })
            );
            if !pure_prefix {
                let _ = self.narrowing_view_rec(got, want, seen, view_seen);
            }
            return;
        }
        let key = (got.clone(), want.clone());
        if !view_seen.insert(key) {
            return;
        }
        match (got.inner(), want.inner()) {
            (Ty::Array(ge), Ty::Array(we)) => {
                self.propagate_narrowing_views(ge, we, seen, view_seen);
            }
            (Ty::Sum(_) | Ty::Union(_), Ty::Sum(_) | Ty::Union(_)) => {
                let gms = self.members_of(got.inner());
                let wms = self.members_of(want.inner());
                for gm in &gms {
                    if matches!(gm, Ty::Described | Ty::Null | Ty::Undef) {
                        continue;
                    }
                    for wm in &wms {
                        if matches!(wm, Ty::Described | Ty::Null | Ty::Undef)
                            || gm == wm
                            || !discriminants_agree(self.a, gm, wm)
                            || self.compatible(gm, wm)
                        {
                            continue;
                        }
                        self.propagate_narrowing_views(gm, wm, seen, view_seen);
                    }
                }
            }
            (Ty::Sum(_) | Ty::Union(_), Ty::Shape(_) | Ty::Iface(_)) => {
                for gm in self.members_of(got.inner()) {
                    if !matches!(gm, Ty::Described | Ty::Null | Ty::Undef)
                        && gm != *want
                        && discriminants_agree(self.a, &gm, want)
                    {
                        self.propagate_narrowing_views(&gm, want, seen, view_seen);
                    }
                }
            }
            (Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Dict(_), Ty::Sum(_) | Ty::Union(_)) => {
                for wm in self.members_of(want.inner()) {
                    if !matches!(wm, Ty::Described | Ty::Null | Ty::Undef)
                        && *got != wm
                        && discriminants_agree(self.a, got, &wm)
                    {
                        self.propagate_narrowing_views(got, &wm, seen, view_seen);
                    }
                }
            }
            (Ty::Promise(g), Ty::Promise(w))
            | (Ty::AsyncGen(g), Ty::AsyncGen(w))
            | (Ty::ReadableStream(g), Ty::ReadableStream(w)) => {
                self.value_view(got, want);
                self.propagate_narrowing_views(g, w, seen, view_seen);
            }
            (Ty::Gen(gy, gr, _), Ty::Gen(wy, wr, _)) => {
                self.value_view(got, want);
                self.propagate_narrowing_views(gy, wy, seen, view_seen);
                self.propagate_narrowing_views(gr, wr, seen, view_seen);
            }
            _ => {}
        }
    }

    /// Whether field type `got` can narrow to field type `want` inside a
    /// narrowing view (such as `Cause<unknown>` -> `Cause<SchemaError>` or
    /// `Reason<unknown>[]` -> `Reason<SchemaError>[]`).
    fn narrowing_field_compatible(
        &self,
        got: &Ty,
        want: &Ty,
        seen: &mut FxHashSet<(Ty, Ty)>,
        view_seen: &mut FxHashSet<(Ty, Ty)>,
    ) -> bool {
        if got == want || self.compatible(got, want) || self.compatible(want, got) {
            return true;
        }
        if matches!(got.inner(), Ty::Unknown | Ty::Any) {
            return *want.inner() != Ty::Never
                && (self.compatible(want, &Ty::Unknown)
                    || self.asserted_in(&Ty::Unknown, want, seen).is_some());
        }
        if let Ty::Opt(g, _) = got {
            return self.narrowing_field_compatible(g, want, seen, view_seen);
        }
        if let Ty::Opt(w, _) = want {
            return self.narrowing_field_compatible(got, w, seen, view_seen);
        }
        if let (Ty::Array(ge), Ty::Array(we)) = (got.inner(), want.inner()) {
            let key = (got.clone(), want.clone());
            if !view_seen.insert(key.clone()) {
                return true;
            }
            let ok = self.narrowing_field_compatible(ge, we, seen, view_seen);
            view_seen.remove(&key);
            return ok;
        }
        match (got, want) {
            (Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Dict(_), Ty::Shape(_) | Ty::Iface(_)) => {
                self.narrowing_view_rec(got, want, seen, view_seen)
            }
            (Ty::Sum(_) | Ty::Union(_), Ty::Sum(_) | Ty::Union(_)) => {
                let key = (got.clone(), want.clone());
                if !view_seen.insert(key.clone()) {
                    return true;
                }
                let gms = self.members_of(got);
                let wms = self.members_of(want);
                let ok = gms.iter().any(|gm| {
                    !matches!(gm, Ty::Described | Ty::Null | Ty::Undef)
                        && wms.iter().any(|wm| {
                            !matches!(wm, Ty::Described | Ty::Null | Ty::Undef)
                                && discriminants_agree(self.a, gm, wm)
                                && self.narrowing_field_compatible(gm, wm, seen, view_seen)
                        })
                });
                view_seen.remove(&key);
                ok
            }
            (Ty::Sum(_) | Ty::Union(_), _) => {
                let key = (got.clone(), want.clone());
                if !view_seen.insert(key.clone()) {
                    return true;
                }
                let ok = self.members_of(got).iter().any(|gm| {
                    !matches!(gm, Ty::Described | Ty::Null | Ty::Undef)
                        && discriminants_agree(self.a, gm, want)
                        && self.narrowing_field_compatible(gm, want, seen, view_seen)
                });
                view_seen.remove(&key);
                ok
            }
            (_, Ty::Sum(_) | Ty::Union(_)) => {
                let key = (got.clone(), want.clone());
                if !view_seen.insert(key.clone()) {
                    return true;
                }
                let ok = self.members_of(want).iter().any(|wm| {
                    !matches!(wm, Ty::Described | Ty::Null | Ty::Undef)
                        && discriminants_agree(self.a, got, wm)
                        && self.narrowing_field_compatible(got, wm, seen, view_seen)
                });
                view_seen.remove(&key);
                ok
            }
            (Ty::Promise(g), Ty::Promise(w))
            | (Ty::AsyncGen(g), Ty::AsyncGen(w))
            | (Ty::ReadableStream(g), Ty::ReadableStream(w))
            | (Ty::Set(g), Ty::Set(w))
            | (Ty::Dict(g), Ty::Dict(w)) => {
                let key = (got.clone(), want.clone());
                if !view_seen.insert(key.clone()) {
                    return true;
                }
                let ok = self.narrowing_field_compatible(g, w, seen, view_seen);
                view_seen.remove(&key);
                ok
            }
            (Ty::Map(gk, gv), Ty::Map(wk, wv)) => {
                let key = (got.clone(), want.clone());
                if !view_seen.insert(key.clone()) {
                    return true;
                }
                let ok = self.narrowing_field_compatible(gk, wk, seen, view_seen)
                    && self.narrowing_field_compatible(gv, wv, seen, view_seen);
                view_seen.remove(&key);
                ok
            }
            (Ty::Tuple(g), Ty::Tuple(w)) if g.len() == w.len() => {
                let key = (got.clone(), want.clone());
                if !view_seen.insert(key.clone()) {
                    return true;
                }
                let ok = g
                    .iter()
                    .zip(w.iter())
                    .all(|(a, b)| self.narrowing_field_compatible(a, b, seen, view_seen));
                view_seen.remove(&key);
                ok
            }
            _ => false,
        }
    }

    /// Return the unique member of `want` that `got` narrows directly into as
    /// a witness, when no other member can stand behind `view` and the target
    /// does not narrow a wide primitive into a literal discriminant.
    fn unique_narrowing_member(
        &self,
        got: &Ty,
        view: u32,
        want: &Ty,
        seen: &mut FxHashSet<(Ty, Ty)>,
    ) -> Option<Ty> {
        let mut matched: Option<Ty> = None;
        for m in self
            .members_of(want)
            .into_iter()
            .filter(|m| !matches!(m, Ty::Described | Ty::Null | Ty::Undef))
        {
            if self.narrowing_view_in(got, &m, seen) {
                if matched.is_some() {
                    return None;
                }
                matched = Some(m);
            } else if self.satisfies_view(&m, view) {
                return None;
            }
        }
        let direct = matched?;
        let (Ty::Shape(w) | Ty::Iface(w)) = direct.inner() else {
            return None;
        };
        let sh = self.a.shapes.get(*w as usize)?;
        let narrows_to_literal = sh.fields.iter().any(|wf| {
            let is_lit = matches!(wf.ty.inner(), Ty::StrLit(_) | Ty::BoolLit(_))
                || matches!(wf.ty.inner(), Ty::NumSet(v) if v.len() == 1);
            is_lit
                && self.member_for(got, &wf.name).is_some_and(|gt| {
                    let got_lit = matches!(gt.inner(), Ty::StrLit(_) | Ty::BoolLit(_))
                        || matches!(gt.inner(), Ty::NumSet(v) if v.len() == 1);
                    !got_lit
                })
        });
        (!narrows_to_literal).then_some(direct)
    }

    fn contradicts_literal_discriminant(&self, got: &Ty, want: &Ty) -> bool {
        let (Ty::Shape(w) | Ty::Iface(w)) = want.inner() else { return false };
        if matches!(got.inner(), Ty::Iface(_))
            || matches!(got.inner(), Ty::Shape(s) if self.a.shapes.get(*s as usize).is_some_and(|sh| sh.iface))
        {
            return false;
        }
        let Some(sh) = self.a.shapes.get(*w as usize) else { return false };
        sh.fields.iter().any(|wf| {
            matches!(wf.ty.inner(), Ty::StrLit(_) | Ty::BoolLit(_) | Ty::NumSet(_))
                && self.a.data_member(got, &wf.name).is_some_and(|gt| {
                    matches!(gt.inner(), Ty::StrLit(_) | Ty::BoolLit(_) | Ty::NumSet(_))
                        && !self.compatible(&gt, &wf.ty)
                })
        })
    }

    fn same_iface(&self, got: &Ty, i: u32) -> bool {
        let (Ty::Shape(a) | Ty::Iface(a)) = got.inner() else {
            return false;
        };
        if self.a.shapes.get(*a as usize).is_none() || self.a.shapes.get(i as usize).is_none() {
            return false;
        }
        self.widens(*a, i)
    }

    /// The prefix rule: whether layout `a` begins with layout `b`, so a
    /// pointer to the first is a pointer to the second, and meets the brand
    /// `b` carries. The one place it is written, because the answer is
    /// recorded: a wider layout in a narrower slot is released through the
    /// slot's type, and `Analysis::widened` is what lets the emitter release
    /// it as what it is.
    fn widens(&self, a: u32, b: u32) -> bool {
        let (sa, sb) = (&self.a.shapes[a as usize], &self.a.shapes[b as usize]);
        let holds = sa.fields.len() >= sb.fields.len()
            && sa
                .fields
                .iter()
                .zip(&sb.fields)
                .all(|(x, y)| x.name == y.name && self.same_slot(&x.ty, &y.ty))
            && self.branded(a, b);
        // A witness slot holds no layout, so a pair with an interface on
        // either side is never released through the narrower type.
        // Equal-sized layouts can have different runtime identities too.
        // Their release and collector must agree on the allocation's header.
        if holds && a != b && !sa.iface && !sb.iface {
            self.widened.borrow_mut().insert((a, b));
        }
        holds
    }

    /// Whether a value of layout `got` meets every brand layout `want`
    /// carries, which is what a construct signature nothing can invoke asks
    /// of a value: that it was declared with one answering something the
    /// target's answers. `Shape::brands` is what a brand is.
    fn branded(&self, got: u32, want: u32) -> bool {
        let (sg, sw) = (&self.a.shapes[got as usize], &self.a.shapes[want as usize]);
        sw.brands.iter().all(|w| sg.brands.iter().any(|g| self.compatible(g, w)))
    }

    fn branded_with(
        &self,
        got: u32,
        want: u32,
        narrowing: bool,
        seen: &mut FxHashSet<(Ty, Ty)>,
    ) -> bool {
        if !narrowing {
            return self.branded(got, want);
        }
        let (sg, sw) = (&self.a.shapes[got as usize], &self.a.shapes[want as usize]);
        sw.brands.iter().all(|w| {
            sg.brands.iter().any(|g| {
                self.compatible(g, w)
                    || self.compatible(w, g)
                    || self.asserted_in(g, w, seen).is_some()
            })
        })
    }

    /// Whether two layouts hold the same things in the same places, which is
    /// `same_layout` asked from outside: the emitter wants it to know which
    /// layouts a slot may be releasing.
    pub fn interchangeable(&self, a: u32, b: u32) -> bool {
        self.same_layout(a, b, &mut Seen::default())
    }

    /// Physical layout aliases, shared by view propagation, release, and
    /// collection. Bucket by field names and representations before comparing
    /// recursive slots; unrelated layouts need no pairwise type checks.
    pub(crate) fn layout_twins(&self) -> Vec<Arc<[u32]>> {
        // `interchangeable` (`same_layout`) is an equivalence relation on
        // shapes without `never`/`any` fields, so each shape only needs to be
        // compared against the representative of each class in its bucket, and
        // every member of a class shares one `Arc`.
        #[derive(PartialEq, Eq, Hash)]
        struct ShapeSig<'a> {
            len: usize,
            iface: bool,
            first: Option<&'a str>,
            last: Option<&'a str>,
        }
        type CountOps = Option<(&'static str, &'static str)>;
        #[derive(PartialEq, Eq, Hash)]
        enum SlotSig<'a> {
            Shape(bool, Option<ShapeSig<'a>>),
            Iface(bool, u32),
            Union(Option<(&'a str, bool, usize)>),
            Sum(Option<usize>),
            Tuple(usize),
            Unknown,
            Class(&'a str),
            Ops(CountOps),
        }
        fn root_class_family<'a>(a: &'a Analysis, mut name: &'a str) -> &'a str {
            let max_hops = a.classes.len();
            for _ in 0..max_hops {
                match a.classes.get(name).and_then(|ci| ci.base.as_deref()) {
                    Some(base) if base != name => name = base,
                    _ => break,
                }
            }
            a.class_origin
                .get(name)
                .map_or(name, |(generic, _)| generic.as_str())
        }
        let mut outer: rustc_hash::FxHashMap<Vec<(&str, crate::ty::Repr)>, Vec<u32>> =
            Default::default();
        let n = self.a.shapes.len();
        let mut twins: Vec<Option<Arc<[u32]>>> = vec![None; n];
        for (i, shape) in self.a.shapes.iter().enumerate() {
            if shape.iface {
                twins[i] = Some(Arc::from([i as u32]));
                continue;
            }
            let key: Vec<_> = shape.fields.iter().map(|f| (f.name.as_str(), f.repr)).collect();
            outer.entry(key).or_default().push(i as u32);
        }
        for members in outer.into_values() {
            let mut groups: Vec<Vec<u32>> = Vec::new();
            if members.len() <= 8 {
                for i in members {
                    if let Some(group) = groups.iter_mut().find(|g| self.interchangeable(i, g[0])) {
                        group.push(i);
                    } else {
                        groups.push(vec![i]);
                    }
                }
            } else {
                let n_fields = self.a.shapes[members[0] as usize].fields.len();
                // At field `k`, `Class` can only be split by root family when no
                // non-`Class` field at `k` in this outer bucket shares the same
                // `counting_ops` (since `same_slot_in` falls through to
                // `counting_ops` for `(Class, non-Class)`).
                let mut class_can_split = vec![true; n_fields];
                for (k, can_split) in class_can_split.iter_mut().enumerate() {
                    let mut class_ops: FxHashSet<CountOps> = Default::default();
                    let mut other_ops: FxHashSet<CountOps> = Default::default();
                    for &idx in &members {
                        let g = self.a.shapes[idx as usize].fields[k].ty.inner();
                        match g {
                            Ty::Class(_) => {
                                class_ops.insert(crate::own::table::counting_ops(&g.widen_lits()));
                            }
                            Ty::Never
                            | Ty::Any
                            | Ty::Shape(_)
                            | Ty::Iface(_)
                            | Ty::Union(_)
                            | Ty::Sum(_)
                            | Ty::Tuple(_)
                            | Ty::Unknown => {}
                            _ => {
                                other_ops.insert(crate::own::table::counting_ops(&g.widen_lits()));
                            }
                        }
                    }
                    if class_ops.iter().any(|ops| other_ops.contains(ops)) {
                        *can_split = false;
                    }
                }
                let mut by_sig: rustc_hash::FxHashMap<Vec<SlotSig<'_>>, Vec<usize>> =
                    Default::default();
                let mut fallback_gids: Vec<usize> = Vec::new();
                for i in members {
                    let shape = &self.a.shapes[i as usize];
                    let has_wildcard = shape
                        .fields
                        .iter()
                        .any(|f| matches!(f.ty.inner(), Ty::Never | Ty::Any));
                    if has_wildcard {
                        if let Some(group) =
                            groups.iter_mut().find(|g| self.interchangeable(i, g[0]))
                        {
                            group.push(i);
                        } else {
                            let gid = groups.len();
                            groups.push(vec![i]);
                            fallback_gids.push(gid);
                        }
                        continue;
                    }
                    let sig: Vec<SlotSig<'_>> = shape
                        .fields
                        .iter()
                        .enumerate()
                        .map(|(k, f)| match f.ty.inner() {
                            Ty::Shape(s) => SlotSig::Shape(
                                f.ty.is_opt(),
                                self.a.shapes.get(*s as usize).map(|sh| ShapeSig {
                                    len: sh.fields.len(),
                                    iface: sh.iface,
                                    first: sh.fields.first().map(|ff| ff.name.as_str()),
                                    last: sh.fields.last().map(|ff| ff.name.as_str()),
                                }),
                            ),
                            Ty::Iface(s) => SlotSig::Iface(f.ty.is_opt(), *s),
                            Ty::Union(u) => SlotSig::Union(
                                self.a
                                    .unions
                                    .get(*u as usize)
                                    .map(|u| (u.tag.as_str(), u.numeric, u.members.len())),
                            ),
                            Ty::Sum(u) => SlotSig::Sum(
                                self.a.sums.get(*u as usize).map(|s| s.members.len()),
                            ),
                            Ty::Tuple(ts) => SlotSig::Tuple(ts.as_slice().len()),
                            Ty::Unknown => SlotSig::Unknown,
                            Ty::Class(c) if class_can_split[k] => {
                                SlotSig::Class(root_class_family(self.a, c))
                            }
                            other => {
                                SlotSig::Ops(crate::own::table::counting_ops(&other.widen_lits()))
                            }
                        })
                        .collect();
                    let matched_gid = if fallback_gids.is_empty() {
                        by_sig.get(&sig).and_then(|gids| {
                            gids.iter()
                                .copied()
                                .find(|&gid| self.interchangeable(i, groups[gid][0]))
                        })
                    } else {
                        let sig_gids = by_sig.get(&sig).map(Vec::as_slice).unwrap_or(&[]);
                        let (mut a, mut b) = (0usize, 0usize);
                        let mut found = None;
                        while a < sig_gids.len() || b < fallback_gids.len() {
                            let gid = match (sig_gids.get(a), fallback_gids.get(b)) {
                                (Some(&ga), Some(&gb)) if ga <= gb => {
                                    a += 1;
                                    ga
                                }
                                (_, Some(&gb)) => {
                                    b += 1;
                                    gb
                                }
                                (Some(&ga), None) => {
                                    a += 1;
                                    ga
                                }
                                (None, None) => break,
                            };
                            if self.interchangeable(i, groups[gid][0]) {
                                found = Some(gid);
                                break;
                            }
                        }
                        found
                    };
                    if let Some(gid) = matched_gid {
                        groups[gid].push(i);
                    } else {
                        let gid = groups.len();
                        groups.push(vec![i]);
                        by_sig.entry(sig).or_default().push(gid);
                    }
                }
            }
            for mut group in groups {
                group.sort_unstable();
                let shared: Arc<[u32]> = Arc::from(group);
                for &idx in shared.iter() {
                    twins[idx as usize] = Some(Arc::clone(&shared));
                }
            }
        }
        twins
            .into_iter()
            .enumerate()
            .map(|(i, g)| g.unwrap_or_else(|| Arc::from([i as u32])))
            .collect()
    }

    /// Whether an assertion from `got` to `want` changes the brand and
    /// nothing else, which is how a program makes a branded value at all: a
    /// brand is a signature no value has, so `tsc` refuses every assignment
    /// into one and takes `as`, the two types overlapping in the other
    /// direction. Here the assertion is free exactly where it is that: the
    /// same fields in the same order under the same slots, so the pointer is
    /// reused, is released the same way, and only the relation sees a change.
    pub fn rebrand(&self, got: &Ty, want: &Ty) -> bool {
        let (Ty::Shape(a), Ty::Shape(b)) = (got.inner(), want.inner()) else { return false };
        got.is_opt() == want.is_opt()
            && !self.a.shapes[*b as usize].brands.is_empty()
            && self.same_layout(*a, *b, &mut Seen::default())
    }

    /// How `x as T` reads a value where no assignment would: the asserted type
    /// is the narrower, or the two overlap inside a container.
    ///
    /// One rule for the checker and the builder, the first asking whether
    /// there is a reading and the second making it. Every node is a test made
    /// where the assertion is written, so a value that is not what it was
    /// asserted to be stops the program rather than being read as it.
    pub fn asserted(&self, got: &Ty, want: &Ty) -> Option<Asserted> {
        self.asserted_in(got, want, &mut FxHashSet::default())
    }

    fn asserted_in(
        &self,
        got: &Ty,
        want: &Ty,
        seen: &mut FxHashSet<(Ty, Ty)>,
    ) -> Option<Asserted> {
        if got == want || self.compatible(got, want) {
            return Some(Asserted::Widened);
        }
        if literal_narrowing(got, want) {
            return Some(Asserted::Renamed);
        }
        let cyclic = matches!(
            (got.inner(), want.inner()),
            (
                Ty::Shape(_)
                    | Ty::Iface(_)
                    | Ty::Class(_)
                    | Ty::Dict(_)
                    | Ty::Union(_)
                    | Ty::Sum(_)
                    | Ty::Fn(_),
                Ty::Shape(_)
                    | Ty::Iface(_)
                    | Ty::Class(_)
                    | Ty::Union(_)
                    | Ty::Sum(_)
                    | Ty::Fn(_)
            )
        );
        let key = (got.clone(), want.clone());
        if cyclic && !seen.insert(key.clone()) {
            return Some(Asserted::Widened);
        }
        let result = self.asserted_inner(got, want, seen);
        if cyclic {
            seen.remove(&key);
        }
        result
    }

    fn asserted_inner(
        &self,
        got: &Ty,
        want: &Ty,
        seen: &mut FxHashSet<(Ty, Ty)>,
    ) -> Option<Asserted> {
        // A box read at a promise, generator, async generator, or readable
        // stream is any boxed instance of that producer brand, each of which
        // settles/yields/receives through `value_views` to what the assertion
        // names. A producer of `unknown`/`any` settles or yields whatever was
        // viewed into it, so its view is recorded whether or not an `unknown`
        // has a reading at the asserted type: the read asks which type wrote
        // the value, and converts from that one.
        if matches!(got, Ty::Unknown | Ty::Any) && !self.type_level {
            self.record_unboxed_producer_views(want, seen);
            if !self.no_views {
                self.mark_viewed_interfaces(want);
            }
            self.describe_unboxed_fn_params(want);
        }
        if self.tag_names(got, want) {
            return Some(Asserted::Tagged);
        }
        if !got.is_opt()
            && !want.is_opt()
            && let Some(base) = crate::infer::Infer::downcast_base(self.a, got, want)
                .or_else(|| factory_class_downcast(self.a, got, want))
        {
            return Some(Asserted::Instance(base));
        }
        match (got, want) {
            (Ty::Indexed { object, .. }, _)
                if matches!(object.as_ref(), Ty::Iface(_) | Ty::Shape(_) | Ty::Class(_)) =>
            {
                self.asserted_in(object, want, seen)
            }
            (Ty::Opt(g, has), Ty::Opt(w, keeps))
                if ((!has.null || keeps.null) && (!has.undef || keeps.undef))
                    || ((!keeps.null || has.null) && (!keeps.undef || has.undef)) =>
            {
                self.asserted_in(g, w, seen).map(|r| Asserted::Optional(Box::new(r)))
            }
            (Ty::Opt(g, _), w) if !w.is_opt() => {
                self.asserted_in(g, w, seen).map(|r| Asserted::Present(Box::new(r)))
            }
            (g, Ty::Opt(w, _)) if !g.is_opt() => self.asserted_in(g, w, seen),
            (Ty::Array(g), Ty::Array(w)) | (Ty::Dict(g), Ty::Dict(w)) => {
                self.asserted_in(g, w, seen).map(|r| Asserted::Each(Box::new(r)))
            }
            (Ty::Array(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_), Ty::ArrayMin(w_arr, _)) => {
                let g_arr = match got {
                    Ty::ArrayMin(a, _) => a.as_ref(),
                    Ty::OpenTuple(o) => &o.array,
                    _ => got,
                };
                self.asserted_in(g_arr, w_arr, seen)
            }
            (Ty::Array(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_), Ty::OpenTuple(w_ot)) => {
                let g_arr = match got {
                    Ty::ArrayMin(a, _) => a.as_ref(),
                    Ty::OpenTuple(o) => &o.array,
                    _ => got,
                };
                self.asserted_in(g_arr, &w_ot.array, seen)
            }
            (Ty::ArrayMin(g_arr, _), Ty::Array(_)) => self.asserted_in(g_arr, want, seen),
            (Ty::OpenTuple(g_ot), Ty::Array(_)) => self.asserted_in(&g_ot.array, want, seen),
            (Ty::Array(g), Ty::Tuple(parts)) => {
                parts.iter().map(|part| self.asserted_in(g, part, seen)).collect::<Option<Vec<_>>>().map(Asserted::Positions)
            }
            (Ty::TypedArray(prim), Ty::Tuple(parts))
                if self.js_erased && !prim.is_big() && parts.iter().all(|p| p.is_num()) =>
            {
                Some(Asserted::Widened)
            }
            // A tuple read as one of its length with a position narrowed,
            // `values as [string, string]` over `[string, string | string[]]`:
            // each position read as its own assertion reads it.
            (Ty::Tuple(g), Ty::Tuple(w))
                if g.len() == w.len() && g.required_count() == g.len() && w.required_count() == w.len() =>
            {
                g.iter().zip(w.iter()).map(|(from, to)| self.asserted_in(from, to, seen)).collect::<Option<Vec<_>>>().map(Asserted::Positions)
            }
            // A `Function`, which says nothing of what it takes, asserted to
            // be a function of one signature: it is asked as an `unknown`
            // holding a function is, and stops unless it is one of that type.
            (Ty::Fn(held), Ty::Fn(_)) if **held == crate::ty::FnTy::any_fn() => {
                if !self.compatible(got, &Ty::Unknown) {
                    return None;
                }
                self.asserted_in(&Ty::Unknown, want, seen).map(|read| Asserted::Erased(Box::new(read)))
            }
            // A view read as a class that has its members: the object the
            // view is of is asked which class it is.
            (Ty::Iface(view) | Ty::Shape(view), Ty::Class(_)) if self.satisfies_view(want, *view) => {
                // Recorded as the widening it is, which is what gives every
                // value behind the view the word the test reads.
                if !self.compatible(got, &Ty::Unknown) {
                    return None;
                }
                self.asserted_in(&Ty::Unknown, want, seen).map(|read| Asserted::Erased(Box::new(read)))
            }
            // A view read as a union of types that may stand behind it (e.g.
            // `ShapePrimitive` narrowed to `Circle | Ellipse | RoundedRectangle`):
            // prefer a unique direct narrowing member (e.g. `Exit.Failure<unknown,
            // unknown>` into `Exit<A, SchemaError>`); otherwise erase to `unknown`
            // and dispatch over every member of the union.
            (Ty::Iface(view) | Ty::Shape(view), Ty::Sum(_))
                if self.members_of(want).iter().any(|m| self.satisfies_view(m, *view)) =>
            {
                if let Some(direct) = self.unique_narrowing_member(got, *view, want, seen) {
                    return Some(Asserted::Into(direct, Box::new(Asserted::Widened)));
                }
                if !self.compatible(got, &Ty::Unknown) {
                    return None;
                }
                self.asserted_in(&Ty::Unknown, want, seen).map(|read| Asserted::Erased(Box::new(read)))
            }
            // A witness view (such as Effect's `Primitive`) asserted to a
            // sum (such as a demoted `Exit`) whose underlying runtime object
            // may implement both: prefer a direct narrowing member when one
            // fits (e.g. `Failure<unknown, unknown>` into demoted `Result`),
            // otherwise erase through `unknown`.
            (Ty::Iface(view) | Ty::Shape(view), Ty::Sum(_))
                if (matches!(got, Ty::Iface(_))
                    || matches!(got, Ty::Shape(s) if self.can_view_interface(*s)))
                    && self.compatible(got, &Ty::Unknown)
                    && self.asserted_in(&Ty::Unknown, want, seen).is_some() =>
            {
                if let Some(direct) = self.unique_narrowing_member(got, *view, want, seen) {
                    Some(Asserted::Into(direct, Box::new(Asserted::Widened)))
                } else {
                    if let Ty::Shape(s) = got {
                        self.viewed.borrow_mut().insert(*s);
                    }
                    self.asserted_in(&Ty::Unknown, want, seen)
                        .map(|read| Asserted::Erased(Box::new(read)))
                }
            }
            // An iterable/generator asserted to a `Set`: materialised by
            // draining the generator into a fresh `Set` in `build/expr.rs`.
            (Ty::Gen(a, ..), Ty::Set(b)) if self.compatible(a, b) => Some(Asserted::Widened),
            // A promise has nothing to test until it settles, so the test is
            // made where it is awaited: the pair is a value view, which every
            // read of a promise of the asserted type already asks about.
            (Ty::Promise(g), Ty::Promise(w)) => {
                self.asserted_in(g, w, seen)?;
                if !self.type_level {
                    self.a.value_views.write().unwrap().insert((ValueProducer::Promise, (**g).clone(), (**w).clone()));
                }
                Some(Asserted::Settled)
            }
            (Ty::AsyncGen(g), Ty::AsyncGen(w)) => {
                self.asserted_in(g, w, seen)?;
                if !self.type_level {
                    self.a.value_views.write().unwrap().insert((ValueProducer::Promise, (**g).clone(), (**w).clone()));
                    self.a.generator_views.write().unwrap().insert(((**g).clone(), (**w).clone()));
                }
                Some(Asserted::Settled)
            }
            // A generator/iterator whose yielded/returned values are narrowed
            // on consumption: record the generator value view so each step
            // reads through `read_asserted`.
            (Ty::Gen(gy, gr, gs), Ty::Gen(wy, wr, ws)) => {
                self.asserted_in(gy, wy, seen)?;
                if **wr != Ty::Void && **gr != Ty::Never {
                    self.asserted_in(gr, wr, seen)?;
                }
                if !matches!(**gs, Ty::Any | Ty::Unknown | Ty::Void) && **ws != Ty::Never {
                    self.asserted_in(ws, gs, seen)?;
                }
                if !self.type_level {
                    let mut vv = self.a.value_views.write().unwrap();
                    if gy != wy && **gy != Ty::Never && **gy != Ty::Void {
                        vv.insert((ValueProducer::Generator, (**gy).clone(), (**wy).clone()));
                    }
                    if gr != wr && **gr != Ty::Never && **gr != Ty::Void && **wr != Ty::Void {
                        vv.insert((ValueProducer::Generator, (**gr).clone(), (**wr).clone()));
                    }
                    if ws != gs && **ws != Ty::Never && **ws != Ty::Void && **gs != Ty::Void {
                        vv.insert((ValueProducer::Generator, (**ws).clone(), (**gs).clone()));
                    }
                }
                Some(Asserted::Settled)
            }
            // An `object`, whose described box may hold what the asserted
            // type reads: it is asked as the `unknown` it is a part of,
            // which knows what each boxed type answers.
            (Ty::Sum(_), _)
                if self.members_of(got).contains(&Ty::Described)
                    && self.compatible(got, &Ty::Unknown)
                    && self.asserted_in(&Ty::Unknown, want, seen).is_some() =>
            {
                self.asserted_in(&Ty::Unknown, want, seen).map(|read| Asserted::Erased(Box::new(read)))
            }
            // A function asserted to another signature, `f as (url: string) =>
            // R` over one that takes a flag as well and answers more. The
            // adapter between the two reads each argument and the answer as an
            // assertion reads them, and hands a parameter the call left off
            // `undefined`, so what is asserted is tested where each is read.
            (Ty::Fn(g), Ty::Fn(w))
                if !g.construct && !w.construct && !g.any && !w.any
                    && !matches!(g.arguments().rest_type().map(Ty::inner), Some(Ty::Sum(_)))
                    && !matches!(w.arguments().rest_type().map(Ty::inner), Some(Ty::Sum(_)))
                    && (w.unbounded_rest() || g.required_count() <= w.positional_count())
                    && (0..g.positional_count().max(w.positional_count())).all(|i| {
                        match (g.argument_type(i), w.argument_type(i)) {
                            (Some(from), Some(to)) => self.compatible(&to, &from) || self.asserted_in(&to, &from, seen).is_some(),
                            _ => true,
                        }
                    })
                    && (w.ret == Ty::Void || self.compatible(&g.ret, &w.ret) || self.asserted_in(&g.ret, &w.ret, seen).is_some()) =>
            {
                Some(Asserted::Widened)
            }
            // A builtin surface asserted to an all-optional probe shape
            // (e.g. `Uint8Array as { fromBase64?: ... }`,
            // `globalThis as { Buffer?: ...; process?: ... }`): lowered to an
            // object/view with all optional fields absent. Genuinely compatible
            // module witnesses are already handled by `compatible(got, want)`
            // in `asserted_in` above.
            (Ty::Module(crate::loader::Dep::Builtin(_)), Ty::Shape(s) | Ty::Iface(s))
                if self.a.shapes.get(*s as usize).is_some_and(|sh| {
                    !sh.fields.is_empty() && sh.fields.iter().all(|f| f.optional || f.ty.is_opt())
                }) =>
            {
                Some(Asserted::Empty)
            }
            // A single arm shape/interface asserted into a discriminated union
            // (e.g. `Success<A, E> as Result<A, never>`): match the arm carrying
            // the same discriminant and assert into that arm; if it is a
            // witness view with no matching discriminant (e.g. `Primitive` as
            // `Exit`), erase through `unknown`.
            (Ty::Shape(i) | Ty::Iface(i), Ty::Union(u)) => {
                let info = &self.a.unions[*u as usize];
                let tag = info.tag.clone();
                let numeric = info.numeric;
                let members = info.members.clone();
                let layout = FieldOwner::Shape(*i);
                let says = self
                    .a
                    .unions
                    .iter()
                    .filter(|other| other.tag == tag && other.numeric == numeric)
                    .find_map(|other| {
                        other.members.iter().find(|(_, mo)| *mo == layout).map(|(l, _)| l.as_str())
                    });
                let arm_tag = says
                    .map(|s| s.to_string())
                    .or_else(|| {
                        self.a
                            .shapes
                            .get(*i as usize)
                            .and_then(|sh| sh.field(&tag))
                            .and_then(|(_, f)| crate::infer::tag_literal_matching(&f.ty, numeric))
                    })
                    .or_else(|| {
                        self.a
                            .shape_tags
                            .get(&(*i, tag.clone()))
                            .filter(|_| {
                                self.a
                                    .shapes
                                    .get(*i as usize)
                                    .and_then(|sh| sh.field(&tag))
                                    .is_some_and(|(_, f)| numeric == matches!(f.ty, Ty::Num | Ty::NumSet(_)))
                            })
                            .cloned()
                    });
                let direct = members.into_iter().find_map(|(lit, owner)| {
                    if arm_tag.as_deref() != Some(lit.as_str()) {
                        return None;
                    }
                    let arm_ty = self.a.member_ty(&owner);
                    self.asserted_in(got, &arm_ty, seen).map(|read| Asserted::Into(arm_ty, Box::new(read)))
                });
                if direct.is_some() {
                    direct
                } else if (matches!(got, Ty::Iface(_))
                    || matches!(got, Ty::Shape(s) if self.can_view_interface(*s)))
                    && self.compatible(got, &Ty::Unknown)
                {
                    let read = self.asserted_in(&Ty::Unknown, want, seen)?;
                    if let Ty::Shape(s) = got {
                        self.viewed.borrow_mut().insert(*s);
                    }
                    Some(Asserted::Erased(Box::new(read)))
                } else {
                    None
                }
            }
            (Ty::Class(c), Ty::Union(u)) => {
                if self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
                    && self.compatible(got, &Ty::Unknown)
                {
                    let read = self.asserted_in(&Ty::Unknown, want, seen)?;
                    return Some(Asserted::Erased(Box::new(read)));
                }
                let info = &self.a.unions[*u as usize];
                let tag = info.tag.clone();
                let numeric = info.numeric;
                let members = info.members.clone();
                let class_tag = self
                    .a
                    .data_member(got, &tag)
                    .and_then(|t| crate::infer::tag_literal_matching(&t, numeric));
                members.into_iter().find_map(|(lit, owner)| {
                    if class_tag.as_deref().is_some_and(|t| t != lit.as_str()) {
                        return None;
                    }
                    let arm_ty = self.a.member_ty(&owner);
                    self.asserted_in(got, &arm_ty, seen).map(|read| Asserted::Into(arm_ty, Box::new(read)))
                })
            }
            // A value read as one member of a tagged type, `f as Handler`
            // where the handler is one arm of a union of signatures: the
            // member it reads as is the one it goes under. Prefer a direct
            // match over an `Erased` fallback so concrete arms (e.g. `SomeImpl`
            // into `Sum([Iface(None), Iface(Some)])`) always pick their own arm.
            (g, Ty::Sum(_)) if !matches!(g, Ty::Sum(_) | Ty::Union(_) | Ty::Unknown | Ty::Any | Ty::Described) => {
                let mut fallback = None;
                let candidates: Vec<Ty> = self
                    .members_of(want)
                    .into_iter()
                    .filter(|member| !matches!(member, Ty::Described | Ty::Null | Ty::Undef))
                    // A class whose literal discriminant names another arm is
                    // never read as this one, however it would be erased into
                    // it: `FailureImpl` under `Success<never, undefined> |
                    // Failure<never, undefined>` is the `Failure`.
                    .filter(|member| self.a.class_discriminants(g, member) != Some(false))
                    .collect();
                // An arm the class's discriminants name outright comes first.
                let named = candidates.iter().position(|m| self.a.class_discriminants(g, m) == Some(true));
                if let Ty::Class(c) = g
                    && self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
                    && candidates.len() > 1
                    && named.is_none()
                    && self.compatible(g, &Ty::Unknown)
                    && let Some(read) = self.asserted_in(&Ty::Unknown, want, seen)
                {
                    return Some(Asserted::Erased(Box::new(read)));
                }
                let ordered = named.into_iter().map(|i| candidates[i].clone())
                    .chain(candidates.iter().enumerate().filter(|(i, _)| Some(*i) != named).map(|(_, m)| m.clone()));
                for member in ordered {
                    if let Some(read) = self.asserted_in(g, &member, seen) {
                        if !matches!(read, Asserted::Erased(_)) {
                            return Some(Asserted::Into(member, Box::new(read)));
                        }
                        if fallback.is_none() {
                            fallback = Some(Asserted::Into(member, Box::new(read)));
                        }
                    }
                }
                fallback
            }
            (Ty::Sum(_) | Ty::Union(_), _) => {
                let members: Vec<(Ty, Asserted)> = self.members_of(got).into_iter()
                    .filter(|member| !matches!(member, Ty::Described | Ty::Null | Ty::Undef))
                    .filter_map(|member| self.asserted_in(&member, want, seen).map(|read| (member, read)))
                    .collect();
                (!members.is_empty()).then_some(Asserted::Members(members))
            }
            // A class, layout, or untyped record asserted to a view whose fields
            // narrow what the object holds (e.g. `Error` as `{ code?: string }`
            // when `Error.code` widened to `unknown`, or `Record<PropertyKey, any>`
            // into a struct): the witness getter checks each narrowed field on read.
            (Ty::Class(_) | Ty::Shape(_) | Ty::Iface(_) | Ty::Dict(_), Ty::Shape(_) | Ty::Iface(_))
                if self.narrowing_view_in(got, want, seen) =>
            {
                Some(Asserted::Widened)
            }
            // A view (or layout promoted to one) downcast to a sub-interface or
            // narrower layout whose values flow into it: erase to `unknown` and
            // read the concrete object behind the view at `want`.
            (Ty::Iface(_) | Ty::Shape(_), Ty::Shape(_) | Ty::Iface(_))
                if !self.rebrand(got, want) && self.compatible(want, got) =>
            {
                if let Ty::Shape(v) = got {
                    if self.no_views
                        || (!self.a.viewed.contains(v)
                            && self.a.union_shapes.contains(v)
                            && !self.can_demote_union_shape(*v))
                        || self.a.shapes.get(*v as usize).is_none_or(|sh| {
                            sh.fields.is_empty()
                                || sh.null_proto
                                || sh.name.as_deref().is_some_and(|name| name.starts_with("@rec "))
                        })
                    {
                        return None;
                    }
                    self.viewed.borrow_mut().insert(*v);
                }
                if !self.compatible(got, &Ty::Unknown) {
                    return None;
                }
                self.asserted_in(&Ty::Unknown, want, seen).map(|read| Asserted::Erased(Box::new(read)))
            }
            // An `Error` instance asserted to a shape/interface extending
            // `Error` (e.g. `ServiceNotFoundError` after `Object.assign` /
            // `Object.defineProperty`): native `Error` fields match and extra
            // properties are read via `ts_error_get_prop`.
            (Ty::Class(c), Ty::Shape(s) | Ty::Iface(s))
                if c == "Error"
                    && self.a.shapes.get(*s as usize).is_some_and(|sh| {
                        !sh.fields.is_empty()
                            && sh.fields.iter().all(|wf| {
                                if let Some(t) = self.a.data_member(got, &wf.name) {
                                    self.compatible(&t, &wf.ty) || self.asserted_in(&t, &wf.ty, seen).is_some()
                                } else if let Some(sig) = self.a.bound_method(got, &wf.name) {
                                    let mt = Ty::Fn(Arc::new(sig));
                                    self.compatible(&mt, &wf.ty) || self.asserted_in(&mt, &wf.ty, seen).is_some()
                                } else {
                                    !matches!(wf.ty.inner(), Ty::Fn(_))
                                        && (wf.optional
                                            || wf.ty.is_opt()
                                            || self.asserted_in(&Ty::Unknown, &wf.ty, seen).is_some())
                                }
                            })
                    }) =>
            {
                Some(Asserted::Widened)
            }
            // An object, layout, collection, or union asserted to a structural
            // interface (e.g. `if (isHash(self)) (self as Hash)[symbol]()`):
            // erase through `unknown` so the interface witness dispatches via
            // `described` at runtime.
            (
                Ty::Shape(_)
                | Ty::Iface(_)
                | Ty::Class(_)
                | Ty::Map(..)
                | Ty::Set(_)
                | Ty::Array(_)
                | Ty::ArrayMin(..)
                | Ty::OpenTuple(_)
                | Ty::Tuple(_)
                | Ty::Dict(_),
                Ty::Iface(_) | Ty::Shape(_),
            ) if (matches!(want, Ty::Iface(_))
                || matches!(want, Ty::Shape(w) if self.can_view_interface(*w)))
                && !self.rebrand(got, want)
                && !self.contradicts_literal_discriminant(got, want)
                && self.compatible(got, &Ty::Unknown)
                && self.asserted_in(&Ty::Unknown, want, seen).is_some() =>
            {
                if let Ty::Shape(w) = want {
                    self.viewed.borrow_mut().insert(*w);
                }
                if let Ty::Shape(g) = got
                    && self.can_view_interface(*g)
                {
                    self.viewed.borrow_mut().insert(*g);
                }
                self.asserted_in(&Ty::Unknown, want, seen).map(|read| Asserted::Erased(Box::new(read)))
            }
            // A view (or interface shape before `apply_views`) whose underlying
            // runtime object may be an instance of `Class` (e.g. `Fiber<A, E>`
            // as `FiberImpl<A, E>` where `FiberImpl` has a single self-erased
            // layout `FiberImpl$unknown.unknown`): erase through `unknown` and
            // check the class tag at runtime.
            (Ty::Iface(_) | Ty::Shape(_), Ty::Class(_))
                if self.narrowing_view_in(want, got, seen)
                    && self.compatible(got, &Ty::Unknown)
                    && self.asserted_in(&Ty::Unknown, want, seen).is_some() =>
            {
                if let Ty::Shape(g) = got
                    && self.can_view_interface(*g)
                {
                    self.viewed.borrow_mut().insert(*g);
                }
                self.asserted_in(&Ty::Unknown, want, seen).map(|read| Asserted::Erased(Box::new(read)))
            }
            // A view whose runtime object may be a function (e.g. Effect's
            // `Context.Service` / `Reference` wrapping `KeyClass`) asserted to
            // a function signature: erase through `unknown` and unbox.
            (Ty::Iface(_), Ty::Fn(_))
                if self.compatible(got, &Ty::Unknown)
                    && self.asserted_in(&Ty::Unknown, want, seen).is_some() =>
            {
                self.asserted_in(&Ty::Unknown, want, seen).map(|read| Asserted::Erased(Box::new(read)))
            }
            _ => None,
        }
    }

    fn record_unboxed_producer_views(&self, want: &Ty, seen: &mut FxHashSet<(Ty, Ty)>) {
        match want.inner() {
            Ty::Sum(_) => {
                for member in self.members_of(want.inner()) {
                    if !matches!(member.inner(), Ty::Sum(_)) {
                        self.record_unboxed_producer_views(&member, seen);
                    }
                }
            }
            Ty::Promise(w) | Ty::AsyncGen(w) | Ty::ReadableStream(w) => {
                let is_async_gen = matches!(want.inner(), Ty::AsyncGen(_));
                for boxed in &self.a.described {
                    let g = match (want.inner(), boxed) {
                        (Ty::Promise(_), Ty::Promise(g))
                        | (Ty::AsyncGen(_), Ty::AsyncGen(g))
                        | (Ty::ReadableStream(_), Ty::ReadableStream(g)) => g,
                        _ => continue,
                    };
                    if g == w {
                        continue;
                    }
                    if matches!(**g, Ty::Unknown | Ty::Any) || self.asserted_in(g, w, seen).is_some() {
                        self.a
                            .value_views
                            .write()
                            .unwrap()
                            .insert((ValueProducer::Promise, (**g).clone(), (**w).clone()));
                        if is_async_gen {
                            self.a
                                .generator_views
                                .write()
                                .unwrap()
                                .insert(((**g).clone(), (**w).clone()));
                        }
                    }
                }
            }
            Ty::Gen(wy, wr, ws) => {
                for boxed in &self.a.described {
                    let Ty::Gen(gy, gr, gs) = boxed else { continue };
                    for (from, to, skip_void_to) in [(gy, wy, false), (gr, wr, true), (ws, gs, true)] {
                        if from != to
                            && **from != Ty::Never
                            && **from != Ty::Void
                            && (!skip_void_to || **to != Ty::Void)
                            && (matches!(**from, Ty::Unknown | Ty::Any)
                                || self.asserted_in(from, to, seen).is_some())
                        {
                            self.a
                                .value_views
                                .write()
                                .unwrap()
                                .insert((ValueProducer::Generator, (**from).clone(), (**to).clone()));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// The one of these types every one of them takes, which is what a
    /// store through a key naming several properties has to be: `tsc` asks
    /// for the intersection of their types, and among types that are held
    /// it is the narrowest of them or there is none.
    pub fn taken_by_all(&self, types: &[Ty]) -> Option<Ty> {
        types.iter().find(|one| types.iter().all(|other| *one == other || self.compatible(one, other))).cloned()
    }

    /// The types a tagged value holds one of: a sum's members, and the
    /// layouts a discriminated union tells apart.
    fn members_of(&self, tagged: &Ty) -> Vec<Ty> {
        match tagged {
            Ty::Union(union) => self.a.unions.get(*union as usize).map_or_else(Vec::new, |info| {
                info.members.iter().map(|(_, owner)| self.a.member_ty(owner)).collect()
            }),
            other => self.a.tagged_members(other).unwrap_or_default(),
        }
    }

    /// Whether the asserted type is what a tagged value's tag says it holds:
    /// a member of a sum, or one of the shapes an `unknown` is.
    fn tag_names(&self, got: &Ty, want: &Ty) -> bool {
        let held = got.inner();
        let reads = *held == Ty::Unknown && self.a.reads_from_unknown(want);
        (matches!(held, Ty::Sum(_) | Ty::Unknown) && (self.a.tagged_member_of(held, want).is_some() || reads))
            // A record of `unknown`s, which is what `"k" in u` leaves an
            // `unknown` as, read at a layout the way the `unknown` would
            // have been.
            || (matches!(held, Ty::Dict(v) if matches!(**v, Ty::Unknown | Ty::Any))
                && !matches!(want.inner(), Ty::Dict(_))
                && self.a.reads_from_unknown(want))
            // `u as object`, and any sum of members `unknown` has: the tag
            // says which one is in there. The described box is one of them
            // whether or not the program boxes anything, a member no value
            // takes where it does not.
            || (*held == Ty::Unknown
                && self.a.tagged_members(want.inner()).is_some_and(|members| {
                    let within = self.a.tagged_members(&Ty::Unknown).unwrap_or_default();
                    members.iter().all(|member| *member == Ty::Described || within.contains(member))
                }))
            // And a sum with a member the box holds, `string | ArrayBuffer`:
            // each is tested for and read out as itself, which is
            // `unknown_as_sum`, a member the program never boxes is one no
            // value is, and a member no `unknown` holds, a layout of an
            // `ArrayBuffer` and two numbers, has no test and is passed over.
            // A value that is none of them stops the read.
            || (*held == Ty::Unknown
                && self.a.tagged_members(want.inner()).is_some_and(|members| {
                    let boxed: Vec<&Ty> = members.iter().filter(|member| crate::ty::boxable(member)).collect();
                    for member in &boxed {
                        self.compatible(member, &Ty::Unknown);
                    }
                    !boxed.is_empty()
                }))
    }

    /// `satisfies`, asked from the builder: whether a value of this type
    /// may be read through the view without a conversion of its own.
    pub(crate) fn satisfies_view(&self, got: &Ty, i: u32) -> bool {
        self.satisfies(got, i)
    }

    fn satisfies(&self, got: &Ty, i: u32) -> bool {
        self.satisfies_with(got, i, false)
    }

    fn member_for(&self, got: &Ty, name: &str) -> Option<Ty> {
        if let Some(t) = self.a.data_member(got, name) {
            return Some(t);
        }
        if let Ty::Fn(sig) = got.inner() {
            return self.a.fn_property_member(sig, name);
        }
        None
    }

    fn satisfies_with(&self, got: &Ty, i: u32, narrowing: bool) -> bool {
        self.satisfies_with_in(got, i, narrowing, &mut FxHashSet::default())
    }

    fn satisfies_with_in(
        &self,
        got: &Ty,
        i: u32,
        narrowing: bool,
        seen: &mut FxHashSet<(Ty, Ty)>,
    ) -> bool {
        self.satisfies_with_in_views(got, i, narrowing, seen, &mut FxHashSet::default())
    }

    fn satisfies_with_in_views(
        &self,
        got: &Ty,
        i: u32,
        narrowing: bool,
        seen: &mut FxHashSet<(Ty, Ty)>,
        view_seen: &mut FxHashSet<(Ty, Ty)>,
    ) -> bool {
        let Some(sh) = self.a.shapes.get(i as usize) else {
            return false;
        };
        if !discriminants_agree(self.a, got, &Ty::Iface(i)) {
            return false;
        }
        // One of node's modules where the type is wanted: a namespace holds
        // no state, so what it has to have is each method, as a function of
        // that name the method's own parameters can be handed to and whose
        // answer is the method's. The witness's entry is that call.
        if let Ty::Module(crate::loader::Dep::Builtin(module)) = got.inner() {
            return !narrowing && sh.fields.iter().all(|f| self.module_lacks(module, i, f).is_none());
        }
        if let Ty::Module(crate::loader::Dep::File(file)) = got.inner() {
            return !narrowing && sh.fields.iter().all(|f| self.file_module_lacks(*file, i, f).is_none());
        }
        // A type whose members are all optional is `tsc`'s weak type, and a
        // primitive or builtin object sharing none of its names is not one of
        // it: TS2559. Taken as one, `number | DOMPointInit` held its number as
        // a witness of the interface and `Buffer` / `Promise` matched options
        // bags like `SetKeepAliveOptions` / `ListenOptions` / `NetConnectOpts`.
        let weak_subject = matches!(
            got.inner().widen_lits(),
            Ty::Num | Ty::Str | Ty::Bool | Ty::BigInt | Ty::Symbol
        ) || crate::api::surface_of(&got.inner().widen_lits()).is_some();
        if !narrowing
            && weak_subject
            && !sh.fields.is_empty()
            && sh.index_value.is_none()
            && sh.fields.iter().all(|f| f.optional || f.ty.is_opt())
            && !sh.fields.iter().any(|f| self.declares(got, &f.name))
        {
            return false;
        }
        sh.fields
            .iter()
            .all(|f| self.satisfies_field_in_views(got, i, f, narrowing, seen, view_seen))
    }

    fn satisfies_field_in_views(
        &self,
        got: &Ty,
        i: u32,
        f: &Field,
        narrowing: bool,
        seen: &mut FxHashSet<(Ty, Ty)>,
        view_seen: &mut FxHashSet<(Ty, Ty)>,
    ) -> bool {
            let Ty::Fn(_) = f.ty.inner() else {
                // A data member is read and written through the witness's
                // table, so the value has to hold one of that name at a
                // type the member is in both directions: a write through
                // the view lands in the value's own slot.
                // One way, as the prefix rule reads a field: a write
                // through the view lands in the value's own slot, and what
                // that admits is the value's own type, which is what it
                // was refused for being wider than before there were views.
                return match self.member_for(got, &f.name) {
                    Some(t) => {
                        let direct = self.compatible(&t, &f.ty);
                        let ok = direct
                            || (narrowing
                                && (self.compatible(&f.ty, &t)
                                    || matches!(t, Ty::Void | Ty::Undef)
                                    || self.asserted_in(&t, &f.ty, seen).is_some()
                                    || self.narrowing_field_compatible(&t, &f.ty, seen, view_seen)));
                        if ok && !direct && narrowing && !self.type_level && !self.no_views && t != f.ty {
                            self.propagate_narrowing_views(&t, &f.ty, seen, view_seen);
                        }
                        ok
                    }
                    // Absent is `undefined`, which is node's answer for a
                    // name node has not got either and not for one a record
                    // leaves out of what node answers.
                    // A method under the name is a function there, which an
                    // optional `end?: boolean` is not: a stream is not a
                    // layout of options for having an `end`.
                    None => {
                        if let Ty::Dict(v) = got.inner()
                            && narrowing
                        {
                            if matches!(v.inner(), Ty::Unknown | Ty::Any) {
                                self.compatible(&f.ty, &Ty::Unknown)
                                    || f.ty.is_opt()
                                    || self.asserted_in(&Ty::Unknown, &f.ty, seen).is_some()
                            } else {
                                self.compatible(v, &f.ty)
                                    || (f.optional && self.compatible(&(**v).clone().opt(), &f.ty))
                                    || self.asserted_in(v, &f.ty, seen).is_some()
                                    || (f.optional && self.asserted_in(&(**v).clone().opt(), &f.ty, seen).is_some())
                            }
                        } else if let Ty::Dict(v) = got.inner()
                            && self.js_erased
                            && !narrowing
                        {
                            self.compatible(v, &f.ty)
                        } else if let Ty::Class(c) = got.inner()
                            && (narrowing || self.js_erased)
                            && self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
                        {
                            if narrowing {
                                self.compatible(&f.ty, &Ty::Unknown)
                                    || f.ty.is_opt()
                                    || self.asserted_in(&Ty::Unknown, &f.ty, seen).is_some()
                            } else {
                                self.compatible(&Ty::Unknown, &f.ty)
                            }
                        } else if let Ty::Class(c) = got.inner()
                            && self.js_erased
                            && !narrowing
                            && (crate::infer::class_rest_slot(self.a, c).is_some()
                                || self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some()))
                            && self.a.bound_method(got, &f.name).is_none()
                            && (self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
                                || self.a.shapes[i as usize].fields.iter().any(|sf| {
                                    self.a.data_member(got, &sf.name).is_some()
                                        || self.a.bound_method(got, &sf.name).is_some()
                                }))
                        {
                            true
                        } else {
                            (!narrowing
                                || self.a.shapes[i as usize].fields.iter().any(|sf| {
                                    self.member_for(got, &sf.name).is_some()
                                        || self.a.bound_method(got, &sf.name).is_some()
                                }))
                                && (f.ty.is_opt() || f.ty == Ty::Unknown)
                                && !crate::api::record::omits(&self.a.shapes, got, &f.name)
                                && (f.ty == Ty::Unknown || self.a.bound_method(got, &f.name).is_none())
                        }
                    }
                };
            };
            if let Some(held) = self.member_for(got, &f.name)
                && matches!(held.inner(), Ty::Fn(_))
            {
                let direct_fn = self.compatible(&held, &f.ty);
                let ok = direct_fn
                    || (narrowing
                        && (self.compatible(&f.ty, &held)
                            || self.asserted_in(&held, &f.ty, seen).is_some()));
                if ok
                    && !direct_fn
                    && narrowing
                    && !self.type_level
                    && !self.no_views
                    && let (Ty::Fn(g_fn), Ty::Fn(w_fn)) = (held.inner(), f.ty.inner())
                    && g_fn.ret != w_fn.ret
                    && !self.compatible(&g_fn.ret, &w_fn.ret)
                {
                    self.propagate_narrowing_views(&g_fn.ret, &w_fn.ret, seen, view_seen);
                }
                return ok;
            }
            match self.a.bound_method(got, &f.name) {
                Some(sig) => {
                    let mt = Ty::Fn(Arc::new(sig));
                    self.compatible(&mt, f.ty.inner())
                        || (narrowing && self.asserted_in(&mt, f.ty.inner(), seen).is_some())
                }
                // A member the interface declared optional need not be there,
                // which is the whole of what `flush?(): void` says. What it
                // does not say is that something else may stand under the
                // name: a field of function type is a member a witness slot
                // cannot hold, and calling it absent put a null in the slot
                // and skipped a `?.()` the value should have taken. The same
                // member declared required is already refused here, so this
                // only makes the two agree.
                None => (narrowing && self.member_for(got, &f.name) == Some(Ty::Unknown))
                    || ((narrowing || self.js_erased)
                        && matches!(got.inner(), Ty::Class(c) if self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())))
                    || (f.ty.is_opt()
                        && (!self.declares(got, &f.name)
                            || self.member_for(got, &f.name) == Some(Ty::Undef))),
            }
    }

    /// Why one of node's modules does not answer a member of a structural
    /// type, or `None` where it does: the member is a method, the module has
    /// a function of that name the method's parameters can be handed to, and
    /// what that answers is what the method answers. A method the type made
    /// optional may be one the module has none of.
    ///
    /// What the function answers is kept for the builder, which writes the
    /// call once the literal types the rule read are gone.
    pub(crate) fn module_lacks(&self, module: &str, view: u32, f: &Field) -> Option<String> {
        if let Some(sub) = crate::api::surface_name(&format!("{module}.{}", f.name)) {
            match f.ty.inner() {
                Ty::Iface(sub_view) => {
                    let Some(sh) = self.a.shapes.get(*sub_view as usize) else {
                        return Some(format!("`{module}.{}` has no layout to check", f.name));
                    };
                    return sh.fields.iter().find_map(|sf| self.module_lacks(sub, *sub_view, sf));
                }
                Ty::Shape(sub_view) => {
                    let sub_ty = Ty::Module(crate::loader::Dep::Builtin(sub));
                    if self.views(&sub_ty, *sub_view, false) {
                        return None;
                    }
                    if let Some(sh) = self.a.shapes.get(*sub_view as usize)
                        && let Some(why) = sh.fields.iter().find_map(|sf| self.module_lacks(sub, *sub_view, sf))
                    {
                        return Some(why);
                    }
                    return Some(format!(
                        "`{module}.{}` cannot be viewed as `{}`",
                        f.name,
                        self.a.show(&f.ty)
                    ));
                }
                _ => {}
            }
        }
        let Ty::Fn(method) = f.ty.inner() else {
            return Some(format!("`{}` is not a method, and a module stands in for the functions it has", f.name));
        };
        let Some(member) = crate::api::find(module, &f.name) else {
            return (!f.ty.is_opt()).then(|| format!("`{module}` has no `{}`", f.name));
        };
        match crate::api::typed::called_as(self.a, member, method) {
            Err(why) => Some(why),
            Ok(answer) if method.ret != Ty::Void && !self.compatible(&answer, &method.ret) => Some(format!(
                "`{module}.{}` answers a `{}` called that way, and the method a `{}`",
                f.name,
                self.a.show(&answer),
                self.a.show(&method.ret)
            )),
            Ok(answer) => {
                if !self.type_level {
                    self.a.module_methods.write().unwrap().insert((module.to_string(), view, f.name.clone()), answer);
                }
                None
            }
        }
    }

    pub(crate) fn file_module_lacks(
        &self,
        file: crate::loader::FileId,
        view: u32,
        f: &Field,
    ) -> Option<String> {
        let what = || {
            self.a
                .file_names
                .get(file as usize)
                .map(String::as_str)
                .unwrap_or("module")
        };
        if let Some(member) = self.a.file_module_members.get(&(file, view, f.name.clone())) {
            return match member {
                crate::infer::FileModuleMember::Builtin(m, mem) => {
                    self.file_module_builtin_lacks(m, mem, view, f)
                }
                crate::infer::FileModuleMember::Var(sym) => match self.a.var_ty.get(sym) {
                    Some(ty) if self.compatible(ty, &f.ty) => None,
                    Some(ty) => Some(format!(
                        "`{}.{}` has type `{}`, expected `{}`",
                        what(),
                        f.name,
                        self.a.show(ty),
                        self.a.show(&f.ty),
                    )),
                    None => Some(format!("`{}` has no typed `{}`", what(), f.name)),
                },
                crate::infer::FileModuleMember::Func(key) => match self.a.fns.get(key) {
                    Some(sig) => {
                        let ty = Ty::Fn(Arc::new(sig.as_value()));
                        if self.compatible(&ty, &f.ty) {
                            None
                        } else {
                            Some(format!(
                                "`{}.{}` has type `{}`, expected `{}`",
                                what(),
                                f.name,
                                self.a.show(&ty),
                                self.a.show(&f.ty),
                            ))
                        }
                    }
                    None => Some(format!("`{}` has no `{}`", what(), f.name)),
                },
            };
        }
        if let Some((m, mem)) = crate::infer::builtin_export(self.a, file, &f.name) {
            return self.file_module_builtin_lacks(m, &mem, view, f);
        }
        if let Some(e) = self.a.exports.get(file as usize).and_then(|m| m.get(&f.name)) {
            if let Some(sym) = e.var {
                return match self.a.var_ty.get(&sym) {
                    Some(ty) if self.compatible(ty, &f.ty) => None,
                    Some(ty) => Some(format!(
                        "`{}.{}` has type `{}`, expected `{}`",
                        what(),
                        f.name,
                        self.a.show(ty),
                        self.a.show(&f.ty),
                    )),
                    None => Some(format!("`{}` has no typed `{}`", what(), f.name)),
                };
            }
            if let Some(key) = &e.func {
                return match self.a.fns.get(key) {
                    Some(sig) => {
                        let ty = Ty::Fn(Arc::new(sig.as_value()));
                        if self.compatible(&ty, &f.ty) {
                            None
                        } else {
                            Some(format!(
                                "`{}.{}` has type `{}`, expected `{}`",
                                what(),
                                f.name,
                                self.a.show(&ty),
                                self.a.show(&f.ty),
                            ))
                        }
                    }
                    None => Some(format!("`{}` has no `{}`", what(), f.name)),
                };
            }
        }
        (!(f.optional || f.ty.is_opt())).then(|| format!("`{}` has no `{}`", what(), f.name))
    }

    fn file_module_builtin_lacks(
        &self,
        module: &str,
        member: &str,
        view: u32,
        f: &Field,
    ) -> Option<String> {
        if !matches!(f.ty.inner(), Ty::Fn(_)) {
            if crate::api::numeric_constant(module, member).is_some() {
                return if self.compatible(&Ty::Num, &f.ty) {
                    None
                } else {
                    Some(format!(
                        "`{module}.{member}` is `number`, expected `{}`",
                        self.a.show(&f.ty)
                    ))
                };
            }
            if let Some(entry) = crate::api::find(module, member)
                && entry.is_property
                && !entry.return_inferred
            {
                let ty = (entry.ret)(&Ty::Void);
                return if self.compatible(&ty, &f.ty) {
                    None
                } else {
                    Some(format!(
                        "`{module}.{member}` is `{}`, expected `{}`",
                        self.a.show(&ty),
                        self.a.show(&f.ty),
                    ))
                };
            }
        }
        if member == f.name {
            self.module_lacks(module, view, f)
        } else {
            let mut renamed = f.clone();
            renamed.name = member.to_string();
            self.module_lacks(module, view, &renamed)
        }
    }

    /// Whether a value declares anything at all under this name, in whatever
    /// shape. A method is what a witness slot holds; anything else there is a
    /// member the witness cannot reach and must not report as absent.
    fn declares(&self, got: &Ty, name: &str) -> bool {
        match got.inner() {
            Ty::Class(c) => self.a.classes.get(c).is_some_and(|ci| {
                ci.field(name).is_some()
                    || ci.getters.contains_key(name)
                    || ci.methods.contains_key(name)
                    || self.a.bound_methods.contains_key(&(c.clone(), name.to_string()))
                    || self.a.proto_slot(c, name).is_some()
            }),
            Ty::Shape(s) => self.a.shapes.get(*s as usize).is_some_and(|sh| sh.field(name).is_some()),
            Ty::Fn(sig) => static_named(self.a, sig, name)
                || sig.properties.and_then(|s| self.a.shapes.get(s as usize))
                    .is_some_and(|sh| sh.field(name).is_some()),
            other => crate::api::method(other, name).is_some(),
        }
    }

    /// Whether a value of `got` can sit in a slot declared `want` with the
    /// pointer reused rather than converted.
    ///
    /// Assignable is not enough. The rule above hands the same pointer to a
    /// reader that will release the slot the way its own declaration says, so
    /// the two have to be released the same way. `Record<string, ArgDef>` and
    /// a layout of the same names are assignable in both directions and are a
    /// hash table and a run of fields at run time: a slot declared as the one
    /// and holding the other called `ts_map_drop` on an object that was never
    /// a map, and the count of a record it freed went negative three
    /// statements later.
    pub(crate) fn same_slot(&self, got: &Ty, want: &Ty) -> bool {
        self.same_slot_in(got, want, &mut Seen::default())
    }

    fn same_slot_in(&self, got: &Ty, want: &Ty, seen: &mut Seen) -> bool {
        if got == want || matches!((got, want), (Ty::Any, Ty::Unknown) | (Ty::Unknown, Ty::Any)) {
            return true;
        }
        let (g, w) = (got.inner(), want.inner());
        if g == w {
            return got.is_opt() == want.is_opt() || (g.is_ptr() && w.is_ptr());
        }
        // `never` shares every slot, because nothing is ever in one. The
        // release a slot performs is on the value it holds, and a field typed
        // as the bottom holds none that a program produced: `Eff<never>` into
        // `Eff<A>` is what `Promise<never>` into `Promise<number>` already is
        // one arm down, where the pair falls through to `counting_ops` and
        // agrees. Only this direction; a value in a slot declared `never` is
        // refused by assignability before it reaches here.
        if *g == Ty::Never {
            return true;
        }
        match (g, w) {
            // A derived class in a base's slot is released through the vtable,
            // which is what that indirection is for.
            (Ty::Class(a), Ty::Class(b)) => {
                Infer::derives_from(self.a, a, b)
                    || Infer::derives_from(self.a, b, a)
                    || self.class_twins(a, b, seen)
            }
            // A layout the compiler wrote is released field by field, so what
            // one slot may hold is what walks the same fields. Two indices are
            // not two layouts: `instantiate` reserves a layout rather than
            // interning one, so two sets of arguments that produce the same
            // fields produce two of them, and `interface X extends decodeTo<A,
            // B> { readonly "Rebuild": X }` is that shape seventy-one times in
            // Effect's `Schema.ts`.
            (Ty::Shape(a), Ty::Shape(b)) => self.same_layout(*a, *b, seen),
            (Ty::Iface(a), Ty::Iface(b)) => a == b,
            // Two discriminated unions with the same tag field, numeric kind,
            // and 1-to-1 matching members of identical layout share the same
            // pointer slot and dispatch identically once each twin layout pair
            // is registered in `widened` for Perceus release and tag dispatch.
            (Ty::Union(u), Ty::Union(v)) => {
                let (Some(from), Some(to)) = (self.a.unions.get(*u as usize), self.a.unions.get(*v as usize)) else {
                    return false;
                };
                if from.tag != to.tag || from.numeric != to.numeric || from.members.len() != to.members.len() {
                    return false;
                }
                let mut pairs: Vec<(u32, u32)> = Vec::new();
                let ok = from.members.iter().all(|(lit, member)| match (member, to.member_of(lit)) {
                    (_, Some(target)) if *member == target => true,
                    (FieldOwner::Shape(a), Some(FieldOwner::Shape(b))) if self.same_layout(*a, b, seen) => {
                        if *a != b
                            && !self.a.shapes[*a as usize].iface
                            && !self.a.shapes[b as usize].iface
                        {
                            pairs.push((*a, b));
                        }
                        true
                    }
                    _ => false,
                });
                if ok && !self.type_level && !pairs.is_empty() {
                    let mut widened = self.widened.borrow_mut();
                    for (a, b) in pairs {
                        widened.insert((a, b));
                        widened.insert((b, a));
                    }
                }
                ok
            }
            // Two tagged sums with identical tag slots and coinductively
            // matching members (e.g. `Json` and `MutableJson`) share the exact
            // same runtime tag layout and reference-counting behaviour.
            (Ty::Sum(u), Ty::Sum(v)) => {
                let pair = ((*u).min(*v), (*u).max(*v));
                if seen.sums.contains(&pair) {
                    return true;
                }
                let (Some(sa), Some(sb)) = (
                    self.a.sums.get(*u as usize).and_then(|s| crate::ty::sum_slots(&s.members)),
                    self.a.sums.get(*v as usize).and_then(|s| crate::ty::sum_slots(&s.members)),
                ) else {
                    return false;
                };
                if sa.len() != sb.len() {
                    return false;
                }
                seen.sums.push(pair);
                let ok = sa.iter().zip(&sb).all(|((ta, sla, taga), (tb, slb, tagb))| {
                    if sla != slb || taga != tagb || !discriminants_agree(self.a, ta, tb) {
                        return false;
                    }
                    match (ta, tb) {
                        (Ty::Array(ea), Ty::Array(eb)) | (Ty::Dict(ea), Ty::Dict(eb)) => {
                            self.same_slot_in(ea, eb, seen)
                        }
                        _ => self.same_slot_in(ta, tb, seen),
                    }
                });
                seen.sums.pop();
                ok
            }
            // A function field with a `this` parameter shifts every subsequent
            // argument register by one relative to a plain function, so the two
            // never share a shape slot without an adapter or witness.
            (Ty::Fn(a), Ty::Fn(b)) => a.this_param.is_some() == b.this_param.is_some(),
            (
                Ty::Shape(_)
                | Ty::Iface(_)
                | Ty::Union(_)
                | Ty::Sum(_)
                | Ty::Tuple(_)
                | Ty::Unknown,
                _,
            )
            | (
                _,
                Ty::Shape(_)
                | Ty::Iface(_)
                | Ty::Union(_)
                | Ty::Sum(_)
                | Ty::Tuple(_)
                | Ty::Unknown,
            ) => false,
            // The rest the runtime counts, and which release a value needs is
            // decided by its own type rather than by what it holds. Literal
            // types widened first: a literal string is held exactly as a
            // string and a set of them exactly as one value of it, and
            // `counting_ops` names no pair for either, so without this
            // `{ kind: "x" }` read under `<const T>` shared no slot with the
            // `{ kind: string }` it is one of.
            _ => crate::own::table::counting_ops(&g.widen_lits()) == crate::own::table::counting_ops(&w.widen_lits()),
        }
    }

    /// Whether two classes are one generic class at two sets of type
    /// arguments, laid out the same: the same fields in the same order, each
    /// held as the same word, over bases that are the same or twins
    /// themselves. An object of one is then an object of the other, read,
    /// called and released through either name.
    ///
    /// The arguments have to relate one way or the other, as a method's
    /// parameters do, which is what keeps two unrelated instantiations that
    /// happen to lay out the same apart. Coinductive like `same_layout`,
    /// since a class may hold one of itself at other arguments.
    /// Two classes over one base that each add nothing but a constructor:
    /// node's `Gzip` and `Deflate`, which `tsc` takes for one another because
    /// they are one structure. The object of either is read as the other
    /// exactly, every field being the same slot and every member the same
    /// body, so a `Deflate` where a `Gzip` is declared crosses as itself.
    /// What still tells them apart is the object's own class, which is what
    /// `instanceof` and `constructor` read.
    fn class_siblings(&self, a: &str, b: &str) -> bool {
        let (Some(ca), Some(cb)) = (self.a.classes.get(a), self.a.classes.get(b)) else { return false };
        let Some(base) = ca.base.as_ref() else { return false };
        if cb.base.as_ref() != Some(base)
            || ca.polymorphic != cb.polymorphic
            || ca.vslots != cb.vslots
            || ca.presence_words != cb.presence_words
            || ca.open != cb.open
            || ca.fields.len() != cb.fields.len()
        {
            return false;
        }
        let fields = ca.fields.iter().zip(&cb.fields).all(|(f, g)| {
            f.name == g.name && f.optional == g.optional && f.repr == g.repr && f.ty == g.ty
        });
        let bodies = |x: &rustc_hash::FxHashMap<String, crate::infer::FnSig>, y: &rustc_hash::FxHashMap<String, crate::infer::FnSig>| {
            x.len() == y.len() && x.iter().all(|(n, s)| y.get(n).is_some_and(|t| t.ll_name == s.ll_name))
        };
        fields && bodies(&ca.methods, &cb.methods) && bodies(&ca.getters, &cb.getters) && bodies(&ca.setters, &cb.setters)
    }

    fn class_twins(&self, a: &str, b: &str, seen: &mut Seen) -> bool {
        if a == b {
            return true;
        }
        if self.class_siblings(a, b) {
            return true;
        }
        let pair = if a < b { (a.to_string(), b.to_string()) } else { (b.to_string(), a.to_string()) };
        if seen.classes.contains(&pair) {
            return true;
        }
        let (Some((generic, xs)), Some((other, ys))) = (self.a.class_origin.get(a), self.a.class_origin.get(b)) else {
            return false;
        };
        let (Some(ca), Some(cb)) = (self.a.classes.get(a), self.a.classes.get(b)) else { return false };
        if generic != other
            || xs.len() != ys.len()
            || ca.fields.len() != cb.fields.len()
            || ca.presence_words != cb.presence_words
            || ca.open != cb.open
            || ca.polymorphic != cb.polymorphic
            // Two instances of one declaration with no base have the slots
            // that declaration names, whichever of them has been flattened
            // yet: an instance not yet flattened has none, and a twin asked
            // before then was refused for it.
            || (ca.base.is_some() && ca.vslots != cb.vslots)
        {
            return false;
        }
        seen.classes.push(pair);
        // The arguments are types and nothing of theirs crosses here, so
        // the question about them is the one a conditional type asks.
        let types = TypeRelation { no_views: true, type_level: true, ..*self };
        let related = xs.iter().zip(ys).all(|(x, y)| {
            x == y || self.held_alike(x, y, seen) || types.compatible(x, y) || types.compatible(y, x)
        });
        let bases = match (&ca.base, &cb.base) {
            (None, None) => true,
            (Some(x), Some(y)) => self.class_twins(x, y, seen),
            _ => false,
        };
        let same = related
            && bases
            && ca.fields.iter().zip(&cb.fields).all(|(f, g)| {
                let phantom_contravariant = ca.is_abstract
                    && cb.is_abstract
                    && match (f.ty.inner(), g.ty.inner()) {
                        (Ty::Fn(fa), Ty::Fn(fb))
                            if !fa.rest
                                && !fb.rest
                                && fa.params.len() == 1
                                && fb.params.len() == 1
                                && fa.ret == Ty::Void
                                && fb.ret == Ty::Void =>
                        {
                            (matches!(fb.params[0].inner(), Ty::Unknown | Ty::Any)
                                && xs.iter().any(|x| *x == fa.params[0]))
                                || (matches!(fa.params[0].inner(), Ty::Unknown | Ty::Any)
                                    && ys.iter().any(|y| *y == fb.params[0]))
                        }
                        _ => false,
                    };
                f.name == g.name
                    && f.optional == g.optional
                    && f.repr == g.repr
                    && (self.held_alike(&f.ty, &g.ty, seen) || phantom_contravariant)
            });
        seen.classes.pop();
        same
    }

    /// Directional twin check: `sub` and `sup` are instantiations of the same
    /// generic class with identical layout, where each field is either
    /// `held_alike` or directionally covariant over pointer representations
    /// (`Class(s) -> Union(u)` or `Array(Class(s)) -> Array(Union(u))`).
    fn class_twins_into(&self, sub: &str, sup: &str, seen: &mut Seen) -> bool {
        if sub == sup || self.class_siblings(sub, sup) {
            return true;
        }
        let pair = (sub.to_string(), sup.to_string());
        if seen.classes.contains(&pair) {
            return true;
        }
        let (Some((generic, xs)), Some((other, ys))) = (self.a.class_origin.get(sub), self.a.class_origin.get(sup)) else {
            return false;
        };
        let (Some(ca), Some(cb)) = (self.a.classes.get(sub), self.a.classes.get(sup)) else {
            return false;
        };
        if generic != other
            || xs.len() != ys.len()
            || ca.fields.len() != cb.fields.len()
            || ca.presence_words != cb.presence_words
            || ca.open != cb.open
            || ca.polymorphic != cb.polymorphic
            || (ca.base.is_some() && ca.vslots != cb.vslots)
        {
            return false;
        }
        seen.classes.push(pair);
        let types = TypeRelation { no_views: true, type_level: true, ..*self };
        let related = xs.iter().zip(ys).all(|(x, y)| {
            x == y
                || self.held_alike(x, y, seen)
                || self.field_twins_into(x, y, seen)
                || types.compatible(x, y)
        });
        let bases = match (&ca.base, &cb.base) {
            (None, None) => true,
            (Some(x), Some(y)) => self.class_twins_into(x, y, seen),
            _ => false,
        };
        let same = related
            && bases
            && ca.fields.iter().zip(&cb.fields).all(|(f, g)| {
                f.name == g.name
                    && f.optional == g.optional
                    && f.repr == g.repr
                    && (self.held_alike(&f.ty, &g.ty, seen) || self.field_twins_into(&f.ty, &g.ty, seen))
            });
        seen.classes.pop();
        same
    }

    fn field_twins_into(&self, sub: &Ty, sup: &Ty, seen: &mut Seen) -> bool {
        if sub.nullish() != sup.nullish() {
            return false;
        }
        let union_all_ptrs = |u: u32| -> bool {
            self.a.unions.get(u as usize).is_some_and(|info| {
                !info.members.is_empty()
                    && info.members.iter().all(|(_, o)| self.a.member_ty(o).is_ptr())
            })
        };
        let class_in_union = |s: &str, u: u32, seen: &mut Seen| -> bool {
            if !union_all_ptrs(u) {
                return false;
            }
            self.a.unions[u as usize].members.iter().any(|(_, o)| match o {
                FieldOwner::Class(d) => d == s || self.class_twins_into(s, d, seen),
                _ => false,
            })
        };
        match (sub.inner(), sup.inner()) {
            (Ty::Class(s), Ty::Union(u)) => class_in_union(s, *u, seen),
            (Ty::Class(s), Ty::Class(d)) => self.class_twins_into(s, d, seen),
            (Ty::Union(u_sub), Ty::Union(u_sup)) => {
                union_all_ptrs(*u_sup)
                    && self.a.unions.get(*u_sub as usize).is_some_and(|info| {
                        !info.members.is_empty()
                            && info.members.iter().all(|(_, o)| match o {
                                FieldOwner::Class(s) => class_in_union(s, *u_sup, seen),
                                _ => false,
                            })
                    })
            }
            (Ty::Array(a), Ty::Array(b)) => {
                **a != Ty::Never && (self.held_alike(a, b, seen) || self.field_twins_into(a, b, seen))
            }
            _ => false,
        }
    }

    /// Whether two types stored inside an aliased `Map` or `Set` share the
    /// same runtime storage word and RC/hash semantics. Identical to
    /// `held_alike`, except distinct compatible `Ty::Iface` views (`TsIface*`,
    /// which share `ts_elem_iface` RC and `ts_iface_identity` hashing) are
    /// allowed and recorded in `Analysis::aliased_views` so `Callee::Bound`
    /// normalizes mismatched view IDs via `@ts.view.<id>`.
    fn collection_elem_compatible(&self, x: &Ty, y: &Ty) -> bool {
        if self.held_alike(x, y, &mut Seen::default()) {
            return true;
        }
        let mut aliases = Vec::new();
        if !self.held_alike_with_iface_alias(x, y, &mut Seen::default(), &mut aliases) {
            return false;
        }
        if !aliases.is_empty() {
            let mut set = self.a.aliased_views.write().unwrap();
            for (a, b) in aliases {
                set.insert(a);
                set.insert(b);
            }
        }
        true
    }

    fn held_alike_with_iface_alias(
        &self,
        x: &Ty,
        y: &Ty,
        seen: &mut Seen,
        aliases: &mut Vec<(u32, u32)>,
    ) -> bool {
        if self.held_alike(x, y, seen) {
            return true;
        }
        if x.nullish() != y.nullish() {
            return false;
        }
        match (x.inner(), y.inner()) {
            (Ty::Iface(a), Ty::Iface(b)) => {
                if a == b {
                    return true;
                }
                if self.compatible(x, y) {
                    aliases.push((*a, *b));
                    true
                } else {
                    false
                }
            }
            (Ty::Shape(a), Ty::Shape(b)) => {
                self.same_layout_with_iface_alias(*a, *b, seen, aliases)
            }
            (Ty::Array(a), Ty::Array(b))
            | (Ty::Dict(a), Ty::Dict(b))
            | (Ty::Set(a), Ty::Set(b)) => {
                **a != Ty::Never && self.held_alike_with_iface_alias(a, b, seen, aliases)
            }
            (Ty::Map(ak, av), Ty::Map(bk, bv)) => {
                **ak != Ty::Never
                    && **av != Ty::Never
                    && self.held_alike_with_iface_alias(ak, bk, seen, aliases)
                    && self.held_alike_with_iface_alias(av, bv, seen, aliases)
            }
            _ => false,
        }
    }

    fn same_layout_with_iface_alias(
        &self,
        a: u32,
        b: u32,
        seen: &mut Seen,
        aliases: &mut Vec<(u32, u32)>,
    ) -> bool {
        if a == b {
            return true;
        }
        let pair = if a < b { (a, b) } else { (b, a) };
        if seen.layouts.contains(&pair) {
            return true;
        }
        let (Some(sa), Some(sb)) = (self.a.shapes.get(a as usize), self.a.shapes.get(b as usize))
        else {
            return false;
        };
        if sa.fields.len() != sb.fields.len() || sa.iface != sb.iface {
            return false;
        }
        seen.layouts.push(pair);
        let numeric = |f: &Field| matches!(f.ty.inner(), Ty::Num | Ty::NumSet(_));
        let same = sa.fields.iter().zip(&sb.fields).all(|(x, y)| {
            x.name == y.name
                && (x.repr == y.repr || !(numeric(x) || numeric(y)))
                && self.held_alike_with_iface_alias(&x.ty, &y.ty, seen, aliases)
        });
        seen.layouts.pop();
        same
    }

    /// `held_alike` asked from outside, the builder picking the member of a
    /// union a value goes under when its classes are twins of the member's.
    pub(crate) fn same_word(&self, x: &Ty, y: &Ty) -> bool {
        self.held_alike(x, y, &mut Seen::default())
    }

    /// Whether two types are held as the same word with the same meaning, so
    /// a slot written as one is read as the other: stricter than
    /// `same_slot`, which asks only how a slot is released.
    fn held_alike(&self, x: &Ty, y: &Ty, seen: &mut Seen) -> bool {
        if x == y || matches!((x, y), (Ty::Any, Ty::Unknown) | (Ty::Unknown, Ty::Any)) {
            return true;
        }
        // `never` shares any pointer-shaped slot, because nothing is ever
        // stored in one and zero-initialized `null` is a valid no-op for RC
        // release: `FiberImpl<unknown, never>` into `FiberImpl<unknown, unknown>`.
        if *x == Ty::Never {
            return y.ll_held(crate::ty::Repr::F64) == "ptr";
        }
        if x.nullish() != y.nullish() {
            return false;
        }
        match (x.inner(), y.inner()) {
            (a, b) if a == b => true,
            (Ty::Class(a), Ty::Class(b)) => self.class_twins(a, b, seen),
            (Ty::Shape(a), Ty::Shape(b)) => self.same_layout(*a, *b, seen),
            (Ty::Iface(a), Ty::Iface(b)) => a == b,
            (Ty::Union(_), Ty::Union(_)) => self.same_slot_in(x.inner(), y.inner(), seen),
            (Ty::Array(a), Ty::Array(b))
            | (Ty::Dict(a), Ty::Dict(b))
            | (Ty::Set(a), Ty::Set(b)) => **a != Ty::Never && self.held_alike(a, b, seen),
            (Ty::Promise(a), Ty::Promise(b)) => self.held_alike(a, b, seen),
            (Ty::Map(ak, av), Ty::Map(bk, bv)) => {
                **ak != Ty::Never
                    && **av != Ty::Never
                    && self.held_alike(ak, bk, seen)
                    && self.held_alike(av, bv, seen)
            }
            (Ty::Fn(f), Ty::Fn(g)) => {
                // Covariant phantom variance markers `(_: never) => T` cannot
                // be invoked and share the exact same `TsClosure*` slot and RC.
                (f.params.contains(&Ty::Never) && g.params.contains(&Ty::Never))
                    || (f.params.len() == g.params.len()
                        && crate::ty::fn_abi_same(f, g, self.a.target)
                        && crate::ty::fn_abi_same(g, f, self.a.target)
                        && f.params.iter().zip(&g.params).all(|(p, q)| self.held_alike(p, q, seen))
                        && self.held_alike(&f.ret, &g.ret, seen))
            }
            // Two unions are one word where each member is held as the other's
            // at the same tag and in the same slot, which is what a handler
            // union naming one generic's instances at other arguments is.
            (Ty::Sum(u), Ty::Sum(v)) => {
                let pair = ((*u).min(*v), (*u).max(*v));
                if seen.sums.contains(&pair) {
                    return true;
                }
                match (self.a.tagged_slots(x.inner()), self.a.tagged_slots(y.inner())) {
                    (Some(xs), Some(ys)) if xs.len() == ys.len() => {
                        seen.sums.push(pair);
                        let ok = xs.iter().zip(&ys).all(|((a, sa, ta), (b, sb, tb))| {
                            sa == sb
                                && ta == tb
                                && discriminants_agree(self.a, a, b)
                                && self.held_alike(a, b, seen)
                        });
                        seen.sums.pop();
                        ok
                    }
                    _ => false,
                }
            }
            // A literal is held as its primitive is.
            (a, b) => a.widen_lits() == b.widen_lits(),
        }
    }

    /// Whether two layouts hold the same things in the same places, so a value
    /// of one is released correctly through a slot typed as the other.
    ///
    /// Coinductive, because each of them may hold itself: the pair is assumed
    /// equal while the walk is deciding it, which is the assumption
    /// assignability already makes for a layout that holds itself. Without it
    /// `X` whose `Rebuild` is `X` against a base whose `Rebuild` is the base
    /// does not terminate.
    ///
    /// The names and the order are part of it, the fields being sorted into
    /// one canonical order before a layout is interned, so equal lists mean
    /// equal offsets and the same release either way round.
    fn same_layout(&self, a: u32, b: u32, seen: &mut Seen) -> bool {
        if a == b {
            return true;
        }
        let pair = if a < b { (a, b) } else { (b, a) };
        if seen.layouts.contains(&pair) {
            return true;
        }
        let (Some(sa), Some(sb)) = (self.a.shapes.get(a as usize), self.a.shapes.get(b as usize))
        else {
            return false;
        };
        if sa.fields.len() != sb.fields.len() || sa.iface != sb.iface {
            return false;
        }
        seen.layouts.push(pair);
        // A representation is a number's: `Repr` picks between an integer and
        // a double and nothing else reads it, so two layouts whose string
        // fields were interned under different ones are still the same bytes.
        // `intern_layout` keys on the name, the type and whether the field is
        // optional for the same reason, and a record interned under its own
        // name pins every field to `Repr::F64` where a type literal does not.
        let numeric = |f: &Field| matches!(f.ty.inner(), Ty::Num | Ty::NumSet(_));
        let same = sa.fields.iter().zip(&sb.fields).all(|(x, y)| {
            x.name == y.name
                && (x.repr == y.repr || !(numeric(x) || numeric(y)))
                && match (x.ty.inner(), y.ty.inner()) {
                    (Ty::Shape(i), Ty::Shape(j)) => {
                        x.ty.is_opt() == y.ty.is_opt() && self.same_layout(*i, *j, seen)
                    }
                    (Ty::Iface(i), Ty::Iface(j)) => x.ty.is_opt() == y.ty.is_opt() && i == j,
                    _ => self.same_slot_in(&x.ty, &y.ty, seen),
                }
        });
        seen.layouts.pop();
        same
    }
}

/// The pairs `same_layout` and `class_twins` are assuming equal while they
/// decide them. One set for both, because a class may hold a layout that
/// holds the class: `WritableState<W>` holds a `WriteHooks<W>` whose fields
/// name the stream that holds the state, and two sets each restarted at the
/// crossing never close that cycle.
#[derive(Default)]
struct Seen {
    classes: Vec<(String, String)>,
    layouts: Vec<(u32, u32)>,
    sums: Vec<(u32, u32)>,
}

/// One step of reading a value at the type an assertion names.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Asserted {
    /// What an assignment does: the asserted type takes the value as it is.
    Widened,
    /// The same bits under a narrower name, a primitive read as literals of
    /// it. Nothing is tested, a literal being held as its primitive is.
    Renamed,
    /// The member a tagged value holds, which its tag is asked for.
    Tagged,
    /// A class read as one under it, which `instanceof` is asked for. The
    /// name is the class the test starts from.
    Instance(String),
    /// What a view is of, read from there: the value behind it as the
    /// tagged word every value is, and that word's own reading.
    Erased(Box<Asserted>),
    /// An absence asserted away: the value is tested, then its payload read.
    Present(Box<Asserted>),
    /// An absence kept, and the payload read where there is one.
    Optional(Box<Asserted>),
    /// The members of a tagged value the asserted type takes, and how each
    /// is read from there. A value holding any other member stops.
    Members(Vec<(Ty, Asserted)>),
    /// Each element of an array and each value of a record.
    Each(Box<Asserted>),
    /// An array read as a tuple: long enough for the positions that have to
    /// be there, and each of those read as its own position's type. The
    /// tuple is made of what was read, as one read out of an `unknown` is.
    Positions(Vec<Asserted>),
    /// What a promise settles with, read where it is awaited.
    Settled,
    /// The value read as this member of a tagged type, and put under it.
    Into(Ty, Box<Asserted>),
    /// A builtin surface asserted to an all-optional probe shape/interface:
    /// lowered to an empty object or empty witness with all optional fields
    /// absent.
    Empty,
}

impl Asserted {
    /// Whether the reading is more than one conversion or one tag test,
    /// which an assertion made before there was this rule and still makes.
    pub fn composite(&self) -> bool {
        match self {
            Asserted::Widened | Asserted::Renamed | Asserted::Tagged => false,
            Asserted::Present(payload) | Asserted::Optional(payload) => payload.composite(),
            Asserted::Instance(_)
            | Asserted::Erased(_)
            | Asserted::Members(_)
            | Asserted::Each(_)
            | Asserted::Positions(_)
            | Asserted::Settled
            | Asserted::Into(..)
            | Asserted::Empty => true,
        }
    }
}

/// Whether `want` is `got` with a primitive narrowed to literals of it, at
/// any depth: `string | undefined` as `"sha1" | "sha512" | undefined`,
/// `Record<string, string>` as `Record<string, PeerKind>`. A literal is held
/// as its primitive is, so the assertion reads the same bits, which is the
/// part of `tsc`'s comparability that needs no conversion.
pub(crate) fn literal_narrowing(got: &Ty, want: &Ty) -> bool {
    if got == want {
        return true;
    }
    match (got, want) {
        (g, w) if g.is_str() && w.is_str() => true,
        (g, w) if g.is_num() && w.is_num() => true,
        (g, w) if g.is_bool() && w.is_bool() => true,
        (Ty::Opt(g, gn), Ty::Opt(w, wn)) => gn == wn && literal_narrowing(g, w),
        (Ty::Array(g), Ty::Array(w)) | (Ty::Dict(g), Ty::Dict(w)) | (Ty::Promise(g), Ty::Promise(w)) => {
            literal_narrowing(g, w)
        }
        (Ty::Map(gk, gv), Ty::Map(wk, wv)) => literal_narrowing(gk, wk) && literal_narrowing(gv, wv),
        _ => false,
    }
}

/// The class a constructor value is, where it is one, and whether it or a base
/// has a static of this name.
pub(crate) fn static_named(a: &Analysis, sig: &crate::ty::FnTy, name: &str) -> bool {
    let Ty::Class(mut class) = sig.ret.clone() else { return false };
    if !sig.construct {
        return false;
    }
    loop {
        let Some(info) = a.classes.get(&class) else { return false };
        if info.statics.iter().any(|f| f.name == name)
            || info.static_methods.contains_key(name)
            || info.static_getters.contains_key(name)
        {
            return true;
        }
        match &info.base {
            Some(base) => class = base.clone(),
            None => return false,
        }
    }
}

/// The type of a class constructor's static, read the way a static is.
fn static_type(a: &Analysis, sig: &crate::ty::FnTy, name: &str) -> Option<Ty> {
    let class = crate::infer::class_constructed(sig)?;
    match a.static_member(&class, name)? {
        crate::infer::StaticMember::Field(_, f) => Some(f.ty),
        crate::infer::StaticMember::Getter(g) => Some(g.ret),
        crate::infer::StaticMember::Method(key) => a.fns.get(&key).map(|s| Ty::Fn(Arc::new(s.as_value()))),
    }
}

/// The yielded and returned `value` types of a custom sync iterator object
/// whose `next()` returns an `IteratorResult` (a shape, interface, class, or
/// union thereof with `done` and `value` fields).
pub(crate) fn iterator_step_types(a: &Analysis, iter: &Ty) -> Option<(Vec<Ty>, Vec<Ty>)> {
    step_types(a, iter, false)
}

/// The yielded and returned `value` types of a custom async iterator object
/// whose `next()` returns a `Promise<IteratorResult>` or
/// `Awaitable<IteratorResult>`.
pub(crate) fn async_iterator_step_types(a: &Analysis, iter: &Ty) -> Option<(Vec<Ty>, Vec<Ty>)> {
    step_types(a, iter, true)
}

fn step_types(a: &Analysis, iter: &Ty, is_async: bool) -> Option<(Vec<Ty>, Vec<Ty>)> {
    let raw_step = match iter.inner() {
        Ty::Class(c) => {
            let sig = a.classes.get(c)?.methods.get("next")?;
            let takes_none = sig.min_args == 0
                || (sig.min_args == 1
                    && sig.params.first().is_some_and(|p| {
                        p.is_opt() || matches!(p.inner(), Ty::Unknown | Ty::Any | Ty::Undef)
                    }));
            if !takes_none {
                return None;
            }
            sig.call_result()
        }
        Ty::Shape(i) | Ty::Iface(i) => {
            let (_, field) = a.shapes.get(*i as usize)?.field("next")?;
            let Ty::Fn(f) = field.ty.inner() else { return None };
            let takes_none = f.min_args == 0
                || (f.min_args == 1
                    && f.params.first().is_some_and(|p| {
                        p.is_opt() || matches!(p.inner(), Ty::Unknown | Ty::Any | Ty::Undef)
                    }));
            if !takes_none {
                return None;
            }
            f.ret.clone()
        }
        _ => return None,
    };
    let step = if is_async {
        match raw_step.inner() {
            Ty::Promise(inner) | Ty::Awaitable(inner) => (**inner).clone(),
            _ => return None,
        }
    } else {
        raw_step
    };
    let variants = a
        .layout_members(step.inner())
        .or_else(|| a.tagged_members(step.inner()))
        .unwrap_or_else(|| vec![step.inner().clone()]);
    if variants.is_empty() {
        return None;
    }
    let (mut yielded, mut returned) = (Vec::new(), Vec::new());
    let mut saw_iter_field = false;
    for v in &variants {
        let fields = match v.inner() {
            Ty::Shape(i) | Ty::Iface(i) => a.shapes.get(*i as usize)?.fields.clone(),
            Ty::Class(c) => a.member_fields(&FieldOwner::Class(c.clone())).to_vec(),
            _ => return None,
        };
        let has_value = fields.iter().any(|f| f.name == "value");
        let has_done = fields.iter().any(|f| f.name == "done");
        if !has_value && !has_done {
            return None;
        }
        saw_iter_field |= has_value || has_done;
        let value = fields.iter().find(|f| f.name == "value").map(|f| f.ty.clone()).unwrap_or(Ty::Undef);
        let done = fields.iter().find(|f| f.name == "done").map(|f| f.ty.clone()).unwrap_or(Ty::Undef);
        match done.inner() {
            Ty::BoolLit(true) => returned.push(value),
            Ty::BoolLit(false) | Ty::Undef => yielded.push(value),
            Ty::Bool => {
                yielded.push(value.clone());
                returned.push(value);
            }
            _ => return None,
        }
    }
    saw_iter_field.then_some((yielded, returned))
}

#[cfg(test)]
mod tests {
    use super::{Asserted, TypeRelation};
    use crate::infer::{Analysis, Field, Shape, SumInfo, UnionInfo};
    use crate::mir::FieldOwner;
    use crate::ty::{Repr, Ty};
    use rustc_hash::FxHashSet;
    use std::cell::RefCell;
    use std::collections::BTreeSet;
    use std::sync::Arc;

    fn field(name: &str, ty: Ty) -> Field {
        Field {
            optional: false,
            name: name.to_string(),
            ty,
            repr: Repr::F64,
        }
    }

    fn push_shape(a: &mut Analysis, mut fields: Vec<Field>) -> u32 {
        fields.sort_by(|x, y| x.name.cmp(&y.name));
        let keys = fields.iter().map(|f| f.name.clone()).collect();
        let idx = a.shapes.len() as u32;
        a.shapes.push(Shape {
            fields,
            keys,
            ..Shape::default()
        });
        idx
    }

    fn with_relation<R>(a: &Analysis, f: impl FnOnce(&TypeRelation<'_>) -> R) -> R {
        let boxed = RefCell::new(BTreeSet::new());
        let assuming = RefCell::new(FxHashSet::default());
        let widened = RefCell::new(FxHashSet::default());
        let viewed = RefCell::new(FxHashSet::default());
        let rel = TypeRelation {
            a,
            boxed: &boxed,
            assuming: &assuming,
            widened: &widened,
            viewed: &viewed,
            no_views: false,
            type_level: false,
            js_erased: false,
        };
        f(&rel)
    }

    #[test]
    fn narrowing_view_accepts_exit_failure_nested_cause() {
        let mut a = Analysis::default();
        let schema_err = Ty::Class("SchemaError".to_string());

        // `Fail<E> = { _tag: "Fail", error: E }`, `Die = { _tag: "Die", defect: unknown }`
        let fail_unk = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("Fail".to_string())), field("error", Ty::Unknown)],
        );
        let fail_se = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("Fail".to_string())), field("error", schema_err.clone())],
        );
        let die = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("Die".to_string())), field("defect", Ty::Unknown)],
        );

        let reason_unk_sum = a.sums.len() as u32;
        a.sums.push(SumInfo { members: vec![Ty::Iface(die), Ty::Iface(fail_unk)] });
        let reason_se_sum = a.sums.len() as u32;
        a.sums.push(SumInfo { members: vec![Ty::Iface(die), Ty::Iface(fail_se)] });

        // `Cause<E> = { reasons: Reason<E>[] }`
        let cause_unk = push_shape(
            &mut a,
            vec![field("reasons", Ty::Array(Arc::new(Ty::Sum(reason_unk_sum))))],
        );
        let cause_se = push_shape(
            &mut a,
            vec![field("reasons", Ty::Array(Arc::new(Ty::Sum(reason_se_sum))))],
        );

        // `Exit.Success<A, E>` / `Exit.Failure<A, E>`
        let succ_unk = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("Success".to_string())), field("value", Ty::Unknown)],
        );
        let succ_se = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("Success".to_string())), field("value", Ty::Str)],
        );
        let exit_fail_unk = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("Failure".to_string())), field("cause", Ty::Iface(cause_unk))],
        );
        let exit_fail_se = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("Failure".to_string())), field("cause", Ty::Iface(cause_se))],
        );

        // Also test a `Cause` holding `error: E` directly (not behind `Array`),
        // where `same_slot` is false and regular `compatible` must reject it.
        let direct_cause_unk = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("Cause".to_string())), field("error", Ty::Unknown)],
        );
        let direct_cause_se = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("Cause".to_string())), field("error", schema_err)],
        );
        let direct_fail_unk = push_shape(
            &mut a,
            vec![
                field("_tag", Ty::StrLit("Failure".to_string())),
                field("cause", Ty::Iface(direct_cause_unk)),
            ],
        );
        let direct_fail_se = push_shape(
            &mut a,
            vec![
                field("_tag", Ty::StrLit("Failure".to_string())),
                field("cause", Ty::Iface(direct_cause_se)),
            ],
        );

        for s in [
            fail_unk,
            fail_se,
            die,
            cause_unk,
            cause_se,
            succ_unk,
            succ_se,
            exit_fail_unk,
            exit_fail_se,
            direct_cause_unk,
            direct_cause_se,
            direct_fail_unk,
            direct_fail_se,
        ] {
            a.viewed.insert(s);
        }

        let exit_unk_sum = a.sums.len() as u32;
        a.sums.push(SumInfo { members: vec![Ty::Iface(succ_unk), Ty::Iface(exit_fail_unk)] });
        let exit_se_sum = a.sums.len() as u32;
        a.sums.push(SumInfo { members: vec![Ty::Iface(succ_se), Ty::Iface(exit_fail_se)] });

        let direct_exit_unk_sum = a.sums.len() as u32;
        a.sums.push(SumInfo { members: vec![Ty::Iface(succ_unk), Ty::Iface(direct_fail_unk)] });
        let direct_exit_se_sum = a.sums.len() as u32;
        a.sums.push(SumInfo { members: vec![Ty::Iface(succ_se), Ty::Iface(direct_fail_se)] });

        with_relation(&a, |rel| {
            // `narrowing_view` accepts `Failure<unknown>` -> `Failure<SchemaError>`.
            assert!(rel.narrowing_view(&Ty::Iface(exit_fail_unk), &Ty::Iface(exit_fail_se)));
            assert!(rel.narrowing_view(&Ty::Iface(direct_fail_unk), &Ty::Iface(direct_fail_se)));

            // Regular assignability must still reject `Failure<unknown>` -> `Failure<SchemaError>`.
            assert!(!rel.compatible(&Ty::Iface(direct_fail_unk), &Ty::Iface(direct_fail_se)));

            // `asserted(Exit<unknown, unknown>, Exit<string, SchemaError>)` must keep
            // both `Success` and `Failure` arms in `Asserted::Members` rather than
            // dropping `Failure` to `ts_unknown_cast`.
            let plan = rel
                .asserted(&Ty::Sum(exit_unk_sum), &Ty::Sum(exit_se_sum))
                .expect("exit sum narrowing should succeed");
            assert_eq!(
                plan,
                Asserted::Members(vec![
                    (
                        Ty::Iface(succ_unk),
                        Asserted::Into(Ty::Iface(succ_se), Box::new(Asserted::Widened)),
                    ),
                    (Ty::Iface(exit_fail_unk), Asserted::Widened),
                ])
            );

            let direct_plan = rel
                .asserted(&Ty::Sum(direct_exit_unk_sum), &Ty::Sum(direct_exit_se_sum))
                .expect("direct-cause exit sum narrowing should succeed");
            assert_eq!(
                direct_plan,
                Asserted::Members(vec![
                    (
                        Ty::Iface(succ_unk),
                        Asserted::Into(Ty::Iface(succ_se), Box::new(Asserted::Widened)),
                    ),
                    (
                        Ty::Iface(direct_fail_unk),
                        Asserted::Into(Ty::Iface(direct_fail_se), Box::new(Asserted::Widened)),
                    ),
                ])
            );
        });
    }

    #[test]
    fn narrowing_view_propagates_through_union_and_nested_shapes() {
        let mut a = Analysis::default();
        let schema_err = Ty::Class("SchemaError".to_string());

        let fail_unk = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("Fail".to_string())), field("error", Ty::Unknown)],
        );
        let fail_se = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("Fail".to_string())), field("error", schema_err)],
        );
        let reason_unk = a.sums.len() as u32;
        a.sums.push(SumInfo { members: vec![Ty::Iface(fail_unk)] });
        let reason_se = a.unions.len() as u32;
        a.unions.push(UnionInfo {
            tag: "_tag".to_string(),
            members: vec![("Fail".to_string(), FieldOwner::Shape(fail_se))],
            numeric: false,
        });
        a.union_shapes.insert(fail_se);

        let cause_unk = push_shape(
            &mut a,
            vec![field("reasons", Ty::Array(Arc::new(Ty::Sum(reason_unk))))],
        );
        let cause_se = push_shape(
            &mut a,
            vec![field("reasons", Ty::Array(Arc::new(Ty::Union(reason_se))))],
        );

        let succ_unk = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("Success".to_string())), field("value", Ty::Unknown)],
        );
        let succ_se = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("Success".to_string())), field("value", Ty::Str)],
        );
        let exit_fail_unk = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("Failure".to_string())), field("cause", Ty::Iface(cause_unk))],
        );
        let exit_fail_se = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("Failure".to_string())), field("cause", Ty::Shape(cause_se))],
        );

        for s in [fail_unk, cause_unk, succ_unk, exit_fail_unk] {
            a.viewed.insert(s);
        }

        let exit_unk_sum = a.sums.len() as u32;
        a.sums.push(SumInfo { members: vec![Ty::Iface(succ_unk), Ty::Iface(exit_fail_unk)] });
        let exit_se_union = a.unions.len() as u32;
        a.unions.push(UnionInfo {
            tag: "_tag".to_string(),
            members: vec![
                ("Success".to_string(), FieldOwner::Shape(succ_se)),
                ("Failure".to_string(), FieldOwner::Shape(exit_fail_se)),
            ],
            numeric: false,
        });
        a.union_shapes.insert(succ_se);
        a.union_shapes.insert(exit_fail_se);

        with_relation(&a, |rel| {
            let _ = rel.narrowing_view(&Ty::Sum(exit_unk_sum), &Ty::Union(exit_se_union));
            let viewed = rel.viewed.borrow();
            assert!(viewed.contains(&succ_se), "Success<A, SchemaError> should be marked viewed");
            assert!(viewed.contains(&exit_fail_se), "Failure<A, SchemaError> should be marked viewed");
            assert!(viewed.contains(&cause_se), "Cause<SchemaError> should be marked viewed");
            assert!(viewed.contains(&fail_se), "Fail<SchemaError> should be marked viewed");
        });
    }

    #[test]
    fn narrowing_view_rejects_incompatible_discriminants_and_fields() {
        let mut a = Analysis::default();

        let cause_se = push_shape(
            &mut a,
            vec![field("error", Ty::Class("SchemaError".to_string()))],
        );
        let succ = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("Success".to_string())), field("value", Ty::Unknown)],
        );
        let fail = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("Failure".to_string())), field("cause", Ty::Iface(cause_se))],
        );
        let tag_a_str = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("A".to_string())), field("x", Ty::Str)],
        );
        let tag_b_str = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("B".to_string())), field("x", Ty::Str)],
        );
        let tag_a_num = push_shape(
            &mut a,
            vec![field("_tag", Ty::StrLit("A".to_string())), field("x", Ty::Num)],
        );

        for s in [cause_se, succ, fail, tag_a_str, tag_b_str, tag_a_num] {
            a.viewed.insert(s);
        }

        with_relation(&a, |rel| {
            assert!(!rel.narrowing_view(&Ty::Iface(succ), &Ty::Iface(fail)));
            assert!(!rel.narrowing_view(&Ty::Iface(tag_a_str), &Ty::Iface(tag_b_str)));
            assert!(!rel.narrowing_view(&Ty::Iface(tag_a_str), &Ty::Iface(tag_a_num)));
            assert!(!rel.narrowing_view(&Ty::Shape(tag_a_str), &Ty::Shape(tag_b_str)));
            assert!(!rel.narrowing_view(&Ty::Shape(tag_a_str), &Ty::Shape(tag_a_num)));
        });
    }

    #[test]
    fn satisfies_view_rejects_mismatched_shape_tags() {
        let mut a = Analysis::default();
        let succ = push_shape(
            &mut a,
            vec![field("_tag", Ty::Str), field("value", Ty::Unknown)],
        );
        let fail = push_shape(
            &mut a,
            vec![field("_tag", Ty::Str), field("cause", Ty::Unknown)],
        );
        a.shape_tags.insert((succ, "_tag".to_string()), "Success".to_string());
        a.shape_tags.insert((fail, "_tag".to_string()), "Failure".to_string());
        with_relation(&a, |rel| {
            assert!(!rel.satisfies_view(&Ty::Iface(fail), succ));
            assert!(!rel.satisfies_view(&Ty::Iface(succ), fail));
            assert!(rel.satisfies_view(&Ty::Iface(succ), succ));
        });
    }

    #[test]
    fn any_to_fn_describes_fn_param_shapes() {
        let mut a = Analysis::default();
        let opts = push_shape(&mut a, vec![field("fiberCached", Ty::Bool.opt())]);
        let sig = crate::ty::FnTy {
            properties: None,
            params: vec![Ty::Str, Ty::Shape(opts).opt()],
            ret: Ty::Unknown,
            construct: false,
            callable_constructor: false,
            abstract_construct: false,
            min_args: 1,
            rest: false,
            overloads: None,
            any: false,
            this_param: None,
        };
        let fn_ty = Ty::Fn(Arc::new(sig));
        with_relation(&a, |rel| {
            assert!(rel.compatible(&Ty::Any, &fn_ty));
            assert!(
                rel.boxed.borrow().contains(&Ty::Shape(opts)),
                "unboxing `any` into a typed fn must describe its parameter shapes"
            );
        });
    }

    #[test]
    fn fn_bool_ret_rejects_effect_iface_and_sum() {
        let mut a = Analysis::default();
        let effect_shape = push_shape(&mut a, vec![field("_tag", Ty::StrLit("Effect".to_string()))]);
        let effect_ty = Ty::Iface(effect_shape);
        let bool_or_effect_sum = a.sums.len() as u32;
        a.sums.push(SumInfo { members: vec![Ty::Bool, effect_ty.clone()] });
        let str_or_bool_sum = a.sums.len() as u32;
        a.sums.push(SumInfo { members: vec![Ty::Str, Ty::Bool] });

        let fn_with_ret = |ret: Ty| {
            Ty::Fn(Arc::new(crate::ty::FnTy {
                properties: None,
                params: vec![Ty::Num],
                ret,
                construct: false,
                callable_constructor: false,
                abstract_construct: false,
                min_args: 1,
                rest: false,
                overloads: None,
                any: false,
                this_param: None,
            }))
        };
        let want_bool = fn_with_ret(Ty::Bool);
        let got_effect = fn_with_ret(effect_ty.clone());
        let got_bool_or_effect = fn_with_ret(Ty::Sum(bool_or_effect_sum));
        let got_opt_effect = fn_with_ret(effect_ty.opt());
        let got_str_or_bool = fn_with_ret(Ty::Sum(str_or_bool_sum));
        let got_unknown = fn_with_ret(Ty::Unknown);

        with_relation(&a, |rel| {
            assert!(!rel.compatible(&got_effect, &want_bool));
            assert!(!rel.compatible(&got_bool_or_effect, &want_bool));
            assert!(rel.compatible(&got_opt_effect, &want_bool));
            assert!(rel.compatible(&got_str_or_bool, &want_bool));
            assert!(rel.compatible(&got_unknown, &want_bool));
        });
    }

    #[test]
    fn asserted_array_to_non_empty_array_is_widened() {
        let a = Analysis::default();
        let arr = Ty::Array(Arc::new(Ty::Num));
        let non_empty = Ty::ArrayMin(Arc::new(arr.clone()), 1);
        with_relation(&a, |rel| {
            assert_eq!(rel.asserted(&arr, &non_empty), Some(Asserted::Widened));
        });
    }
}
