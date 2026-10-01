//! Pass A over expressions: what a call, a member, an operator or a literal
//! answers, and the narrowing a test implies.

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
        match t.inner() {
            Ty::Array(x) | Ty::Iter(x) | Ty::Set(x) | Ty::Gen(x) => (**x).clone(),
            Ty::TypedArray(p) => p.elem_ty(),
            Ty::Str => Ty::Str,
            Ty::Tuple(items) => {
                let items = items.clone();
                self.tuple_walk(&items, span, "a spread")
            }
            Ty::Map(k, v) => Ty::tuple(vec![(**k).clone(), (**v).clone()]),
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
        let e = self.spread_elem(t, sp.span);
        self.a.spread_elems.insert(sp.argument.node_id(), e.clone());
        e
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

    pub(super) fn tc_expr(&mut self, e: &'a Expression<'a>, hint: Option<&Ty>) -> Ty {
        let id = e.node_id();
        // A literal in a tagged position is one of that type's members, and
        // which one its syntax already says. Passing the tagged type down
        // would give the elements no hint at all, so `["a"]` in an `unknown`
        // came out a `string[]` and then did not fit.
        let refined = hint.and_then(|h| self.member_hint(e, h));
        let t = self.tc_expr_inner(e, refined.as_ref().or(hint));
        if self.flow_shadow {
            self.shadow_flow(e, &t);
        }
        self.set_ty(id, t)
    }

    fn shadow_flow(&mut self, e: &'a Expression<'a>, got: &Ty) {
        if self.quiet {
            return;
        }
        let Expression::Identifier(id) = e else { return };
        let Some(s) = self.sym_of(id) else { return };
        let Some(declared) = self.var_ty_of(s).cloned() else { return };
        let key = format!("v{}", s.index());
        if !self.narrowed.contains_key(&key) && *got != declared {
            return;
        }
        let Some(new) = self.flow_ty(e, &declared) else { return };
        let (line, col) = crate::driver::line_col(self.graph.unit(self.file).source, id.span.start as usize);
        if new == *got {
            eprintln!("FLOWSAME");
        } else {
            eprintln!(
                "FLOWDIFF {}:{line}:{col} {} old={} new={} declared={}",
                self.graph.unit(self.file).display(),
                id.name,
                self.a.show(got),
                self.a.show(&new),
                self.a.show(&declared)
            );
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

    /// The member of a tagged type a literal is going to be.
    ///
    /// The expression is checked before the type: this runs for every
    /// expression that has a hint at all, and reaching for a tagged type's
    /// member list first meant copying one per expression in the program.
    fn member_hint(&self, e: &Expression<'a>, hint: &Ty) -> Option<Ty> {
        let want: fn(&Ty) -> bool = match e {
            Expression::ArrayExpression(_) => |t| matches!(t, Ty::Array(_)),
            Expression::ObjectExpression(_) => |t| matches!(t, Ty::Dict(_) | Ty::Shape(_)),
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
            let fields = |m: &Ty| match m {
                Ty::Shape(i) => self.a.shapes.get(*i as usize),
                _ => None,
            };
            // Literal property values rule out incompatible members before a
            // contextual type is chosen. Keys alone cannot distinguish two
            // variants that both declare `done` and `value`.
            let fits = |shape: &Shape| {
                if keys.len() == o.properties.len()
                    && shape.fields.iter().any(|f| {
                        !keys.contains(&f.name) && !f.ty.nullish().is_some_and(|n| n.undef)
                    })
                {
                    return false;
                }
                o.properties.iter().all(|p| {
                    let ObjectPropertyKind::ObjectProperty(p) = p else { return true };
                    let Some(name) = crate::infer::decl::prop_name(&p.key) else { return true };
                    let Some((_, field)) = shape.field(&name) else { return false };
                    let literal = match p.value.without_parentheses() {
                        Expression::BooleanLiteral(b) => Ty::BoolLit(b.value),
                        Expression::StringLiteral(s) => Ty::StrLit(s.value.to_string()),
                        Expression::NumericLiteral(n) => crate::infer::decl::whole(n.value)
                            .map_or(Ty::Num, |v| Ty::NumSet(vec![v])),
                        Expression::NullLiteral(_) => Ty::Null,
                        _ => return true,
                    };
                    self.compatible(&literal, &field.ty)
                })
            };
            // The member whose field list is exactly what was written, and
            // failing that the one that has room for all of it, which is what
            // an optional field on a member allows.
            let exact = members.iter().find(|m| {
                fields(m).is_some_and(|s| {
                    fits(s) && s.fields.len() == keys.len()
                        && keys.iter().all(|k| s.field(k).is_some())
                })
            });
            let covers = || {
                members.iter().find(|m| {
                    fields(m).is_some_and(|s| fits(s) && keys.iter().all(|k| s.field(k).is_some()))
                })
            };
            if let Some(m) = exact.or_else(covers) {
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
                let fits = |v: &Ty| {
                    matches!(
                        (first, v.inner()),
                        ("string", Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
                            | ("number", Ty::Num | Ty::NumSet(_))
                            | ("boolean", Ty::Bool | Ty::BoolLit(_))
                            | ("array", Ty::Array(_) | Ty::Tuple(_))
                            | ("object", Ty::Dict(_) | Ty::Shape(_))
                    )
                };
                let hit =
                    members.iter().find(|m| matches!(m, Ty::Dict(v) if fits(v)));
                if let Some(m) = hit {
                    return Some(m.clone());
                }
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
            if let Some(Some(first)) = kinds.next() {
                if kinds.all(|k| k == Some(first)) {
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
                // A tuple member is picked by its length as well: two of them
                // in one sum differ by how many elements they hold, which is
                // exactly what the literal wrote.
                let n = a.elements.len();
                let kinds: Vec<Option<&str>> =
                    a.elements.iter().filter_map(|el| el.as_expression()).map(kind).collect();
                let tuple = members.iter().find(|m| match m {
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
                });
                if let Some(m) = tuple {
                    return Some(m.clone());
                }
            }
        }
        members.into_iter().find(want)
    }

    fn tc_expr_inner(&mut self, e: &'a Expression<'a>, hint: Option<&Ty>) -> Ty {
        if let Some(class) = self.class_value(e)
            && self.a.classes.contains_key(&class)
        {
            return Ty::Fn(Box::new(self.class_value_type(&class)));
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
                let as_value = hint.is_some_and(|h| h.inner() == &Ty::RegExp);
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
                for x in &t.expressions {
                    let ty = self.tc_expr(x, None);
                    if matches!(ty, Ty::Void) {
                        self.err(x.span(), format!("cannot interpolate a `{}`", self.a.show(&ty)));
                    }
                }
                Ty::Str
            }
            Expression::ParenthesizedExpression(p) => self.tc_expr(&p.expression, hint),
            Expression::TSNonNullExpression(p) => {
                let t = self.tc_expr(&p.expression, None);
                t.inner().clone()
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
                    return self.tc_expr(&a.expression, hint);
                }
                let want = self.resolve(&a.type_annotation);
                // `never` is the bottom type, so nothing is one and the
                // assertion cannot be checked. What it can be is the identity:
                // the expression keeps its value and its type, and whatever
                // position it is going into has to accept that type on its own
                // terms. That is the only reading with no reinterpretation in
                // it, and it is what `styleText(codes as never, text)` means.
                if want == Ty::Never {
                    return self.tc_expr(&a.expression, hint);
                }
                let asserted = match a.expression.without_parentheses() {
                    Expression::ObjectExpression(o) => Some(o.node_id()),
                    _ => None,
                };
                let outer = std::mem::replace(&mut self.asserted_literal, asserted);
                let got = self.tc_expr(&a.expression, Some(&want));
                self.asserted_literal = outer;
                // A constructor remains the same runtime value through an
                // `any` assertion. Preserve its known entry and layout so a
                // factory can return it through a construct signature.
                if matches!(&a.type_annotation, TSType::TSAnyKeyword(_))
                    && matches!(&got, Ty::Fn(sig) if sig.produces_constructor())
                {
                    return got;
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
                let narrowing = (matches!(got.inner(), Ty::Sum(_) | Ty::Unknown)
                    && (self.tagged_member_of(got.inner(), &want).is_some()
                        || (*got.inner() == Ty::Unknown && self.a.reads_from_unknown(&want))))
                    // A record of `unknown`s, which is what `"k" in u` leaves an
                    // `unknown` as, read at a layout the way the `unknown` would
                    // have been.
                    || (matches!(got.inner(), Ty::Dict(v) if **v == Ty::Unknown)
                        && !matches!(want.inner(), Ty::Dict(_))
                        && self.a.reads_from_unknown(&want))
                    // `u as object`, and any sum of members `unknown` has: the
                    // tag says which one is in there.
                    || (*got.inner() == Ty::Unknown
                        && self.a.tagged_members(want.inner()).is_some_and(|ms| {
                            let within = self.a.tagged_members(&Ty::Unknown).unwrap_or_default();
                            ms.iter().all(|m| within.contains(m))
                        }));
                // `x as T` where `x` is `T | undefined` is `x!` written the
                // other way round, and it is how a great deal of TypeScript
                // is written: `f32[0] as number` after an indexed read, which
                // this refused while `f32[0]!` was accepted. The nullish part
                // is the whole of what is being asserted away, so the value in
                // hand is already a `T` and reading it out is what `!` does.
                let unwrapping = got.is_opt()
                    && (*got.inner() == want || (!want.is_opt() && self.compatible(got.inner(), &want)));
                let indexed = matches!(&want, Ty::Indexed { object, .. } if self.compatible(&got, object));
                // `event as KeyEvent`: a base narrowed to a class under it,
                // which the builder tests the way `instanceof` does and stops
                // on where the value is something else.
                let downcast = Self::downcast_base(&self.a, &got, &want).is_some();
                if !narrowing
                    && !downcast
                    && !unwrapping
                    && !indexed
                    && !crate::ty::reads_unknown_slots(&got, &want)
                    && got != want
                    && !(got.is_num() && want.is_num())
                    && !(got.is_str() && want.is_str())
                    && !self.compatible(&got, &want)
                    && !(matches!(got.inner(), Ty::Iface(_)) && self.compatible(&want, &got))
                    && !self.rebrand(&got, &want)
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
                    if let Some(declared) = self.var_ty_of(s).cloned()
                        && let Some(t) = self.flow_ty(e, &declared)
                        && t != declared
                    {
                        return t;
                    }
                    if let Some(t) = self.destructured_ty(s) {
                        return t;
                    }
                    if let Some((module, member)) = self.a.imports.get(&s).cloned() {
                        if let Some(t) =
                            crate::infer::port_property(&self.a, self.file, &module, &member)
                        {
                            return t;
                        }
                        if let Some(t) = crate::api::property(&module, &member) {
                            return t;
                        }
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
                    match self.var_ty_of(s) {
                        Some(t) => t.clone(),
                        None => match self.fn_sig(id.name.as_str()) {
                            Some(f) => Ty::Fn(Box::new(f.as_value())),
                            // A generic one, whose value is the body compiled
                            // at the widest each of its parameters admits.
                            None => {
                                let file = self.file as usize;
                                match self.generic_fns[file].get(id.name.as_str()).cloned() {
                                    Some(g) => self
                                        .generic_as_value(&g, id.node_id())
                                        .unwrap_or(Ty::Num),
                                    // A function declared inside a body,
                                    // below this use. It is bound where it
                                    // is written rather than hoisted, and
                                    // saying so beats the `number` an
                                    // unbound name answers.
                                    None if self.local_is_function(id) => {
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
                                    None => Ty::Num,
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
                    let r = self.tc_expr(&t.expression, hint).inner().clone();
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
                let t = self.tc_expr(&a.argument, None);
                if matches!(t.inner(), Ty::Unknown) {
                    let promise = Ty::Promise(Box::new(Ty::Unknown));
                    for source in &self.a.described {
                        if matches!(source, Ty::Promise(_)) {
                            self.compatible(source, &promise);
                        }
                    }
                    return t;
                }
                match t.inner() {
                    Ty::Promise(inner) => (**inner).clone(),
                    other => other.clone(),
                }
            }
            // `yield v` hands `v` to whoever called `next()`. What comes back
            // in is always `undefined`, because `next(v)` with an argument is
            // an error: carrying the sent value would need the third parameter
            // of `Generator`, which nothing here reads.
            Expression::YieldExpression(y) => {
                let Some(want) = self.yield_ty.clone() else {
                    self.err(y.span, "`yield` outside a generator function");
                    return Ty::Undef;
                };
                // `yield* inner` hands over everything `inner` hands over.
                // Its own value is `inner`'s `return` value, which is always
                // `undefined` here because a generator that returns one is
                // rejected above.
                // A generator that did not say what it yields is read once for
                // it: what each `yield` hands over is recorded, and nothing is
                // held to a type there is not one of yet.
                if self.yield_probe.is_some() {
                    let handed = match &y.argument {
                        Some(e) => {
                            let got = self.tc_expr(e, None);
                            if y.delegate {
                                match got.inner() {
                                    Ty::Gen(t) | Ty::AsyncGen(t) | Ty::Array(t) | Ty::Iter(t) | Ty::Set(t) => (**t).clone(),
                                    Ty::Str => Ty::Str,
                                    _ => Ty::Error,
                                }
                            } else {
                                got.widen_lits()
                            }
                        }
                        None => Ty::Undef,
                    };
                    if let Some(seen) = &mut self.yield_probe
                        && !seen.contains(&handed)
                    {
                        seen.push(handed);
                    }
                    return Ty::Undef;
                }
                if y.delegate {
                    let Some(e) = &y.argument else {
                        self.err(y.span, "`yield*` needs something to delegate to");
                        return Ty::Undef;
                    };
                    let got = self.tc_expr(e, None);
                    let inner = match got.inner() {
                        Ty::Gen(t) | Ty::Array(t) | Ty::Iter(t) | Ty::Set(t) => (**t).clone(),
                        Ty::Str => Ty::Str,
                        // Delegating to an async generator suspends on every
                        // step, which only an `async function*` can do.
                        Ty::AsyncGen(t) => {
                            if !self.in_async {
                                self.err(
                                    e.span(),
                                    format!("`yield* {}` suspends, so it needs an `async function*`", self.a.show(&got)),
                                );
                            }
                            (**t).clone()
                        }
                        other => {
                            self.err(
                                e.span(),
                                format!("`yield*` needs a generator, array, iterator, set or string, got `{}`", self.a.show(other)),
                            );
                            return Ty::Undef;
                        }
                    };
                    self.check_assign(e.span(), &inner, &want);
                    return Ty::Undef;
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
                Ty::Undef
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
                if let Some(t) = self.private_key(p).and_then(|k| self.narrowed.get(&k).cloned()) {
                    return t;
                }
                self.tc_member_of(obj.inner().clone(), &name, p.span)
            }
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
                    && self.graph.evaluator(self.file).configuration_type(&u.argument).is_some()
                {
                    return Ty::Str;
                }
                // `delete (proto as any).name` on a local holding a layout:
                // the property is taken off what the local is read as from
                // here, which is what a later `Object.assign` from it
                // copies. The layout itself keeps the slot, so there is
                // nothing to type the argument as.
                if u.operator == UnaryOperator::Delete
                    && let Some((sym, name)) = self.deleted_off_local(&u.argument)
                {
                    self.clear_path(&format!("v{}.{}", sym.index(), name));
                    self.deleted.entry(sym).or_default().insert(name);
                    return Ty::Bool;
                }
                let a = self.tc_expr(&u.argument, None);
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
                        if !a.is_num()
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
                        Ty::Str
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
                        if let Some(key) = self.path_key(&u.argument) {
                            self.clear_path(&key);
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
                        Some(false) => return Ty::Bool,
                        None => {}
                    }
                }
                let lt = self.tc_expr(&l.left, hint);
                if !(lt.is_bool() || lt.is_num() || lt.is_str() || lt.is_opt() || lt.is_ptr())
                    && lt != Ty::Error
                    && !(lt == Ty::Void && l.operator == LogicalOperator::Coalesce)
                {
                    let shown = self.a.show(&lt).to_string();
                    self.err(l.left.span(), format!("`{shown}` is not usable as a condition"));
                }
                // The left operand of `??` and the true branch of `||` have
                // already been tested, so the result cannot be nullish there.
                let narrowed = match l.operator {
                    LogicalOperator::And => lt.clone(),
                    _ => lt.inner().clone(),
                };
                // The right operand is only reached when the left decided
                // it, so it is typed knowing that: `s && s.length` reaches the
                // property because `s` was truthy, and `a ?? b` reaches `b`
                // because `a` was not there.
                let saved = match l.operator {
                    LogicalOperator::And => self.narrow(&l.left, true),
                    LogicalOperator::Or => self.narrow(&l.left, false),
                    LogicalOperator::Coalesce => Vec::new(),
                };
                let rt = self.tc_expr(&l.right, Some(&narrowed));
                self.unnarrow(saved);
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
                        } else if falsy == Ty::Never || self.compatible(&falsy, &rt) {
                            rt
                        } else if self.compatible(&rt, &falsy) {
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
                        } else if self.compatible(&rt, &narrowed) {
                            narrowed
                        } else if self.compatible(&narrowed, &rt) {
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
                let saved = self.narrow(&c.test, true);
                // An arm that is an empty list says nothing about what it
                // holds, and the other arm is what a reader reads it from:
                // `cond ? [] : [x]` is a list of whatever `x` is. So the arm
                // that can be typed goes first.
                let empty_first = hint.is_none() && is_empty_array(&c.consequent);
                let (a, b);
                if empty_first {
                    let alt = self.tc_expr(&c.alternate, None);
                    a = self.tc_expr(&c.consequent, Some(&alt));
                    self.unnarrow(saved);
                    b = alt;
                    return if self.compatible(&a, &b) { b } else { self.either(c.span, &a, &b) };
                }
                let a = self.tc_expr(&c.consequent, hint);
                self.unnarrow(saved);
                if hint.is_none()
                    && let Some(joined) = self.joined_literal_arms(c, &a)
                {
                    return joined;
                }
                let saved = self.narrow(&c.test, false);
                // Both arms answer to the same context, so the second is typed
                // against the hint rather than against the first arm wherever
                // literal types are in play. Otherwise the first arm has
                // already narrowed to `"a"` and `cond ? "a" : "b"` cannot type.
                // A `Sum` for the same reason: both arms are members of it,
                // so typing the second against the first answers what the
                // first happened to be. `b ? "*" : ["q", 2]` under
                // `[string, number] | "*"` typed the array against `"*"` and
                // reported that it holds a `string` and a `number`.
                let lit_hint = hint.filter(|h| {
                    matches!(
                        h.inner(),
                        Ty::StrLit(_) | Ty::StrSet(_) | Ty::Union(_) | Ty::Sum(_)
                    )
                });
                // An arm that is `undefined` or `null` says nothing about the
                // other, which takes the position's hint instead:
                // `ok ? undefined : { version: (v) => v }` as a `View | undefined`.
                let after_absent = hint.filter(|_| matches!(a, Ty::Undef | Ty::Null));
                let b = self.tc_expr(&c.alternate, after_absent.or(lit_hint).or(Some(&a)));
                self.unnarrow(saved);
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
                // One arm or the other, so where neither stands in for the
                // other the answer is both. Before there was a general union
                // that had to be an error.
                if self.compatible(&b, &a) {
                    return a;
                }
                if self.compatible(&a, &b) {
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
                let target = self.tc_target(&a.left);
                match a.operator {
                    AssignmentOperator::Assign => {
                        let got = self.tc_expr(&a.right, Some(&target));
                        self.check(a.right.span(), &got, &target);
                        if let AssignmentTarget::StaticMemberExpression(member) = &a.left
                            && matches!(self.a.ty.get(&member.object.node_id()).map(Ty::inner), Some(Ty::Fn(_)))
                        {
                            self.check(a.right.span(), &target, &Ty::Unknown);
                        }
                        // A store is what a path holds from here on, which is
                        // the same kind of fact a test proves and is recorded
                        // the same way. It is what makes a variable given a
                        // value on the branch where it had none readable after
                        // the branch rejoins.
                        // The expression is worth what was stored, which `tsc`
                        // types as the right side: `set(k, (v = f()))` hands
                        // over a `string` where `v` may also be absent.
                        let present = target.inner();
                        let worth = (target.is_opt() && !got.is_opt() && got.widen_lits() == *present)
                            .then(|| present.clone());
                        match self.assign_key(&a.left) {
                            Some(key) => {
                                self.clear_path(&key);
                                // An `any` stored into a declared type leaves
                                // the path at what it was declared, which is
                                // `tsc`'s rule: `later = JSON.parse(text)` read
                                // `later.n` off an `unknown` afterwards.
                                let held = if *got.inner() == Ty::Unknown && *target.inner() != Ty::Unknown { target.clone() } else { got };
                                self.narrowed.insert(key, held);
                            }
                            None => self.clear_target(&a.left),
                        }
                        if let Some(worth) = worth {
                            return worth;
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
                        let ok = (target.is_num() && got.is_num())
                            || big
                            || (target == Ty::Str
                                && a.operator == AssignmentOperator::Addition
                                && !matches!(got, Ty::Array(_) | Ty::Class(_) | Ty::Void))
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
                        self.clear_target(&a.left);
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
                        // `a &&= b` reads `b` only where `a` was truthy, so
                        // `n &&= n + 1` on a `number | null` adds to a number:
                        // the right side is typed under that, as the right of
                        // `a && b` is.
                        let key = self.assign_key(&a.left);
                        let truthy = (a.operator == AssignmentOperator::LogicalAnd && target.is_opt())
                            .then(|| key.clone())
                            .flatten()
                            .map(|k| { let prev = self.narrowed.insert(k.clone(), target.inner().clone()); (k, prev) });
                        let got = self.tc_expr(&a.right, Some(&want));
                        if let Some((k, prev)) = truthy {
                            match prev {
                                Some(t) => { self.narrowed.insert(k, t); }
                                None => { self.narrowed.remove(&k); }
                            }
                        }
                        // What is stored has to fit the target as declared:
                        // `text ??= await read()` where `read` may answer
                        // nothing leaves `text` possibly absent, which is a
                        // narrowing not taken rather than an error.
                        let stored_may_be_absent = a.operator == AssignmentOperator::LogicalNullish
                            && got.is_opt()
                            && target.is_opt();
                        if stored_may_be_absent {
                            self.check(a.right.span(), &got, &target);
                            self.clear_target(&a.left);
                            return target;
                        }
                        self.check(a.right.span(), &got, &want);
                        self.clear_target(&a.left);
                        // What the path holds afterwards, which is `tsc`'s
                        // narrowing by assignment: `??=` and `||=` leave what
                        // was there with its absence taken out, or what was
                        // stored, so a store that cannot be absent leaves a
                        // value that cannot be either.
                        if a.operator != AssignmentOperator::LogicalAnd
                            && target.is_opt()
                            && !got.is_opt()
                            && !matches!(got.inner(), Ty::Null | Ty::Undef | Ty::Void | Ty::Unknown | Ty::Error)
                            && let Some(key) = key
                        {
                            self.narrowed.insert(key, target.inner().clone());
                        }
                        return if past_end && !want.is_opt() { want.opt() } else { want };
                    }
                }
                target
            }
            Expression::UpdateExpression(u) => {
                let t = self.tc_simple_target(&u.argument);
                if t.inner() == &Ty::Error {
                    return Ty::Error;
                }
                if !t.is_num() {
                    self.err(u.span, format!("`++`/`--` needs a number, found `{}`", self.a.show(&t)));
                    return Ty::Error;
                }
                Ty::Num
            }
            Expression::CallExpression(c) => self.tc_call(c, hint),
            Expression::NewExpression(n) => self.tc_new(n, hint),
            Expression::StaticMemberExpression(m) => self.tc_static_member(m),
            Expression::ComputedMemberExpression(m) => {
                let t = self.tc_computed_member(m, e.node_id());
                match self.element_key(m).and_then(|k| self.narrowed.get(&k).cloned()) {
                    Some(n) => n,
                    None => t,
                }
            }
            Expression::ArrayExpression(a) => {
                if self.tuple_context == Some(a.node_id()) && a.elements.iter().all(|element| element.as_expression().is_some()) {
                    let fields = a.elements.iter().filter_map(|element| element.as_expression())
                        .map(|element| self.tc_expr(element, None)).collect();
                    return Ty::tuple(fields);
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
                        let e = self.spread_elem(&t, sp.span);
                        match &inferred {
                            Some(w) if annotated => self.check(sp.span, &e, w),
                            Some(w) if !self.compatible(&e, w) => {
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
                    let alone = !annotated
                        && matches!(
                            x.without_parentheses(),
                            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
                        )
                        && inferred.as_ref().is_some_and(|w| matches!(w.inner(), Ty::Fn(_)));
                    // A first element that can never hold a value, the
                    // `Promise<never>` of `Promise.reject(e)`, says nothing
                    // about the next: it takes whatever that one is.
                    let empty_so_far = !annotated && inferred.as_ref().is_some_and(holds_never);
                    let t = match own {
                        Some(own) => own,
                        None if alone || empty_so_far => self.tc_expr(x, None),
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
                        Some(w) if !self.compatible(&t, w) || matches!(t, Ty::Null | Ty::Undef) || matches!(w.inner(), Ty::Null | Ty::Undef) => {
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
                        Ty::ArrayMin(Box::new(Ty::Array(Box::new(t))), minimum)
                    }
                    Some(t) => Ty::Array(Box::new(t)),
                    // Nothing in it and nothing around it saying what it
                    // holds, so what does is what is put into it later.
                    None => match self.settled_container(a.node_id(), Empty::Array) {
                        Some(t) => t,
                        None => {
                            self.err(a.span, "empty array literal needs a type annotation");
                            Ty::Array(Box::new(Ty::Num))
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
                // The binding is made from the signature rather than from what
                // `tc_lambda` works out, because the body being typed is what
                // needs it and `tc_lambda` is what types the body.
                //
                // The MIR builder cannot lower the call yet -- a closure
                // referring to itself is an environment holding a pointer to
                // itself -- and it refuses there by name. Typing it here is
                // what makes that refusal the one a reader sees, instead of
                // "`number` is not callable" from a symbol nothing had bound.
                if let Some(id) = &f.id
                    && let Some(sym) = self.binding_sym(id)
                    && !self.a.var_ty.contains_key(&sym)
                {
                    let params = self.param_types(&f.params);
                    let ret = match &f.return_type {
                        Some(a) => self.resolve(&a.type_annotation),
                        None => Ty::Void,
                    };
                    let t = Ty::Fn(Box::new(crate::ty::FnTy::new(params, ret)));
                    self.a.var_ty.insert(sym, t);
                }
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
                    me.tc_lambda(
                        e.node_id(),
                        &f.params,
                        LamBody::Block(b),
                        f.return_type.as_deref(),
                        f.r#async,
                        hint,
                        GenericSyntax::Fn(f).function_kind(),
                        this_param,
                    )
                })
            }
            Expression::ObjectExpression(o) => {
                // A record is what the literal is when a record is what the
                // position wants, and also when it copies one: `{ ...r }` has
                // the keys `r` has, which no layout knows. The keys go into a
                // table rather than a layout, so nothing here interns a shape
                // and the literal's own field list is never a type.
                let spread_dict = match hint.map(|h| h.inner()) {
                    Some(Ty::Dict(_)) => None,
                    _ => o.properties.iter().find_map(|prop| {
                        let ObjectPropertyKind::SpreadProperty(sp) = prop else { return None };
                        match self.spread_source(&sp.argument) {
                            (t, false) => match t.inner() {
                                Ty::Dict(v) => Some(Ty::Dict(v.clone())),
                                _ => None,
                            },
                            _ => None,
                        }
                    }),
                };
                let hint = spread_dict.as_ref().or(hint);
                if let Some(Ty::Dict(v)) = hint.map(|h| h.inner()) {
                    let v = (**v).clone();
                    for prop in &o.properties {
                        let ObjectPropertyKind::ObjectProperty(pr) = prop else {
                            let ObjectPropertyKind::SpreadProperty(sp) = prop else { continue };
                            let from = self.tc_expr(&sp.argument, Some(&Ty::Dict(Box::new(v.clone()))));
                            if let Ty::Class(name) = from.inner() {
                                self.a.observed_class_properties.insert(name.clone());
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
                                        self.check(sp.span, &f.ty, &v);
                                    }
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
                            if !crate::ty::record_key(&k) {
                                self.err(computed.span(), format!("a record's key is a string or a number, found `{k}`"));
                            }
                        }
                        let got = self.tc_expr(&pr.value, Some(&v));
                        self.check(pr.value.span(), &got, &v);
                    }
                    return Ty::Dict(Box::new(v));
                }
                // Under a union hint the literal answers to one member, and
                // which one is settled by the discriminant it writes. Without
                // this the fields get no hint at all, so `status: "fulfilled"`
                // stays a `string` and the literal matches no member.
                let want_shape = match hint.map(|h| h.inner()) {
                    // An interface of methods is a view, and a literal built
                    // for one is built at its layout: its members are what
                    // types each property, `update(chunk) {}` included.
                    Some(Ty::Shape(i)) => Some(*i),
                    Some(Ty::Iface(i)) if self.a.shapes[*i as usize].index_value.is_none() => Some(*i),
                    Some(Ty::Union(u)) => {
                        let info = self.a.unions[*u as usize].clone();
                        let written = object_literal_str(o, &info.tag);
                        // A class member has no shape for a literal to take:
                        // an object literal is not an instance of a class, and
                        // the check below refuses it by name.
                        let found = written.as_deref().and_then(|v| info.member_of(v)).and_then(
                            |o| match o {
                                crate::mir::FieldOwner::Shape(i) => Some(i),
                                _ => None,
                            },
                        );
                        match found {
                            Some(i) => Some(i),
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
                // Taken rather than read, so a literal nested deeper than one
                // property is not mistaken for a field of this binding.
                let bound = std::mem::take(&mut self.bound_to).and_then(|(s, f)| f.is_none().then_some(s));
                let mut fields: Vec<Field> = Vec::new();
                let mut pending_methods: Vec<(String, &'a Function<'a>, Option<Ty>)> = Vec::new();
                let mut spread_types: Vec<(usize, Ty)> = Vec::new();
                let mut written_out: Vec<String> = Vec::new();
                for (at_prop, prop) in o.properties.iter().enumerate() {
                    // `{ ...a, y: 2 }`. Every layout here is known at compile
                    // time, so a spread is the source's fields written out in
                    // place and nothing at run time enumerates anything. A
                    // later property of the same name replaces an earlier one,
                    // which is the order the standard gives.
                    let ObjectPropertyKind::ObjectProperty(pr) = prop else {
                        let ObjectPropertyKind::SpreadProperty(sp) = prop else { continue };
                        let (from, conditional) = self.spread_source(&sp.argument);
                        if conditional {
                            self.a.conditional_spreads.insert(sp.argument.node_id());
                        }
                        spread_types.push((at_prop, from.clone()));
                        if let Ty::Class(name) = from.inner() {
                            self.a.observed_class_properties.insert(name.clone());
                        }
                        let Some(order) = self.a.enumerable_fields(from.inner()) else {
                            self.err(
                                sp.span,
                                format!("spreading `{}` needs an object with a declared layout", self.a.show(&from)),
                            );
                            continue;
                        };
                        // Absent, the source spreads nothing, and the layout
                        // would then hold every property it claims as
                        // present: a value the source may not be is not one
                        // this literal can be laid out from.
                        if from.is_opt() {
                            self.err(
                                sp.span,
                                format!("spreading `{}` may spread nothing; narrow it, or write `?? {{}}` where a record is wanted", self.a.show(&from)),
                            );
                            continue;
                        }
                        for mut f in order {
                            if conditional {
                                f.optional = true;
                                f.ty = f.ty.opt();
                            }
                            // A property the position declares is held at
                            // the declared type, as a written one is: the
                            // source's own layout for it may be another, and
                            // asking the relation is what records that a
                            // slot of the declared one holds it.
                            if let Some((_, declared)) = want.as_ref().and_then(|w| w.field(&f.name)) {
                                let declared = declared.ty.clone();
                                self.check_assign(sp.span, &f.ty, &declared);
                                f.ty = declared;
                            }
                            match fields.iter_mut().find(|g| g.name == f.name) {
                                Some(g) if conditional && g.ty != f.ty => {
                                    self.err(
                                        sp.span,
                                        format!(
                                            "`{}` is `{}` before this spread and `{}` in it, and a spread \
                                             that may not happen leaves either",
                                            f.name,
                                            self.a.show(&g.ty),
                                            self.a.show(&f.ty)
                                        ),
                                    );
                                }
                                Some(g) => {
                                    g.ty = f.ty.clone();
                                    g.optional &= f.optional;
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
                    written_out.push(name.clone());
                    let fhint = want.as_ref().and_then(|w| w.field(&name)).map(|(_, f)| f.ty.clone());
                    // A method takes the object it is called on as `this`,
                    // which is the layout this literal is about to be, so
                    // its body waits until the other properties have said
                    // what that is. What goes in its place for now is the
                    // signature its annotations declare.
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
                    let got = self.tc_expr(&pr.value, fhint.as_ref());
                    self.bound_to = outer;
                    let ty = match fhint {
                        Some(w) => {
                            self.check_assign(pr.value.span(), &got, &w);
                            w
                        }
                        None => got,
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
                if spread_beyond {
                    let idx = self.intern_shape(fields);
                    self.note_spread_variants(o.node_id(), idx, &variants);
                    return Ty::Shape(idx);
                }
                if let (Some(w), Some(i)) = (&want, target.as_ref().or(hint.map(|h| h.inner()))) {
                    // Missing optional fields default to null, so the literal
                    // still has the declared layout. An `unknown` admits
                    // `undefined` already, so `cause?: unknown` and `cause:
                    // unknown` are one field here and its absence is the
                    // null pointer either way.
                    let mut ok = true;
                    for f in &w.fields {
                        if !fields.iter().any(|g| g.name == f.name) && !f.ty.is_opt() && f.ty != Ty::Unknown {
                            self.err(o.span, format!("missing property `{}`", f.name));
                            ok = false;
                        }
                    }
                    for g in &fields {
                        if w.field(&g.name).is_none() {
                            if self.asserted_literal != Some(o.node_id()) {
                                self.err(o.span, format!("`{}` is not a declared property here", g.name));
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
                            return Ty::Shape(unbranded);
                        }
                        return i.clone();
                    }
                }
                let idx = self.intern_shape(fields);
                self.note_spread_variants(o.node_id(), idx, &variants);
                Ty::Shape(idx)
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

    /// What a spread hands over, and whether it may hand over nothing: a
    /// falsy or nullish value spreads nothing, so `a && { x }` and a value
    /// that may be absent each hand over their layout's properties as ones
    /// the literal may not have.
    fn spread_source(&mut self, arg: &'a Expression<'a>) -> (Ty, bool) {
        if let Expression::LogicalExpression(l) = arg.without_parentheses()
            && l.operator == LogicalOperator::And
        {
            self.tc_expr(&l.left, None);
            let saved = self.narrow(&l.left, true);
            let b = self.tc_expr(&l.right, None);
            self.unnarrow(saved);
            return (b, true);
        }
        let t = self.tc_expr(arg, None);
        if t.is_opt() && self.a.enumerable_fields(t.inner()).is_some() {
            return (t.inner().clone(), true);
        }
        (t, false)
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
        let saved = self.narrow(&c.test, false);
        let b = self.tc_expr(&c.alternate, None);
        self.unnarrow(saved);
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
                    let saved = self.narrow(&c.test, false);
                    let b = self.tc_expr(&c.alternate, None);
                    self.unnarrow(saved);
                    return Some(self.either(c.span, a, &b));
                }
                (Some(t), None) | (None, Some(t)) => Field { optional: true, name: f.name.clone(), ty: t.opt(), repr: Repr::F64 },
                (None, None) => unreachable!("the name came from one of the two"),
            };
            fields.push(field);
        }
        let joined = Ty::Shape(self.intern_shape(fields));
        let saved = self.narrow(&c.test, true);
        let got = self.tc_expr(&c.consequent, Some(&joined));
        self.check(c.consequent.span(), &got, &joined);
        self.unnarrow(saved);
        let saved = self.narrow(&c.test, false);
        let got = self.tc_expr(&c.alternate, Some(&joined));
        self.check(c.alternate.span(), &got, &joined);
        self.unnarrow(saved);
        Some(joined)
    }

    /// The `this` a `function(this: T)` declares, resolved.
    ///
    /// `this: void` and `this: unknown` say the body reads none, which is
    /// the idiom a `function` written for `call` and `apply` uses, so they
    /// declare no receiver and the entry stays an ordinary closure.
    pub(super) fn declared_this(&mut self, f: &'a Function<'a>) -> Option<Ty> {
        let tp = f.this_param.as_ref()?;
        let ann = tp.type_annotation.as_ref()?;
        let t = self.resolve(&ann.type_annotation);
        if matches!(t, Ty::Unknown | Ty::Void | Ty::Undef | Ty::Error) {
            return None;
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
        sig.this_param = Some(Box::new(Ty::Unknown));
        Ty::Fn(Box::new(sig))
    }

    /// A method in an object literal, typed with its receiver: what
    /// `function(this: T)` declares, else the layout the literal takes.
    fn literal_method_ty(&mut self, f: &'a Function<'a>, fhint: Option<&Ty>, this_ty: &Ty) -> Ty {
        let Some(b) = &f.body else {
            self.err(f.span, "function expression needs a body");
            return Ty::Error;
        };
        let this_param = self.declared_this(f).unwrap_or_else(|| this_ty.clone());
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
            let Some(target) = self.class_value(&b.right) else {
                // A generic class is as many classes as the program wrote
                // arguments for, and `x instanceof Box` in JavaScript is true
                // for every one of them. There is no single class here to
                // answer it, and `Box<string>` is not a value that can be
                // written on the right, so this is refused by name.
                if let Expression::Identifier(id) = &b.right
                    && self.generic_class(id.name.as_str()).is_some()
                {
                    self.err(
                        b.span,
                        format!(
                            "`{}` is generic, so it is one class per set of type arguments \
                             here and `instanceof` names no one of them",
                            id.name
                        ),
                    );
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
                Ty::Null | Ty::Undef => {}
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
        if l.refused() || r.refused() {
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
                    let other = if l.refused() { &r } else { &l };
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
            B::Addition | B::Subtraction | B::Multiplication | B::Division | B::Remainder
            | B::Exponential => {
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
                // number that compares like any other.
                let both_num = l.is_num() && r.is_num();
                if !both_num && (l != r || !(l == Ty::Str || l == Ty::BigInt)) {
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
                let overlaps = self.compatible(&l, &r)
                    || self.compatible(&r, &l)
                    || self.compatible(&li, &ri)
                    || self.compatible(&ri, &li);
                if !null_cmp && !overlaps {
                    self.err(b.span, format!("cannot compare `{}` with `{}`", self.a.show(&l), self.a.show(&r)));
                }
                Ty::Bool
            }
            B::In => {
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
                        let keys = self.a.tagged_members(&l).unwrap_or_else(|| vec![l.clone()]);
                        if !keys.iter().all(|key| matches!(key.widen_lits(), Ty::Str | Ty::Num)) {
                            self.err(b.left.span(), "computed property checks need a string or number key here");
                        }
                    }
                    Ty::Class(c) => {
                        let Some(name) = string_literal(&b.left) else {
                            self.err(b.span, "`in` over a class needs a literal property name");
                            return Ty::Bool;
                        };
                        // A system error's fields are properties only where
                        // its call set them, so there the question has an answer.
                        if c != crate::infer::decl::ERRNO_ERROR
                            && self.a.classes.get(c).and_then(|ci| ci.field(&name))
                                .is_some_and(|(_, f)| f.ty.is_opt())
                        {
                            self.err(b.span, "`in` over optional class properties needs presence tracking");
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
                        if string_literal(&b.left).is_none() {
                            self.err(
                                b.span,
                                "`in` over an object needs a literal property name",
                            );
                        }
                    }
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

    /// The type of `globalThis.x` where `x` is a global the program declared.
    pub(super) fn ext_global_ty(&self, obj: &'a Expression<'a>, prop: &str) -> Option<Ty> {
        let Expression::Identifier(o) = obj else { return None };
        if !matches!(o.name.as_str(), "globalThis" | "global") {
            return None;
        }
        self.a.ext_globals.get(prop).map(|g| g.ty.clone())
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
            if self.ext_global_ty(&m.object, prop).is_some() {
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
                    let part = match ty.inner() {
                        Ty::Tuple(items) => items.get(i).cloned().unwrap_or(Ty::Undef),
                        Ty::Array(e) | Ty::Gen(e) | Ty::Iter(e) => (**e).clone().opt(),
                        Ty::Error => Ty::Error,
                        other => {
                            self.err(p.span, format!("cannot destructure a `{}` as an array", self.a.show(other)));
                            return;
                        }
                    };
                    self.tc_assign_default(el, part, span);
                }
                if let Some(rest) = &p.rest {
                    let left = match ty.inner() {
                        Ty::Array(e) | Ty::Gen(e) | Ty::Iter(e) => Ty::Array(e.clone()),
                        Ty::Tuple(items) => {
                            let at = p.elements.len().min(items.len());
                            Ty::Tuple(items.slice(at..items.len()))
                        }
                        other => {
                            self.err(rest.span, format!("a rest element of `{}` is not supported", self.a.show(other)));
                            return;
                        }
                    };
                    self.tc_assign_into(&rest.target, left, span);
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
                            if let Some(s) = self.sym_of(&pi.binding) {
                                self.clear_path(&format!("v{}", s.index()));
                            }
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
                    let left = match ty.inner() {
                        Ty::Dict(v) => Some(Ty::Dict(v.clone())),
                        other => self.a.enumerable_fields(other).map(|fields| {
                            let kept = fields.into_iter().filter(|f| !named.contains(&f.name)).collect();
                            let rest = self.intern_shape(kept);
                            self.note_rest_orders(other, rest, &named);
                            Ty::Shape(rest)
                        }),
                    };
                    match left {
                        Some(left) => self.tc_assign_into(&rest.target, left, span),
                        None => self.err(rest.span, format!("the rest of a `{}` is not supported", self.a.show(&ty))),
                    }
                }
            }
            simple => {
                let target = self.tc_target(simple);
                self.check(simple.span(), &ty, &target);
                self.clear_target(simple);
            }
        }
    }

    /// What a position is once its default has stood in for `undefined`.
    fn tc_default(&mut self, part: Ty, init: &'a Expression<'a>) -> Ty {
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

    fn tc_ident_target(&mut self, id: &'a IdentifierReference<'a>) -> Ty {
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
                    let prop = m.property.name.as_str();
                    if self.a.static_field(&c, prop).is_none() {
                        if let Some(setter) = self.a.static_accessor(&c, prop, true) {
                            return setter.params.first().cloned().unwrap_or(Ty::Error);
                        }
                        if self.a.static_accessor(&c, prop, false).is_some() {
                            self.err(m.span, format!("`{c}.{prop}` is read-only: it has no setter"));
                            return Ty::Error;
                        }
                    }
                    return self.static_member_ty(&c, prop, m.span);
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
                        self.check_function_property(m.property.name.as_str(), m.span);
                    }
                    return Ty::Unknown;
                }
                let obj = self.tc_expr(&m.object, None);
                let prop = m.property.name.as_str();
                if let Ty::Class(c) = obj.inner() {
                    if !self.a.class_member_visible(c, prop) {
                        self.err(m.span, format!("`{c}` has no property `{prop}`"));
                        return Ty::Error;
                    }
                    let ci = self.a.classes.get(c);
                    if let Some(st) = ci.and_then(|ci| ci.setters.get(prop)) {
                        return st.params.first().cloned().unwrap_or(Ty::Num);
                    }
                    if ci.is_some_and(|ci| ci.getters.contains_key(prop) && ci.field(prop).is_none())
                    {
                        self.err(m.span, format!("`{prop}` is read-only: it has no setter"));
                        return Ty::Error;
                    }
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
                        if matches!(receiver.inner(), Ty::Fn(_)) { self.check_function_property(&name, m.span); }
                    } else { self.err(m.span, "this property operation needs a known key"); }
                    return Ty::Unknown;
                }
                let obj = self.tc_expr(&m.object, None);
                if let Ty::Dict(v) = obj.inner() {
                    let v = (**v).clone();
                    self.tc_expr(&m.expression, Some(&Ty::Str));
                    return v;
                }
                // `o[k] = v` where the key is known is the store `o.k = v`
                // is, which is the read's rule written the other way round:
                // `self[ReferenceTypeId] = ReferenceTypeId` is how Effect
                // marks a value with the symbol it is keyed by.
                if matches!(obj.inner(), Ty::Shape(_) | Ty::Class(_) | Ty::Iface(_) | Ty::Fn(_)) {
                    let (k, named) = self.keyed_name(&m.expression);
                    if let Some(name) = named {
                        return self.tc_member_of(obj.inner().clone(), &name, m.span);
                    }
                    if let Some(t) = self.tc_keyed_write(m, &obj, &k) {
                        return t;
                    }
                    let o = self.a.show(&obj);
                    self.err(m.span, format!("cannot index into `{o}`"));
                    return Ty::Error;
                }
                self.tc_expr(&m.expression, Some(&Ty::Num));
                match obj {
                    Ty::Array(e) => *e,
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
                    _ => Ty::Num,
                }
            }
            other => {
                self.err(other.span(), "unsupported assignment target");
                Ty::Error
            }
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
            SimpleAssignmentTarget::StaticMemberExpression(m) => self.tc_static_member(m),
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
    /// holds, so it takes what all of them take: one type, which is what a
    /// `Record` over the set has. `None` where the key is not such a set.
    fn tc_keyed_write(&mut self, m: &'a ComputedMemberExpression<'a>, obj: &Ty, k: &Ty) -> Option<Ty> {
        let Ty::StrSet(names) = k.inner().clone() else { return None };
        if !matches!(obj.inner(), Ty::Shape(_) | Ty::Class(_)) {
            return None;
        }
        self.record_index_key(m.expression.node_id(), IndexKey::Set(names.clone()));
        let types: Vec<Ty> = names.iter().map(|name| self.tc_member_of(obj.inner().clone(), name, m.span)).collect();
        Some(match types.split_first() {
            Some((first, rest)) if rest.iter().all(|t| t == first) => first.clone(),
            _ => {
                self.err(m.span, "the properties this key may name are of different types; write each by its name");
                Ty::Error
            }
        })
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
        let Expression::Identifier(id) = &t.tag else {
            self.err(t.span, "a template tag has to be a named function");
            return Ty::Str;
        };
        // `sql`SELECT ...`` where `sql` is a connection, which is bun's own
        // spelling and is the reason the API is a template rather than a
        // string: the static strings are the statement and the substitutions
        // are the values, so neither can be mistaken for the other and the
        // whole query is a constant the compiler has.
        if matches!(
            self.sym_of(id).and_then(|s| self.var_ty_of(s)).map(Ty::inner),
            Some(Ty::Sql | Ty::SqlConn)
        ) {
            return self.tc_sql_template(t);
        }
        let Some(sig) = self.fn_sig(id.name.as_str()).cloned() else {
            self.err(t.span, format!("`{}` is not a function", id.name));
            return Ty::Str;
        };
        let Some(first) = sig.params.first() else {
            self.err(t.span, format!("`{}` takes no arguments, so it cannot tag a template", id.name));
            return sig.ret;
        };
        if *first != Ty::Array(Box::new(Ty::Str)) {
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
            let want = if i + 1 < fixed { sig.params.get(i + 1).cloned() } else { rest_elem.clone() };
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
        sig.ret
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
            return Ty::Array(Box::new(row));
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
            None => Ty::Dict(Box::new(cell)),
        };
        Ty::Array(Box::new(row))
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
        let Expression::Identifier(id) = e else { return None };
        if self.sym_of(id).is_some_and(|s| self.a.var_ty.contains_key(&s)) {
            return None;
        }
        self.a.enum_scope[self.file as usize].get(id.name.as_str()).cloned()
    }

    /// The class an expression names, when it is the class itself rather than
    /// an instance of one.
    pub(super) fn class_value(&self, e: &Expression<'a>) -> Option<String> {
        self.a.class_value(e, self.file, |id| self.sym_of(id), |namespace, name| {
            self.exports[self.namespace_file(namespace)? as usize].get(name)?.class.clone()
        })
    }

    /// What `value instanceof Map` proves inside a replacer, where the value
    /// being written can hold one kind of `Map`: that kind. A replacer is
    /// handed what `JSON.stringify` was handed and nothing else, so the kinds
    /// it can meet are read off that type while compiling, and `[...value]`
    /// is then the typed walk it would be anywhere else. Outside a replacer,
    /// and with several kinds in reach, the type stays `Map<any, any>` as
    /// `tsc` has it.
    fn one_boxed(&self, named: Ty) -> Ty {
        let Some(kinds) = &self.json_kinds else { return named };
        let same = |t: &&Ty| matches!((&named, t.inner()), (Ty::Map(..), Ty::Map(..)) | (Ty::Set(_), Ty::Set(_)));
        let mut kinds = kinds.iter().filter(same);
        match (kinds.next(), kinds.next()) {
            (Some(one), None) => one.clone(),
            _ => named,
        }
    }

    /// The builtin type the right of an `instanceof` names, where it names one
    /// rather than a class. A name the program bound to a variable of its own
    /// is that variable and not the builtin, which is the rule `class_value`
    /// follows for the same reason.
    pub(super) fn builtin_value(&mut self, e: &'a Expression<'a>) -> Option<Ty> {
        let Expression::Identifier(id) = e else { return None };
        if self.sym_of(id).is_some_and(|s| self.a.var_ty.contains_key(&s)) {
            return None;
        }
        if id.name == "FormData" {
            return Some(self.formdata_ty());
        }
        crate::ty::builtin_named(id.name.as_str())
    }

    pub(super) fn static_member_ty(&mut self, class: &str, prop: &str, span: Span) -> Ty {
        match self.a.static_member(class, prop) {
            Some(crate::infer::StaticMember::Field(_, f)) => return f.ty,
            Some(crate::infer::StaticMember::Getter(g)) => return g.ret,
            Some(crate::infer::StaticMember::Method(key)) => {
                if let Some(sg) = self.a.fns.get(&key) {
                    return Ty::Fn(Box::new(sg.as_value()));
                }
            }
            None => {}
        }
        if let Some(entry) = crate::api::find(class, prop) {
            if let Some(ty) = entry.value_type() { return ty; }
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
        t.named_shape()?;
        // A name the layout has not got is one `any` let the program name
        // anyway: nothing to take off, and nothing to say about it.
        let name = m.property.name.as_str().to_string();
        Some((sym, name))
    }

    fn delete_target(&mut self, e: &'a Expression<'a>) -> DeleteTarget {
        match e {
            Expression::ComputedMemberExpression(m) => {
                let obj = self.tc_expr(&m.object, None);
                // A record's entry is a property, so `delete d[k]` is the
                // operation it looks like. A map's is not, and the message
                // says which member removes one.
                if matches!(obj.inner(), Ty::Dict(_)) {
                    return DeleteTarget::DictEntry;
                }
                if matches!(obj.inner(), Ty::Map(..)) {
                    return DeleteTarget::MapEntry;
                }
                DeleteTarget::Other
            }
            Expression::StaticMemberExpression(m) => {
                let obj = self.tc_expr(&m.object, None);
                let name = m.property.name.as_str();
                let fields = match obj.inner() {
                    Ty::Shape(idx) => self.a.shapes.get(*idx as usize).map(|s| &s.fields),
                    Ty::Class(class) => self.a.classes.get(class).map(|c| &c.fields),
                    _ => None,
                };
                let Some(f) = fields.and_then(|fields| fields.iter().find(|f| f.name == name)) else {
                    return DeleteTarget::Other;
                };
                if f.ty.nullish().is_some_and(|n| n.undef) {
                    DeleteTarget::Optional
                } else {
                    DeleteTarget::Fixed(name.to_string(), f.ty.clone())
                }
            }
            _ => DeleteTarget::Other,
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
        let prop = m.property.name.as_str().to_string();
        if let Some(receiver) = self.cast_property_member(&m.object, m.node_id()) {
            if matches!(receiver.inner(), Ty::Fn(_)) { self.check_function_property(&prop, m.span); }
            return Ty::Unknown;
        }
        // `globalThis.x`, where `x` is a global the program declared. Read
        // before the object is typed, `globalThis` not being a value here: it
        // is the same slot the bare name reads and the two cannot disagree.
        if let Some(t) = self.ext_global_ty(&m.object, &prop) {
            return t;
        }
        if let Expression::Identifier(g) = &m.object
            && g.name == "globalThis"
            && self.sym_of(g).is_none()
            && let Some(module) = crate::infer::global_module(&prop)
        {
            return Ty::Module(module);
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
        if let Some(k) = self.member_key(m)
            && let Some(t) = self.narrowed.get(&k).cloned()
        {
            // The object is typed anyway, and it is not for the answer.
            // The builder reads this path by reading the object and then
            // the field, so a narrowing recorded against the whole path
            // and against nothing else left `b.d` looking `d` up on `b`'s
            // *declared* type, which is exactly where the field is not:
            // `if (b instanceof Sub && typeof b.d === "number")` typed and
            // then refused to build.
            //
            // Only where the object is a value. A module, a namespace and
            // an enum are names the compiler resolves rather than things
            // to read, and typing one of those as a value is the error
            // `process.exitCode` got: there is no `process`.
            if self.module_of(&m.object).is_none()
                && self.namespace_of(&m.object).is_none()
                && self.enum_value(&m.object).is_none()
            {
                self.tc_expr(&m.object, None);
            }
            return t;
        }
        if let Some(dep) = self.module_of(&m.object) {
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
        if let Some(g) = self.global_name(&m.object) {
            if let Some(ty) = crate::api::find(&g, &prop).and_then(crate::api::Member::value_type) {
                return ty;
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
                && let Some(t) = crate::api::property(&g, &prop)
            {
                return t;
            }
        }
        let obj = self.tc_expr(&m.object, None);
        if obj.is_opt() && !m.optional {
            self.err(
                m.span,
                format!("`{}` may be null; use `?.`, `!`, or narrow it", self.a.show(&obj)),
            );
        }
        if prop == "port" && let Some(t) = self.worklet_port(m, &obj) {
            return t;
        }
        // What the member is where the chain reaches it, on the value that
        // is there; the chain's own `undefined` is added once, at its root.
        self.tc_member_of(obj.inner().clone(), &prop, m.span)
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
        let obj = self.tc_expr(&m.object, None);
        if obj.is_opt() && !m.optional {
            self.err(m.span, format!("`{}` may be null; use `?.`, `!`, or narrow it", self.a.show(&obj)));
        }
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
            if !crate::ty::record_key(&k) {
                self.err(
                    m.expression.span(),
                    format!("a record's key is a string or a number, found `{k}`"),
                );
            }
            return v.opt();
        }
        // The same over a union of records, which `tsc` reads as the union of
        // what each member answers. Every one of them is a map at run time and
        // the lookup is the same call, so what the tag decides is only the type
        // the value comes back at; the answer is those joined, and the builder
        // switches on the tag to apply the right one.
        if let Ty::Sum(u) = obj.inner() {
            let members = self.a.sums[*u as usize].members.clone();
            // The described box is not one of the members that has to answer.
            // It stands for every type outside the six an `unknown` names, and
            // none of those is a record, so what it does at run time is stop
            // the program by name; leaving it out here is what lets `object`
            // be indexed at all. Without it a `typeof v === "object"` narrowing
            // in a program that boxes anything anywhere answered a type nobody
            // could read a key off.
            let vals: Option<Vec<Ty>> = members
                .iter()
                .filter(|mem| **mem != Ty::Described)
                .map(|mem| match mem {
                    Ty::Dict(v) => Some((**v).clone()),
                    _ => None,
                })
                .collect();
            if let Some(vals) = vals.filter(|v| !v.is_empty()) {
                let k = self.tc_expr(&m.expression, Some(&Ty::Str));
                if !crate::ty::record_key(&k) {
                    self.err(
                        m.expression.span(),
                        format!("a record's key is a string or a number, found `{k}`"),
                    );
                }
                let first = vals[0].clone();
                let joined = if vals.iter().all(|v| *v == first) {
                    first
                } else {
                    Ty::Sum(self.intern_sum(vals))
                };
                return joined.opt();
            }
        }
        // `o[k]` where `k` is a key known at compile time: the same field a
        // dot would have named. This is what makes
        // `get<T, K extends keyof T>(o: T, k: K): T[K]` answer one field's
        // type rather than failing to index the layout, and the key stays a
        // literal to be read here because `literal_constraint` declined to
        // widen it at the call site.
        if matches!(obj.inner(), Ty::Shape(_) | Ty::Class(_) | Ty::Iface(_) | Ty::Fn(_)) {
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
                return self.tc_member_of(obj.inner().clone(), &name, m.span);
            }
            if let Ty::StrSet(names) = k.inner().clone() {
                self.record_index_key(m.expression.node_id(), IndexKey::Set(names.clone()));
                let mut members = UnionParts::default();
                for name in names {
                    let ty = self.tc_member_of(obj.inner().clone(), &name, m.span);
                    self.collect_member(ty, &mut members);
                }
                return self.assemble_union(m.span, members);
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
        let idx = self.tc_expr(&m.expression, Some(&Ty::Num));
        if !idx.is_num() {
            self.err(
                m.expression.span(),
                format!("array index must be a number, found `{idx}`"),
            );
        }
        match obj.inner() {
            // A tuple index written as a literal is a compile-time constant,
            // so the element type is exact and the read cannot be missing.
            // One the source computes, `t[i]`, is what `tsc` answers as the
            // union of every position, and missing where the index may be
            // past the end, which is the rule an array is under.
            Ty::Tuple(ts) => {
                let ts = ts.clone();
                match &m.expression {
                    Expression::NumericLiteral(n) if (n.value as usize) < ts.len() => {
                        ts[n.value as usize].clone()
                    }
                    Expression::NumericLiteral(_) => {
                        self.err(m.span, "a tuple index must be a literal in range");
                        Ty::Error
                    }
                    _ => match self.join_types(ts.iter().cloned().collect()) {
                        Some(t) if self.unchecked_index || self.a.unchecked.contains(&node) => t,
                        Some(t) => t.opt(),
                        None => {
                            self.err(m.span, "the positions of this tuple have no one type a computed index can read");
                            Ty::Error
                        }
                    },
                }
            }
            // A match result is an array of the groups, and a group that did
            // not take part is missing, so an element is optional whatever the
            // index analysis proved.
            Ty::MatchResult => Ty::Str.opt(),
            // An out-of-range argument is undefined, which any already admits.
            Ty::Arguments => Ty::Any,
            // Proven in range by the loop-shape analysis, so the read cannot
            // be missing.
            Ty::Array(e) => {
                if self.unchecked_index || self.a.unchecked.contains(&node) {
                    (**e).clone()
                } else {
                    (**e).clone().opt()
                }
            }
            // A typed array's element is a `number` at every width but the
            // `BigInt64Array` pair, whose values are not numbers at any size.
            Ty::TypedArray(p) => {
                let e = p.elem_ty();
                if self.unchecked_index || self.a.unchecked.contains(&node) {
                    e
                } else {
                    e.opt()
                }
            }
            // Indexing a union, which `tsc` reads as the union of what each
            // member answers. Only where every member is an array and they
            // agree about the element: those are the ones with a single read
            // behind them, an array and a `RegExpMatchArray` being the same
            // `TsArray`, so the tag says nothing the load has to know. A union
            // of records is the same question with a switch behind it and is
            // refused by name until it has one.
            Ty::Sum(u) => {
                let members = self.a.sums[*u as usize].members.clone();
                let elems: Vec<Ty> = members
                    .iter()
                    .map(|m| match m {
                        Ty::Array(e) => Some(((**e).clone(), false)),
                        Ty::MatchResult => Some((Ty::Str, true)),
                        _ => None,
                    })
                    .collect::<Option<Vec<_>>>()
                    .map(|v| {
                        let opt = v.iter().any(|(_, o)| *o)
                            || !(self.unchecked_index || self.a.unchecked.contains(&node));
                        v.into_iter()
                            .map(|(e, _)| if opt { e.opt() } else { e })
                            .collect()
                    })
                    .unwrap_or_default();
                match elems.first() {
                    Some(first) if elems.iter().all(|e| e == first) => first.clone(),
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

    pub(super) fn tc_member_of(&mut self, obj: Ty, prop: &str, span: Span) -> Ty {
        let m_span = span;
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
            // A class's constructor as a value: its statics are the class's
            // own variables, read as the class's, which is only the value's
            // answer where no class below it declares the static again.
            (Ty::Fn(sig), _) if class_constructed(sig).is_some() => {
                let class = class_constructed(sig).unwrap();
                if let Some(below) = self.a.static_redeclared_below(&class, prop) {
                    self.err(
                        m_span,
                        format!(
                            "a `typeof {class}` may be `{below}`, which declares `{prop}` itself; \
                             reading a static through a value whose class is not known is not built yet"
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
                match sh.field(prop) {
                    Some((_, f)) => f.ty.clone(),
                    None => {
                        let n = sh.name.clone().unwrap_or_else(|| "object".into());
                        self.err(m_span, format!("`{n}` has no property `{prop}`"));
                        Ty::Error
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
                if !self.a.class_member_visible(c, prop) {
                    self.err(m_span, format!("`{c}` has no property `{prop}`"));
                    return Ty::Error;
                }
                if let Some(g) = self.a.classes.get(c).and_then(|ci| ci.getters.get(prop)).cloned() {
                    return self.inferred_call_result(&g);
                }
                match self.a.classes.get(c).and_then(|ci| ci.field(prop)) {
                    Some((_, f)) => self.inferred_field_type(f.ty.clone()),
                    // A method read rather than called. JavaScript hands back
                    // the function with no receiver, which is what this is:
                    // looked up on the object, and called with whatever
                    // receiver the call names, `undefined` where it names
                    // none. A body that reads its receiver takes it as its
                    // first argument, `call` and `bind` being what name one,
                    // and one called without throws where node's does.
                    None if self.a.classes.get(c).is_some_and(|ci| ci.methods.contains_key(prop)) => {
                        let Some(sig) = self.a.classes.get(c).and_then(|ci| ci.methods.get(prop)) else {
                            return Ty::Error;
                        };
                        let mut value = sig.as_value();
                        if !self.a.receiver_readers(c, prop).is_empty() {
                            value.this_param = Some(Box::new(Ty::Class(c.clone())));
                            self.a.detached_reads.insert((c.clone(), prop.to_string()));
                        }
                        Ty::Fn(Box::new(value))
                    }
                    // A prototype slot the program wrote after declaring the
                    // class, read where the instance has no member of the name.
                    None if self.a.proto_slot(c, prop).is_some() => {
                        self.a.proto_slot(c, prop).map(|(_, f)| f.ty).unwrap_or(Ty::Error)
                    }
                    None => {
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
            (Ty::Described, _) => Ty::Unknown,
            // A receiver an error has already been reported for. Saying so
            // again at every use is how one undefined name produced four
            // errors, three of them about the recovery type.
            (Ty::Never, _) => Ty::Never,
            // The same, for a construct already refused. It answers itself so
            // that a declaration nobody could resolve reports once rather than
            // at every read of the name it bound.
            (Ty::Error, _) => Ty::Error,
            (t, _) => {
                self.err(m_span, crate::api::receiver_refusal(t, prop).unwrap_or_else(
                    || format!("`{}` has no property `{prop}`", self.a.show(t))));
                Ty::Error
            }
        }
    }

    /// A canonical name for an access path, so `r.note` and `this.head.next`
    /// can be narrowed the same way a plain variable is.
    /// The type of an expression that is one of two things.
    ///
    /// `a ?? b` and `a && b` each answer one operand or the other, so where
    /// neither stands in for the other the answer is both. Before there was a
    /// general union that was an error; now it is the type it always was.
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
    fn falsy_part(&mut self, t: &Ty) -> Option<Ty> {
        match t {
            Ty::Bool => Some(Ty::BoolLit(false)),
            Ty::BoolLit(false) => Some(t.clone()),
            Ty::BoolLit(true) => None,
            Ty::Null | Ty::Undef | Ty::Never => Some(t.clone()),
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Num => Some(t.clone()),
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

    /// A name destructured with others out of one union of layouts, read
    /// where a test on one of the others has ruled members out: what the
    /// members still possible hold under this name.
    fn destructured_ty(&mut self, s: SymbolId) -> Option<Ty> {
        let group = *self.destructured_in.get(&s)?;
        let (source, names) = self.destructure_groups[group].clone();
        let members = self.a.layout_members(&source)?;
        let field = |me: &Self, member: &Ty, name: &str| match member {
            Ty::Shape(i) => me.a.shapes[*i as usize].field(name).map(|(_, f)| f.ty.clone()),
            Ty::Class(c) => me.a.classes.get(c).and_then(|ci| ci.field(name)).map(|(_, f)| f.ty.clone()),
            _ => None,
        };
        let mut kept = Vec::new();
        for member in &members {
            let mut possible = true;
            for (other, name) in &names {
                if *other == s {
                    continue;
                }
                let Some(narrowed) = self.narrowed.get(&format!("v{}", other.index())).cloned() else { continue };
                let Some(held) = field(self, member, name) else {
                    possible = false;
                    break;
                };
                if !self.compatible(&narrowed, &held) && !self.compatible(&held, &narrowed) {
                    possible = false;
                    break;
                }
            }
            if possible {
                kept.push(member.clone());
            }
        }
        if kept.is_empty() || kept.len() == members.len() {
            return None;
        }
        let mine = names.iter().find(|(o, _)| *o == s)?.1.clone();
        let mut parts = UnionParts::default();
        for member in &kept {
            let held = field(self, member, &mine)?;
            self.collect_member(held, &mut parts);
        }
        Some(self.assemble_union(Span::default(), parts))
    }

    fn truthy_part(&mut self, t: &Ty) -> Option<Ty> {
        match t {
            Ty::Bool => Some(Ty::BoolLit(true)),
            Ty::BoolLit(true) => Some(t.clone()),
            Ty::BoolLit(false) => None,
            Ty::Null | Ty::Undef | Ty::Never | Ty::Void => None,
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

    /// What a path holds where the test is written, which is what the checker
    /// worked out for that very expression.
    ///
    /// `path_ty` answers what the path was *declared* with, which is what a
    /// comparison against `null` has to read; a narrowing wants the type here
    /// and now. The two differ for a chain through a module: `process.stdout`
    /// is a member of a surface rather than a binding, so walking it from the
    /// name answers nothing and the node does.
    fn current_ty(&mut self, e: &'a Expression<'a>) -> Ty {
        match self.a.ty.get(&e.node_id()) {
            Some(t) => t.clone(),
            None => self.path_ty(e),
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

    pub(super) fn path_key(&self, e: &Expression<'_>) -> Option<String> {
        match e {
            // A name with no binding is a global, and `process.stdout.columns`
            // is as much a path as a local's field is. It is keyed apart from
            // a symbol so the two cannot collide.
            Expression::Identifier(id) => Some(
                self.sym_of(id)
                    .map_or_else(|| format!("g{}", id.name), |s| format!("v{}", s.index())),
            ),
            Expression::ThisExpression(_) => Some("this".into()),
            Expression::StaticMemberExpression(m) => self.member_key(m),
            Expression::PrivateFieldExpression(p) => self.private_key(p),
            Expression::ComputedMemberExpression(m) => self.element_key(m),
            Expression::ParenthesizedExpression(p) => self.path_key(&p.expression),
            // `a?.b` names the same path `a.b` does. The `?.` is about what
            // happens when `a` is absent, not about which value is being
            // talked about, so a test on one narrows the other.
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::StaticMemberExpression(m) => self.member_key(m),
                ChainElement::PrivateFieldExpression(p) => self.private_key(p),
                ChainElement::ComputedMemberExpression(m) => self.element_key(m),
                _ => None,
            },
            _ => None,
        }
    }

    /// `m[4]` and `o["k"]`, an element read by a key written down, which a
    /// test narrows the way it narrows `o.k`.
    fn element_key(&self, m: &ComputedMemberExpression<'_>) -> Option<String> {
        // An array's element and a match's group. A record's value is held
        // boxed where it may be absent, and a narrowed read of one is not
        // built.
        if !self.ty_at_opt(m.object.node_id()).is_some_and(|t| {
            matches!(t.inner(), Ty::Array(_) | Ty::ArrayMin(..) | Ty::Tuple(_) | Ty::MatchResult)
        }) {
            return None;
        }
        let key = match m.expression.without_parentheses() {
            Expression::NumericLiteral(n) if n.value >= 0.0 && n.value.fract() == 0.0 => format!("{}", n.value as u64),
            Expression::StringLiteral(l) => l.value.to_string(),
            _ => return None,
        };
        let base = self.path_key(&m.object)?;
        Some(format!("{base}.{key}"))
    }

    /// Every base of an optional chain, narrowed to say it is there.
    ///
    /// `a?.b !== undefined` proves `a` is there as well: an absent base makes
    /// the whole chain `undefined`, so a branch that ruled that out ruled out
    /// both. Without this the false arm of
    /// `opts?.key === undefined ? d : opts.key` read `opts` as still optional,
    /// which is the one shape an options bag is written in.
    fn narrow_chain_bases(
        &mut self,
        e: &'a Expression<'a>,
        out: &mut Vec<(String, Option<Ty>)>,
    ) {
        let inner = match e {
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::StaticMemberExpression(m) => &m.object,
                ChainElement::ComputedMemberExpression(m) => &m.object,
                _ => return,
            },
            Expression::StaticMemberExpression(m) => &m.object,
            Expression::ComputedMemberExpression(m) => &m.object,
            Expression::ParenthesizedExpression(p) => {
                return self.narrow_chain_bases(&p.expression, out)
            }
            _ => return,
        };
        let Some(key) = self.path_key(inner) else { return };
        let cur = match self.narrowed.get(&key) {
            Some(t) => t.clone(),
            None => self.path_ty(inner),
        };
        if let Some(have) = cur.nullish()
            && have.undef
        {
            let left = Nullish { null: have.null, undef: false };
            let narrowed = if left.null {
                cur.inner().clone().opt_with(left)
            } else {
                cur.inner().clone()
            };
            let prev = self.narrowed.insert(key.clone(), narrowed);
            out.push((key, prev));
        }
        self.narrow_chain_bases(inner, out);
    }

    pub(super) fn member_key(&self, m: &StaticMemberExpression<'_>) -> Option<String> {
        let base = self.path_key(&m.object)?;
        Some(format!("{base}.{}", m.property.name))
    }

    pub(super) fn private_key(&self, p: &PrivateFieldExpression<'_>) -> Option<String> {
        let base = self.path_key(&p.object)?;
        Some(format!("{base}.#{}", p.field.name))
    }

    /// A statement list, and the one place flow narrowing outlives the
    /// statement that produced it.
    ///
    /// `if (x === null) return;` proves something about the rest of the list
    /// rather than about the `if`, and that is the shape every nullable member
    /// is reached through: `req.body`, `headers.get`, anything the table
    /// spells `Null<T>`. Without it the early return is the one form that does
    /// not work, and the error even suggests it.
    ///
    /// What makes keeping it safe is that it is kept *here*. The list puts
    /// back everything it narrowed when it ends, so what an early return
    /// proved never escapes the block it was written in, and a list that does
    /// not go through this simply does not get the narrowing rather than
    /// getting it wrongly.
    /// Forgets what was proved about the place an assignment writes.
    ///
    /// After the right side has been typed, never before: `d = d.next` reads
    /// `d` to compute what it stores, and at that point `d` is still whatever
    /// the test above the assignment proved it was. Clearing first made
    /// `while (d !== null) { d = d.next }` report the very null the loop had
    /// just ruled out.
    fn clear_path(&mut self, key: &str) {
        let children = format!("{key}.");
        self.narrowed.retain(|path, _| path != key && !path.starts_with(&children));
    }

    fn clear_target(&mut self, t: &'a AssignmentTarget<'a>) {
        match t {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                if let Some(s) = self.sym_of(id) {
                    self.clear_path(&format!("v{}", s.index()));
                }
            }
            AssignmentTarget::StaticMemberExpression(m) => {
                if let Some(k) = self.member_key(m) {
                    self.clear_path(&k);
                }
            }
            AssignmentTarget::PrivateFieldExpression(p) => {
                if let Some(k) = self.private_key(p) {
                    self.clear_path(&k);
                }
            }
            // A store through a computed key may land on any element, so
            // every element of the base that was narrowed is forgotten.
            AssignmentTarget::ComputedMemberExpression(m) => {
                if let Some(base) = self.path_key(&m.object) {
                    let children = format!("{base}.");
                    self.narrowed.retain(|path, _| !path.starts_with(&children));
                }
            }
            _ => {}
        }
    }

    /// The path an assignment target names, where it is one a test could have
    /// narrowed. Only a name and a chain of properties: anything computed is
    /// not a path a later read can be matched against.
    fn assign_key(&mut self, t: &'a AssignmentTarget<'a>) -> Option<String> {
        match t {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                self.sym_of(id).map(|s| format!("v{}", s.index()))
            }
            AssignmentTarget::StaticMemberExpression(m) => {
                let base = self.path_key(&m.object)?;
                Some(format!("{base}.{}", m.property.name))
            }
            AssignmentTarget::PrivateFieldExpression(p) => self.private_key(p),
            _ => None,
        }
    }

    pub(super) fn tc_seq(&mut self, stmts: &'a [Statement<'a>]) {
        // Nothing is undone here. A statement that narrows does its own
        // undoing and an `if` joins its branches, and an assignment is not a
        // hypothesis to undo at all: it is what the variable holds from there
        // on, and restoring the whole map at every block boundary threw that
        // away.
        for st in stmts {
            self.tc_stmt(st);
        }
    }

    /// A body that may run any number of times, including none.
    ///
    /// What it assigns is therefore not what the variable holds afterwards, so
    /// nothing it proves leaves it. Without this a `while` that assigns on
    /// some iteration would have narrowed the variable for the code after the
    /// loop, which is the one place assignment narrowing is unsound.
    pub(super) fn tc_maybe(&mut self, f: impl FnOnce(&mut Self)) {
        let saved = self.narrowed.clone();
        f(self);
        self.narrowed = saved;
    }


    /// Which member of a tagged type this type is, for an assertion that
    /// narrows one. `unknown`'s array member stands for any array and its
    /// record member for any record, so a shape lands on the tag it went in
    /// under.
    pub(super) fn tagged_member_of(&self, of: &Ty, ty: &Ty) -> Option<Ty> {
        let members = self.a.tagged_members(of)?;
        let want = ty.inner();
        members
            .iter()
            .find(|m| *m == want)
            .cloned()
            .or_else(|| {
                crate::ty::unknown_member_for(want).filter(|u| members.contains(u))
            })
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
        let saved = self.narrow(&c.test, first);
        let quiet = std::mem::replace(&mut self.quiet, true);
        let again = self.tc_expr(arm, Some(want));
        self.quiet = quiet;
        let fits = self.compatible(&again, want);
        if !fits {
            self.tc_expr(arm, started);
        }
        self.unnarrow(saved);
        fits.then(|| want.clone())
    }

    /// One string literal ruled in or out of a set of them.
    ///
    /// `keep` is whether this branch is the one where the value equals the
    /// literal. Equal leaves exactly that literal and rules the absent case
    /// out with it, a value that is `undefined` not being equal to a string;
    /// unequal leaves the rest of the set and keeps whatever option the
    /// declaration had, `undefined !== "help"` being true.
    fn narrow_str_set(
        &mut self,
        target: &'a Expression<'a>,
        want: &str,
        keep: bool,
    ) -> Option<Vec<(String, Option<Ty>)>> {
        self.narrow_str_lits(target, std::slice::from_ref(&want.to_string()), keep)
    }

    /// The same for a set of literals rather than one, which is what a
    /// `switch` arm names and what its `default` rules out.
    fn narrow_str_lits(
        &mut self,
        target: &'a Expression<'a>,
        want: &[String],
        keep: bool,
    ) -> Option<Vec<(String, Option<Ty>)>> {
        let key = self.path_key(target)?;
        let cur = match self.narrowed.get(&key) {
            Some(t) => t.clone(),
            None => self.path_ty(target),
        };
        let members: Vec<String> = match cur.inner() {
            Ty::StrSet(ms) => ms.clone(),
            Ty::StrLit(l) => vec![l.clone()],
            _ => return None,
        };
        if !want.iter().any(|w| members.iter().any(|m| m == w)) {
            return None;
        }
        let left: Vec<String> =
            members.into_iter().filter(|m| want.contains(m) == keep).collect();
        let inner = match left.len() {
            // Nothing left to be. That is what the `default` of a switch
            // naming every member reaches, and what `const n: never = k`
            // there is asserting, so answering `never` is what makes an
            // exhaustiveness check compile.
            //
            // Only where the type had no absent case: `undefined` is a value
            // no member ever covered, so ruling out every string leaves it
            // rather than nothing.
            0 if cur.nullish().is_none() => Ty::Never,
            0 => return None,
            1 => Ty::StrLit(left.into_iter().next().expect("one member")),
            _ => Ty::StrSet(left),
        };
        let t = match (keep, cur.nullish()) {
            (false, Some(n)) => Ty::Opt(Box::new(inner), n),
            _ => inner,
        };
        let prev = self.narrowed.insert(key.clone(), t);
        Some(vec![(key, prev)])
    }

    /// What two branches of a `||` agree on, for the branch that took it.
    ///
    /// Each side is narrowed on its own and undone, so neither is standing
    /// while the other is measured; a name only one side narrows is left
    /// alone, that side not having been the one that decided it.
    fn narrow_either(
        &mut self,
        left: &'a Expression<'a>,
        right: &'a Expression<'a>,
        positive: bool,
    ) -> Vec<(String, Option<Ty>)> {
        let proved = |inf: &mut Self, e: &'a Expression<'a>| {
            let undo = inf.narrow(e, positive);
            let got: Vec<(String, Ty)> = undo
                .iter()
                .filter_map(|(k, _)| inf.narrowed.get(k).map(|t| (k.clone(), t.clone())))
                .collect();
            inf.unnarrow(undo);
            got
        };
        let l = proved(self, left);
        if l.is_empty() {
            return Vec::new();
        }
        let r = proved(self, right);
        let mut saved = Vec::new();
        for (k, lt) in l {
            let Some((_, rt)) = r.iter().find(|(rk, _)| *rk == k) else { continue };
            let joined = self.either(right.span(), &lt, rt);
            let prev = self.narrowed.insert(k.clone(), joined);
            saved.push((k, prev));
        }
        saved
    }

    /// Flow narrowing for the shapes that actually appear in code:
    /// `if (x)`, `if (x !== null)`, and their negations.
    pub(super) fn narrow(&mut self, test: &'a Expression<'a>, positive: bool) -> Vec<(String, Option<Ty>)> {
        use BinaryOperator as B;
        // A `const` holding a test narrows as the test does, where every name
        // the test reads is a `const` too, so nothing it proved can have been
        // reassigned since: `const again = own !== undefined; again ? own : r`.
        if let Expression::Identifier(id) = test.without_parentheses()
            && let Some(s) = self.sym_of(id)
            && let Some((home, alias)) = self.condition_aliases.get(&s).copied()
            && home == self.file
            && self.reads_only_consts(alias)
        {
            let mut out = self.narrow(alias, positive);
            out.extend(self.narrow_core(test, positive));
            return out;
        }
        // `a?.b === x` where `x` cannot be absent: the chain reached its end
        // on the branch where the two are equal, so every base in front of it
        // is there. `state?.hash === hash && state.complete` is the shape.
        if let Expression::BinaryExpression(b) = test.without_parentheses()
            && matches!(b.operator, B::StrictEquality | B::Equality | B::StrictInequality | B::Inequality)
            && matches!(b.operator, B::StrictEquality | B::Equality) == positive
        {
            let loose = matches!(b.operator, B::Equality | B::Inequality);
            let mut bases = Vec::new();
            for (chain, other) in [(&b.left, &b.right), (&b.right, &b.left)] {
                if matches!(chain.without_parentheses(), Expression::ChainExpression(_))
                    && self.never_absent(other, loose)
                {
                    self.narrow_chain_bases(chain.without_parentheses(), &mut bases);
                }
            }
            if !bases.is_empty() {
                bases.extend(self.narrow_core(test, positive));
                return bases;
            }
        }
        self.narrow_core(test, positive)
    }

    /// Whether every name an expression reads is bound once: a `const`, or a
    /// parameter nothing assigns.
    fn reads_only_consts(&self, e: &Expression<'_>) -> bool {
        use oxc_ast_visit::Visit;
        struct Names<'s, 'a> {
            me: &'s Infer<'a>,
            ok: bool,
        }
        impl<'s, 'a, 'b> Visit<'b> for Names<'s, 'a> {
            fn visit_identifier_reference(&mut self, id: &IdentifierReference<'b>) {
                let scoping = self.me.sem().scoping();
                let Some(local) = id.reference_id.get().and_then(|r| scoping.get_reference(r).symbol_id()) else {
                    return;
                };
                if !scoping.get_resolved_references(local).any(|r| r.is_write()) {
                    return;
                }
                let s = self.me.a.aliased(self.me.global_sym(local));
                if self.me.a.var_mut.get(&s).copied().unwrap_or(true) {
                    self.ok = false;
                }
            }
            fn visit_function(&mut self, _: &Function<'b>, _: oxc_syntax::scope::ScopeFlags) {}
            fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'b>) {}
        }
        let mut names = Names { me: self, ok: true };
        names.visit_expression(e);
        names.ok
    }

    /// Whether a compared value is one that cannot be `undefined`, or under
    /// `==` cannot be `null` either.
    fn never_absent(&self, e: &Expression<'_>, loose: bool) -> bool {
        match e.without_parentheses() {
            Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::TemplateLiteral(_) => true,
            Expression::NullLiteral(_) => !loose,
            Expression::Identifier(id) if id.name == "undefined" => false,
            other => self.ty_at_opt(other.node_id()).is_some_and(|t| {
                !matches!(t.inner(), Ty::Undef | Ty::Null | Ty::Void | Ty::Unknown | Ty::Any | Ty::Error)
                    && match t.nullish() {
                        None => true,
                        Some(n) => !n.undef && !(loose && n.null),
                    }
            }),
        }
    }

    fn narrow_core(&mut self, test: &'a Expression<'a>, positive: bool) -> Vec<(String, Option<Ty>)> {
        use BinaryOperator as B;
        // Parentheses are a node here, and every test below asks what kind of
        // expression it has. `a && (b || c)` reached this with the `||` behind
        // one and proved nothing at all.
        if let Expression::ParenthesizedExpression(p) = test {
            return self.narrow(&p.expression, positive);
        }
        // `a && b` is true only where both are, so the branch that took it
        // knows everything either side proved. `a || b` is false only where
        // both are, which is the same rule read from the other end.
        //
        // The left is narrowed first and stays narrowed while the right is,
        // which is what makes `c !== undefined && typeof c === "number"` reach
        // the second test with an option already ruled out.
        if let Expression::LogicalExpression(l) = test {
            let both = match l.operator {
                LogicalOperator::And => positive,
                LogicalOperator::Or => !positive,
                LogicalOperator::Coalesce => false,
            };
            if both {
                let mut saved = self.narrow(&l.left, positive);
                saved.extend(self.narrow(&l.right, positive));
                return saved;
            }
            // The other way round, one side decided it and which one is not
            // known. Nothing follows in general, but where both sides narrow
            // the same name what holds there is the union of what each proved,
            // which is what a chain of equality tests against one key is:
            // `a === "x" || a === "y"` leaves `a` one of the two.
            return self.narrow_either(&l.left, &l.right, positive);
        }
        // `remove` is which nullish members the true branch rules out.
        // `x instanceof C` proves `x` is a `C` on the branch that took it, which
        // is the only way to reach a subclass's own members from a base-typed
        // value.
        if let Expression::BinaryExpression(b) = test {
            if b.operator == B::Instanceof {
                if let Some(named) = self.builtin_value(&b.right) {
                    let Some(key) = self.path_key(&b.left) else { return Vec::new() };
                    let cur = match self.narrowed.get(&key) {
                        Some(t) => t.clone(),
                        None => self.path_ty(&b.left),
                    };
                    let of = cur.inner().clone();
                    // One `TsEvent` under five surfaces, so a value declared
                    // `Event` may be any of them and the test is a read of the
                    // event rather than a constant. Only the true branch says
                    // anything: ruling one of five out leaves four, which is
                    // not a type here.
                    if of == Ty::Event && crate::ty::event_subtype_test(&named).is_some() {
                        if !positive {
                            return Vec::new();
                        }
                        let prev = self.narrowed.insert(key.clone(), named);
                        return vec![(key, prev)];
                    }
                    // A described box holds its type rather than being one of
                    // the tags, so the test proves it outright the way it does
                    // for a class, and the branch that failed proves nothing:
                    // the box can hold anything else the program boxes.
                    let boxed = matches!(of, Ty::Unknown | Ty::Iface(_))
                        || self
                            .a
                            .tagged_members(&of)
                            .is_some_and(|m| m.iter().any(|ty| matches!(ty, Ty::Described | Ty::Iface(_))));
                    if boxed && crate::ty::boxable(&named) {
                        // The branch that failed rules out the members that
                        // are the type named, as it does for a class: a box or
                        // an interface in the sum may still hold one, so those
                        // stay.
                        if !positive {
                            return self
                                .narrow_shape(&b.left, false, |t| crate::ty::is_builtin_instance(t, &named))
                                .unwrap_or_default();
                        }
                        let prev = self.narrowed.insert(key.clone(), self.one_boxed(named));
                        return vec![(key, prev)];
                    }
                    // Otherwise the members are the set the sum was declared
                    // with, so both branches narrow the way `typeof` does:
                    // ruling one out leaves the rest rather than leaving
                    // nothing said.
                    return self
                        .narrow_shape(&b.left, positive, |t| {
                            crate::ty::is_builtin_instance(t, &named)
                        })
                        .unwrap_or_default();
                }
                let Some(to) = self.class_value(&b.right) else { return Vec::new() };
                let Some(key) = self.path_key(&b.left) else { return Vec::new() };
                let cur = match self.narrowed.get(&key) {
                    Some(t) => t.clone(),
                    None => self.path_ty(&b.left),
                };
                // A sum carrying the described box proves the class outright,
                // the way an `unknown` does: no member of it is a class, so
                // the box is where the value went in and the id it records is
                // exactly what was asked. Falling into the branch below
                // instead left no member matching and narrowed to whichever
                // one was standing there, which for `object` is its array.
                if let Some(members) = self.a.tagged_members(cur.inner())
                    && (crate::ty::shape_tagged(cur.inner(), &members)
                        || members.iter().any(|member| matches!(member, Ty::Iface(_))))
                        && cur.inner() != &Ty::Unknown
                    {
                        // The branch that failed rules out the members that
                        // are the class or derive from it, which is what an
                        // early return after the test leaves the rest of the
                        // body with. A box or an interface in the sum may still
                        // hold one, so those stay.
                        if !positive {
                            let hits: Vec<Ty> = members
                                .iter()
                                .filter(|m| matches!(m, Ty::Class(c) if *c == to || Self::derives_from(&self.a, c, &to)))
                                .cloned()
                                .collect();
                            if hits.is_empty() {
                                return Vec::new();
                            }
                            return self.narrow_shape(&b.left, false, move |m| hits.contains(m)).unwrap_or_default();
                        }
                        let prev = self.narrowed.insert(key.clone(), Ty::Class(to));
                        return vec![(key, prev)];
                    }
                // A sum of classes is decided by its tag, so both branches
                // narrow: the members that are the class named, or derive from
                // it, are the ones a `true` leaves and a `false` removes.
                if matches!(cur.inner(), Ty::Sum(_)) {
                    let of = cur.inner().clone();
                    let members = self.a.tagged_members(&of).unwrap_or_default();
                    let hits: Vec<Ty> = members
                        .iter()
                        .filter(|m| match m {
                            Ty::Class(c) => {
                                *c == to || Self::derives_from(&self.a, c, &to)
                            }
                            _ => false,
                        })
                        .cloned()
                        .collect();
                    return self
                        .narrow_shape(&b.left, positive, move |m| hits.contains(m))
                        .unwrap_or_default();
                }
                if !positive {
                    return Vec::new();
                }
                // An `unknown` narrows to the class outright: what the test
                // asked is exactly what the box records, so there is no
                // hierarchy to walk and no declared type to compare against.
                if matches!(cur.inner(), Ty::Unknown | Ty::Shape(_) | Ty::Iface(_)) {
                    let prev = self.narrowed.insert(key.clone(), Ty::Class(to));
                    return vec![(key, prev)];
                }
                // The runtime value a program's class extends, narrowed to the
                // class: the same pointer, now with the class's members.
                if Self::native_of(&self.a, &to).is_some_and(|n| n == *cur.inner()) {
                    let prev = self.narrowed.insert(key.clone(), Ty::Class(to));
                    return vec![(key, prev)];
                }
                let Ty::Class(from) = cur.inner().clone() else { return Vec::new() };
                // Only a downcast tells us anything the declared type did not.
                if from == to || !Self::derives_from(&self.a, &to, &from) {
                    return Vec::new();
                }
                let prev = self.narrowed.insert(key.clone(), Ty::Class(to));
                return vec![(key, prev)];
            }
            // `typeof x === "string"` is what makes a sum usable: it decides
            // which member is in the cell, so the value can be read out of it
            // at that member's own type. The branch that took the test keeps
            // the members answering that word and the other branch keeps the
            // rest, so an `else` narrows too.
            if matches!(
                b.operator,
                B::StrictEquality | B::StrictInequality | B::Equality | B::Inequality
            ) {
                let eq = matches!(b.operator, B::StrictEquality | B::Equality);
                let pair = typeof_test(&b.left, &b.right)
                    .or_else(|| typeof_test(&b.right, &b.left));
                if let Some((target, word)) = pair
                    && let Some(r) = self.narrow_typeof(target, &word, eq == positive)
                {
                    return r;
                }
            }
            // `r.status === "fulfilled"` is what makes a discriminated union
            // usable: it decides which member `r` is, so `r.value` becomes
            // reachable and `r.reason` becomes an error. This is the whole
            // point of the discriminant.
            if matches!(b.operator, B::StrictEquality | B::StrictInequality) {
                let eq = b.operator == B::StrictEquality;
                let boolean = |e: &Expression<'_>| match e.without_parentheses() {
                    Expression::BooleanLiteral(b) => Some(b.value),
                    _ => None,
                };
                let pair = boolean(&b.right).and_then(|v| union_tag_of(&b.left).map(|(o, p)| (o, p, v)))
                    .or_else(|| boolean(&b.left).and_then(|v| union_tag_of(&b.right).map(|(o, p)| (o, p, v))));
                if let Some((obj, prop, value)) = pair
                    && let Some(r) = self.narrow_boolean_property(obj, &prop, Some(value), eq == positive)
                {
                    return r;
                }
                let pair = union_tag_test(&b.left, &b.right)
                    .or_else(|| union_tag_test(&b.right, &b.left));
                if let Some((obj, prop, lit)) = pair
                    && let Some(r) = self.narrow_union_tags(
                        obj,
                        &prop,
                        std::slice::from_ref(&lit),
                        eq == positive,
                    ) {
                        return r;
                    }
            }
        }
        // `a === "help"` decides a set of string literals the way a
        // discriminant decides a union of shapes: the branch that took it
        // keeps the one member and the other branch keeps the rest. Without
        // it a set stayed whole through a test that had already settled it,
        // and a chain of them proved nothing at all.
        if let Expression::BinaryExpression(b) = test
            && matches!(b.operator, B::StrictEquality | B::StrictInequality)
        {
            let eq = b.operator == B::StrictEquality;
            let lit = |e: &Expression<'_>| match e {
                Expression::StringLiteral(s) => Some(s.value.to_string()),
                _ => None,
            };
            let pair = lit(&b.right)
                .map(|l| (&b.left, l))
                .or_else(|| lit(&b.left).map(|l| (&b.right, l)));
            if let Some((target, want)) = pair
                && let Some(r) = self.narrow_str_set(target, &want, eq == positive)
            {
                return r;
            }
        }
        // `x === k` where `k` is a unique symbol decides a member of a sum
        // the way a string literal decides a set: `take(list) === Empty` is
        // how a sentinel is told from the element beside it. The other
        // branch keeps a plain `symbol`, which may be any symbol at all.
        if let Expression::BinaryExpression(b) = test
            && matches!(b.operator, B::StrictEquality | B::StrictInequality)
        {
            let keep = (b.operator == B::StrictEquality) == positive;
            let unique = |me: &Self, e: &Expression<'a>| {
                me.written_key(e).filter(|k| k.starts_with("@@sym:") || k.starts_with("@@unique:"))
            };
            let pair = unique(self, &b.right)
                .map(|k| (&b.left, k))
                .or_else(|| unique(self, &b.left).map(|k| (&b.right, k)));
            if let Some((target, k)) = pair
                && let Some(r) = self.narrow_shape(target, keep, |t| {
                    matches!(t, Ty::UniqueSym(n) if *n == k) || (keep && *t == Ty::Symbol)
                })
            {
                return r;
            }
        }
        // `"a" in x`, which is the test for a union whose members differ by
        // what they carry rather than by a discriminant they all have. The
        // branch that took it keeps the members with that property and the
        // other keeps the rest, so an `else` narrows too.
        if let Expression::BinaryExpression(b) = test
            && b.operator == B::In
            && let Some(name) = string_literal(&b.left)
            && let Some(r) = self.narrow_in(&b.right, &name, positive)
        {
            return r;
        }
        // `isThing(x)`, where `isThing` declares `v is T`. What a `true` from
        // it proves is the annotation's, which is the one thing `typeof`
        // cannot say: the six words it knows are not every type a program has,
        // and everything the allocator hands out answers `"object"`.
        if let Expression::CallExpression(c) = test
            && let Some(r) = self.narrow_predicate(c, positive)
        {
            return r;
        }
        // `Array.isArray(x)` decides one member the way `typeof` decides the
        // rest, and it is the only test that tells an array from an object.
        if let Expression::CallExpression(c) = test
            && let Expression::StaticMemberExpression(m) = &c.callee
        {
            let is_array = m.property.name == "isArray"
                && matches!(&m.object, Expression::Identifier(i) if i.name == "Array");
            let is_view = m.property.name == "isView"
                && matches!(&m.object, Expression::Identifier(i) if i.name == "ArrayBuffer" && self.sym_of(i).is_none());
            if is_view
                && let Some(arg) = c.arguments.first().and_then(|a| a.as_expression())
            {
                let cur = self.path_key(arg).and_then(|key| self.narrowed.get(&key).cloned())
                    .unwrap_or_else(|| self.path_ty(arg));
                let known = self.a.tagged_members(cur.inner());
                if matches!(cur.inner(), Ty::Iface(_)) {
                    if positive && let Some(r) = self.narrow_to(arg, cur.inner(), true) { return r; }
                } else if cur.inner() != &Ty::Unknown && !known.as_ref().is_some_and(|members| members.contains(&Ty::Described)) {
                    // A structural witness can hold a real view or a lookalike.
                    // Its runtime brand test can therefore take either branch.
                    if let Some(r) = self.narrow_shape(arg, positive, |t| {
                        if matches!(t, Ty::Iface(_)) { positive }
                        else { matches!(t, Ty::TypedArray(_) | Ty::DataView) }
                    }) {
                        return r;
                    }
                } else if positive {
                    let view = self.array_buffer_view_ty(None);
                    if let Some(r) = self.narrow_to(arg, &view, true) { return r; }
                }
            }
            if is_array
                && let Some(arg) = c.arguments.first().and_then(|a| a.as_expression())
                && let Some(r) = self.narrow_shape(arg, positive, |t| matches!(t, Ty::Array(_)))
            {
                return r;
            }
        }
        if let Some((obj, prop)) = union_tag_of(test)
            && let Some(narrowed) = self.narrow_boolean_property(obj, &prop, None, positive)
        {
            return narrowed;
        }
        let (target, want_nonnull, remove) = match test {
            Expression::Identifier(_)
            | Expression::StaticMemberExpression(_)
            | Expression::PrivateFieldExpression(_)
            | Expression::ComputedMemberExpression(_) => (test, true, Nullish::BOTH),
            // `if (options?.make)` is true only where `options` is there and
            // `make` is, so the branch that took it has both: the path is the
            // one `options.make` names and the bases below narrow the chain.
            Expression::ChainExpression(c)
                if matches!(c.expression, ChainElement::StaticMemberExpression(_)) =>
            {
                (test, true, Nullish::BOTH)
            }
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => {
                return self.narrow(&u.argument, !positive)
            }
            Expression::BinaryExpression(b) => {
                let (nn, strict) = match b.operator {
                    B::StrictInequality => (true, true),
                    B::Inequality => (true, false),
                    B::StrictEquality => (false, true),
                    B::Equality => (false, false),
                    _ => return Vec::new(),
                };
                // `x !== null` rules out only null; `x != null` is loose and
                // rules out undefined as well, exactly as JavaScript does.
                let kind = |e: &Expression<'_>| -> Option<Nullish> {
                    if matches!(e, Expression::NullLiteral(_)) {
                        Some(if strict { Nullish::NULL } else { Nullish::BOTH })
                    } else if matches!(e, Expression::Identifier(i) if i.name == "undefined") {
                        Some(if strict { Nullish::UNDEF } else { Nullish::BOTH })
                    } else {
                        None
                    }
                };
                if let Some(k) = kind(&b.right) {
                    (&b.left, nn, k)
                } else if let Some(k) = kind(&b.left) {
                    (&b.right, nn, k)
                } else {
                    return Vec::new();
                }
            }
            _ => return Vec::new(),
        };
        let Some(key) = self.path_key(target) else { return Vec::new() };
        let cur = match self.narrowed.get(&key) {
            Some(t) => t.clone(),
            None => self.path_ty(target),
        };
        // A tagged value carries `null` as one of its shapes rather than as an
        // option around it, so `x !== null` is the same narrowing
        // `Array.isArray` is: it keeps that shape or drops it. Without this a
        // `JSON.parse` result could be narrowed by `typeof` and by
        // `Array.isArray` and never by the test that tells `null` from an
        // object, which is the one JavaScript needs, `typeof null` being
        // `"object"`.
        //
        let explicit_nullish_test = matches!(test, Expression::BinaryExpression(_));
        // A truth test on a boolean says which of the two it is: `true` where
        // it passed and `false`, or whatever absence it may also be, where it
        // failed. `const { done, value } = r; if (done) return;` is how the
        // rest of the block knows the result it read was the one with a value.
        //
        // Only of a binding nothing writes. The builder takes the literal at
        // its word, and a property can change under a call between the test
        // and the read: `window.close()` makes `window.closed` true inside
        // `while (!window.closed)`.
        let settled = matches!(target, Expression::Identifier(id)
            if self.sym_of(id).is_some_and(|s| !self.written(s)));
        if !explicit_nullish_test && settled && matches!(cur.inner(), Ty::Bool) {
            let part = if positive { self.truthy_part(&cur) } else { self.falsy_part(&cur) };
            if let Some(t) = part
                && t != cur
            {
                let prev = self.narrowed.insert(key.clone(), t);
                return vec![(key, prev)];
            }
        }
        // A failed truthiness test can still be zero, false, or an empty
        // string. Only an explicit equality test proves a nullish value.
        let keep_nullish = want_nonnull != positive;
        let tagged_nullish_test = matches!(cur.inner(), Ty::Sum(_)) || cur == Ty::Unknown;
        if tagged_nullish_test && (!keep_nullish || explicit_nullish_test) {
            let keep = keep_nullish;
            if let Some(mut narrowed) = self.narrow_shape(target, keep, |t| {
                (*t == Ty::Null && remove.null) || (*t == Ty::Undef && remove.undef)
            }) {
                if !keep && remove.undef {
                    self.narrow_chain_bases(target, &mut narrowed);
                }
                return narrowed;
            }
        }
        if want_nonnull != positive {
            return Vec::new();
        }
        // This is the branch on which the value is not absent, so every base
        // of the chain that reached it is not absent either. Before the tests
        // below, which are about the value itself: a required property is not
        // optional and still says something about the object it is on.
        let mut bases: Vec<(String, Option<Ty>)> = Vec::new();
        if remove.undef {
            self.narrow_chain_bases(target, &mut bases);
        }
        if !cur.is_opt() || matches!(cur, Ty::Null | Ty::Undef) {
            return bases;
        }
        let Some(have) = cur.nullish() else { return bases };
        let left = Nullish {
            null: have.null && !remove.null,
            undef: have.undef && !remove.undef,
        };
        let narrowed = if left.null || left.undef {
            cur.inner().clone().opt_with(left)
        } else {
            cur.inner().clone()
        };
        if narrowed == cur {
            return bases;
        }
        let prev = self.narrowed.insert(key.clone(), narrowed);
        bases.push((key, prev));
        bases
    }

    /// Narrowing a sum by the word `typeof` answered.
    ///
    /// `keep` is whether the branch being typed is the one where the answer
    /// matched: `typeof x === "string"` keeps the string members on the true
    /// branch, and `typeof x !== "string"` keeps them on the false one.
    ///
    /// `undefined` is not a member of the sum but of the option around it, so
    /// it is answered from the nullish part; every other word is a set of
    /// members, and a set with nothing in it means the branch is unreachable
    /// rather than that there is nothing to say, which is why it narrows to
    /// `never`.
    /// Narrowing a tagged type to the members a predicate keeps.
    ///
    /// `keep` is whether the branch being typed is the one the predicate was
    /// true on, so the same call types both halves of an `if`.
    fn narrow_shape(
        &mut self,
        target: &'a Expression<'a>,
        keep: bool,
        pred: impl Fn(&Ty) -> bool,
    ) -> Option<Vec<(String, Option<Ty>)>> {
        let key = self.path_key(target)?;
        let cur = match self.narrowed.get(&key) {
            Some(t) => t.clone(),
            None => self.path_ty(target),
        };
        let of = cur.inner().clone();
        // A type that is not a union at all is its own one member on the
        // branch the test took, and that branch cannot be reached where it
        // does not match: `Array.isArray(c)` on a `Set` proves nothing there.
        // Answering the `Set` made `Array.isArray(c) ? c : Array.from(c)` a
        // union of the two, which is the shape a library writes to accept
        // either. The other branch keeps what it had, because ruling one
        // shape out of a type that is not a union rules nothing out, which is
        // `tsc`'s own rule and what leaves `Array.from(c)` a call.
        let members = match self.a.tagged_members(&of) {
            Some(m) => m,
            None if keep || cur.nullish().is_some() => vec![of.clone()],
            None => return None,
        };
        let kept: Vec<Ty> = members.iter().filter(|m| pred(m) == keep).cloned().collect();
        let nullish = cur.nullish().unwrap_or(Nullish { null: false, undef: of == Ty::Unknown });
        // Nullish values obey the same predicate whether carried in the
        // tagged members or in an option around them.
        let left = Nullish {
            null: nullish.null && pred(&Ty::Null) == keep,
            undef: nullish.undef && pred(&Ty::Undef) == keep,
        };
        let narrowed = self.tagged_of(kept, &members, &of, left);
        if narrowed == cur {
            return None;
        }
        let prev = self.narrowed.insert(key.clone(), narrowed);
        Some(vec![(key, prev)])
    }

    /// The type a surviving set of members makes: the whole type when nothing
    /// was ruled out, that member when one is left, a sum of them when several
    /// are, and `never` when the branch cannot be reached at all.
    fn tagged_of(&mut self, kept: Vec<Ty>, all: &[Ty], of: &Ty, left: Nullish) -> Ty {
        let base = match kept.len() {
            0 if !left.null && !left.undef => Ty::Never,
            0 if left.null && !left.undef => Ty::Null,
            0 => Ty::Undef,
            1 => kept.into_iter().next().expect("one member"),
            _ if kept == all && (*of != Ty::Unknown || left.undef) => of.clone(),
            _ => Ty::Sum(self.intern_sum(kept)),
        };
        if left.null || left.undef { base.opt_with(left) } else { base }
    }

    /// Keep every variant whose property can take this branch. An optional
    /// boolean may survive both branches; absence is falsy, not a false tag.
    fn narrow_boolean_property(
        &mut self,
        obj: &'a Expression<'a>,
        prop: &str,
        expected: Option<bool>,
        positive: bool,
    ) -> Option<Vec<(String, Option<Ty>)>> {
        let key = self.path_key(obj)?;
        let cur = self.narrowed.get(&key).cloned().unwrap_or_else(|| self.path_ty(obj));
        let Ty::Sum(_) = cur.inner() else { return None };
        let members = self.a.tagged_members(cur.inner())?;
        let mut kept = Vec::new();
        for member in &members {
            let field = self.a.declared_field(member, prop)?.ty.clone();
            // Boolean discriminants have exact truth halves. Other property
            // types stay possible until their truth partition is modeled.
            let possible = if !matches!(field.inner(), Ty::Bool | Ty::BoolLit(_) | Ty::Null | Ty::Undef) {
                true
            } else if let Some(expected) = expected {
                let present = field.inner();
                let truthy = self.truthy_part(present).is_some();
                let falsy = !matches!(present, Ty::Null | Ty::Undef)
                    && self.falsy_part(present).is_some();
                let absent = field.nullish().is_some();
                if positive {
                    if expected { truthy } else { falsy }
                } else {
                    absent || if expected { falsy } else { truthy }
                }
            } else if positive {
                self.truthy_part(&field).is_some()
            } else {
                self.falsy_part(&field).is_some()
            };
            if possible {
                kept.push(member.clone());
            }
        }
        let left = if positive {
            Nullish { null: false, undef: false }
        } else {
            cur.nullish().unwrap_or(Nullish { null: false, undef: false })
        };
        let narrowed = self.tagged_of(kept, &members, cur.inner(), left);
        if narrowed == cur { return None; }
        let prev = self.narrowed.insert(key.clone(), narrowed);
        Some(vec![(key, prev)])
    }

    /// Which members of a discriminated union a set of tag literals leaves.
    ///
    /// `keep` says whether the branch being typed is the one that matched, so
    /// the same call types both halves of an `if` and both a `switch` arm and
    /// its `default`: the arm names one literal and keeps it, and the default
    /// names every arm's and keeps the rest.
    fn narrow_union_tags(
        &mut self,
        obj: &'a Expression<'a>,
        prop: &str,
        lits: &[String],
        keep: bool,
    ) -> Option<Vec<(String, Option<Ty>)>> {
        let key = self.path_key(obj)?;
        let cur = match self.narrowed.get(&key) {
            Some(t) => t.clone(),
            None => self.path_ty(obj),
        };
        let Ty::Union(u) = cur.inner() else { return None };
        let info = self.a.unions.get(*u as usize)?.clone();
        if prop != info.tag {
            return None;
        }
        let left: Vec<(String, crate::mir::FieldOwner)> = info
            .members
            .iter()
            .filter(|(l, _)| lits.contains(l) == keep)
            .cloned()
            .collect();
        let t = self.union_of(&info.tag, left)?;
        let prev = self.narrowed.insert(key.clone(), t);
        Some(vec![(key, prev)])
    }

    /// The members of a discriminated union that carry a named property.
    ///
    /// `keep` is whether the branch being typed is the one the test was true
    /// on, so the same call types both halves of an `if`.
    fn narrow_in(
        &mut self,
        target: &'a Expression<'a>,
        name: &str,
        keep: bool,
    ) -> Option<Vec<(String, Option<Ty>)>> {
        let key = self.path_key(target)?;
        let cur = match self.narrowed.get(&key) {
            Some(t) => t.clone(),
            None => self.path_ty(target),
        };
        if matches!(cur.inner(), Ty::Sum(_)) {
            let of = cur.inner().clone();
            let members = self.a.tagged_members(&of)?;
            let with: Vec<Ty> = members
                .iter()
                .filter(|m| self.a.property_branch_possible(m, name, keep))
                .cloned()
                .collect();
            return self.narrow_shape(target, true, move |m| with.contains(m));
        }
        // A class without the field holds one of the classes below it that
        // declares it where the test passes, which is a type only where one
        // class does.
        if let Ty::Class(c) = cur.inner()
            && self.a.classes.get(c).is_some_and(|ci| ci.field(name).is_none())
        {
            if !keep {
                return None;
            }
            let roots = Infer::field_roots(&self.a, c, name, false);
            let [root] = roots.as_slice() else { return None };
            let narrowed = if cur.is_opt() { Ty::Class(root.clone()).opt() } else { Ty::Class(root.clone()) };
            let prev = self.narrowed.insert(key.clone(), narrowed);
            return Some(vec![(key, prev)]);
        }
        let Ty::Union(u) = cur.inner() else { return None };
        let info = self.a.unions.get(*u as usize)?.clone();
        let left: Vec<(String, crate::mir::FieldOwner)> = info
            .members
            .iter()
            .filter(|(_, o)| {
                let ty = match o {
                    crate::mir::FieldOwner::Shape(id) => Ty::Shape(*id),
                    crate::mir::FieldOwner::Class(name) => Ty::Class(name.clone()),
                    _ => unreachable!("union member is an object layout"),
                };
                self.a.property_branch_possible(&ty, name, keep)
            })
            .cloned()
            .collect();
        let t = self.union_of(&info.tag, left)?;
        let prev = self.narrowed.insert(key.clone(), t);
        Some(vec![(key, prev)])
    }

    /// The narrowing a `switch` arm makes, which is the one a chain of `===`
    /// against the same discriminant makes.
    ///
    /// `lits` is what this arm matches and `keep` whether it is the arm that
    /// matched, so a `default` is the same call carrying every arm's literal
    /// with `keep` false. Three discriminants reach it and they are the three
    /// `===` already narrows on: `typeof x`, a union's tag, and a value whose
    /// type is a set of string literals.
    pub(super) fn narrow_case(
        &mut self,
        disc: &'a Expression<'a>,
        lits: &[String],
        keep: bool,
    ) -> Vec<(String, Option<Ty>)> {
        if lits.is_empty() {
            return Vec::new();
        }
        if let Some(target) = typeof_arg(disc) {
            // One word at a time, because that is what `typeof` decides. An
            // arm naming one keeps it; a `default` naming several rules out
            // each in turn, which leaves what no arm asked for.
            if keep && lits.len() > 1 {
                return Vec::new();
            }
            let mut out = Vec::new();
            for w in lits {
                out.extend(self.narrow_typeof(target, w, keep).unwrap_or_default());
            }
            return out;
        }
        if let Some((obj, prop)) = union_tag_of(disc)
            && let Some(r) = self.narrow_union_tags(obj, &prop, lits, keep)
        {
            return r;
        }
        self.narrow_str_lits(disc, lits, keep).unwrap_or_default()
    }

    /// The narrowing a user-written type guard makes.
    ///
    /// The signature carries which parameter it is about and what a `true`
    /// proves, so this is the argument at that position narrowed to that type.
    /// An `asserts` guard is not one of these: it proves its answer from the
    /// statement on rather than on a branch, and `tc_stmt` is where that is.
    pub(super) fn narrow_predicate(
        &mut self,
        c: &'a CallExpression<'a>,
        keep: bool,
    ) -> Option<Vec<(String, Option<Ty>)>> {
        let p = self.call_predicate(c)?;
        if p.asserts {
            return None;
        }
        // `this is T` proves something about the object the call was made on
        // rather than about an argument, so what it narrows is the receiver.
        let arg = if p.on_this {
            let Expression::StaticMemberExpression(m) = &c.callee else { return None };
            &m.object
        } else {
            c.arguments.get(p.param)?.as_expression()?
        };
        self.note_predicate_target(arg);
        // Typed before it is narrowed, because the call is an ordinary one and
        // its arguments are checked wherever this test appears.
        self.narrow_to(arg, &p.ty, keep)
    }

    /// The binding a program's guard is about, for the builder to keep the
    /// tag test on: `Analysis::predicate_narrowed`.
    fn note_predicate_target(&mut self, arg: &'a Expression<'a>) {
        if let Expression::Identifier(id) = arg.without_parentheses()
            && let Some(sym) = self.sym_of(id)
        {
            self.a.predicate_narrowed.insert(sym);
        }
    }

    /// The guard a callee declares, wherever it is written.
    ///
    /// Three shapes carry one: a `function` declaration, whose `FnSig` holds
    /// it; a closure in a variable, where the binding does; and a method,
    /// where the class's own table does.
    fn call_predicate(&mut self, call: &'a CallExpression<'a>) -> Option<Predicate> {
        if let Some(predicate) = self.call_predicates.get(&(self.scope, call.node_id())) {
            return Some(predicate.clone());
        }
        if let Some(key) = self.a.call_target.get(&(self.scope, call.node_id())).cloned() {
            if let Some(predicate) = self.a.fns.get(&key).and_then(|sig| sig.predicate.clone()) {
                return Some(predicate);
            }
            if let Expression::StaticMemberExpression(member) = &call.callee {
                let receiver = self.path_ty(&member.object);
                if let Ty::Class(class) = receiver.inner()
                    && let Some(predicate) = self.a.classes.get(class)
                        .and_then(|class| class.methods.get(&key))
                        .and_then(|sig| sig.predicate.clone())
                {
                    return Some(predicate);
                }
            }
        }
        self.callee_predicate(&call.callee)
    }

    pub(super) fn callee_predicate(&mut self, callee: &'a Expression<'a>) -> Option<Predicate> {
        match callee {
            Expression::Identifier(id) => {
                if let Some(p) =
                    self.fn_sig(id.name.as_str()).and_then(|s| s.predicate.clone())
                {
                    return Some(p);
                }
                let s = self.sym_of(id)?;
                self.a.var_predicate.get(&s).cloned()
            }
            Expression::StaticMemberExpression(m) => {
                // `Option.isSome(o)`, where the guard is a name another module
                // exported. It is the same declaration a named import reaches,
                // so it carries the same predicate; this path knew only a
                // method's, and a library exporting one module per data
                // structure writes every guard the other way.
                let name = m.property.name.as_str();
                if let Some(dep) = self.module_of(&m.object)
                    && let crate::loader::Dep::File(f) = dep
                    && let Some(e) = self.a.exports.get(f as usize).and_then(|x| x.get(name))
                {
                    if let Some(k) = &e.func
                        && let Some(p) = self.a.fns.get(k).and_then(|s| s.predicate.clone())
                    {
                        return Some(p);
                    }
                    if let Some(v) = e.var
                        && let Some(p) = self.a.var_predicate.get(&v).cloned()
                    {
                        return Some(p);
                    }
                }
                let recv = self.path_ty(&m.object);
                let Ty::Class(c) = recv.inner() else { return None };
                self.a
                    .classes
                    .get(c)
                    .and_then(|ci| ci.methods.get(name))
                    .and_then(|sig| sig.predicate.clone())
            }
            // A guard written where it is handed over:
            // `xs.filter((s): s is Tall => "h" in s)`.
            Expression::ArrowFunctionExpression(f) => self.predicate_of(f.return_type.as_deref(), &f.params),
            Expression::FunctionExpression(f) => self.predicate_of(f.return_type.as_deref(), &f.params),
            Expression::ParenthesizedExpression(p) => self.callee_predicate(&p.expression),
            _ => None,
        }
    }

    /// The narrowing an assertion function makes, which holds from the call
    /// on rather than on a branch.
    ///
    /// `asserts v` with no type asserts only that the value is there, which is
    /// the `v != null` narrowing; with one it is the same narrowing a guard
    /// makes on the branch it proved.
    pub(super) fn narrow_assertion(
        &mut self,
        c: &'a CallExpression<'a>,
    ) -> Vec<(String, Option<Ty>)> {
        let Some(p) = self.call_predicate(c) else { return Vec::new() };
        if !p.asserts {
            return Vec::new();
        }
        let recv = match &c.callee {
            Expression::StaticMemberExpression(m) if p.on_this => Some(&m.object),
            _ => None,
        };
        let arg = match recv {
            Some(o) => o,
            None => {
                let Some(a) = c.arguments.get(p.param).and_then(|a| a.as_expression()) else {
                    return Vec::new();
                };
                a
            }
        };
        self.note_predicate_target(arg);
        if p.bare {
            return self.narrow_present(arg);
        }
        self.narrow_to(arg, &p.ty, true).unwrap_or_default()
    }

    /// A path narrowed to what it is when it is there at all, which is what
    /// `asserts v` says and what an `if (v == null) return` leaves behind.
    fn narrow_present(
        &mut self,
        target: &'a Expression<'a>,
    ) -> Vec<(String, Option<Ty>)> {
        let Some(key) = self.path_key(target) else { return Vec::new() };
        let cur = match self.narrowed.get(&key) {
            Some(t) => t.clone(),
            None => self.path_ty(target),
        };
        // A tagged value carries `null` as a member rather than as an option
        // around it, so what goes is that member and the option both.
        if matches!(cur.inner(), Ty::Sum(_) | Ty::Unknown) {
            return self
                .narrow_shape(target, false, |t| matches!(t, Ty::Null | Ty::Undef))
                .unwrap_or_default();
        }
        if !cur.is_opt() {
            return Vec::new();
        }
        let prev = self.narrowed.insert(key.clone(), cur.inner().clone());
        vec![(key, prev)]
    }

    /// A path narrowed to a named type, which is what a type guard and an
    /// assertion both come down to.
    ///
    /// Three shapes, and they are the three `instanceof` already has: a
    /// described box proves its type outright and its other branch proves
    /// nothing; a tagged value keeps the members the type admits and the other
    /// branch keeps the rest; and anything else is the declared type on the
    /// branch the guard proved and unchanged on the other.
    pub(super) fn narrow_to(
        &mut self,
        target: &'a Expression<'a>,
        want: &Ty,
        keep: bool,
    ) -> Option<Vec<(String, Option<Ty>)>> {
        let key = self.path_key(target)?;
        let cur = match self.narrowed.get(&key) {
            Some(t) => t.clone(),
            None => self.path_ty(target),
        };
        let of = cur.inner().clone();
        let members = self.a.tagged_members(&of);
        let boxed = of == Ty::Unknown
            || members.as_ref().is_some_and(|m| m.contains(&Ty::Described));
        if boxed && crate::ty::boxable(want.inner()) {
            if !keep {
                return None;
            }
            let prev = self.narrowed.insert(key.clone(), want.clone());
            return Some(vec![(key, prev)]);
        }
        if members.is_some() || cur.nullish().is_some() {
            // The type may itself be a union, in which case every member of it
            // survives: `v is string | number` keeps both.
            let mut wants: Vec<Ty> = match self.a.tagged_members(want.inner()) {
                Some(ms) => ms,
                None => vec![want.inner().clone()],
            };
            if let Some(nullish) = want.nullish() {
                if nullish.null { wants.push(Ty::Null); }
                if nullish.undef { wants.push(Ty::Undef); }
            }
            return self.narrow_shape(target, keep, |m| {
                wants.iter().any(|w| m.assignable_to(w))
            });
        }
        if !keep || cur.inner() == want.inner() {
            return None;
        }
        let prev = self.narrowed.insert(key.clone(), want.clone());
        Some(vec![(key, prev)])
    }

    fn narrow_typeof(
        &mut self,
        target: &'a Expression<'a>,
        word: &str,
        keep: bool,
    ) -> Option<Vec<(String, Option<Ty>)>> {
        let key = self.path_key(target)?;
        let cur = match self.narrowed.get(&key) {
            Some(t) => t.clone(),
            None => self.current_ty(target),
        };
        let of = cur.inner().clone();
        let members = match self.a.tagged_members(&of) {
            Some(m) => m,
            // A plain option is one member and its absence. `number |
            // undefined` is not a sum, so nothing here narrowed it at all and
            // `typeof x === "number"` left it optional; a `string | undefined`
            // survived only because a pointer read tolerates the null.
            //
            // Only where there is an option to remove: a type with no nullish
            // part has nothing this can say that the declaration did not, and
            // narrowing one to `never` on the branch a redundant test proves
            // impossible would refuse programs that are fine today.
            None if cur.nullish().is_some() => vec![of.clone()],
            None => return None,
        };
        let nullish = cur.nullish().unwrap_or(Nullish { null: false, undef: false });
        // An `unknown` is `undefined` when its pointer is null, so the option
        // it carries is not in the annotation the way a sum's is.
        let nullish = if of == Ty::Unknown {
            Nullish { null: nullish.null, undef: true }
        } else {
            nullish
        };

        // `typeof null` is `"object"` and `typeof undefined` is its own word,
        // so which of the two the option admits follows the same rule the
        // members do.
        let left = Nullish {
            null: nullish.null && (("object" == word) == keep),
            undef: nullish.undef && (("undefined" == word) == keep),
        };
        let kept: Vec<Ty> = members
            .iter()
            .filter(|m| (crate::ty::type_of_name(m) == word) == keep)
            .cloned()
            .collect();
        // A described box is one member however many types it holds, so a
        // word naming one of them is not answerable by filtering the member
        // list: every type in the box answers its own word and the member
        // answers none. What the box can hold is known here, so the branch
        // that keeps the word narrows to the types that answer it.
        //
        // Only where the ordinary filter found nothing, which is what keeps
        // `"object"` out of this: that word is `Array`'s, `Dict`'s and
        // `Null`'s as well, and they are members in their own right.
        if keep && kept.is_empty() && members.contains(&Ty::Described) {
            let hit: Vec<Ty> = self
                .a
                .described
                .iter()
                .filter(|t| crate::ty::type_of_name(t) == word)
                .cloned()
                .collect();
            if !hit.is_empty() {
                let narrowed = match hit.len() {
                    1 => hit.into_iter().next().unwrap_or(Ty::Error),
                    _ => Ty::Sum(self.intern_sum(hit)),
                };
                if narrowed == cur {
                    return None;
                }
                let prev = self.narrowed.insert(key.clone(), narrowed);
                return Some(vec![(key, prev)]);
            }
        }
        let narrowed = self.tagged_of(kept, &members, &of, left);
        if narrowed == cur {
            return None;
        }
        let prev = self.narrowed.insert(key.clone(), narrowed);
        Some(vec![(key, prev)])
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
                self.a.unions.push(UnionInfo { tag: tag.to_string(), members, numeric: false });
                Some(Ty::Union(self.a.unions.len() as u32 - 1))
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
    pub(super) fn callable_field(&mut self, recv: &Ty, prop: &str) -> Option<(Box<crate::ty::FnTy>, bool)> {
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
                let f = self.a.member_fields(o).into_iter().find(|f| f.name == prop)?;
                match &common {
                    None => common = Some(f.ty),
                    Some(t) if *t == f.ty => {}
                    Some(t) => common = Some(crate::ty::same_but_receiver(t, &f.ty)?),
                }
            }
            let ty = self.inferred_field_type(common?);
            return match ty.inner() {
                Ty::Fn(f) => Some((f.clone(), ty.is_opt())),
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
            Ty::Fn(f) => Some((f.clone(), ty.is_opt())),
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
    ) -> Option<Box<crate::ty::ForeignSig>> {
        let ty = match recv {
            Ty::Shape(i) => self.a.shapes.get(*i as usize)?.field(prop).map(|(_, f)| &f.ty),
            _ => None,
        }?;
        match ty.inner() {
            Ty::Foreign(sig) => Some(sig.clone()),
            _ => None,
        }
    }

    /// The declared type of an access path, ignoring any narrowing.
    fn path_ty(&mut self, e: &Expression<'_>) -> Ty {
        match e {
            Expression::Identifier(id) => self
                .sym_of(id)
                .and_then(|s| self.var_ty_of(s).cloned())
                .unwrap_or(Ty::Num),
            Expression::ThisExpression(_) => {
                self.this_sym.last().cloned().unwrap_or(Ty::Num)
            }
            Expression::ComputedMemberExpression(m) => self.ty_at_opt(m.node_id()).unwrap_or(Ty::Num),
            Expression::PrivateFieldExpression(p) => {
                let name = format!("#{}", p.field.name);
                match self.path_ty(&p.object).inner() {
                    Ty::Class(c) => self.class_path_member(c, &name).unwrap_or(Ty::Num),
                    _ => Ty::Num,
                }
            }
            Expression::StaticMemberExpression(m) => {
                // A member is declared by whatever its base is here, which a
                // test may have narrowed: `x.count` after `typeof x ===
                // "number"` ruled the number out is `Opts`'s field, where the
                // base's own declaration is a union that has no such field.
                let narrowed_base = self.path_key(&m.object).and_then(|k| self.narrowed.get(&k).cloned());
                let obj = match narrowed_base {
                    Some(t) => t,
                    None => self.path_ty(&m.object),
                };
                let prop = m.property.name.as_str();
                match obj.inner() {
                    Ty::Shape(i) => self.a.shapes[*i as usize]
                        .field(prop)
                        .map(|(_, f)| f.ty.clone())
                        .unwrap_or(Ty::Num),
                    Ty::Class(c) => self.class_path_member(c, prop).unwrap_or(Ty::Num),
                    // A field every member of a union of layouts holds, which
                    // is any of theirs: `step.value !== undefined` narrows
                    // what `step.value` reads next.
                    other if self.a.layout_members(other).is_some() => {
                        let members = self.a.layout_members(other).unwrap_or_default();
                        let mut parts = UnionParts::default();
                        for member in &members {
                            let held = match member {
                                Ty::Shape(i) => self.a.shapes[*i as usize].field(prop).map(|(_, f)| f.ty.clone()),
                                Ty::Class(c) => self.class_path_member(c, prop),
                                _ => None,
                            };
                            match held {
                                Some(t) => self.collect_member(t, &mut parts),
                                None => return Ty::Num,
                            }
                        }
                        self.assemble_union(m.span, parts)
                    }
                    // A property the table declares rather than a field of a
                    // layout: `process.stdout.columns` is one, and answering
                    // `number` for it left `typeof it === "number"` with
                    // nothing to narrow.
                    other => crate::api::property_on(other, prop)
                        .map_or(Ty::Num, |m| (m.ret)(other)),
                }
            }
            Expression::ParenthesizedExpression(p) => self.path_ty(&p.expression),
            // `a?.b` is the same path `a.b` is: `path_key` answers the same
            // key for both, so this has to answer the same type or a test on
            // the optional form narrows nothing. What differs is only that an
            // absent base makes the whole thing absent, which is the option
            // the property already carries or one this adds.
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::StaticMemberExpression(m) => {
                    let base = self.path_ty(&m.object);
                    let prop = m.property.name.as_str();
                    let field = match base.inner() {
                        Ty::Shape(i) => self.a.shapes[*i as usize]
                            .field(prop)
                            .map(|(_, f)| f.ty.clone()),
                        Ty::Class(cn) => self.class_path_member(cn, prop),
                        _ => None,
                    };
                    match field {
                        Some(t) if base.is_opt() => t.opt_with(crate::ty::Nullish::UNDEF),
                        Some(t) => t,
                        None => Ty::Num,
                    }
                }
                _ => Ty::Num,
            },
            _ => Ty::Num,
        }
    }

    /// Undoing what a test narrowed, in the order an undo log has to be
    /// replayed: last first.
    ///
    /// `a && b` narrows twice, and both may be about the same name. Replaying
    /// forwards would restore what the left test found and then overwrite it
    /// with what the right one did, leaving the name narrowed after the branch
    /// it was narrowed in.
    pub(super) fn unnarrow(&mut self, saved: Vec<(String, Option<Ty>)>) {
        for (k, t) in saved.into_iter().rev() {
            match t {
                Some(t) => self.narrowed.insert(k, t),
                None => self.narrowed.remove(&k),
            };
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

/// `x.tag === "lit"` decomposed into the object, the property and the literal.
/// `typeof e` compared against a string literal, as the pair a narrowing needs.
fn typeof_test<'x>(
    a: &'x Expression<'x>,
    b: &'x Expression<'x>,
) -> Option<(&'x Expression<'x>, String)> {
    let Expression::UnaryExpression(u) = a else { return None };
    if u.operator != UnaryOperator::Typeof {
        return None;
    }
    let Expression::StringLiteral(sl) = b else { return None };
    Some((&u.argument, sl.value.as_str().to_string()))
}

fn union_tag_test<'a>(
    member: &'a Expression<'a>,
    lit: &Expression<'a>,
) -> Option<(&'a Expression<'a>, String, String)> {
    let Expression::StaticMemberExpression(m) = member else { return None };
    // A discriminant may be a whole number as well as a string, and a union
    // files either under its decimal text. `m.tag === 0` therefore narrows
    // exactly as `m.kind === "circle"` does.
    let want = match lit {
        Expression::StringLiteral(sl) => sl.value.as_str().to_string(),
        Expression::NumericLiteral(nl) => crate::infer::decl::whole(nl.value)?.to_string(),
        _ => return None,
    };
    Some((&m.object, m.property.name.as_str().to_string(), want))
}

/// The value a `typeof` is asking about, for a `switch` whose discriminant is
/// one: `switch (typeof x)` decides the same thing a chain of `===` does.
fn typeof_arg<'x>(e: &'x Expression<'x>) -> Option<&'x Expression<'x>> {
    let Expression::UnaryExpression(u) = e else { return None };
    (u.operator == UnaryOperator::Typeof).then(|| &u.argument)
}

/// `x.kind` on its own, for a `switch` discriminant: the `===` form pairs it
/// with the literal, and a `switch` has the literals one per arm instead.
fn union_tag_of<'a>(e: &'a Expression<'a>) -> Option<(&'a Expression<'a>, String)> {
    let Expression::StaticMemberExpression(m) = e else { return None };
    Some((&m.object, m.property.name.as_str().to_string()))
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
    Some(Ty::Fn(Box::new(joined)))
}

/// The class a construct signature's value builds, where it is a class's own
/// constructor rather than any function that answers one.
pub fn class_constructed(sig: &crate::ty::FnTy) -> Option<String> {
    match &sig.ret {
        Ty::Class(c) if sig.construct => Some(c.clone()),
        _ => None,
    }
}
