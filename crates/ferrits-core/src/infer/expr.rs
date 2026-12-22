//! Pass A over expressions: what a call, a member, an operator or a literal
//! answers, and the narrowing a test implies.

use std::sync::Arc;
use super::*;
use super::decl::{is_import_meta, string_literal};

/// `Math` calls whose result is a whole number when their argument is one.
///
/// Not the same as "always integral", which is what this used to say and what
/// made `Math.floor(NaN)` answer 0 and `Math.floor(Infinity)` answer
/// 9223372036854775807: NaN, the infinities and negative zero are all whole
/// numbers by that reading and none of them fits an i64. An argument already
/// held as an integer is what rules them out, so the argument decides.
/// Whether a type annotation is the `const` of `as const`.
///
/// It is spelled as a type reference named `const`, which is not a type: it
/// asks for the narrowest type the expression can have. Everything this
/// compiler holds already has that type, so the assertion is the identity and
/// the only thing it must not do is look `const` up and fail.
/// `Symbol.asyncIterator` or `Symbol.iterator` as it is written, and which.
pub fn well_known_iteration(e: &Expression<'_>) -> Option<bool> {
    let Expression::StaticMemberExpression(m) = e.without_parentheses() else { return None };
    let Expression::Identifier(object) = &m.object else { return None };
    if object.name != "Symbol" {
        return None;
    }
    match m.property.name.as_str() {
        "asyncIterator" => Some(true),
        "iterator" => Some(false),
        _ => None,
    }
}

pub(super) fn is_const_assertion(t: &TSType<'_>) -> bool {
    matches!(t, TSType::TSTypeReference(r)
        if matches!(&r.type_name, TSTypeName::IdentifierReference(i) if i.name == "const"))
}

/// A type with no values in it, or a container of one: what `Promise.reject`
/// answers and what an empty list reads as, which a sibling's type absorbs.
fn holds_never(t: &Ty) -> bool {
    match t.inner() {
        Ty::Never => true,
        Ty::Promise(v) | Ty::Array(v) => holds_never(v),
        _ => false,
    }
}

/// What `delete` was applied to, which decides whether it can mean anything.
enum DeleteTarget {
    /// A declared property whose type admits `undefined`, so a store of
    /// `undefined` is observably the same as removing it.
    Optional,
    /// A declared property that does not, named with its type.
    Fixed(String, Ty),
    /// A `Map` index, which has its own method.
    MapEntry,
    /// A record's entry, which is a property and so is removed by this.
    DictEntry,
    Other,
}

pub const MATH_INTEGRAL: &[&str] = &["floor", "ceil", "trunc", "round", "sign", "abs"];

fn empty_array_tree(expr: &Expression<'_>) -> bool {
    matches!(expr, Expression::ArrayExpression(array)
        if array.elements.iter().all(|element| element.as_expression().is_some_and(empty_array_tree)))
}

impl<'a> Infer<'a> {
    fn typeof_ty() -> Ty {
        Ty::StrSet(vec![
            "bigint".into(),
            "boolean".into(),
            "function".into(),
            "number".into(),
            "object".into(),
            "string".into(),
            "symbol".into(),
            "undefined".into(),
        ])
    }

    /// Whether `node` (typed `ty` in infer) is TypeScript `any` — either
    /// directly `Ty::Any` (e.g. untyped JS parameters) or `Ty::Unknown` backed
    /// by `crates/checker`'s `any` (e.g. explicit `: any` annotations). Strict
    /// `unknown` returns `false`.
    pub(super) fn is_any_node(&mut self, node: NodeId, ty: &Ty) -> bool {
        *ty == Ty::Any
            || (*ty.inner() == Ty::Unknown
                && self.checked_type(node).is_some_and(|t| self.checked_is_any(t)))
    }

    /// What a tuple walks as, where something walks it one element at a time.
    ///
    /// `for...of` and a spread both bind one type and a tuple's positions may
    /// hold different ones, so this is the type they all are: `["long",
    /// "short"] as const` is two strings and a walk over it is a walk over
    /// strings. Where the positions disagree the walk is refused naming two of
    /// them, which is a message a reader can act on; TypeScript answers a
    /// union there, and a union of unrelated types is not something the body
    /// could have used without narrowing it back.
    pub(super) fn tuple_walk(&mut self, items: &[Ty], at: Span, what: &str) -> Ty {
        let walk = items.first().cloned().unwrap_or(Ty::Never);
        if items.len() > 1
            && let Some(merged) = self.literal_merge(items, at)
        {
            return merged;
        }
        for other in items.iter().skip(1) {
            if other == &walk {
                continue;
            }
            self.err(
                at,
                format!(
                    "{what} binds one type and this tuple holds a `{}` and a `{}`; \
                     index it or destructure it instead",
                    self.a.show(&walk),
                    self.a.show(other)
                ),
            );
            return Ty::Error;
        }
        walk
    }

    /// What a spread of `t` hands over one value at a time: an array's or a
    /// set's element, a typed array's number, a string's code points, a map's
    /// entries, and what a generator or a class's own iteration member yields.
    /// It is the walk `for...of` makes, refused by name where there is nothing
    /// to walk or where each step would have to be awaited.
    pub(super) fn spread_elem(&mut self, t: &Ty, span: Span) -> Ty {
        if matches!(t.peel_opt(), Ty::Any) {
            return Ty::Any;
        }
        if matches!(t.inner(), Ty::Sum(_))
            && let Some(e) = self.union_iterable_elem(t)
        {
            return e;
        }
        match t.inner() {
            Ty::Array(x) | Ty::Iter(x) | Ty::Set(x) | Ty::Gen(x, ..) => (**x).clone(),
            Ty::TypedArray(p) => p.elem_ty(),
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Ty::Str,
            Ty::Tuple(items) => {
                let items = items.clone();
                self.tuple_walk(&items, span, "a spread")
            }
            Ty::Map(k, v) => Ty::tuple(vec![(**k).clone(), (**v).clone()]),
            Ty::SearchParams | Ty::Headers => Ty::tuple(vec![Ty::Str, Ty::Str]),
            Ty::FormData(value) => Ty::tuple(vec![Ty::Str, Ty::Sum(*value)]),
            Ty::MatchResult | Ty::TemplateStrings => Ty::Str,
            // Segments spread as the records they hold, which is the same
            // walk `for...of` makes over one.
            Ty::Segments(word) => {
                let name = if *word { "WordSegment" } else { "Segment" };
                match crate::api::record::find(name) {
                    Some(rec) => Ty::Shape(self.intern_shape((rec.fields)())),
                    None => Ty::Error,
                }
            }
            // A class of the program's own, spread by the same member
            // `for...of` walks it with. There is no async half: a spread has
            // nowhere to put an `await`, so a class with only the async member
            // is refused by name rather than walked synchronously.
            Ty::Class(c) => match self.a.iterator_method(c, false) {
                Some((_, elem)) => elem,
                None => {
                    let why = if self.a.classes.get(c).is_some_and(|ci| {
                        ci.methods.contains_key(crate::infer::ASYNC_ITERATOR)
                    }) {
                        ", whose only iteration member is \
                         `[Symbol.asyncIterator]`, and a spread has nowhere \
                         to await: collect it with `for await...of`"
                    } else {
                        ", which has no `[Symbol.iterator]`"
                    };
                    self.err(span, format!("cannot spread a `{c}`{why}"));
                    Ty::Error
                }
            },
            // An async generator hands over a promise per step, so there is no
            // value to put in the array without awaiting one.
            Ty::AsyncGen(_) => {
                self.err(
                    span,
                    format!(
                        "cannot spread a `{}`: each step is a promise, and \
                         a spread has nowhere to await one",
                        self.a.show(t.inner())
                    ),
                );
                Ty::Num
            }
            Ty::Unknown if self.graph.unit(self.file).program.source_type.is_javascript() => {
                Ty::Any
            }
            other => {
                self.err(span, format!("cannot spread a `{}`", self.a.show(other)));
                Ty::Error
            }
        }
    }

    /// The element a spread argument hands a rest parameter one at a time.
    /// An array is walked as it is; any other iterable is gathered into the
    /// array `[...x]` would build, and the builder is told which element that
    /// array holds.
    pub(super) fn spread_arg(&mut self, sp: &SpreadElement<'a>, t: &Ty) -> Ty {
        if let Some(e) = t.inner().clone().into_elem() {
            return e;
        }
        if matches!(t.inner(), Ty::Error) {
            return Ty::Error;
        }
        let e = self.spread_elem_of(sp, t);
        self.a.spread_elems.insert(sp.argument.node_id(), e.clone());
        e
    }

    fn spread_elem_of(&mut self, sp: &SpreadElement<'a>, t: &Ty) -> Ty {
        if matches!(t.peel_opt(), Ty::Any) {
            return Ty::Any;
        }
        if matches!(t.inner(), Ty::Unknown)
            && (super::cast_to_any(&sp.argument).is_some()
                || self.is_any_node(sp.argument.node_id(), t))
        {
            return Ty::Any;
        }
        self.spread_elem(t, sp.span)
    }

    /// Instantiate a generic function read as a value (e.g. `Tuple.make` passed
    /// to `zipWith`) with contextual signature inference, including single
    /// variadic rest-parameter functions `(...args: [...P]) => ...` against a
    /// fixed-arity callback hint `(a: A, b: B) => R`.
    fn generic_value_with_hint(
        &mut self,
        g: &GenericFn<'a>,
        node: NodeId,
        hint: Option<&Ty>,
    ) -> Option<Ty> {
        if let Some(Ty::Fn(pos)) = hint.map(Ty::inner)
            && !pos.rest
            && !pos.any
            && g.decl.params().items.is_empty()
            && let Some(rest) = &g.decl.params().rest
            && let Some(rest_ann) = &rest.type_annotation
        {
            let rest_param = match &rest_ann.type_annotation {
                TSType::TSTupleType(t) if t.element_types.len() == 1 => {
                    if let TSTupleElement::TSRestType(r) = &t.element_types[0]
                        && let TSType::TSTypeReference(tr) = &r.type_annotation
                        && let TSTypeName::IdentifierReference(id) = &tr.type_name
                        && g.params.iter().any(|p| p.name == id.name.as_str())
                    {
                        Some(id.name.to_string())
                    } else {
                        None
                    }
                }
                TSType::TSTypeReference(tr) => {
                    if let TSTypeName::IdentifierReference(id) = &tr.type_name
                        && g.params.iter().any(|p| p.name == id.name.as_str())
                    {
                        Some(id.name.to_string())
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(pname) = rest_param {
                let save = self.file;
                self.file = g.file;
                let seed: HashMap<String, Ty> =
                    g.params.iter().map(|p| (p.name.clone(), Ty::Unknown)).collect();
                let quiet = std::mem::replace(&mut self.quiet, true);
                let once = self.bind_own_params(&g.params, seed, true);
                let mut args = self.bind_own_params(&g.params, once, false);
                self.quiet = quiet;
                self.file = save;
                let has_erased = g.params.iter().any(|p| p.name != pname);
                args.insert(pname, Ty::Tuple(crate::ty::TupleTy::required(pos.params.clone())));
                if has_erased {
                    self.erased_depth += 1;
                }
                let key = self.instantiate_fn(g, args, &[]);
                if has_erased {
                    self.erased_depth -= 1;
                }
                if let Some(key) = key
                    && let Some(sig) = self.a.fns.get(&key).cloned()
                {
                    if has_erased {
                        self.erased_instance_names.insert(key.clone());
                    }
                    self.a.fn_value.insert((self.scope, node), key);
                    return Some(Ty::Fn(Arc::new(sig.as_value())));
                }
            }
        }
        // General contextual instantiation for ordinary generic functions
        // (e.g. `identity` passed to `flatMap(identity)` or `Arr.partition(results, identity)`):
        // unify both parameter and return positions against the contextual `Ty::Fn` hint,
        // letting concrete return types refine wildcard `Unknown`/`Any` bindings from params.
        if let Some(Ty::Fn(pos)) = hint.map(Ty::inner)
            && !pos.any
        {
            let save = self.file;
            self.file = g.file;
            let seed: HashMap<String, Ty> =
                g.params.iter().map(|p| (p.name.clone(), Ty::Unknown)).collect();
            let quiet = std::mem::replace(&mut self.quiet, true);
            let once = self.bind_own_params(&g.params, seed, true);
            let mut args = self.bind_own_params(&g.params, once, false);
            let names: Vec<String> = g.params.iter().map(|p| p.name.clone()).collect();
            let mut read: HashMap<String, Ty> = HashMap::default();
            if let (Some(declared), Some(receiver)) = (
                g.decl.this_param().and_then(|this| this.type_annotation.as_deref()),
                pos.this_param.as_deref(),
            ) {
                let receiver = match receiver {
                    Ty::Iface(layout) => Ty::Shape(*layout),
                    other => other.clone(),
                };
                unify_generic_hint(&declared.type_annotation, &receiver, &names, &mut read);
            }
            for (i, declared) in g.decl.params().items.iter().enumerate() {
                let passed = if pos.rest {
                    let fixed = pos.params.len().saturating_sub(1);
                    if i < fixed {
                        pos.params.get(i).cloned()
                    } else {
                        match pos.params.last().map(Ty::inner) {
                            Some(Ty::Array(elem)) => Some((**elem).clone()),
                            Some(Ty::Tuple(parts)) => parts.get(i - fixed).cloned(),
                            Some(Ty::Unknown | Ty::Any) => Some(Ty::Unknown),
                            _ => None,
                        }
                    }
                } else {
                    pos.params.get(i).cloned()
                };
                if let (Some(annotation), Some(passed)) = (declared.type_annotation.as_deref(), passed) {
                    unify_generic_hint(&annotation.type_annotation, &passed, &names, &mut read);
                }
            }
            let mut refined = false;
            if let Some(annotation) = g.decl.return_type() {
                let mut answered: HashMap<String, Ty> = HashMap::default();
                unify_generic_hint(&annotation.type_annotation, &pos.ret, &names, &mut answered);
                for (name, ty) in answered {
                    if matches!(ty, Ty::Error | Ty::Never) {
                        continue;
                    }
                    let concrete = !matches!(ty, Ty::Unknown | Ty::Any);
                    match read.get(&name) {
                        None => {
                            read.insert(name, ty);
                            refined |= concrete;
                        }
                        Some(prev) if concrete && matches!(prev, Ty::Unknown | Ty::Any | Ty::Never) => {
                            read.insert(name, ty);
                            refined = true;
                        }
                        _ => {}
                    }
                }
            }
            self.quiet = quiet;
            self.file = save;
            if refined {
                let has_erased = g.params.iter().any(|p| {
                    !matches!(
                        read.get(&p.name),
                        Some(ty) if !matches!(ty, Ty::Unknown | Ty::Any | Ty::Error | Ty::Never)
                    )
                });
                args.extend(read.into_iter().filter(|(_, ty)| !matches!(ty, Ty::Error | Ty::Never)));
                if has_erased {
                    self.erased_depth += 1;
                }
                let key = self.instantiate_fn(g, args, &[]);
                if has_erased {
                    self.erased_depth -= 1;
                }
                if let Some(key) = key
                    && let Some(sig) = self.a.fns.get(&key).cloned()
                {
                    if has_erased {
                        self.erased_instance_names.insert(key.clone());
                    }
                    self.a.fn_value.insert((self.scope, node), key);
                    return Some(Ty::Fn(Arc::new(sig.as_value())));
                }
            }
        }
        self.generic_as_value(g, node, hint)
    }


    /// Positions that differ only as literals of one type are one type in
    /// memory, so a walk over them is their union: `["sine", "square"] as
    /// const` walks as `"sine" | "square"`, which is what `tsc` answers and
    /// what a parameter typed with that union accepts. Tuples of one shape
    /// merge position by position, so `[["dry", a], ["wet", b]] as const`
    /// walks as `["dry" | "wet", number[]]`, which is what destructuring the
    /// union `tsc` answers gives each name.
    fn literal_merge(&mut self, items: &[Ty], at: Span) -> Option<Ty> {
        let first = items.first()?;
        if items.iter().all(|t| t.widen_lits() == first.widen_lits() && !t.is_opt()) {
            let mut parts = super::UnionParts::default();
            for t in items {
                self.collect_member(t.clone(), &mut parts);
            }
            return Some(self.assemble_union(at, parts));
        }
        let Ty::Tuple(head) = first else { return None };
        let shapes_match = items.iter().all(|t| {
            matches!(t, Ty::Tuple(x) if x.len() == head.len() && x.required_count() == head.required_count())
        });
        if !shapes_match {
            return None;
        }
        let mut merged = Vec::with_capacity(head.len());
        for i in 0..head.len() {
            let column: Vec<Ty> = items
                .iter()
                .filter_map(|t| match t {
                    Ty::Tuple(x) => Some(x.as_slice()[i].clone()),
                    _ => None,
                })
                .collect();
            if column.iter().all(|t| t == &column[0]) {
                merged.push(column[0].clone());
            } else {
                merged.push(self.literal_merge(&column, at)?);
            }
        }
        Some(Ty::tuple(merged))
    }

    /// Whether a literal written here should keep its literal type.
    ///
    /// A hint that is a set of literals is the plain case. A `Sum` holding one
    /// is the same question one level down: `readonly [string, number] | "x"`
    /// is a union whose string half is a set, and `return "x"` against it
    /// widened to `string` and then matched no member. Hono's `Pattern` is
    /// that shape.
    fn wants_str_lit(&self, hint: Option<&Ty>) -> bool {
        if self.const_ctx {
            return true;
        }
        self.hint_has(hint, &|t| matches!(t, Ty::StrLit(_) | Ty::StrSet(_)))
    }

    fn wants_num_lit(&self, hint: Option<&Ty>) -> bool {
        self.hint_has(hint, &|t| matches!(t, Ty::NumSet(_)))
    }

    /// The tuple a hint asks for, directly or as the one tuple member of a
    /// union.
    ///
    /// `readonly [string, number] | "*"` is a union with one tuple in it, so an
    /// array literal written against it has exactly one shape it can be. Only
    /// the direct hint was read, so the literal fell through to the array rule
    /// and reported holding a `string` and a `number`.
    fn hint_tuple(&self, hint: Option<&Ty>) -> Option<crate::ty::TupleTy> {
        match hint.map(Ty::inner) {
            Some(Ty::Tuple(want)) => Some(want.clone()),
            Some(Ty::Sum(u)) => {
                let ms = &self.a.sums.get(*u as usize)?.members;
                let mut tuples = ms.iter().filter_map(|m| match m.inner() {
                    Ty::Tuple(w) => Some(w.clone()),
                    _ => None,
                });
                match (tuples.next(), tuples.next()) {
                    (Some(w), None) => Some(w),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The hint itself, or any member of it where it is a union.
    fn hint_has(&self, hint: Option<&Ty>, f: &dyn Fn(&Ty) -> bool) -> bool {
        let Some(h) = hint.map(Ty::inner) else { return false };
        if f(h) {
            return true;
        }
        match h {
            Ty::Sum(u) => self
                .a
                .sums
                .get(*u as usize)
                .is_some_and(|s| s.members.iter().any(|m| f(m.inner()))),
            _ => false,
        }
    }

    pub(super) fn record_fn_iterator_receiver(&self, subject: &Ty) {
        if let Ty::Fn(sig) = subject.inner()
            && super::class_constructed(sig)
                .and_then(|c| self.a.static_member(&c, super::ITERATOR))
                .is_none()
            && let Some(t) = self.a.fn_property_member(sig, super::ITERATOR)
            && let Ty::Fn(f) = t.inner()
            && let Some(tp) = f.this_param.as_deref()
            && !self.compatible(subject, tp)
        {
            let _ = self.compatible(subject, &Ty::Unknown);
        }
    }

    fn ty_mentions_erased_class(&self, t: &Ty) -> bool {
        fn walk(
            a: &super::Analysis,
            erased: &HashSet<String>,
            t: &Ty,
            seen_shapes: &mut rustc_hash::FxHashSet<u32>,
            depth: usize,
        ) -> bool {
            if depth > 4 {
                return false;
            }
            match t.inner() {
                Ty::Class(c) => erased.contains(c),
                Ty::Shape(s) | Ty::Iface(s) => {
                    if !seen_shapes.insert(*s) {
                        return false;
                    }
                    a.shapes.get(*s as usize).is_some_and(|sh| {
                        sh.fields
                            .iter()
                            .any(|f| walk(a, erased, &f.ty, seen_shapes, depth + 1))
                    })
                }
                Ty::Array(e)
                | Ty::Set(e)
                | Ty::Dict(e)
                | Ty::Promise(e)
                | Ty::Iter(e)
                | Ty::AsyncGen(e) => walk(a, erased, e, seen_shapes, depth + 1),
                Ty::Gen(y, r, s) => {
                    walk(a, erased, y, seen_shapes, depth + 1)
                        || walk(a, erased, r, seen_shapes, depth + 1)
                        || walk(a, erased, s, seen_shapes, depth + 1)
                }
                Ty::Fn(f) => {
                    walk(a, erased, &f.ret, seen_shapes, depth + 1)
                        || f.params
                            .iter()
                            .any(|p| walk(a, erased, p, seen_shapes, depth + 1))
                }
                Ty::Tuple(ts) => ts
                    .iter()
                    .any(|item| walk(a, erased, item, seen_shapes, depth + 1)),
                _ => false,
            }
        }
        !self.self_erased_classes.is_empty()
            && walk(&self.a, &self.self_erased_classes, t, &mut rustc_hash::FxHashSet::default(), 0)
    }

    /// What `yield* subject` hands over, one at a time, and what it is worth
    /// once `subject` is done: a generator's `return`, the `value` of the
    /// step that ends an iterator of the program's own, and `undefined` for a
    /// walk over a collection. What the enclosing generator is sent is passed
    /// on to the one it delegates to, so the second has to take it.
    pub(super) fn delegated(&mut self, subject: &Ty, span: Span) -> Option<(Ty, Ty)> {
        let returned_value = |r: &Ty| if matches!(r, Ty::Void) { Ty::Undef } else { r.clone() };
        match subject.inner() {
            Ty::Gen(t, r, n) => {
                let sent = self.cur_sent();
                self.compatible(&sent, n);
                Some(((**t).clone(), returned_value(r)))
            }
            Ty::Array(t) | Ty::Iter(t) | Ty::Set(t) => Some(((**t).clone(), Ty::Undef)),
            Ty::Str => Some((Ty::Str, Ty::Undef)),
            Ty::Never => Some((Ty::Never, Ty::Never)),
            Ty::Unknown => {
                let e = if matches!(subject, Ty::Any) { Ty::Any } else { Ty::Unknown };
                Some((e.clone(), e))
            }
            // Delegating to an async generator suspends on every step, which
            // only an `async function*` can do.
            Ty::AsyncGen(t) => {
                if !self.in_async {
                    self.err(span, format!("`yield* {}` suspends, so it needs an `async function*`", self.a.show(subject)));
                }
                Some(((**t).clone(), Ty::Undef))
            }
            Ty::Class(_) | Ty::Iface(_) | Ty::Shape(_) | Ty::Fn(_) => {
                let iterator = self.a.iterator_of(subject)?;
                self.record_fn_iterator_receiver(subject);
                if matches!(iterator.inner(), Ty::Gen(..) | Ty::Iter(_)) {
                    return self.delegated(&iterator, span);
                }
                let p = self.a.iteration_protocol(subject)?;
                let yielded = self.join_types(p.yielded)?;
                let returned = if p.returned.is_empty() { Ty::Undef } else { self.join_types(p.returned)? };
                // `next(received)`, so the one parameter takes what was sent.
                let takes = match (p.next_rest, p.next_params.first()) {
                    (true, Some(Ty::Array(e))) => Some((**e).clone()),
                    (false, Some(t)) => Some(t.clone()),
                    _ => None,
                };
                if let Some(takes) = takes {
                    let sent = self.cur_sent();
                    self.compatible(&sent, &takes);
                }
                Some((yielded, returned))
            }
            Ty::Union(_) | Ty::Sum(_) => {
                let members = self
                    .a
                    .tagged_members(subject.inner())
                    .or_else(|| self.a.layout_members(subject.inner()))?;
                if members.is_empty() {
                    return None;
                }
                let mut yielded = Vec::new();
                let mut returned = Vec::new();
                for m in &members {
                    let (y, r) = self.delegated(m, span)?;
                    if y != Ty::Never {
                        yielded.push(y);
                    }
                    if r != Ty::Never {
                        returned.push(r);
                    }
                }
                let y = if yielded.is_empty() { Ty::Never } else { self.join_types(yielded)? };
                let r = if returned.is_empty() { Ty::Never } else { self.join_types(returned)? };
                Some((y, r))
            }
            _ => None,
        }
    }

    pub(super) fn tc_expr(&mut self, e: &'a Expression<'a>, hint: Option<&Ty>) -> Ty {
        let id = e.node_id();
        // A literal in a tagged position is one of that type's members, and
        // which one its syntax already says. Passing the tagged type down
        // would give the elements no hint at all, so `["a"]` in an `unknown`
        // came out a `string[]` and then did not fit.
        let refined = hint.and_then(|h| self.member_hint(e, h));
        let t = self.tc_expr_inner(e, refined.as_ref().or(hint));
        let t = self.set_ty(id, t);
        // A value held as possibly absent where its present type is wanted,
        // and which the check stage types as present: `const name: string =
        // match[1]` under TypeScript's own unchecked indexing. It is asserted
        // where it is used, as a read through one is (`read_through`), so a
        // test of it, `match[2] ? a : b`, still sees the absence.
        if let Some(h) = hint
            && t.is_opt()
            && !h.is_opt()
            && !matches!(h.inner(), Ty::Unknown | Ty::Any | Ty::Void | Ty::Never)
            && !matches!(t.inner(), Ty::Null | Ty::Undef)
            && self.consumed_as_value(id)
            && self.checked_known_present(id)
            && self.compatible(t.inner(), h)
        {
            if !self.quiet
                && !self.probing
                && !self.speculative
                && let Some(sym) = self.absent_target(id)
            {
                self.absent_found.insert(sym);
            }
            self.a.implied_present.insert(id);
            return t.inner().clone();
        }
        // The same for a value `tsc` types as `any` (or a type carrying `any`
        // that `tsc` accepts at this position, such as `Kind<F, R, O, E, any>`,
        // `Failure<any, any>`, or `Result<Record<PropertyKey, any>, never>`),
        // held here at a layout or union narrower/wider than the position. It
        // is read as the position's type with the test an assertion makes, so a
        // member no value of the program has is the test that never fails.
        if let Some(h) = hint
            && self.no_narrow_node != Some(id)
            && !matches!(h.inner(), Ty::Unknown | Ty::Any | Ty::Void | Ty::Never)
            && !matches!(t.inner(), Ty::Unknown | Ty::Any | Ty::Error | Ty::Never)
            && self.consumed_as_value(id)
            && !self.compatible(&t, h)
            && let Some(ct) = self.checked_type(id)
        {
            let is_any = self.checked_is_any(ct);
            let erased_class_narrow = (!t.is_opt() || h.is_opt())
                && ((self.ty_mentions_erased_class(&t)
                    && matches!(h.inner(), Ty::Iface(_) | Ty::Shape(_))
                    && match self.enclosing_return_fn(id) {
                        Some(fn_node) => {
                            let unit = self.file;
                            let ret_ct = self.checked.as_deref_mut().and_then(|ch| {
                                let file = (*ch.file_of.get(unit as usize)?)?;
                                ch.checker.body_return_type(file, fn_node)
                            });
                            ret_ct.is_none_or(|rc| {
                                self.checked
                                    .as_deref_mut()
                                    .is_some_and(|ch| ch.checker.is_type_assignable_to(ct, rc))
                            })
                        }
                        None => true,
                    }
                    && self.type_relation().narrowing_view(&t, h))
                    || (matches!(h.inner(), Ty::Class(_))
                        && Self::downcast_base(&self.a, &t, h)
                            .or_else(|| crate::relation::factory_class_downcast(&self.a, &t, h))
                            .is_some()
                        && (self.enclosing_return_accepts(id, ct)
                            || self.checked_extends_any(ct))));
            let any_via_checked = is_any
                || erased_class_narrow
                || ((!t.is_opt() || h.is_opt()) && {
                    let has_any = self.checked_contains_any(ct);
                    if let Some(fn_node) = self.enclosing_return_fn(id) {
                        let unit = self.file;
                        let ret_ct = self.checked.as_deref_mut().and_then(|ch| {
                            let file = (*ch.file_of.get(unit as usize)?)?;
                            ch.checker.body_return_type(file, fn_node)
                        });
                        let ret_has_any = ret_ct.is_some_and(|rc| self.checked_contains_any(rc));
                        (has_any || ret_has_any)
                            && ret_ct.is_some_and(|rc| {
                                self.checked
                                    .as_deref_mut()
                                    .is_some_and(|ch| ch.checker.is_type_assignable_to(ct, rc))
                            })
                    } else {
                        has_any
                    }
                });
            if any_via_checked
                && let Some(plan) = self.type_relation().asserted(&t, h)
                && (is_any || self.asserted_covers_all(&t, &plan))
            {
                self.a.implied_narrow.insert((self.scope, id), h.clone());
                return h.clone();
            }
        }
        t
    }

    pub(super) fn checked_contains_any(&mut self, t: checker::TypeId) -> bool {
        fn go(
            ch: &mut checker::Checker,
            t: checker::TypeId,
            seen: &mut rustc_hash::FxHashSet<checker::TypeId>,
            depth: usize,
        ) -> bool {
            if depth > 6 || !seen.insert(t) {
                return false;
            }
            match ch.view(t) {
                checker::TypeView::Any => true,
                checker::TypeView::Union(ms) | checker::TypeView::Intersection(ms) => {
                    ms.into_iter().any(|m| go(ch, m, seen, depth + 1))
                }
                checker::TypeView::Array { element, .. } => go(ch, element, seen, depth + 1),
                checker::TypeView::Tuple { elements, .. } => {
                    elements.into_iter().any(|e| go(ch, e.t, seen, depth + 1))
                }
                checker::TypeView::Class { args, .. } | checker::TypeView::Reference { args, .. } => {
                    args.into_iter().any(|a| go(ch, a, seen, depth + 1))
                }
                checker::TypeView::Object(obj) => {
                    obj.properties.into_iter().any(|p| go(ch, p.t, seen, depth + 1))
                        || obj.string_index.is_some_and(|v| go(ch, v, seen, depth + 1))
                        || obj.number_index.is_some_and(|v| go(ch, v, seen, depth + 1))
                        || obj.calls.into_iter().chain(obj.constructs).any(|s| {
                            go(ch, s.ret, seen, depth + 1)
                                || s.params.into_iter().any(|p| go(ch, p, seen, depth + 1))
                        })
                }
                checker::TypeView::Other(s) => s
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '$')
                    .any(|tok| tok == "any"),
                _ => false,
            }
        }
        let ch = &mut self.checked().checker;
        go(ch, t, &mut rustc_hash::FxHashSet::default(), 0)
    }

    pub(super) fn enclosing_return_fn(&self, id: NodeId) -> Option<NodeId> {
        let unit = self.graph.unit(self.file);
        let nodes = unit.semantic.nodes();
        let mut at = unit.local_node_id(id)?;
        loop {
            let parent = nodes.parent_id(at);
            if parent == at {
                return None;
            }
            match nodes.kind(parent) {
                oxc_ast::AstKind::ParenthesizedExpression(_) => at = parent,
                oxc_ast::AstKind::ArrowFunctionExpression(f) => {
                    return f
                        .body
                        .as_expression()
                        .is_some_and(|ex| ex.without_parentheses().node_id() == nodes.kind(at).node_id())
                        .then_some(f.node_id());
                }
                oxc_ast::AstKind::ReturnStatement(r) => {
                    if !r
                        .argument
                        .as_ref()
                        .is_some_and(|ex| ex.without_parentheses().node_id() == nodes.kind(at).node_id())
                    {
                        return None;
                    }
                    return nodes.ancestor_kinds(parent).find_map(|k| match k {
                        oxc_ast::AstKind::Function(f) => Some(f.node_id()),
                        oxc_ast::AstKind::ArrowFunctionExpression(f) => Some(f.node_id()),
                        _ => None,
                    });
                }
                _ => return None,
            }
        }
    }

    pub(super) fn enclosing_return_accepts(&mut self, id: NodeId, ct: checker::TypeId) -> bool {
        let Some(fn_node) = self.enclosing_return_fn(id) else {
            return false;
        };
        let unit = self.file;
        let ret_ct = self.checked.as_deref_mut().and_then(|ch| {
            let file = (*ch.file_of.get(unit as usize)?)?;
            ch.checker.body_return_type(file, fn_node)
        });
        ret_ct.is_some_and(|rc| {
            self.checked
                .as_deref_mut()
                .is_some_and(|ch| ch.checker.is_type_assignable_to(ct, rc))
        })
    }

    fn checked_extends_any(&mut self, ct: checker::TypeId) -> bool {
        self.checked.as_deref_mut().is_some_and(|ch| {
            ch.checker
                .get_base_types(ct)
                .into_iter()
                .any(|b| ch.checker.flags(b).intersects(checker::TypeFlags::ANY))
        })
    }

    pub(super) fn asserted_covers_all(&self, got: &Ty, plan: &crate::relation::Asserted) -> bool {
        match plan {
            crate::relation::Asserted::Members(kept) => {
                let total = match got.inner() {
                    Ty::Union(u) => self.a.unions.get(*u as usize).map_or(0, |info| info.members.len()),
                    Ty::Sum(_) => self.a.tagged_members(got.inner()).map_or(0, |ms| ms.len()),
                    _ => 0,
                };
                total > 0 && kept.len() == total
            }
            _ => true,
        }
    }

    /// Whether what consumes the expression is a test of whether it is
    /// there: a condition, a `!`, the left of `&&`, `||` or `??`, or one side
    /// of a comparison with `undefined` or `null`.
    fn tests_presence(&self, id: NodeId) -> bool {
        let unit = self.graph.unit(self.file);
        unit.local_node_id(id).is_some_and(|at| self.tests_presence_at(at))
    }

    /// The same, by the file's own node id.
    fn tests_presence_at(&self, mut at: NodeId) -> bool {
        use oxc_ast::AstKind as K;
        let unit = self.graph.unit(self.file);
        let nodes = unit.semantic.nodes();
        loop {
            let parent = nodes.parent_id(at);
            if parent == at {
                return false;
            }
            let me = nodes.kind(at).node_id();
            let nullish = |e: &Expression<'_>| matches!(e.without_parentheses(), Expression::NullLiteral(_))
                || matches!(e.without_parentheses(), Expression::Identifier(i) if i.name == "undefined");
            return match nodes.kind(parent) {
                K::ParenthesizedExpression(_) => {
                    at = parent;
                    continue;
                }
                K::IfStatement(s) => s.test.node_id() == me,
                K::WhileStatement(s) => s.test.node_id() == me,
                K::DoWhileStatement(s) => s.test.node_id() == me,
                K::ForStatement(s) => s.test.as_ref().is_some_and(|t| t.node_id() == me),
                K::ConditionalExpression(c) => c.test.node_id() == me,
                K::UnaryExpression(u) => u.operator == UnaryOperator::LogicalNot,
                K::LogicalExpression(l) => l.left.node_id() == me,
                K::BinaryExpression(b) if b.operator.is_equality() => {
                    (b.left.node_id() == me && nullish(&b.right)) || (b.right.node_id() == me && nullish(&b.left))
                }
                // `xs[i]?.[1]`, which asks whether the element is there before
                // reading into it.
                K::ComputedMemberExpression(m) => m.optional && m.object.node_id() == me,
                K::StaticMemberExpression(m) => m.optional && m.object.node_id() == me,
                K::PrivateFieldExpression(m) => m.optional && m.object.node_id() == me,
                K::CallExpression(c) => c.optional && c.callee.node_id() == me,
                _ => false,
            };
        }
    }

    /// Whether the expression is handed on as the value it is: a
    /// declaration's initialiser, an assignment's right side, an argument, a
    /// returned value, a property's value or an element. An operand of `??`, `||`, a test
    /// or a template is not, its absence being something the program asks
    /// about or prints.
    /// Whether a read is stored whole into a binding the program asks the
    /// presence of somewhere: `const nextP = parts[++i]` beside a later
    /// `nextP === undefined`. Node answers `undefined` for a read past the
    /// end, and that test is the program reading it.
    fn binds_tested(&self, id: NodeId) -> bool {
        let unit = self.graph.unit(self.file);
        let Some(mut at) = unit.local_node_id(id) else { return false };
        let nodes = unit.semantic.nodes();
        let scoping = unit.semantic.scoping();
        let local = loop {
            let parent = nodes.parent_id(at);
            if parent == at {
                return false;
            }
            match nodes.kind(parent) {
                oxc_ast::AstKind::ParenthesizedExpression(_) => at = parent,
                oxc_ast::AstKind::VariableDeclarator(d) => {
                    let BindingPattern::BindingIdentifier(b) = &d.id else { return false };
                    let Some(local) = b.symbol_id.get() else { return false };
                    break local;
                }
                oxc_ast::AstKind::AssignmentExpression(a) if a.operator == AssignmentOperator::Assign => {
                    let AssignmentTarget::AssignmentTargetIdentifier(r) = &a.left else { return false };
                    let Some(local) = r.reference_id.get().and_then(|r| scoping.get_reference(r).symbol_id()) else { return false };
                    break local;
                }
                _ => return false,
            }
        };
        scoping.get_resolved_reference_ids(local).iter().any(|&r| self.tests_presence_at(scoping.get_reference(r).node_id()))
    }

    /// The binding a value is stored into, where it is the whole of an
    /// annotated `let`, `const` or `var` initializer or of a plain assignment
    /// to one: what `absent_found` widens.
    fn absent_target(&self, id: NodeId) -> Option<SymbolId> {
        let unit = self.graph.unit(self.file);
        let mut at = unit.local_node_id(id)?;
        let nodes = unit.semantic.nodes();
        let scoping = unit.semantic.scoping();
        // The file's own symbol, which its declaration is found by, and the
        // program's, which the binding is known by.
        let (local, sym) = loop {
            let parent = nodes.parent_id(at);
            if parent == at {
                return None;
            }
            match nodes.kind(parent) {
                oxc_ast::AstKind::ParenthesizedExpression(_) => at = parent,
                oxc_ast::AstKind::VariableDeclarator(d) => {
                    let BindingPattern::BindingIdentifier(b) = &d.id else { return None };
                    break (b.symbol_id.get()?, self.binding_sym(b)?);
                }
                oxc_ast::AstKind::AssignmentExpression(a) if a.operator == AssignmentOperator::Assign => {
                    let AssignmentTarget::AssignmentTargetIdentifier(r) = &a.left else { return None };
                    let local = scoping.get_reference(r.reference_id.get()?).symbol_id()?;
                    break (local, self.sym_of(r)?);
                }
                _ => return None,
            }
        };
        match nodes.kind(scoping.symbol_declaration(local)) {
            oxc_ast::AstKind::VariableDeclarator(d) if d.type_annotation.is_some() => Some(sym),
            _ => None,
        }
    }

    fn consumed_as_value(&self, id: NodeId) -> bool {
        let unit = self.graph.unit(self.file);
        let Some(mut at) = unit.local_node_id(id) else { return false };
        let nodes = unit.semantic.nodes();
        loop {
            let parent = nodes.parent_id(at);
            if parent == at {
                return false;
            }
            match nodes.kind(parent) {
                oxc_ast::AstKind::ParenthesizedExpression(_) => at = parent,
                oxc_ast::AstKind::VariableDeclarator(d) => {
                    return d.init.as_ref().is_some_and(|e| e.without_parentheses().node_id() == nodes.kind(at).node_id());
                }
                oxc_ast::AstKind::AssignmentExpression(a) => return a.right.node_id() == nodes.kind(at).node_id(),
                oxc_ast::AstKind::ReturnStatement(_) => return true,
                oxc_ast::AstKind::ArrowFunctionExpression(f) => {
                    return f
                        .body
                        .as_expression()
                        .is_some_and(|ex| ex.without_parentheses().node_id() == nodes.kind(at).node_id());
                }
                oxc_ast::AstKind::CallExpression(c) => return c.callee.node_id() != nodes.kind(at).node_id(),
                oxc_ast::AstKind::NewExpression(n) => return n.callee.node_id() != nodes.kind(at).node_id(),
                oxc_ast::AstKind::ObjectProperty(p) => return p.value.node_id() == nodes.kind(at).node_id(),
                // An element of an array literal, which is stored as it is.
                oxc_ast::AstKind::ArrayExpression(_) => return true,
                _ => return false,
            }
        }
    }

    /// Whether an optional link on this chain can stop it before the end.
    ///
    /// `?.` on something that cannot be nullish stops nothing, and `tsc` types
    /// it as though it were not written, so the question is about the object's
    /// type as well as about the syntax.
    fn chain_bails(&self, e: &Expression<'a>) -> bool {
        let stops =
            |o: &Expression<'a>, optional: bool| optional && self.ty_at(o.node_id()).is_opt();
        match e {
            Expression::StaticMemberExpression(m) => {
                stops(&m.object, m.optional) || self.chain_bails(&m.object)
            }
            Expression::ComputedMemberExpression(m) => {
                stops(&m.object, m.optional) || self.chain_bails(&m.object)
            }
            Expression::CallExpression(c) => {
                stops(&c.callee, c.optional) || self.chain_bails(&c.callee)
            }
            _ => false,
        }
    }

    /// What a union holding a promise settles with, `Awaited<T>`: each
    /// promise for what it fulfils with and every other member as it is, and
    /// `None` for a union with no promise in it.
    pub(super) fn awaited_union(&mut self, t: &Ty, span: Span) -> Option<Ty> {
        let members = self.a.tagged_members(t.inner())?;
        if !members.iter().any(|m| matches!(m, Ty::Promise(_))) {
            return None;
        }
        let mut u = UnionParts::default();
        for m in members {
            match m {
                Ty::Promise(inner) => self.collect_member(Arc::unwrap_or_clone(inner), &mut u),
                other => self.collect_member(other, &mut u),
            }
        }
        if let Some(n) = t.nullish() {
            u.n = u.n.union(n);
        }
        Some(self.assemble_union(span, u))
    }

    /// The member of a tagged type a literal is going to be.
    ///
    /// The expression is checked before the type: this runs for every
    /// expression that has a hint at all, and reaching for a tagged type's
    /// member list first meant copying one per expression in the program.
    fn member_hint(&self, e: &Expression<'a>, hint: &Ty) -> Option<Ty> {
        let want: fn(&Ty) -> bool = match e {
            Expression::ArrayExpression(_) => |t| matches!(t, Ty::Array(_)),
            Expression::ObjectExpression(_) => {
                |t| matches!(t, Ty::Dict(_) | Ty::Shape(_) | Ty::Iface(_) | Ty::Indexed { .. })
            }
            _ => return None,
        };
        if !matches!(hint.inner(), Ty::Sum(_) | Ty::Unknown) {
            return None;
        }
        let members = self.a.tagged_members(hint.inner())?;
        // Several object members and one literal: the keys it wrote are what
        // says which of them it is going to be. Taking the first meant
        // `{ b: "s" }` in an `A | B` was typed against `A`'s layout, which
        // reads as a missing property rather than as the other member.
        if let Expression::ObjectExpression(o) = e {
            // A spread brings keys the literal does not write, which only a
            // record has room for whatever they are: the written keys do not
            // say which layout `{ "Content-Type": t, ...headers }` is.
            if o.properties.iter().any(|p| matches!(p, ObjectPropertyKind::SpreadProperty(_)))
                && let Some(record) = members.iter().find(|m| matches!(m, Ty::Dict(_)))
            {
                return Some(record.clone());
            }
            let keys: Vec<String> = o
                .properties
                .iter()
                .filter_map(|p| match p {
                    ObjectPropertyKind::ObjectProperty(prop) => {
                        crate::infer::decl::prop_name(&prop.key)
                    }
                    _ => None,
                })
                .collect();
            fn shape_and_index<'s>(shapes: &'s [Shape], m: &'s Ty) -> Option<(&'s Shape, Option<&'s Ty>)> {
                let shape = match m.inner() {
                    Ty::Shape(i) | Ty::Iface(i) => shapes.get(*i as usize)?,
                    _ => return None,
                };
                let index_val = match m.peel_opt() {
                    Ty::Indexed { value, .. } => Some(value.as_ref()),
                    _ => shape.index_value.as_ref(),
                };
                Some((shape, index_val))
            }
            let shapes = &self.a.shapes;
            // Literal property values rule out incompatible members before a
            // contextual type is chosen. Keys alone cannot distinguish two
            // variants that both declare `done` and `value`.
            let fits = |shape: &Shape, index_val: Option<&Ty>| {
                if keys.len() == o.properties.len()
                    && shape.fields.iter().any(|f| {
                        !keys.contains(&f.name)
                            && !f.optional
                            && !f.ty.nullish().is_some_and(|n| n.undef)
                    })
                {
                    return false;
                }
                o.properties.iter().all(|p| {
                    let ObjectPropertyKind::ObjectProperty(p) = p else { return true };
                    let Some(name) = crate::infer::decl::prop_name(&p.key) else { return true };
                    let target_ty = match shape.field(&name) {
                        Some((_, field)) => &field.ty,
                        None => match index_val {
                            Some(iv) => iv,
                            None => return false,
                        },
                    };
                    let literal = match p.value.without_parentheses() {
                        Expression::BooleanLiteral(b) => Ty::BoolLit(b.value),
                        Expression::StringLiteral(s) => Ty::StrLit(s.value.to_string()),
                        Expression::NumericLiteral(n) => crate::infer::decl::whole(n.value)
                            .map_or(Ty::Num, |v| Ty::NumSet(vec![v])),
                        Expression::NullLiteral(_) => Ty::Null,
                        _ => return true,
                    };
                    self.compatible(&literal, target_ty)
                })
            };
            let missing_required = |shape: &Shape| {
                shape
                    .fields
                    .iter()
                    .filter(|f| {
                        !keys.contains(&f.name)
                            && !f.optional
                            && !f.ty.nullish().is_some_and(|n| n.undef)
                    })
                    .count()
            };
            // The member whose field list is exactly what was written, and
            // failing that the one that has room for all of it (preferring
            // members with no unsatisfied required fields when spreads are present).
            let exact = members.iter().find(|m| {
                shape_and_index(shapes, m).is_some_and(|(s, idx)| {
                    fits(s, idx)
                        && s.fields.len() == keys.len()
                        && keys.iter().all(|k| s.field(k).is_some())
                })
            });
            let covers_all_req = || {
                members.iter().find(|m| {
                    shape_and_index(shapes, m).is_some_and(|(s, idx)| {
                        fits(s, idx)
                            && missing_required(s) == 0
                            && keys.iter().all(|k| s.field(k).is_some())
                    })
                })
            };
            let covers = || {
                members.iter().find(|m| {
                    shape_and_index(shapes, m)
                        .is_some_and(|(s, idx)| fits(s, idx) && keys.iter().all(|k| s.field(k).is_some()))
                })
            };
            let best_indexed = |require_all: bool| -> Option<&Ty> {
                let mut best: Option<(&Ty, usize)> = None;
                for m in &members {
                    let Some((s, idx)) = shape_and_index(shapes, m) else { continue };
                    if idx.is_none() || !fits(s, idx) {
                        continue;
                    }
                    if require_all && missing_required(s) != 0 {
                        continue;
                    }
                    let declared = keys.iter().filter(|k| s.field(k).is_some()).count();
                    if best.is_none_or(|(_, score)| declared > score) {
                        best = Some((m, declared));
                    }
                }
                best.map(|(m, _)| m)
            };
            if let Some(m) = exact
                .or_else(covers_all_req)
                .or_else(covers)
                .or_else(|| best_indexed(true))
                .or_else(|| best_indexed(false))
            {
                return Some(m.clone());
            }
            // Several record members and one literal, where the layouts above
            // said nothing because a record has none. What the property values
            // were written as is what says which: `{ a: ["x"] }` against
            // `Record<string, string> | Record<string, string[]>` is the second,
            // and taking the first reported `expected string, found string[]`
            // at every property.
            //
            // Read from the syntax for the reason the array rule below is:
            // this runs before the expression is typed, and typing it is what
            // the hint is for.
            let vals: Vec<&Expression<'a>> = o
                .properties
                .iter()
                .filter_map(|p| match p {
                    ObjectPropertyKind::ObjectProperty(prop) => Some(&prop.value),
                    _ => None,
                })
                .collect();
            let shaped = |x: &Expression<'a>| match x {
                Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => Some("string"),
                Expression::NumericLiteral(_) => Some("number"),
                Expression::BooleanLiteral(_) => Some("boolean"),
                Expression::ArrayExpression(_) => Some("array"),
                Expression::ObjectExpression(_) => Some("object"),
                _ => None,
            };
            let mut kinds = vals.iter().map(|v| shaped(v));
            if let Some(Some(first)) = kinds.next()
                && !vals.is_empty() && kinds.all(|k| k == Some(first))
            {
                let kind_fits = |v: &Ty| {
                    matches!(
                        (first, v.inner()),
                        ("string", Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
                            | ("number", Ty::Num | Ty::NumSet(_))
                            | ("boolean", Ty::Bool | Ty::BoolLit(_))
                            | ("array", Ty::Array(_) | Ty::Tuple(_))
                            | ("object", Ty::Dict(_) | Ty::Shape(_) | Ty::Iface(_))
                    )
                };
                // A record of a union holds each of its members: one of
                // `string | string[]` takes a string as well as an array.
                let fits = |v: &Ty| {
                    kind_fits(v)
                        || self.a.tagged_members(v.inner()).is_some_and(|ms| ms.iter().any(kind_fits))
                };
                let hit =
                    members.iter().find(|m| matches!(m, Ty::Dict(v) if fits(v)));
                if let Some(m) = hit {
                    return Some(m.clone());
                }
            }
            // Nothing written says which kind of record it is, an empty one or
            // one holding values of more than one: the record of either, which
            // is the table any of them may be stored into.
            if let Some(either) = self.a.record_of_either(&members) {
                return Some(either);
            }
        }
        // The same question for an array literal: several array members and
        // one literal, and what it wrote is what says which. Taking the first
        // typed `["a"]` in a `string[] | number[]` against `number[]`.
        //
        // Read from the syntax rather than by typing the elements, because
        // this runs before the expression is typed and typing it here is what
        // the hint is for.
        if let Expression::ArrayExpression(a) = e {
            let kind = |x: &Expression<'a>| match x {
                Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => Some("string"),
                Expression::NumericLiteral(_) => Some("number"),
                Expression::BooleanLiteral(_) => Some("boolean"),
                _ => None,
            };
            let mut kinds = a.elements.iter().filter_map(|el| el.as_expression()).map(kind);
            if let Some(Some(first)) = kinds.next()
                && kinds.all(|k| k == Some(first))
            {
                {
                    let fits = |el: &Ty| {
                        matches!(
                            (first, el),
                            ("string", Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
                                | ("number", Ty::Num | Ty::NumSet(_))
                                | ("boolean", Ty::Bool | Ty::BoolLit(_))
                        )
                    };
                    let hit = members
                        .iter()
                        .find(|m| matches!(m, Ty::Array(el) if fits(el)));
                    if let Some(m) = hit {
                        return Some(m.clone());
                    }
                }
            }
        }
        if let Expression::ArrayExpression(a) = e
            && a.elements.iter().all(|el| el.as_expression().is_some())
        {
            let kind = |x: &Expression<'a>| match x {
                Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => Some("string"),
                Expression::NumericLiteral(_) => Some("number"),
                Expression::BooleanLiteral(_) => Some("boolean"),
                _ => None,
            };
            // A tuple member is picked by its length as well: two of them
            // in one sum differ by how many elements they hold, which is
            // exactly what the literal wrote. Whatever its first element is:
            // `[[], emptyParam]` against a router's two result tuples is the
            // one of two.
            let n = a.elements.len();
            let kinds: Vec<Option<&str>> =
                a.elements.iter().filter_map(|el| el.as_expression()).map(kind).collect();
            let fitting: Vec<&Ty> = members.iter().filter(|m| match m {
                Ty::Tuple(items) => {
                    items.len() == n
                        && items.iter().zip(&kinds).all(|(want, got)| {
                            matches!(
                                (got, want),
                                (Some("string"), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
                                    | (Some("number"), Ty::Num | Ty::NumSet(_))
                                    | (Some("boolean"), Ty::Bool | Ty::BoolLit(_))
                                    | (None, _)
                            )
                        })
                }
                _ => false,
            }).collect();
            // Only where one member is the literal's: two of the same length,
            // `[key, { _tag: "String", value }]` beside the `"File"` one, are
            // told apart by what the elements are, which typing them decides.
            if let [m] = fitting.as_slice() {
                return Some((*m).clone());
            }
        }
        // Failing those, the one member a literal written out could be by
        // what its nested literals wrote: `[[["h", r], { name: "s" }]]`
        // against the router's two result arrays is the one whose record
        // holds strings.
        let deep: Vec<&Ty> = members.iter()
            .filter(|m| (want(m) || matches!(m, Ty::Tuple(_))) && self.literal_fits(e, m))
            .collect();
        if let [m] = deep.as_slice() {
            return Some((*m).clone());
        }
        members.into_iter().find(want)
    }

    /// Whether a literal could be a value of `t` by what it wrote, read from
    /// the syntax: a string, number or boolean written out is that, and an
    /// array or object literal is its parts. Anything else could be anything.
    fn literal_fits(&self, e: &Expression<'a>, t: &Ty) -> bool {
        let orig_t = t;
        let t = t.inner();
        if matches!(t, Ty::Unknown | Ty::Any) {
            return true;
        }
        if let Some(members) = self.a.tagged_members(t)
            && matches!(t, Ty::Sum(_))
        {
            return members.iter().any(|m| self.literal_fits(e, m));
        }
        match e.without_parentheses() {
            Expression::StringLiteral(l) => self.compatible(&Ty::StrLit(l.value.to_string()), t),
            Expression::TemplateLiteral(_) => self.compatible(&Ty::Str, t),
            Expression::NumericLiteral(n) => {
                let lit = crate::infer::decl::whole(n.value).map_or(Ty::Num, |v| Ty::NumSet(vec![v]));
                self.compatible(&lit, t)
            }
            Expression::BooleanLiteral(b) => self.compatible(&Ty::BoolLit(b.value), t),
            Expression::ArrayExpression(a) => {
                let els: Vec<&Expression<'a>> = a.elements.iter().filter_map(|el| el.as_expression()).collect();
                if els.len() != a.elements.len() {
                    return true;
                }
                match t {
                    Ty::Array(el) => els.iter().all(|x| self.literal_fits(x, el)),
                    Ty::Tuple(items) => items.len() == els.len() && els.iter().zip(items.iter()).all(|(x, i)| self.literal_fits(x, i)),
                    _ => false,
                }
            }
            Expression::ObjectExpression(o) => {
                let props: Option<Vec<(String, &Expression<'a>)>> = o.properties.iter().map(|p| match p {
                    ObjectPropertyKind::ObjectProperty(p) => crate::infer::decl::prop_name(&p.key).map(|k| (k, &p.value)),
                    ObjectPropertyKind::SpreadProperty(_) => None,
                }).collect();
                let Some(props) = props else { return true };
                match t {
                    Ty::Dict(v) => props.iter().all(|(_, x)| self.literal_fits(x, v)),
                    Ty::Shape(i) | Ty::Iface(i) => self.a.shapes.get(*i as usize).is_some_and(|shape| {
                        let index_val = match orig_t.peel_opt() {
                            Ty::Indexed { value, .. } => Some(value.as_ref()),
                            _ => shape.index_value.as_ref(),
                        };
                        props.iter().all(|(k, x)| match shape.field(k) {
                            Some((_, f)) => self.literal_fits(x, &f.ty),
                            None => index_val.is_some_and(|iv| self.literal_fits(x, iv)),
                        })
                    }),
                    _ => false,
                }
            }
            _ => true,
        }
    }

    fn tc_expr_inner(&mut self, e: &'a Expression<'a>, hint: Option<&Ty>) -> Ty {
        if let Some(class) = self.class_value(e)
            && self.a.classes.contains_key(&class)
        {
            if !self.a.classes[&class].is_abstract {
                self.constructed(&class);
            }
            self.a.class_values.insert(class.clone());
            return Ty::Fn(Arc::new(self.class_value_type(&class)));
        }
        match e {
            Expression::NullLiteral(_) => Ty::Null,
            Expression::ClassExpression(class) => self.local_class(class),
            // The same rule a string literal follows below: a numeric literal
            // takes its literal type only where one is wanted, so `let n = 1`
            // stays a `number` the way `let` does in TypeScript. Where the
            // hint is a set, the literal is kept even if it is not a member,
            // so the error reads `expected 100 | 101, found 999` rather than
            // naming `number`.
            Expression::NumericLiteral(nl) if self.wants_num_lit(hint) => {
                match crate::infer::decl::whole(nl.value) {
                    Some(v) => Ty::NumSet(vec![v]),
                    None => Ty::Num,
                }
            }
            Expression::NumericLiteral(_) => Ty::Num,
            // `-1` is a unary minus over a literal rather than a literal, so a
            // set that holds one is reached through this arm rather than the
            // one above. Nothing else about the expression changes: it folds
            // to the same constant it always did.
            Expression::UnaryExpression(ue)
                if ue.operator == UnaryOperator::UnaryNegation
                    && self.wants_num_lit(hint) =>
            {
                match &ue.argument {
                    Expression::NumericLiteral(nl) => {
                        match crate::infer::decl::whole(-nl.value) {
                            Some(v) => Ty::NumSet(vec![v]),
                            None => Ty::Num,
                        }
                    }
                    other => {
                        self.tc_expr(other, None);
                        Ty::Num
                    }
                }
            }
            Expression::BigIntLiteral(_) => Ty::BigInt,
            Expression::BooleanLiteral(b) => {
                if self.const_ctx || self.hint_has(hint, &|t| matches!(t, Ty::BoolLit(_))) {
                    Ty::BoolLit(b.value)
                } else {
                    Ty::Bool
                }
            },
            // A string literal takes a literal type only where one is wanted.
            // Everywhere else it is a `string`, so `let s = "a"` stays widened
            // the way `let` does in TypeScript. Giving it the literal type even
            // when it does not match the hint is deliberate: the error then
            // reads `expected "a", found "b"` rather than naming `string`.
            Expression::StringLiteral(sl) => match hint.map(Ty::inner) {
                _ if self.wants_str_lit(hint) => Ty::StrLit(sl.value.as_str().to_string()),
                // Under a `const` type parameter the narrowest type is what
                // the call site wants, so the literal is kept where nothing
                // else asked for one.
                _ if self.const_ctx => Ty::StrLit(sl.value.as_str().to_string()),
                _ => Ty::Str,
            },
            // A pattern is parsed where it is written, and refused there
            // too: what a matcher cannot be emitted for is named at the
            // pattern rather than at the call that would have used it.
            Expression::RegExpLiteral(r) => {
                let src = r.regex.pattern.text.as_str().to_string();
                let flags = r.regex.flags.to_string();
                // Where the position wants a value rather than a match, this
                // is the object over the same matcher: `new RegExp(/re/)`
                // already builds one and the pattern is compiled either way.
                // Without it a wrapper taking a `RegExp` could only ever be
                // called with `new RegExp("...")`, which is the shape
                // `t.assert.match(s, /re/)` has.
                // So is one written where a pattern cannot go and the object
                // can: an `unknown`, an element of `unknown[]`.
                let as_value = hint.is_some_and(|h| {
                    h.inner() == &Ty::RegExp
                        || (!self.compatible(&Ty::Regex, h) && self.compatible(&Ty::RegExp, h))
                });
                match crate::regex::parse(&src, &flags) {
                    Ok(re) => {
                        let i = self.intern_regex(re);
                        self.a.regex_at.insert(e.node_id(), i);
                        if as_value { Ty::RegExp } else { Ty::Regex }
                    }
                    Err(msg) => {
                        self.err(r.span, format!("this pattern is not supported: {msg}"));
                        Ty::Regex
                    }
                }
            }
            Expression::TemplateLiteral(t) => {
                // An array interpolates as its elements joined by commas and
                // a class as the `toString` it declares, which is what node
                // does and what `String(x)` here now answers; a type with
                // neither is named where the conversion is built rather than
                // here, so the two spellings cannot disagree.
                let fold = self.const_ctx || self.wants_str_lit(hint);
                if fold && t.expressions.is_empty() {
                    let quasi = t.quasis.first().map_or_else(String::new, |q| {
                        q.value
                            .cooked
                            .as_ref()
                            .map_or_else(|| q.value.raw.to_string(), |c| c.to_string())
                    });
                    return Ty::StrLit(quasi);
                }
                let mut folded = fold.then(|| {
                    t.quasis.first().map_or_else(String::new, |q| {
                        q.value
                            .cooked
                            .as_ref()
                            .map_or_else(|| q.value.raw.to_string(), |c| c.to_string())
                    })
                });
                for (i, x) in t.expressions.iter().enumerate() {
                    let ty = self.tc_expr(x, None);
                    if matches!(ty, Ty::Void) {
                        self.err(x.span(), format!("cannot interpolate a `{}`", self.a.show(&ty)));
                    }
                    if let Some(buf) = &mut folded {
                        let part = match (&ty, x.without_parentheses()) {
                            (Ty::StrLit(s), _) => Some(s.clone()),
                            (Ty::NumSet(ns), _) if ns.len() == 1 => Some(ns[0].to_string()),
                            (Ty::BoolLit(b), _) => Some(if *b { "true" } else { "false" }.into()),
                            (Ty::Null, _) => Some("null".into()),
                            (Ty::Undef, _) => Some("undefined".into()),
                            (Ty::Str, Expression::StringLiteral(sl)) => Some(sl.value.as_str().to_string()),
                            (Ty::Num, Expression::NumericLiteral(nl)) => {
                                crate::infer::decl::whole(nl.value).map(|v| v.to_string())
                            }
                            (Ty::Bool, Expression::BooleanLiteral(bl)) => {
                                Some(if bl.value { "true" } else { "false" }.into())
                            }
                            _ => None,
                        };
                        if let Some(part) = part {
                            buf.push_str(&part);
                            if let Some(q) = t.quasis.get(i + 1) {
                                if let Some(cooked) = &q.value.cooked {
                                    buf.push_str(cooked.as_str());
                                } else {
                                    buf.push_str(q.value.raw.as_str());
                                }
                            }
                        } else {
                            folded = None;
                        }
                    }
                }
                if let Some(s) = folded {
                    Ty::StrLit(s)
                } else {
                    Ty::Str
                }
            }
            Expression::ParenthesizedExpression(p) => self.tc_expr(&p.expression, hint),
            Expression::TSNonNullExpression(p) => {
                let t = self.tc_expr(&p.expression, None);
                t.peel_opt().clone()
            }
            // A constructor function cast to the type `tsc` is told it has
            // is the function, which is what `new` runs.
            Expression::TSAsExpression(a) if self.a.ctor_inits.contains(&a.node_id()) => {
                self.tc_expr(crate::infer::cast_inner(&a.expression), hint)
            }
            Expression::TSAsExpression(a) => {
                // `as const` is not a type to reinterpret to: it asks for the
                // narrowest type the expression can have, which for everything
                // this compiler holds is the one it already has.
                if is_const_assertion(&a.type_annotation) {
                    // `true as const` is `true`, which is what makes it a
                    // discriminant: `ok ? { ok: true as const, value } :
                    // { ok: false as const, error }` narrows on `r.ok`.
                    if let Expression::BooleanLiteral(b) = a.expression.without_parentheses() {
                        let t = Ty::BoolLit(b.value);
                        self.set_ty(a.expression.node_id(), t.clone());
                        return t;
                    }
                    // `"all" as const` is `"all"` and `7 as const` is `7`, so
                    // `flag ? ("all" as const) : names` is the literal or the
                    // list rather than a string or the list.
                    let literal = match a.expression.without_parentheses() {
                        Expression::StringLiteral(s) => Some(Ty::StrLit(s.value.to_string())),
                        Expression::NumericLiteral(n) if n.value.fract() == 0.0 && n.value.abs() < 9.0e15 => {
                            Some(Ty::NumSet(vec![n.value as i64]))
                        }
                        _ => None,
                    };
                    if let Some(t) = literal {
                        let inner = a.expression.without_parentheses();
                        let _ = self.tc_expr(inner, Some(&t));
                        self.set_ty(inner.node_id(), t.clone());
                        return t;
                    }
                    // `[a, b] as const` is a pair rather than a list of
                    // whatever the two have in common, which is the whole
                    // reason a program writes it: without the assertion the
                    // elements are joined and the positions are lost.
                    if let Expression::ArrayExpression(arr) = &a.expression
                        && hint.is_none()
                        && let Some(t) = self.const_array_ty(arr)
                    {
                        self.set_ty(a.expression.node_id(), t.clone());
                        return t;
                    }
                    // `{ a: "x" } as const` is `{ a: "x" }` rather than
                    // `{ a: string }`, which is the other half of what a
                    // program writes the assertion for and the half that was
                    // missing: an object literal was typed as though the
                    // assertion were not there, so
                    // `(typeof t)[keyof typeof t]` over one answered `string`
                    // where `tsc` answers the union of its values.
                    if let Expression::ObjectExpression(o) = &a.expression
                        && hint.is_none()
                        && let Some(t) = self.const_object_ty(o)
                    {
                        self.set_ty(a.expression.node_id(), t.clone());
                        return t;
                    }
                    // Anything else is read as a `const` type parameter's
                    // argument is, each part keeping the literal it has: an
                    // object with a property that is not written as a
                    // literal, `{ group, exact: cli.exact } as const`, was
                    // read as though the assertion were not there, and
                    // `group` widened to `string`.
                    let saved = std::mem::replace(&mut self.const_ctx, true);
                    let t = self.tc_expr(&a.expression, hint);
                    self.const_ctx = saved;
                    return t;
                }
                let want = self.resolve(&a.type_annotation);
                // `never` is the bottom type. When the position already accepts
                // the underlying value's type (such as `styleText(5 as never, x)`
                // where the parameter is `unknown`), keep `got` so boxing and
                // array widening see the real runtime value; otherwise answer
                // `never` so `x as never` satisfies any expected type as in `tsc`.
                if want == Ty::Never {
                    let got = self.tc_expr(&a.expression, hint);
                    if let Some(h) = hint
                        && *h != Ty::Never
                        && self.compatible(&got, h)
                    {
                        return got;
                    }
                    return Ty::Never;
                }
                let asserted = match a.expression.without_parentheses() {
                    Expression::ObjectExpression(o) => Some(o.node_id()),
                    _ => None,
                };
                let outer = std::mem::replace(&mut self.asserted_literal, asserted);
                let annotated_fn = match a.expression.without_parentheses() {
                    Expression::FunctionExpression(f) => {
                        let has_params = !f.params.items.is_empty() || f.params.rest.is_some();
                        (has_params || f.return_type.is_some())
                            && f.params.items.iter().all(|p| p.type_annotation.is_some())
                            && f.params.rest.as_ref().is_none_or(|r| r.type_annotation.is_some())
                    }
                    Expression::ArrowFunctionExpression(f) => {
                        let has_params = !f.params.items.is_empty() || f.params.rest.is_some();
                        (has_params || f.return_type.is_some())
                            && f.params.items.iter().all(|p| p.type_annotation.is_some())
                            && f.params.rest.as_ref().is_none_or(|r| r.type_annotation.is_some())
                    }
                    _ => false,
                };
                let expr_hint = (!annotated_fn).then_some(&want);
                let got = self.tc_expr(&a.expression, expr_hint);
                self.asserted_literal = outer;
                // `{ level: 0 } as object` handed to a parameter that names its
                // fields. `tsc` takes an `object` where a type of optional
                // properties is wanted, and the value is the literal, so it
                // goes in as the literal would: as `object` it is a tagged
                // value, which no position reading fields can take.
                if let Some(h) = hint
                    && matches!(h.inner(), Ty::Iface(_) | Ty::Shape(_))
                    && matches!(crate::infer::cast_inner(&a.expression), Expression::ObjectExpression(_))
                    && want == Ty::Sum(self.intern_sum(crate::ty::object_members()))
                    && self.compatible(&got, h)
                {
                    return got;
                }
                // A constructor remains the same runtime value through an
                // `any` assertion. Preserve its known entry and layout so a
                // factory can return it through a construct signature.
                if matches!(&a.type_annotation, TSType::TSAnyKeyword(_))
                    && matches!(&got, Ty::Fn(sig) if sig.produces_constructor())
                {
                    return got;
                }
                if matches!(want, Ty::Any) {
                    let _ = self.compatible(&got, &Ty::Unknown);
                }
                // A widening is an assignment written the other way round: a
                // member as its sum, a subclass as its base, anything as an
                // `unknown`. The conversion is the one an assignment would
                // make, so there is no reinterpretation in it either.
                //
                // Narrowing is not here. `unknown as T` wants a tag test and a
                // throw, and `Record<string, A> as Record<string, B>` is a
                // wrong load rather than a missing feature.
                // A tagged value narrowed to one of its members is the one
                // assertion that can be checked rather than reinterpreted: the
                // tag says which member is in there, so the read is guarded
                // and a value that is not that member stops the program by
                // name. That is what `next as Record<string, unknown>` after a
                // `typeof` test means, and the alternative to it is a wrong
                // load rather than a missing feature.
                // An explicitly erased function keeps closure storage under
                // its asserted property contract. Fixed object offsets cannot
                // represent that value; all accesses must use a witness.
                // And `x as unknown as T` over an object is that object read at
                // `T`, which is a view: the members it has are read off it and
                // the ones it lacks are absent, the way a probe for a member a
                // value may not have expects.
                // An object literal cast through `unknown`/`any` into a shape
                // whose fields it already populates — with `null`/`undefined`
                // placeholders for pointer-typed fields (e.g. linked-list node
                // constructors `{ prev: null, next: null } as unknown as Node`)
                // — is allocated directly with the target shape layout rather
                // than wrapping a mismatched temporary shape in a witness.
                if let Ty::Shape(shape) = want.inner()
                    && !want.is_opt()
                    && let Some(source) = super::cast_to_any(&a.expression)
                    && let Expression::ObjectExpression(o) = source.without_parentheses()
                    && self.try_init_shape_through_unknown(o, *shape, &want)
                {
                    self.a.cast_stores.insert(a.node_id());
                    return want;
                }
                if let Ty::Shape(shape) | Ty::Iface(shape) = want.inner()
                    && let Some(source) = super::cast_to_any(&a.expression)
                    && matches!(self.tc_expr(source, None).inner(), Ty::Fn(_) | Ty::Class(_) | Ty::Shape(_) | Ty::Iface(_))
                {
                    self.viewed.borrow_mut().insert(*shape);
                }
                if matches!(got.inner(), Ty::Unknown | Ty::Dict(_))
                    && matches!(want.inner(), Ty::Shape(_) | Ty::Array(_) | Ty::Dict(_) | Ty::Tuple(_) | Ty::Union(_))
                {
                    self.order_reads.borrow_mut().insert(want.clone());
                }
                // `x as T` where `x` is `T | undefined` is `x!` written the
                // other way round, and it is how a great deal of TypeScript
                // is written: `f32[0] as number` after an indexed read, which
                // this refused while `f32[0]!` was accepted. The nullish part
                // is the whole of what is being asserted away, so the value in
                // hand is already a `T` and reading it out is what `!` does.
                let unwrapping = match (&got, &want) {
                    (Ty::Opt(g, has), Ty::Opt(w, keeps)) => {
                        (!keeps.null || has.null)
                            && (!keeps.undef || has.undef)
                            && (g == w || self.compatible(g, w))
                    }
                    _ => {
                        got.is_opt()
                            && (*got.inner() == want || (!want.is_opt() && self.compatible(got.inner(), &want)))
                    }
                };
                let indexed = if let Ty::Indexed { object, value } = want.peel_opt() {
                    if self.compatible(&got, object) {
                        true
                    } else if let Ty::Dict(gv) = got.inner()
                        && self.compatible(gv, value)
                        && matches!(object.inner(), Ty::Iface(_) | Ty::Shape(_))
                    {
                        if let Ty::Shape(si) = object.inner() {
                            self.viewed.borrow_mut().insert(*si);
                        }
                        let _ = self.compatible(&got, &Ty::Unknown);
                        let _ = self.compatible(gv, &Ty::Unknown);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };
                // `event as KeyEvent`: a base narrowed to a class under it,
                // which the builder tests the way `instanceof` does and stops
                // on where the value is something else.
                let downcast = Self::downcast_base(&self.a, &got, &want).is_some();
                // A record that is a part of node's object, asserted to a type
                // naming a member it leaves out: the relation refuses it, and
                // this is the sentence that says which member.
                if let Some(why) = crate::api::record::left_out(&self.a.shapes, &got, &want) {
                    self.err(a.span, why);
                } else if !downcast
                    && !unwrapping
                    && !indexed
                    && !crate::ty::reads_unknown_slots(&got, &want)
                    && !self.rebrand(&got, &want)
                    && !self.narrows_from_any(&got, &want)
                    && !self.asserted_layout(&got, &want)
                    // Everything else an assertion reads is one rule, which
                    // the builder asks again to make the reading. Evaluate this
                    // before the shape/iface fallback so `asserted` promotes
                    // `got` and `want` into `self.viewed` (`Ty::Iface`).
                    && self.type_relation().asserted(&got, &want).is_none()
                    && !(matches!(got.inner(), Ty::Iface(_) | Ty::Shape(_)) && !matches!(want, Ty::Any) && self.compatible(&want, &got))
                {
                    let (g, w) = (self.a.show(&got), self.a.show(&want));
                    self.err(a.span, format!("cannot reinterpret `{g}` as `{w}`"));
                }
                want
            }
            // `satisfies` checks and changes nothing: the expression keeps its
            // own type, which is the whole difference from `as`.
            Expression::TSSatisfiesExpression(a) => {
                let want = self.resolve(&a.type_annotation);
                // `satisfies` checks a value against a type and answers the
                // value's own type, which is the whole reason to write it
                // rather than an annotation. So a hint that would widen the
                // value is not passed: `{ a: 1 } satisfies Record<string,
                // number>` keeps its two fields, where taking the hint made it
                // a record and every read of one optional.
                let widens = matches!(want.inner(), Ty::Dict(_))
                    && matches!(&a.expression, Expression::ObjectExpression(_));
                let hint = (!widens).then_some(&want);
                let got = self.tc_expr(&a.expression, hint);
                self.check(a.expression.span(), &got, &want);
                got
            }
            Expression::Identifier(id) => match self.sym_of(id) {
                Some(s) => {
                    if (self.cur_fn.is_some() || self.runs_elsewhere)
                        && self.a.is_global.contains(&s)
                    {
                        self.a.captured.insert(s);
                    }
                    if let Some(t) = self.scope_port(id, s) {
                        return t;
                    }
                    // What the binding holds here, read off the flow graph:
                    // its declared type, narrowed by every test and store on
                    // the paths into this read.
                    if let Some(declared) = self.var_ty_of(s).cloned() {
                        if declared == Ty::Never {
                            return Ty::Never;
                        }
                        if let Some(t) = self.flow_ty(e, &declared)
                            && t != declared
                            && !(self.a.boxed.contains(&s) && is_unit(&t))
                            && !(matches!(t, Ty::Undef | Ty::Null)
                                && !matches!(hint, Some(Ty::Undef | Ty::Null | Ty::Void))
                                && hint.is_none_or(|want| self.compatible(&declared, want))
                                && !self.const_initialised_absent(s))
                        {
                            // When a captured mutable variable's checked flow type is
                            // `never` (`tsc` accepted it because it does not track writes
                            // inside closures), narrow the boxed sum to the subset of
                            // members compatible with `hint` so the builder emits a
                            // guarded runtime tag check.
                            if self.a.boxed.contains(&s)
                                && let Some(want) = hint
                                && !matches!(want, Ty::Void | Ty::Never | Ty::Any | Ty::Unknown)
                                && !self.compatible(&t, want)
                                && {
                                    let unit = self.file;
                                    let ct = self.checked_type(e.node_id());
                                    self.checked.as_deref_mut().is_some_and(|ch| {
                                        ct.is_some_and(|ct| {
                                            matches!(ch.checker.view(ct), checker::TypeView::Never)
                                        }) || ch
                                            .file_of
                                            .get(unit as usize)
                                            .copied()
                                            .flatten()
                                            .is_some_and(|file| {
                                                ch.checker.is_tsc_closure_never(file, e.node_id())
                                            })
                                    })
                                }
                                && let Some(members) = self.a.tagged_members(t.inner())
                            {
                                let kept: Vec<Ty> = members
                                    .into_iter()
                                    .filter(|m| self.compatible(m, want))
                                    .collect();
                                if !kept.is_empty() {
                                    let mut parts = super::UnionParts::default();
                                    for m in kept {
                                        self.collect_member(m, &mut parts);
                                    }
                                    return self.assemble_union(e.span(), parts);
                                }
                            }
                            return t;
                        }
                        if self.a.boxed.contains(&s)
                            && let Some(want) = hint
                            && !matches!(want, Ty::Void | Ty::Never | Ty::Any | Ty::Unknown)
                            && !self.compatible(&declared, want)
                            && {
                                let unit = self.file;
                                let ct = self.checked_type(e.node_id());
                                self.checked.as_deref_mut().is_some_and(|ch| {
                                    ct.is_some_and(|ct| {
                                        matches!(ch.checker.view(ct), checker::TypeView::Never)
                                    }) || ch
                                        .file_of
                                        .get(unit as usize)
                                        .copied()
                                        .flatten()
                                        .is_some_and(|file| {
                                            ch.checker.is_tsc_closure_never(file, e.node_id())
                                        })
                                })
                            }
                            && let Some(members) = self.a.tagged_members(declared.inner())
                        {
                            let kept: Vec<Ty> = members
                                .into_iter()
                                .filter(|m| self.compatible(m, want))
                                .collect();
                            if !kept.is_empty() {
                                let mut parts = super::UnionParts::default();
                                for m in kept {
                                    self.collect_member(m, &mut parts);
                                }
                                return self.assemble_union(e.span(), parts);
                            }
                        }
                    }
                    // A position wanting a literal reads the literal a binding
                    // holds, `{ version: VERSION }` under `version: 1`, where
                    // infer widened the binding's own type. So does a read
                    // under `as const`, which keeps what the binding is:
                    // `{ group } as const` over `const group = dev ? "a" :
                    // undefined` holds `"a" | undefined`.
                    let literal = |t: &Ty| matches!(t.inner(), Ty::StrLit(_) | Ty::StrSet(_) | Ty::NumSet(_) | Ty::BoolLit(_));
                    let wanted = hint.filter(|want| literal(want));
                    if (wanted.is_some() || self.const_ctx)
                        && let Some(declared) = self.var_ty_of(s).cloned()
                        && !literal(&declared)
                        && let Some(t) = self.checked_literal(e.node_id(), id.span)
                        && t.widen_lits() == declared.widen_lits()
                        && wanted.is_none_or(|want| self.compatible(&t, want))
                    {
                        return t;
                    }
                    if let Some((module, member)) = self.a.imports.get(&s).cloned() {
                        if let Some(t) =
                            crate::infer::port_property(&self.a, self.file, &module, &member)
                        {
                            return t;
                        }
                        if let Some(t) = self.api_property_ty(&module, &member) {
                            return t;
                        }
                        // A member imported by name and read rather than
                        // called, which is the function `util.styleText`
                        // read off the namespace is.
                        if let Some(t) = crate::api::find(&module, &member)
                            .and_then(|entry| self.api_value_type(entry, id.span))
                        {
                            return t;
                        }
                    }
                    if let Some(dep @ (Dep::File(_) | Dep::Builtin(_))) = self.a.namespaces.get(&s).copied() {
                        return Ty::Module(dep);
                    }
                    if let Some(name) = self.a.ns_imports.get(&s).cloned()
                        && let Some(surface) = crate::api::surface_name(&name)
                            .or_else(|| crate::ty::builtin_ctor_name(&name))
                    {
                        return Ty::Module(Dep::Builtin(surface));
                    }
                    // A `const` not typed yet, read while signatures are
                    // collected (`function f(win = WIN)`), says the signature
                    // is read again once every initializer is typed.
                    if !self.initializers_ready
                        && self.var_ty_of(s).is_none()
                        && self.const_initializers.contains_key(&s)
                    {
                        self.sig_deferred = true;
                    }
                    self.ensure_const_type(s);
                    self.ensure_fn_expando(s);
                    // An earlier parameter, read by a later one's default
                    // before the body that binds it has been typed.
                    if self.var_ty_of(s).is_none()
                        && let Some(t) = self.param_value.get(&s)
                    {
                        return t.clone();
                    }
                    if matches!(hint.map(Ty::inner), Some(Ty::Fn(f)) if !f.any)
                        && let Some(g) = self.generic_alias_of(s).map(|(g, _)| g).or_else(|| {
                            let scoping = self.sem().scoping();
                            let is_top_level = id
                                .reference_id
                                .get()
                                .and_then(|rid| scoping.get_reference(rid).symbol_id())
                                .is_some_and(|local| {
                                    scoping.symbol_scope_id(local) == scoping.root_scope_id()
                                });
                            let concrete_annotated = self
                                .const_initializers
                                .get(&s)
                                .and_then(|init| init.annotation)
                                .is_some_and(|ann| {
                                    let mut ty = &ann.type_annotation;
                                    while let TSType::TSParenthesizedType(p) = ty {
                                        ty = &p.type_annotation;
                                    }
                                    matches!(ty, TSType::TSFunctionType(f) if f.type_parameters.is_none())
                                });
                            if !is_top_level
                                || concrete_annotated
                                || self.var_ty_of(s).is_some_and(|t| !matches!(t.inner(), Ty::Fn(_)))
                            {
                                return None;
                            }
                            self.generic_fns[self.file as usize].get(id.name.as_str()).cloned()
                        })
                        && let Some(t) = self.generic_value_with_hint(&g, id.node_id(), hint)
                    {
                        return t;
                    }
                    match self.var_ty_of(s) {
                        Some(t) => t.clone(),
                        None => match self.fn_sig(id.name.as_str()) {
                            Some(f) => Ty::Fn(Arc::new(f.as_value())),
                            // A generic one, whose value is the body compiled
                            // at the widest each of its parameters admits.
                            None => {
                                let file = self.file as usize;
                                match self.generic_fns[file].get(id.name.as_str()).cloned() {
                                    Some(g) => self
                                        .generic_value_with_hint(&g, id.node_id(), hint)
                                        .unwrap_or(Ty::Num),
                                    // A function declared inside a body,
                                    // below this use. It is bound where it
                                    // is written rather than hoisted, and
                                    // saying so beats the `number` an
                                    // unbound name answers.
                                    None if self.local_is_function(id) => {
                                        if let Some(t) = self.hoisted_fn(s) {
                                            return t;
                                        }
                                        self.err(
                                            id.span,
                                            format!(
                                                "`{}` is a function declared below this use; a \
                                                 nested function is bound where it is written, \
                                                 so declare it above",
                                                id.name
                                            ),
                                        );
                                        Ty::Error
                                    }
                                    None if self.probing_fill => {
                                        self.probing_fill_miss = true;
                                        Ty::Error
                                    }
                                    None => {
                                        // A local binding referenced inside its own initializer
                                        // (`const server = createServer(() => server.close())`)
                                        // or inside a closure declared before the binding
                                        // (`const ask = () => clearTimeout(hedge); const hedge = setTimeout(...)`).
                                        // Resolve from its own `VariableDeclarator` when not a
                                        // self-reference, falling back to the check stage so both
                                        // typing and `finish_free_vars` see the binding's real type.
                                        let mut resolved: Option<Ty> = None;
                                        let is_global = self.a.is_global.contains(&s);
                                        if self.initializers_ready {
                                            if !is_global {
                                                let unit = self.graph.unit(self.file);
                                                if let Some(local) = s.index().checked_sub(unit.sym_base) {
                                                    let scoping = unit.semantic.scoping();
                                                    if local < scoping.symbols_len() {
                                                        let decl_node = scoping.symbol_declaration(oxc_semantic::SymbolId::from_usize(local));
                                                        if let oxc_ast::AstKind::VariableDeclarator(d) = unit.semantic.nodes().kind(decl_node) {
                                                            if let Some(ann) = &d.type_annotation {
                                                                let saved_quiet = std::mem::replace(&mut self.quiet, true);
                                                                let t = self.resolve(&ann.type_annotation);
                                                                self.quiet = saved_quiet;
                                                                if !matches!(t, Ty::Error) {
                                                                    resolved = Some(t);
                                                                }
                                                            } else if !d.span.contains_inclusive(id.span)
                                                                && let Some(init) = &d.init
                                                                && self.resolving_constructors.insert(s)
                                                            {
                                                                let saved_quiet = std::mem::replace(&mut self.quiet, true);
                                                                let saved_spec = std::mem::replace(&mut self.speculative, true);
                                                                let t = self.tc_expr(init, None);
                                                                self.speculative = saved_spec;
                                                                self.quiet = saved_quiet;
                                                                self.resolving_constructors.remove(&s);
                                                                if !matches!(t, Ty::Error) {
                                                                    resolved = Some(t);
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                            if resolved.is_none() {
                                                resolved = self
                                                    .checked_type(e.node_id())
                                                    .and_then(|ct| {
                                                        let saved_quiet = std::mem::replace(&mut self.quiet, true);
                                                        let res = self.lower(id.span, ct).ok();
                                                        self.quiet = saved_quiet;
                                                        res
                                                    })
                                                    .filter(|t| !matches!(t, Ty::Error));
                                            }
                                        }
                                        if let Some(t) = resolved {
                                            if !is_global {
                                                self.set_var_ty(s, t.clone());
                                            }
                                            t
                                        } else {
                                            Ty::Num
                                        }
                                    }
                                }
                            }
                        },
                    }
                }
                None if id.name == "undefined" => Ty::Undef,
                None if id.name == "NaN" => Ty::Num,
                None if id.name == "Infinity" => Ty::Num,
                // `filter(Boolean)`, which is how a list is cleared of what is
                // absent or empty. A builtin is not a value here, so what this
                // answers is the predicate the position asked for and the
                // array lowering asks the element for its truth in place of
                // the call. Only that position: `const f = Boolean` still has
                // no value to name.
                None if id.name == "Boolean"
                    && matches!(hint, Some(Ty::Fn(f)) if f.ret == Ty::Bool) =>
                {
                    self.a.boolean_preds.insert(id.node_id());
                    hint.cloned().unwrap_or(Ty::Bool)
                }
                None => self.undefined(id.span, &id.name),
            },
            Expression::ThisExpression(t) => {
                match self.this_sym.last() {
                    Some(t) => t.clone(),
                    // The receiver `call` and `apply` drop, which is the one
                    // position a `function` expression's own `this` may be
                    // written in. A function value here is a code pointer and
                    // an environment with no slot for a receiver, so the value
                    // is `undefined` and nothing observes that: reading a
                    // property off it is refused for being `undefined`'s, and
                    // returning it out of the function is refused for being
                    // written somewhere this does not reach.
                    None if self.this_dropped => Ty::Undef,
                    None => {
                        self.err(t.span, "`this` outside a method");
                        Ty::Error
                    }
                }
            }
            // A chain is a wrapper; each link carries its own `optional`
            // flag. The link's own node needs its type recorded too, because
            // codegen looks the link up directly.
            Expression::ChainExpression(ch) if chain_names_private(&ch.expression) => {
                self.err(ch.span, "An optional chain cannot contain private identifiers.");
                Ty::Error
            }
            Expression::ChainExpression(ch) => match &ch.expression {
                ChainElement::CallExpression(c) => {
                    let t = self.tc_call(c, None);
                    let t = self.set_ty(c.node_id(), t);
                    // The call's own node keeps the return type, because the
                    // builder emits the call from it. The chain answers
                    // `undefined` instead wherever a link before the call
                    // stops it, which is what `a?.b()` means and what this
                    // used to leave out: the value came back typed `string`
                    // with nothing in it, and printing it read a null pointer.
                    if self.chain_bails(&c.callee)
                        || (c.optional && self.ty_at(c.callee.node_id()).is_opt())
                    {
                        t.opt()
                    } else {
                        t
                    }
                }
                ChainElement::TSNonNullExpression(t) => {
                    let r = self.tc_expr(&t.expression, hint).peel_opt().clone();
                    self.set_ty(t.node_id(), r)
                }
                // A link is typed as it is where the chain reaches it, and the
                // chain answers `undefined` too wherever a link on the way
                // could stop it: `o?.b.c` is `o.b.c` or `undefined`, which is
                // what every link after the first used to be refused as.
                ChainElement::StaticMemberExpression(m) => {
                    let t = self.tc_static_member(m);
                    let t = self.set_ty(m.node_id(), t);
                    let stops = m.optional && self.ty_at(m.object.node_id()).is_opt();
                    if stops || self.chain_bails(&m.object) { t.opt() } else { t }
                }
                ChainElement::ComputedMemberExpression(m) => {
                    let t = self.tc_computed_member(m, m.node_id());
                    let t = self.set_ty(m.node_id(), t);
                    let stops = m.optional && self.ty_at(m.object.node_id()).is_opt();
                    if stops || self.chain_bails(&m.object) { t.opt() } else { t }
                }
                ChainElement::PrivateFieldExpression(p) => {
                    self.err(p.span, "private fields are not supported");
                    Ty::Error
                }
            },
            Expression::AwaitExpression(a) => {
                // The operand answers to the awaited context, which is `tsc`'s
                // rule: `return await new Promise((resolve) => ...)` in a body
                // declared `Promise<number>` settles with a `number`. Only for
                // what builds or returns a promise, the other operands of an
                // `await` being values the context says nothing about.
                let awaited = hint
                    .filter(|_| matches!(a.argument.without_parentheses(), Expression::NewExpression(_) | Expression::CallExpression(_)))
                    .filter(|h| !matches!(h.inner(), Ty::Void | Ty::Unknown | Ty::Any | Ty::Promise(_)))
                    .map(|h| Ty::Promise(Arc::new(h.clone())));
                let t = self.tc_expr(&a.argument, awaited.as_ref());
                if matches!(t.inner(), Ty::Unknown) {
                    self.awaits_unknown();
                    return t;
                }
                // A union holding a promise awaits whichever member is there:
                // the promise settles, and anything else is its own value,
                // `await (cached ?? read())` over `string | Promise<string>`.
                if let Some(members) = self.a.tagged_members(t.inner())
                    && let Some(settled) = self.awaited_union(&t, a.span)
                {
                    let promise = Ty::Promise(Arc::new(settled.clone()));
                    for m in &members {
                        if matches!(m, Ty::Promise(_)) {
                            self.compatible(m, &promise);
                        } else {
                            self.compatible(m, &settled);
                        }
                    }
                    return settled;
                }
                // `await maybe?.()` over a promise that may not be there is
                // what the promise settles with, or the absence it was.
                if let Ty::Opt(held, absent) = &t
                    && let Ty::Promise(inner) = &**held
                {
                    return match &**inner {
                        Ty::Void | Ty::Undef => (**inner).clone(),
                        other => other.clone().opt_with(*absent),
                    };
                }
                match t.inner() {
                    Ty::Promise(inner) => (**inner).clone(),
                    other => other.clone(),
                }
            }
            // `yield v` hands `v` to whoever called `next()`, and is what the
            // next `next(v)` sends back in.
            Expression::YieldExpression(y) => {
                let Some(want) = self.yield_ty.clone() else {
                    self.err(y.span, "`yield` outside a generator function");
                    return Ty::Undef;
                };
                // A generator that did not say what it yields is read once for
                // it: what each `yield` hands over is recorded, and nothing is
                // held to a type there is not one of yet.
                if self.yield_probe.is_some() {
                    let (handed, value) = match &y.argument {
                        Some(e) => {
                            let got = self.tc_expr(e, None);
                            if y.delegate {
                                self.delegated(&got, e.span()).unwrap_or((Ty::Error, Ty::Error))
                            } else {
                                (got.widen_lits(), self.cur_sent())
                            }
                        }
                        None => (Ty::Undef, self.cur_sent()),
                    };
                    if let Some(seen) = &mut self.yield_probe
                        && !seen.contains(&handed)
                    {
                        seen.push(handed);
                    }
                    return value;
                }
                // `yield* inner` hands over everything `inner` hands over, and
                // is what `inner` returns once it is done.
                if y.delegate {
                    let Some(e) = &y.argument else {
                        self.err(y.span, "`yield*` needs something to delegate to");
                        return Ty::Undef;
                    };
                    let got = self.tc_expr(e, None);
                    let Some((inner, returned)) = self.delegated(&got, e.span()) else {
                        if got != Ty::Error {
                            self.err(
                                e.span(),
                                format!("`yield*` needs a generator, array, iterator, set or string, got `{}`", self.a.show(&got)),
                            );
                        }
                        return Ty::Error;
                    };
                    self.check_assign(e.span(), &inner, &want);
                    if returned == Ty::Unknown
                        && let Some(h) = hint
                        && !matches!(h.inner(), Ty::Unknown | Ty::Any | Ty::Void | Ty::Never)
                        && self.checked_type(y.node_id()).is_some_and(|ct| {
                            !matches!(self.checked().checker.view(ct), checker::TypeView::Unknown)
                        })
                        && self.type_relation().asserted(&returned, h).is_some()
                    {
                        return h.clone();
                    }
                    return returned;
                }
                match &y.argument {
                    Some(e) => {
                        let got = self.tc_expr(e, Some(&want));
                        self.check_assign(e.span(), &got, &want);
                    }
                    None => {
                        if want != Ty::Undef && want != Ty::Void {
                            self.err(y.span, format!("`yield` here has to hand over a {}", self.a.show(&want)));
                        }
                    }
                }
                self.cur_sent()
            }
            // `this.#x` is an ordinary field under a name no ordinary property
            // can collide with, so the layout carries it like any other.
            Expression::PrivateFieldExpression(p) => {
                let name = format!("#{}", p.field.name);
                // `C.#n`, a static private. The object is the class itself,
                // which is not a value, so it never reaches `tc_expr`.
                if let Some(cls) = self.class_value(&p.object) {
                    return match self.a.static_field(&cls, &name) {
                        Some((_, f)) => f.ty,
                        None => {
                            self.err(p.span, format!("`{cls}` has no static `{name}`"));
                            Ty::Error
                        }
                    };
                }
                let obj = self.tc_expr(&p.object, None);
                let t = self.tc_member_of(obj.inner().clone(), &name, p.span);
                self.member_flow_ty(e, t)
            }
            Expression::PrivateInExpression(p) => self.tc_private_in(p),
            // A tagged template is an ordinary call: the strings are a constant
            // this compiler knows, so the only arguments that survive to run
            // time are the interpolated values.
            Expression::TaggedTemplateExpression(t) => self.tc_tagged(t),
            Expression::SequenceExpression(sq) => {
                let last = sq.expressions.len().saturating_sub(1);
                let mut t = Ty::Undef;
                for (i, e) in sq.expressions.iter().enumerate() {
                    t = self.tc_expr(e, if i == last { hint } else { None });
                }
                t
            }
            Expression::UnaryExpression(u) => {
                if u.operator == UnaryOperator::Typeof
                    && self.a.cjs_units.contains(&self.file)
                    && let Expression::Identifier(id) = u.argument.without_parentheses()
                    && matches!(id.name.as_str(), "module" | "exports")
                    && self.sym_of(id).is_none()
                {
                    return Self::typeof_ty();
                }
                if u.operator == UnaryOperator::Typeof
                    && self.graph.evaluator(self.file).configuration_type(&u.argument).is_some()
                {
                    return Self::typeof_ty();
                }
                // `delete (proto as any).name` on a local holding a layout:
                // the property is taken off what the local is read as from
                // here, which is what a later `Object.assign` from it
                // copies. The layout itself keeps the slot, so there is
                // nothing to type the argument as.
                if u.operator == UnaryOperator::Delete
                    && let Some((sym, name)) = self.deleted_off_local(&u.argument)
                {
                    self.deleted.entry(sym).or_default().insert(name);
                    return Ty::Bool;
                }
                if u.operator == UnaryOperator::Typeof
                    && let Expression::StaticMemberExpression(m) = u.argument.without_parentheses()
                    && !m.optional
                    && reads_nothing(&m.object)
                {
                    let mark = self.error_mark();
                    let recv = self.tc_expr(&m.object, None);
                    if native_method(&recv, &m.property.name)
                        || self.has_generic_method(&recv, &m.property.name)
                        || self.has_plain_method(&recv, &m.property.name)
                    {
                        self.a.native_method_tests.insert((self.scope, u.node_id()));
                        return Self::typeof_ty();
                    }
                    self.rollback_errors(mark);
                }
                // An unshadowed builtin global constructor (`typeof MessageChannel`,
                // `typeof SharedArrayBuffer`, etc.) answers `"function"` without
                // requiring a runtime value for the constructor itself.
                if u.operator == UnaryOperator::Typeof
                    && let Expression::Identifier(id) = u.argument.without_parentheses()
                    && self.sym_of(id).is_none()
                    && !self.a.ext_globals.contains_key(id.name.as_str())
                    && crate::api::globalthis::NODE_GLOBALS.contains(&id.name.as_str())
                    && (crate::ty::builtin_named(id.name.as_str()).is_some()
                        || matches!(
                            id.name.as_str(),
                            "BigInt"
                                | "Symbol"
                                | "Function"
                                | "Object"
                                | "Array"
                                | "String"
                                | "Number"
                                | "Boolean"
                                | "Proxy"
                        ))
                {
                    return Self::typeof_ty();
                }
                // `typeof window` where nothing binds the name and this
                // runtime has no global of it. JavaScript answers
                // `"undefined"` there and does not throw, which is what a
                // program asking is counting on, so the name is read as the
                // `undefined` it is and not refused for being absent.
                let absent = match u.argument.without_parentheses() {
                    Expression::Identifier(id) if u.operator == UnaryOperator::Typeof && self.no_such_global(&id.name) => {
                        Some(self.error_mark())
                    }
                    _ => None,
                };
                let mut a = self.tc_expr(&u.argument, None);
                if let Some(mark) = absent
                    && a == Ty::Error
                    && self.error_mark() != mark
                {
                    self.rollback_errors(mark);
                    a = self.set_ty(u.argument.node_id(), Ty::Undef);
                    if let Expression::Identifier(id) = u.argument.without_parentheses() {
                        self.set_ty(id.node_id(), Ty::Undef);
                    }
                }
                match u.operator {
                    UnaryOperator::LogicalNot => Ty::Bool,
                    // Unary `+` is the one operator a `bigint` does not have.
                    // Node throws a `TypeError` for it, the conversion it asks
                    // for being the number one that `bigint` refuses.
                    UnaryOperator::UnaryPlus if a.inner() == &Ty::BigInt => {
                        self.err(u.span, "unary `+` is not defined for a `bigint`");
                        Ty::BigInt
                    }
                    UnaryOperator::UnaryNegation if a.inner() == &Ty::BigInt => Ty::BigInt,
                    // `+s` and `-s` over a string are `Number(s)` and its
                    // negation, which is what tsc allows and what the idiom
                    // means: `+process.argv[2]` is how a program reads a
                    // number out of an argument. A boolean is the same
                    // conversion one step shorter.
                    UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus => {
                        let js_opt_num = self.graph.unit(self.file).program.source_type.is_javascript()
                            && matches!(&a, Ty::Opt(i, n) if i.is_num() && !n.null);
                        if !a.is_num()
                            && !self.is_any_node(u.argument.node_id(), &a)
                            && !js_opt_num
                            && !matches!(
                                a.inner(),
                                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Bool | Ty::BoolLit(_)
                                    | Ty::Array(_) | Ty::TypedArray(_)
                            )
                        {
                            self.err(u.span, format!("expected `number`, found `{a}`"));
                        }
                        Ty::Num
                    }
                    UnaryOperator::BitwiseNot if a.inner() == &Ty::BigInt => Ty::BigInt,
                    UnaryOperator::BitwiseNot => Ty::Num,
                    UnaryOperator::Typeof => {
                        // A structural contract can become a view later in
                        // inference. Its receiver decides the runtime word.
                        if matches!(a.inner(), Ty::Shape(_) | Ty::Iface(_)) {
                            self.compatible(&a, &Ty::Unknown);
                        }
                        Self::typeof_ty()
                    },
                    UnaryOperator::Void => Ty::Undef,
                    // A declared field has a fixed offset and cannot go away,
                    // so there is nothing to remove. What a program means by
                    // `delete o.a` is that reading it afterwards gives
                    // `undefined`, and where the field's type admits that, a
                    // store says the same thing and is observable the same
                    // way. Where it does not, the property is not optional and
                    // deleting it would leave the layout describing a value
                    // that is not there.
                    //
                    // A `Map` entry goes through `.delete(k)`, which is a
                    // different operation and not this one.
                    UnaryOperator::Delete => {
                        let field = self.delete_target(&u.argument);
                        match field {
                            DeleteTarget::Optional | DeleteTarget::DictEntry => {}
                            DeleteTarget::MapEntry => self.err(
                                u.span,
                                "`delete` removes a property, not an entry; use `.delete(k)`",
                            ),
                            DeleteTarget::Fixed(name, ty) => self.err(
                                u.span,
                                format!("`delete` needs `{name}` to admit `undefined`, and it is `{}`", self.a.show(&ty)),
                            ),
                            DeleteTarget::Other => self.err(
                                u.span,
                                "`delete` is only defined on a declared property here",
                            ),
                        }
                        Ty::Bool
                    }
                }
            }
            Expression::BinaryExpression(b) => self.tc_binary(b),
            // `a || b` evaluates to one of its operands, not to a boolean.
            Expression::LogicalExpression(l) => {
                // The same fold the loader made when it decided which imports
                // to collect. `if (isBun) { ... }` is the statement arm below;
                // this is what the identical test looks like once a minifier
                // has been over it, which is how every polyfill that ships is
                // written: `"trimStart" in String.prototype || (...)`.
                //
                // Neither side is checked when the fold decides it. What the
                // test names are this compiler's own constants rather than the
                // program's values, `globalThis` not being a value here at
                // all, and the side it kills is code for another runtime.
                if let Some(decided) = self.graph.fold_bool(self.file, &l.left) {
                    let live = match l.operator {
                        LogicalOperator::And => Some(decided),
                        LogicalOperator::Or => Some(!decided),
                        LogicalOperator::Coalesce => None,
                    };
                    match live {
                        Some(true) => return self.tc_expr(&l.right, hint),
                        // The left is the answer where the right is dead,
                        // and a left that is a value is that value:
                        // `globalThis.process || { env }` is the module and
                        // `process.platform || ""` the string. One that is
                        // a test, or that cannot be typed at all, is the
                        // constant it was folded to.
                        Some(false) => {
                            let mark = self.error_mark();
                            let quiet = std::mem::replace(&mut self.quiet, true);
                            let left = self.tc_expr(&l.left, None);
                            self.quiet = quiet;
                            let clean = self.error_mark() == mark;
                            self.rollback_errors(mark);
                            let value = clean && !left.refused() && !left.is_bool() && !matches!(left, Ty::Void | Ty::Never);
                            return if value { left } else { Ty::Bool };
                        }
                        None => {}
                    }
                }
                let lt = self.tc_expr(&l.left, hint);
                if !(lt.is_bool() || lt.is_num() || lt.is_str() || lt.is_opt() || lt.is_ptr())
                    && !matches!(lt, Ty::Error | Ty::Never)
                    && !(lt == Ty::Void && l.operator == LogicalOperator::Coalesce)
                {
                    let shown = self.a.show(&lt).to_string();
                    self.err(l.left.span(), format!("`{shown}` is not usable as a condition"));
                }
                if l.operator == LogicalOperator::And
                    && !self.type_params.is_empty()
                    && matches!(self.instance_answer(&l.left), Some(Ty::BoolLit(false)))
                {
                    self.a.folded_tests.insert((self.scope, l.left.node_id()), false);
                    return if lt.is_bool() { Ty::BoolLit(false) } else { lt };
                }
                // The left operand of `??` and the true branch of `||` have
                // already been tested, so the result cannot be nullish there.
                let narrowed = match l.operator {
                    LogicalOperator::And => lt.clone(),
                    _ => lt.peel_opt().clone(),
                };
                // The right of `&&` answers to the outer contextual hint alone,
                // never to the left operand's type (`options.anchor && { anchor }`).
                // The right of `||` and `??` answers to the context the whole
                // expression is in, and to the left only where there is none,
                // which is `tsc`'s rule: `g() ?? {}` returned as
                // `AddressInfo | {}` is the empty object rather than an
                // `AddressInfo` missing its fields. The left is tried first,
                // since it is what decides a literal's layout everywhere the
                // two agree.
                let rt = if l.operator == LogicalOperator::And {
                    self.tc_expr(&l.right, hint)
                } else {
                    match hint {
                        Some(h) if h.peel_opt() != narrowed.peel_opt() => {
                            let mark = self.error_mark();
                            let quiet = std::mem::replace(&mut self.quiet, true);
                            let first = self.tc_expr(&l.right, Some(&narrowed));
                            self.quiet = quiet;
                            if self.error_mark() == mark {
                                first
                            } else {
                                self.rollback_errors(mark);
                                self.tc_expr(&l.right, Some(h))
                            }
                        }
                        _ => self.tc_expr(&l.right, Some(&narrowed)),
                    }
                };
                // A refused left contributes no half to the answer. It was
                // reported where it was written, and `a ?? 0` over one is the
                // `0` rather than the refusal carried on into whatever reads
                // it: the arm below would take it for a left that cannot be
                // nullish and answer it. What that cost was an empty container
                // settling from `counts.set(w, (counts.get(w) ?? 0) + 1)`,
                // which held the refusal instead of the `number` the default
                // states.
                if lt.refused() {
                    return rt;
                }
                match l.operator {
                    LogicalOperator::And => {
                        // `a && b` is `b` when `a` is truthy, else `a`, so
                        // what `a` contributes is only the half of it that is
                        // falsy. For a `boolean` that half is `false` and
                        // nothing else, which is why there is a type for it:
                        // the whole of `boolean` coming along is what made
                        // `(!short && long) || plain` read
                        // `boolean | string | undefined`.
                        let falsy = self.falsy_part(&lt).unwrap_or(Ty::Never);
                        // A left that is only ever falsy is the whole answer,
                        // the right never being evaluated. One that is only
                        // sometimes falsy contributes that half beside what
                        // the right answers: `xs && xs.length > 0` over a
                        // `string[] | undefined` is `boolean | undefined`, and
                        // reading it as `undefined` alone stored the bare
                        // comparison into a slot shaped like an absence.
                        if matches!(lt, Ty::Null | Ty::Undef) {
                            falsy
                        } else if falsy == Ty::Never || self.subsumes(&falsy, &rt) {
                            rt
                        } else if self.subsumes(&rt, &falsy) {
                            falsy
                        } else {
                            self.either(l.span, &falsy, &rt)
                        }
                    }
                    _ => {
                        // The mirror of the above: `a || b` is `a` only where
                        // `a` was truthy. `??` is not the same question, and
                        // keeps the nullish removal it already had.
                        let narrowed = if l.operator == LogicalOperator::Or {
                            self.truthy_part(&narrowed).unwrap_or(Ty::Never)
                        } else {
                            narrowed
                        };
                        // `null || x` and `undefined ?? x` are always `x`.
                        if matches!(narrowed, Ty::Null | Ty::Undef | Ty::Never)
                            || (narrowed == Ty::Void && l.operator == LogicalOperator::Coalesce)
                        {
                            rt
                        } else if l.operator == LogicalOperator::Coalesce && !lt.is_opt() {
                            // A left that cannot be nullish is the answer, and
                            // the right is never evaluated. TypeScript types it
                            // that way too, and it is what a store makes true:
                            // `x = "a"; x ?? "b"` is `"a"` however `x` was
                            // declared.
                            narrowed
                        } else if let Some(h) = hint.map(Ty::inner)
                            && matches!(h, Ty::Union(_) | Ty::Sum(_))
                            && !self.compatible(&rt, &narrowed)
                            && self.compatible(&narrowed, h)
                            && self.right_within(&l.right, &rt, h)
                        {
                            // Two members of the context's union are that
                            // union, as a conditional's two arms are:
                            // `name || false` stored into a
                            // `string | false | null` is one of those and not
                            // `boolean | string`, which the right's literal
                            // widened to when it was typed against the left.
                            h.clone()
                        } else if rt.is_opt() && !narrowed.is_opt() && self.compatible(&narrowed, &rt) {
                            // A right that may be absent leaves the answer
                            // that may be absent too. Taken as the narrowed
                            // left, `x ?? y ?? u` over two optional objects
                            // was an object, and the outer `??` was built as
                            // a test that could never pass.
                            rt
                        } else if self.subsumes(&rt, &narrowed) {
                            narrowed
                        } else if self.subsumes(&narrowed, &rt) {
                            rt
                        } else {
                            self.either(l.span, &narrowed, &rt)
                        }
                    }
                }
            }
            Expression::ConditionalExpression(c) => {
                // The arm a runtime check cannot reach is not typed, for the
                // reason the `if` and the `&&` are not: the loader did not
                // read what it imports. This is the third spelling of one
                // test, and a minifier writes all three from the same source.
                if let Some(live) = self.graph.fold_bool(self.file, &c.test) {
                    let taken = if live { &c.consequent } else { &c.alternate };
                    return self.tc_expr(taken, hint);
                }
                self.tc_cond(&c.test);
                if !self.type_params.is_empty()
                    && let Some(Ty::BoolLit(live)) = self.instance_answer(&c.test)
                {
                    self.a.folded_tests.insert((self.scope, c.test.node_id()), live);
                    let taken = if live { &c.consequent } else { &c.alternate };
                    return self.tc_expr(taken, hint);
                }
                let active_narrow = self
                    .negated_predicate_narrowing(&c.test)
                    .or_else(|| self.positive_predicate_narrowing(&c.test));
                let cons_narrow = active_narrow.as_ref().and_then(|(s, o, n, on_true)| {
                    on_true.then_some((*s, o, n))
                });
                let alt_narrow = active_narrow.as_ref().and_then(|(s, o, n, on_true)| {
                    (!*on_true).then_some((*s, o, n))
                });
                // An arm that is an empty list says nothing about what it
                // holds, and the other arm is what a reader reads it from:
                // `cond ? [] : [x]` is a list of whatever `x` is. So the arm
                // that can be typed goes first.
                let empty_first = hint.is_none() && is_empty_array(&c.consequent);
                let (a, b);
                if empty_first {
                    let alt = self.with_var_ty(alt_narrow, |me| me.tc_expr(&c.alternate, None));
                    a = self.with_var_ty(cons_narrow, |me| me.tc_expr(&c.consequent, Some(&alt)));
                    b = alt;
                    return if self.compatible(&a, &b) { b } else { self.either(c.span, &a, &b) };
                }
                // An arm that is an object written out says less than one
                // that already has a layout, as the empty list does: `typeof
                // v === "string" ? { name: v } : v` is a list of whatever `v`
                // is where the literal can be one of those, and built at a
                // layout of its own it is two types where the program wrote
                // one. So the arm with the layout goes first, and the literal
                // is built at it wherever that types.
                if hint.is_none()
                    && matches!(c.consequent.without_parentheses(), Expression::ObjectExpression(_))
                    && !matches!(c.alternate.without_parentheses(), Expression::ObjectExpression(_))
                {
                    let alt = self.with_var_ty(alt_narrow, |me| me.tc_expr(&c.alternate, None));
                    if matches!(&alt, Ty::Shape(_) | Ty::Iface(_)) {
                        let (quiet, counted) = (std::mem::replace(&mut self.quiet, true), self.quiet_errors);
                        let built = self.with_var_ty(cons_narrow, |me| me.tc_expr(&c.consequent, Some(&alt)));
                        self.quiet = quiet;
                        if self.quiet_errors == counted && built == alt {
                            return alt;
                        }
                        self.quiet_errors = counted;
                    }
                }
                let a = self.with_var_ty(cons_narrow, |me| me.tc_expr(&c.consequent, hint));
                if hint.is_none()
                    && cons_narrow.is_none()
                    && alt_narrow.is_none()
                    && let Some(joined) = self.joined_literal_arms(c, &a)
                {
                    return joined;
                }
                // Both arms answer to the same context, so the second is typed
                // against the hint rather than against the first arm wherever
                // literal types or function signatures are in play. Otherwise
                // the first arm has already narrowed to `"a"` and
                // `cond ? "a" : "b"` cannot type, or a zero-arg closure arm
                // suppresses the contextual signature for a generic function in
                // the alternate arm. A `Sum` for the same reason: both arms are
                // members of it, so typing the second against the first answers
                // what the first happened to be. `b ? "*" : ["q", 2]` under
                // `[string, number] | "*"` typed the array against `"*"` and
                // reported that it holds a `string` and a `number`.
                let lit_hint = hint.filter(|h| {
                    matches!(
                        h.inner(),
                        Ty::StrLit(_) | Ty::StrSet(_) | Ty::Union(_) | Ty::Sum(_) | Ty::Fn(_)
                    )
                });
                // An arm that is `undefined` or `null` says nothing about the
                // other, which takes the position's hint instead:
                // `ok ? undefined : { version: (v) => v }` as a `View | undefined`.
                let after_absent = hint.filter(|_| matches!(a, Ty::Undef | Ty::Null));
                // The first arm's type is what the second is built at where it
                // can be, which keeps a literal at a layout the first arm
                // already has. It is a preference and not a requirement: an
                // arm that cannot be one is typed as what it is, and the two
                // join below.
                let b = match after_absent.or(lit_hint) {
                    Some(h) => self.with_var_ty(alt_narrow, |me| me.tc_expr(&c.alternate, Some(h))),
                    None => {
                        let (quiet, counted) = (std::mem::replace(&mut self.quiet, true), self.quiet_errors);
                        let b = self.with_var_ty(alt_narrow, |me| me.tc_expr(&c.alternate, Some(&a)));
                        self.quiet = quiet;
                        if self.quiet_errors == counted {
                            b
                        } else {
                            self.quiet_errors = counted;
                            self.with_var_ty(alt_narrow, |me| me.tc_expr(&c.alternate, hint))
                        }
                    }
                };
                if let Some(j) = join_str_lits(&a, &b) {
                    return j;
                }
                // Two members of the same union are that union, not one of
                // them: `cond ? okShape : errShape` under a `Settled` hint
                // answers `Settled`.
                //
                // A sum the same: `cond ? { ok: false, error } : { ok: true,
                // value }` under the sum of those two is that sum. Falling
                // through to `arm_at_layout` retyped each literal with no hint
                // at all, so it was built at a layout of its own whose `value`
                // held what was stored while the member it was read as never
                // had anything stored in it, and `3.5` came back `3`.
                if let Some(h) = hint.map(Ty::inner)
                    && matches!(h, Ty::Union(_) | Ty::Sum(_))
                        && self.compatible(&a, h)
                        && self.compatible(&b, h)
                    {
                        return h.clone();
                    }
                // An arm that may be anything makes the whole anything. It
                // goes wherever the other arm's type goes, which is what the
                // tests below ask, but the answer is not that type: taking it
                // read `cond ? keys : value` as a `string[]`, and the `value`
                // arm was then checked to be one while the program ran.
                if matches!(a.inner(), Ty::Unknown | Ty::Any) || matches!(b.inner(), Ty::Unknown | Ty::Any) {
                    return if a == Ty::Any || b == Ty::Any { Ty::Any } else { Ty::Unknown };
                }
                // Two functions that each stand in for the other are held as
                // the one taking more parameters: `ok ? nop : cb` held as the
                // `() => void` dropped the argument every call made of `cb`.
                if let (Ty::Fn(fa), Ty::Fn(fb)) = (a.inner(), b.inner())
                    && fb.params.len() > fa.params.len()
                    && self.compatible(&a, &b)
                {
                    return b;
                }
                // One arm or the other, so where neither stands in for the
                // other the answer is both. Before there was a general union
                // that had to be an error.
                if self.subsumes(&b, &a) {
                    return a;
                }
                if self.subsumes(&a, &b) {
                    return b;
                }
                // Two object layouts join to a union, and an array of one is a
                // payload of tagged cells where an array of either alone is a
                // payload of pointers. Where an arm is a literal that the
                // other arm's type would have accepted, it is built at that
                // layout instead and there is no union at all:
                // `cond ? { name: v } : pv` is a `pv`. Only a literal, nothing
                // else being free to change the layout it already has.
                let second = lit_hint.cloned().unwrap_or_else(|| a.clone());
                if let Some(t) = self.arm_at_layout(c, &a, &b, true, hint) {
                    return t;
                }
                if let Some(t) = self.arm_at_layout(c, &b, &a, false, Some(&second)) {
                    return t;
                }
                self.either(c.span, &a, &b)
            }
            Expression::AssignmentExpression(a) => {
                if self.a.es5_skipped_writes.contains(&a.node_id()) {
                    return Ty::Void;
                }
                if a.operator == AssignmentOperator::Assign
                    && self.a.cjs_units.contains(&self.file)
                    && super::proto::cjs_export_target(&a.left, |id| self.sym_of(id).is_some())
                {
                    if self.class_value(&a.right).is_none() {
                        self.tc_expr(&a.right, None);
                    }
                    return Ty::Void;
                }
                // `X.prototype.m = f` and `globalThis.n = v`, which are what a
                // polyfill does when its guard did not fold. Both used to be
                // refused as an undefined identifier: `String` is not a value
                // here, so the message named the binding, the fallback type
                // cascaded into the right side, and one line of source
                // reported nine errors none of which said what the program had
                // done. This says it once and says what would fix it.
                if let AssignmentTarget::StaticMemberExpression(m) = &a.left {
                    // The assignment half of an extension, whose declaration
                    // was found and whose body is typed once per receiver by
                    // `drain_extensions`. It emits nothing and there is no
                    // prototype object for it to have written to.
                    if self.is_ext_write(m) {
                        return Ty::Void;
                    }
                    // In JS units, dynamic prototype patching on a local/parameter
                    // constructor (`e.prototype.toName = function(f) { ... }`) cannot
                    // mutate a closed-world class vtable; typecheck the RHS with
                    // `this: any` and mark the write as ignored.
                    if self.graph.unit(self.file).program.source_type.is_javascript()
                        && let Expression::StaticMemberExpression(inner) = &m.object
                        && inner.property.name.as_str() == "prototype"
                        && let Expression::Identifier(base) = &inner.object
                        && self.sym_of(base).is_some()
                        && self.class_value(&inner.object).is_none()
                    {
                        self.this_sym.push(Ty::Any);
                        let got = self.tc_expr(&a.right, None);
                        self.this_sym.pop();
                        self.a.ignored_proto_writes.insert(a.node_id());
                        return got;
                    }
                    if let Some(msg) = self.extension_write(m) {
                        self.err(m.span, msg);
                        // The right side is still typed, so a mistake inside
                        // it is still reported; what is skipped is checking it
                        // against a target that does not exist.
                        return self.tc_expr(&a.right, None);
                    }
                }
                if a.operator == AssignmentOperator::Assign
                    && matches!(&a.left, AssignmentTarget::ArrayAssignmentTarget(_) | AssignmentTarget::ObjectAssignmentTarget(_))
                {
                    return self.tc_pattern_assign(a);
                }
                let mut target = self.tc_target(&a.left);
                if (a.operator.is_arithmetic() || a.operator.is_bitwise())
                    && let AssignmentTarget::AssignmentTargetIdentifier(id) = &a.left
                {
                    target = self.present_by_flow(target, id);
                }
                match a.operator {
                    AssignmentOperator::Assign => {
                        let hint = (!matches!(target, Ty::Error)).then_some(&target);
                        let assign_bound = match &a.left {
                            AssignmentTarget::AssignmentTargetIdentifier(id)
                                if self.graph.unit(self.file).program.source_type.is_javascript()
                                    && matches!(a.right.without_parentheses(), Expression::ObjectExpression(_)) =>
                            {
                                self.sym_of(id).map(|s| (s, None))
                            }
                            _ => None,
                        };
                        let outer_bound = assign_bound.map(|s| self.bound_to.replace(s));
                        let got = self.tc_expr(&a.right, hint);
                        if let Some(prev) = outer_bound {
                            self.bound_to = prev;
                        }
                        // An error with no stack stored reads as its header,
                        // so storing the absence would read back as a string
                        // where node's reads `undefined`.
                        if let AssignmentTarget::StaticMemberExpression(member) = &a.left
                            && (got.is_opt() || matches!(got.inner(), Ty::Undef | Ty::Null | Ty::Void))
                            && matches!(self.a.ty.get(&member.object.node_id()).map(Ty::inner),
                                Some(Ty::Class(c)) if self.a.error_stack(c, member.property.name.as_str()))
                        {
                            self.err(
                                a.right.span(),
                                format!(
                                    "an error's `stack` is always a string here, and this is `{}`: \
                                     one stored as `undefined` would read back as the header rather than as `undefined`",
                                    self.a.show(&got)
                                ),
                            );
                            return target;
                        }
                        if let AssignmentTarget::StaticMemberExpression(member) = &a.left {
                            self.widen_cast_store(member, &a.right, &target);
                            if self.a.any_writes.contains(&member.node_id())
                                || matches!(self.ty_at_opt(member.object.node_id()).as_ref().map(Ty::inner), Some(Ty::Class(c)) if self.a.classes.get(c).is_some_and(|ci| ci.open))
                            {
                                let _ = self.compatible(&got, &Ty::Unknown);
                            }
                        }
                        if let AssignmentTarget::ComputedMemberExpression(cm) = &a.left {
                            self.widen_keyed_store(cm, &got);
                            self.widen_index_cast_store(cm, &a.right, &target);
                            if self.a.any_writes.contains(&cm.node_id())
                                || matches!(self.ty_at_opt(cm.object.node_id()).as_ref().map(Ty::inner), Some(Ty::Class(c)) if self.a.classes.get(c).is_some_and(|ci| ci.open))
                            {
                                let _ = self.compatible(&got, &Ty::Unknown);
                            }
                            // A record handed a value its type does not admit
                            // is held as the cell holds one.
                            if matches!(self.a.ty.get(&cm.object.node_id()).map(Ty::inner), Some(Ty::Dict(_)))
                                && !self.compatible(&got, &target)
                                && let Some(binding) = self.binding_annotation(&cm.object, 0)
                            {
                                self.make_opaque(binding);
                            }
                        }
                        // What is assigned into such a record's binding under
                        // an annotation of its own is the same object, so that
                        // annotation is read the same way rather than copied.
                        if let AssignmentTarget::AssignmentTargetIdentifier(id) = &a.left
                            && let Some(binding) = self.identifier_annotation(id, 0)
                            && self.is_opaque(binding)
                            && let Expression::TSAsExpression(cast) = a.right.without_parentheses()
                        {
                            self.make_opaque(&cast.type_annotation);
                        }
                        // A field whose annotation holds the layouts of what is
                        // stored at others is read as what is stored.
                        let field = match &a.left {
                            AssignmentTarget::StaticMemberExpression(m) => Some((&m.object, m.property.name.to_string())),
                            AssignmentTarget::PrivateFieldExpression(p) => Some((&p.object, format!("#{}", p.field.name))),
                            _ => None,
                        };
                        if let Some((object, name)) = field
                            && !self.compatible(&got, &target)
                            && let Some(Ty::Class(class)) = self.a.ty.get(&object.node_id()).map(|t| t.inner().clone())
                            && let Some(annotation) = self.field_annotation(&class, &name)
                        {
                            self.refine_declared(annotation, &a.right, &got, &target);
                        }
                        let any_via_checked = !self.compatible(&got, &target)
                            && !matches!(got.inner(), Ty::Error | Ty::Never | Ty::Unknown | Ty::Any)
                            && !matches!(target.inner(), Ty::Error | Ty::Never | Ty::Unknown | Ty::Any)
                            && (!got.is_opt() || target.is_opt())
                            && {
                                let left_node = match &a.left {
                                    AssignmentTarget::AssignmentTargetIdentifier(id) => Some(id.node_id()),
                                    AssignmentTarget::StaticMemberExpression(m) => Some(m.node_id()),
                                    AssignmentTarget::ComputedMemberExpression(m) => Some(m.node_id()),
                                    AssignmentTarget::PrivateFieldExpression(p) => Some(p.node_id()),
                                    _ => None,
                                };
                                let lhs_ct = left_node.and_then(|ln| self.checked_type(ln));
                                let rhs_ct = self.checked_type(a.right.node_id());
                                lhs_ct.zip(rhs_ct).is_some_and(|(lhs_ct, rhs_ct)| {
                                    (self.checked_contains_any(lhs_ct)
                                        || self.checked_contains_any(rhs_ct))
                                        && self
                                            .checked
                                            .as_deref_mut()
                                            .is_some_and(|ch| ch.checker.is_type_assignable_to(rhs_ct, lhs_ct))
                                })
                            }
                            && self
                                .type_relation()
                                .asserted(&got, &target)
                                .is_some_and(|plan| self.asserted_covers_all(&got, &plan));
                        if any_via_checked {
                            let narrow_to = if target.is_opt() && !got.is_opt() {
                                target.inner().clone()
                            } else {
                                target.clone()
                            };
                            self.a
                                .implied_narrow
                                .insert((self.scope, a.right.node_id()), narrow_to);
                        } else {
                            self.check(a.right.span(), &got, &target);
                        }
                        if let AssignmentTarget::StaticMemberExpression(member) = &a.left
                            && matches!(self.a.ty.get(&member.object.node_id()).map(Ty::inner), Some(Ty::Fn(_)))
                        {
                            self.check(a.right.span(), &target, &Ty::Unknown);
                        }
                        // The expression is worth what was stored, which `tsc`
                        // types as the right side: `set(k, (v = f()))` hands
                        // over a `string` where `v` may also be absent.
                        let present = target.inner();
                        let worth = (target.is_opt() && !got.is_opt() && got.widen_lits() == *present)
                            .then(|| present.clone());
                        if let Some(worth) = worth {
                            return worth;
                        }
                        // A binding holding more than the right side's type
                        // is worth the right side all the same:
                        // `heads.set(k, (head = read(k)))` hands over the
                        // promise where `head` may also be a string.
                        let widened = got.widen_lits();
                        // Any target, since the value is the constant whatever
                        // the place holds.
                        if matches!(widened, Ty::Undef | Ty::Null) && self.compatible(&widened, &target) {
                            return widened;
                        }
                        if matches!(&a.left, AssignmentTarget::AssignmentTargetIdentifier(_))
                            && widened != target
                            && !matches!(widened.inner(), Ty::Never | Ty::Error | Ty::Any | Ty::Unknown)
                            && (any_via_checked || self.compatible(&widened, &target))
                        {
                            return widened;
                        }
                    }
                    // Every arithmetic and bitwise operator the binary form
                    // has, because `x op= y` is `x = x op y`. Seven were
                    // missing here and in the emitter, so `a &= 1` was refused
                    // where `a & 1` was not.
                    AssignmentOperator::Addition
                    | AssignmentOperator::Subtraction
                    | AssignmentOperator::Multiplication
                    | AssignmentOperator::Division
                    | AssignmentOperator::Remainder
                    | AssignmentOperator::Exponential
                    | AssignmentOperator::BitwiseAnd
                    | AssignmentOperator::BitwiseOR
                    | AssignmentOperator::BitwiseXOR
                    | AssignmentOperator::ShiftLeft
                    | AssignmentOperator::ShiftRight
                    | AssignmentOperator::ShiftRightZeroFill => {
                        let got = self.tc_expr(&a.right, Some(&target));
                        // A `bigint` has every operator a `number` has except
                        // `>>>`, which is a width and it has none. `x op= y`
                        // is `x = x op y`, so refusing it here where the
                        // binary form is built was a hole rather than a rule.
                        let big = target.inner() == &Ty::BigInt
                            && got.inner() == &Ty::BigInt
                            && a.operator != AssignmentOperator::ShiftRightZeroFill;
                        // An `any` on either side of `+=` is the dynamic
                        // `+`, whose answer is read back as the target's.
                        let untyped = |t: &Ty| matches!(t.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_));
                        let dynamic = a.operator == AssignmentOperator::Addition
                            && (untyped(&target) || untyped(&got))
                            && got != Ty::Void;
                        if dynamic {
                            for t in [&target, &got, &Ty::Str, &Ty::Num, &Ty::BigInt] {
                                self.compatible(t, &Ty::Unknown);
                            }
                        }
                        let left_node = match &a.left {
                            AssignmentTarget::AssignmentTargetIdentifier(id) => Some(id.node_id()),
                            AssignmentTarget::StaticMemberExpression(m) => Some(m.node_id()),
                            AssignmentTarget::ComputedMemberExpression(m) => Some(m.node_id()),
                            _ => None,
                        };
                        let dynamic_num = (target == Ty::Any
                            || left_node.is_some_and(|n| self.is_any_node(n, &target))
                            || self.is_any_node(a.right.node_id(), &got))
                            && target.inner() != &Ty::Error
                            && got.inner() != &Ty::Error
                            && got != Ty::Void;
                        if dynamic_num {
                            self.compatible(&target, &Ty::Unknown);
                            self.compatible(&got, &Ty::Unknown);
                        }
                        let js_opt_num = self.graph.unit(self.file).program.source_type.is_javascript()
                            && (target.is_num() || matches!(&target, Ty::Opt(i, n) if i.is_num() && !n.null))
                            && (got.is_num() || matches!(&got, Ty::Opt(i, n) if i.is_num() && !n.null));
                        let ok = dynamic
                            || dynamic_num
                            || js_opt_num
                            || (target.is_num() && got.is_num())
                            || big
                            || (target == Ty::Str
                                && a.operator == AssignmentOperator::Addition
                                && got != Ty::Void)
                            // A side already refused says nothing about what
                            // the operator may do with it.
                            || target.inner() == &Ty::Error
                            || got.inner() == &Ty::Error;
                        if !ok {
                            self.err(
                                a.span,
                                format!("`{}` is not defined for `{target}` and `{got}`",
                                    a.operator.as_str()),
                            );
                        }
                    }
                    // `a ??= b` stores only when the test fails, and the
                    // value it produces is whatever the target holds after.
                    AssignmentOperator::LogicalAnd
                    | AssignmentOperator::LogicalOr
                    | AssignmentOperator::LogicalNullish => {
                        let want = if a.operator == AssignmentOperator::LogicalNullish {
                            target.inner().clone()
                        } else {
                            target.clone()
                        };
                        // `&&=` answers what it read where that was falsy, and
                        // an element read past the end is `undefined`, which
                        // the type it is written at does not say.
                        let past_end = a.operator == AssignmentOperator::LogicalAnd
                            && matches!(&a.left, AssignmentTarget::ComputedMemberExpression(m)
                                if !self.unchecked_index
                                    && !self.a.unchecked.contains(&m.node_id())
                                    && matches!(self.ty_at_opt(m.object.node_id()).as_ref().map(Ty::inner),
                                        Some(Ty::Array(_) | Ty::TypedArray(_))));
                        let got = self.tc_expr(&a.right, Some(&want));
                        // What is stored has to fit the target as declared:
                        // `text ??= await read()` where `read` may answer
                        // nothing leaves `text` possibly absent, which is a
                        // narrowing not taken rather than an error.
                        let stored_may_be_absent = a.operator == AssignmentOperator::LogicalNullish
                            && got.is_opt()
                            && target.is_opt();
                        if stored_may_be_absent {
                            self.check(a.right.span(), &got, &target);
                            return target;
                        }
                        self.check(a.right.span(), &got, &want);
                        return if past_end && !want.is_opt() { want.opt() } else { want };
                    }
                }
                target
            }
            Expression::UpdateExpression(u) => {
                let mut t = self.tc_simple_target(&u.argument);
                if t.inner() == &Ty::Error {
                    return Ty::Error;
                }
                if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &u.argument {
                    t = self.present_by_flow(t, id);
                }
                let arg_node = match &u.argument {
                    SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => Some(id.node_id()),
                    SimpleAssignmentTarget::StaticMemberExpression(m) => Some(m.node_id()),
                    SimpleAssignmentTarget::ComputedMemberExpression(m) => Some(m.node_id()),
                    _ => None,
                };
                let is_any = t == Ty::Any || arg_node.is_some_and(|n| self.is_any_node(n, &t));
                if !t.is_num() && !is_any {
                    self.err(u.span, format!("`++`/`--` needs a number, found `{}`", self.a.show(&t)));
                    return Ty::Error;
                }
                Ty::Num
            }
            // A top-level mixin call whose members are statically lowered onto
            // the target class prototype.
            Expression::CallExpression(c) if self.a.mixin_calls.contains(&c.node_id()) => Ty::Void,
            // A call that only defines a constructor function and answers
            // it is that function's class, which is all it builds.
            Expression::CallExpression(c) if self.a.class_inits.contains_key(&c.node_id()) => {
                let class = self.a.class_inits[&c.node_id()].clone();
                Ty::Fn(Arc::new(self.class_value_type(&class)))
            }
            Expression::CallExpression(c) => {
                let outer = std::mem::replace(&mut self.call_wanted, hint.cloned());
                let t = self.tc_call(c, hint);
                self.call_wanted = outer;
                t
            }
            Expression::NewExpression(n) => self.tc_new(n, hint),
            // A member read is its declared type, read off the object as the
            // object is here, narrowed by the tests and stores on the path to
            // the read.
            Expression::StaticMemberExpression(m) => {
                let t = self.tc_static_member_with_hint(m, hint);
                self.member_flow_ty(e, t)
            }
            Expression::ComputedMemberExpression(m) => {
                let t = self.tc_computed_member(m, e.node_id());
                // A read held as possibly absent because the program tests
                // it, which the check stage types present under its own
                // unchecked indexing: its reading is the declaration, not a
                // narrowing, and taking it would lose the `undefined` the
                // test is there for.
                match self.flow_ty(e, &t) {
                    Some(f) if t.is_opt() && !f.is_opt() && self.read_absent.contains(&e.node_id()) => t,
                    f => f.unwrap_or(t),
                }
            }
            Expression::ArrayExpression(a) => {
                if self.tuple_context == Some(a.node_id()) && a.elements.iter().all(|element| element.as_expression().is_some()) {
                    let fields = a.elements.iter().filter_map(|element| element.as_expression())
                        .map(|element| self.tc_expr(element, None)).collect();
                    return Ty::tuple(fields);
                }
                // A tuple spread into a tuple, `[...stamp, integrity]`: each
                // position of the one spread is a position written, so the
                // literal is as long as they come to and each is held to the
                // position it lands in.
                if let Some(want) = self.hint_tuple(hint)
                    && a.elements.iter().any(|el| matches!(el, ArrayExpressionElement::SpreadElement(_)))
                {
                    let mut at = 0;
                    let mut fixed = true;
                    for el in &a.elements {
                        if let ArrayExpressionElement::SpreadElement(sp) = el {
                            let from = self.tc_expr(&sp.argument, None);
                            let Ty::Tuple(parts) = &from else {
                                fixed = false;
                                break;
                            };
                            for part in parts.iter() {
                                if let Some(w) = want.get(at) {
                                    self.check_assign(sp.span, part, w);
                                }
                                at += 1;
                            }
                        } else if let Some(x) = el.as_expression() {
                            let w = want.get(at).cloned();
                            let got = self.tc_expr(x, w.as_ref());
                            if let Some(w) = &w {
                                self.check_assign(x.span(), &got, w);
                            }
                            at += 1;
                        }
                    }
                    if fixed {
                        let least = want.required_count();
                        if at < least || at > want.len() {
                            self.err(a.span, format!("expected {least}..{} tuple element(s), got {at}", want.len()));
                        }
                        return Ty::Tuple(want);
                    }
                }
                if let Some(want) = self.hint_tuple(hint) {
                    // `[number, number?]` accepts one element or two: a
                    // trailing optional position may be left off, exactly as a
                    // trailing optional parameter may. Everything before the
                    // first optional one has to be there.
                    let least = want.required_count();
                    if a.elements.len() < least || a.elements.len() > want.len() {
                        let bound = if least == want.len() {
                            format!("{}", want.len())
                        } else {
                            format!("{least}..{}", want.len())
                        };
                        self.err(
                            a.span,
                            format!(
                                "expected {bound} tuple element(s), got {}",
                                a.elements.len()
                            ),
                        );
                    }
                    for (el, w) in a.elements.iter().zip(&want) {
                        if let Some(x) = el.as_expression() {
                            let got = self.tc_expr(x, Some(w));
                            self.check_assign(x.span(), &got, w);
                        }
                    }
                    return Ty::Tuple(want);
                }
                if let Some(Ty::OpenTuple(want)) = hint.map(Ty::peel_opt).cloned() {
                    let elem_joined = match want.array.inner() {
                        Ty::Array(e) => (**e).clone(),
                        _ => Ty::Unknown,
                    };
                    let mut count = 0usize;
                    let mut saw_spread = false;
                    for (i, el) in a.elements.iter().enumerate() {
                        if let ArrayExpressionElement::SpreadElement(sp) = el {
                            saw_spread = true;
                            let t = self.tc_expr(&sp.argument, None);
                            count += t.minimum_len();
                            let e = self.spread_elem_of(sp, &t);
                            let expected = if i < want.head.len() { &elem_joined } else { &want.rest };
                            self.check_assign(sp.span, &e, expected);
                            let _ = self.compatible(&e, &elem_joined);
                            continue;
                        }
                        let Some(x) = el.as_expression() else {
                            self.err(a.span, "array holes are not supported");
                            continue;
                        };
                        count += 1;
                        let expected = if !saw_spread && i < want.head.len() {
                            &want.head[i]
                        } else {
                            &want.rest
                        };
                        let got = self.tc_expr(x, Some(expected));
                        self.check_assign(x.span(), &got, expected);
                        let _ = self.compatible(&got, &elem_joined);
                    }
                    if count < want.min_len {
                        self.err(
                            a.span,
                            format!("expected at least {} tuple element(s), got {count}", want.min_len),
                        );
                    }
                    return Ty::OpenTuple(want);
                }
                // Through an option too: `let g: T[] | undefined` assigned
                // `[]` wants `T`, and reading the hint without unwrapping left
                // the literal with nothing to say and a second error naming
                // the `number[]` it fell back to.
                let elem = match hint.map(|h| h.inner()) {
                    Some(Ty::Array(e)) => Some((**e).clone()),
                    _ => None,
                };
                // Where the type the elements are measured against came from.
                // An annotation and the first element are different errors: in
                // the one an element is the wrong type, and in the other the
                // literal is holding two and has no element type at all.
                let annotated = elem.is_some();
                let mut inferred = elem;
                let sibling = !annotated && a.elements.iter().any(|element| {
                    !element.as_expression().is_some_and(empty_array_tree)
                });
                let mut deferred = Vec::new();
                // Under a `const` type parameter a literal whose elements
                // are of different types is the tuple of them, which is what
                // `tsc` reads for every array literal there: `Schema.Union([
                // ConnectionError, AuthenticationError ])` hands a `const
                // Members` a list of two constructors, and the annotation
                // beside it names the tuple. A list of one type stays the
                // array it always was, so nothing already compiled changes.
                let mut parts: Vec<Ty> = Vec::new();
                let mut spread = false;
                let mut tuple = false;
                let mut minimum = 0;
                for el in &a.elements {
                    if let ArrayExpressionElement::SpreadElement(sp) = el {
                        spread = true;
                        let t = self.tc_expr(&sp.argument, None);
                        minimum += t.minimum_len();
                        let e = self.spread_elem_of(sp, &t);
                        match &inferred {
                            Some(w) if annotated => self.check(sp.span, &e, w),
                            Some(w) if !self.type_relation().compatible(&e, w) => {
                                let mut members = UnionParts::default();
                                self.collect_member(w.clone(), &mut members);
                                self.collect_member(e, &mut members);
                                inferred = Some(self.assemble_union(sp.span, members));
                            }
                            Some(_) => {}
                            None => inferred = Some(e),
                        }
                        continue;
                    }
                    let Some(x) = el.as_expression() else {
                        self.err(a.span, "array holes are not supported");
                        continue;
                    };
                    minimum += 1;
                    if sibling && inferred.is_none() && empty_array_tree(x) {
                        deferred.push((parts.len(), x));
                        parts.push(Ty::Never);
                        continue;
                    }
                    // Its own type first under a `const` parameter, because
                    // a literal typed against the first element's layout
                    // takes that layout and reports the difference, and
                    // whether it differs is the question.
                    let own = match &inferred {
                        Some(w) if self.const_ctx && !annotated && !spread => {
                            let own = self.tc_expr(x, None);
                            (!self.compatible(&own, w)).then_some(own)
                        }
                        _ => None,
                    };
                    // A function written in the list is typed on its own, as
                    // `tsc` types it with nothing around the literal: the
                    // first element's return type is no claim on the second,
                    // so `[() => make(), () => { log(); }]` holds both.
                    // So is a list written in the list: `[[1, 2], ["a"]]` is
                    // `(number[] | string[])[]`, and typed against the first
                    // list the second read the first one's type as its own
                    // annotation and was refused. A list of nothing but
                    // empty lists still takes its siblings' type.
                    let alone = !annotated
                        && (matches!(
                            x.without_parentheses(),
                            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
                        ) && inferred.as_ref().is_some_and(|w| matches!(w.inner(), Ty::Fn(_)))
                            || matches!(x.without_parentheses(), Expression::ArrayExpression(_))
                                && !empty_array_tree(x)
                                && inferred.is_some());
                    // A first element that can never hold a value, the
                    // `Promise<never>` of `Promise.reject(e)`, says nothing
                    // about the next: it takes whatever that one is.
                    let empty_so_far = !annotated && inferred.as_ref().is_some_and(holds_never);
                    let as_never_in_unknown = !annotated
                        && hint.is_some_and(|h| matches!(h.inner(), Ty::Unknown | Ty::Any))
                        && matches!(
                            x.without_parentheses(),
                            Expression::TSAsExpression(a) if matches!(a.type_annotation, TSType::TSNeverKeyword(_))
                        );
                    let t = match own {
                        Some(own) => own,
                        None if as_never_in_unknown => self.tc_expr(x, hint),
                        None if alone || empty_so_far => self.tc_expr(x, None),
                        None if !annotated && inferred.is_some() => {
                            let prev = self.no_narrow_node.replace(x.without_parentheses().node_id());
                            let ty = self.tc_expr(x, inferred.as_ref());
                            self.no_narrow_node = prev;
                            ty
                        }
                        None => self.tc_expr(x, inferred.as_ref()),
                    };
                    // Under a `const` type parameter the elements keep the
                    // literal types they were written with, so a list of
                    // different ones is the set of them rather than a
                    // mismatch against the first: `["hello", "hi"]` is
                    // `"hello" | "hi"`.
                    if self.const_ctx
                        && let Some(joined) =
                            inferred.as_ref().and_then(|w| join_str_lits(w, &t))
                        {
                            inferred = Some(joined);
                            continue;
                        }
                    parts.push(t.clone());
                    match &inferred {
                        Some(w) if annotated => self.check(x.span(), &t, w),
                        Some(w) if self.const_ctx && !spread && !self.compatible(&t, w) => {
                            tuple = true;
                        }
                        Some(w) if let Some(joined) = join_fns(w, &t) => inferred = Some(joined),
                        Some(w) if holds_never(w) && self.compatible(w, &t) => inferred = Some(t),
                        Some(w) if holds_never(&t) && self.compatible(&t, w) => {}
                        // Joined by the relation alone: an `unknown` or `any`
                        // after a concrete element widens the array rather than
                        // forcing the element into the first element's type.
                        Some(w)
                            if !self.type_relation().compatible(&t, w)
                                || matches!(t, Ty::Null | Ty::Undef)
                                || (matches!(t.inner(), Ty::Any | Ty::Unknown)
                                    && !matches!(w.inner(), Ty::Any | Ty::Unknown))
                                || matches!(w.inner(), Ty::Null | Ty::Undef) =>
                        {
                            let mut members = UnionParts::default();
                            self.collect_member(w.clone(), &mut members);
                            self.collect_member(t, &mut members);
                            inferred = Some(self.assemble_union(x.span(), members));
                        }
                        Some(_) => {}
                        None => inferred = Some(t),
                    }
                }
                for (index, expr) in deferred {
                    let ty = self.tc_expr(expr, inferred.as_ref());
                    if let Some(want) = &inferred { self.check(expr.span(), &ty, want); }
                    parts[index] = ty;
                }
                if tuple && !spread {
                    return Ty::tuple(parts);
                }
                match inferred {
                    // Each written element contributes one required position;
                    // a spread contributes only its guaranteed minimum.
                    Some(t)
                        if matches!(hint.map(Ty::peel_opt), Some(Ty::ArrayMin(..)))
                            && minimum > 0 =>
                    {
                        Ty::ArrayMin(Arc::new(Ty::Array(Arc::new(t))), minimum)
                    }
                    Some(t) => Ty::Array(Arc::new(t)),
                    // Nothing in it and nothing around it saying what it
                    // holds, so what does is what is put into it later.
                    None => match self.settled_container(a.node_id(), Empty::Array) {
                        Some(t) => t,
                        // `[] as any`, `[] as unknown`, or `const u: unknown = []`:
                        // an empty array going directly into an erased slot is born
                        // as `unknown[]` so its element ops carry `unknown`.
                        None if a.elements.is_empty()
                            && hint.is_some_and(|h| matches!(h.inner(), Ty::Any | Ty::Unknown)) =>
                        {
                            Ty::Array(Arc::new(Ty::Unknown))
                        }
                        // In JS units, an unhinted empty array literal (`this._items = []`)
                        // has no syntax for a type annotation; default to `any[]` (matching
                        // `tsc --allowJs`) when flow-based fill inference found no narrower type.
                        None if a.elements.is_empty()
                            && self.graph.unit(self.file).program.source_type.is_javascript() =>
                        {
                            Ty::Array(Arc::new(Ty::Any))
                        }
                        // `shims ?? []`, where `tsc` reads the literal as a
                        // `never[]`: a list that holds nothing, which beside
                        // another iterable adds nothing to walk.
                        None if self.checked_lowered(a.node_id(), a.span).is_some_and(|t| matches!(&t, Ty::Array(e) if **e == Ty::Never)) => {
                            Ty::Array(Arc::new(Ty::Never))
                        }
                        None => {
                            self.err(a.span, "empty array literal needs a type annotation");
                            Ty::Array(Arc::new(Ty::Num))
                        }
                    },
                }
            }
            Expression::ArrowFunctionExpression(f) => {
                let body = match &f.body {
                    ArrowFunctionBody::FunctionBody(b) => LamBody::Block(b),
                    other => LamBody::Expr(other.as_expression().unwrap()),
                };
                self.in_own_type_params(f.type_parameters.as_deref(), |me| {
                    me.tc_lambda(
                        e.node_id(),
                        &f.params,
                        body,
                        f.return_type.as_deref(),
                        f.r#async,
                        hint,
                        crate::ty::FunctionKind::Arrow,
                        None,
                    )
                })
            }
            Expression::FunctionExpression(f) => {
                let Some(b) = &f.body else {
                    self.err(f.span, "function expression needs a body");
                    return Ty::Error;
                };
                // A named function expression binds its own name inside its
                // own body, which is how `function fact(n) { ... fact(n-1) }`
                // recurses without anything outside it having a name for it.
                // `tc_lambda_named` binds `self_sym` once contextual parameter
                // types and the return type are resolved, and records a
                // one-member family when the body references itself.
                let self_sym = f.id.as_ref().and_then(|id| self.binding_sym(id));
                // A receiver the function declares, or the one the position
                // calls it with where its body reads `this`: a reviver is
                // handed the holder of each value, and says so by nothing but
                // using it.
                let this_param = self.declared_this(f).or_else(|| match hint.map(Ty::inner) {
                    Some(Ty::Fn(h)) if crate::infer::closure::reads_this(&LamBody::Block(b)) => {
                        h.this_param.as_deref().cloned()
                    }
                    _ => None,
                });
                self.in_own_type_params(f.type_parameters.as_deref(), |me| {
                    me.tc_lambda_named(
                        e.node_id(),
                        &f.params,
                        LamBody::Block(b),
                        f.return_type.as_deref(),
                        f.r#async,
                        hint,
                        GenericSyntax::Fn(f).function_kind(),
                        this_param,
                        self_sym,
                    )
                })
            }
            Expression::ObjectExpression(o) if self.a.mixin_objects.contains(&o.node_id()) => {
                // Members of this mixin object are typed directly as methods,
                // accessors, and fields of their target class (`tc_class_mixins`).
                hint.cloned()
                    .unwrap_or_else(|| Ty::Shape(self.intern_spelled(Vec::new())))
            }
            Expression::ObjectExpression(o) => {
                // A record is what the literal is when a record is what the
                // position wants, and also when it copies one: `{ ...r }` has
                // the keys `r` has, which no layout knows. The keys go into a
                // table rather than a layout, so nothing here interns a shape
                // and the literal's own field list is never a type.
                // Two records spread together hold either's values, as
                // `{ ...packages, ...workspaces }` does in `tsc`.
                let spread_dict = match hint.map(|h| h.inner()) {
                    Some(Ty::Dict(_)) => None,
                    _ => {
                        let mut sources: Vec<(Ty, bool)> = Vec::new();
                        // What the literal writes whatever a record among its
                        // sources holds: a name written out, and a property
                        // a layout it spreads declares without calling it
                        // optional.
                        let mut written: Vec<String> = Vec::new();
                        for prop in &o.properties {
                            match prop {
                                ObjectPropertyKind::ObjectProperty(pr) => written.extend(self.key_name(&pr.key)),
                                ObjectPropertyKind::SpreadProperty(sp) => {
                                    let (t, conditional) = self.spread_source(&sp.argument, None);
                                    if conditional {
                                        continue;
                                    }
                                    if let Some(fields) = self.a.enumerable_fields(t.inner()) {
                                        written.extend(fields.into_iter().filter(|f| !f.may_be_absent()).map(|f| f.name));
                                    }
                                    let is_any_spread = matches!(t.peel_opt(), Ty::Any)
                                        || self
                                            .checked_type(sp.argument.node_id())
                                            .is_some_and(|c| self.checked_is_any(c));
                                    sources.push((t, is_any_spread));
                                }
                            }
                        }
                        // Where the position names a layout and the literal
                        // writes every property it requires, a record among
                        // the sources is read as that layout names, which is
                        // what `tsc` takes `{ ...defaults, ...given }` as.
                        // A layout of no properties names nothing to read.
                        let names_layout = match hint.map(|h| h.inner()) {
                            Some(Ty::Shape(i)) => {
                                let wanted = &self.a.shapes[*i as usize];
                                !wanted.fields.is_empty()
                                    && wanted.fields.iter().all(|f| f.may_be_absent() || written.contains(&f.name))
                            }
                            _ => false,
                        };
                        let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
                        let mut values = UnionParts::default();
                        let mut any = false;
                        let mut any_val = false;
                        for (t, is_any_spread) in &sources {
                            if names_layout {
                                break;
                            }
                            if let Ty::Indexed { value, .. } = t.peel_opt() {
                                any = true;
                                self.collect_member((**value).clone(), &mut values);
                                continue;
                            }
                            match t.inner() {
                                Ty::Dict(v) => {
                                    any = true;
                                    self.collect_member((**v).clone(), &mut values);
                                }
                                // A union holding a record spreads into a
                                // record too: whichever member the value is,
                                // a record's entries or a layout's fields.
                                Ty::Sum(u)
                                    if self.a.sums[*u as usize].members.iter().any(|m| {
                                        matches!(m.peel_opt(), Ty::Dict(_) | Ty::Indexed { .. })
                                    })
                                        && self.a.sums[*u as usize].members.iter().all(|m| {
                                            matches!(
                                                m.peel_opt(),
                                                Ty::Dict(_)
                                                    | Ty::Indexed { .. }
                                                    | Ty::Shape(_)
                                                    | Ty::Iface(_)
                                                    | Ty::Class(_)
                                                    | Ty::Undef
                                                    | Ty::Null
                                            )
                                        }) =>
                                {
                                    any = true;
                                    for m in self.a.sums[*u as usize].members.clone() {
                                        match m.peel_opt() {
                                            Ty::Dict(v) | Ty::Indexed { value: v, .. } => {
                                                self.collect_member((**v).clone(), &mut values);
                                            }
                                            other => {
                                                for f in self.a.enumerable_fields(other).unwrap_or_default() {
                                                    if !f.name.starts_with("@@") {
                                                        self.collect_member(f.ty.clone(), &mut values);
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                // Spreading an open `object`, `any`, or `unknown` value when no
                                // concrete layout is expected builds a `Record<string, unknown>`
                                // (or `any` if the spread was typed `any`) via `spread_into_record`.
                                _ if self.spreads_whatever(t)
                                    && hint.is_none_or(|h| matches!(h.inner(), Ty::Unknown | Ty::Any)) =>
                                {
                                    any = true;
                                    if *is_any_spread {
                                        any_val = true;
                                    } else {
                                        self.collect_member(Ty::Unknown, &mut values);
                                    }
                                    let _ = self.compatible(t, &Ty::Unknown);
                                }
                                // In JS units, spreading `any`/`unknown`, an arbitrary
                                // union, or an optional object builds a `Record<string, any>`
                                // via `spread_into_record`.
                                Ty::Unknown | Ty::Sum(_) if is_js => {
                                    any = true;
                                    any_val = true;
                                    let _ = self.compatible(t, &Ty::Unknown);
                                }
                                _ if is_js && t.is_opt() => {
                                    any = true;
                                    any_val = true;
                                    let _ = self.compatible(t, &Ty::Unknown);
                                }
                                _ => {}
                            }
                        }
                        if any_val {
                            Some(Ty::Dict(Arc::new(Ty::Any)))
                        } else {
                            any.then(|| Ty::Dict(Arc::new(self.assemble_union(o.span, values))))
                        }
                    }
                };
                let filled_dict = if spread_dict.is_none()
                    && self.graph.unit(self.file).program.source_type.is_javascript()
                {
                    let is_param_default = self
                        .graph
                        .unit(self.file)
                        .local_node_id(o.node_id())
                        .is_some_and(|lid| {
                            matches!(
                                self.sem().nodes().parent_kind(lid),
                                oxc_ast::AstKind::FormalParameter(_)
                            )
                        });
                    let base = if hint.is_none() {
                        self.settled_container(o.node_id(), Empty::Dict).or_else(|| {
                            (o.properties.is_empty() && !is_param_default)
                                .then(|| Ty::Dict(Arc::new(Ty::Any)))
                        })
                    } else {
                        None
                    };
                    // JS incremental object construction (`const o = { view }; o.depthLoadOp = ...; o[k] = ...`):
                    // if a local variable receiving an unhinted/any-hinted JS object literal later
                    // receives property writes for keys not in the literal (or computed writes),
                    // hold it as a dynamic `Record<string, any>`.
                    base.or_else(|| {
                        if !hint.is_none_or(|h| matches!(h.inner(), Ty::Unknown | Ty::Any))
                            || o.properties.iter().any(|p| matches!(p, ObjectPropertyKind::SpreadProperty(_)))
                        {
                            return None;
                        }
                        let Some((root, None)) = self.bound_to else { return None };
                        let initial_keys: Vec<String> = o
                            .properties
                            .iter()
                            .filter_map(|p| match p {
                                ObjectPropertyKind::ObjectProperty(pr) => prop_name(&pr.key),
                                _ => None,
                            })
                            .collect();
                        let has_extra_write = self.sem().nodes().iter().any(|node| {
                            let oxc_ast::AstKind::AssignmentExpression(a) = node.kind() else {
                                return false;
                            };
                            match &a.left {
                                AssignmentTarget::StaticMemberExpression(sm) => {
                                    matches!(sm.object.without_parentheses(), Expression::Identifier(id) if self.sym_of(id) == Some(root))
                                        && !initial_keys.iter().any(|k| k == sm.property.name.as_str())
                                }
                                AssignmentTarget::ComputedMemberExpression(cm) => {
                                    matches!(cm.object.without_parentheses(), Expression::Identifier(id) if self.sym_of(id) == Some(root))
                                }
                                _ => false,
                            }
                        });
                        has_extra_write.then(|| Ty::Dict(Arc::new(Ty::Any)))
                    })
                } else {
                    None
                };
                let hint = filled_dict.as_ref().or(spread_dict.as_ref()).or(hint);
                if let Some(Ty::Dict(v)) = hint.map(|h| h.inner()) {
                    let v = (**v).clone();
                    for prop in &o.properties {
                        let ObjectPropertyKind::ObjectProperty(pr) = prop else {
                            let ObjectPropertyKind::SpreadProperty(sp) = prop else { continue };
                            let from = self.tc_expr(&sp.argument, Some(&Ty::Dict(Arc::new(v.clone()))));
                            if let Ty::Class(name) = from.inner() {
                                self.a.observed_class_properties.insert(name.clone());
                            }
                            if let Ty::Indexed { value, .. } = from.peel_opt() {
                                self.check(sp.span, value, &v);
                                let _ = self.compatible(value, &Ty::Unknown);
                                continue;
                            }
                            match from.inner() {
                                Ty::Dict(w) => {
                                    let w = (**w).clone();
                                    self.check(sp.span, &w, &v);
                                }
                                // A value with a layout spreads its own
                                // enumerable properties in, each a value
                                // the record has to hold.
                                other if self.a.enumerable_fields(other).is_some() => {
                                    for f in self.a.enumerable_fields(other).expect("checked") {
                                        if f.name.starts_with("@@") {
                                            continue;
                                        }
                                        self.check(sp.span, &f.ty, &v);
                                    }
                                }
                                // A union of records and layouts: whichever
                                // member it is, each value it hands over.
                                Ty::Sum(u)
                                    if self.a.sums[*u as usize].members.iter().all(|m| {
                                        matches!(
                                            m.peel_opt(),
                                            Ty::Dict(_)
                                                | Ty::Indexed { .. }
                                                | Ty::Shape(_)
                                                | Ty::Iface(_)
                                                | Ty::Class(_)
                                                | Ty::Undef
                                                | Ty::Null
                                        )
                                    }) =>
                                {
                                    for m in self.a.sums[*u as usize].members.clone() {
                                        match m.peel_opt() {
                                            Ty::Dict(w) => {
                                                let w = (**w).clone();
                                                self.check(sp.span, &w, &v);
                                            }
                                            Ty::Indexed { value: w, .. } => {
                                                let w = (**w).clone();
                                                self.check(sp.span, &w, &v);
                                                let _ = self.compatible(&w, &Ty::Unknown);
                                            }
                                            other => {
                                                for f in self.a.enumerable_fields(other).unwrap_or_default() {
                                                    if f.name.starts_with("@@") {
                                                        continue;
                                                    }
                                                    self.check(sp.span, &f.ty, &v);
                                                }
                                            }
                                        }
                                    }
                                }
                                // A discriminated union of shapes and classes:
                                // whichever member it holds, each value it
                                // hands over.
                                Ty::Union(u) => {
                                    for (_, owner) in self.a.unions[*u as usize].members.clone() {
                                        let member = match owner {
                                            FieldOwner::Shape(id) => Ty::Shape(id),
                                            FieldOwner::Class(name) => {
                                                self.a.observed_class_properties.insert(name.clone());
                                                Ty::Class(name)
                                            }
                                            _ => continue,
                                        };
                                        for f in self.a.enumerable_fields(&member).unwrap_or_default() {
                                            if f.name.starts_with("@@") {
                                                continue;
                                            }
                                            self.check(sp.span, &f.ty, &v);
                                        }
                                    }
                                }
                                // Spreading `any` (or `any | undefined`) into any
                                // record is allowed by TypeScript.
                                _ if matches!(from.peel_opt(), Ty::Any) => {}
                                // An `object` and an `unknown` hand over
                                // whatever they have, which a record of
                                // `unknown`s has room for and no other has.
                                _ if self.spreads_whatever(&from) && matches!(v.inner(), Ty::Unknown | Ty::Any) => {}
                                _ if self.graph.unit(self.file).program.source_type.is_javascript()
                                    && matches!(v.inner(), Ty::Unknown | Ty::Any)
                                    && matches!(from.inner(), Ty::Sum(_) | Ty::Undef | Ty::Null) =>
                                {
                                    let _ = self.compatible(&from, &Ty::Unknown);
                                }
                                other => self.err(
                                    sp.span,
                                    format!("spreading `{}` into a record needs a record", self.a.show(other)),
                                ),
                            }
                            continue;
                        };
                        // A record's names are data, so a computed one is a
                        // key like any `r[k]` reads: a string, or a number,
                        // which an enum's member is.
                        if crate::infer::prop_name(&pr.key).is_none() {
                            let Some(computed) = pr.key.as_expression() else {
                                self.err(pr.span, "a record's key has to be a name or a value here");
                                continue;
                            };
                            let k = self.tc_expr(computed, Some(&Ty::Str));
                            if !self.is_record_key(&k)
                                && !self.is_any_node(computed.node_id(), &k)
                                && !self.checked_is_property_key(computed.node_id())
                            {
                                self.err(computed.span(), format!("a record's key is a string, number, or symbol, found `{k}`"));
                            }
                        }
                        let got = if let Some(f) = literal_method(pr) {
                            let dict_ty = Ty::Dict(Arc::new(v.clone()));
                            let ty = self.literal_method_ty(f, Some(&v), &dict_ty);
                            self.set_ty(pr.value.node_id(), ty.clone());
                            ty
                        } else {
                            self.tc_expr(&pr.value, Some(&v))
                        };
                        self.check(pr.value.span(), &got, &v);
                    }
                    return Ty::Dict(Arc::new(v));
                }
                // Under a union hint the literal answers to one member, and
                // which one is settled by the discriminant it writes. Without
                // this the fields get no hint at all, so `status: "fulfilled"`
                // stays a `string` and the literal matches no member.
                let want_shape = match hint.map(|h| h.inner()) {
                    // An interface of methods is a view, and a literal built
                    // for one is built at its layout: its members are what
                    // types each property, `update(chunk) {}` included.
                    // Indexed interfaces (`Iface & Record<string, V>` or an
                    // interface with `[k: string]: V`) still supply hints for
                    // their known fields; extra properties are checked against
                    // `want_index` below instead of being rejected as excess.
                    Some(Ty::Shape(i)) | Some(Ty::Iface(i)) => Some(*i),
                    Some(Ty::Union(u)) => {
                        let info = self.a.unions[*u as usize].clone();
                        let mut written = object_literal_str(o, &info.tag);
                        let mut narrowed_tags = false;
                        if written.is_none()
                            && let Some(tag_val) = o.properties.iter().find_map(|p| match p {
                                ObjectPropertyKind::ObjectProperty(pr)
                                    if !pr.computed
                                        && !pr.method
                                        && pr.kind == PropertyKind::Init
                                        && prop_name(&pr.key).as_deref() == Some(info.tag.as_str()) =>
                                {
                                    Some(&pr.value)
                                }
                                _ => None,
                            })
                        {
                            let mut try_tag = |tag_ty: &Ty| -> bool {
                                if tag_ty.is_opt() {
                                    return false;
                                }
                                match tag_ty.inner() {
                                    Ty::StrLit(s) if !info.numeric => {
                                        written = Some(s.clone());
                                        true
                                    }
                                    Ty::NumSet(ns) if info.numeric && ns.len() == 1 => {
                                        written = Some(ns[0].to_string());
                                        true
                                    }
                                    Ty::StrSet(tags)
                                        if !info.numeric
                                            && !tags.is_empty()
                                            && tags.iter().all(|t| info.member_of(t).is_some()) =>
                                    {
                                        narrowed_tags = true;
                                        true
                                    }
                                    _ => false,
                                }
                            };
                            let matched = self
                                .checked_lowered(tag_val.node_id(), tag_val.span())
                                .is_some_and(|t| try_tag(&t));
                            if !matched {
                                let before = self.errors.len();
                                let before_quiet = self.quiet_errors;
                                let quiet = std::mem::replace(&mut self.quiet, true);
                                let t = self.tc_expr(tag_val, None);
                                self.quiet = quiet;
                                self.errors.truncate(before);
                                self.quiet_errors = before_quiet;
                                let _ = try_tag(&t);
                            }
                        }
                        // A class member has no shape for a literal to take:
                        // an object literal is not an instance of a class, and
                        // the check below refuses it by name.
                        let found = written.as_deref().and_then(|v| info.member_of(v)).and_then(
                            |o| match o {
                                crate::mir::FieldOwner::Shape(i) => Some(i),
                                _ => None,
                            },
                        );
                        // A literal that opens with a spread and writes no
                        // discriminant takes the one the spread brings, so
                        // which member it is is the value's to say: it is
                        // typed as what it holds, and its assignment to the
                        // union is the structural one.
                        let spread_first = written.is_none()
                            && matches!(o.properties.first(), Some(ObjectPropertyKind::SpreadProperty(_)));
                        match found {
                            Some(i) => Some(i),
                            None if spread_first || narrowed_tags => None,
                            None => {
                                self.err(
                                    o.span,
                                    match written {
                                        Some(v) => format!(
                                            "no member of this union has `{}` of \"{v}\"",
                                            info.tag
                                        ),
                                        None => format!(
                                            "an object literal for a union has to write \
                                             its discriminant `{}` as a literal, so \
                                             which member it is can be decided here",
                                            info.tag
                                        ),
                                    },
                                );
                                None
                            }
                        }
                    }
                    _ => None,
                };
                let want = want_shape.map(|i| self.a.shapes[i as usize].clone());
                let want_index = want_shape.and_then(|i| match hint.map(|h| h.peel_opt()) {
                    Some(Ty::Indexed { value, .. }) => Some((**value).clone()),
                    _ => self.a.shapes[i as usize].index_value.clone(),
                });
                // Taken rather than read, so a literal nested deeper than one
                // property is not mistaken for a field of this binding.
                let bound = std::mem::take(&mut self.bound_to).and_then(|(s, f)| f.is_none().then_some(s));
                let mut fields: Vec<Field> = Vec::new();
                let mut pending_methods: Vec<(String, &'a Function<'a>, Option<Ty>)> = Vec::new();
                let mut accessors: Vec<(String, PropertyKind, &'a Function<'a>)> = Vec::new();
                // The accessors nothing has said the type of yet, each held
                // as an `unknown` until its getter's body answers.
                let mut untyped: Vec<String> = Vec::new();
                let mut spread_types: Vec<(usize, Ty)> = Vec::new();
                let mut written_out: Vec<String> = Vec::new();
                // The members of a union the literal opens by spreading, each
                // of which makes the literal a layout of its own.
                struct UnionSpread {
                    members: Vec<Ty>,
                    span: Span,
                    before: Vec<String>,
                    at: usize,
                }
                let mut union_spread: Option<UnionSpread> = None;
                let mut second_union_spread = false;
                for (at_prop, prop) in o.properties.iter().enumerate() {
                    // `{ ...a, y: 2 }`. Every layout here is known at compile
                    // time, so a spread is the source's fields written out in
                    // place and nothing at run time enumerates anything. A
                    // later property of the same name replaces an earlier one,
                    // which is the order the standard gives.
                    let ObjectPropertyKind::ObjectProperty(pr) = prop else {
                        let ObjectPropertyKind::SpreadProperty(sp) = prop else { continue };
                        let (from, conditional) = self.spread_source(&sp.argument, want.as_ref());
                        if conditional {
                            if self.scope != 0 {
                                self.a.scoped_conditional_spreads.insert((self.scope, sp.argument.node_id()));
                            } else {
                                self.a.conditional_spreads.insert(sp.argument.node_id());
                            }
                        }
                        spread_types.push((at_prop, from.clone()));
                        if let Ty::Class(name) = from.inner() {
                            self.a.observed_class_properties.insert(name.clone());
                        }
                        // A value of no known properties, spread where the
                        // position says which there may be: `tsc` types the
                        // literal `any` and takes it as the position's type,
                        // and here it is built at that layout, each declared
                        // property asked of the value as the program runs.
                        // One the literal does not write may then come from
                        // the spread, so it is a field of the literal as
                        // the position declares it.
                        //
                        // A position that also takes any other key is a
                        // view, and the literal a layout of its own under
                        // it: what the position names is still what there
                        // is to ask for.
                        let named = want.clone().or_else(|| match hint.map(|h| h.inner()) {
                            Some(Ty::Iface(i)) => Some(self.a.shapes[*i as usize].clone()),
                            _ => None,
                        });
                        if self.spreads_whatever(&from)
                            && let Some(w) = named.as_ref()
                        {
                            if self.scope != 0 {
                                self.a.scoped_dynamic_spreads.insert((self.scope, sp.argument.node_id()));
                            } else {
                                self.a.dynamic_spreads.insert(sp.argument.node_id());
                            }
                            for declared in &w.fields {
                                if !fields.iter().any(|g| g.name == declared.name) {
                                    fields.push(declared.clone());
                                }
                            }
                            continue;
                        }
                        // A union of layouts spreads whichever member the
                        // value is, and the literal is then that member's
                        // properties under what it writes itself: one layout
                        // for each, which is `tsc`'s spread over a union.
                        // Only as the literal's first entry, since which
                        // member it is is asked before anything else here
                        // runs, or after entries whose values running first
                        // or last cannot tell apart: a literal or a binding
                        // read, `{ path: "/", ...opt }`.
                        // A value that may be absent spreads nothing then,
                        // which is one more layout: what the literal writes.
                        if !conditional
                            && let Some(mut members) = self.a.layout_members(from.inner())
                        {
                            if from.is_opt() {
                                members.push(Ty::Undef);
                            }
                            let settled_before = o.properties[..at_prop].iter().all(|p| {
                                matches!(p, ObjectPropertyKind::ObjectProperty(p)
                                    if !p.computed && !p.method && p.kind == PropertyKind::Init
                                        && matches!(p.value.without_parentheses(),
                                            Expression::StringLiteral(_) | Expression::NumericLiteral(_)
                                            | Expression::BooleanLiteral(_) | Expression::NullLiteral(_)
                                            | Expression::Identifier(_)))
                            });
                            if !settled_before {
                                if self.graph.unit(self.file).program.source_type.is_javascript()
                                    && let Some(w) = named.as_ref()
                                    && self.compatible(&from, &Ty::Unknown)
                                {
                                    if self.scope != 0 {
                                        self.a.scoped_dynamic_spreads.insert((self.scope, sp.argument.node_id()));
                                    } else {
                                        self.a.dynamic_spreads.insert(sp.argument.node_id());
                                    }
                                    for declared in &w.fields {
                                        if !fields.iter().any(|g| g.name == declared.name) {
                                            fields.push(declared.clone());
                                        }
                                    }
                                    continue;
                                }
                                self.err(
                                    sp.span,
                                    format!(
                                        "spreading `{}` is built where it opens the literal, `{{ ...value, more }}`: \
                                         which member the value is decides the layout, and what is written \
                                         before it has already run by then",
                                        self.a.show(&from)
                                    ),
                                );
                            } else if union_spread.is_some() {
                                second_union_spread = true;
                            } else {
                                let before = fields.iter().map(|f| f.name.clone()).collect();
                                union_spread = Some(UnionSpread {
                                    members,
                                    span: sp.span,
                                    before,
                                    at: at_prop,
                                });
                            }
                            continue;
                        }
                        if from.refused() {
                            continue;
                        }
                        let Some(order) = self.a.enumerable_fields(from.inner()) else {
                            self.err(
                                sp.span,
                                format!("spreading `{}` needs an object with a declared layout", self.a.show(&from)),
                            );
                            continue;
                        };
                        // An optional layout (`T | undefined`) spreads conditionally:
                        // mark it as a conditional spread so the builder guards on
                        // nullishness and marks unoverwritten fields optional.
                        let conditional = if from.is_opt() {
                            if self.scope != 0 {
                                self.a.scoped_conditional_spreads.insert((self.scope, sp.argument.node_id()));
                            } else {
                                self.a.conditional_spreads.insert(sp.argument.node_id());
                            }
                            true
                        } else {
                            conditional
                        };
                        for mut f in order {
                            let existing = fields.iter().position(|g| g.name == f.name);
                            let existing_present = existing.is_some_and(|i| !fields[i].may_be_absent());
                            let overwritten_later = o.properties[at_prop + 1..].iter().any(|p| {
                                matches!(
                                    p,
                                    ObjectPropertyKind::ObjectProperty(pr)
                                        if pr.kind == PropertyKind::Init
                                            && self.key_name(&pr.key).as_deref() == Some(f.name.as_str())
                                )
                            });
                            if conditional && existing.is_none() && !overwritten_later {
                                f.optional = true;
                                f.ty = f.ty.opt_with(crate::ty::Nullish::UNDEF);
                            }
                            // A property the source may not have replaces
                            // nothing where it is absent, so over a value an
                            // earlier source put there for certain what the
                            // position holds is that value or this one and
                            // never the `undefined` of the absence:
                            // `{ ...defaults, ...overrides }` under a
                            // `Partial` of the same type is the type, which
                            // is `tsc`'s `getSpreadType`. The builder already
                            // copies such a property only where it is there.
                            if f.optional && existing_present {
                                f.optional = false;
                                f.ty = f.ty.without_undef();
                            }
                            // A property the position declares is held at
                            // the declared type, as a written one is: the
                            // source's own layout for it may be another, and
                            // asking the relation is what records that a
                            // slot of the declared one holds it.
                            if !overwritten_later
                                && let Some((_, declared)) = want.as_ref().and_then(|w| w.field(&f.name))
                            {
                                let declared = declared.ty.clone();
                                self.check_assign(sp.span, &f.ty, &declared);
                                f.ty = declared;
                            }
                            match existing {
                                Some(idx) if conditional => {
                                    let prev = fields[idx].ty.clone();
                                    if prev != f.ty {
                                        if self.compatible(&f.ty, &prev) {
                                            // Keep `prev`.
                                        } else if self.compatible(&prev, &f.ty) {
                                            fields[idx].ty = f.ty.clone();
                                        } else if let Some(joined) =
                                            self.join_types(vec![prev.clone(), f.ty.clone()])
                                            && !joined.refused()
                                            && self.compatible(&prev, &joined)
                                            && self.compatible(&f.ty, &joined)
                                        {
                                            fields[idx].ty = joined;
                                        } else {
                                            self.err(
                                                sp.span,
                                                format!(
                                                    "`{}` is `{}` before this spread and `{}` in it, and a spread \
                                                     that may not happen leaves either",
                                                    f.name,
                                                    self.a.show(&prev),
                                                    self.a.show(&f.ty)
                                                ),
                                            );
                                        }
                                    }
                                }
                                Some(idx) => {
                                    fields[idx].ty = f.ty.clone();
                                    fields[idx].optional &= f.optional;
                                }
                                None => fields.push(f),
                            }
                        }
                        continue;
                    };
                    let Some(name) = self.key_name(&pr.key) else {
                        self.err(
                            pr.span,
                            "a computed key is a name only where its type is one literal; \
                             this one has no name until the program runs, so there is no \
                             slot for it to be at",
                        );
                        continue;
                    };
                    // `{ __proto__: v }` written out sets the prototype and is
                    // not a key at all: node answers `[]` to `Object.keys` for
                    // it and `{}` to `JSON.stringify`. Every other spelling of
                    // the name is an ordinary own property, which is what this
                    // builds, so only the written-out one is refused:
                    // `{ __proto__ }`, `{ __proto__() {} }` and a computed key
                    // all agree with node already. `src/loader.rs` refuses the
                    // same key in imported JSON, where it means the opposite.
                    if name == "__proto__" && !pr.shorthand && !pr.method {
                        self.err(
                            pr.span,
                            "`__proto__:` in an object literal sets the prototype, which no \
                             fixed layout has; `{ __proto__ }` and `{ __proto__() {} }` are \
                             the spellings that mean an own property",
                        );
                        continue;
                    }
                    // The names a layout keeps an accessor's halves under
                    // begin with U+0000, so no property may.
                    if name.starts_with('\0') {
                        self.err(pr.span, "a property name beginning with U+0000 is reserved here for the functions behind an accessor");
                        continue;
                    }
                    written_out.push(name.clone());
                    let fhint = want
                        .as_ref()
                        .and_then(|w| w.field(&name))
                        .map(|(_, f)| f.ty.clone())
                        .or_else(|| match hint.map(Ty::inner) {
                            Some(Ty::Gen(y, r, s)) if name == super::ITERATOR => {
                                Some(Ty::Fn(Arc::new(crate::ty::FnTy::new(
                                    Vec::new(),
                                    Ty::Gen(Arc::clone(y), Arc::clone(r), Arc::clone(s)),
                                ))))
                            }
                            Some(Ty::Gen(y, r, s)) if name == "next" => {
                                let ret = if matches!(r.inner(), Ty::Void) {
                                    Ty::Undef
                                } else {
                                    (**r).clone()
                                };
                                let step = self.native_step_type(y, ret);
                                let params = match literal_method(pr) {
                                    Some(f) if f.params.items.is_empty() && f.params.rest.is_none() => {
                                        Vec::new()
                                    }
                                    _ => vec![(**s).clone().opt()],
                                };
                                Some(Ty::Fn(Arc::new(crate::ty::FnTy::with_rest(params, step, 0, false))))
                            }
                            _ => None,
                        });
                    // A method takes the object it is called on as `this`,
                    // which is the layout this literal is about to be, so
                    // its body waits until the other properties have said
                    // what that is. What goes in its place for now is the
                    // signature its annotations declare.
                    // `get x() {}` and `set x(v) {}`: a property whose read
                    // and write run a function with the object as `this`.
                    // What the property holds is what the getter answers and
                    // the setter takes, and like a method its body waits for
                    // the layout the literal is about to be.
                    if matches!(pr.kind, PropertyKind::Get | PropertyKind::Set)
                        && let Expression::FunctionExpression(f) = &pr.value
                    {
                        let declared = fhint.clone().or_else(|| match pr.kind {
                            PropertyKind::Get => f.return_type.as_ref().map(|a| self.resolve(&a.type_annotation)),
                            _ => self.param_types(&f.params).into_iter().next(),
                        });
                        accessors.push((name.clone(), pr.kind, &**f));
                        match (fields.iter_mut().find(|g| g.name == name), declared) {
                            (Some(g), Some(ty)) if untyped.contains(&name) => {
                                g.ty = ty;
                                untyped.retain(|n| *n != name);
                            }
                            (Some(_), _) => {}
                            (None, ty) => {
                                if ty.is_none() {
                                    untyped.push(name.clone());
                                }
                                fields.push(Field { optional: false, name, ty: ty.unwrap_or(Ty::Unknown), repr: Repr::Int });
                            }
                        }
                        continue;
                    }
                    if let Some(f) = literal_method(pr) {
                        let sig = self.provisional_method(f, fhint.as_ref());
                        pending_methods.push((name.clone(), f, fhint.clone()));
                        match fields.iter_mut().find(|g| g.name == name) {
                            Some(g) => {
                                g.ty = sig;
                                g.optional = false;
                            }
                            None => fields.push(Field { optional: false, name, ty: sig, repr: Repr::Int }),
                        }
                        continue;
                    }
                    // `const state = { errors: [] }` puts the container one
                    // level below the binding, and `state.errors.push(...)` is
                    // where it says what it holds.
                    let outer = std::mem::replace(
                        &mut self.bound_to,
                        bound.as_ref().map(|s| (*s, Some(name.clone()))),
                    );
                    let got = self.tc_expr(&pr.value, fhint.as_ref().or(want_index.as_ref()));
                    self.bound_to = outer;
                    let ty = match fhint {
                        Some(w) => {
                            if !self.readonly_array_view(&pr.value, &got, &w) {
                                self.check_assign(pr.value.span(), &got, &w);
                            }
                            w
                        }
                        None => {
                            if let Some(idx_v) = &want_index
                                && !self.readonly_array_view(&pr.value, &got, idx_v)
                            {
                                self.check_assign(pr.value.span(), &got, idx_v);
                            }
                            if self.graph.unit(self.file).program.source_type.is_javascript()
                                && matches!(got, Ty::Null | Ty::Undef)
                            {
                                Ty::Any
                            } else {
                                got
                            }
                        }
                    };
                    // A name already there is *replaced* rather than added
                    // again, which is what the standard says and what the
                    // spread arm above already did: `{ ...o, b: 9 }` where `o`
                    // has a `b` is one property, at the position the first
                    // occurrence had and with the last value. Pushing gave the
                    // layout two of them, so `Object.keys` answered `a,b,b`
                    // and `JSON.stringify` wrote the key twice.
                    match fields.iter_mut().find(|g| g.name == name) {
                        Some(g) => {
                            g.ty = ty;
                            g.optional = false;
                        }
                        None => fields.push(Field { optional: false, name, ty, repr: Repr::Int }),
                    }
                }
                if let Some(us) = union_spread {
                    if second_union_spread || !pending_methods.is_empty() || !accessors.is_empty() {
                        self.err(
                            us.span,
                            "a union spread into a literal that also has a second union spread, a method or an \
                             accessor is not built: each member of the union makes the literal a layout \
                             of its own",
                        );
                        return Ty::Error;
                    }
                    return self.union_spread_literal(o, us.members, fields, &us.before, us.at, &spread_types, us.span);
                }
                // The methods, each typed with `this` as the layout the
                // literal takes: the hint's where there is one, else its
                // own. Its own is not known until the methods have answered
                // what they return, so without a hint they are typed once
                // quietly against the provisional layout to learn that, and
                // then against the layout so learnt, which is the one the
                // value is built at.
                if !pending_methods.is_empty() {
                    let this_ty = match want_shape {
                        Some(i) => Ty::Iface(i),
                        None => {
                            let quiet = std::mem::replace(&mut self.quiet, true);
                            let provisional = Ty::Iface(self.intern_shape(fields.clone()));
                            for (name, f, fhint) in &pending_methods {
                                let ty = self.literal_method_ty(f, fhint.as_ref(), &provisional);
                                if let Some(g) = fields.iter_mut().find(|g| g.name == *name) {
                                    g.ty = ty;
                                }
                            }
                            self.quiet = quiet;
                            Ty::Iface(self.intern_shape(fields.clone()))
                        }
                    };
                    for (name, f, fhint) in &pending_methods {
                        let ty = self.literal_method_ty(f, fhint.as_ref(), &this_ty);
                        let ty = match fhint {
                            Some(w) => {
                                self.check_assign(f.span, &ty, w);
                                w.clone()
                            }
                            None => ty,
                        };
                        if let Some(g) = fields.iter_mut().find(|g| g.name == *name) {
                            g.ty = ty;
                        }
                    }
                }
                // A getter nothing declared a type for answers what its body
                // returns, read once quietly against the layout so far.
                if !untyped.is_empty() {
                    let quiet = std::mem::replace(&mut self.quiet, true);
                    let provisional = Ty::Iface(self.intern_shape(fields.clone()));
                    for (name, kind, f) in &accessors {
                        if *kind != PropertyKind::Get || !untyped.contains(name) { continue; }
                        let Ty::Fn(sig) = self.literal_method_ty(f, None, &provisional) else { continue };
                        if let Some(g) = fields.iter_mut().find(|g| g.name == *name) {
                            g.ty = sig.ret.clone();
                        }
                    }
                    self.quiet = quiet;
                }
                let visible = fields.clone();
                let written: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
                self.note_literal_keys(o.node_id(), written.clone());
                let variants = self.spread_variants(o, &spread_types);
                // Under a union hint the answer is the member layout, not the
                // union: assignability takes it the rest of the way, and the
                // narrower type is what a `const` should keep.
                let target = want_shape.map(Ty::Shape);
                // What a spread brings beyond the position's layout is not an
                // excess property to `tsc`, which checks only the ones written
                // out: `open({ ...options, log })` where `options` has more.
                // The literal is then its own layout, and the assignment to
                // the position is the structural one any wider value gets.
                let spread_beyond = want.as_ref().is_some_and(|w| {
                    let beyond: Vec<&Field> = fields.iter().filter(|g| w.field(&g.name).is_none()).collect();
                    !beyond.is_empty() && beyond.iter().all(|g| !written_out.contains(&g.name))
                });
                let literal = 'literal: {
                if spread_beyond {
                    let idx = if let Some(w) = &want
                        && !w.fields.is_empty()
                        && w.fields.iter().all(|wf| {
                            fields.iter().any(|gf| {
                                gf.name == wf.name
                                    && self.same_slot_ty(&gf.ty, &wf.ty)
                                    && self.compatible(&gf.ty, &wf.ty)
                            })
                        })
                    {
                        let mut ordered_fields: Vec<Field> = Vec::with_capacity(fields.len());
                        for wf in &w.fields {
                            if let Some(gf) = fields.iter().find(|gf| gf.name == wf.name) {
                                ordered_fields.push(gf.clone());
                            }
                        }
                        let mut extra: Vec<Field> = fields
                            .into_iter()
                            .filter(|gf| w.field(&gf.name).is_none())
                            .collect();
                        super::decl::sort_layout(&mut extra);
                        ordered_fields.extend(extra);
                        let idx = self.intern_layout(
                            ordered_fields,
                            super::decl::LayoutOptions {
                                ordered: true,
                                spelled: true,
                                ..Default::default()
                            },
                        );
                        self.note_key_order(idx, written);
                        idx
                    } else {
                        self.intern_shape(fields)
                    };
                    self.note_spread_variants(o.node_id(), idx, &variants);
                    break 'literal Ty::Shape(idx);
                }
                if let (Some(w), Some(i)) = (&want, target.as_ref().or(hint.map(|h| h.inner()))) {
                    // Missing optional fields default to null, so the literal
                    // still has the declared layout. An `unknown` admits
                    // `undefined` already, so `cause?: unknown` and `cause:
                    // unknown` are one field here and its absence is the
                    // null pointer either way.
                    //
                    // A property whose type names one value is there in a
                    // literal asserted at the layout, `{} as Builtin`: the
                    // assertion claims it and the type says what it holds.
                    //
                    // Any other property an asserted literal leaves out is
                    // claimed and not there: `{} as Record<K, V>`, filled a
                    // key at a time below. The layout then holds it as it
                    // holds one that may be left out, a slot and a mark that
                    // says whether it was written, so what lists the value's
                    // properties lists the ones it has in the order they
                    // were given. Reading one stays what the type says.
                    let mut ok = true;
                    let asserted = self.asserted_literal == Some(o.node_id());
                    for f in &w.fields {
                        let named = asserted && crate::ty::single_valued(&f.ty);
                        let missing = !fields.iter().any(|g| g.name == f.name)
                            && !f.may_be_absent()
                            && !named;
                        if !missing {
                            continue;
                        }
                        if let (true, Ty::Shape(idx)) = (asserted, i)
                            && let Some(at) = self.a.shapes[*idx as usize].fields.iter().position(|g| g.name == f.name)
                        {
                            self.a.shapes[*idx as usize].fields[at].optional = true;
                            continue;
                        }
                        // In JS units, `out || (out = {}); out.width = ...; out.height = ...;`
                        // initializes an empty object literal at the parameter/binding's layout
                        // and populates its required fields immediately after.
                        if self.graph.unit(self.file).program.source_type.is_javascript()
                            && o.properties.is_empty()
                            && let Some(sym) = bound
                            && self.sem().nodes().iter().any(|n| {
                                let oxc_ast::AstKind::AssignmentExpression(a) = n.kind() else {
                                    return false;
                                };
                                matches!(
                                    &a.left,
                                    AssignmentTarget::StaticMemberExpression(m)
                                        if m.property.name.as_str() == f.name
                                            && matches!(m.object.without_parentheses(), Expression::Identifier(id) if self.sym_of(id) == Some(sym))
                                )
                            })
                        {
                            continue;
                        }
                        self.err(o.span, format!("missing property `{}`", f.name));
                        ok = false;
                    }
                    let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
                    let is_iface = match i {
                        Ty::Iface(si) => Some(*si),
                        Ty::Shape(si)
                            if self.a.shapes[*si as usize].iface
                                || self.a.shapes[*si as usize].name.is_some() =>
                        {
                            Some(*si)
                        }
                        _ => None,
                    };
                    for g in &fields {
                        if w.field(&g.name).is_none() {
                            if let Some(idx_v) = &want_index {
                                if !written_out.contains(&g.name)
                                    || pending_methods.iter().any(|(n, _, _)| n == &g.name)
                                    || accessors.iter().any(|(n, _, _)| n == &g.name)
                                {
                                    self.check_assign(o.span, &g.ty, idx_v);
                                }
                            } else if self.asserted_literal != Some(o.node_id()) && !(is_js && is_iface.is_some()) {
                                // `tsc`'s own words, TS2353, the type named
                                // as it prints one.
                                let named = self.a.show(i);
                                self.err(o.span, format!(
                                    "Object literal may only specify known properties, and '{}' does not exist in type '{named}'",
                                    g.name
                                ));
                            } else if let Some(si) = is_iface {
                                self.viewed.borrow_mut().insert(si);
                            }
                            ok = false;
                        }
                    }
                    if ok {
                        if let Ty::Shape(idx) = i {
                            self.note_key_order(*idx, written.clone());
                            self.note_spread_variants(o.node_id(), *idx, &variants);
                        }
                        // A branded layout is not one a literal can take: the
                        // brand is a construct signature, and a literal
                        // provides none, which is what `tsc` says of it. What
                        // the literal is instead is the same layout without
                        // the mark, in the same order, so `{ ... } as T` is
                        // the rebranding `tsc` takes and the assignment is
                        // the refusal it makes.
                        if !w.brands.is_empty() {
                            let (fields, iface) = (w.fields.clone(), w.iface);
                            let unbranded = self.intern_ordered(fields, iface, Vec::new());
                            self.note_key_order(unbranded, written);
                            self.note_spread_variants(o.node_id(), unbranded, &variants);
                            break 'literal Ty::Shape(unbranded);
                        }
                        break 'literal i.clone();
                    }
                }
                let idx = self.intern_shape(fields);
                self.note_spread_variants(o.node_id(), idx, &variants);
                Ty::Shape(idx)
                };
                if accessors.is_empty() {
                    return literal;
                }
                self.accessor_literal(o, literal, visible, &accessors)
            }
            Expression::ImportExpression(i) => match self.imported_module(i) {
                Some(dep) => Ty::Promise(Arc::new(Ty::Module(dep))),
                None => {
                    self.err(i.span, "this `import()` names a module that is not one a namespace can be held for");
                    Ty::Error
                }
            },
            Expression::TSInstantiationExpression(inst) => {
                let explicit: Vec<Ty> = inst
                    .type_arguments
                    .params
                    .iter()
                    .map(|p| self.resolve(p))
                    .collect();
                let generic_target = match inst.expression.without_parentheses() {
                    Expression::Identifier(id) => self.sym_of(id).and_then(|s| {
                        if self.var_ty_of(s).is_none() && self.fn_sig(id.name.as_str()).is_none() {
                            self.generic_fns[self.file as usize].get(id.name.as_str()).cloned()
                        } else {
                            None
                        }
                    }),
                    Expression::StaticMemberExpression(member) => {
                        let prop = member.property.name.as_str();
                        let target_file = match self.module_of(&member.object) {
                            Some(Dep::File(f)) => Some(f),
                            Some(Dep::Builtin(m)) => self.overlay_member(m, prop),
                            _ => None,
                        };
                        target_file.and_then(|file| {
                            self.reached(file, prop, member.span);
                            self.exports[file as usize]
                                .get(prop)
                                .and_then(|e| e.generic_fn.clone())
                        })
                    }
                    _ => None,
                };
                if let Some(g) = generic_target {
                    let save = self.file;
                    self.file = g.file;
                    let mut seed: HashMap<String, Ty> =
                        g.params.iter().map(|p| (p.name.clone(), Ty::Unknown)).collect();
                    for (p, arg) in g.params.iter().zip(&explicit) {
                        seed.insert(p.name.clone(), arg.clone());
                    }
                    let quiet = std::mem::replace(&mut self.quiet, true);
                    let mut once = self.bind_own_params(&g.params, seed, true);
                    for (p, arg) in g.params.iter().zip(&explicit) {
                        once.insert(p.name.clone(), arg.clone());
                    }
                    let mut args = self.bind_own_params(&g.params, once, false);
                    for (p, arg) in g.params.iter().zip(&explicit) {
                        args.insert(p.name.clone(), arg.clone());
                    }
                    self.quiet = quiet;
                    self.file = save;
                    if let Some(key) = self.instantiate_fn(&g, args, &[])
                        && let Some(sig) = self.a.fns.get(&key).cloned()
                    {
                        self.a.fn_value.insert((self.scope, inst.node_id()), key.clone());
                        self.a
                            .fn_value
                            .insert((self.scope, inst.expression.without_parentheses().node_id()), key);
                        return Ty::Fn(Arc::new(sig.as_value()));
                    }
                }
                self.tc_expr(&inst.expression, hint)
            }
            Expression::ImportMeta(_) => {
                let shape = self.intern_shape(vec![
                    Field { optional: false, name: "url".into(), ty: Ty::Str, repr: Repr::F64 },
                    Field { optional: false, name: "dirname".into(), ty: Ty::Str, repr: Repr::F64 },
                    Field { optional: false, name: "filename".into(), ty: Ty::Str, repr: Repr::F64 },
                ]);
                Ty::Shape(shape)
            }
            other => {
                let what = match other {
                    Expression::ClassExpression(_) => Some(
                        "a class expression needs a name to hang a layout on; assign it to a `const` or declare the class",
                    ),
                    // `new.target` is the class as a value, and a class is not
                    // a value here: it is a layout and a set of functions, with
                    // nothing at run time to name it by.
                    Expression::NewTarget(_) => {
                        Some("`new.target` is the class as a value, and a class is not a value here")
                    }
                    Expression::RegExpLiteral(_) => None,
                    Expression::YieldExpression(_) => None,
                    _ => None,
                };
                match what {
                    Some(msg) => self.err(other.span(), msg),
                    None => {
                        self.err(other.span(), "this expression is outside the supported subset")
                    }
                }
                Ty::Error
            }
        }
    }

    /// Check whether an object literal `o` cast through `unknown`/`any` to
    /// `Ty::Shape(shape)` already populates `shape`'s fields (allowing `null`
    /// or `undefined` placeholders for pointer-typed fields). When true, sets
    /// `o`'s type directly to `want` so MIR builds `shape` directly without
    /// routing through a witness wrapper.
    fn try_init_shape_through_unknown(&mut self, o: &'a ObjectExpression<'a>, shape: u32, want: &Ty) -> bool {
        let Some(sh) = self.a.shapes.get(shape as usize).cloned() else { return false };
        if sh.iface {
            return false;
        }
        let mut seen = HashSet::default();
        for prop in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = prop else { return false };
            if p.computed || p.kind != PropertyKind::Init {
                return false;
            }
            let Some(name) = prop_name(&p.key) else { return false };
            let Some((_, field)) = sh.field(&name) else { return false };
            let Some(vt) = self.ty_at_opt(p.value.node_id()) else { return false };
            if !self.compatible(&vt, &field.ty)
                && !(matches!(vt, Ty::Null | Ty::Undef) && field.ty.is_ptr())
            {
                return false;
            }
            seen.insert(name);
        }
        for field in &sh.fields {
            if !field.optional && !seen.contains(&field.name) {
                return false;
            }
        }
        self.set_ty(o.node_id(), want.clone());
        true
    }

    /// A literal that opens by spreading a union of layouts: for each member,
    /// the layout that member's properties make under what the literal
    /// writes after them, and the union of those as its type. Recorded under
    /// the literal for the builder, which switches on the member the value
    /// holds the way a rest over a union does.
    fn union_spread_literal(
        &mut self,
        o: &'a ObjectExpression<'a>,
        members: Vec<Ty>,
        written: Vec<Field>,
        before: &[String],
        at_spread: usize,
        spread_types: &[(usize, Ty)],
        at: Span,
    ) -> Ty {
        let span = at;
        let mut rewritten: Vec<String> = o
            .properties
            .iter()
            .skip(at_spread + 1)
            .filter_map(|p| match p {
                ObjectPropertyKind::ObjectProperty(p) => prop_name(&p.key),
                _ => None,
            })
            .collect();
        for (idx, st) in spread_types {
            if *idx > at_spread {
                for f in self.a.enumerable_fields(st.inner()).unwrap_or_default() {
                    rewritten.push(f.name);
                }
            }
        }
        let mut made: Vec<(Ty, Ty, Vec<String>)> = Vec::with_capacity(members.len());
        let mut parts = UnionParts::default();
        for member in members {
            let fields = if member == Ty::Undef { Some(Vec::new()) } else { self.a.enumerable_fields(&member) };
            let Some(mut fields) = fields else {
                self.err(at, format!("spreading `{}` needs an object with a declared layout", self.a.show(&member)));
                return Ty::Error;
            };
            // Written after the spread, so each replaces what the member put
            // there, at the position the member gave it. One written before
            // it comes first, and is the member's where the member has it:
            // a property the member may leave out holds either.
            let leads = |f: &&Field| before.contains(&f.name) && !rewritten.contains(&f.name);
            let after: Vec<&Field> = written.iter().filter(|f| !leads(f)).collect();
            let mut leading: Vec<Field> = Vec::new();
            for f in written.iter().filter(leads) {
                let Some(at) = fields.iter().position(|g| g.name == f.name) else {
                    leading.push(f.clone());
                    continue;
                };
                let mut g = fields.remove(at);
                if g.optional {
                    let mut parts = UnionParts::default();
                    self.collect_member(f.ty.clone(), &mut parts);
                    let gty = if !f.may_be_absent() {
                        g.ty.clone().without_undef()
                    } else {
                        g.ty.clone()
                    };
                    self.collect_member(gty, &mut parts);
                    g.ty = self.assemble_union(span, parts);
                    g.optional = false;
                }
                leading.push(g);
            }
            leading.extend(fields);
            let mut fields = leading;
            for f in after {
                match fields.iter_mut().find(|g| g.name == f.name) {
                    Some(g) if f.optional => {
                        let mut u = UnionParts::default();
                        self.collect_member(g.ty.clone(), &mut u);
                        let fty = if !g.may_be_absent() {
                            f.ty.clone().without_undef()
                        } else {
                            f.ty.clone()
                        };
                        self.collect_member(fty, &mut u);
                        g.ty = self.assemble_union(span, u);
                        if !g.may_be_absent() {
                            g.optional = false;
                        }
                    }
                    Some(g) => {
                        g.ty = f.ty.clone();
                        g.optional = false;
                    }
                    None => fields.push(f.clone()),
                }
            }
            let keys: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
            let layout = self.intern_shape(fields);
            let keys = self.note_member_keys(layout, keys);
            self.collect_member(Ty::Shape(layout), &mut parts);
            made.push((member, Ty::Shape(layout), keys));
        }
        self.a.spread_members.insert(o.node_id(), made);
        self.assemble_union(o.span, parts)
    }

    /// What a spread hands over, and whether it may hand over nothing: a
    /// falsy or nullish value spreads nothing, so `a && { x }` and a value
    /// that may be absent each hand over their layout's properties as ones
    /// the literal may not have.
    fn spread_source(&mut self, arg: &'a Expression<'a>, want: Option<&crate::infer::Shape>) -> (Ty, bool) {
        if let Expression::LogicalExpression(l) = arg.without_parentheses()
            && l.operator == LogicalOperator::And
        {
            self.tc_expr(&l.left, None);
            let hint = self.spread_hint(&l.right, want);
            let b = self.tc_expr(&l.right, hint.as_ref());
            return (b, true);
        }
        let hint = self.spread_hint(arg, want);
        let t = self.tc_expr(arg, hint.as_ref());
        if t.is_opt() && self.a.enumerable_fields(t.inner()).is_some() {
            // In JS units, `{ ...this._fillStyle }` may spread a nullable field
            // whose `!` assertion was erased; if the target layout requires its
            // fields, assert presence at runtime rather than marking every field optional.
            if self.graph.unit(self.file).program.source_type.is_javascript()
                && want.is_some_and(|w| w.fields.iter().any(|f| !f.may_be_absent()))
            {
                self.a.implied_present.insert(arg.node_id());
                return (t.inner().clone(), false);
            }
            return (t.inner().clone(), true);
        }
        (t, false)
    }

    /// What a literal spread into another is typed against: the part of the
    /// outer literal's position that it writes.
    ///
    /// `tsc` types a spread's operand by the position the whole literal is
    /// in, so `...(off && { offRegistry: true })` into a layout declaring
    /// `offRegistry?: true` writes `true` and not a `boolean`. The inner
    /// literal names only some of the position's properties, so it is asked
    /// for those and nothing else: held to the whole position it would be
    /// missing every property it left to the literal around it.
    fn spread_hint(&mut self, arg: &'a Expression<'a>, want: Option<&crate::infer::Shape>) -> Option<Ty> {
        let want = want?;
        let Expression::ObjectExpression(inner) = arg.without_parentheses() else { return None };
        let mut fields: Vec<Field> = Vec::new();
        for prop in &inner.properties {
            let ObjectPropertyKind::ObjectProperty(pr) = prop else { return None };
            let name = prop_name(&pr.key)?;
            let declared = want.fields.iter().find(|f| f.name == name)?;
            if !fields.iter().any(|f| f.name == name) {
                fields.push(declared.clone());
            }
        }
        if fields.is_empty() {
            return None;
        }
        Some(Ty::Shape(self.intern_shape(fields)))
    }

    /// Temporarily bind `sym` to a narrowed type while evaluating one arm of a
    /// conditional expression or `if` statement, restoring its previous binding afterwards.
    pub(super) fn with_var_ty<R>(
        &mut self,
        narrow: Option<(SymbolId, &Ty, &Ty)>,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        if let Some((sym, _, narrowed)) = narrow {
            self.set_var_ty(sym, narrowed.clone());
        }
        let out = f(self);
        if let Some((sym, orig, _)) = narrow {
            self.set_var_ty(sym, orig.clone());
        }
        out
    }

    /// Extract `(call_span, pred, sym, orig_ty, negated)` from a type-predicate
    /// test `pred(x)` or `!pred(x)` targeting an unmutated variable binding.
    fn predicate_call_target(
        &self,
        test: &'a Expression<'a>,
    ) -> Option<(Span, Predicate, SymbolId, Ty, bool)> {
        let mut expr = test.without_parentheses();
        let mut negated = false;
        while let Expression::UnaryExpression(u) = expr
            && u.operator == UnaryOperator::LogicalNot
        {
            negated = !negated;
            expr = u.argument.without_parentheses();
        }
        let Expression::CallExpression(call) = expr else {
            return None;
        };
        let pred = self.call_predicates.get(&(self.scope, call.node_id())).cloned()?;
        if pred.asserts
            || pred.bare
            || pred.on_this
            || matches!(pred.ty.inner(), Ty::Any | Ty::Unknown | Ty::Error | Ty::Never)
        {
            return None;
        }
        let arg = call.arguments.get(pred.param).and_then(|a| a.as_expression())?;
        let Expression::Identifier(id) = arg.without_parentheses() else {
            return None;
        };
        let sym = self.sym_of(id)?;
        if !self.symbol_unmutated(sym) {
            return None;
        }
        let orig_ty = self.var_ty_of(sym)?.clone();
        Some((call.span, pred, sym, orig_ty, negated))
    }

    /// Narrow an unmutated non-union binding to `pred.ty` on the arm where a
    /// type-predicate call `pred(x)` holds.
    pub(super) fn positive_predicate_narrowing(
        &mut self,
        test: &'a Expression<'a>,
    ) -> Option<(SymbolId, Ty, Ty, bool)> {
        let (_, pred, sym, orig_ty, negated) = self.predicate_call_target(test)?;
        if !matches!(&pred.ty, Ty::Iface(_) | Ty::Shape(_) | Ty::Class(_))
            || !matches!(orig_ty.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Unknown)
            || self.compatible(&orig_ty, &pred.ty)
        {
            return None;
        }
        self.type_relation().asserted(&orig_ty, &pred.ty)?;
        // Only narrow a `Ty::Shape` when `asserted` promoted it to a view so
        // `build/expr.rs` lowers the narrowed read through forgiving `Recast`.
        if let Ty::Shape(s) = orig_ty.inner()
            && !self.a.viewed.contains(s)
            && !self.viewed.borrow().contains(s)
        {
            return None;
        }
        self.a.predicate_narrowed.insert(sym);
        Some((sym, orig_ty, pred.ty, !negated))
    }

    /// When a conditional test is `pred(x)` or `!pred(x)` for a type-predicate
    /// call on an unmutated union binding, subtract members compatible with
    /// `pred.ty` on the arm where the predicate is false.
    fn negated_predicate_narrowing(
        &mut self,
        test: &'a Expression<'a>,
    ) -> Option<(SymbolId, Ty, Ty, bool)> {
        let (call_span, pred, sym, orig_ty, negated) = self.predicate_call_target(test)?;
        let Ty::Sum(u) = orig_ty.inner() else {
            return None;
        };
        let members = self.a.sums.get(*u as usize)?.members.clone();
        let kept: Vec<Ty> = members
            .iter()
            .filter(|m| {
                matches!(m.inner(), Ty::Any | Ty::Unknown | Ty::Error | Ty::Never)
                    || !self.compatible(m, &pred.ty)
            })
            .cloned()
            .collect();
        if kept.is_empty() || kept.len() == members.len() {
            return None;
        }
        let mut parts = UnionParts::default();
        for m in kept {
            self.collect_member(m, &mut parts);
        }
        let inner = self.assemble_union(call_span, parts);
        let narrowed = match orig_ty.nullish() {
            Some(n) => inner.opt_with(n),
            None => inner,
        };
        Some((sym, orig_ty, narrowed, negated))
    }

    fn array_elem_cast_widened(&self, object: &Expression<'a>) -> Option<Vec<Ty>> {
        match object.without_parentheses() {
            Expression::StaticMemberExpression(member) => {
                let Ty::Class(cname) = self.ty_at_opt(member.object.node_id())?.inner().clone() else {
                    return None;
                };
                self.class_elem_widened(&cname, member.property.name.as_str()).map(<[Ty]>::to_vec)
            }
            Expression::Identifier(id) => {
                let sym = self.sym_of(id)?;
                self.local_elem_widened(sym).map(<[Ty]>::to_vec)
            }
            _ => None,
        }
    }

    /// Whether a spread of this hands over properties nothing here knows
    /// the names of: an `unknown`, a record, and an `object`, which is a
    /// record, an array or a box of some layout. Where the position names a
    /// layout each of its properties is asked of such a value as the
    /// program runs, and what else the value has goes with them.
    fn spreads_whatever(&self, from: &Ty) -> bool {
        match from.inner() {
            Ty::Any | Ty::Unknown | Ty::Dict(_) => true,
            sum @ Ty::Sum(_) => self.a.tagged_members(sum).is_some_and(|members| {
                crate::api::object::open_object(&members)
                    || members == crate::ty::non_nullish_members()
            }),
            _ => false,
        }
    }

    /// Two object literals as the arms of a conditional, each writing
    /// properties the other leaves out: one layout with every property
    /// either writes, a property only one writes being one the other may
    /// leave out. `c ? { b } : {}` is `{ b?: number }`, which is what a
    /// spread of it hands over, and each arm is built at that layout with
    /// what it did not write absent.
    ///
    /// Arms writing one property with types that differ are the union of the
    /// two layouts, that being a discriminant as often as not,
    /// `ok ? { ok: true, value } : { ok: false, error }`, and the union what
    /// lets a test of it narrow. `None` where the arms are not two literals or
    /// are already one layout.
    fn joined_literal_arms(&mut self, c: &'a ConditionalExpression<'a>, a: &Ty) -> Option<Ty> {
        let (Expression::ObjectExpression(_), Expression::ObjectExpression(_)) =
            (c.consequent.without_parentheses(), c.alternate.without_parentheses())
        else {
            return None;
        };
        let Ty::Shape(ai) = a.inner() else { return None };
        let quiet = std::mem::replace(&mut self.quiet, true);
        let b = self.tc_expr(&c.alternate, None);
        self.quiet = quiet;
        let Ty::Shape(bi) = b.inner() else { return None };
        let (left, right) = (self.a.shapes[*ai as usize].clone(), self.a.shapes[*bi as usize].clone());
        if left.iface || right.iface || ai == bi {
            return None;
        }
        let mut fields: Vec<Field> = Vec::new();
        for f in left.fields.iter().chain(&right.fields) {
            if fields.iter().any(|g| g.name == f.name) {
                continue;
            }
            let (l, r) = (left.field(&f.name).map(|(_, g)| g.ty.clone()), right.field(&f.name).map(|(_, g)| g.ty.clone()));
            let field = match (l, r) {
                (Some(l), Some(r)) if l == r => Field { optional: false, name: f.name.clone(), ty: l, repr: Repr::F64 },
                // Each arm is its own layout then, and the answer is the two:
                // typing the second against the first refused the value the
                // program wrote for being the other arm's type.
                (Some(_), Some(_)) => {
                    let b = self.tc_expr(&c.alternate, None);
                    return Some(self.either(c.span, a, &b));
                }
                (Some(t), None) | (None, Some(t)) => Field { optional: true, name: f.name.clone(), ty: t.opt(), repr: Repr::F64 },
                (None, None) => unreachable!("the name came from one of the two"),
            };
            fields.push(field);
        }
        let joined = Ty::Shape(self.intern_shape(fields));
        let got = self.tc_expr(&c.consequent, Some(&joined));
        self.check(c.consequent.span(), &got, &joined);
        let got = self.tc_expr(&c.alternate, Some(&joined));
        self.check(c.alternate.span(), &got, &joined);
        Some(joined)
    }

    /// A literal with accessors, which is two layouts: the one a program
    /// sees, where each accessor is the property it reads as, and the one
    /// the value is built at, where it is the functions behind that
    /// property. The first is a view from here on and the second what
    /// stands behind it, so a read of the property is the view's entry and
    /// the entry is a call.
    fn accessor_literal(
        &mut self,
        o: &'a ObjectExpression<'a>,
        literal: Ty,
        visible: Vec<Field>,
        accessors: &[(String, PropertyKind, &'a Function<'a>)],
    ) -> Ty {
        let (Ty::Shape(view) | Ty::Iface(view)) = literal.inner().clone() else { return literal };
        let this_ty = Ty::Iface(view);
        // In the order the literal wrote them, an accessor standing where
        // its property does: that order is what enumerating the value walks.
        let mut held: Vec<Field> = Vec::with_capacity(visible.len() + accessors.len());
        for field in visible {
            if !accessors.iter().any(|(name, ..)| *name == field.name) {
                held.push(field);
                continue;
            }
            let Some(declared) = self.a.shapes[view as usize].field(&field.name).map(|(_, f)| f.ty.clone()) else {
                continue;
            };
            for (name, kind, f) in accessors.iter().filter(|(name, ..)| *name == field.name) {
                let getter = *kind == PropertyKind::Get;
                let hint = if getter {
                    crate::ty::FnTy::new(Vec::new(), declared.clone())
                } else {
                    let taken = match self.param_types(&f.params).into_iter().next() {
                        Some(written) if f.params.items.first().is_some_and(|p| p.type_annotation.is_some()) => written,
                        _ => declared.clone(),
                    };
                    crate::ty::FnTy::new(vec![taken], Ty::Void)
                };
                let ty = self.literal_method_ty(f, Some(&Ty::Fn(Arc::new(hint))), &this_ty);
                if let (true, Ty::Fn(sig)) = (getter, &ty) {
                    self.check_assign(f.span, &sig.ret, &declared);
                }
                held.push(Field { optional: false, name: crate::infer::accessor_field(getter, name), ty, repr: Repr::Int });
            }
        }
        let behind = self.intern_shape(held);
        self.viewed.borrow_mut().insert(view);
        self.check_assign(o.span, &Ty::Shape(behind), &Ty::Shape(view));
        if self.scope == 0 {
            self.a.accessor_layouts.insert(o.node_id(), behind);
        } else {
            self.a.scoped_accessor_layouts.insert((self.scope, o.node_id()), behind);
        }
        literal
    }

    /// The `this` a `function(this: T)` declares, resolved.
    ///
    /// `this: void` and `this: unknown` say the body reads none, which is
    /// the idiom a `function` written for `call` and `apply` uses, so they
    /// declare no receiver and the entry stays an ordinary closure.
    pub(super) fn declared_this(&mut self, f: &'a Function<'a>) -> Option<Ty> {
        // A constructor function's `this` is the object `new` made of it,
        // whatever its parameter said: `this: any` is how one is written.
        if let Some(class) = self.a.ctor_this.get(&f.node_id()) {
            return Some(Ty::Class(class.clone()));
        }
        self.declared_receiver(f.this_param.as_deref())
    }

    /// What a `this` parameter says the receiver is, on a function or on a
    /// function type. `this: void` and one nothing can be read from say the
    /// entry takes none.
    pub(super) fn declared_receiver(&mut self, this: Option<&'a TSThisParameter<'a>>) -> Option<Ty> {
        let ann = this?.type_annotation.as_ref()?;
        let t = self.resolve(&ann.type_annotation);
        if matches!(t, Ty::Unknown | Ty::Void | Ty::Undef | Ty::Error) {
            return None;
        }
        Some(self.receiver_view(t))
    }

    /// Receiver of a function *type* `(this: T, ...) => R`: unlike a plain
    /// function declaration, an explicit `this: any` / `this: unknown` (or a
    /// generic `this: T` defaulted to `any`) must keep its `this` slot as
    /// `Ty::Unknown` so `.call(ctx, ...)` forwards `ctx` to detached methods
    /// stored in the slot (e.g. `TickerCallback<T = any>`).
    pub(super) fn declared_fn_type_receiver(&mut self, this: Option<&'a TSThisParameter<'a>>) -> Option<Ty> {
        let ann = this?.type_annotation.as_ref()?;
        let t = self.resolve(&ann.type_annotation);
        if matches!(t, Ty::Void | Ty::Undef | Ty::Error) {
            return None;
        }
        if matches!(t, Ty::Any | Ty::Unknown) {
            return Some(Ty::Any);
        }
        Some(self.receiver_view(t))
    }

    /// What a method's `this` is held as: a layout becomes its structural
    /// view, the object a method is called on being whatever it was copied
    /// into; a class, a witness and anything else stay what they are.
    pub(super) fn receiver_view(&mut self, t: Ty) -> Ty {
        match t.inner() {
            Ty::Shape(i) => Ty::Iface(*i),
            _ => t,
        }
    }

    /// A method's signature from its annotations alone, ahead of its body:
    /// the position's where the literal has one, else what is written,
    /// with `void` standing where nothing says what it answers yet.
    fn provisional_method(&mut self, f: &'a Function<'a>, fhint: Option<&Ty>) -> Ty {
        if let Some(h) = fhint
            && matches!(h.inner(), Ty::Fn(_))
        {
            return h.clone();
        }
        let quiet = std::mem::replace(&mut self.quiet, true);
        let params = self.param_types(&f.params);
        self.quiet = quiet;
        let ret = match &f.return_type {
            Some(a) => self.resolve(&a.type_annotation),
            None => Ty::Void,
        };
        let min = crate::infer::decl::required_args(&f.params);
        let mut sig = crate::ty::FnTy::with_rest(params, ret, min, f.params.rest.is_some());
        sig.this_param = Some(Arc::new(Ty::Unknown));
        Ty::Fn(Arc::new(sig))
    }

    /// A method in an object literal, typed with its receiver: what
    /// `function(this: T)` declares, else the layout the literal takes.
    fn literal_method_ty(&mut self, f: &'a Function<'a>, fhint: Option<&Ty>, this_ty: &Ty) -> Ty {
        let Some(b) = &f.body else {
            self.err(f.span, "function expression needs a body");
            return Ty::Error;
        };
        // The contextual signature's `this` wins over the literal's own
        // layout, as `tsc`'s `getContextualThisParameterType` has it:
        // `new Readable({ read() { this.push(c) } })` is typed against
        // `read?(this: Readable)`, and the literal is not what calls it.
        let contextual = fhint.and_then(|h| match h.inner() {
            Ty::Fn(sig) => sig.this_param.as_deref().filter(|t| **t != Ty::Unknown).cloned(),
            _ => None,
        });
        // An explicit `this: void` / `this: unknown` parameter, or a method
        // whose body never reads `this`, must not force `this_ty` onto the
        // receiver: prototype objects (`Object.setPrototypeOf(fn, Proto)`)
        // invoke such methods with arbitrary receivers, and forcing `this_ty`
        // would emit a runtime receiver cast in `fn_adapter_body`.
        let this_param = if let Some(tp) = self.declared_this(f) {
            tp
        } else if f.this_param.is_some() {
            Ty::Unknown
        } else if !crate::infer::closure::reads_this(&LamBody::Block(b)) {
            contextual.unwrap_or(Ty::Unknown)
        } else {
            contextual.unwrap_or_else(|| this_ty.clone())
        };
        self.in_own_type_params(f.type_parameters.as_deref(), |me| {
            me.tc_lambda(
                f.node_id(),
                &f.params,
                LamBody::Block(b),
                f.return_type.as_deref(),
                f.r#async,
                fhint,
                if f.generator { crate::ty::FunctionKind::Generator } else { crate::ty::FunctionKind::NonConstructor },
                Some(this_param),
            )
        })
    }

    fn tc_binary(&mut self, b: &'a BinaryExpression<'a>) -> Ty {
        use BinaryOperator as B;
        // `"m" in X.prototype` is a question about a surface rather than about
        // a value, so neither side is typed as one: there is no prototype
        // object here to look in. What answers is the table plus whatever the
        // program added to it, because reading only the table would say
        // `false` about a member the program declared two lines up. Read
        // before either side, `X` not being a value.
        if b.operator == B::In {
            if let Some((surface, name)) = self.proto_query(b) {
                let has = crate::api::surface_has(&surface, &name) == Some(true)
                    || self.has_ext_decl(&surface, &name);
                return Ty::BoolLit(has);
            }
            // `"x" in globalThis`, the same question about the global object,
            // which is not a value here either.
            if let (Expression::StringLiteral(name), Expression::Identifier(o)) =
                (&b.left, &b.right)
                && matches!(o.name.as_str(), "globalThis" | "global")
                    && self.sym_of(o).is_none()
                {
                    let n = name.value.as_str();
                    let has = crate::api::global_typeof(n).is_some_and(|t| t != "undefined")
                        || self.a.ext_globals.contains_key(n);
                    return Ty::BoolLit(has);
                }
        }
        // The right of `instanceof` names a class, which is not a value here,
        // so it is read before either side is typed as one.
        if b.operator == B::Instanceof {
            let l = self.tc_expr(&b.left, None);
            if matches!(l.inner(), Ty::Shape(_) | Ty::Iface(_)) {
                self.compatible(&l, &Ty::Unknown);
            }
            // `x instanceof String`, which only a `String` object passes, and
            // which the builder asks of a string's header: a primitive is not
            // an instance of anything.
            let prim_ctor = self.unbound_global_prop(&b.right).or_else(|| {
                let Expression::Identifier(id) = b.right.without_parentheses() else {
                    return None;
                };
                self.sym_of(id).is_none().then_some(id.name.as_str())
            });
            if matches!(prim_ctor, Some("String" | "Number" | "Boolean" | "Array")) {
                return Ty::Bool;
            }
            // The right may name a builtin type rather than a class, which is
            // the only test that tells two object members of a sum apart:
            // `typeof` answers "object" for both, so a `string | ArrayBuffer |
            // Blob` was decidable in one direction and stuck in the other.
            if let Some(named) = self.builtin_value(&b.right) {
                let of = l.inner();
                // A primitive is not an instance of anything and asking is the
                // same mistake the class arm below refuses. Everything else is
                // either tagged, and answered by the tag it carries, or
                // settled here by the type it was declared with.
                if !self.type_params.is_empty()
                    && matches!(
                        of,
                        Ty::Str
                            | Ty::StrLit(_)
                            | Ty::StrSet(_)
                            | Ty::Num
                            | Ty::NumSet(_)
                            | Ty::Bool
                            | Ty::BoolLit(_)
                            | Ty::BigInt
                            | Ty::Symbol
                            | Ty::UniqueSym(_)
                            | Ty::Null
                            | Ty::Undef
                            | Ty::Void
                    )
                {
                    return Ty::BoolLit(false);
                }
                let never = matches!(
                    of,
                    Ty::Str
                        | Ty::StrLit(_)
                        | Ty::StrSet(_)
                        | Ty::Num
                        | Ty::NumSet(_)
                        | Ty::Bool
                        | Ty::BoolLit(_)
                        | Ty::BigInt
                        | Ty::Undef
                        | Ty::Void
                        | Ty::Never
                );
                if never {
                    let shown = self.a.show(of);
                    self.err(
                        b.span,
                        format!("`instanceof` needs an object on the left, found `{shown}`"),
                    );
                }
                let _ = named;
                return Ty::Bool;
            }
            // A generic class is as many classes as the program wrote
            // arguments for, and `x instanceof Box` in JavaScript is true for
            // every one of them, so the test is asked of each. Before
            // `class_value`, which answers the one holding the statics.
            if let Some(g) = self.generic_class_value(&b.right) {
                self.a.instanceof_generic.insert((self.scope, b.node_id()), (g.file, g.decl.node_id()));
                return Ty::Bool;
            }
            let Some(target) = self.class_value(&b.right) else {
                let r = self.tc_expr(&b.right, None);
                let is_ctor_ty = |t: &Ty| {
                    matches!(t, Ty::Fn(sig) if sig.construct)
                        || matches!(
                            t,
                            Ty::Module(Dep::Builtin(name))
                                if crate::ty::builtin_ctor_instance(name).is_some()
                        )
                };
                let is_ctor_val = is_ctor_ty(r.inner())
                    || matches!(r.inner(), Ty::Sum(_) if self.a.tagged_members(r.inner()).is_some_and(|ms| ms.iter().any(is_ctor_ty)))
                    || self.is_any_node(b.right.node_id(), &r)
                    || *r.inner() == Ty::Unknown;
                if is_ctor_val {
                    if !matches!(l.inner(), Ty::Unknown | Ty::Any) && crate::ty::boxable(l.inner()) {
                        let _ = self.compatible(&l, &Ty::Unknown);
                    }
                    self.a.dynamic_instanceof.insert((self.scope, b.node_id()));
                    return Ty::Bool;
                }
                self.err(b.span, "`instanceof` needs a class name on the right");
                return Ty::Bool;
            };
            match l.inner() {
                // An `unknown` is asked which class it holds through the id
                // its described box carries, and every other member answers
                // false: a string is not an instance of anything.
                // A sum answers from the tag it already carries, the same way
                // `in` does: which members are the class named is decided
                // there, and both branches say something.
                Ty::Class(_) | Ty::Shape(_) | Ty::Iface(_) | Ty::Unknown | Ty::Sum(_) => {}
                // A runtime value asked whether it is a program's class over
                // that value, which is what a listener handed an `Event` asks.
                other if Self::native_of(&self.a, &target).is_some_and(|n| n == *other) => {}
                // A nullable object narrowed to its absence, which answers
                // false the way the null half of `T | null` does.
                Ty::Null | Ty::Undef => {
                    if !self.type_params.is_empty() {
                        return Ty::BoolLit(false);
                    }
                }
                // A value narrowed to nothing, where no run reaches the test:
                // `x instanceof A || x instanceof B` in an instance at `A`
                // leaves the second test nothing to ask about.
                Ty::Never => {}
                other
                    if !self.type_params.is_empty()
                        && matches!(
                            other,
                            Ty::Str
                                | Ty::StrLit(_)
                                | Ty::StrSet(_)
                                | Ty::Num
                                | Ty::NumSet(_)
                                | Ty::Bool
                                | Ty::BoolLit(_)
                                | Ty::BigInt
                                | Ty::Symbol
                                | Ty::UniqueSym(_)
                                | Ty::Void
                        ) =>
                {
                    return Ty::BoolLit(false);
                }
                other => {
                    let shown = self.a.show(other);
                    self.err(
                        b.span,
                        format!("`instanceof` needs an object on the left, found `{shown}`"),
                    );
                }
            }
            return Ty::Bool;
        }
        let l = self.tc_expr(&b.left, None);
        let r = self.tc_expr(&b.right, Some(&l));
        // What has a string form is `to_string_op`'s list in the builder, and
        // this used to be a second copy of it that disagreed: an array, a view
        // and a class instance were refused here and are all converted there,
        // so `"a" + [1, 2]` was a type error where node answers `"a1,2"` and
        // tsc accepts it. Only `void` is refused now; everything else either
        // converts or is refused there, by name and with the type in it, which
        // is what `Date` and `Map` already were.
        let printable = |t: &Ty| !matches!(t, Ty::Void);
        let str_like = |t: &Ty| matches!(t, Ty::Str | Ty::StrLit(_) | Ty::StrSet(_));
        // An operator is an operation like any other, so a refusal already
        // reported for an operand is not a second one about the pair. What the
        // operator answers is still the operator's: a comparison answers
        // `boolean` whatever it compared, and arithmetic answers what the side
        // that was written says.
        if l.refused() || r.refused() || l == Ty::Never || r == Ty::Never {
            return match b.operator {
                B::Equality
                | B::Inequality
                | B::StrictEquality
                | B::StrictInequality
                | B::LessThan
                | B::LessEqualThan
                | B::GreaterThan
                | B::GreaterEqualThan
                | B::In
                | B::Instanceof => Ty::Bool,
                B::Addition if str_like(&l) || str_like(&r) => Ty::Str,
                _ => {
                    let other = if l.refused() || l == Ty::Never { &r } else { &l };
                    match other.inner() {
                        Ty::BigInt => Ty::BigInt,
                        t if t.refused() => Ty::Error,
                        _ => Ty::Num,
                    }
                }
            };
        }
        match b.operator {
            // JS string coercion: `"n=" + 1` is a string. Kept because every
            // benchmark and every console.log in the wild relies on it.
            // A literal string type is a `string`, held exactly as one, so it
            // concatenates like one. Reading only `Ty::Str` here sent `"x" +
            // "y"` to the arithmetic arm below, which reported that `+` is not
            // defined for two strings; a discriminant read off an interface is
            // the ordinary way to have one.
            B::Addition if str_like(&l) || str_like(&r) => {
                if !printable(&l) || !printable(&r) {
                    self.err(b.span, format!("cannot concatenate `{l}` and `{r}`"));
                }
                // `string`, and not the literal `tsc` answers where both
                // sides are known. The builder decides to concatenate by the
                // result type, and a literal answer here is also a member a
                // sum tags, so answering one would be a value built untagged
                // and read back as the tag reserved for what is not there.
                // What it costs is `const t: "xy" = a + b`, which stays
                // refused; what it would cost is a wrong answer.
                Ty::Str
            }
            // A `bigint` is arithmetic with a `bigint` and with nothing else.
            // JavaScript refuses the mixture at run time, so `1n + 1` is a
            // `TypeError` there and a compile error naming both types here,
            // which is the same refusal one stage earlier.
            B::Addition
            | B::Subtraction
            | B::Multiplication
            | B::Division
            | B::Remainder
            | B::Exponential
                if l.inner() == &Ty::BigInt || r.inner() == &Ty::BigInt =>
            {
                if l.inner() != &Ty::BigInt || r.inner() != &Ty::BigInt {
                    self.err(
                        b.span,
                        format!("`{l}` and `{r}` cannot be mixed; a `bigint` operates on a `bigint`"),
                    );
                }
                Ty::BigInt
            }
            // `+` where a side's type does not say which addition it is, an
            // `any` read off a generator's return or a union of a string and
            // a number: what each side holds at run time decides, as it does
            // in JavaScript, and the answer is held as what it turned out to
            // be. Both sides go in as `unknown`s, and so does the answer.
            B::Addition
                if [&l, &r].iter().any(|t| matches!(t.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_)))
                    && printable(&l)
                    && printable(&r) =>
            {
                for t in [&l, &r, &Ty::Str, &Ty::Num, &Ty::BigInt] {
                    self.compatible(t, &Ty::Unknown);
                }
                Ty::Unknown
            }
            B::Addition | B::Subtraction | B::Multiplication | B::Division | B::Remainder
            | B::Exponential => {
                let any_side = (self.is_any_node(b.left.node_id(), &l) || self.is_any_node(b.right.node_id(), &r))
                    && l != Ty::Error
                    && r != Ty::Error;
                if any_side {
                    self.compatible(&l, &Ty::Unknown);
                    self.compatible(&r, &Ty::Unknown);
                    return Ty::Num;
                }
                let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
                let js_bit_ok = |t: &Ty| -> bool {
                    matches!(
                        t.inner(),
                        Ty::Num
                            | Ty::NumSet(_)
                            | Ty::Bool
                            | Ty::BoolLit(_)
                            | Ty::Null
                            | Ty::Undef
                            | Ty::Str
                            | Ty::StrLit(_)
                            | Ty::StrSet(_)
                            | Ty::Sum(_)
                    )
                };
                if is_js && js_bit_ok(&l) && js_bit_ok(&r) {
                    return Ty::Num;
                }
                if !l.is_num() || !r.is_num() {
                    self.err(
                        b.span,
                        format!("operator `{}` is not defined for `{l}` and `{r}`", b.operator.as_str()),
                    );
                    return Ty::Error;
                }
                Ty::Num
            }
            // `>>>` is the one bitwise operator a `bigint` does not have: it
            // is defined on a thirty-two bit window and a `bigint` has no
            // width, so node throws a `TypeError` for it.
            B::ShiftRightZeroFill if l.inner() == &Ty::BigInt || r.inner() == &Ty::BigInt => {
                self.err(b.span, "`>>>` is not defined for a `bigint`, which has no width");
                Ty::BigInt
            }
            B::BitwiseAnd | B::BitwiseOR | B::BitwiseXOR | B::ShiftLeft | B::ShiftRight
                if l.inner() == &Ty::BigInt || r.inner() == &Ty::BigInt =>
            {
                if l.inner() != &Ty::BigInt || r.inner() != &Ty::BigInt {
                    self.err(
                        b.span,
                        format!("`{l}` and `{r}` cannot be mixed; a `bigint` operates on a `bigint`"),
                    );
                }
                Ty::BigInt
            }
            B::BitwiseAnd | B::BitwiseOR | B::BitwiseXOR | B::ShiftLeft | B::ShiftRight
            | B::ShiftRightZeroFill => {
                let any_side = (self.is_any_node(b.left.node_id(), &l) || self.is_any_node(b.right.node_id(), &r))
                    && l != Ty::Error
                    && r != Ty::Error;
                if any_side {
                    self.compatible(&l, &Ty::Unknown);
                    self.compatible(&r, &Ty::Unknown);
                    return Ty::Num;
                }
                let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
                let js_bit_ok = |t: &Ty| -> bool {
                    matches!(
                        t.inner(),
                        Ty::Num
                            | Ty::NumSet(_)
                            | Ty::Bool
                            | Ty::BoolLit(_)
                            | Ty::Null
                            | Ty::Undef
                            | Ty::Str
                            | Ty::StrLit(_)
                            | Ty::StrSet(_)
                            | Ty::Sum(_)
                    )
                };
                if is_js && js_bit_ok(&l) && js_bit_ok(&r) {
                    return Ty::Num;
                }
                if !l.is_num() || !r.is_num() {
                    self.err(b.span, format!("bitwise operators need numbers, found `{l}` and `{r}`"));
                    return Ty::Error;
                }
                Ty::Num
            }
            B::LessThan | B::LessEqualThan | B::GreaterThan | B::GreaterEqualThan => {
                // Two numbers order against each other whichever sets of
                // literal types they were declared with: what a set says is
                // which values may be written, and every one of them is a
                // number that compares like any other. A `bigint`, a `number`,
                // and a `number | bigint` union also order directly against
                // each other without rounding either operand.
                let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
                let numeric_orderable = |t: &Ty| -> bool {
                    t.is_num()
                        || (is_js && t.inner().is_num() && t.nullish().is_some_and(|n| !n.null))
                        || *t == Ty::BigInt
                        || matches!(t, Ty::Sum(i) if {
                            let ms = &self.a.sums[*i as usize].members;
                            !ms.is_empty() && ms.iter().all(|m| m.is_num() || *m == Ty::BigInt)
                        })
                };
                let both_numeric = numeric_orderable(&l) && numeric_orderable(&r);
                let both_bool = l.is_bool() && r.is_bool();
                let both_str = l.is_str() && r.is_str();
                let both_date_or_num = (l == Ty::Date && r == Ty::Date)
                    || (l == Ty::Date && r.is_num())
                    || (l.is_num() && r == Ty::Date);
                let dynamic_side = |this: &mut Self, t: &Ty, id: NodeId| {
                    *t == Ty::Any
                        || (*t.inner() == Ty::Unknown
                            && this.checked_type(id).is_some_and(|ct| !this.checked_is_unknown(ct)))
                };
                let dynamic_orderable = (dynamic_side(self, &l, b.left.node_id())
                    || dynamic_side(self, &r, b.right.node_id()))
                    && l != Ty::Error
                    && r != Ty::Error;
                if dynamic_orderable {
                    self.compatible(&l, &Ty::Unknown);
                    self.compatible(&r, &Ty::Unknown);
                } else if !both_numeric
                    && !both_bool
                    && !both_str
                    && !both_date_or_num
                    && !(l == Ty::BigInt && r == Ty::BigInt)
                {
                    self.err(b.span, format!("cannot compare `{}` with `{}`", self.a.show(&l), self.a.show(&r)));
                }
                Ty::Bool
            }
            B::Equality | B::StrictEquality | B::Inequality | B::StrictInequality => {
                let nullish = |t: &Ty| matches!(t, Ty::Null | Ty::Undef);
                // `tsc` compares anything with `null` and `undefined`, whatever
                // either side was declared or narrowed to: `x !== null` after
                // `x = 7` is what a reader writes, and a `number` tested
                // against `undefined` answers what the value says.
                let null_cmp = nullish(&l) || nullish(&r);
                // Comparable rather than assignable, and past the absence on
                // either side: `tsc` asks whether one is assignable to the
                // other with `null` and `undefined` taken off, so a
                // `string | undefined` read out of a record compares with a
                // `string`, and a union of literals compares with the `string`
                // it is a set of. Asking about the outer types instead refused
                // `stored === mimeType` for a value the line above had read.
                let (li, ri) = (l.inner().clone(), r.inner().clone());
                // A `Function` is any function, so it compares with one of any
                // signature: `x.constructor === Pet`.
                let any_function = |a: &Ty, b: &Ty| {
                    matches!((a, b), (Ty::Fn(f), Ty::Fn(_)) if **f == crate::ty::FnTy::any_fn())
                };
                let obj_proto = |a: &Ty, b: &Ty| {
                    matches!(a, Ty::Module(Dep::Builtin("Object.prototype")))
                        && matches!(
                            b,
                            Ty::Unknown
                                | Ty::Null
                                | Ty::Undef
                                | Ty::Module(Dep::Builtin("Object.prototype"))
                        )
                };
                let overlaps = self.compatible(&l, &r)
                    || self.compatible(&r, &l)
                    || self.compatible(&li, &ri)
                    || self.compatible(&ri, &li)
                    || any_function(&li, &ri)
                    || any_function(&ri, &li)
                    || obj_proto(&li, &ri)
                    || obj_proto(&ri, &li);
                // Two literals of one primitive inside a generic body, where
                // `ev === "data"` was written against an `E` and this instance
                // has `E` at `"custom"`: the test answers false here, and
                // `tsc` checked it against the parameter, not the instance.
                let instance_literals = !self.type_params.is_empty() && li.widen_lits() == ri.widen_lits();
                let generic_strict = !self.type_params.is_empty()
                    && matches!(b.operator, B::StrictEquality | B::StrictInequality)
                    && (self
                        .checked_type(b.left.node_id())
                        .is_some_and(|t| self.checked().checker.could_contain_type_variables(t))
                        || self
                            .checked_type(b.right.node_id())
                            .is_some_and(|t| self.checked().checker.could_contain_type_variables(t)));
                if !null_cmp && !overlaps && !instance_literals && !generic_strict {
                    self.err(b.span, format!("cannot compare `{}` with `{}`", self.a.show(&l), self.a.show(&r)));
                }
                Ty::Bool
            }
            B::In => {
                // `Symbol.asyncIterator in x` and `Symbol.iterator in x`: what
                // walks a value is its type's to say, so the answer is known
                // here wherever every member of the type gives the same one.
                // A stream is async-iterable, as node's is.
                if let Some(asynchronous) = well_known_iteration(&b.left)
                    && matches!(&b.left, Expression::StaticMemberExpression(m)
                        if matches!(&m.object, Expression::Identifier(id) if self.sym_of(id).is_none()))
                {
                    // A value no run reaches, narrowed to nothing, answers
                    // whatever the code past the test needs it to.
                    if r.inner() == &Ty::Never {
                        return Ty::Bool;
                    }
                    let members = self.a.tagged_members(r.inner()).unwrap_or_else(|| vec![r.inner().clone()]);
                    // A class answers by whether it declares the method,
                    // which an instance cannot add to or take away from.
                    let key = if asynchronous { super::ASYNC_ITERATOR } else { super::ITERATOR };
                    let answers: Vec<Option<bool>> = members
                        .iter()
                        .map(|m| match m {
                            Ty::Class(c) => self.a.classes.get(c).map(|ci| ci.methods.contains_key(key)),
                            Ty::Shape(i) | Ty::Iface(i) => self.a.shapes.get(*i as usize).and_then(|sh| {
                                match sh.field(key) {
                                    Some((_, f)) if f.optional => None,
                                    Some(_) => Some(true),
                                    None => Some(false),
                                }
                            }),
                            other => crate::ty::walked(other, asynchronous),
                        })
                        .collect();
                    match answers.first().copied().flatten() {
                        Some(first) if answers.iter().all(|a| *a == Some(first)) => return Ty::BoolLit(first),
                        _ if !asynchronous
                            && (matches!(r.peel_opt(), Ty::Unknown | Ty::Any)
                                || self.a.tagged_members(r.inner()).is_some_and(|ms| {
                                    ms.iter().any(|m| {
                                        matches!(m, Ty::Unknown | Ty::Described | Ty::Dict(_))
                                    })
                                }))
                            && self.compatible(&r, &Ty::Unknown) =>
                        {
                            return Ty::Bool;
                        }
                        _ => {
                            self.err(
                                b.span,
                                format!(
                                    "whether a `{}` has this symbol is asked of the value as the program runs, \
                                     and only a type whose every member answers alike is built",
                                    self.a.show(&r)
                                ),
                            );
                            return Ty::Bool;
                        }
                    }
                }
                match r.inner() {
                    // `in` asks whether an object has a property. A `Map` keeps
                    // its entries somewhere else entirely, so `"a" in m` is
                    // false however many times `m.set("a", ...)` was called,
                    // and a program that wrote it meant `has`.
                    Ty::Map(..) | Ty::Set(_) => self.err(
                        b.span,
                        format!("`in` tests properties, and `{}` keeps its entries elsewhere; use `.has(k)`", r.inner()),
                    ),
                    object if self.a.has_property_adapter(object) => {
                        let key_ok = self.is_record_key(&l)
                            || self.is_any_node(b.left.node_id(), &l)
                            || self.checked_is_property_key(b.left.node_id());
                        if !key_ok {
                            self.err(b.left.span(), "computed property checks need a string, number, or symbol key here");
                        }
                    }
                    Ty::Class(c) => {
                        if let Some(name) = string_literal(&b.left) {
                            // An error's attached properties are there only where
                            // something set them, and so is any other property a
                            // value of the class may be without: the object's
                            // presence bits answer it.
                            if !self.a.attached_error_property(c, &name)
                                && !self.a.error_stack(c, &name)
                                && self.a.classes.get(c).and_then(|ci| ci.field(&name))
                                    .is_some_and(|(_, f)| f.ty.is_opt())
                            {
                                self.a.observed_class_properties.insert(c.clone());
                            }
                        } else {
                            let keys = self.a.tagged_members(&l).unwrap_or_else(|| vec![l.clone()]);
                            if !keys.iter().all(|key| matches!(key.widen_lits(), Ty::Str | Ty::Num)) {
                                self.err(b.left.span(), "computed property checks need a string or number key here");
                            } else {
                                self.a.observed_class_properties.insert(c.clone());
                            }
                        }
                    }
                    // A discriminated union answers this from its layout: the
                    // members that have the property are the ones a `true`
                    // leaves, which is the same narrowing the discriminant
                    // gives and is why `in` is a test rather than a constant.
                    // A sum answers from its tag for the same reason: which
                    // member is in the cell decides whether the property is
                    // there, and that is the narrowing `narrow_in` reads.
                    Ty::Union(_) | Ty::Sum(_) => {
                        if string_literal(&b.left).is_none() && !self.a.answers_presence(r.inner()) {
                            self.err(
                                b.span,
                                "`in` over an object needs a literal property name",
                            );
                        }
                    }
                    Ty::Unknown | Ty::Any
                        if self.graph.unit(self.file).program.source_type.is_javascript()
                            || *r.inner() == Ty::Any => {}
                    other => self.err(b.span, format!("`in` is not defined for `{}`", self.a.show(other))),
                }
                Ty::Bool
            }
            op => {
                self.err(b.span, format!("operator `{}` is not supported", op.as_str()));
                Ty::Error
            }
        }
    }

    /// The type of a property of the global object: a global the program
    /// declared, a library global, and through a cast of the object a builtin
    /// or a property the program gives it, `(globalThis as { k?: T }).k`,
    /// which is a global of the program's own as `declare global` makes one.
    pub(super) fn ext_global_ty(&mut self, obj: &'a Expression<'a>, prop: &str) -> Option<Ty> {
        let (root, cast) = crate::loader::global_object(obj)?;
        if self.sym_of(root).is_some() {
            return None;
        }
        if let Some(g) = self.a.ext_globals.get(prop) {
            return Some(g.ty.clone());
        }
        if let Some(sym) = self.global_value(prop) {
            return self.var_ty_of(sym).cloned();
        }
        let cast = cast?;
        if let Some(m) = crate::infer::global_module(prop) {
            return Some(Ty::Module(Dep::Builtin(m)));
        }
        if let Some(surface) = crate::api::surface_name(prop) {
            return Some(Ty::Module(Dep::Builtin(surface)));
        }
        if let Some(member) = ["", "globalThis"]
            .iter()
            .filter_map(|surface| crate::api::find(surface, prop))
            .find(|m| m.has_value())
            && let Some(sig) = crate::api::typed::value(&self.a, member)
        {
            return Some(Ty::Fn(Arc::new(sig)));
        }
        let want = self.resolve(&cast.type_annotation);
        let ty = match want.inner() {
            Ty::Shape(i) | Ty::Iface(i) => self.a.shapes[*i as usize].field(prop).map(|(_, f)| f.ty.clone())?,
            _ => return None,
        };
        self.a.ext_globals.insert(
            prop.to_string(),
            crate::infer::ExtGlobal { slot: format!("g.ext.{}", crate::infer::extend::sanitise_global(prop)), ty: ty.clone(), repr: Repr::F64 },
        );
        Some(ty)
    }

    /// `"m" in X.prototype`, as the surface and the member it asks about.
    fn proto_query(&self, b: &'a BinaryExpression<'a>) -> Option<(String, String)> {
        let Expression::StringLiteral(name) = &b.left else { return None };
        let Expression::StaticMemberExpression(m) = &b.right else { return None };
        if m.property.name.as_str() != "prototype" {
            return None;
        }
        let Expression::Identifier(base) = &m.object else { return None };
        // A binding of the program's own shadows the builtin, so a local
        // called `Array` is a value with a `prototype` field and not this
        // question at all.
        if self.sym_of(base).is_some() {
            return None;
        }
        let surface = format!("{}.prototype", base.name);
        crate::api::has_surface(&surface).then(|| (surface, name.value.as_str().to_string()))
    }

    /// Whether this write is the body half of an extension the program also
    /// declared.
    ///
    /// The pattern is `extend::ext_writes`'s, asked of one target rather than
    /// walked over a file, because this is the checker meeting the same
    /// assignment from the other direction.
    pub(super) fn is_ext_write(&self, m: &StaticMemberExpression<'a>) -> bool {
        let name = m.property.name.as_str();
        let (base, proto) = match &m.object {
            Expression::StaticMemberExpression(inner)
                if inner.property.name.as_str() == "prototype" =>
            {
                let Expression::Identifier(b) = &inner.object else { return false };
                (b.name.as_str().to_string(), true)
            }
            Expression::Identifier(b) => (b.name.as_str().to_string(), false),
            _ => return false,
        };
        let iface = if proto { base } else { format!("{base}Constructor") };
        let Some(surface) = crate::api::extended_surface(&iface) else { return false };
        self.has_ext_decl(surface, name)
    }

    /// The message for a write that would extend a surface this compiler laid
    /// out, or `None` where the target is an ordinary property.
    fn extension_write(&self, m: &StaticMemberExpression<'a>) -> Option<String> {
        let prop = m.property.name.as_str();
        // `globalThis.x = v`, where `globalThis` is not a value here at all.
        if let Expression::Identifier(id) = &m.object {
            // Unless the program declared `x`, in which case there is a slot
            // to store into and this is the write that fills it.
            if self.a.ext_globals.contains_key(prop) {
                return None;
            }
            if matches!(id.name.as_str(), "globalThis" | "global") {
                return Some(format!(
                    "a program cannot add `{prop}` to `{}`; the global surface is fixed \
                     when the program is compiled. `typeof {prop}`, `\"{prop}\" in \
                     globalThis` and `{}.{prop}` are answered at compile time, so a \
                     feature test around this write folds and the write is never reached",
                    id.name, id.name
                ));
            }
        }
        // `X.prototype.m = f`.
        let Expression::StaticMemberExpression(inner) = &m.object else { return None };
        if inner.property.name.as_str() != "prototype" {
            return None;
        }
        let Expression::Identifier(base) = &inner.object else { return None };
        let base = base.name.as_str();
        let surface = format!("{base}.prototype");
        if !crate::api::has_surface(&surface) {
            return Some(format!(
                "`{surface}` is not a surface this compiler has, so there is nothing \
                 for `{prop}` to be added to"
            ));
        }
        let file = format!("src/api/{}.rs", base.to_lowercase());
        match crate::api::surface_has(&surface, prop) {
            Some(true) => Some(format!(
                "a program cannot assign to `{surface}.{prop}`; the surface is fixed when \
                 the program is compiled, and `{prop}` is already built. A polyfill \
                 guarded by `\"{prop}\" in {surface}` folds to nothing here, which is \
                 the shape that works"
            )),
            _ => Some(format!(
                "a program cannot add `{prop}` to `{surface}`; the surface is fixed when \
                 the program is compiled. `{prop}` is not built here, and the line that \
                 would build it goes in {file}"
            )),
        }
    }

    /// `[a, b] = [b, a]` and `({ x, y } = p)`: the right side is read once and
    /// each target is assigned the part of it the pattern names, which is what
    /// a declaration's pattern binds. The expression is worth the right side.
    fn tc_pattern_assign(&mut self, a: &'a AssignmentExpression<'a>) -> Ty {
        // A list written out is read a position at a time, so it is the tuple
        // of what was written rather than an array of their join: that is what
        // lets a swap assign a `number` and not a `number | undefined`.
        let listed = match (&a.left, a.right.without_parentheses()) {
            (AssignmentTarget::ArrayAssignmentTarget(_), Expression::ArrayExpression(list)) => Some(list.node_id()),
            _ => None,
        };
        let outer = self.tuple_context;
        self.tuple_context = listed.or(outer);
        let got = self.tc_expr(&a.right, None);
        self.tuple_context = outer;
        self.tc_assign_into(&a.left, got.clone(), a.span);
        got
    }

    fn tc_assign_into(&mut self, t: &'a AssignmentTarget<'a>, ty: Ty, span: Span) {
        match t {
            AssignmentTarget::ArrayAssignmentTarget(p) => {
                for (i, el) in p.elements.iter().enumerate() {
                    let Some(el) = el else { continue };
                    let part = match self.element_type(&ty, super::element::At::Pattern(i), false) {
                        Ok(t) => t,
                        Err(msg) => {
                            self.err(p.span, msg);
                            return;
                        }
                    };
                    self.tc_assign_default(el, part, span);
                }
                if let Some(rest) = &p.rest {
                    match self.element_rest(&ty, p.elements.len()) {
                        Ok(left) => self.tc_assign_into(&rest.target, left, span),
                        Err(msg) => self.err(rest.span, msg),
                    }
                }
            }
            AssignmentTarget::ObjectAssignmentTarget(p) => {
                let mut named = Vec::new();
                for prop in &p.properties {
                    match prop {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(pi) => {
                            let name = pi.binding.name.as_str().to_string();
                            let part = self.tc_member_of(ty.clone(), &name, pi.span);
                            named.push(name);
                            let part = match &pi.init {
                                Some(init) => self.tc_default(part, init),
                                None => part,
                            };
                            let target = self.tc_ident_target(&pi.binding);
                            self.check(pi.span, &part, &target);
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(pp) => {
                            let Some(name) = prop_name(&pp.name).filter(|_| !pp.computed) else {
                                self.err(pp.span, "computed keys are not supported here");
                                continue;
                            };
                            let part = self.tc_member_of(ty.clone(), &name, pp.span);
                            named.push(name);
                            self.tc_assign_default(&pp.binding, part, span);
                        }
                    }
                }
                if let Some(rest) = &p.rest {
                    match self.object_rest_ty(rest.node_id(), &ty, &named) {
                        Some(left) => self.tc_assign_into(&rest.target, left, span),
                        None => self.err(rest.span, format!("the rest of a `{}` is not supported", self.a.show(&ty))),
                    }
                }
            }
            simple => {
                let target = self.tc_target(simple);
                self.check(simple.span(), &ty, &target);
            }
        }
    }

    /// What a position is once its default has stood in for `undefined`.
    /// What a pattern's default leaves its part: `undefined` taken out and
    /// the default standing in for it, or the default itself where nothing
    /// but `undefined` was there, `[1, undefined]` read as a tuple.
    pub(super) fn tc_default(&mut self, part: Ty, init: &'a Expression<'a>) -> Ty {
        if matches!(part, Ty::Undef | Ty::Void) {
            return self.tc_expr(init, None);
        }
        let inner = match part.nullish() {
            Some(n) if n.undef => {
                let rest = Nullish { null: n.null, undef: false };
                if rest.null { part.inner().clone().opt_with(rest) } else { part.inner().clone() }
            }
            _ => part,
        };
        let got = self.tc_expr(init, Some(&inner));
        self.check(init.span(), &got, &inner);
        inner
    }

    fn tc_assign_default(&mut self, el: &'a AssignmentTargetMaybeDefault<'a>, part: Ty, span: Span) {
        match el {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => {
                let inner = self.tc_default(part, &d.init);
                self.tc_assign_into(&d.binding, inner, span);
            }
            other => match other.as_assignment_target() {
                Some(target) => self.tc_assign_into(target, part, span),
                None => self.err(span, "unsupported assignment target"),
            },
        }
    }

    pub(super) fn tc_ident_target(&mut self, id: &'a IdentifierReference<'a>) -> Ty {
        match self.sym_of(id) {
            Some(s) => {
                if self.a.var_mut.get(&s) == Some(&false) {
                    self.err(id.span, format!("`{}` is a `const`", id.name));
                }
                if self.cur_fn.is_some() && self.a.is_global.contains(&s) {
                    self.a.captured.insert(s);
                }
                self.var_ty_of(s).cloned().unwrap_or(Ty::Num)
            }
            None => self.undefined(id.span, &id.name),
        }
    }

    fn tc_target(&mut self, t: &'a AssignmentTarget<'a>) -> Ty {
        match t {
            AssignmentTarget::AssignmentTargetIdentifier(id) => self.tc_ident_target(id),
            AssignmentTarget::StaticMemberExpression(m) => {
                if matches!(&m.object, Expression::Super(_)) {
                    return self.tc_super_target(m);
                }
                if let Some(t) = self.ext_global_ty(&m.object, m.property.name.as_str()) {
                    return t;
                }
                if let Some(c) = self.class_value(&m.object) {
                    self.check_static_write(&c, m.property.name.as_str(), true, m.span);
                    return self.tc_static_target(&c, m.property.name.as_str(), m.span);
                }
                // A property of a module rather than of a value:
                // `process.exitCode = 2` and `process.title = "x"` have no
                // receiver at all, so the surface is named directly.
                if let Some(ns) = self.surface_target(&m.object) {
                    let prop = m.property.name.as_str();
                    if let Some(st) = crate::api::setter(ns, prop) {
                        return st.sig(&Ty::Void).params.first().cloned().unwrap_or(Ty::Str);
                    }
                    if crate::api::property(ns, prop).is_some() {
                        self.err(
                            m.span,
                            format!("`{ns}.{prop}` is read-only: it has no setter"),
                        );
                        return Ty::Error;
                    }
                }
                if let Some(receiver) = self.cast_property_member(&m.object, m.node_id()) {
                    if matches!(receiver.inner(), Ty::Fn(_)) {
                        self.check_function_property_write(m.property.name.as_str(), m.span);
                    }
                    return Ty::Unknown;
                }
                let obj = self.tc_expr(&m.object, None);
                if self.is_any_node(m.object.node_id(), &obj) {
                    let _ = self.compatible(&obj, &Ty::Unknown);
                    self.a.any_writes.insert(m.node_id());
                    return Ty::Any;
                }
                let prop = m.property.name.as_str();
                if let Ty::Fn(sig) = obj.inner()
                    && let Some(c) = class_constructed(sig)
                    && self.a.static_target(&c, prop, true).is_some()
                {
                    self.check_static_write(&c, prop, false, m.span);
                    return self.tc_static_target(&c, prop, m.span);
                }
                if let Ty::Class(c) = obj.inner().clone() {
                    let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
                    let idx_val = self.a.classes.get(&c).and_then(|ci| ci.index_value.clone());
                    if !self.a.class_member_visible(&c, prop) {
                        if let Some(iv) = idx_val {
                            if let Some(ci) = self.a.classes.get_mut(&c) { ci.open = true; }
                            let _ = self.compatible(&iv, &Ty::Unknown);
                            return iv;
                        }
                        if is_js {
                            if let Some(ci) = self.a.classes.get_mut(&c) { ci.open = true; }
                            return Ty::Any;
                        }
                        self.err(m.span, format!("`{c}` has no property `{prop}`"));
                        return Ty::Error;
                    }
                    let ci = self.a.classes.get(&c);
                    if let Some(st) = ci.and_then(|ci| ci.setters.get(prop)) {
                        return st.params.first().cloned().unwrap_or(Ty::Num);
                    }
                    if ci.is_some_and(|ci| ci.getters.contains_key(prop) && ci.field(prop).is_none())
                    {
                        self.err(m.span, format!("`{prop}` is read-only: it has no setter"));
                        return Ty::Error;
                    }
                }
                // In JS units, `as SubInterface` casts are erased; writing a
                // subtype property on a structural interface view dispatches
                // through `view_property_set`.
                if let Some(si) = match obj.inner() {
                    Ty::Iface(si) => Some(*si),
                    Ty::Shape(si)
                        if !self.a.union_shapes.contains(si)
                            && !self.a.shapes[*si as usize].null_proto =>
                    {
                        Some(*si)
                    }
                    _ => None,
                } && self.graph.unit(self.file).program.source_type.is_javascript()
                    && self.a.shapes[si as usize].field(prop).is_none()
                {
                    if self.a.shapes[si as usize].name.is_none() && !self.a.shapes[si as usize].iface {
                        self.a.shapes[si as usize].open = true;
                    }
                    self.viewed.borrow_mut().insert(si);
                    self.a.cast_reads.insert(m.node_id());
                    return Ty::Any;
                }
                // A property the table declares a write half for. `url.hash =
                // "x"` has no field to store into: it is a call, and what it
                // takes is the setter's parameter rather than the getter's
                // answer, which for `URL` happens to be the same type and need
                // not be.
                if let Some(key) = self.ext_property_for(&obj, prop, true) {
                    return self
                        .a
                        .fns
                        .get(&key)
                        .and_then(|s| s.params.first().cloned())
                        .unwrap_or(Ty::Error);
                }
                if self.ext_property_for(&obj, prop, false).is_some() {
                    self.err(
                        m.span,
                        format!(
                            "`{}`'s `{prop}` is a computed property with no setter; \
                             `Object.defineProperty` is where one would go beside the getter",
                            self.a.show(&obj)
                        ),
                    );
                    return Ty::Error;
                }
                if let Some(st) = crate::api::setter_on(obj.inner(), prop) {
                    return st.sig(obj.inner()).params.first().cloned().unwrap_or(Ty::Str);
                }
                if crate::api::property_on(obj.inner(), prop).is_some() {
                    self.err(m.span, format!("`{}`'s `{prop}` is read-only: it has no setter", self.a.show(&obj)));
                    return Ty::Error;
                }
                self.tc_member_of(obj.inner().clone(), prop, m.span)
            }
            AssignmentTarget::PrivateFieldExpression(p) => {
                let name = format!("#{}", p.field.name);
                // `C.#n = v`, the write half of a static private.
                if let Some(cls) = self.class_value(&p.object) {
                    return match self.a.static_field(&cls, &name) {
                        Some((_, f)) => f.ty,
                        None => {
                            self.err(p.span, format!("`{cls}` has no static `{name}`"));
                            Ty::Error
                        }
                    };
                }
                let obj = self.tc_expr(&p.object, None);
                self.tc_member_of(obj.inner().clone(), &name, p.span)
            }
            AssignmentTarget::ComputedMemberExpression(m) => {
                if let Some(receiver) = self.cast_property_member(&m.object, m.node_id()) {
                    let (_, name) = self.keyed_name(&m.expression);
                    if let Some(name) = name {
                        if matches!(receiver.inner(), Ty::Fn(_)) { self.check_function_property_write(&name, m.span); }
                        return Ty::Unknown;
                    }
                    // No statically known key (e.g. `(cont as any)[symbol] = cont`):
                    // undo the `cast_reads` marker, record the receiver for boxing,
                    // and fall through to `any_writes`.
                    self.a.cast_reads.remove(&m.node_id());
                    let _ = self.compatible(&receiver, &Ty::Unknown);
                }
                let obj = self.tc_expr(&m.object, None);
                if self.is_any_node(m.object.node_id(), &obj) {
                    let _ = self.compatible(&obj, &Ty::Unknown);
                    self.tc_expr(&m.expression, None);
                    self.a.any_writes.insert(m.node_id());
                    return Ty::Any;
                }
                // A property of the closure a value holding one of several
                // functions is, as `tc_computed_member` reads one.
                if let Expression::TSAsExpression(a) = m.object.without_parentheses()
                    && matches!(a.type_annotation, TSType::TSAnyKeyword(_))
                    && self.ty_at_opt(a.expression.node_id()).is_some_and(|t| self.fn_sum_members(&t).is_some())
                    && let (_, Some(name)) = self.keyed_name(&m.expression)
                {
                    self.a.function_any_keys.insert(m.node_id(), name);
                    return Ty::Unknown;
                }
                if let Ty::Dict(v) = obj.inner() {
                    let v = (**v).clone();
                    self.tc_expr(&m.expression, Some(&Ty::Str));
                    return v;
                }
                // A store through a union of records, which `tsc` checks
                // against what any of them holds. The builder stores into the
                // table the value is, and a table of the other kind stops.
                if let Ty::Sum(_) = obj.inner()
                    && let Some(members) = self.a.tagged_members(obj.inner())
                    && members.iter().all(|m| matches!(m, Ty::Dict(_)))
                    && let Some(Ty::Dict(either)) = self.a.record_of_either(&members)
                {
                    self.tc_expr(&m.expression, Some(&Ty::Str));
                    return (*either).clone();
                }
                // `o[k] = v` where the key is known is the store `o.k = v`
                // is, which is the read's rule written the other way round:
                // `self[ReferenceTypeId] = ReferenceTypeId` is how Effect
                // marks a value with the symbol it is keyed by.
                if *obj.inner() == Ty::Unknown
                    && self.graph.unit(self.file).program.source_type.is_javascript()
                {
                    self.tc_expr(&m.expression, None);
                    self.a.any_writes.insert(m.node_id());
                    return Ty::Any;
                }
                if matches!(obj.inner(), Ty::Shape(_) | Ty::Class(_) | Ty::Iface(_) | Ty::Fn(_)) {
                    let (k, named) = self.keyed_name(&m.expression);
                    if let Ty::Indexed { object, value } = obj.peel_opt() {
                        let declared = match (&named, k.inner()) {
                            (Some(name), _) => self.a.data_member(obj.inner(), name).is_some(),
                            (_, Ty::StrSet(names)) => {
                                names.iter().all(|name| self.a.data_member(obj.inner(), name).is_some())
                            }
                            _ => false,
                        };
                        if !declared
                            && (k.is_num()
                                || matches!(k.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Any | Ty::Unknown))
                        {
                            match object.inner() {
                                Ty::Shape(si) => self.a.shapes[*si as usize].open = true,
                                Ty::Class(cname) => {
                                    if let Some(ci) = self.a.classes.get_mut(cname) {
                                        ci.open = true;
                                    }
                                }
                                _ => {}
                            }
                            let _ = self.compatible(value, &Ty::Unknown);
                            return (**value).clone();
                        }
                    }
                    if let Some(name) = named {
                        return self.tc_member_of(obj.inner().clone(), &name, m.span);
                    }
                    if let Some(t) = self.tc_keyed_write(m, &obj, &k) {
                        return t;
                    }
                    if let Ty::Class(c) = obj.inner().clone()
                        && (matches!(k.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Any | Ty::Unknown) || k.is_num())
                    {
                        let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
                        let idx_val = self.a.classes.get(&c).and_then(|ci| ci.index_value.clone());
                        if let Some(iv) = idx_val {
                            if let Some(ci) = self.a.classes.get_mut(&c) { ci.open = true; }
                            let _ = self.compatible(&iv, &Ty::Unknown);
                            return iv;
                        }
                        let proto_any = self.a.proto_parents.contains_key(&c)
                            && self.checked_type(m.object.node_id()).is_some_and(|t| self.checked_is_any(t));
                        if is_js || proto_any {
                            if let Some(ci) = self.a.classes.get_mut(&c) { ci.open = true; }
                            return Ty::Any;
                        }
                    }
                    let o = self.a.show(&obj);
                    self.err(m.span, format!("cannot index into `{o}`"));
                    return Ty::Error;
                }
                // A store at a position of a union of tuples: whichever the
                // value is, it takes what that one holds there. The builder
                // switches on the member, and one with nothing at the position
                // stops, since node's answer is to lengthen the tuple.
                if let Ty::Sum(_) = obj.inner()
                    && let Some(members) = self.a.tagged_members(obj.inner())
                    && members.iter().all(|m| matches!(m, Ty::Tuple(_)))
                    && let Some(at) = crate::ty::literal_position(&m.expression)
                {
                    let mut parts = UnionParts::default();
                    let mut found = false;
                    for member in &members {
                        if let Ty::Tuple(items) = member
                            && let Some(slot) = items.get(at)
                        {
                            found = true;
                            self.collect_member(slot.clone(), &mut parts);
                        }
                    }
                    if !found {
                        self.err(m.span, format!("no member of `{}` has a position {at}", self.a.show(&obj)));
                        return Ty::Error;
                    }
                    return self.assemble_union(m.span, parts);
                }
                self.tc_expr(&m.expression, Some(&Ty::Num));
                // A tuple read out of a record, which the check stage types as
                // present: the store throws node's `TypeError` where it is not.
                let obj = match obj {
                    Ty::ArrayMin(arr, _) => (*arr).clone(),
                    Ty::OpenTuple(o) => {
                        return match m.expression.without_parentheses() {
                            Expression::NumericLiteral(n)
                                if n.value >= 0.0 && n.value.fract() == 0.0 =>
                            {
                                let idx = n.value as usize;
                                o.head.get(idx).cloned().unwrap_or_else(|| o.rest.clone())
                            }
                            _ => match o.array.inner() {
                                Ty::Array(e) => (**e).clone(),
                                _ => Ty::Unknown,
                            },
                        };
                    }
                    other => match other.inner() {
                        tuple @ Ty::Tuple(_) => tuple.clone(),
                        _ => other,
                    },
                };
                let obj = if self.graph.unit(self.file).program.source_type.is_javascript()
                    && obj.is_opt()
                    && match obj.inner() {
                        Ty::Array(_) | Ty::TypedArray(_) | Ty::Tuple(_) => true,
                        Ty::Sum(u) => crate::ty::typed_array_union_elem(&self.a.sums[*u as usize].members).is_some(),
                        _ => false,
                    }
                {
                    obj.inner().clone()
                } else {
                    obj
                };
                match obj {
                    Ty::Array(e) => Arc::unwrap_or_clone(e),
                    Ty::Tuple(parts) => match m.expression.without_parentheses() {
                        Expression::NumericLiteral(n)
                            if n.value >= 0.0 && n.value.fract() == 0.0
                                && n.value < parts.len() as f64 => parts[n.value as usize].clone(),
                        _ => {
                            self.err(m.span, "a tuple index must be a literal in range");
                            Ty::Error
                        }
                    },
                    // The store truncates to the element width, which is what
                    // `ToUint8` does, so any `number` is assignable.
                    Ty::TypedArray(p) => p.elem_ty(),
                    Ty::Sum(u)
                        if let Some(elem) = crate::ty::typed_array_union_elem(&self.a.sums[u as usize].members) =>
                    {
                        elem
                    }
                    other => {
                        let o = self.a.show(&other);
                        self.err(m.span, format!("cannot index into `{o}`"));
                        Ty::Error
                    }
                }
            }
            // `xs[0]! = v`, whose assertion is a fact about the type and
            // nothing at run time: what it targets is what is inside it.
            AssignmentTarget::TSNonNullExpression(n) => self.tc_asserted_target(&n.expression),
            other => {
                self.err(other.span(), "unsupported assignment target");
                Ty::Error
            }
        }
    }

    /// An `unknown` waited on may be any promise the program boxes, and the
    /// wait reads what that one settled with as an `unknown`.
    pub(super) fn awaits_unknown(&mut self) {
        let promise = Ty::Promise(Arc::new(Ty::Unknown));
        for source in &self.a.described {
            if matches!(source, Ty::Promise(_)) {
                self.compatible(source, &promise);
            }
        }
    }

    /// The target inside a `!`, which is the same three shapes without it.
    ///
    /// The assertion is what the read side does too: `t.inner()`, so
    /// `n! += 1` on a `number | undefined` writes a `number` rather than being
    /// refused for the half the assertion just took off.
    fn tc_asserted_target(&mut self, e: &'a Expression<'a>) -> Ty {
        self.tc_asserted_inner(e).inner().clone()
    }

    fn tc_asserted_inner(&mut self, e: &'a Expression<'a>) -> Ty {
        match e {
            Expression::Identifier(id) => match self.sym_of(id) {
                Some(s) => {
                    if self.a.var_mut.get(&s) == Some(&false) {
                        self.err(id.span, format!("`{}` is a `const`", id.name));
                    }
                    self.var_ty_of(s).cloned().unwrap_or(Ty::Num)
                }
                None => self.undefined(id.span, &id.name),
            },
            Expression::StaticMemberExpression(m) => self.tc_static_member(m),
            Expression::ComputedMemberExpression(m) => {
                let obj = self.tc_expr(&m.object, None);
                // A record is keyed by a string and holds one type, which is
                // the same split the unasserted target makes.
                if let Ty::Dict(v) = obj.inner() {
                    let v = (**v).clone();
                    self.tc_expr(&m.expression, Some(&Ty::Str));
                    return v;
                }
                self.tc_expr(&m.expression, Some(&Ty::Num));
                match obj.inner() {
                    Ty::Array(el) => (**el).clone(),
                    Ty::TypedArray(prim) => prim.elem_ty(),
                    Ty::Sum(u)
                        if let Some(elem) = crate::ty::typed_array_union_elem(&self.a.sums[*u as usize].members) =>
                    {
                        elem
                    }
                    _ => Ty::Num,
                }
            }
            other => {
                self.err(other.span(), "unsupported assignment target");
                Ty::Error
            }
        }
    }

    /// A binding that may be absent, read where the flow says it is there:
    /// `let n; n = 0; n++` steps the number `n` holds by then, as `tsc` reads
    /// the reference.
    fn present_by_flow(&mut self, t: Ty, id: &IdentifierReference<'a>) -> Ty {
        if !t.is_opt() {
            return t;
        }
        match self.checked_lowered(id.node_id(), id.span) {
            Some(n) if !n.is_opt() && n.widen_lits() == t.inner().widen_lits() => t.inner().clone(),
            _ => t,
        }
    }

    fn tc_simple_target(&mut self, t: &'a SimpleAssignmentTarget<'a>) -> Ty {
        match t {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => match self.sym_of(id) {
                Some(s) => {
                    if self.a.var_mut.get(&s) == Some(&false) {
                        self.err(id.span, format!("`{}` is a `const`", id.name));
                    }
                    if self.cur_fn.is_some() && self.a.is_global.contains(&s) {
                        self.a.captured.insert(s);
                    }
                    self.var_ty_of(s).cloned().unwrap_or(Ty::Num)
                }
                None => self.undefined(id.span, &id.name),
            },
            SimpleAssignmentTarget::StaticMemberExpression(m) => {
                let t = self.tc_static_member(m);
                let prop = m.property.name.as_str();
                if let Some(ot) = self.ty_at_opt(m.object.node_id())
                    && self.is_any_node(m.object.node_id(), &ot)
                {
                    let _ = self.compatible(&ot, &Ty::Unknown);
                    self.a.any_writes.insert(m.node_id());
                } else if let Some(c) = self.class_value(&m.object) {
                    self.check_static_write(&c, prop, true, m.span);
                } else if let Some(Ty::Fn(sig)) = self.ty_at_opt(m.object.node_id()).map(|t| t.inner().clone())
                    && let Some(c) = class_constructed(&sig)
                {
                    self.check_static_write(&c, prop, false, m.span);
                }
                t
            }
            // `this.#n++` and `C.#s++`, which is the same place `this.#n = v`
            // and `this.#n += v` write. It was missing here and nowhere else,
            // so the two operators one apart disagreed about whether a private
            // field is a target at all.
            SimpleAssignmentTarget::PrivateFieldExpression(p) => {
                let name = format!("#{}", p.field.name);
                if let Some(cls) = self.class_value(&p.object) {
                    return match self.a.static_field(&cls, &name) {
                        Some((_, f)) => f.ty,
                        None => {
                            self.err(p.span, format!("`{cls}` has no static `{name}`"));
                            Ty::Error
                        }
                    };
                }
                let obj = self.tc_expr(&p.object, None);
                self.tc_member_of(obj.inner().clone(), &name, p.span)
            }
            SimpleAssignmentTarget::ComputedMemberExpression(m) => {
                let obj = self.tc_expr(&m.object, None);
                if self.is_any_node(m.object.node_id(), &obj) {
                    let _ = self.compatible(&obj, &Ty::Unknown);
                    self.tc_expr(&m.expression, None);
                    self.a.any_writes.insert(m.node_id());
                    return Ty::Any;
                }
                if matches!(obj.inner(), Ty::Shape(_) | Ty::Class(_)) {
                    let (k, _) = self.keyed_name(&m.expression);
                    if let Some(t) = self.tc_keyed_write(m, &obj, &k) {
                        return t;
                    }
                }
                self.tc_expr(&m.expression, Some(&Ty::Num));
                match obj.inner() {
                    Ty::Array(e) => (**e).clone(),
                    // A typed array's element is a `number` whatever its width,
                    // and the store truncates to it.
                    Ty::TypedArray(prim) => prim.elem_ty(),
                    _ => Ty::Num,
                }
            }
            SimpleAssignmentTarget::TSNonNullExpression(n) => {
                self.tc_asserted_target(&n.expression)
            }
            other => {
                self.err(other.span(), "unsupported assignment target");
                Ty::Error
            }
        }
    }

    /// A key from a set of names writes whichever of those properties it
    /// holds, so it takes what all of them take: the one of their types every
    /// other accepts, which each branch of the store converts to its own
    /// property. `None` where the key is not such a set.
    fn tc_keyed_write(&mut self, m: &'a ComputedMemberExpression<'a>, obj: &Ty, k: &Ty) -> Option<Ty> {
        if let Ty::StrSet(names) = k.inner().clone() {
            if !matches!(obj.inner(), Ty::Shape(_) | Ty::Class(_) | Ty::Iface(_)) {
                return None;
            }
            self.record_index_key(m.expression.node_id(), IndexKey::Set(names.clone()));
            let types: Vec<Ty> = names.iter().map(|name| self.tc_member_of(obj.inner().clone(), name, m.span)).collect();
            return Some(self.type_relation().taken_by_all(&types).unwrap_or_else(|| {
                self.err(m.span, "the properties this key may name have no type in common to write; write each by its name");
                Ty::Error
            }));
        }
        // In JS units, writing a dynamic string key onto a homogeneous layout
        // (e.g. `this.runners[runnerId] = new SystemRunner(runnerId)`) dispatches
        // across all declared fields via `IndexKey::Fields`.
        if self.graph.unit(self.file).program.source_type.is_javascript()
            && matches!(k.inner(), Ty::Str | Ty::Any | Ty::Unknown)
            && let Ty::Shape(si) | Ty::Iface(si) = obj.inner()
        {
            let shape = &self.a.shapes[*si as usize];
            if !shape.fields.is_empty() {
                let names: Vec<String> = shape.fields.iter().map(|f| f.name.clone()).collect();
                let types: Vec<Ty> = shape.fields.iter().map(|f| f.ty.clone()).collect();
                if let Some(common) = self.type_relation().taken_by_all(&types) {
                    self.record_index_key(m.expression.node_id(), IndexKey::Fields(names));
                    return Some(common);
                }
            }
        }
        None
    }

    fn tc_private_in(&mut self, p: &'a PrivateInExpression<'a>) -> Ty {
        let name = format!("#{}", p.left.name);
        // Find the nearest enclosing class declaring `#name` (walking through
        // nested functions/arrows/classes as ES2022 lexical private scoping does).
        let owner = self.find_private_in_owner(p.node_id(), &name);
        let Some((cls, is_static)) = owner else {
            self.err(p.span, format!("private name `{name}` is not declared in an enclosing class"));
            self.tc_expr(&p.right, None);
            return Ty::Bool;
        };
        let target = if let Some(&(file, decl, _)) = self.a.class_declarations.get(&cls)
            && self.generic_classes.iter().flat_map(|m| m.values()).any(|g| g.file == file && g.decl.node_id() == decl)
        {
            super::PrivateInTarget::Generic { file, decl, is_static }
        } else {
            super::PrivateInTarget::Class { name: cls, is_static }
        };
        self.a.private_in_targets.insert((self.scope, p.node_id()), target);
        // A static private brand check may write a class name directly on the
        // right (`#s in MyClass`), which is not a runtime value here.
        if !(is_static && self.class_value(&p.right).is_some()) {
            self.tc_expr(&p.right, None);
        }
        Ty::Bool
    }

    fn find_private_in_owner(&self, node: NodeId, name: &str) -> Option<(String, bool)> {
        let has_member = |cls: &str| -> Option<bool> {
            let ci = self.a.classes.get(cls)?;
            let is_inst = ci.fields.iter().any(|f| f.name == name)
                || ci.methods.contains_key(name)
                || ci.getters.contains_key(name)
                || ci.setters.contains_key(name);
            if is_inst {
                return Some(false);
            }
            let is_stat = ci.statics.iter().any(|f| f.name == name)
                || ci.static_methods.contains_key(name)
                || ci.static_getters.contains_key(name)
                || ci.static_setters.contains_key(name);
            if is_stat {
                return Some(true);
            }
            None
        };
        if let Some(cur) = &self.cur_class
            && let Some(is_static) = has_member(cur)
        {
            return Some((cur.clone(), is_static));
        }
        let unit = self.graph.unit(self.file);
        let local = unit.local_node_id(node)?;
        for kind in self.sem().nodes().ancestor_kinds(local) {
            if let oxc_ast::AstKind::Class(class) = kind
                && let Some(id) = class.id.as_ref()
                && let Some(cls) = self.a.class_scope.get(self.file as usize).and_then(|m| m.get(id.name.as_str()))
                && let Some(is_static) = has_member(cls)
            {
                return Some((cls.clone(), is_static));
            }
        }
        None
    }

    fn tc_tagged(&mut self, t: &'a TaggedTemplateExpression<'a>) -> Ty {
        // `String.raw`, the pieces as written with the values between them.
        if let Expression::StaticMemberExpression(m) = t.tag.without_parentheses()
            && m.property.name == "raw"
            && let Expression::Identifier(id) = &m.object
            && id.name == "String"
            && self.sym_of(id).is_none()
        {
            for e in &t.quasi.expressions {
                let ty = self.tc_expr(e, None);
                if matches!(ty, Ty::Void) {
                    self.err(e.span(), format!("cannot interpolate a `{}`", self.a.show(&ty)));
                }
            }
            return Ty::Str;
        }
        // `sql`SELECT ...`` where `sql` is a connection, which is bun's own
        // spelling and is the reason the API is a template rather than a
        // string: the static strings are the statement and the substitutions
        // are the values, so neither can be mistaken for the other and the
        // whole query is a constant the compiler has.
        if let Expression::Identifier(id) = t.tag.without_parentheses()
            && matches!(
                self.sym_of(id).and_then(|s| self.var_ty_of(s)).map(Ty::inner),
                Some(Ty::Sql | Ty::SqlConn)
            )
        {
            return self.tc_sql_template(t);
        }
        if let Expression::Identifier(id) = t.tag.without_parentheses()
            && !self.sym_of(id).is_some_and(|s| self.var_ty_of(s).is_some())
            && let Some(sig) = self.fn_sig(id.name.as_str()).cloned()
        {
            let Some(first) = sig.params.first() else {
                self.err(
                    t.span,
                    format!("`{}` takes no arguments, so it cannot tag a template", id.name),
                );
                return sig.ret;
            };
            if !self.compatible(&Ty::TemplateStrings, first)
                && *first != Ty::TemplateStrings
                && *first != Ty::Array(Arc::new(Ty::Str))
            {
                self.err(
                    t.span,
                    format!("a template tag takes `TemplateStringsArray` first, not `{first}`"),
                );
            }
            let rest_elem = match sig.params.last() {
                Some(Ty::Array(e)) if sig.rest => Some((**e).clone()),
                _ => None,
            };
            let fixed = if sig.rest { sig.params.len() - 1 } else { sig.params.len() };
            let n = t.quasi.expressions.len();
            if !sig.rest && n + 1 != sig.params.len() {
                self.err(
                    t.span,
                    format!(
                        "`{}` takes {} value(s), and this template has {n}",
                        id.name,
                        sig.params.len() - 1
                    ),
                );
            }
            for (i, e) in t.quasi.expressions.iter().enumerate() {
                let want =
                    if i + 1 < fixed { sig.params.get(i + 1).cloned() } else { rest_elem.clone() };
                match want {
                    Some(w) => {
                        let got = self.tc_expr(e, Some(&w));
                        self.check_assign(e.span(), &got, &w);
                    }
                    None => {
                        self.tc_expr(e, None);
                    }
                }
            }
            return sig.ret;
        }
        // Any callable value — local, imported `const`, parameter, member, or
        // callable interface (`sql<Row>`SELECT ...``).
        let callee = self.tc_expr(&t.tag, None);
        if callee == Ty::Error {
            for e in &t.quasi.expressions {
                self.tc_expr(e, None);
            }
            return Ty::Error;
        }
        let dynamic = callee == Ty::Any
            || (self.graph.unit(self.file).program.source_type.is_javascript()
                && *callee.inner() == Ty::Unknown);
        if dynamic {
            let _ = self.compatible(&Ty::TemplateStrings, &Ty::Unknown);
            for e in &t.quasi.expressions {
                let got = self.tc_expr(e, None);
                let _ = self.compatible(&got, &Ty::Unknown);
            }
            return Ty::Any;
        }
        let Ty::Fn(ft) = callee.inner().clone() else {
            for e in &t.quasi.expressions {
                self.tc_expr(e, None);
            }
            match t.tag.without_parentheses() {
                Expression::Identifier(id) => {
                    self.err(t.span, format!("`{}` is not a function", id.name));
                }
                _ => {
                    self.err(t.span, format!("`{}` is not callable", self.a.show(&callee)));
                }
            }
            return Ty::Error;
        };
        if callee.is_opt() {
            if self.graph.unit(self.file).program.source_type.is_javascript() {
                self.a.implied_present.insert(t.tag.node_id());
            } else {
                self.err(t.span, "this value may be null; narrow it before calling");
            }
        }
        if ft.construct && !ft.callable_constructor {
            for e in &t.quasi.expressions {
                self.tc_expr(e, None);
            }
            self.err(t.span, "a constructor must be invoked with `new`");
            return Ty::Error;
        }
        let total = 1 + t.quasi.expressions.len();
        let checked_ov = ft.overloads.and_then(|_| self.checked_overload(t.node_id()));
        let matched_overload = ft.overloads.and_then(|set| {
            let overloads = self.a.fn_sets.get(set as usize)?.clone();
            let fits = |o: &crate::infer::Overload| {
                o.takes(total)
                    && o.argument_type(0)
                        .is_some_and(|w| self.compatible(&Ty::TemplateStrings, &w))
            };
            checked_ov
                .and_then(|i| overloads.get(i))
                .filter(|o| fits(o))
                .cloned()
                .or_else(|| overloads.into_iter().find(|o| fits(o)))
        });
        let (check_params, check_min, check_rest, matched_ret) = match &matched_overload {
            Some(o) => (
                o.params.as_slice(),
                o.min_args,
                o.rest,
                (o.ret != ft.ret).then(|| o.ret.clone()),
            ),
            None => (ft.params.as_slice(), ft.min_args, ft.rest, None),
        };
        let rest_elem_of = |params: &[Ty], rest: bool| -> Option<Ty> {
            if !rest {
                return None;
            }
            match params.last() {
                Some(Ty::Array(e)) => Some((**e).clone()),
                Some(Ty::Any | Ty::Unknown) => Some(Ty::Unknown),
                _ => None,
            }
        };
        let fixed = if check_rest { check_params.len().saturating_sub(1) } else { check_params.len() };
        let rest_elem = rest_elem_of(check_params, check_rest);
        let ft_fixed = if ft.rest { ft.params.len().saturating_sub(1) } else { ft.params.len() };
        let ft_rest_elem = rest_elem_of(&ft.params, ft.rest);
        if !ft.any {
            if total < check_min {
                self.err(
                    t.span,
                    format!(
                        "expected at least {} value(s), found {}",
                        check_min.saturating_sub(1),
                        t.quasi.expressions.len()
                    ),
                );
            } else if !check_rest && total > check_params.len() {
                self.err(
                    t.span,
                    format!(
                        "expected at most {} value(s), found {}",
                        check_params.len().saturating_sub(1),
                        t.quasi.expressions.len()
                    ),
                );
            }
        }
        let want_first = if fixed > 0 { check_params.first().cloned() } else { rest_elem.clone() };
        if let Some(first) = &want_first
            && !self.compatible(&Ty::TemplateStrings, first)
        {
            self.err(
                t.span,
                format!("a template tag takes `TemplateStringsArray` first, not `{first}`"),
            );
        }
        let ft_first = if ft_fixed > 0 { ft.params.first() } else { ft_rest_elem.as_ref() };
        if let Some(ff) = ft_first {
            let _ = self.compatible(&Ty::TemplateStrings, ff);
        }
        for (i, e) in t.quasi.expressions.iter().enumerate() {
            let slot = i + 1;
            let want = if slot < fixed {
                check_params.get(slot).cloned()
            } else {
                rest_elem.clone()
            };
            let got = match want {
                Some(w) => {
                    let g = self.tc_expr(e, Some(&w));
                    self.check_assign(e.span(), &g, &w);
                    g
                }
                None => self.tc_expr(e, None),
            };
            let ft_want = if slot < ft_fixed { ft.params.get(slot) } else { ft_rest_elem.as_ref() };
            if let Some(fw) = ft_want {
                let _ = self.compatible(&got, fw);
            }
        }
        let ret = ft.ret.clone();
        if let Some(narrow) = matched_ret {
            self.record_narrow_result(t.node_id(), t.span, &ret, &narrow);
            return narrow;
        }
        ret
    }

    /// `sql`SELECT id, name FROM t WHERE id = ${x}``, which is one statement
    /// and one parameter and answers the rows.
    ///
    /// Every substitution is a bind, so what may be written in one is what may
    /// be bound: a number, a string, a boolean, bytes or nothing. Anything
    /// else is an error naming it, and it is worth being strict here because
    /// the alternative every other client offers is putting the value in the
    /// text.
    fn tc_sql_template(&mut self, t: &'a TaggedTemplateExpression<'a>) -> Ty {
        // The tag typed through the ordinary path, which is what records that
        // a function body reads it. Without this the connection stayed in
        // `main`'s frame, `a.captured` never naming it, and a query inside any
        // lifted body was `\`sql\` is not supported yet in the MIR builder`.
        self.tc_expr(&t.tag, None);
        let mut quasis = Vec::with_capacity(t.quasi.quasis.len());
        for q in &t.quasi.quasis {
            match q.value.cooked.as_ref() {
                Some(c) => quasis.push(c.as_str().to_string()),
                None => {
                    self.err(t.span, "this query has an escape with no cooked form");
                    return Ty::Error;
                }
            }
        }
        let mut frags = Vec::with_capacity(t.quasi.expressions.len());
        for (i, e) in t.quasi.expressions.iter().enumerate() {
            frags.push(self.tc_sql_frag(e, quasis.get(i).map_or("", String::as_str)));
        }
        let sql = crate::api::pg::template_sql(&quasis, &frags);
        // Held against postgres's own parser here rather than in
        // `src/infer/pgsql.rs`, and it has to be here: a query's text is
        // `$1` where the program wrote `${x}` and `(a, b) VALUES ($1, $2)`
        // where it wrote `${sql(o)}`, so the statement does not exist until
        // the substitutions have been typed. What the reader is shown is the
        // whole template, the mapping from postgres's cursor back into the
        // source being one a substitution breaks.
        // Each quasi's own source, so postgres's cursor lands on the word it
        // is about rather than on the whole query: `$1` is not text the
        // program wrote, so the statement maps back one piece at a time.
        let offsets = crate::api::pg::template_offsets(&quasis, &frags);
        let parts: Vec<(usize, u32)> = offsets
            .into_iter()
            .zip(t.quasi.quasis.iter().map(|q| q.span.start))
            .collect();
        let file = self.file;
        // The binder runs here as well as in `src/infer/pgsql.rs`, because a
        // query is the one statement whose text does not exist until its
        // substitutions have been typed. The catalogue it resolves against was
        // built before the typecheck, so it is the same one every `prepare`
        // saw.
        let bound = self
            .pg_parse(file, &sql, t.span, &parts)
            .and_then(|tree| self.pg_resolve(file, &tree, t.span, &parts));
        if let Some(cols) = bound
            && let Some(row) = self.pg_row_of(&cols)
        {
            return Ty::Array(Arc::new(row));
        }
        let cell = Ty::Sum(self.intern_sum(crate::api::pg::output_members()));
        let row = match crate::api::sqlite::result_columns(&sql) {
            Some(names) => {
                let fields = names
                    .into_iter()
                    .map(|name| Field { optional: false, name, ty: cell.clone(), repr: Repr::F64 })
                    .collect();
                Ty::Shape(self.intern_row(fields))
            }
            None => Ty::Dict(Arc::new(cell)),
        };
        Ty::Array(Arc::new(row))
    }

    /// One `${...}` of a query: an ordinary value, or one of bun's fragments.
    ///
    /// `sql(obj)` and `sql(xs)` are the two the *statement* has to say
    /// something about, and what it says is decided by the word the text
    /// before them ended on. Everything else is a bind and the text says `$n`.
    fn tc_sql_frag(&mut self, e: &'a Expression<'a>, before: &str) -> crate::api::pg::Frag {
        use crate::api::pg::Frag;
        let tail = crate::api::pg::tail_keyword(before);
        if let Some(inner) = self.sql_fragment_arg(e) {
            let got = self.tc_expr(inner, None);
            let shown = self.a.show(&got).to_string();
            match got.inner() {
                Ty::Shape(idx) => {
                    let keys = self.a.shapes[*idx as usize].keys.clone();
                    if keys.is_empty() {
                        self.err(e.span(), "this object has no properties to write");
                        return Frag::Bind;
                    }
                    return if tail == "SET" { Frag::Assign(keys) } else { Frag::Values(keys) };
                }
                Ty::Array(_) if tail == "IN" => return Frag::Any,
                Ty::Array(_) if tail == "NOT IN" => return Frag::NotAny,
                Ty::Array(_) => {
                    self.err(
                        e.span(),
                        "an array fragment goes after an `IN` or a `NOT IN`, which is what \
                         says it is a set of values; a bulk insert is `stmt.runMany(rows)`",
                    );
                    return Frag::Bind;
                }
                _ => {
                    self.err(
                        e.span(),
                        format!(
                            "a fragment is an object, whose properties become the columns, \
                             or an array after an `IN`; this is a {shown}"
                        ),
                    );
                    return Frag::Bind;
                }
            }
        }
        let got = self.tc_expr(e, None);
        let ok = matches!(
            got.inner(),
            Ty::Num
                | Ty::NumSet(_)
                | Ty::Bool
                | Ty::BoolLit(_)
                | Ty::Str
                | Ty::StrLit(_)
                | Ty::StrSet(_)
                | Ty::TypedArray(_)
                | Ty::Null
                | Ty::Undef
                | Ty::Error
        );
        if !ok {
            let shown = self.a.show(&got).to_string();
            self.err(
                e.span(),
                format!(
                    "a query binds a number, a string, a boolean, bytes or nothing, and \
                     this is a {shown}. An object or an array is a fragment and goes \
                     through the connection: `${{sql(o)}}`"
                ),
            );
        }
        Frag::Bind
    }

    /// The argument of a `sql(x)` written inside a query, where that is what
    /// the expression is.
    pub(super) fn sql_fragment_arg(
        &self,
        e: &'a Expression<'a>,
    ) -> Option<&'a Expression<'a>> {
        let Expression::CallExpression(c) = e.without_parentheses() else { return None };
        let Expression::Identifier(id) = &c.callee else { return None };
        if !matches!(
            self.sym_of(id).and_then(|s| self.var_ty_of(s)).map(Ty::inner),
            Some(Ty::Sql | Ty::SqlConn)
        ) {
            return None;
        }
        c.arguments.first().and_then(|a| a.as_expression())
    }

    /// The enum an expression names.
    /// What a property of the object an enum is may hold: a name, a number,
    /// or either, which a numeric enum's always is.
    pub(super) fn enum_object_value(&mut self, of: &str) -> Ty {
        let entries = self.a.enums[of].object_entries();
        let strings = entries.iter().any(|(_, v)| matches!(v, EnumVal::Str(_)));
        let numbers = entries.iter().any(|(_, v)| matches!(v, EnumVal::Num(_)));
        match (strings, numbers) {
            (true, true) => Ty::Sum(self.intern_sum(vec![Ty::Num, Ty::Str])),
            (false, true) => Ty::Num,
            _ => Ty::Str,
        }
    }

    pub(super) fn enum_value(&self, e: &Expression<'a>) -> Option<String> {
        // `ns.E`, an enum another file declares read through `import * as ns`.
        if let Expression::StaticMemberExpression(m) = e
            && let Expression::Identifier(ns) = &m.object
            && let Some(f) = self.namespace_file(ns)
        {
            return self.a.enum_scope[f as usize].get(m.property.name.as_str()).cloned();
        }
        let Expression::Identifier(id) = e else { return None };
        if self.sym_of(id).is_some_and(|s| self.var_ty_of(s).is_some()) {
            return None;
        }
        self.a.enum_scope[self.file as usize].get(id.name.as_str()).cloned()
    }

    /// The class an expression names, when it is the class itself rather than
    /// an instance of one.
    pub(super) fn class_value(&self, e: &'a Expression<'a>) -> Option<String> {
        self.a.class_value(e, self.file, |id| self.sym_of(id), |object, name| {
            let file = match object {
                Expression::Identifier(namespace) => self.namespace_file(namespace),
                _ => None,
            }
            .or_else(|| match self.module_of(object) {
                Some(Dep::File(f)) => Some(f),
                Some(Dep::Builtin(m)) => self.overlay_member(m, name),
                _ => None,
            })?;
            let export = self.exports[file as usize].get(name)?;
            export.class.clone()
                .or_else(|| self.a.ctor_values.get(&export.var?).cloned())
                .or_else(|| {
                    let g = export.generic_class.as_ref()?;
                    self.a.static_home.get(&(g.file, g.decl.node_id())).cloned()
                })
        })
    }

    /// The property name of an unbound `globalThis.<Name>` or `global.<Name>`.
    fn unbound_global_prop(&self, e: &'a Expression<'a>) -> Option<&'a str> {
        let Expression::StaticMemberExpression(m) = e.without_parentheses() else {
            return None;
        };
        let Expression::Identifier(g) = m.object.without_parentheses() else {
            return None;
        };
        (matches!(g.name.as_str(), "globalThis" | "global") && self.sym_of(g).is_none())
            .then_some(m.property.name.as_str())
    }

    /// The builtin type the right of an `instanceof` names, where it names one
    /// rather than a class. A name the program bound to a variable or a class
    /// of its own is that binding and not the builtin, which is the rule
    /// `class_value` follows for the same reason: a program's `class Server`
    /// is not `net.Server`.
    pub(super) fn builtin_value(&mut self, e: &'a Expression<'a>) -> Option<Ty> {
        let name = if let Some(prop) = self.unbound_global_prop(e) {
            prop
        } else if let Expression::StaticMemberExpression(m) = e.without_parentheses()
            && let Some(Dep::Builtin(module)) = self.module_of(&m.object)
            && crate::api::module_class(module, m.property.name.as_str())
        {
            m.property.name.as_str()
        } else if let Expression::Identifier(id) = e.without_parentheses() {
            if self.sym_of(id).is_some_and(|s| self.var_ty_of(s).is_some())
                || self.class_value(e).is_some()
            {
                return None;
            }
            id.name.as_str()
        } else {
            return None;
        };
        if name == "FormData" {
            return Some(self.formdata_ty());
        }
        crate::ty::builtin_named(name)
    }

    /// A store into a static through a class that inherits it.
    ///
    /// JavaScript makes the static an own property of the class the store
    /// went through and leaves the base's as it was, so `Sub.n = 5` and
    /// `this.n += 1` with `Sub` as `this` each give `Sub` a variable the
    /// base never sees. A class here has the slots it declares, so a store
    /// that would land on one it inherits is refused rather than written
    /// into the base's, which is the answer node does not give. A setter is
    /// not that: it runs with the class as `this`, whichever class it is.
    fn check_static_write(&mut self, class: &str, prop: &str, exact: bool, span: Span) {
        let classes = if exact { vec![class.to_string()] } else { self.a.class_values(class) };
        for k in classes {
            let Some(target) = self.a.static_target(&k, prop, true) else { continue };
            let (crate::infer::StaticTarget::Global { owner, .. }
            | crate::infer::StaticTarget::Slot { owner, .. }) = target
            else {
                continue;
            };
            if owner == k {
                continue;
            }
            let through = if exact {
                format!("`{k}` inherits the static `{prop}` from `{owner}`")
            } else {
                format!("this may be `{k}`, which inherits the static `{prop}` from `{owner}`")
            };
            self.err(
                span,
                format!(
                    "{through}, and a store through it makes `{prop}` a property of `{k}`'s own \
                     in JavaScript, leaving `{owner}.{prop}` as it was: a static written through \
                     a class that inherits it is not built, so write `{owner}.{prop}` or declare \
                     `static {prop}` on `{k}`"
                ),
            );
            return;
        }
    }

    /// What a store into a class's static takes: the field's type, or what
    /// its setter does where an accessor is all there is.
    fn tc_static_target(&mut self, class: &str, prop: &str, span: Span) -> Ty {
        if self.a.static_field(class, prop).is_none() {
            if let Some(setter) = self.a.static_accessor(class, prop, true) {
                return setter.params.first().cloned().unwrap_or(Ty::Error);
            }
            if self.a.static_accessor(class, prop, false).is_some() {
                self.err(span, format!("`{class}.{prop}` is read-only: it has no setter"));
                return Ty::Error;
            }
        }
        self.static_member_ty(class, prop, span)
    }

    pub(super) fn static_member_ty(&mut self, class: &str, prop: &str, span: Span) -> Ty {
        match self.a.static_member(class, prop) {
            Some(crate::infer::StaticMember::Field(_, f)) => return f.ty,
            Some(crate::infer::StaticMember::Getter(g)) => return g.ret,
            Some(crate::infer::StaticMember::Method(key)) => {
                if let Some(sg) = self.a.fns.get(&key).cloned() {
                    // Read rather than called, the method is what JavaScript
                    // hands back with no receiver: a body that reads `this`
                    // then throws where it does, and the variant of a body
                    // that throws there is built for instance methods only.
                    // One that reaches what its class captured takes the
                    // class the same way and has the same nothing to reach
                    // it through.
                    if sg.receiver.is_some() {
                        self.err(
                            span,
                            format!(
                                "`{class}.{prop}` takes its class as `this`, and read as a value it is \
                                 called with none: a static method that reads its class is not built \
                                 as a value yet, so call it where it is read or wrap the call in an arrow"
                            ),
                        );
                    }
                    return Ty::Fn(Arc::new(sg.as_value()));
                }
            }
            None => {}
        }
        if let Some(entry) = crate::api::find(class, prop) {
            if let Some(ty) = self.api_value_type(entry, span) { return ty; }
            // Only where the table says so. This used to fire for every member
            // it found, so a class that is also a surface reported its built
            // members as unimplemented: `Error.isError` is a line in
            // `src/api/error.rs` and no static method here, and read rather
            // than called it answered a refusal it had outgrown.
            let why = entry.lower.unbuilt(class, prop).unwrap_or_else(|| {
                // Built, and reached without a call. A builtin as a value is
                // the refusal that belongs here, and it is the one every other
                // surface gives for the same expression.
                format!("`{class}.{prop}` is not supported")
            });
            self.err(span, why);
            return (entry.ret)(&Ty::Void);
        }
        // A class's own name and the length of its constructor, which every
        // class has without declaring either.
        match prop {
            "name" => return Ty::Str,
            "length" => return Ty::Num,
            _ => {}
        }
        self.err(span, format!("`{class}` has no static `{prop}`"));
        Ty::Error
    }


    pub(super) fn global_name(&self, e: &'a Expression<'a>) -> Option<String> {
        self.a.global_name(e, |id| self.sym_of(id))
    }

    pub(super) fn prototype_surface_of(&self, e: &'a Expression<'a>) -> Option<&'static str> {
        let Expression::StaticMemberExpression(m) = e.without_parentheses() else { return None };
        if m.property.name != "prototype" {
            return None;
        }
        let Expression::Identifier(id) = m.object.without_parentheses() else { return None };
        if self.sym_of(id).is_some() {
            return None;
        }
        crate::api::surface_name(&format!("{}.prototype", id.name))
    }

    /// Which of the four shapes `delete x` was written on.
    ///
    /// The object is type-checked here rather than by the caller, so the error
    /// this produces names the property rather than the expression.
    /// `(x as any).name` or `x.name` with `x` a local holding a layout that
    /// has the name: the local and the name.
    fn deleted_off_local(&mut self, e: &'a Expression<'a>) -> Option<(SymbolId, String)> {
        let Expression::StaticMemberExpression(m) = e else { return None };
        let mut obj = m.object.without_parentheses();
        while let Expression::TSAsExpression(a) = obj {
            obj = a.expression.without_parentheses();
        }
        let Expression::Identifier(id) = obj else { return None };
        let sym = self.sym_of(id)?;
        let t = self.var_ty_of(sym).cloned()?;
        let shape = t.named_shape()?;
        // A name the layout has not got is one `any` let the program name
        // anyway: nothing to take off, and nothing to say about it.
        let name = m.property.name.as_str().to_string();
        self.deleted_members.insert((shape, name.clone()));
        Some((sym, name))
    }

    fn delete_target(&mut self, e: &'a Expression<'a>) -> DeleteTarget {
        match e {
            // `delete kept?.packages[k]` deletes where the chain reaches and
            // does nothing where it stops, so the target is the chain's last
            // link.
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::ComputedMemberExpression(m) => self.delete_computed_target(m),
                ChainElement::StaticMemberExpression(m) => self.delete_static_target(m),
                _ => DeleteTarget::Other,
            },
            Expression::ComputedMemberExpression(m) => self.delete_computed_target(m),
            Expression::StaticMemberExpression(m) => self.delete_static_target(m),
            _ => DeleteTarget::Other,
        }
    }

    fn delete_computed_target(&mut self, m: &'a ComputedMemberExpression<'a>) -> DeleteTarget {
        let obj = self.tc_expr(&m.object, None);
        if let Ty::Indexed { object, .. } = obj.peel_opt() {
            self.tc_expr(&m.expression, None);
            match object.inner() {
                Ty::Shape(si) => self.a.shapes[*si as usize].open = true,
                Ty::Class(cname) => {
                    if let Some(ci) = self.a.classes.get_mut(cname) {
                        ci.open = true;
                    }
                }
                _ => {}
            }
            return DeleteTarget::DictEntry;
        }
        // A record's entry is a property, so `delete d[k]` is the
        // operation it looks like. A map's is not, and the message
        // says which member removes one.
        if matches!(obj.inner(), Ty::Dict(_)) {
            return DeleteTarget::DictEntry;
        }
        if matches!(obj.inner(), Ty::Map(..)) {
            return DeleteTarget::MapEntry;
        }
        if let Ty::Class(c) = obj.inner().clone() {
            let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
            let open_or_idx = self.a.classes.get(&c).is_some_and(|ci| ci.open || ci.index_value.is_some());
            let proto_any = self.a.proto_parents.contains_key(&c)
                && self.checked_type(m.object.node_id()).is_some_and(|t| self.checked_is_any(t));
            if open_or_idx || is_js || proto_any {
                if let Some(ci) = self.a.classes.get_mut(&c) { ci.open = true; }
                self.tc_expr(&m.expression, None);
                return DeleteTarget::DictEntry;
            }
        }
        if self.is_any_node(m.object.node_id(), &obj)
            || matches!(obj.inner(), Ty::Any | Ty::Unknown | Ty::Described)
        {
            self.tc_expr(&m.expression, None);
            let _ = self.compatible(&obj, &Ty::Unknown);
            return DeleteTarget::DictEntry;
        }
        // A key naming one of a few properties, `delete manifest[group]`,
        // deletes whichever it names, so every one of them has to admit
        // `undefined`, as a single named one does.
        if let Ty::Shape(idx) | Ty::Iface(idx) = obj.inner()
            && let Some(names) = self.literal_key_names(&m.expression)
        {
            let shape = self.a.shapes[*idx as usize].clone();
            for name in &names {
                match shape.field(name) {
                    Some((_, f)) if f.ty.nullish().is_some_and(|n| n.undef) => {}
                    Some((_, f)) => return DeleteTarget::Fixed(name.clone(), f.ty.clone()),
                    None => return DeleteTarget::Other,
                }
            }
            self.deleted_members.extend(names.iter().map(|name| (*idx, name.clone())));
            self.record_index_key(m.expression.node_id(), IndexKey::Set(names));
            return DeleteTarget::Optional;
        }
        DeleteTarget::Other
    }

    /// A member deleted through a layout is deleted from whatever value is
    /// behind it, and a value of another layout may be: one that declares
    /// the member as always there, read through a view that makes it
    /// optional. Such a layout keeps a presence bit for the member, so that
    /// its keys, its JSON and a read through the view all find it gone.
    ///
    /// Every layout that could stand behind the one deleted through is
    /// marked, which is every one holding the members it requires. That is
    /// more than the relation recorded, and a bit in a layout that never
    /// reaches the view costs a word and decides nothing.
    pub(super) fn admit_deletions(&mut self) {
        if self.deleted_members.is_empty() {
            return;
        }
        let mut deleted: Vec<(u32, String)> = self.deleted_members.iter().cloned().collect();
        deleted.sort_unstable();
        let tuples: HashSet<u32> = self.a.tuple_shape.values().copied().collect();
        let deleted_names: HashSet<&str> = deleted.iter().map(|(_, n)| n.as_str()).collect();
        let mut by_field: HashMap<String, Vec<u32>> = HashMap::default();
        for (index, layout) in self.a.shapes.iter().enumerate() {
            let idx = index as u32;
            if tuples.contains(&idx) {
                continue;
            }
            for f in &layout.fields {
                if deleted_names.contains(f.name.as_str()) {
                    let list = by_field.entry(f.name.clone()).or_default();
                    if list.last() != Some(&idx) {
                        list.push(idx);
                    }
                }
            }
        }
        for (through, name) in deleted {
            let Some(required) = self.a.shapes.get(through as usize).map(|sh| {
                sh.fields.iter().filter(|f| !f.may_be_absent()).map(|f| f.name.clone()).collect::<Vec<_>>()
            }) else {
                continue;
            };
            let Some(candidates) = by_field.get(&name) else {
                continue;
            };
            for &index in candidates {
                let layout = &mut self.a.shapes[index as usize];
                if !required.iter().all(|r| layout.field(r).is_some()) {
                    continue;
                }
                if let Some(field) = layout.fields.iter_mut().find(|f| f.name == name)
                    && !field.may_be_absent()
                {
                    field.optional = true;
                    self.removable.push(index);
                }
            }
        }
    }

    fn delete_static_target(&mut self, m: &'a StaticMemberExpression<'a>) -> DeleteTarget {
        let obj = self.tc_expr(&m.object, None);
        let name = m.property.name.as_str();
        // An error's `stack` reads as the header wherever none is stored, so
        // the slot has no state that reads as `undefined` the way node's
        // does once it is deleted.
        if matches!(obj.inner(), Ty::Class(class) if self.a.error_stack(class, name)) {
            return DeleteTarget::Other;
        }
        // `delete record.name` is `delete record["name"]`.
        if matches!(obj.inner(), Ty::Dict(_)) {
            return DeleteTarget::DictEntry;
        }
        let fields = match obj.inner() {
            Ty::Shape(idx) | Ty::Iface(idx) => self.a.shapes.get(*idx as usize).map(|s| &s.fields),
            Ty::Class(class) => self.a.classes.get(class).map(|c| &c.fields),
            _ => None,
        };
        let Some(f) = fields.and_then(|fields| fields.iter().find(|f| f.name == name)) else {
            if let Ty::Class(c) = obj.inner().clone() {
                let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
                let open_or_idx = self.a.classes.get(&c).is_some_and(|ci| ci.open || ci.index_value.is_some());
                if open_or_idx || is_js {
                    if let Some(ci) = self.a.classes.get_mut(&c) { ci.open = true; }
                    return DeleteTarget::DictEntry;
                }
            }
            return DeleteTarget::Other;
        };
        if f.ty.nullish().is_some_and(|n| n.undef) {
            if let Ty::Shape(idx) | Ty::Iface(idx) = obj.inner() {
                self.deleted_members.insert((*idx, name.to_string()));
            }
            DeleteTarget::Optional
        } else {
            DeleteTarget::Fixed(name.to_string(), f.ty.clone())
        }
    }

    /// `super.v`, which is the base's accessor and not the base's field.
    ///
    /// A class field is an own property of the instance and `super` reaches
    /// the prototype, so `super.x` for a field is `undefined` in JavaScript
    /// whatever the field holds. TypeScript refuses it for that reason and so
    /// does this: a `number` that is actually absent is the divergence the
    /// contract exists to prevent.
    fn tc_super_member(&mut self, m: &'a StaticMemberExpression<'a>, prop: &str) -> Ty {
        let cls = match self.cur_fn.clone() {
            Some(FnKey::Method(c, _)) | Some(FnKey::Ctor(c)) => c,
            _ => {
                self.err(m.span, "`super` is only valid inside a class");
                return Ty::Error;
            }
        };
        let Some(base) = self.a.classes.get(&cls).and_then(|ci| ci.base.clone()) else {
            self.err(m.span, format!("`{cls}` has no base class"));
            return Ty::Error;
        };
        if let Some(g) = self.a.classes[&base].getters.get(prop) {
            return g.ret.clone();
        }
        if self.a.classes[&base].fields.iter().any(|f| f.name == prop) {
            self.err(
                m.span,
                format!(
                    "`super.{prop}` reaches `{base}`'s prototype, and `{prop}` is a field on the \
                     instance, so it is not there. Write `this.{prop}`, which is the same slot"
                ),
            );
            return Ty::Error;
        }
        self.err(m.span, format!("`{base}` has no readable `{prop}`"));
        Ty::Error
    }

    /// `super.v = x`: the base's setter called on this instance, never
    /// through the vtable, which is what `super` is for. A field is on the
    /// instance rather than the prototype `super` reaches, so it is refused
    /// with the spelling that writes it.
    fn tc_super_target(&mut self, m: &'a StaticMemberExpression<'a>) -> Ty {
        let prop = m.property.name.as_str();
        let cls = match self.cur_fn.clone() {
            Some(FnKey::Method(c, _)) | Some(FnKey::Ctor(c)) => c,
            _ => {
                self.err(m.span, "`super` is only valid inside a class");
                return Ty::Error;
            }
        };
        let Some(base) = self.a.classes.get(&cls).and_then(|ci| ci.base.clone()) else {
            self.err(m.span, format!("`{cls}` has no base class"));
            return Ty::Error;
        };
        if let Some(st) = self.a.classes[&base].setters.get(prop) {
            return st.params.first().cloned().unwrap_or(Ty::Num);
        }
        if self.a.classes[&base].fields.iter().any(|f| f.name == prop) {
            self.err(
                m.span,
                format!(
                    "`super.{prop}` reaches `{base}`'s prototype, and `{prop}` is a field on the \
                     instance, so it is not there. Write `this.{prop}`, which is the same slot"
                ),
            );
            return Ty::Error;
        }
        self.err(m.span, format!("`{base}` has no setter `{prop}`"));
        Ty::Error
    }

    fn check_function_property(&mut self, name: &str, span: Span) {
        // The dynamic own-property store does not contain intrinsic metadata
        // or inherited methods. Do not report those existing properties as
        // absent until their descriptors participate in this lookup.
        if crate::api::function_property_needs_descriptor(name)
        {
            self.err(span, "intrinsic function properties require their property descriptors");
        }
    }

    fn check_function_property_write(&mut self, name: &str, span: Span) {
        if crate::api::function_property_write_needs_descriptor(name)
        {
            self.err(span, "intrinsic function properties require their property descriptors");
        }
    }

    /// Preserve storage through an erased function or structural view.
    /// Dynamic properties use the receiver's shared property operations.
    fn cast_property_member(&mut self, object: &'a Expression<'a>, node: NodeId) -> Option<Ty> {
        let inner = super::cast_to_any(object)?;
        let receiver = self.tc_expr(inner, None);
        if !matches!(receiver.inner(), Ty::Fn(_) | Ty::Iface(_) | Ty::Shape(_)) { return None; }
        // Views are settled after all bodies have been checked. Accept the
        // erased contract now; lowering uses that final storage decision.
        self.a.cast_reads.insert(node);
        Some(receiver)
    }

    fn tc_static_member(&mut self, m: &'a StaticMemberExpression<'a>) -> Ty {
        self.tc_static_member_with_hint(m, None)
    }

    fn tc_static_member_with_hint(&mut self, m: &'a StaticMemberExpression<'a>, hint: Option<&Ty>) -> Ty {
        let prop = m.property.name.as_str().to_string();
        if let Some(receiver) = self.cast_property_member(&m.object, m.node_id()) {
            if matches!(receiver.inner(), Ty::Fn(_)) { self.check_function_property(&prop, m.span); }
            return Ty::Any;
        }
        // `globalThis.x`, where `x` is a global the program declared. Read
        // before the object is typed, `globalThis` not being a value here: it
        // is the same slot the bare name reads and the two cannot disagree.
        if let Some(t) = self.ext_global_ty(&m.object, &prop) {
            return t;
        }
        // `globalThis.Array` is the value the bare `Array` is, unless a
        // function value is expected and `globalThis` exposes a callable value
        // lowering for it (e.g. `globalThis.String`, `globalThis.Number`).
        if let Expression::Identifier(g) = m.object.without_parentheses()
            && matches!(g.name.as_str(), "globalThis" | "global")
            && self.sym_of(g).is_none()
            && !(matches!(hint.map(Ty::inner), Some(Ty::Fn(_)))
                && crate::api::find("globalThis", &prop).is_some_and(|m| m.has_value()))
            && let Some(module) = crate::infer::global_module(&prop)
                .or_else(|| crate::api::surface_name(&prop))
                .or_else(|| crate::ty::builtin_ctor_name(&prop))
        {
            return Ty::Module(Dep::Builtin(module));
        }
        if is_import_meta(&m.object) {
            if self.graph.unit(self.file).meta(&prop).is_none() {
                self.err(m.span, format!("`import.meta.{prop}` is not supported"));
            }
            return Ty::Str;
        }
        if matches!(&m.object, Expression::Super(_)) {
            return self.tc_super_member(m, &prop);
        }
        if self.a.cjs_units.contains(&self.file)
            && let Expression::Identifier(id) = m.object.without_parentheses()
            && self.sym_of(id).is_none()
        {
            if id.name == "module" && prop == "exports" {
                return Ty::Bool;
            }
            if id.name == "exports" {
                return Ty::Any;
            }
        }
        if let Some(dep) = self.module_of(&m.object) {
            for id in [m.object.node_id(), m.object.without_parentheses().node_id()] {
                let has_ty = (self.scope != 0 && self.a.scoped_ty.contains_key(&(self.scope, id)))
                    || self.a.ty.contains_key(&id);
                if !has_ty {
                    self.set_ty(id, Ty::Module(dep));
                }
            }
            if let Dep::File(f) = dep
                && hint.is_some()
            {
                let target = self.exports[f as usize].get(&prop).map(|e| {
                    let direct = (e.var.is_none() && e.func.is_none())
                        .then(|| e.generic_fn.clone())
                        .flatten();
                    (direct, e.var)
                });
                if let Some((direct, var_sym)) = target {
                    let g = direct.or_else(|| {
                        matches!(hint.map(Ty::inner), Some(Ty::Fn(f)) if !f.any)
                            .then_some(var_sym)
                            .flatten()
                            .and_then(|sym| self.generic_alias_of(sym).map(|(g, _)| g))
                    });
                    if let Some(g) = g
                        && let Some(t) = self.generic_value_with_hint(&g, m.node_id(), hint)
                    {
                        return t;
                    }
                }
            }
            return self.module_member_ty(dep, &prop, m.span, m.node_id());
        }
        // A namespace inside a module: `os.constants.signals.SIGINT` is a
        // property of the surface the first three names reach, and the table
        // is what says whether that surface exists.
        if self.global_name(&m.object).is_none() && let Some(ns) = self.namespace_of(&m.object) {
            if crate::api::surface_name(&format!("{ns}.{prop}")).is_some() {
                self.err(m.span, format!("`{ns}.{prop}` is a namespace rather than a value"));
                return Ty::Error;
            }
            return self.module_member_ty(Dep::Builtin(ns), &prop, m.span, m.node_id());
        }
        if let Some(e) = self.enum_value(&m.object) {
            let info = self.a.enums[&e].clone();
            return match info.value(&prop) {
                Some(EnumVal::Num(_)) => Ty::Num,
                Some(EnumVal::Str(_)) => Ty::Str,
                None => {
                    self.err(m.span, format!("`{e}` has no member `{prop}`"));
                    Ty::Error
                }
            };
        }
        if let Some(c) = self.class_value(&m.object) {
            return self.static_member_ty(&c, &prop, m.span);
        }
        if let Some(surface) = self.prototype_surface_of(&m.object)
            && let Some(ty) = crate::api::find(surface, &prop).and_then(|member| self.api_value_type(member, m.span))
        {
            return ty;
        }
        if let Some(g) = self.global_name(&m.object) {
            if let Some(ty) = crate::api::find(&g, &prop).and_then(|member| self.api_value_type(member, m.span)) {
                return ty;
            }
            if prop == "prototype"
                && let Some(s) = crate::api::surface_name(&format!("{g}.prototype"))
            {
                return Ty::Module(Dep::Builtin(s));
            }
            if g == "Math" || g == "Number" {
                if crate::api::numeric_constant(&g, &prop).is_some() { return Ty::Num; }
                self.err(m.span, format!("`{g}.{prop}` is not supported"));
                return Ty::Error;
            }
            // A property on a surface the table names, which is what
            // `Int32Array.BYTES_PER_ELEMENT` is. The call half of this has
            // been here since `Math`; the read half had not, so a static that
            // is a value rather than a function was "not defined".
            if crate::api::has_surface(&g)
                && let Some(t) = self.api_property_ty(&g, &prop)
            {
                return t;
            }
        }
        // In JS units, reading an undeclared property off `globalThis`
        // (e.g. `globalThis.__PIXI_APP_INIT__` or absent browser globals)
        // yields `undefined`, matching Node.
        if let Expression::Identifier(g) = &m.object
            && g.name == "globalThis"
            && self.sym_of(g).is_none()
            && self.graph.unit(self.file).program.source_type.is_javascript()
            && !crate::api::globalthis::NODE_GLOBALS.contains(&prop.as_str())
            && crate::api::surface_name(&prop).is_none()
        {
            return Ty::Undef;
        }
        let obj = self.tc_expr(&m.object, None);
        let obj = self.never_object(&m.object, obj);
        if obj == Ty::Never {
            return Ty::Never;
        }
        let obj = self.read_through(&m.object, obj, m.optional, m.span, "`?.`, `!`, or narrow it");
        if prop == "port" && let Some(t) = self.worklet_port(m, &obj) {
            return t;
        }
        if let Ty::Module(dep) = obj.inner() {
            return self.module_member_ty(*dep, &prop, m.span, m.node_id());
        }
        // A name the layout does not declare, on a type that takes any key
        // beside what it declares, is that key's value where there is one.
        if let Ty::Indexed { value, .. } = &obj
            && self.a.data_member(obj.inner(), &prop).is_none()
            && self.a.bound_method(obj.inner(), &prop).is_none()
        {
            self.compatible(value, &Ty::Unknown);
            self.compatible(obj.inner(), &Ty::Unknown);
            self.a.indexed_reads.insert(m.node_id());
            return (**value).clone().opt();
        }
        // In JS units, `as SubInterface` casts are erased; reading a subtype
        // property on a structural interface view (`Instruction`, `BindResource`)
        // dispatches dynamically through `view_property_get`.
        if let Some(si) = match obj.inner() {
            Ty::Iface(si) => Some(*si),
            Ty::Shape(si)
                if !self.a.union_shapes.contains(si)
                    && !self.a.shapes[*si as usize].null_proto =>
            {
                Some(*si)
            }
            _ => None,
        } && self.graph.unit(self.file).program.source_type.is_javascript()
            && self.a.shapes[si as usize].field(&prop).is_none()
            && crate::api::property_on(obj.inner(), &prop).is_none()
            && crate::api::method(obj.inner(), &prop).is_none()
        {
            self.viewed.borrow_mut().insert(si);
            self.boxed.borrow_mut().insert(Ty::Iface(si));
            self.a.cast_reads.insert(m.node_id());
            return Ty::Any;
        }
        // In JS units, reading a property off `unknown` (e.g. a `.d.ts` `unknown`
        // parameter or erased cast) uses the same tagged `TsUnknown` runtime box
        // as `any` and dispatches via `described_member_read`.
        if matches!(obj.inner(), Ty::Unknown)
            && self.graph.unit(self.file).program.source_type.is_javascript()
        {
            self.a.any_reads.insert(m.node_id());
            self.box_described_method(&prop);
            return Ty::Any;
        }
        // What the member is where the chain reaches it, on the value that
        // is there; the chain's own `undefined` is added once, at its root.
        let mark = self.error_mark();
        let t = self.tc_member_at(obj.inner().clone(), &prop, m.span, Some((m.node_id(), m.object.node_id(), None)));
        // A name a record's interface declares narrower than the record's
        // values, `req.headers.host` among `IncomingHttpHeaders`' strings and
        // arrays, reads as what the name declares.
        if let Ty::Dict(v) = obj.inner()
            && let Some(named) = self.checked_lowered(m.node_id(), m.span)
            && named.inner() != v.inner()
            && self.a.value_within(named.inner(), v.inner())
        {
            return named;
        }
        // `JSON.parse(text).name`: `any` to `tsc`, an `unknown` here, and a
        // property no rule reads off one is whatever the value holds under
        // the name.
        if self.error_mark() != mark
            && !self.reason_probe
            && (obj == Ty::Any
                || (*obj.inner() == Ty::Unknown
                    && self.checked_type(m.object.node_id()).is_some_and(|t| self.checked_is_any(t))))
        {
            self.rollback_errors(mark);
            let _ = self.compatible(&obj, &Ty::Unknown);
            self.a.any_reads.insert(m.node_id());
            self.box_described_method(&prop);
            return if obj == Ty::Any { Ty::Any } else { Ty::Unknown };
        }
        t
    }

    /// The name a computed key names, where it names one, and the key's type
    /// either way.
    ///
    /// The name comes from the syntax where it is written as one and from the
    /// index's type otherwise. Both are needed: a string literal expression
    /// widens to `string` on its own, so the syntax is what carries `o["a"]`,
    /// while the type is what carries the `k` of `get<T, K extends keyof
    /// T>(o, k)`, where the literal was settled at the call site. No hint,
    /// because `Ty::Str` as the expectation is exactly the widening this is
    /// trying to avoid. What the builder reads back is recorded here: by then
    /// `erase_literal_types` has turned every `StrLit` into `string`, so the
    /// name has to be kept rather than re-derived.
    /// The names a key may be, where it is a string drawn from a set the
    /// program wrote: the check stage keeps `on ? "on" : "off"` as the two
    /// literals, where infer reads a conditional as the string it is.
    pub(super) fn literal_key_names(&mut self, key: &'a Expression<'a>) -> Option<Vec<String>> {
        let k = self.tc_expr(key, None);
        let k = match k.inner() {
            Ty::Str => self.checked_type(key.node_id()).and_then(|t| self.lower(key.span(), t).ok()).unwrap_or(k),
            _ => k,
        };
        match k.inner() {
            Ty::StrSet(names) => Some(names.clone()),
            Ty::StrLit(name) => Some(vec![name.clone()]),
            _ => None,
        }
    }

    fn keyed_name(&mut self, key: &'a Expression<'a>) -> (Ty, Option<String>) {
        let written = self.written_key(key);
        let k = self.tc_expr(key, None);
        let named = written.or_else(|| match k.inner() {
            Ty::StrLit(s) | Ty::UniqueSym(s) => Some(s.clone()),
            Ty::NumSet(values) if values.len() == 1 => Some(values[0].to_string()),
            _ => None,
        });
        if let Some(name) = &named {
            self.set_index_key(key.node_id(), name.clone());
        }
        (k, named)
    }

    fn tc_computed_member(
        &mut self,
        m: &'a ComputedMemberExpression<'a>,
        node: NodeId,
    ) -> Ty {
        // `os.constants.signals[signal]`: a namespace of constants read by a
        // key known as the program runs, which answers the constant the key
        // names, or `undefined` for a name it does not have.
        if let Expression::StaticMemberExpression(inner) = m.object.without_parentheses()
            && self.global_name(&inner.object).is_none()
            && let Some(ns) = self.namespace_of(&inner.object)
            && let Some(surface) = crate::api::surface_name(&format!("{ns}.{}", inner.property.name))
        {
            let members: Vec<&'static crate::api::Member> =
                crate::api::members_of(surface).into_iter().filter(|member| member.is_property).collect();
            let k = self.tc_expr(&m.expression, Some(&Ty::Str));
            let (names, exhaustive): (Vec<String>, bool) = match k.inner() {
                Ty::StrLit(s) => (vec![s.clone()], true),
                Ty::StrSet(set) => {
                    // A union of platform names (e.g. `NodeJS.Signals`) may
                    // include names absent on the target OS alongside names
                    // that are present: where at least one name exists on the
                    // surface, absent names yield `undefined` at runtime.
                    let all_present = set.iter().all(|n| members.iter().any(|member| member.name == n.as_str()));
                    let any_present = set.iter().any(|n| members.iter().any(|member| member.name == n.as_str()));
                    (set.clone(), all_present || !any_present)
                }
                Ty::Str => (members.iter().map(|member| member.name.to_string()).collect(), false),
                other => {
                    self.err(m.expression.span(), format!("`{surface}` is read by a name, and this is a `{}`", self.a.show(other)));
                    return Ty::Error;
                }
            };
            let mut parts = UnionParts::default();
            for name in &names {
                let Some(member) = members.iter().find(|member| member.name == name.as_str()) else {
                    if exhaustive {
                        self.err(m.span, format!("`{surface}` has no `{name}`"));
                    }
                    continue;
                };
                self.collect_member((member.ret)(&Ty::Void), &mut parts);
            }
            let t = self.assemble_union(m.span, parts);
            let names: Vec<String> = names.into_iter().filter(|n| members.iter().any(|member| member.name == n.as_str())).collect();
            self.a.namespace_index.insert(node, (surface, names, exhaustive));
            return if exhaustive { t } else { t.opt() };
        }
        if let Some(receiver) = self.cast_property_member(&m.object, node) {
            let (_, name) = self.keyed_name(&m.expression);
            if let Some(name) = name {
                if matches!(receiver.inner(), Ty::Fn(_)) { self.check_function_property(&name, m.span); }
            } else { self.err(m.span, "this property operation needs a known key"); }
            return Ty::Unknown;
        }
        if let Some(e) = self.enum_value(&m.object) {
            let info = self.a.enums[&e].clone();
            if let Some(name) = string_literal(&m.expression) {
                return match info.value(&name) {
                    Some(EnumVal::Num(_)) => Ty::Num,
                    Some(EnumVal::Str(_)) => Ty::Str,
                    None => {
                        self.err(m.span, format!("`{e}` has no member `{name}`"));
                        Ty::Error
                    }
                };
            }
            // The reverse lookup, which every numeric member has.
            if !info.members.iter().any(|(_, v)| matches!(v, EnumVal::Num(_))) {
                self.err(
                    m.span,
                    format!("`{e}` has no reverse lookup: none of its members is a number"),
                );
                return Ty::Str;
            }
            self.tc_expr(&m.expression, Some(&Ty::Num));
            return Ty::Str;
        }
        // `(x as any)[k]`: the cast tells `tsc` to stop looking and changes
        // nothing about the value, so where `x` has a member under the name
        // `k` spells, the read is that member's. `Data.Error.toJSON` reads
        // the arguments it hid on the instance this way.
        if let Some(inner) = crate::infer::cast_to_any(&m.object)
            && let Some(name) = self.written_key(&m.expression)
        {
            let quiet = std::mem::replace(&mut self.quiet, true);
            let t = self.tc_expr(inner, None);
            self.quiet = quiet;
            let has = match t.inner() {
                Ty::Class(c) => self.a.classes.get(c).is_some_and(|ci| ci.field(&name).is_some()),
                Ty::Shape(i) | Ty::Iface(i) => self.a.shapes[*i as usize].field(&name).is_some(),
                _ => false,
            };
            if has {
                let t = self.tc_expr(inner, None);
                self.tc_expr(&m.expression, None);
                self.set_index_key(m.expression.node_id(), name.clone());
                self.a.cast_reads.insert(node);
                return self.tc_member_of(t.inner().clone(), &name, m.span);
            }
        }
        // Builtin constructors without a static API table (`Set`, `SharedArrayBuffer`, etc.)
        // still expose `[Symbol.species]` and `[Symbol.hasInstance]`.
        if let Expression::Identifier(id) = m.object.without_parentheses()
            && self.sym_of(id).is_none()
            && crate::api::surface_name(id.name.as_str()).is_none()
            && let Some(sym) = well_known_symbol_prop(&m.expression)
            && let Some(ctor) = crate::ty::builtin_ctor_name(id.name.as_str())
        {
            if sym == "species" && crate::ty::builtin_has_species(ctor) {
                self.tc_expr(&m.expression, None);
                return Ty::Module(Dep::Builtin(ctor));
            }
            if sym == "hasInstance" {
                self.tc_expr(&m.expression, None);
                return Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::Unknown], Ty::Bool)));
            }
        }
        // Generic class constructor `[Symbol.hasInstance]` (e.g. `Channel[Symbol.hasInstance]`
        // where `Channel<T>` has no static home yet): record the generic class declaration
        // so the builder checks all instantiations, matching `x instanceof Channel`.
        if well_known_symbol_prop(&m.expression) == Some("hasInstance")
            && let Some(g) = self.generic_class_value(&m.object)
        {
            self.tc_expr(&m.expression, None);
            self.a.instanceof_generic.insert((self.scope, node), (g.file, g.decl.node_id()));
            return Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::Unknown], Ty::Bool)));
        }
        let obj = self.tc_expr(&m.object, None);
        // `(handler as any)[COMPOSED_HANDLER]` over a value holding one of
        // several functions: a property of whichever closure it is, which
        // every closure can carry.
        if let Expression::TSAsExpression(a) = m.object.without_parentheses()
            && matches!(a.type_annotation, TSType::TSAnyKeyword(_))
            && self.ty_at_opt(a.expression.node_id()).is_some_and(|t| self.fn_sum_members(&t).is_some())
            && let (_, Some(name)) = self.keyed_name(&m.expression)
        {
            self.a.function_any_keys.insert(m.node_id(), name);
            return Ty::Unknown;
        }
        let obj = self.never_object(&m.object, obj);
        if obj == Ty::Never {
            self.tc_expr(&m.expression, None);
            return Ty::Never;
        }
        let obj = self.read_through(&m.object, obj, m.optional, m.span, "`?.`, `!`, or narrow it");
        // A record is keyed by strings, so the index is one and the answer may
        // be missing.
        //
        // `--unchecked-index` does not reach here, and the reason is not the
        // one `noUncheckedIndexedAccess` gives. An array read past its end is
        // still memory; a record read that misses is the null pointer, so
        // typing it as present folds the `??` away and the next use walks it.
        // `tsc` is unsound about exactly this and JavaScript catches it at run
        // time with a `TypeError`; here it is a segfault, and making it throw
        // instead is a null test on every record read. So the miss stays in
        // the type, and the flag saying otherwise for an array is the flag
        // being true about arrays.
        if let Ty::Dict(v) = obj.inner() {
            let v = (**v).clone();
            let k = self.tc_expr(&m.expression, Some(&Ty::Str));
            let key_ok = self.is_record_key(&k)
                || self.is_any_node(m.expression.node_id(), &k)
                || self.checked_is_property_key(m.expression.node_id());
            if !key_ok {
                self.err(
                    m.expression.span(),
                    format!("a record's key is a string, number, or symbol, found `{k}`"),
                );
            }
            let proven = (self.unchecked_index && !self.tests_presence(node) && !self.binds_tested(node))
                || self.a.unchecked.contains(&node);
            if self.unchecked_index && !proven {
                self.read_absent.insert(node);
            }
            return if proven && v != Ty::Never { v } else { v.opt() };
        }
        // The same over a union of records, which `tsc` reads as the union of
        // what each member answers. Every one of them is a map at run time and
        // the lookup is the same call, so what the tag decides is only the type
        // the value comes back at; the answer is those joined, and the builder
        // switches on the tag to apply the right one.
        if let Ty::Sum(u) = obj.inner() {
            let members = self.a.sums[*u as usize].members.clone();
            // The described box is not one of the records. What it holds
            // answers the key as that type would held alone, an `unknown`,
            // so it adds nothing to the type; leaving it out here is what lets
            // `object` be indexed at all. Without it a `typeof v === "object"`
            // narrowing in a program that boxes anything anywhere answered a
            // type nobody could read a key off.
            let vals: Option<Vec<Ty>> = members
                .iter()
                .filter(|mem| **mem != Ty::Described)
                .map(|mem| match mem {
                    Ty::Dict(v) => Some((**v).clone()),
                    _ => None,
                })
                .collect();
            if let Some(vals) = vals.filter(|v| !v.is_empty()) {
                if members.contains(&Ty::Described) {
                    self.a.described_reads.insert(m.node_id());
                }
                let k = self.tc_expr(&m.expression, Some(&Ty::Str));
                let key_ok = self.is_record_key(&k)
                    || self.is_any_node(m.expression.node_id(), &k)
                    || self.checked_is_property_key(m.expression.node_id());
                if !key_ok {
                    self.err(
                        m.expression.span(),
                        format!("a record's key is a string, number, or symbol, found `{k}`"),
                    );
                }
                let first = vals[0].clone();
                let joined = if vals.iter().all(|v| *v == first) {
                    first
                } else {
                    // Joined as a union is, so a member that is itself a
                    // union, the record of either's, gives its members.
                    let mut parts = UnionParts::default();
                    for v in vals {
                        self.collect_member(v, &mut parts);
                    }
                    self.assemble_union(m.span, parts)
                };
                return joined.opt();
            }
        }
        // A union of records and layouts read at a key the type names: what
        // each member holds there, joined. The key at run time is whatever
        // the program has, a cast having said which names it may be, so the
        // builder switches on the tag and compares the key against each
        // layout's fields rather than loading one by name.
        if let Ty::Sum(u) = obj.inner()
            && self.a.sums[*u as usize].members.iter().all(|mem| {
                matches!(
                    mem,
                    Ty::Dict(_) | Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Indexed { .. }
                )
            })
            && self.a.sums[*u as usize].members.iter().any(|mem| !matches!(mem, Ty::Dict(_)))
        {
            let members = self.a.sums[*u as usize].members.clone();
            let (k, named) = self.keyed_name(&m.expression);
            if let Some(name) = &named
                && !members.iter().any(|mem| matches!(mem, Ty::Dict(_) | Ty::Indexed { .. }))
                && !matches!(
                    m.expression.without_parentheses(),
                    Expression::TSAsExpression(a) if !is_const_assertion(&a.type_annotation)
                )
            {
                return self.tc_member_at(
                    obj.inner().clone(),
                    name,
                    m.span,
                    Some((m.node_id(), m.object.node_id(), Some(m.expression.node_id()))),
                );
            }
            let names: Vec<String> = match (named, k.inner()) {
                (Some(name), _) => vec![name],
                (None, Ty::StrSet(names)) => names.clone(),
                _ => Vec::new(),
            };
            let all_indexed = members
                .iter()
                .all(|mem| matches!(mem, Ty::Dict(_) | Ty::Indexed { .. }));
            let arbitrary_key = all_indexed
                && (self.is_record_key(&k)
                    || self.is_any_node(m.expression.node_id(), &k)
                    || self.checked_is_property_key(m.expression.node_id()));
            if !names.is_empty() || arbitrary_key {
                // Every field a layout has, and not only the names the type
                // allows: the key is the program's at run time and may be any
                // of them, so each is what the read may answer.
                let mut parts = UnionParts::default();
                for mem in &members {
                    match mem {
                        Ty::Dict(v) => self.collect_member((**v).clone().opt(), &mut parts),
                        Ty::Indexed { object, value } => {
                            let _ = self.compatible(value, &Ty::Unknown);
                            let owner = match object.inner() {
                                Ty::Class(c) => Some(crate::mir::FieldOwner::Class(c.clone())),
                                Ty::Shape(i) | Ty::Iface(i) => Some(crate::mir::FieldOwner::Shape(*i)),
                                _ => None,
                            };
                            if let Some(owner) = owner {
                                let held: Vec<Ty> =
                                    self.a.member_fields(&owner).iter().map(|f| f.ty.clone()).collect();
                                for t in held {
                                    self.collect_member(t, &mut parts);
                                }
                            }
                            self.collect_member((**value).clone().opt(), &mut parts);
                        }
                        _ => {
                            let owner = match mem {
                                Ty::Class(c) => crate::mir::FieldOwner::Class(c.clone()),
                                Ty::Shape(i) | Ty::Iface(i) => crate::mir::FieldOwner::Shape(*i),
                                _ => unreachable!("every member is a record or a layout"),
                            };
                            let held: Vec<Ty> = self.a.member_fields(&owner).iter().map(|f| f.ty.clone()).collect();
                            for t in held {
                                self.collect_member(t, &mut parts);
                            }
                            self.collect_member(Ty::Undef, &mut parts);
                        }
                    }
                }
                self.a.keyed_unions.insert(m.node_id());
                return self.assemble_union(m.span, parts);
            }
            // In JS units, dynamic string indexing on a union of layouts/records/classes
            // (`definedProps(obj)` with a union of options shapes) boxes to `unknown`
            // and dispatches through `property_getter`.
            if self.graph.unit(self.file).program.source_type.is_javascript()
                && (matches!(k.inner(), Ty::Str | Ty::Any | Ty::Unknown) || k.is_num())
                && self.compatible(&obj, &Ty::Unknown)
            {
                self.a.described_reads.insert(m.node_id());
                return Ty::Any;
            }
        }
        // In JS units, dynamic string indexing on a broader union (`ColorSource`
        // in `Color._isSourceEqual`: `value1[key]`) boxes to `unknown` and reads
        // via `property_getter`, leaving numeric array-union indexing to the
        // sequence path below.
        if let Ty::Sum(_) = obj.inner()
            && self.graph.unit(self.file).program.source_type.is_javascript()
        {
            let k = self.tc_expr(&m.expression, None);
            if matches!(k.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Any | Ty::Unknown)
                && self.compatible(&obj, &Ty::Unknown)
            {
                self.a.described_reads.insert(m.node_id());
                return Ty::Any;
            }
        }
        // `hasProperty(u, k)` / `k in u` / `Record` over `{}` (`non_nullish_members`
        // or `object_members`): when `crates/checker`'s narrowed type for `m.object`
        // permits indexing by `m.expression`, box to `unknown` and dispatch through
        // `property_getter`.
        if let Ty::Sum(u) = obj.inner()
            && self.a.sums[*u as usize].members.contains(&Ty::Described)
            && self.checked_permits_index(m.object.node_id(), m.expression.node_id())
            && self.compatible(&obj, &Ty::Unknown)
        {
            let _ = self.tc_expr(&m.expression, None);
            self.a.described_reads.insert(m.node_id());
            return Ty::Unknown;
        }
        // `process[to]` with `to: "stdout" | "stderr"`: each member the key
        // may name, which the builder reads by comparing the key.
        if let Ty::Module(dep) = obj.inner().clone() {
            if let Dep::Builtin(mod_name) = dep
                && let Some(sym) = well_known_symbol_prop(&m.expression)
            {
                if sym == "species" && crate::ty::builtin_has_species(mod_name) {
                    self.tc_expr(&m.expression, None);
                    return Ty::Module(dep);
                }
                if sym == "hasInstance"
                    && (crate::ty::builtin_ctor_instance(mod_name).is_some()
                        || matches!(mod_name, "Array" | "String" | "Number" | "Boolean"))
                {
                    self.tc_expr(&m.expression, None);
                    return Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::Unknown], Ty::Bool)));
                }
            }
            let (k, named) = self.keyed_name(&m.expression);
            if let Some(name) = named {
                if let Dep::Builtin(mod_name) = dep
                    && name == super::decl::TO_STRING_TAG
                    && crate::ty::builtin_module_to_string_tag(mod_name).is_some()
                {
                    return Ty::Str;
                }
                return self.module_member_ty(dep, &name, m.span, m.node_id());
            }
            if let Ty::StrSet(names) = k.inner().clone() {
                self.record_index_key(m.expression.node_id(), IndexKey::Set(names.clone()));
                let mut members = UnionParts::default();
                for name in names {
                    let ty = self.module_member_ty(dep, &name, m.span, m.node_id());
                    self.collect_member(ty, &mut members);
                }
                return self.assemble_union(m.span, members);
            }
            self.err(m.span, format!("indexing `{}` needs a key known here, found `{}`", self.a.show(&obj), self.a.show(&k)));
            return Ty::Error;
        }
        // Literal-keyed computed reads on a `Ty::Sum` (e.g. `this[args]` where
        // `args` is a `StrLit` or `UniqueSym`): route to `tc_member_at` without
        // disturbing numeric sequence-union indexing.
        if matches!(obj.inner(), Ty::Sum(_)) {
            let written = string_literal(&m.expression);
            let k = self.tc_expr(&m.expression, None);
            let named = written.or_else(|| match k.inner() {
                Ty::StrLit(s) | Ty::UniqueSym(s) => Some(s.clone()),
                _ => None,
            });
            if let Some(name) = named {
                self.set_index_key(m.expression.node_id(), name.clone());
                return self.tc_member_at(
                    obj.inner().clone(),
                    &name,
                    m.span,
                    Some((m.node_id(), m.object.node_id(), Some(m.expression.node_id()))),
                );
            }
        }
        // `o[k]` where `k` is a key known at compile time: the same field a
        // dot would have named. This is what makes
        // `get<T, K extends keyof T>(o: T, k: K): T[K]` answer one field's
        // type rather than failing to index the layout, and the key stays a
        // literal to be read here because `literal_constraint` declined to
        // widen it at the call site.
        if matches!(obj.inner(), Ty::Shape(_) | Ty::Class(_) | Ty::Iface(_) | Ty::Fn(_) | Ty::Union(_)) {
            // The key comes from the syntax where it is written as one and
            // from the index's type otherwise. Both are needed: a string
            // literal expression widens to `string` on its own, so the syntax
            // is what carries `o["a"]`, while the type is what carries the `k`
            // of `get<T, K extends keyof T>(o, k)`, where the literal was
            // settled at the call site. `index_on` reads the pair back the
            // same way round.
            //
            // No hint, because `Ty::Str` as the expectation is exactly the
            // widening this is trying to avoid.
            let (k, named) = self.keyed_name(&m.expression);
            if let Ty::Indexed { value, .. } = &obj {
                let declared = match (&named, k.inner()) {
                    (Some(name), _) => self.a.data_member(obj.inner(), name).is_some(),
                    (_, Ty::StrSet(names)) => names.iter().all(|name| self.a.data_member(obj.inner(), name).is_some()),
                    _ => false,
                };
                if !declared && (k.is_num() || matches!(k.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))) {
                    self.compatible(value, &Ty::Unknown);
                    return (**value).clone().opt();
                }
            }
            if let Some(name) = named {
                return self.tc_member_at(
                    obj.inner().clone(),
                    &name,
                    m.span,
                    Some((m.node_id(), m.object.node_id(), Some(m.expression.node_id()))),
                );
            }
            // In JS units, indexing a class instance by a dynamic string/any key
            // (e.g. `this[name]` in `AbstractRenderer._addSystem` or
            // `renderer[instruction.renderPipeId]`) opens the class for dynamic
            // property reads via `property_getter`.
            if let Ty::Class(cname) = obj.inner().clone()
                && self.graph.unit(self.file).program.source_type.is_javascript()
                && matches!(k.inner(), Ty::Str | Ty::Any | Ty::Unknown)
            {
                if let Some(ci) = self.a.classes.get_mut(&cname) {
                    ci.open = true;
                }
                self.box_class_property_members(&cname);
                return Ty::Any;
            }
            // In JS units, indexing an interface view (or named TS interface) by a
            // dynamic string/any key (e.g. `renderPipes[renderable.renderPipeId]`)
            // promotes the interface to a witness view and dispatches through
            // `view_index_get` onto the underlying object's full property set.
            let named_iface = match obj.inner() {
                Ty::Iface(si) => Some(*si),
                Ty::Shape(si)
                    if self.a.shapes[*si as usize].iface
                        || self.a.shapes[*si as usize].name.is_some()
                        || self.a.shapes[*si as usize].fields.is_empty() =>
                {
                    Some(*si)
                }
                _ => None,
            };
            if let Some(si) = named_iface
                && self.graph.unit(self.file).program.source_type.is_javascript()
                && (matches!(k.inner(), Ty::Str | Ty::Any | Ty::Unknown) || k.is_num())
            {
                self.viewed.borrow_mut().insert(si);
                self.boxed.borrow_mut().insert(Ty::Iface(si));
                self.a.cast_reads.insert(m.node_id());
                return Ty::Any;
            }
            // An object literal's type read at a `string` or `number`, which `tsc`
            // takes without an index signature and answers with what any field
            // holds or `undefined`: `({ _: "/", "-": "+" })[m] ?? m` or
            // `({ 400: "Bad Request" })[code]`. In untyped JS files, named lookup
            // tables (`const MAP = { grad: 0.9, ... }; MAP[unit]`) follow the
            // same rule.
            if let Ty::Shape(shape) = obj.inner()
                && (matches!(k.inner(), Ty::Str | Ty::Any | Ty::Unknown) || k.is_num())
                && !self.a.shapes[*shape as usize].fields.is_empty()
                && (matches!(m.object.without_parentheses(), Expression::ObjectExpression(_))
                    || self.graph.unit(self.file).program.source_type.is_javascript())
            {
                let fields = self.a.shapes[*shape as usize].fields.clone();
                let names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
                self.record_index_key(m.expression.node_id(), IndexKey::Fields(names));
                let mut members = UnionParts::default();
                for f in &fields {
                    self.collect_member(f.ty.clone(), &mut members);
                }
                self.collect_member(Ty::Undef, &mut members);
                let out = self.assemble_union(m.span, members);
                for f in &fields {
                    self.compatible(&f.ty, &out);
                }
                return out;
            }
            if let Ty::StrSet(names) = k.inner().clone() {
                if let Ty::Class(cname) = obj.inner().clone()
                    && self.graph.unit(self.file).program.source_type.is_javascript()
                    && names.iter().any(|n| {
                        self.a.data_member(&obj, n).is_none()
                            && self.a.bound_method(&obj, n).is_none()
                    })
                {
                    if let Some(ci) = self.a.classes.get_mut(&cname) {
                        ci.open = true;
                    }
                    self.box_class_property_members(&cname);
                    return Ty::Any;
                }
                // In JS units, indexing a lookup-table shape with a broader union
                // of string literals (e.g. `blendModeIds[value] || 0`) yields
                // `undefined` for keys absent from the table.
                if let Ty::Shape(shape) = obj.inner()
                    && self.graph.unit(self.file).program.source_type.is_javascript()
                    && names.iter().any(|n| self.a.shapes[*shape as usize].field(n).is_none())
                {
                    let present: Vec<(String, Ty)> = names
                        .iter()
                        .filter_map(|n| {
                            self.a.shapes[*shape as usize]
                                .field(n)
                                .map(|(_, f)| (n.clone(), f.ty.clone()))
                        })
                        .collect();
                    let present_names: Vec<String> = present.iter().map(|(n, _)| n.clone()).collect();
                    self.record_index_key(m.expression.node_id(), IndexKey::Fields(present_names));
                    let mut members = UnionParts::default();
                    for (_, t) in &present {
                        self.collect_member(t.clone(), &mut members);
                    }
                    self.collect_member(Ty::Undef, &mut members);
                    let out = self.assemble_union(m.span, members);
                    for (_, t) in &present {
                        self.compatible(t, &out);
                    }
                    return out;
                }
                self.record_index_key(m.expression.node_id(), IndexKey::Set(names.clone()));
                let mut members = UnionParts::default();
                let mut fields = Vec::new();
                for name in names {
                    let ty = self.tc_member_of(obj.inner().clone(), &name, m.span);
                    fields.push(ty.clone());
                    self.collect_member(ty, &mut members);
                }
                // Each field is read into the union, which boxes it where the
                // union is an `unknown`.
                let out = self.assemble_union(m.span, members);
                for t in &fields {
                    self.compatible(t, &out);
                }
                return out;
            }
            // In TS, when `crates/checker` proves a dynamic key exists on a
            // shape/interface (e.g. `hasProperty(ref, k)` or `k in ref`),
            // promote to a witness view and dispatch via `view_index_get`.
            if let Ty::Shape(si) | Ty::Iface(si) = obj.inner()
                && (matches!(obj.inner(), Ty::Iface(_))
                    || (!self.a.union_shapes.contains(si) && !self.a.shapes[*si as usize].null_proto))
                && self.checked_permits_index(m.object.node_id(), m.expression.node_id())
            {
                self.viewed.borrow_mut().insert(*si);
                self.boxed.borrow_mut().insert(Ty::Iface(*si));
                self.a.cast_reads.insert(m.node_id());
                return Ty::Unknown;
            }
            if let Ty::Class(c) = obj.inner().clone()
                && (matches!(k.inner(), Ty::Str | Ty::StrLit(_) | Ty::Unknown) || k.is_num())
            {
                let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
                let idx_val = self.a.classes.get(&c).and_then(|ci| ci.index_value.clone());
                if let Some(iv) = idx_val {
                    if let Some(ci) = self.a.classes.get_mut(&c) { ci.open = true; }
                    return iv;
                }
                let proto_any = self.a.proto_parents.contains_key(&c)
                    && self.checked_type(m.object.node_id()).is_some_and(|t| self.checked_is_any(t));
                if is_js || proto_any {
                    if let Some(ci) = self.a.classes.get_mut(&c) { ci.open = true; }
                    self.box_class_property_members(&c);
                    return Ty::Any;
                }
            }
        }
        // `s[i]` is the character there, or nothing. Not `at`, which counts a
        // negative index from the end; `s[-1]` is `undefined`.
        if matches!(obj.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
            let i = self.tc_expr(&m.expression, Some(&Ty::Num));
            if !i.is_num() {
                self.err(
                    m.expression.span(),
                    format!("a string index is a number, found `{i}`"),
                );
            }
            return if self.unchecked_index { Ty::Str } else { Ty::Str.opt() };
        }
        // Dynamic indexing into `any` (or a type that `tsc` did not type as
        // `unknown` and infer lowered to `Ty::Unknown`): reads the property
        // at run time through `property_getter(&Ty::Unknown)`.
        if *obj.inner() == Ty::Unknown
            && (obj == Ty::Any
                || self.graph.unit(self.file).program.source_type.is_javascript()
                || self.checked_type(m.object.node_id()).is_some_and(|t| !self.checked_is_unknown(t)))
        {
            let k = self.tc_expr(&m.expression, None);
            let key_ok = |t: &Ty| {
                matches!(
                    t.inner(),
                    Ty::Str
                        | Ty::StrLit(_)
                        | Ty::StrSet(_)
                        | Ty::Num
                        | Ty::NumSet(_)
                        | Ty::Unknown
                        | Ty::Any
                        | Ty::Symbol
                        | Ty::UniqueSym(_)
                        | Ty::Error
                )
            };
            let valid_key = key_ok(&k)
                || matches!(k.inner(), Ty::Sum(u) if self.a.sums[*u as usize].members.iter().all(&key_ok));
            if !valid_key {
                self.err(
                    m.expression.span(),
                    format!("index key must be a string, number, or symbol, found `{k}`"),
                );
            }
            let _ = self.compatible(&obj, &Ty::Unknown);
            self.a.any_reads.insert(m.node_id());
            return if obj == Ty::Any { Ty::Any } else { Ty::Unknown };
        }
        // Built-in well-known `Symbol.*` properties and methods on primitive
        // and built-in instance types (`[Symbol.toStringTag]`, `[Symbol.dispose]`,
        // `[Symbol.asyncDispose]`, `[Symbol.toPrimitive]`, and `RegExp`'s
        // `[Symbol.match/matchAll/replace/search/split]`).
        if let Some(sym) = well_known_symbol_prop(&m.expression)
            && let Some(t) = self.tc_builtin_symbol_member(&obj, sym, &m.expression, m.span)
        {
            return t;
        }
        // `gen[Symbol.iterator]` / `iter[Symbol.iterator]`: generators and
        // iterators are their own iterables (`function() { return this }`).
        if matches!(obj.inner(), Ty::Gen(..) | Ty::Iter(_)) {
            let (_, named) = self.keyed_name(&m.expression);
            if named.as_deref() == Some(super::ITERATOR)
                || crate::infer::well_known_symbol_of(m.expression.without_parentheses())
                    == Some(super::ITERATOR)
            {
                return Ty::Fn(Arc::new(crate::ty::FnTy::new(Vec::new(), obj.inner().clone())));
            }
            self.err(m.span, format!("cannot index into `{}`", self.a.show(obj.inner())));
            return Ty::Error;
        }
        let idx = self.tc_expr(&m.expression, Some(&Ty::Num));
        // A key the program holds as `any` is a property key at run time,
        // which names an element where it is an index's canonical form and
        // nothing otherwise: `stash[key as any]` with the key a number or a
        // string. The builder reads which.
        let keyed = matches!(
            idx.inner(),
            Ty::Any | Ty::Unknown | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)
        ) && matches!(obj.inner(), Ty::Array(_));
        let at = match m.expression.without_parentheses() {
            Expression::NumericLiteral(n) if n.value >= 0.0 && n.value.fract() == 0.0 => {
                super::element::At::Literal(n.value as usize)
            }
            _ => super::element::At::Computed,
        };
        // Without `noUncheckedIndexedAccess` a read is typed present, which a
        // read past the end is not: node answers `undefined` for it. Where
        // what consumes the read is a test of whether it is there,
        // `if (middleware[i])`, the read is held as what it is at run time.
        let proven = (self.unchecked_index && !self.tests_presence(node) && !self.binds_tested(node)) || self.a.unchecked.contains(&node);
        if self.unchecked_index && !proven {
            self.read_absent.insert(node);
        }
        match obj.inner() {
            Ty::Tuple(_) | Ty::OpenTuple(_) | Ty::MatchResult | Ty::TemplateStrings | Ty::Arguments | Ty::Array(_) | Ty::TypedArray(_) => {
                if !idx.is_num() && !keyed {
                    self.err(
                        m.expression.span(),
                        format!("array index must be a number, found `{idx}`"),
                    );
                }
                match self.element_type(&obj, at, proven) {
                    Ok(t) => {
                        if matches!(obj.inner(), Ty::Array(_))
                            && let Some(widened) = self.array_elem_cast_widened(&m.object)
                        {
                            self.strip_cast_widened(t, &widened)
                        } else {
                            t
                        }
                    }
                    Err(msg) => {
                        self.err(m.span, msg);
                        Ty::Error
                    }
                }
            }
            // Indexing a union, which `tsc` reads as the union of what each
            // member answers. Only where every member is an array and they
            // agree about the element: those are the ones with a single read
            // behind them, an array and a `RegExpMatchArray` being the same
            // `TsArray`, so the tag says nothing the load has to know. A union
            // of records is the same question with a switch behind it and is
            // refused by name until it has one.
            //
            // A union of sequences that disagree about the element, read at a
            // name or a number, is that switch: each member answers its own
            // element and the read is their union. A router's result is two
            // tuple shapes, and `result[0]` is what every dispatch reads.
            Ty::Sum(u)
                if (crate::ty::plain_index(&m.expression)
                    || crate::ty::typed_array_union_elem(&self.a.sums[*u as usize].members).is_some())
                    && crate::ty::sequence_union(&self.a.sums[*u as usize].members) =>
            {
                if !idx.is_num() && !keyed {
                    self.err(
                        m.expression.span(),
                        format!("array index must be a number, found `{idx}`"),
                    );
                }
                let members = self.a.sums[*u as usize].members.clone();
                let mut parts = UnionParts::default();
                for member in &members {
                    // A tuple too short for the position has nothing there,
                    // which in a union is `undefined` rather than a refusal:
                    // `[A, B] | [A]` read at `1` is `B | undefined`.
                    if let (Ty::Tuple(items), super::element::At::Literal(i)) = (member, at)
                        && i >= items.len()
                    {
                        self.collect_member(Ty::Undef, &mut parts);
                        continue;
                    }
                    match self.element_type(member, at, proven) {
                        Ok(t) => self.collect_member(t, &mut parts),
                        Err(msg) => {
                            self.err(m.span, msg);
                            return Ty::Error;
                        }
                    }
                }
                self.assemble_union(m.span, parts)
            }
            Ty::Sum(u) => {
                let members = self.a.sums[*u as usize].members.clone();
                let elems: Vec<Ty> = members
                    .iter()
                    .map(|m| match m {
                        Ty::Array(e) => Some(((**e).clone(), false)),
                        Ty::MatchResult => Some((Ty::Str, true)),
                        Ty::TemplateStrings => Some((Ty::Str, false)),
                        _ => None,
                    })
                    .collect::<Option<Vec<_>>>()
                    .map(|v| {
                        let opt = v.iter().any(|(_, o)| *o) || !proven;
                        v.into_iter()
                            .map(|(e, _)| if opt { e.opt() } else { e })
                            .collect()
                    })
                    .unwrap_or_default();
                match elems.first() {
                    Some(first) if elems.iter().all(|e| e == first) => {
                        if !idx.is_num() && !keyed {
                            self.err(
                                m.expression.span(),
                                format!("array index must be a number, found `{idx}`"),
                            );
                        }
                        first.clone()
                    }
                    _ => {
                        self.err(
                            m.span,
                            format!("cannot index into `{}`", self.a.show(obj.inner())),
                        );
                        Ty::Error
                    }
                }
            }
            other => {
                self.err(m.span, format!("cannot index into `{}`", self.a.show(other)));
                Ty::Error
            }
        }
    }

    fn tc_builtin_symbol_member(
        &mut self,
        obj: &Ty,
        sym: &str,
        key_expr: &'a Expression<'a>,
        span: Span,
    ) -> Option<Ty> {
        let out = match sym {
            "toStringTag" => {
                crate::ty::builtin_to_string_tag(obj.inner())?;
                Ty::Str
            }
            "dispose" | "asyncDispose" => {
                let (_, ret) = crate::ty::builtin_dispose_helper(obj.inner(), sym == "asyncDispose")?;
                Ty::Fn(Arc::new(crate::ty::FnTy::new(Vec::new(), ret)))
            }
            "toPrimitive" => match obj.inner() {
                Ty::Date => {
                    let mut parts = UnionParts::default();
                    self.collect_member(Ty::Str, &mut parts);
                    self.collect_member(Ty::Num, &mut parts);
                    let ret_ty = self.assemble_union(span, parts);
                    let _ = self.compatible(&Ty::Str, &ret_ty);
                    let _ = self.compatible(&Ty::Num, &ret_ty);
                    Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::Str], ret_ty)))
                }
                Ty::Symbol | Ty::UniqueSym(_) => {
                    Ty::Fn(Arc::new(crate::ty::FnTy::with_rest(vec![Ty::Str.opt()], Ty::Symbol, 0, false)))
                }
                _ => return None,
            },
            "match" if matches!(obj.inner(), Ty::RegExp | Ty::Regex) => {
                Ty::Fn(Arc::new(crate::ty::FnTy::new(
                    vec![Ty::Str],
                    Ty::MatchResult.opt_with(crate::ty::Nullish::NULL),
                )))
            }
            "matchAll" if matches!(obj.inner(), Ty::RegExp | Ty::Regex) => {
                Ty::Fn(Arc::new(crate::ty::FnTy::new(
                    vec![Ty::Str],
                    Ty::Iter(Arc::new(Ty::MatchResult)),
                )))
            }
            "replace" if matches!(obj.inner(), Ty::RegExp | Ty::Regex) => {
                Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::Str, Ty::Str], Ty::Str)))
            }
            "search" if matches!(obj.inner(), Ty::RegExp | Ty::Regex) => {
                Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::Str], Ty::Num)))
            }
            "split" if matches!(obj.inner(), Ty::RegExp | Ty::Regex) => {
                Ty::Fn(Arc::new(crate::ty::FnTy::with_rest(
                    vec![Ty::Str, Ty::Num.opt()],
                    Ty::Array(Arc::new(Ty::Str)),
                    1,
                    false,
                )))
            }
            "unscopables" if matches!(obj.inner(), Ty::Array(_) | Ty::Tuple(_) | Ty::OpenTuple(_)) => {
                let fields: Vec<Field> = crate::ty::ARRAY_UNSCOPABLES_KEYS
                    .iter()
                    .map(|name| Field {
                        name: (*name).to_string(),
                        ty: Ty::Bool,
                        repr: Repr::F64,
                        optional: false,
                    })
                    .collect();
                Ty::Shape(self.intern_row(fields))
            }
            "species"
                if matches!(
                    obj.inner(),
                    Ty::Fn(ft) if ft.construct && crate::ty::builtin_ty_has_species(ft.ret.inner())
                ) =>
            {
                obj.inner().clone()
            }
            "hasInstance" if matches!(obj.inner(), Ty::Fn(_)) => {
                Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::Unknown], Ty::Bool)))
            }
            _ => return None,
        };
        self.tc_expr(key_expr, None);
        Some(out)
    }

    /// Dynamic `obj[key]` on a class lowers through `property_getter`, which
    /// boxes its bound methods into `unknown`. Register those `FnTy`s in
    /// `self.boxed` so `unbox_function` emits matching ABI adapters (e.g.
    /// rest-unpacking for `ctx[m](...args)`).
    fn box_class_property_members(&self, class: &str) {
        let subs: Vec<String> = self
            .a
            .class_order
            .iter()
            .filter(|k| k.as_str() == class || Self::derives_from(&self.a, k, class))
            .cloned()
            .collect();
        for cls in subs {
            let Some(info) = self.a.classes.get(&cls) else { continue };
            for (mname, sig) in &info.methods {
                if !mname.starts_with('#')
                    && !mname.starts_with("@@")
                    && !info
                        .abstract_members
                        .iter()
                        .any(|s| matches!(s, crate::infer::VSlot::Method(n) if n == mname))
                {
                    let fn_ty = Ty::Fn(Arc::new(sig.as_value()));
                    if !fn_ty.any_part(&mut |t| matches!(t, Ty::Error)) {
                        self.boxed.borrow_mut().insert(fn_ty);
                    }
                }
            }
        }
    }

    /// `described_member_read` boxes bound methods of described classes (and
    /// their subclasses) into `unknown` at build time. Register the `FnTy` of
    /// any described class method named `prop` in `self.boxed` so
    /// `unbox_function` emits its ABI adapter (e.g. rest-unpacking for
    /// `FnTy::any_fn()`).
    pub(super) fn box_described_method(&self, prop: &str) {
        let mut to_box: Vec<Ty> = Vec::new();
        {
            let index = self.ensure_described_index();
            let Some(classes) = index.method_classes.get(prop) else {
                return;
            };
            let boxed = self.boxed.borrow();
            let max_hops = self.a.classes.len();
            for cls in classes {
                let Some(info) = self.a.classes.get(cls) else { continue };
                let Some(sig) = info.methods.get(prop) else { continue };
                let is_described = if index.described_classes.contains(cls.as_str()) {
                    true
                } else if !boxed.is_empty() {
                    let mut cur: Option<&str> = Some(cls.as_str());
                    let mut found = false;
                    let mut hops = 0usize;
                    while let Some(c) = cur {
                        if boxed.contains(&Ty::Class(c.to_string())) {
                            found = true;
                            break;
                        }
                        hops += 1;
                        if hops > max_hops {
                            break;
                        }
                        cur = self.a.classes.get(c).and_then(|ci| ci.base.as_deref());
                    }
                    found
                } else {
                    false
                };
                if !is_described {
                    continue;
                }
                let fn_ty = Ty::Fn(Arc::new(sig.as_value()));
                if !boxed.contains(&fn_ty) && !fn_ty.any_part(&mut |t| matches!(t, Ty::Error)) {
                    to_box.push(fn_ty);
                }
            }
        }
        if !to_box.is_empty() {
            let mut boxed = self.boxed.borrow_mut();
            boxed.extend(to_box);
        }
    }

    /// Whether `crates/checker`'s narrowed type for `obj_node` proves that
    /// property `prop` exists on it (e.g. via `"prop" in u`, `hasProperty(u, "prop")`,
    /// or a string index signature).
    fn checked_has_property(&mut self, obj_node: NodeId, prop: &str) -> bool {
        let Some(t) = self.checked_type(obj_node) else { return false };
        let Some(checked) = self.checked.as_deref_mut() else { return false };
        let c = &mut checked.checker;
        let t = c.get_non_nullable_type(t);
        fn has_prop(c: &mut checker::Checker<'_>, t: checker::TypeId, prop: &str) -> bool {
            match c.view(t) {
                checker::TypeView::Any | checker::TypeView::Unknown | checker::TypeView::Never => false,
                checker::TypeView::Object(ov) => {
                    ov.properties.iter().any(|p| p.name == prop)
                }
                checker::TypeView::Intersection(parts) => {
                    parts.into_iter().any(|p| has_prop(c, p, prop))
                }
                checker::TypeView::Union(parts) => {
                    !parts.is_empty() && parts.into_iter().all(|p| has_prop(c, p, prop))
                }
                _ => c.get_property_of_type(t, prop).is_some(),
            }
        }
        has_prop(c, t, prop)
    }

    /// Whether `crates/checker`'s narrowed type for `obj_node` permits indexing
    /// by the expression at `key_node` (e.g. `hasProperty(u, k)`, `k in u`,
    /// `Record<K, V>`, or a string/number index signature).
    fn checked_permits_index(&mut self, obj_node: NodeId, key_node: NodeId) -> bool {
        let Some(obj_t) = self.checked_type(obj_node) else { return false };
        let Some(key_t) = self.checked_type(key_node) else { return false };
        let Some(checked) = self.checked.as_deref_mut() else { return false };
        let c = &mut checked.checker;
        let obj_t = c.get_non_nullable_type(obj_t);
        if matches!(
            c.view(obj_t),
            checker::TypeView::Any | checker::TypeView::Unknown | checker::TypeView::Never
        ) {
            return false;
        }
        let key_view = c.view(key_t);
        if matches!(
            key_view,
            checker::TypeView::Any | checker::TypeView::Unknown | checker::TypeView::Never
        ) {
            return false;
        }
        fn permits(
            c: &mut checker::Checker<'_>,
            obj_t: checker::TypeId,
            key_t: checker::TypeId,
            key_view: &checker::TypeView,
        ) -> bool {
            match c.view(obj_t) {
                checker::TypeView::Any | checker::TypeView::Unknown | checker::TypeView::Never => false,
                checker::TypeView::Intersection(parts) => {
                    parts.into_iter().any(|p| permits(c, p, key_t, key_view))
                }
                checker::TypeView::Union(parts) => {
                    !parts.is_empty() && parts.into_iter().all(|p| permits(c, p, key_t, key_view))
                }
                checker::TypeView::Object(ov) => {
                    if ov.string_index.is_some()
                        && matches!(
                            key_view,
                            checker::TypeView::String
                                | checker::TypeView::StringLiteral(_)
                                | checker::TypeView::StringPattern
                                | checker::TypeView::Number
                                | checker::TypeView::NumberLiteral(_)
                        )
                    {
                        return true;
                    }
                    if ov.number_index.is_some()
                        && matches!(key_view, checker::TypeView::Number | checker::TypeView::NumberLiteral(_))
                    {
                        return true;
                    }
                    if let checker::TypeView::StringLiteral(name) | checker::TypeView::UniqueSymbol(name, _) = key_view
                        && ov.properties.iter().any(|p| p.name == *name)
                    {
                        return true;
                    }
                    let keyof = c.get_index_type(obj_t);
                    !matches!(c.view(keyof), checker::TypeView::Never)
                        && c.is_type_assignable_to(key_t, keyof)
                }
                _ => {
                    let keyof = c.get_index_type(obj_t);
                    !matches!(c.view(keyof), checker::TypeView::Never)
                        && c.is_type_assignable_to(key_t, keyof)
                }
            }
        }
        permits(c, obj_t, key_t, &key_view)
    }

    pub(super) fn tc_member_of(&mut self, obj: Ty, prop: &str, span: Span) -> Ty {
        self.tc_member_at(obj, prop, span, None)
    }

    fn tc_member_at(
        &mut self,
        obj: Ty,
        prop: &str,
        span: Span,
        site: Option<(NodeId, NodeId, Option<NodeId>)>,
    ) -> Ty {
        let m_span = span;
        // `x.constructor`, which every object has and none declares: the
        // function that made it, at the type `tsc` gives it, `Function`.
        if prop == "constructor"
            && crate::ty::made_by_constructor(obj.inner())
            && self.a.data_member(&obj, prop).is_none()
        {
            return Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
        }
        // `"one".length` is `string`'s `length`.
        let obj = obj.widen_lits();
        // A class over a runtime value leaves what it does not declare to the
        // value it extends.
        let obj = match obj.inner() {
            Ty::Class(_) => {
                let recv = Self::member_receiver(&self.a, obj.inner().clone(), prop);
                if recv == *obj.inner() { obj } else if obj.is_opt() { recv.opt() } else { recv }
            }
            _ => obj,
        };
        // A property the table declares. `Stats` is the surface this exists
        // for: fourteen numbers that would otherwise be fourteen hand-written
        // arms here and fourteen more in the builder.
        // A computed property the program added, before the table only in the
        // sense that the table cannot have it: a name the table already has is
        // not registered as an extension at all.
        if let Some(key) = self.ext_property_for(&obj, prop, false) {
            return self
                .a
                .fns
                .get(&key)
                .map(super::extend::accessor_result)
                .unwrap_or(Ty::Error);
        }
        if let Some(m) = crate::api::property_on(obj.inner(), prop) {
            if let Some(why) = m.lower.unbuilt(m.surface, m.name) {
                self.err(m_span, why);
            }
            // A property whose result the receiver cannot describe, which is
            // the same `from` rule a member has and for the same reason.
            if let Some(t) = self.prop_rule(m, obj.inner()) {
                return t;
            }
            return (m.ret)(obj.inner());
        }
        match (obj.inner(), prop) {
            (Ty::Fn(_), "prototype") => {
                self.check(span, &obj, &Ty::Unknown);
                Ty::Any
            }
            // Every function's own name and parameter count, unless a class
            // declares a static of that name or the program set one.
            (Ty::Fn(sig), "name" | "length")
                if !class_constructed(sig).is_some_and(|c| self.a.static_member(&c, prop).is_some())
                    && !sig.properties.is_some_and(|p| self.a.shapes[p as usize].field(prop).is_some()) =>
            {
                if prop == "name" { Ty::Str } else { Ty::Num }
            }
            // A class's constructor as a value: its statics, typed as the
            // class declares them. A class below may declare one again, and
            // which class the value is decides whose is read, where the
            // program runs.
            (Ty::Fn(sig), _) if class_constructed(sig).is_some() => {
                let class = class_constructed(sig).unwrap();
                // A class below the one declaring a private static has
                // none, and node throws where a body reads it with such a
                // class as `this`.
                if prop.starts_with('#')
                    && self.a.static_member(&class, prop).is_some()
                    && let Some(below) = self.a.class_values(&class).into_iter().find(|k| *k != class)
                {
                    self.err(
                        m_span,
                        format!(
                            "`{prop}` is private to `{class}`, and this value may be `{below}`, which has \
                             none and throws in node where it is read: name the class, `{class}.{prop}`"
                        ),
                    );
                    return Ty::Error;
                }
                if self.a.static_member(&class, prop).is_some() {
                    return self.static_member_ty(&class, prop, span);
                }
                // Not a static, so an own property something assigned onto
                // the class, `Object.assign(Box, { label })`, which the value
                // holds the way any function's properties are held. A type
                // that cannot be held there never was assigned, and an
                // optional one reads `undefined`, as JavaScript reads it.
                if let Some(props) = sig.properties
                    && let Some((_, f)) = self.a.shapes[props as usize].field(prop)
                {
                    let ty = f.ty.clone();
                    if self.compatible(&ty, &Ty::Unknown) || !ty.is_opt() {
                        let member = self.tc_member_of(Ty::Shape(props), prop, span);
                        self.check(span, &member, &Ty::Unknown);
                        return member;
                    }
                    return ty;
                }
                self.err(m_span, format!("`{class}` has no static `{prop}`"));
                Ty::Error
            }
            (Ty::Fn(sig), _) if sig.properties.is_some() => {
                let member = self.tc_member_of(Ty::Shape(sig.properties.unwrap()), prop, span);
                self.check(span, &member, &Ty::Unknown);
                member
            }
            // A tuple's length is a compile-time constant.
            (Ty::Tuple(_), "length") => Ty::Num,
            // The controller and its signal are one object; `.signal` is a
            // retyping rather than a read.
            (Ty::Controller, "signal") => Ty::Signal,
            (Ty::Signal, "aborted") => Ty::Bool,
            // `tsc` types `reason` as `any`, which accepts this and everything
            // else. What `abort` is given here is an `Error`, so that is what
            // comes back out.
            (Ty::Signal, "reason") => Ty::Class("Error".into()).opt(),
            // A witness reads a member through its table rather than at an
            // offset, and the member's type is the same either way.
            (Ty::Shape(i) | Ty::Iface(i), _) => {
                let sh = &self.a.shapes[*i as usize];
                let field_ty = sh.field(prop).map(|(_, f)| f.ty.clone());
                let null_proto = sh.null_proto;
                let shape_name = sh.name.clone();
                let is_iface = matches!(obj.inner(), Ty::Iface(_));
                match field_ty {
                    Some(t) => t,
                    None if self.graph.unit(self.file).program.source_type.is_javascript()
                        && !self.a.union_shapes.contains(i)
                        && !null_proto =>
                    {
                        self.viewed.borrow_mut().insert(*i);
                        Ty::Any
                    }
                    None => {
                        if let Some((read_node, obj_node, key_node)) = site
                            && (self.checked_has_property(obj_node, prop)
                                || key_node.is_some_and(|kn| self.checked_permits_index(obj_node, kn)))
                        {
                            if is_iface || (!self.a.union_shapes.contains(i) && !null_proto) {
                                self.viewed.borrow_mut().insert(*i);
                                self.boxed.borrow_mut().insert(Ty::Iface(*i));
                            }
                            self.a.cast_reads.insert(read_node);
                            Ty::Unknown
                        } else {
                            let n = shape_name.unwrap_or_else(|| "object".into());
                            self.err(m_span, format!("`{n}` has no property `{prop}`"));
                            Ty::Error
                        }
                    }
                }
            }
            // Before it narrows, a union offers what every member agrees on:
            // the discriminant, as the set of literals it can hold, and any
            // field they all declare with the same type. Reaching for a field
            // only one member has is the error that narrowing exists to fix.
            (Ty::Union(u), _) => {
                let info = self.a.unions[*u as usize].clone();
                if prop == info.tag {
                    if info.numeric {
                        let mut ns: Vec<i64> =
                            info.members.iter().filter_map(|(l, _)| l.parse().ok()).collect();
                        ns.sort_unstable();
                        ns.dedup();
                        return Ty::NumSet(ns);
                    }
                    let mut vs: Vec<String> =
                        info.members.iter().map(|(l, _)| l.clone()).collect();
                    vs.sort();
                    vs.dedup();
                    return if vs.len() == 1 { Ty::StrLit(vs.remove(0)) } else { Ty::StrSet(vs) };
                }
                // Everything else waits for narrowing, including a field
                // every member happens to declare. Members are laid out
                // independently, so a shared field is not at a shared offset,
                // and reading one without knowing the member would need the
                // tag to pick an offset at run time. Narrowing settles it at
                // compile time instead, and costs nothing.
                // A field every member declares at one type is readable
                // without narrowing: the offsets differ, so the read is a
                // switch over the tag the object already carries rather than a
                // single load, and what comes out is the same type whichever
                // arm ran.
                let mut common: Option<Ty> = None;
                let mut all = true;
                for (_, o) in &info.members {
                    match self.a.member_fields(o).iter().find(|f| f.name == prop) {
                        Some(f) => match &common {
                            None => common = Some(f.ty.clone()),
                            Some(t) if *t == f.ty => {}
                            Some(t) => match crate::ty::same_but_receiver(t, &f.ty) {
                                Some(c) => common = Some(c),
                                None => all = false,
                            },
                        },
                        None => all = false,
                    }
                }
                if all
                    && let Some(t) = common
                {
                    return t;
                }
                let shared = info
                    .members
                    .iter()
                    .all(|(_, o)| self.a.member_fields(o).iter().any(|f| f.name == prop));
                // On every member under different types: the read is a switch
                // over the member, each arm converting its field to the union
                // of them, which is what `tsc` types it as.
                if shared {
                    let mut parts = UnionParts::default();
                    for (_, o) in &info.members {
                        if let Some(f) = self.a.member_fields(o).iter().find(|f| f.name == prop) {
                            self.collect_member(f.ty.clone(), &mut parts);
                        }
                    }
                    return self.assemble_union(m_span, parts);
                }
                self.err(
                    m_span,
                    if shared {
                        format!(
                            "`{prop}` is on every member of this union, but they are \
                             laid out separately, so it has no single offset; narrow \
                             with `x.{} === \"...\"` first",
                            info.tag
                        )
                    } else {
                        format!(
                            "`{prop}` is not on every member of this union; narrow \
                             with `x.{} === \"...\"` first",
                            info.tag
                        )
                    },
                );
                Ty::Num
            }
            (Ty::Map(..), "size") | (Ty::Set(_), "size") => Ty::Num,
            (Ty::MatchResult, "length")
            | (Ty::TemplateStrings, "length")
            | (Ty::Arguments, "length")
            | (Ty::Array(_), "length")
            | (Ty::TypedArray(_), "length")
            | (Ty::Str, "length") => {
                Ty::Num
            }
            // A record's property is a lookup like any other key, so it may
            // be missing. It is deliberately not a `Map`'s surface: a record
            // whose keys happen to include `get` would otherwise answer the
            // method rather than the value.
            (Ty::Dict(v), _) => (**v).clone().opt(),
            // An object the addon made, whose members are its declaration's.
            // The answer is rewritten the way the signature was: a class the
            // same addon declared is another object across the boundary.
            (Ty::Addon(c), _) => {
                let own = self.a.addon_classes.clone();
                let ci = self.a.classes.get(c).cloned();
                if let Some(g) = ci.as_ref().and_then(|ci| ci.getters.get(prop)) {
                    return crate::infer::decl::addon_ty(&g.ret, &own);
                }
                match ci.as_ref().and_then(|ci| ci.field(prop)) {
                    Some((_, f)) => crate::infer::decl::addon_ty(&f.ty, &own),
                    None => {
                        let has = ci.is_some_and(|ci| ci.methods.contains_key(prop));
                        if has {
                            self.err(
                                m_span,
                                format!(
                                    "`{prop}` is a method of `{c}`, which an addon made: \
                                     calling one is not built yet, and reading it as a \
                                     value would lose its receiver"
                                ),
                            );
                        } else {
                            self.err(m_span, format!("`{c}` has no property `{prop}`"));
                        }
                        Ty::Error
                    }
                }
            }
            (Ty::Class(c), _) => {
                let c = c.clone();
                let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
                let idx_val = self.a.classes.get(&c).and_then(|ci| ci.index_value.clone());
                if !self.a.class_member_visible(&c, prop) {
                    if let Some(iv) = idx_val {
                        if let Some(ci) = self.a.classes.get_mut(&c) { ci.open = true; }
                        return iv;
                    }
                    if is_js {
                        if let Some(ci) = self.a.classes.get_mut(&c) { ci.open = true; }
                        return Ty::Any;
                    }
                    self.err(m_span, format!("`{c}` has no property `{prop}`"));
                    return Ty::Error;
                }
                if let Some(g) = self.a.classes.get(&c).and_then(|ci| ci.getters.get(prop)).cloned() {
                    return self.inferred_call_result(&g);
                }
                match self.a.classes.get(&c).and_then(|ci| ci.field(prop)) {
                    Some((_, f)) => {
                        let self_field = self
                            .inferring_js_field
                            .as_ref()
                            .is_some_and(|(ic, ip)| ic == &c && ip == prop);
                        let ty = if self_field {
                            f.ty.clone()
                        } else {
                            self.inferred_field_type(f.ty.clone())
                        };
                        if site.is_some()
                            && let Some(widened) = self.class_field_widened(&c, prop).map(<[Ty]>::to_vec)
                        {
                            self.strip_cast_widened(ty, &widened)
                        } else {
                            ty
                        }
                    }
                    // A method read rather than called. JavaScript hands back
                    // the function with no receiver, which is what this is:
                    // looked up on the object, and called with whatever
                    // receiver the call names, `undefined` where it names
                    // none. A body that reads its receiver takes it as its
                    // first argument, `call` and `bind` being what name one,
                    // and one called without throws where node's does.
                    None if self.a.classes.get(&c).is_some_and(|ci| ci.methods.contains_key(prop)) => {
                        let Some(sig) = self.a.classes.get(&c).and_then(|ci| ci.methods.get(prop)) else {
                            return Ty::Error;
                        };
                        let absent = self.a.absent_methods.contains(&sig.ll_name);
                        let mut value = sig.as_value();
                        if !self.a.receiver_readers(&c, prop).is_empty() {
                            value.this_param = Some(Arc::new(Ty::Class(c.clone())));
                            self.a.detached_reads.insert((c.clone(), prop.to_string()));
                        }
                        // An optional method with no body here is a function
                        // only where the instance or its class supplies one.
                        if absent { Ty::Fn(Arc::new(value)).opt_with(Nullish::UNDEF) } else { Ty::Fn(Arc::new(value)) }
                    }
                    // A prototype slot the program wrote after declaring the
                    // class, read where the instance has no member of the name.
                    None if self.a.proto_slot(&c, prop).is_some() => {
                        self.a.proto_slot(&c, prop).map(|(_, f)| f.ty).unwrap_or(Ty::Error)
                    }
                    None => {
                        if let Some(iv) = idx_val {
                            if let Some(ci) = self.a.classes.get_mut(&c) { ci.open = true; }
                            return iv;
                        }
                        if is_js {
                            if let Some(ci) = self.a.classes.get_mut(&c) { ci.open = true; }
                            return Ty::Any;
                        }
                        self.err(m_span, format!("`{c}` has no property `{prop}`"));
                        Ty::Error
                    }
                }
            }
            // The builder dispatches a property read through the sum's tag.
            // Resolve each member through the ordinary property lookup so
            // native accessors and declared fields follow the same rules.
            // The result is the union of the types each arm returns.
            (Ty::Sum(u), _) => {
                let members = self.a.sums[*u as usize].members.clone();
                if members.contains(&Ty::Described)
                    && let Some((read_node, obj_node, key_node)) = site
                    && (self.checked_has_property(obj_node, prop)
                        || key_node.is_some_and(|kn| self.checked_permits_index(obj_node, kn)))
                    && self.compatible(&obj, &Ty::Unknown)
                {
                    self.a.described_reads.insert(read_node);
                    self.box_described_method(prop);
                    return Ty::Unknown;
                }
                // In JS units, reading or destructuring a property present on
                // some union members and absent on others (e.g.
                // `const { groups, resources } = options` on a descriptor union)
                // yields `undefined` on the arms that lack it.
                if self.graph.unit(self.file).program.source_type.is_javascript() {
                    let quiet = std::mem::replace(&mut self.quiet, true);
                    let mut values = UnionParts::default();
                    let mut found_any = false;
                    let mut missing_any = false;
                    for member in &members {
                        let ty = self.tc_member_of(member.clone(), prop, span);
                        if ty == Ty::Error {
                            missing_any = true;
                        } else {
                            found_any = true;
                            self.collect_member(ty, &mut values);
                        }
                    }
                    self.quiet = quiet;
                    if found_any {
                        if missing_any {
                            self.collect_member(Ty::Undef, &mut values);
                        }
                        return self.assemble_union(span, values);
                    }
                }
                let mut values = UnionParts::default();
                for member in members {
                    let ty = self.tc_member_of(member, prop, span);
                    if ty == Ty::Error {
                        return Ty::Error;
                    }
                    self.collect_member(ty, &mut values);
                }
                self.assemble_union(span, values)
            }
            // A pattern's own accessors, which are constants the builder
            // folds. `src/regex/mod.rs` decides which they are and what each
            // reads, so this and the fold are one list: a name added to one
            // half alone would type here and refuse to build.
            (Ty::Regex, _) if crate::regex::accessor(prop).is_some() => {
                match crate::regex::accessor(prop) {
                    Some(crate::regex::Accessor::Source | crate::regex::Accessor::FlagText) => {
                        Ty::Str
                    }
                    Some(crate::regex::Accessor::Flag(_)) => Ty::Bool,
                    _ => Ty::Num,
                }
            }
            // What a described box holds is read by the type it holds, which
            // is one of the program's classes or layouts or none of them, so
            // what comes back is an `unknown`: `"k" in u` is what lets a
            // program read `u.k`, as `tsc` types it.
            (Ty::Described, _) => {
                self.box_described_method(prop);
                Ty::Unknown
            }
            // In JS units, destructuring or reading properties off `unknown`
            // uses the same tagged `TsUnknown` runtime dispatch as `any`.
            (Ty::Unknown, _) if self.graph.unit(self.file).program.source_type.is_javascript() => {
                self.box_described_method(prop);
                Ty::Any
            }
            // A receiver an error has already been reported for. Saying so
            // again at every use is how one undefined name produced four
            // errors, three of them about the recovery type.
            (Ty::Never, _) => Ty::Never,
            // The same, for a construct already refused. It answers itself so
            // that a declaration nobody could resolve reports once rather than
            // at every read of the name it bound.
            (Ty::Error, _) => Ty::Error,
            // A property a `string & L` declares, which a `String` object
            // holds in its record and a primitive does not hold at all.
            (Ty::Str | Ty::StrLit(_) | Ty::StrSet(_), _) if let Some(t) = self.string_prop(prop) => t,
            // In JS units, CJS/ESM default-interop checks (`mod.default || mod`)
            // read `.default` off a function without a `default` property.
            (Ty::Fn(_), "default") if self.graph.unit(self.file).program.source_type.is_javascript() => {
                Ty::Undef
            }
            (t, _) => {
                self.err(m_span, crate::api::receiver_refusal(t, prop).unwrap_or_else(
                    || format!("`{}` has no property `{prop}`", self.a.show(t))));
                Ty::Error
            }
        }
    }

    /// Whether `k` is valid as a `Record` property key: a string, number, or
    /// symbol key, a union of them (`string | number | symbol`), or optional
    /// in JS.
    fn is_record_key(&self, k: &Ty) -> bool {
        let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
        let atom = |t: &Ty| crate::ty::record_key(t) || matches!(t, Ty::Symbol | Ty::UniqueSym(_));
        if atom(k) || (is_js && atom(k.inner())) {
            return true;
        }
        let check = if is_js { k.inner() } else { k };
        if let Ty::Sum(_) = check
            && let Some(members) = self.a.tagged_members(check)
            && !members.is_empty()
            && members.iter().all(|m| atom(m) || (is_js && matches!(m, Ty::Undef | Ty::Null)))
        {
            return true;
        }
        false
    }

    /// Whether `crates/checker` proves `node` is assignable to `PropertyKey`
    /// (`string | number | symbol`), e.g. a constrained type parameter
    /// `X extends K` where `K extends string | symbol` whose lowered type in
    /// `infer` became `unknown`.
    fn checked_is_property_key(&mut self, node: NodeId) -> bool {
        let Some(t) = self.checked_type(node) else { return false };
        let Some(checked) = self.checked.as_deref_mut() else { return false };
        let c = &mut checked.checker;
        if matches!(
            c.view(t),
            checker::TypeView::Any
                | checker::TypeView::Unknown
                | checker::TypeView::Void
                | checker::TypeView::Undefined
                | checker::TypeView::Null
        ) {
            return false;
        }
        let prop_key = c.get_union_type(&[c.string, c.number, c.es_symbol]);
        c.is_type_assignable_to(t, prop_key)
    }

    /// A canonical name for an access path, so `r.note` and `this.head.next`
    /// can be narrowed the same way a plain variable is.
    /// The type of an expression that is one of two things.
    ///
    /// `a ?? b` and `a && b` each answer one operand or the other, so where
    /// neither stands in for the other the answer is both. Before there was a
    /// general union that was an error; now it is the type it always was.
    /// Whether the right of a `||` or `??` is a member of the context's
    /// union, typed again against it where the left's type widened a
    /// literal: `false` read against a `string` is a `boolean`.
    fn right_within(&mut self, right: &'a Expression<'a>, typed: &Ty, union: &Ty) -> bool {
        if self.compatible(typed, union) {
            return true;
        }
        let mark = self.error_mark();
        let quiet = std::mem::replace(&mut self.quiet, true);
        let again = self.tc_expr(right, Some(union));
        self.quiet = quiet;
        let clean = self.error_mark() == mark;
        self.rollback_errors(mark);
        clean && self.compatible(&again, union)
    }

    pub(super) fn either(&mut self, span: Span, a: &Ty, b: &Ty) -> Ty {
        // Two classes in one hierarchy are their nearest common base. A union
        // of them would be a second way to say a relationship the layouts
        // already have, and there is no tag to tell the members apart with:
        // `cond ? new Left(n) : new Right(n)` is a `Base`, which is the same
        // answer `Base[]` holding both of them gives.
        if let (Ty::Class(x), Ty::Class(y)) = (a.inner(), b.inner()) {
            let mut cur = Some(x.clone());
            while let Some(n) = cur {
                if crate::infer::Infer::derives_from(&self.a, y, &n) {
                    return Ty::Class(n);
                }
                cur = self.a.classes.get(&n).and_then(|c| c.base.clone());
            }
        }
        let mut u = UnionParts::default();
        self.collect_member(a.clone(), &mut u);
        self.collect_member(b.clone(), &mut u);
        self.assemble_union(span, u)
    }

    /// The type a path was declared with, before any test or store narrowed
    /// it. `None` where the expression is not a path.
    /// The half of a type a value has when it decided a `&&`, and the half it
    /// has when it decided a `||`.
    ///
    /// `a && b` answers `a` only where `a` was falsy, and `a || b` only where
    /// it was truthy, so that is all each contributes to the result. `None`
    /// means the half is empty: a `boolean` is `false` on one side and `true`
    /// on the other, an object is truthy and has no falsy half at all, and
    /// `undefined` is the reverse.
    ///
    /// A `string` and a `number` keep the whole of themselves either way,
    /// there being no type here for `""` or for `0`. That is narrower than
    /// TypeScript, which has both, and it costs nothing that shows: what the
    /// result is used for is the value, and the value is the same one.
    pub(super) fn falsy_part(&mut self, t: &Ty) -> Option<Ty> {
        match t {
            Ty::Bool => Some(Ty::BoolLit(false)),
            Ty::BoolLit(false) => Some(t.clone()),
            Ty::BoolLit(true) => None,
            Ty::Null | Ty::Undef | Ty::Never => Some(t.clone()),
            Ty::StrLit(s) if !s.is_empty() => None,
            Ty::StrSet(v) if v.iter().all(|s| !s.is_empty()) => None,
            Ty::NumSet(v) if v.iter().all(|n| *n != 0) => None,
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Num | Ty::NumSet(_) => Some(t.clone()),
            // What may be absent is falsy exactly where it is, plus whatever
            // the payload's own falsy half is.
            Ty::Opt(inner, n) => Some(match self.falsy_part(inner) {
                Some(i) => i.opt_with(*n),
                None if n.null && !n.undef => Ty::Null,
                None if n.undef && !n.null => Ty::Undef,
                None => Ty::Undef.opt_with(*n),
            }),
            Ty::Sum(_) => self.tagged_half(t, false),
            _ => None,
        }
    }


    pub(super) fn truthy_part(&mut self, t: &Ty) -> Option<Ty> {
        match t {
            Ty::Bool => Some(Ty::BoolLit(true)),
            Ty::BoolLit(true) => Some(t.clone()),
            Ty::BoolLit(false) => None,
            Ty::Null | Ty::Undef | Ty::Never | Ty::Void => None,
            Ty::StrLit(s) if s.is_empty() => None,
            Ty::StrSet(v) if v.iter().all(|s| s.is_empty()) => None,
            Ty::NumSet(v) if v.iter().all(|n| *n == 0) => None,
            Ty::Opt(inner, _) => self.truthy_part(inner),
            Ty::Sum(_) => self.tagged_half(t, true),
            _ => Some(t.clone()),
        }
    }

    /// The same halves of a union, member by member. An `unknown` keeps the
    /// whole of itself: its members are a closed list the program did not
    /// write, and narrowing one by a truth test would answer a type no
    /// annotation could name.
    fn tagged_half(&mut self, t: &Ty, truthy: bool) -> Option<Ty> {
        let members = self.a.tagged_members(t)?;
        let kept: Vec<Ty> = members
            .iter()
            .filter_map(|m| if truthy { self.truthy_part(m) } else { self.falsy_part(m) })
            .collect();
        match kept.len() {
            0 => None,
            1 => kept.into_iter().next(),
            _ if kept == members => Some(t.clone()),
            _ => Some(Ty::Sum(self.intern_sum(kept))),
        }
    }

    /// An array literal under `as const`: a tuple whose elements keep their
    /// literal types, which is the other half of the assertion (`["a", "b"]
    /// as const` is `readonly ["a", "b"]`, and iterating it answers `"a" |
    /// "b"` rather than `string`), and the assertion reaches every literal
    /// inside it, so `[["a", x], ["b", y]] as const` is a tuple of pairs.
    fn const_array_ty(&mut self, arr: &'a ArrayExpression<'a>) -> Option<Ty> {
        if arr.elements.is_empty() {
            return None;
        }
        let mut items = Vec::new();
        for el in &arr.elements {
            let x = el.as_expression()?;
            let nested = match x {
                Expression::ArrayExpression(inner) => self.const_array_ty(inner).map(|t| (inner.node_id(), t)),
                Expression::ObjectExpression(o) => self.const_object_ty(o).map(|t| (o.node_id(), t)),
                _ => None,
            };
            match nested {
                Some((node, t)) => {
                    self.set_ty(node, t.clone());
                    items.push(t);
                }
                None => {
                    let t = self.tc_expr(x, None);
                    items.push(super::decl::narrow_literal_ty(x).unwrap_or(t));
                }
            }
        }
        Some(Ty::tuple(items))
    }

    /// What a path through a class's member was declared as: a field's
    /// type, or a getter's, which is a declaration too, found in the class
    /// or the nearest base that has it.
    pub(super) fn class_path_member(&self, class: &str, prop: &str) -> Option<Ty> {
        let mut cur = Some(class.to_string());
        for _ in 0..64 {
            let info = self.a.classes.get(cur.as_deref()?)?;
            if let Some((_, f)) = info.field(prop) {
                return Some(f.ty.clone());
            }
            if let Some(g) = info.getters.get(prop) {
                return Some(g.ret.clone());
            }
            cur = info.base.clone();
        }
        None
    }

    /// The module an `import("...")` names, where its namespace can be a
    /// value: a file of the program or a builtin. The loader linked it ahead
    /// of time, so the promise is already settled with it.
    pub(super) fn imported_module(&self, i: &ImportExpression<'_>) -> Option<Dep> {
        let Expression::StringLiteral(spec) = &i.source else { return None };
        match self.graph.unit(self.file).dep(spec.value.as_str())? {
            dep @ (Dep::File(_) | Dep::Builtin(_)) => Some(dep),
            _ => None,
        }
    }

    pub(super) fn tc_seq(&mut self, stmts: &'a [Statement<'a>]) {
        self.tc_seq_checked(stmts);
    }

    /// One arm of a ternary rebuilt at the other arm's layout.
    ///
    /// `first` says which arm is the literal, which is also which way the test
    /// has to be narrowed to type it again. A retry that does not fit is
    /// undone by typing the arm a third time at the hint it started with, so
    /// what the nodes carry is what the answer was.
    fn arm_at_layout(
        &mut self,
        c: &'a ConditionalExpression<'a>,
        _lit_ty: &Ty,
        want: &Ty,
        first: bool,
        started: Option<&Ty>,
    ) -> Option<Ty> {
        let arm = if first { &c.consequent } else { &c.alternate };
        if !matches!(arm, Expression::ObjectExpression(_)) {
            return None;
        }
        if !matches!(want.inner(), Ty::Shape(_)) {
            return None;
        }
        let quiet = std::mem::replace(&mut self.quiet, true);
        let again = self.tc_expr(arm, Some(want));
        self.quiet = quiet;
        let fits = self.compatible(&again, want);
        if !fits {
            self.tc_expr(arm, started);
        }
        fits.then(|| want.clone())
    }

    /// Whether `got` occupies the same runtime slot as `want` for layout prefix widening.
    fn same_slot_ty(&self, got: &Ty, want: &Ty) -> bool {
        if got == want || matches!((got, want), (Ty::Any, Ty::Unknown) | (Ty::Unknown, Ty::Any)) {
            return true;
        }
        let (g, w) = (got.inner(), want.inner());
        if g == w {
            return got.is_opt() == want.is_opt() || (g.is_ptr() && w.is_ptr());
        }
        if *g == Ty::Never {
            return true;
        }
        match (g, w) {
            (Ty::Class(a), Ty::Class(b)) => {
                Infer::derives_from(&self.a, a, b) || Infer::derives_from(&self.a, b, a)
            }
            (Ty::Shape(a) | Ty::Iface(a), Ty::Shape(b) | Ty::Iface(b)) => {
                self.type_relation().interchangeable(*a, *b)
            }
            (Ty::Union(u), Ty::Union(v)) => {
                let (Some(from), Some(to)) =
                    (self.a.unions.get(*u as usize), self.a.unions.get(*v as usize))
                else {
                    return false;
                };
                from.tag == to.tag
                    && from.numeric == to.numeric
                    && from.members.len() == to.members.len()
                    && from.members.iter().all(|(lit, member)| match (member, to.member_of(lit)) {
                        (_, Some(target)) if *member == target => true,
                        (crate::mir::FieldOwner::Shape(a), Some(crate::mir::FieldOwner::Shape(b))) => {
                            self.type_relation().interchangeable(*a, b)
                        }
                        _ => false,
                    })
            }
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
            _ => {
                crate::own::table::counting_ops(&g.widen_lits())
                    == crate::own::table::counting_ops(&w.widen_lits())
            }
        }
    }

    /// What calling `callee` proves, as the check stage reads it off the
    /// callee's one signature: written, or inferred from a body whose one
    /// `return` is a test of a parameter.
    pub(super) fn callee_predicate(&mut self, callee: &'a Expression<'a>) -> Option<Predicate> {
        self.checked_predicate(callee.without_parentheses())
    }

    /// The type a subset of a union's members makes: one member is that
    /// member's layout, several are a union of them, and none is nothing to
    /// narrow to.
    pub(super) fn union_of(
        &mut self,
        tag: &str,
        mut members: Vec<(String, crate::mir::FieldOwner)>,
    ) -> Option<Ty> {
        match members.len() {
            0 => None,
            1 => Some(self.a.member_ty(&members.remove(0).1)),
            _ => {
                members.sort();
                if let Some(u) =
                    self.a.unions.iter().position(|u| u.tag == tag && u.members == members)
                {
                    return Some(Ty::Union(u as u32));
                }
                Some(Ty::Union(self.a.push_union(UnionInfo { tag: tag.to_string(), members, numeric: false })))
            }
        }
    }

    /// The function type of a field named `prop` on this receiver, when it has
    /// one. This is what makes `box.callback(x)` a call rather than an error.
    /// A field holding a function, and whether the field itself is optional.
    ///
    /// `o.m?.()` needs the second half: the type is `(() => T) | undefined`,
    /// which matching `Ty::Fn` exactly does not see, so the property looked
    /// like it was not there at all.
    pub(super) fn callable_field(&mut self, recv: &Ty, prop: &str) -> Option<(Arc<crate::ty::FnTy>, bool)> {
        // A field every member of a union declares at one type is readable
        // without narrowing, and one holding a function is callable for the
        // same reason: the read is the switch over the tag the object already
        // carries, and the call is through whatever came out. `const g = x.go;
        // g()` compiled and `x.go()` did not, which is one mechanism reached
        // by two spellings.
        if let Ty::Union(u) = recv {
            let info = self.a.unions.get(*u as usize)?;
            if prop == info.tag {
                return None;
            }
            let mut common: Option<Ty> = None;
            for (_, o) in &info.members {
                let f = self.a.member_fields(o).iter().find(|f| f.name == prop)?;
                match &common {
                    None => common = Some(f.ty.clone()),
                    Some(t) if *t == f.ty => {}
                    Some(t) => common = Some(crate::ty::same_but_receiver(t, &f.ty)?),
                }
            }
            let ty = self.inferred_field_type(common?);
            return match ty.inner() {
                Ty::Fn(f) => Some((Arc::clone(f), ty.is_opt())),
                _ => None,
            };
        }
        if let Ty::Sum(s) = recv {
            let members = self.a.sums.get(*s as usize)?.members.clone();
            if members.is_empty() {
                return None;
            }
            let mut common: Option<Ty> = None;
            for member in &members {
                let f = match member.inner() {
                    Ty::Shape(i) | Ty::Iface(i) => {
                        self.a.shapes.get(*i as usize)?.field(prop)?.1.ty.clone()
                    }
                    Ty::Fn(sig) => {
                        self.a.shapes.get(sig.properties? as usize)?.field(prop)?.1.ty.clone()
                    }
                    Ty::Class(c) => {
                        if !self.a.class_member_visible(c, prop) {
                            return None;
                        }
                        self.a
                            .classes
                            .get(c)?
                            .field(prop)
                            .map(|(_, f)| f.ty.clone())
                            .or_else(|| self.a.proto_slot(c, prop).map(|(_, f)| f.ty))?
                    }
                    _ => return None,
                };
                match &common {
                    None => common = Some(f),
                    Some(t) if *t == f => {}
                    Some(t) => common = Some(crate::ty::same_but_receiver(t, &f)?),
                }
            }
            let ty = self.inferred_field_type(common?);
            return match ty.inner() {
                Ty::Fn(f) => Some((Arc::clone(f), ty.is_opt())),
                _ => None,
            };
        }
        let ty = match recv {
            Ty::Fn(sig) => {
                self.a.shapes.get(sig.properties? as usize)?.field(prop).map(|(_, f)| &f.ty)
            }
            // An interface's members are the layout's fields, and a call
            // through one goes to the witness's table rather than to a slot of
            // the value. Which of the two it is belongs to the builder; what
            // the signature is, is the same question either way.
            Ty::Shape(i) | Ty::Iface(i) => {
                self.a.shapes.get(*i as usize)?.field(prop).map(|(_, f)| &f.ty)
            }
            Ty::Class(c) => self.a.classes.get(c)?.field(prop).map(|(_, f)| &f.ty),
            _ => None,
        };
        let proto;
        let ty = match ty {
            Some(t) => t,
            None => {
                let Ty::Class(c) = recv else { return None };
                proto = self.a.proto_slot(c, prop)?.1.ty;
                &proto
            }
        };
        let ty = self.inferred_field_type(ty.clone());
        match ty.inner() {
            Ty::Fn(f) => Some((Arc::clone(f), ty.is_opt())),
            _ => None,
        }
    }

    /// The same question for a C function, which is a field like any other and
    /// is not a `Ty::Fn`: `int32` and `float64` are both `number` here, so the
    /// signature has to travel rather than be recovered from the parameters.
    pub(super) fn foreign_field(
        &self,
        recv: &Ty,
        prop: &str,
    ) -> Option<Arc<crate::ty::ForeignSig>> {
        let ty = match recv {
            Ty::Shape(i) => self.a.shapes.get(*i as usize)?.field(prop).map(|(_, f)| &f.ty),
            _ => None,
        }?;
        match ty.inner() {
            Ty::Foreign(sig) => Some(Arc::clone(sig)),
            _ => None,
        }
    }
}

/// The union of two string literal types, or `None` if either is something
/// else. Two arms of a conditional, or two branches returning different
/// literals, produce the set of what they can be rather than one of them.
fn join_str_lits(a: &Ty, b: &Ty) -> Option<Ty> {
    let mut vs: Vec<String> = Vec::new();
    for t in [a, b] {
        match t {
            Ty::StrLit(v) => vs.push(v.clone()),
            Ty::StrSet(xs) => vs.extend(xs.iter().cloned()),
            _ => return None,
        }
    }
    vs.sort();
    vs.dedup();
    Some(if vs.len() == 1 { Ty::StrLit(vs.remove(0)) } else { Ty::StrSet(vs) })
}


fn object_literal_str(o: &ObjectExpression<'_>, name: &str) -> Option<String> {
    for prop in &o.properties {
        let ObjectPropertyKind::ObjectProperty(pr) = prop else { continue };
        if pr.computed || prop_name(&pr.key).as_deref() != Some(name) {
            continue;
        }
        // A whole-number discriminant is filed under its decimal text, the
        // same way a string one is filed under itself.
        match &pr.value {
            Expression::StringLiteral(sl) => return Some(sl.value.as_str().to_string()),
            Expression::NumericLiteral(nl) => {
                return crate::infer::decl::whole(nl.value).map(|v| v.to_string())
            }
            _ => {}
        }
    }
    None
}

/// `[]`, which is a list with nothing in it to read a type from.
fn is_empty_array(e: &Expression<'_>) -> bool {
    matches!(e, Expression::ArrayExpression(a) if a.elements.is_empty())
}

/// The function a literal's method property is: `m() {}` written as a
/// method, or `m: function (this: T) {}` declaring its receiver. A property
/// holding an arrow or a plain `function` is an ordinary closure.
fn literal_method<'a>(pr: &'a ObjectProperty<'a>) -> Option<&'a Function<'a>> {
    let Expression::FunctionExpression(f) = &pr.value else { return None };
    (pr.method || f.this_param.is_some()).then_some(&**f)
}

/// Two functions of one parameter list in one array literal: the element
/// type is the one both are, which is a function answering `void` where
/// either does, since a caller of a `() => void` reads nothing back, and the
/// one return where the returns agree.
fn join_fns(a: &Ty, b: &Ty) -> Option<Ty> {
    let (Ty::Fn(x), Ty::Fn(y)) = (a.inner(), b.inner()) else { return None };
    if x.params != y.params || x.construct || y.construct || x.ret == y.ret {
        return None;
    }
    if x.ret != Ty::Void && y.ret != Ty::Void {
        return None;
    }
    let mut joined = (**x).clone();
    joined.ret = Ty::Void;
    joined.min_args = x.min_args.min(y.min_args);
    Some(Ty::Fn(Arc::new(joined)))
}

/// The class a construct signature's value builds, where it is a class's own
/// constructor rather than any function that answers one.
pub fn class_constructed(sig: &crate::ty::FnTy) -> Option<String> {
    match &sig.ret {
        Ty::Class(c) if sig.construct => Some(c.clone()),
        _ => None,
    }
}

impl<'a> Infer<'a> {
    /// A `const` written `= null` or `= undefined`, whose narrowing to that
    /// value is the binding's own and cannot be the wrong one a closure's
    /// store leaves behind.
    fn const_initialised_absent(&self, s: SymbolId) -> bool {
        self.const_initializers.get(&s).is_some_and(|init| match init.expression.without_parentheses() {
            Expression::NullLiteral(_) => true,
            Expression::Identifier(id) => id.name == "undefined",
            Expression::UnaryExpression(u) => u.operator == UnaryOperator::Void,
            _ => false,
        })
    }
}

/// A type with one value, which a read typed as it is built as that value
/// rather than loaded. A binding a closure assigns is never read that way:
/// `let s: T | undefined = undefined; run(() => { s = new T() }); s` is typed
/// `undefined` by the narrowing `tsc` does too, and node reads what the
/// closure stored. `undefined` and `null` are never read that way at all,
/// above: a binding holding one is the same value at its declared type, and
/// the narrowing is the one place `tsc` is unsound in a way a program relies
/// on, `const early: T | undefined = s` carrying the same wrong `undefined`.
/// Except where the declared type does not fit the position and the narrowed
/// one does: `if (data === undefined) make(data)` passes `string | JsValue |
/// undefined` as a `string | undefined` only because the test narrowed it.
/// Its other branch narrows to `never`, which stays: a `never` goes anywhere,
/// as `tsc` lets it. What reads a member off one is `Infer::never_object`.
fn is_unit(t: &Ty) -> bool {
    matches!(t, Ty::Undef | Ty::Null | Ty::Void | Ty::Never | Ty::StrLit(_) | Ty::BoolLit(_))
        || matches!(t, Ty::NumSet(v) if v.len() == 1)
}

/// Whether a link of a chain after its first `?.` is a private field, which
/// `tsc` refuses (TS18030). What is in front of the first `?.` is the value
/// the chain starts from and may read one.
fn chain_names_private(e: &ChainElement<'_>) -> bool {
    fn optional_in(e: &Expression<'_>) -> bool {
        match e.without_parentheses() {
            Expression::PrivateFieldExpression(p) => p.optional || optional_in(&p.object),
            Expression::StaticMemberExpression(m) => m.optional || optional_in(&m.object),
            Expression::ComputedMemberExpression(m) => m.optional || optional_in(&m.object),
            Expression::CallExpression(c) => c.optional || optional_in(&c.callee),
            _ => false,
        }
    }
    fn private_after(e: &Expression<'_>) -> bool {
        match e.without_parentheses() {
            Expression::PrivateFieldExpression(p) => p.optional || optional_in(&p.object) || private_after(&p.object),
            Expression::StaticMemberExpression(m) => private_after(&m.object),
            Expression::ComputedMemberExpression(m) => private_after(&m.object),
            Expression::CallExpression(c) => private_after(&c.callee),
            _ => false,
        }
    }
    match e {
        ChainElement::PrivateFieldExpression(_) => true,
        ChainElement::StaticMemberExpression(m) => private_after(&m.object),
        ChainElement::ComputedMemberExpression(m) => private_after(&m.object),
        ChainElement::CallExpression(c) => private_after(&c.callee),
        _ => false,
    }
}

impl<'a> Infer<'a> {
    /// A property read narrowed by the tests and stores on the path to it,
    /// except that a store alone never narrows one to a constant: `tsc`
    /// keeps `s.chunk = null` in force across a call that may have stored
    /// something else there, which is its documented unsoundness, and a
    /// constant read in its place is a wrong answer rather than a wrong type.
    /// A test that proves the constant, `typeof o.mode === "string"` over
    /// `Layout | "auto"`, still does.
    fn member_flow_ty(&mut self, e: &'a Expression<'a>, declared: Ty) -> Ty {
        match self.flow_ty(e, &declared) {
            Some(f) if f != declared && constant_like(&f) && !constant_like(&declared) => {
                self.tested_flow_ty(e, &declared).unwrap_or(declared)
            }
            Some(f) => f,
            None => declared,
        }
    }
}

fn constant_like(t: &Ty) -> bool {
    match t {
        Ty::Null | Ty::Undef | Ty::Never | Ty::BoolLit(_) | Ty::StrLit(_) => true,
        Ty::NumSet(v) => v.len() == 1,
        _ => false,
    }
}

impl Infer<'_> {
    /// Whether a class has `name` as a method rather than a field: `typeof`
    /// of one asks whether an instance has it, which is never a value.
    fn has_plain_method(&self, recv: &Ty, name: &str) -> bool {
        let Ty::Class(c) = recv.inner() else { return false };
        self.a.classes.get(c).is_some_and(|ci| ci.methods.contains_key(name) && ci.field(name).is_none())
    }

    /// Whether a class or one of its bases declares `name` as a method with
    /// type parameters of its own, which has no value to read but is there.
    fn has_generic_method(&self, recv: &Ty, name: &str) -> bool {
        let Ty::Class(c) = recv.inner() else { return false };
        let mut at = Some(c.clone());
        while let Some(cls) = at {
            if self.generic_methods.contains_key(&(cls.clone(), name.to_string())) {
                return true;
            }
            at = self.a.classes.get(&cls).and_then(|ci| ci.base.clone());
        }
        false
    }
}

/// Whether a member of a value this compiler lays out is one of its methods,
/// which `typeof` answers without reading: a generator's three steps, and
/// whatever the API table declares on its surface.
pub(crate) fn native_method(recv: &Ty, name: &str) -> bool {
    match recv.inner() {
        Ty::Gen(..) | Ty::AsyncGen(_) => matches!(name, "next" | "return" | "throw"),
        Ty::Class(_) | Ty::Shape(_) | Ty::Iface(_) | Ty::Union(_) | Ty::Sum(_) | Ty::Unknown | Ty::Any => false,
        other => crate::api::method(other, name).is_some(),
    }
}

/// A path of names, which evaluating has no effect and reading twice answers
/// alike: `it`, `this.it`, `state.source.it`.
pub(crate) fn reads_nothing(e: &Expression<'_>) -> bool {
    match e.without_parentheses() {
        Expression::Identifier(_) | Expression::ThisExpression(_) => true,
        Expression::StaticMemberExpression(m) => !m.optional && reads_nothing(&m.object),
        _ => false,
    }
}

/// Match a generic function's parameter or return annotation against a
/// contextual concrete type to bind type parameters for value instantiation.
fn unify_generic_hint(
    ann: &TSType<'_>,
    got: &Ty,
    names: &[String],
    out: &mut HashMap<String, Ty>,
) {
    match ann {
        TSType::TSParenthesizedType(p) => unify_generic_hint(&p.type_annotation, got, names, out),
        TSType::TSTypeOperatorType(o)
            if o.operator == oxc_ast::ast::TSTypeOperatorOperator::Readonly =>
        {
            unify_generic_hint(&o.type_annotation, got, names, out);
        }
        TSType::TSTypeReference(tr) => {
            if let TSTypeName::IdentifierReference(id) = &tr.type_name {
                let name = id.name.as_str();
                if tr.type_arguments.is_none() && names.iter().any(|n| n == name) {
                    let concrete = !matches!(got, Ty::Unknown | Ty::Any | Ty::Never | Ty::Error);
                    match out.get(name) {
                        None => {
                            out.insert(name.to_string(), got.clone());
                        }
                        Some(prev)
                            if concrete && matches!(prev, Ty::Unknown | Ty::Any | Ty::Never) =>
                        {
                            out.insert(name.to_string(), got.clone());
                        }
                        _ => {}
                    }
                    return;
                }
                if let Some(targs) = &tr.type_arguments {
                    match (name, got.inner()) {
                        ("Array" | "ReadonlyArray" | "ArrayLike", Ty::Array(e))
                        | ("Promise", Ty::Promise(e))
                        | ("Set", Ty::Set(e))
                        | ("Iterable", Ty::Gen(e, ..) | Ty::Array(e) | Ty::Set(e))
                            if !targs.params.is_empty() =>
                        {
                            unify_generic_hint(&targs.params[0], e, names, out);
                        }
                        ("Map", Ty::Map(k, v)) if targs.params.len() >= 2 => {
                            unify_generic_hint(&targs.params[0], k, names, out);
                            unify_generic_hint(&targs.params[1], v, names, out);
                        }
                        _ => {}
                    }
                }
            }
        }
        TSType::TSArrayType(arr) => {
            if let Ty::Array(e) = got.inner() {
                unify_generic_hint(&arr.element_type, e, names, out);
            }
        }
        TSType::TSTupleType(t) => {
            if let Ty::Tuple(items) = got.inner() {
                for (m, g) in t.element_types.iter().zip(items.iter()) {
                    if let Some(x) = m.as_ts_type() {
                        unify_generic_hint(x, g, names, out);
                    }
                }
            }
        }
        TSType::TSFunctionType(f) => {
            if let Ty::Fn(sig) = got.inner() {
                for (w, g) in f.params.items.iter().zip(&sig.params) {
                    if let Some(wa) = w.type_annotation.as_ref() {
                        unify_generic_hint(&wa.type_annotation, g, names, out);
                    }
                }
                unify_generic_hint(&f.return_type.type_annotation, &sig.ret, names, out);
            }
        }
        TSType::TSUnionType(u) => {
            let non_null: Vec<&TSType<'_>> = u
                .types
                .iter()
                .filter(|t| !matches!(t, TSType::TSUndefinedKeyword(_) | TSType::TSNullKeyword(_)))
                .collect();
            if non_null.len() == 1 {
                unify_generic_hint(non_null[0], got.inner(), names, out);
            }
        }
        _ => {}
    }
}

fn well_known_symbol_prop(e: &Expression<'_>) -> Option<&'static str> {
    let Expression::StaticMemberExpression(m) = e.without_parentheses() else {
        return None;
    };
    if !m.object.is_specific_id("Symbol") {
        return None;
    }
    match m.property.name.as_str() {
        "toStringTag" => Some("toStringTag"),
        "dispose" => Some("dispose"),
        "asyncDispose" => Some("asyncDispose"),
        "toPrimitive" => Some("toPrimitive"),
        "match" => Some("match"),
        "matchAll" => Some("matchAll"),
        "replace" => Some("replace"),
        "search" => Some("search"),
        "split" => Some("split"),
        "species" => Some("species"),
        "unscopables" => Some("unscopables"),
        "hasInstance" => Some("hasInstance"),
        _ => None,
    }
}
