//! Pass A over expressions: what a call, a member, an operator or a literal
//! answers, and the narrowing a test implies.

use super::*;
use super::check::{stmt_returns};
use super::decl::{CONFLICTING_JSON, Flat, RECURSIVE_JSON, UNDEFINED_JSON, is_import_meta, string_literal};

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
fn is_const_assertion(t: &TSType<'_>) -> bool {
    matches!(t, TSType::TSTypeReference(r)
        if matches!(&r.type_name, TSTypeName::IdentifierReference(i) if i.name == "const"))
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
    Other,
}

pub const MATH_INTEGRAL: &[&str] = &["floor", "ceil", "trunc", "round", "sign", "abs"];

impl<'a> Infer<'a> {
    pub(super) fn tc_expr(&mut self, e: &'a Expression<'a>, hint: Option<&Ty>) -> Ty {
        let id = e.node_id();
        let t = self.tc_expr_inner(e, hint);
        self.set_ty(id, t)
    }

    fn tc_expr_inner(&mut self, e: &'a Expression<'a>, hint: Option<&Ty>) -> Ty {
        match e {
            Expression::NullLiteral(_) => Ty::Null,
            Expression::NumericLiteral(_) => Ty::Num,
            Expression::BooleanLiteral(_) => Ty::Bool,
            // A string literal takes a literal type only where one is wanted.
            // Everywhere else it is a `string`, so `let s = "a"` stays widened
            // the way `let` does in TypeScript. Giving it the literal type even
            // when it does not match the hint is deliberate: the error then
            // reads `expected "a", found "b"` rather than naming `string`.
            Expression::StringLiteral(sl) => match hint.map(Ty::inner) {
                Some(Ty::StrLit(_) | Ty::StrSet(_)) => {
                    Ty::StrLit(sl.value.as_str().to_string())
                }
                _ => Ty::Str,
            },
            Expression::TemplateLiteral(t) => {
                for x in &t.expressions {
                    let ty = self.tc_expr(x, None);
                    if matches!(ty, Ty::Array(_) | Ty::TypedArray(_) | Ty::Class(_) | Ty::Void) {
                        self.err(x.span(), format!("cannot interpolate a `{ty}`"));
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
                    return self.tc_expr(&a.expression, hint);
                }
                let want = self.resolve(&a.type_annotation);
                let got = self.tc_expr(&a.expression, Some(&want));
                if got != want && !(got.is_num() && want.is_num()) {
                    self.err(a.span, format!("cannot reinterpret `{got}` as `{want}`"));
                }
                want
            }
            // `satisfies` checks and changes nothing: the expression keeps its
            // own type, which is the whole difference from `as`.
            Expression::TSSatisfiesExpression(a) => {
                let want = self.resolve(&a.type_annotation);
                let got = self.tc_expr(&a.expression, Some(&want));
                self.check(a.expression.span(), &got, &want);
                got
            }
            Expression::Identifier(id) => match self.sym_of(id) {
                Some(s) => {
                    if self.cur_fn.is_some() && self.a.is_global.contains(&s) {
                        self.a.captured.insert(s);
                    }
                    if let Some(t) = self.narrowed.get(&format!("v{}", s.index())) {
                        return t.clone();
                    }
                    if let Some((module, member)) = self.a.imports.get(&s).cloned() {
                        if let Some(t) = crate::api::property(&module, &member) {
                            return t;
                        }
                    }
                    match self.a.var_ty.get(&s) {
                        Some(t) => t.clone(),
                        None => match self.fn_sig(id.name.as_str()) {
                            Some(f) => Ty::Fn(Box::new(crate::ty::FnTy {
                                params: f.params.clone(),
                                ret: f.ret.clone(),
                            })),
                            None => Ty::Num,
                        },
                    }
                }
                None if id.name == "undefined" => Ty::Undef,
                None if id.name == "NaN" => Ty::Num,
                None if id.name == "Infinity" => Ty::Num,
                None => {
                    self.err(id.span, format!("`{}` is not defined", id.name));
                    Ty::Num
                }
            },
            Expression::ThisExpression(t) => match self.this_sym.last() {
                Some(t) => t.clone(),
                None => {
                    self.err(t.span, "`this` outside a method");
                    Ty::Num
                }
            },
            // A chain is a wrapper; each link carries its own `optional`
            // flag. The link's own node needs its type recorded too, because
            // codegen looks the link up directly.
            Expression::ChainExpression(ch) => match &ch.expression {
                ChainElement::CallExpression(c) => {
                    let t = self.tc_call(c);
                    self.set_ty(c.node_id(), t)
                }
                ChainElement::TSNonNullExpression(t) => {
                    let r = self.tc_expr(&t.expression, hint).inner().clone();
                    self.set_ty(t.node_id(), r)
                }
                ChainElement::StaticMemberExpression(m) => {
                    let t = self.tc_static_member(m);
                    self.set_ty(m.node_id(), t)
                }
                ChainElement::ComputedMemberExpression(m) => {
                    let t = self.tc_computed_member(m, m.node_id());
                    self.set_ty(m.node_id(), t)
                }
                ChainElement::PrivateFieldExpression(p) => {
                    self.err(p.span, "private fields are not supported");
                    Ty::Num
                }
            },
            Expression::AwaitExpression(a) => {
                let t = self.tc_expr(&a.argument, None);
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
                                    format!("`yield* {got}` suspends, so it needs an `async function*`"),
                                );
                            }
                            (**t).clone()
                        }
                        other => {
                            self.err(
                                e.span(),
                                format!("`yield*` needs a generator, array, iterator, set or string, got `{other}`"),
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
                            self.err(y.span, format!("`yield` here has to hand over a {want}"));
                        }
                    }
                }
                Ty::Undef
            }
            // `this.#x` is an ordinary field under a name no ordinary property
            // can collide with, so the layout carries it like any other.
            Expression::PrivateFieldExpression(p) => {
                let obj = self.tc_expr(&p.object, None);
                let name = format!("#{}", p.field.name);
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
                let a = self.tc_expr(&u.argument, None);
                match u.operator {
                    UnaryOperator::LogicalNot => Ty::Bool,
                    UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus => {
                        if !a.is_num() {
                            self.err(u.span, format!("expected `number`, found `{a}`"));
                        }
                        Ty::Num
                    }
                    UnaryOperator::BitwiseNot => Ty::Num,
                    // `typeof` reads a tag no value here carries, so it is the
                    // static type spelled out. That is strictly better than an
                    // engine, which has to look.
                    UnaryOperator::Typeof => Ty::Str,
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
                            DeleteTarget::Optional => {}
                            DeleteTarget::MapEntry => self.err(
                                u.span,
                                "`delete` removes a property, not an entry; use `.delete(k)`",
                            ),
                            DeleteTarget::Fixed(name, ty) => self.err(
                                u.span,
                                format!(
                                    "`delete` needs `{name}` to admit `undefined`, and it is `{ty}`"
                                ),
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
                let lt = self.tc_expr(&l.left, hint);
                if !(matches!(lt, Ty::Bool | Ty::Num | Ty::Str) || lt.is_opt() || lt.is_ptr()) {
                    self.err(l.left.span(), format!("`{lt}` is not usable as a condition"));
                }
                // The left operand of `??` and the true branch of `||` have
                // already been tested, so the result cannot be nullish there.
                let narrowed = match l.operator {
                    LogicalOperator::And => lt.clone(),
                    _ => lt.inner().clone(),
                };
                let rt = self.tc_expr(&l.right, Some(&narrowed));
                match l.operator {
                    LogicalOperator::And => {
                        // `a && b` is `b` when `a` is truthy, else `a`.
                        if matches!(lt, Ty::Null | Ty::Undef) {
                            lt
                        } else if self.compatible(&lt, &rt) {
                            rt
                        } else if self.compatible(&rt, &lt) {
                            lt
                        } else {
                            self.err(
                                l.span,
                                format!("`&&` needs compatible operands, found `{lt}` and `{rt}`"),
                            );
                            rt
                        }
                    }
                    _ => {
                        // `null || x` and `undefined ?? x` are always `x`.
                        if matches!(narrowed, Ty::Null | Ty::Undef) {
                            rt
                        } else if self.compatible(&rt, &narrowed) {
                            narrowed
                        } else if self.compatible(&narrowed, &rt) {
                            rt
                        } else {
                            let op = if l.operator == LogicalOperator::Coalesce { "??" } else { "||" };
                            self.err(
                                l.span,
                                format!("`{op}` needs compatible operands, found `{lt}` and `{rt}`"),
                            );
                            rt
                        }
                    }
                }
            }
            Expression::ConditionalExpression(c) => {
                self.tc_cond(&c.test);
                let saved = self.narrow(&c.test, true);
                let a = self.tc_expr(&c.consequent, hint);
                self.unnarrow(saved);
                let saved = self.narrow(&c.test, false);
                // Both arms answer to the same context, so the second is typed
                // against the hint rather than against the first arm wherever
                // literal types are in play. Otherwise the first arm has
                // already narrowed to `"a"` and `cond ? "a" : "b"` cannot type.
                let lit_hint = hint.filter(|h| {
                    matches!(h.inner(), Ty::StrLit(_) | Ty::StrSet(_) | Ty::Union(_))
                });
                let b = self.tc_expr(&c.alternate, lit_hint.or(Some(&a)));
                self.unnarrow(saved);
                if let Some(j) = join_str_lits(&a, &b) {
                    return j;
                }
                // Two members of the same union are that union, not one of
                // them: `cond ? okShape : errShape` under a `Settled` hint
                // answers `Settled`.
                if let Some(h) = hint.map(Ty::inner) {
                    if matches!(h, Ty::Union(_))
                        && self.compatible(&a, h)
                        && self.compatible(&b, h)
                    {
                        return h.clone();
                    }
                }
                self.check(c.alternate.span(), &b, &a);
                a
            }
            Expression::AssignmentExpression(a) => {
                let target = self.tc_target(&a.left);
                match a.operator {
                    AssignmentOperator::Assign => {
                        let got = self.tc_expr(&a.right, Some(&target));
                        self.check(a.right.span(), &got, &target);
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
                        let ok = (target.is_num() && got.is_num())
                            || (target == Ty::Str
                                && a.operator == AssignmentOperator::Addition
                                && !matches!(got, Ty::Array(_) | Ty::Class(_) | Ty::Void));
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
                        let got = self.tc_expr(&a.right, Some(&want));
                        self.check(a.right.span(), &got, &want);
                        if a.operator == AssignmentOperator::LogicalNullish && !target.is_opt() {
                            self.err(a.span, format!("`{target}` is never nullish, so `??=` never stores"));
                        }
                        return want;
                    }
                }
                target
            }
            Expression::UpdateExpression(u) => {
                let t = self.tc_simple_target(&u.argument);
                if !t.is_num() {
                    self.err(u.span, format!("`++`/`--` needs a number, found `{t}`"));
                }
                Ty::Num
            }
            Expression::CallExpression(c) => self.tc_call(c),
            Expression::NewExpression(n) => self.tc_new(n),
            Expression::StaticMemberExpression(m) => self.tc_static_member(m),
            Expression::ComputedMemberExpression(m) => {
                self.tc_computed_member(m, e.node_id())
            }
            Expression::ArrayExpression(a) => {
                if let Some(Ty::Tuple(want)) = hint.map(|h| h.inner()) {
                    let want = want.clone();
                    if want.len() != a.elements.len() {
                        self.err(
                            a.span,
                            format!("expected {} tuple element(s), got {}", want.len(), a.elements.len()),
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
                let elem = match hint {
                    Some(Ty::Array(e)) => Some((**e).clone()),
                    _ => None,
                };
                let mut inferred = elem.clone();
                for el in &a.elements {
                    if let ArrayExpressionElement::SpreadElement(sp) = el {
                        let t = self.tc_expr(&sp.argument, None);
                        let e = match t.inner() {
                            Ty::Array(x) | Ty::Iter(x) | Ty::Set(x) => (**x).clone(),
                            Ty::TypedArray(_) => Ty::Num,
                            Ty::Str => Ty::Str,
                            Ty::Map(k, v) => Ty::Tuple(vec![(**k).clone(), (**v).clone()]),
                            other => {
                                self.err(sp.span, format!("cannot spread a `{other}`"));
                                Ty::Num
                            }
                        };
                        match &inferred {
                            Some(w) => self.check(sp.span, &e, w),
                            None => inferred = Some(e),
                        }
                        continue;
                    }
                    let Some(x) = el.as_expression() else {
                        self.err(a.span, "array holes are not supported");
                        continue;
                    };
                    let t = self.tc_expr(x, inferred.as_ref());
                    match &inferred {
                        Some(w) => self.check(x.span(), &t, w),
                        None => inferred = Some(t),
                    }
                }
                match inferred {
                    Some(t) => Ty::Array(Box::new(t)),
                    None => {
                        self.err(a.span, "empty array literal needs a type annotation");
                        Ty::Array(Box::new(Ty::Num))
                    }
                }
            }
            Expression::ArrowFunctionExpression(f) => {
                let body = match &f.body {
                    ArrowFunctionBody::FunctionBody(b) => LamBody::Block(b),
                    other => LamBody::Expr(other.as_expression().unwrap()),
                };
                self.tc_lambda(
                    e.node_id(),
                    &f.params,
                    body,
                    f.return_type.as_deref(),
                    f.r#async,
                    hint,
                )
            }
            Expression::FunctionExpression(f) => {
                let Some(b) = &f.body else {
                    self.err(f.span, "function expression needs a body");
                    return Ty::Num;
                };
                // A generator has a state machine and a frame; a function
                // expression here is a closure over an environment and has
                // neither. Saying so beats the `yield` outside a generator
                // this would otherwise report from inside the body.
                if f.generator {
                    self.err(
                        f.span,
                        "a generator function expression is not supported yet: declare it as a `function*` and name it",
                    );
                    return Ty::Num;
                }
                self.tc_lambda(
                    e.node_id(),
                    &f.params,
                    LamBody::Block(b),
                    f.return_type.as_deref(),
                    f.r#async,
                    hint,
                )
            }
            Expression::ObjectExpression(o) => {
                // Under a union hint the literal answers to one member, and
                // which one is settled by the discriminant it writes. Without
                // this the fields get no hint at all, so `status: "fulfilled"`
                // stays a `string` and the literal matches no member.
                let want_shape = match hint.map(|h| h.inner()) {
                    Some(Ty::Shape(i)) => Some(*i),
                    Some(Ty::Union(u)) => {
                        let info = self.a.unions[*u as usize].clone();
                        let written = object_literal_str(o, &info.tag);
                        match written.as_deref().and_then(|v| info.member_of(v)) {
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
                                             its discriminant `{}` as a string literal, \
                                             so which member it is can be decided here",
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
                let mut fields: Vec<Field> = Vec::new();
                for prop in &o.properties {
                    // `{ ...a, y: 2 }`. Every layout here is known at compile
                    // time, so a spread is the source's fields written out in
                    // place and nothing at run time enumerates anything. A
                    // later property of the same name replaces an earlier one,
                    // which is the order the standard gives.
                    let ObjectPropertyKind::ObjectProperty(pr) = prop else {
                        let ObjectPropertyKind::SpreadProperty(sp) = prop else { continue };
                        let from = self.tc_expr(&sp.argument, None);
                        let Ty::Shape(i) = from.inner() else {
                            self.err(
                                sp.span,
                                format!("spreading `{from}` needs an object with a declared layout"),
                            );
                            continue;
                        };
                        let Some(src) = self.a.shapes.get(*i as usize).cloned() else { continue };
                        for f in src.fields {
                            match fields.iter_mut().find(|g| g.name == f.name) {
                                Some(g) => g.ty = f.ty,
                                None => fields.push(f),
                            }
                        }
                        continue;
                    };
                    if pr.computed {
                        self.err(pr.span, "computed keys are not supported");
                        continue;
                    }
                    let Some(name) = prop_name(&pr.key) else {
                        self.err(pr.span, "unsupported property key");
                        continue;
                    };
                    let fhint = want.as_ref().and_then(|w| w.field(&name)).map(|(_, f)| f.ty.clone());
                    let got = self.tc_expr(&pr.value, fhint.as_ref());
                    let ty = match fhint {
                        Some(w) => {
                            self.check_assign(pr.value.span(), &got, &w);
                            w
                        }
                        None => got,
                    };
                    fields.push(Field { name, ty, repr: Repr::Int });
                }
                let written: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
                // Under a union hint the answer is the member layout, not the
                // union: assignability takes it the rest of the way, and the
                // narrower type is what a `const` should keep.
                let target = want_shape.map(Ty::Shape);
                if let (Some(w), Some(i)) = (&want, target.as_ref().or(hint.map(|h| h.inner()))) {
                    // Missing optional fields default to null, so the literal
                    // still has the declared layout.
                    let mut ok = true;
                    for f in &w.fields {
                        if !fields.iter().any(|g| g.name == f.name) && !f.ty.is_opt() {
                            self.err(o.span, format!("missing property `{}`", f.name));
                            ok = false;
                        }
                    }
                    for g in &fields {
                        if w.field(&g.name).is_none() {
                            self.err(o.span, format!("`{}` is not a declared property here", g.name));
                            ok = false;
                        }
                    }
                    if ok {
                        if let Ty::Shape(idx) = i {
                            self.note_key_order(*idx, written);
                        }
                        return i.clone();
                    }
                }
                Ty::Shape(self.intern_shape(fields))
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
                    Expression::RegExpLiteral(_) => {
                        Some("regular expressions are not supported")
                    }
                    Expression::BigIntLiteral(_) => Some("`bigint` is not supported"),
                    Expression::YieldExpression(_) => None,
                    _ => None,
                };
                match what {
                    Some(msg) => self.err(other.span(), msg),
                    None => {
                        self.err(other.span(), "this expression is outside the supported subset")
                    }
                }
                Ty::Num
            }
        }
    }

    fn tc_binary(&mut self, b: &'a BinaryExpression<'a>) -> Ty {
        use BinaryOperator as B;
        // The right of `instanceof` names a class, which is not a value here,
        // so it is read before either side is typed as one.
        if b.operator == B::Instanceof {
            let l = self.tc_expr(&b.left, None);
            let Some(target) = self.class_value(&b.right) else {
                self.err(b.span, "`instanceof` needs a class name on the right");
                return Ty::Bool;
            };
            match l.inner() {
                Ty::Class(_) => {}
                other => self.err(
                    b.span,
                    format!("`instanceof` needs an object on the left, found `{other}`"),
                ),
            }
            let _ = target;
            return Ty::Bool;
        }
        let l = self.tc_expr(&b.left, None);
        let r = self.tc_expr(&b.right, Some(&l));
        let printable =
            |t: &Ty| !matches!(t, Ty::Array(_) | Ty::TypedArray(_) | Ty::Class(_) | Ty::Void);
        match b.operator {
            // JS string coercion: `"n=" + 1` is a string. Kept because every
            // benchmark and every console.log in the wild relies on it.
            B::Addition if l == Ty::Str || r == Ty::Str => {
                if !printable(&l) || !printable(&r) {
                    self.err(b.span, format!("cannot concatenate `{l}` and `{r}`"));
                }
                Ty::Str
            }
            B::Addition | B::Subtraction | B::Multiplication | B::Division | B::Remainder
            | B::Exponential => {
                if !l.is_num() || !r.is_num() {
                    self.err(
                        b.span,
                        format!("operator `{}` is not defined for `{l}` and `{r}`", b.operator.as_str()),
                    );
                }
                Ty::Num
            }
            B::BitwiseAnd | B::BitwiseOR | B::BitwiseXOR | B::ShiftLeft | B::ShiftRight
            | B::ShiftRightZeroFill => {
                if !l.is_num() || !r.is_num() {
                    self.err(b.span, format!("bitwise operators need numbers, found `{l}` and `{r}`"));
                }
                Ty::Num
            }
            B::LessThan | B::LessEqualThan | B::GreaterThan | B::GreaterEqualThan => {
                if l != r || !(l.is_num() || l == Ty::Str) {
                    self.err(b.span, format!("cannot compare `{l}` with `{r}`"));
                }
                Ty::Bool
            }
            B::Equality | B::StrictEquality | B::Inequality | B::StrictInequality => {
                let nullish = |t: &Ty| matches!(t, Ty::Null | Ty::Undef);
                let null_cmp = (nullish(&l) && (r.is_opt() || r.is_ptr()))
                    || (nullish(&r) && (l.is_opt() || l.is_ptr()));
                if !null_cmp && !self.compatible(&l, &r) && !self.compatible(&r, &l) {
                    self.err(b.span, format!("cannot compare `{l}` with `{r}`"));
                }
                Ty::Bool
            }
            // `k in m` over a map is a slot lookup. Over an object it is a
            // question the layout already answers, so it folds, and the one
            // case it cannot answer is an optional property, where the type
            // does not say whether the slot was ever written.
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
                    Ty::Shape(_) | Ty::Class(_) => {
                        let Some(name) = string_literal(&b.left) else {
                            self.err(b.span, "`in` over an object needs a literal property name");
                            return Ty::Bool;
                        };
                        let opt = match r.inner() {
                            Ty::Shape(i) => {
                                self.a.shapes[*i as usize].field(&name).map(|(_, f)| f.ty.is_opt())
                            }
                            Ty::Class(c) => {
                                self.a.classes.get(c).and_then(|ci| ci.field(&name)).map(|(_, f)| f.ty.is_opt())
                            }
                            _ => None,
                        };
                        if opt == Some(true) {
                            self.err(
                                b.span,
                                format!("`{name}` is optional here, so whether it is present is not something the layout records"),
                            );
                        }
                    }
                    other => self.err(b.span, format!("`in` is not defined for `{other}`")),
                }
                Ty::Bool
            }
            op => {
                self.err(b.span, format!("operator `{}` is not supported", op.as_str()));
                Ty::Num
            }
        }
    }

    fn tc_target(&mut self, t: &'a AssignmentTarget<'a>) -> Ty {
        match t {
            AssignmentTarget::AssignmentTargetIdentifier(id) => match self.sym_of(id) {
                Some(s) => {
                    if self.a.var_mut.get(&s) == Some(&false) {
                        self.err(id.span, format!("`{}` is a `const`", id.name));
                    }
                    if self.cur_fn.is_some() && self.a.is_global.contains(&s) {
                        self.a.captured.insert(s);
                    }
                    self.narrowed.remove(&format!("v{}", s.index()));
                    self.a.var_ty.get(&s).cloned().unwrap_or(Ty::Num)
                }
                None => {
                    self.err(id.span, format!("`{}` is not defined", id.name));
                    Ty::Num
                }
            },
            AssignmentTarget::StaticMemberExpression(m) => {
                if let Some(k) = self.member_key(m) {
                    self.narrowed.remove(&k);
                }
                if let Some(c) = self.class_value(&m.object) {
                    let prop = m.property.name.as_str();
                    return self.static_member_ty(&c, prop, m.span);
                }
                let obj = self.tc_expr(&m.object, None);
                let prop = m.property.name.as_str();
                if let Ty::Class(c) = obj.inner() {
                    let ci = self.a.classes.get(c);
                    if let Some(st) = ci.and_then(|ci| ci.setters.get(prop)) {
                        return st.params.first().cloned().unwrap_or(Ty::Num);
                    }
                    if ci.is_some_and(|ci| ci.getters.contains_key(prop) && ci.field(prop).is_none())
                    {
                        self.err(m.span, format!("`{prop}` is read-only: it has no setter"));
                        return Ty::Num;
                    }
                }
                // A property the table declares a write half for. `url.hash =
                // "x"` has no field to store into: it is a call, and what it
                // takes is the setter's parameter rather than the getter's
                // answer, which for `URL` happens to be the same type and need
                // not be.
                if let Some(st) = crate::api::setter_on(obj.inner(), prop) {
                    return st.sig(obj.inner()).params.first().cloned().unwrap_or(Ty::Str);
                }
                if crate::api::property_on(obj.inner(), prop).is_some() {
                    self.err(m.span, format!("`{obj}`'s `{prop}` is read-only: it has no setter"));
                    return Ty::Num;
                }
                self.tc_member_of(obj.inner().clone(), prop, m.span)
            }
            AssignmentTarget::PrivateFieldExpression(p) => {
                let obj = self.tc_expr(&p.object, None);
                let name = format!("#{}", p.field.name);
                self.tc_member_of(obj.inner().clone(), &name, p.span)
            }
            AssignmentTarget::ComputedMemberExpression(m) => {
                let obj = self.tc_expr(&m.object, None);
                self.tc_expr(&m.expression, Some(&Ty::Num));
                match obj {
                    Ty::Array(e) => *e,
                    // The store truncates to the element width, which is what
                    // `ToUint8` does, so any `number` is assignable.
                    Ty::TypedArray(_) => Ty::Num,
                    other => {
                        self.err(m.span, format!("cannot index into `{other}`"));
                        Ty::Num
                    }
                }
            }
            other => {
                self.err(other.span(), "unsupported assignment target");
                Ty::Num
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
                    self.a.var_ty.get(&s).cloned().unwrap_or(Ty::Num)
                }
                None => {
                    self.err(id.span, format!("`{}` is not defined", id.name));
                    Ty::Num
                }
            },
            SimpleAssignmentTarget::StaticMemberExpression(m) => self.tc_static_member(m),
            SimpleAssignmentTarget::ComputedMemberExpression(m) => {
                let obj = self.tc_expr(&m.object, None);
                self.tc_expr(&m.expression, Some(&Ty::Num));
                match obj {
                    Ty::Array(e) => *e,
                    _ => Ty::Num,
                }
            }
            other => {
                self.err(other.span(), "unsupported assignment target");
                Ty::Num
            }
        }
    }

    fn tc_tagged(&mut self, t: &'a TaggedTemplateExpression<'a>) -> Ty {
        let Expression::Identifier(id) = &t.tag else {
            self.err(t.span, "a template tag has to be a named function");
            return Ty::Str;
        };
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

    /// The enum an expression names.
    fn enum_value(&self, e: &Expression<'a>) -> Option<String> {
        let Expression::Identifier(id) = e else { return None };
        if self.sym_of(id).is_some_and(|s| self.a.var_ty.contains_key(&s)) {
            return None;
        }
        self.a.enum_scope[self.file as usize].get(id.name.as_str()).cloned()
    }

    /// The class an expression names, when it is the class itself rather than
    /// an instance of one.
    pub(super) fn class_value(&self, e: &'a Expression<'a>) -> Option<String> {
        let Expression::Identifier(id) = e else { return None };
        if self.sym_of(id).is_some_and(|s| self.a.var_ty.contains_key(&s)) {
            return None;
        }
        self.class_key(id.name.as_str()).cloned()
    }

    fn static_member_ty(&mut self, class: &str, prop: &str, span: Span) -> Ty {
        if let Some((_, f)) = self.a.static_field(class, prop) {
            return f.ty;
        }
        if let Some(sg) = self.a.static_method(class, prop) {
            return Ty::Fn(Box::new(crate::ty::FnTy { params: sg.params, ret: sg.ret }));
        }
        if let Some(entry) = crate::api::find(class, prop) {
            self.err(span, format!("`{class}.{prop}` is declared but not implemented yet"));
            return (entry.ret)(&Ty::Void);
        }
        self.err(span, format!("`{class}` has no static `{prop}`"));
        Ty::Num
    }

    /// `JSON.stringify(value, replacer, space)`, checked at the call.
    ///
    /// The value's type is what decides whether this can be written at all, so
    /// the check is a walk over it rather than an assignability test. A
    /// replacer is a function or a list of names, and neither is built: what
    /// goes there is `null`, which is what a program writes anyway to reach
    /// the third argument.
    fn json_stringify(&mut self, c: &'a CallExpression<'a>, span: Span) -> Ty {
        let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
            self.err(span, "`JSON.stringify` needs a value");
            return Ty::Str;
        };
        let got = self.tc_expr(e, None);
        let mut seen = Vec::new();
        if let Some(why) = self.json_unwritable(&got, &mut seen) {
            self.err(e.span(), why);
        }
        if let Some(r) = c.arguments.get(1).and_then(|a| a.as_expression()) {
            if !matches!(r, Expression::NullLiteral(_)) {
                self.err(
                    r.span(),
                    "a `JSON.stringify` replacer is not built yet; `null` is what goes here",
                );
            }
        }
        if let Some(sp) = c.arguments.get(2).and_then(|a| a.as_expression()) {
            let t = self.tc_expr(sp, None);
            if !matches!(t.inner(), Ty::Num | Ty::Str | Ty::StrLit(_)) {
                self.err(
                    sp.span(),
                    format!("`JSON.stringify`'s spacing is a number or a string; this is a {t}"),
                );
            }
        }
        if c.arguments.len() > 3 {
            self.err(span, "`JSON.stringify` takes a value, a replacer and a spacing");
        }
        Ty::Str
    }

    /// Why this type cannot be written as JSON, or `None`.
    ///
    /// Everything the standard defines and nobody means is refused by name: a
    /// `Map` and a `Set` are `{}` there, a function and `undefined` disappear,
    /// and a promise is its own empty object. Answering those quietly is the
    /// kind of divergence that is discovered in production.
    fn json_unwritable(&self, t: &Ty, seen: &mut Vec<u32>) -> Option<String> {
        match t.inner() {
            Ty::Num | Ty::Bool | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Null
            | Ty::TypedArray(_) => None,
            Ty::Array(e) => self.json_unwritable(e, seen),
            Ty::Tuple(es) => es.iter().find_map(|e| self.json_unwritable(e, seen)),
            Ty::Shape(i) => {
                if seen.contains(i) {
                    return Some(RECURSIVE_JSON.into());
                }
                let sh = self.a.shapes.get(*i as usize)?;
                // Key order is observable and a layout is shared between every
                // spelling of the same fields, so one written two ways has no
                // single order to write it in.
                if sh.key_conflict {
                    return Some(CONFLICTING_JSON.into());
                }
                let fields = sh.fields.clone();
                seen.push(*i);
                let bad = fields.iter().find_map(|f| self.json_unwritable(&f.ty, seen));
                seen.pop();
                bad
            }
            // A class declares its properties once and in one order, and a
            // base's come first because that is the order the constructors
            // assign them in. A `#private` field is not a property.
            Ty::Class(c) => {
                let ci = self.a.classes.get(c)?;
                let fields = ci.fields.clone();
                fields
                    .iter()
                    .filter(|f| !f.name.starts_with('#'))
                    .find_map(|f| self.json_unwritable(&f.ty, seen))
            }
            Ty::Undef => Some(UNDEFINED_JSON.into()),
            other => Some(format!(
                "`JSON.stringify` of a {other} is not written yet; the standard makes it `{{}}` or drops it, which is never what a program meant"
            )),
        }
    }

    pub(super) fn global_name(&self, e: &'a Expression<'a>) -> Option<String> {
        let Expression::Identifier(id) = e else { return None };
        if self.sym_of(id).is_some() {
            return None;
        }
        Some(id.name.as_str().to_string())
    }

    /// Which of the four shapes `delete x` was written on.
    ///
    /// The object is type-checked here rather than by the caller, so the error
    /// this produces names the property rather than the expression.
    fn delete_target(&mut self, e: &'a Expression<'a>) -> DeleteTarget {
        match e {
            Expression::ComputedMemberExpression(m) => {
                let obj = self.tc_expr(&m.object, None);
                if matches!(obj.inner(), Ty::Map(..)) {
                    return DeleteTarget::MapEntry;
                }
                DeleteTarget::Other
            }
            Expression::StaticMemberExpression(m) => {
                let obj = self.tc_expr(&m.object, None);
                let name = m.property.name.as_str();
                let Ty::Shape(idx) = obj.inner() else {
                    return DeleteTarget::Other;
                };
                let Some(sh) = self.a.shapes.get(*idx as usize) else {
                    return DeleteTarget::Other;
                };
                let Some(f) = sh.fields.iter().find(|f| f.name == name) else {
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

    fn tc_static_member(&mut self, m: &'a StaticMemberExpression<'a>) -> Ty {
        let prop = m.property.name.as_str().to_string();
        if is_import_meta(&m.object) {
            if self.graph.unit(self.file).meta(&prop).is_none() {
                self.err(m.span, format!("`import.meta.{prop}` is not supported"));
            }
            return Ty::Str;
        }
        if let Some(k) = self.member_key(m) {
            if let Some(t) = self.narrowed.get(&k) {
                return t.clone();
            }
        }
        if let Some(dep) = self.module_of(&m.object) {
            return self.module_member_ty(dep, &prop, m.span);
        }
        if let Some(e) = self.enum_value(&m.object) {
            let info = self.a.enums[&e].clone();
            return match info.value(&prop) {
                Some(EnumVal::Num(_)) => Ty::Num,
                Some(EnumVal::Str(_)) => Ty::Str,
                None => {
                    self.err(m.span, format!("`{e}` has no member `{prop}`"));
                    Ty::Num
                }
            };
        }
        if let Some(c) = self.class_value(&m.object) {
            return self.static_member_ty(&c, &prop, m.span);
        }
        if let Some(g) = self.global_name(&m.object) {
            if g == "Math" {
                return match prop.as_str() {
                    "PI" | "E" | "LN2" | "LN10" | "SQRT2" | "SQRT1_2" | "LOG2E" | "LOG10E" => {
                        Ty::Num
                    }
                    _ => {
                        self.err(m.span, format!("`Math.{prop}` is not supported"));
                        Ty::Num
                    }
                };
            }
            if g == "Number" {
                return match prop.as_str() {
                    "MAX_SAFE_INTEGER" | "MIN_SAFE_INTEGER" | "MAX_VALUE" | "MIN_VALUE"
                    | "EPSILON" | "POSITIVE_INFINITY" | "NEGATIVE_INFINITY" | "NaN" => Ty::Num,
                    _ => {
                        self.err(m.span, format!("`Number.{prop}` is not supported"));
                        Ty::Num
                    }
                };
            }
        }
        let obj = self.tc_expr(&m.object, None);
        if obj.is_opt() && !m.optional {
            self.err(
                m.span,
                format!("`{obj}` may be null; use `?.`, `!`, or narrow it"),
            );
        }
        let chained = m.optional && obj.is_opt();
        let base = self.tc_member_of(obj.inner().clone(), &prop, m.span);
        if chained { base.opt() } else { base }
    }

    fn tc_computed_member(
        &mut self,
        m: &'a ComputedMemberExpression<'a>,
        node: NodeId,
    ) -> Ty {
        if let Some(e) = self.enum_value(&m.object) {
            let info = self.a.enums[&e].clone();
            if let Some(name) = string_literal(&m.expression) {
                return match info.value(&name) {
                    Some(EnumVal::Num(_)) => Ty::Num,
                    Some(EnumVal::Str(_)) => Ty::Str,
                    None => {
                        self.err(m.span, format!("`{e}` has no member `{name}`"));
                        Ty::Num
                    }
                };
            }
            // The reverse lookup, which only a numeric enum whose values run
            // from zero has.
            if info.dense_names().is_none() {
                self.err(
                    m.span,
                    format!("`{e}` has no reverse lookup: its values are not `0..n`"),
                );
                return Ty::Str;
            }
            self.tc_expr(&m.expression, Some(&Ty::Num));
            return Ty::Str;
        }
        let obj = self.tc_expr(&m.object, None);
        if obj.is_opt() && !m.optional {
            self.err(m.span, format!("`{obj}` may be null; use `?.`, `!`, or narrow it"));
        }
        let idx = self.tc_expr(&m.expression, Some(&Ty::Num));
        if !idx.is_num() {
            self.err(
                m.expression.span(),
                format!("array index must be a number, found `{idx}`"),
            );
        }
        let base = match obj.inner() {
            // A tuple index is a compile-time constant, so the element type is
            // exact and the read cannot be missing.
            Ty::Tuple(ts) => {
                let ts = ts.clone();
                match &m.expression {
                    Expression::NumericLiteral(n) if (n.value as usize) < ts.len() => {
                        ts[n.value as usize].clone()
                    }
                    _ => {
                        self.err(m.span, "a tuple index must be a literal in range");
                        Ty::Num
                    }
                }
            }
            // Proven in range by the loop-shape analysis, so the read cannot
            // be missing.
            Ty::Array(e) => {
                if self.unchecked_index || self.a.unchecked.contains(&node) {
                    (**e).clone()
                } else {
                    (**e).clone().opt()
                }
            }
            // A typed array's element is always a `number`; the width is
            // storage rather than type.
            Ty::TypedArray(_) => {
                if self.unchecked_index || self.a.unchecked.contains(&node) {
                    Ty::Num
                } else {
                    Ty::Num.opt()
                }
            }
            other => {
                self.err(m.span, format!("cannot index into `{other}`"));
                Ty::Num
            }
        };
        if m.optional && obj.is_opt() { base.opt() } else { base }
    }

    pub(super) fn tc_member_of(&mut self, obj: Ty, prop: &str, span: Span) -> Ty {
        let m_span = span;
        // `"one".length` is `string`'s `length`.
        let obj = obj.widen_lits();
        // A property the table declares. `Stats` is the surface this exists
        // for: fourteen numbers that would otherwise be fourteen hand-written
        // arms here and fourteen more in the builder.
        if let Some(m) = crate::api::property_on(obj.inner(), prop) {
            if matches!(m.lower, crate::api::Lower::Todo) {
                self.err(
                    m_span,
                    format!("`{}.{}` is declared but not implemented yet", m.surface, m.name),
                );
            }
            return (m.ret)(obj.inner());
        }
        match (obj.inner(), prop) {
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
            (Ty::Shape(i), _) => {
                let sh = &self.a.shapes[*i as usize];
                match sh.field(prop) {
                    Some((_, f)) => f.ty.clone(),
                    None => {
                        let n = sh.name.clone().unwrap_or_else(|| "object".into());
                        self.err(m_span, format!("`{n}` has no property `{prop}`"));
                        Ty::Num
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
                let shared = info
                    .members
                    .iter()
                    .all(|(_, sh)| self.a.shapes[*sh as usize].field(prop).is_some());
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
            (Ty::Array(_), "length") | (Ty::TypedArray(_), "length") | (Ty::Str, "length") => {
                Ty::Num
            }
            (Ty::Class(c), _) => {
                if let Some(g) = self.a.classes.get(c).and_then(|ci| ci.getters.get(prop)) {
                    return g.ret.clone();
                }
                match self.a.classes.get(c).and_then(|ci| ci.field(prop)) {
                    Some((_, f)) => f.ty.clone(),
                    None => {
                        self.err(m_span, format!("`{c}` has no property `{prop}`"));
                        Ty::Num
                    }
                }
            }
            (t, _) => {
                self.err(m_span, format!("`{t}` has no property `{prop}`"));
                Ty::Num
            }
        }
    }

    /// A canonical name for an access path, so `r.note` and `this.head.next`
    /// can be narrowed the same way a plain variable is.
    fn path_key(&self, e: &Expression<'_>) -> Option<String> {
        match e {
            Expression::Identifier(id) => self.sym_of(id).map(|s| format!("v{}", s.index())),
            Expression::ThisExpression(_) => Some("this".into()),
            Expression::StaticMemberExpression(m) => self.member_key(m),
            Expression::ParenthesizedExpression(p) => self.path_key(&p.expression),
            _ => None,
        }
    }

    fn member_key(&self, m: &StaticMemberExpression<'_>) -> Option<String> {
        let base = self.path_key(&m.object)?;
        Some(format!("{base}.{}", m.property.name))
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
    pub(super) fn tc_seq(&mut self, stmts: &'a [Statement<'a>]) {
        let saved = self.narrowed.clone();
        for st in stmts {
            self.tc_stmt(st);
            if let Statement::IfStatement(i) = st {
                if i.alternate.is_none() && stmt_returns(&i.consequent) {
                    self.narrow(&i.test, false);
                }
            }
        }
        self.narrowed = saved;
    }

    /// A literal of callbacks at a call site, checked against the names the
    /// standard gives it.
    ///
    /// The object has to be written out here rather than passed in, which is
    /// what lets the names be read now: a field this does not have is an error
    /// naming it, where a runtime lookup would have been a default nobody
    /// asked for. It is one function because a source, a sink and a
    /// transformer are the same shape with different names in them.
    ///
    /// Each callback answers nothing rather than `Awaitable<Void>`, which is
    /// the type `serve`'s handler uses and which works there because both its
    /// arms answer a pointer. `void` and `Promise<void>` do not agree about
    /// even that, so a callback written one way and called the other reads a
    /// return register nobody wrote; an `async` one is refused below rather
    /// than called and hoped about.
    fn callback_literal(
        &mut self,
        e: &'a Expression<'a>,
        what: &str,
        example: &str,
        fields: &[(&str, Ty)],
        unbuilt: &[(&str, &str)],
    ) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                format!("the {what} has to be written out at the call here, as `{example}`"),
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), format!("spreading into a {what} is not supported"));
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), format!("a computed key in a {what} is not supported"));
                continue;
            };
            if let Some((_, why)) = unbuilt.iter().find(|(k, _)| *k == name.as_ref()) {
                self.err(p.value.span(), (*why).to_string());
                continue;
            }
            let Some((_, want)) = fields.iter().find(|(k, _)| *k == name.as_ref()) else {
                self.err(
                    p.value.span(),
                    format!("`{name}` is not a field of a {what}"),
                );
                continue;
            };
            let is_async = match &p.value {
                Expression::ArrowFunctionExpression(a) => a.r#async,
                Expression::FunctionExpression(f) => f.r#async,
                _ => false,
            };
            if is_async {
                self.err(
                    p.value.span(),
                    format!("an `async {name}` is not built yet: a callback that may or may not answer a promise has no one calling convention, so this one answers nothing"),
                );
                continue;
            }
            let got = self.tc_expr(&p.value, Some(want));
            self.check(p.value.span(), &got, want);
        }
    }

    /// A function of no arguments answering nothing, which is what `cancel`,
    /// `close` and `abort` all are here.
    fn takes_nothing(&self) -> Ty {
        Ty::Fn(Box::new(crate::ty::FnTy { params: Vec::new(), ret: Ty::Void }))
    }

    fn takes(&self, params: Vec<Ty>) -> Ty {
        Ty::Fn(Box::new(crate::ty::FnTy { params, ret: Ty::Void }))
    }

    /// What a stream carries, off the type argument where one is written.
    ///
    /// Bytes by default, because that is what a body is. A chunk has to be a
    /// counted pointer, since it travels through a promise and the promise is
    /// given the pair that releases it, so a stream of numbers is refused by
    /// name rather than answered wrongly.
    fn chunk_arg(&mut self, n: &'a NewExpression<'a>, at: usize, what: &str) -> Ty {
        let Some(a) = &n.type_arguments else {
            return Ty::TypedArray(crate::ty::Prim::U8);
        };
        let Some(p) = a.params.get(at) else {
            return Ty::TypedArray(crate::ty::Prim::U8);
        };
        let t = self.resolve(p);
        match t {
            Ty::Str | Ty::TypedArray(_) => t,
            other => {
                self.err(
                    n.span,
                    format!("a `{what}` carries `Uint8Array` or `string` chunks here; this one says {other}"),
                );
                Ty::TypedArray(crate::ty::Prim::U8)
            }
        }
    }

    /// The underlying source of `new ReadableStream`, checked at the call.
    ///
    /// Three functions, each with the signature the standard gives it, and
    /// nothing else: `type: "bytes"` is the BYOB reader, which waits on the
    /// aliasing decision, and it says so by name rather than being taken and
    /// ignored.
    fn stream_source(&mut self, e: &'a Expression<'a>, ctl: &Ty) {
        let takes_ctl = self.takes(vec![ctl.clone()]);
        let none = self.takes_nothing();
        self.callback_literal(
            e,
            "`ReadableStream` source",
            "{ pull(c) { ... } }",
            &[
                ("start", takes_ctl.clone()),
                ("pull", takes_ctl),
                ("cancel", none),
            ],
            &[(
                "type",
                "`type: \"bytes\"` is the BYOB reader, which is not built yet",
            )],
        );
    }

    /// The underlying sink of `new WritableStream`. `write` is handed the chunk
    /// and the controller, which is the writable under a second type.
    fn stream_sink(&mut self, e: &'a Expression<'a>, chunk: &Ty, ctl: &Ty) {
        let takes_ctl = self.takes(vec![ctl.clone()]);
        let takes_chunk = self.takes(vec![chunk.clone(), ctl.clone()]);
        let none = self.takes_nothing();
        self.callback_literal(
            e,
            "`WritableStream` sink",
            "{ write(chunk) { ... } }",
            &[
                ("start", takes_ctl),
                ("write", takes_chunk),
                ("close", none.clone()),
                ("abort", none),
            ],
            &[(
                "type",
                "a `WritableStream` has no `type`; the standard reserves the field and defines no value for it",
            )],
        );
    }

    /// The transformer of `new TransformStream`. `transform` is handed a chunk
    /// and the controller it enqueues the result through.
    fn stream_transformer(&mut self, e: &'a Expression<'a>, chunk: &Ty, ctl: &Ty) {
        let takes_ctl = self.takes(vec![ctl.clone()]);
        let takes_chunk = self.takes(vec![chunk.clone(), ctl.clone()]);
        self.callback_literal(
            e,
            "transformer",
            "{ transform(chunk, c) { ... } }",
            &[
                ("start", takes_ctl.clone()),
                ("transform", takes_chunk),
                ("flush", takes_ctl),
            ],
            &[
                (
                    "readableType",
                    "`readableType` is reserved by the standard and defines no value",
                ),
                (
                    "writableType",
                    "`writableType` is reserved by the standard and defines no value",
                ),
                (
                    "cancel",
                    "a transformer's `cancel` is not built yet; the readable half's own is what a consumer reaches",
                ),
            ],
        );
    }

    /// `{ highWaterMark }`, which is the half of a queuing strategy that means
    /// anything here. A `size` function would let a program count a chunk as
    /// something other than one, and nothing reads that yet, so it is refused
    /// by name rather than accepted and ignored.
    fn queuing_strategy(&mut self, e: &'a Expression<'a>) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                "the strategy has to be written out at the call here, as `{ highWaterMark: 4 }`",
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), "spreading into a strategy is not supported");
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), "a computed key in a strategy is not supported");
                continue;
            };
            match name.as_ref() {
                "highWaterMark" => {
                    let got = self.tc_expr(&p.value, Some(&Ty::Num));
                    self.check(p.value.span(), &got, &Ty::Num);
                }
                "size" => self.err(
                    p.value.span(),
                    "a `size` of a strategy is not built yet: a chunk counts as one, which is the default strategy the standard gives",
                ),
                other => self.err(
                    p.value.span(),
                    format!("`{other}` is not a field of a queuing strategy"),
                ),
            }
        }
    }

    /// `new Response(body, { status, headers })`, checked at the call.
    ///
    /// The object has to be written out here rather than passed in, which is
    /// what lets the names be read now: an option this does not have is an
    /// error naming it, where a runtime read would have been a default nobody
    /// asked for. What the values are is ordinary type checking.
    fn response_init(&mut self, e: &'a Expression<'a>) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                "the init has to be written out at the call here, as `{ status: 404 }`",
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), "spreading into a `Response` init is not supported");
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), "a computed key in a `Response` init is not supported");
                continue;
            };
            match name.as_ref() {
                "status" => {
                    let got = self.tc_expr(&p.value, Some(&Ty::Num));
                    self.check(p.value.span(), &got, &Ty::Num);
                }
                "headers" => self.response_init_headers(&p.value),
                "statusText" => self.err(
                    p.value.span(),
                    "`statusText` is not built yet; the status line's words come from the code",
                ),
                other => self.err(
                    p.value.span(),
                    format!("`{other}` is not an option of a `Response` init"),
                ),
            }
        }
    }

    fn response_init_headers(&mut self, e: &'a Expression<'a>) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                "the headers have to be written out at the call here, as `{ \"content-type\": \"text/html\" }`",
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), "spreading into a header set is not supported");
                continue;
            };
            if p.key.static_name().is_none() {
                self.err(e.span(), "a computed header name is not supported");
                continue;
            }
            let got = self.tc_expr(&p.value, Some(&Ty::Str));
            self.check(p.value.span(), &got, &Ty::Str);
        }
    }

    /// Flow narrowing for the shapes that actually appear in code:
    /// `if (x)`, `if (x !== null)`, and their negations.
    pub(super) fn narrow(&mut self, test: &'a Expression<'a>, positive: bool) -> Vec<(String, Option<Ty>)> {
        use BinaryOperator as B;
        // `remove` is which nullish members the true branch rules out.
        // `x instanceof C` proves `x` is a `C` on the branch that took it, which
        // is the only way to reach a subclass's own members from a base-typed
        // value.
        if let Expression::BinaryExpression(b) = test {
            if b.operator == B::Instanceof {
                if !positive {
                    return Vec::new();
                }
                let Some(to) = self.class_value(&b.right) else { return Vec::new() };
                let Some(key) = self.path_key(&b.left) else { return Vec::new() };
                let cur = match self.narrowed.get(&key) {
                    Some(t) => t.clone(),
                    None => self.path_ty(&b.left),
                };
                let Ty::Class(from) = cur.inner().clone() else { return Vec::new() };
                // Only a downcast tells us anything the declared type did not.
                if from == to || !Self::derives_from(&self.a, &to, &from) {
                    return Vec::new();
                }
                let prev = self.narrowed.insert(key.clone(), Ty::Class(to));
                return vec![(key, prev)];
            }
            // `r.status === "fulfilled"` is what makes a discriminated union
            // usable: it decides which member `r` is, so `r.value` becomes
            // reachable and `r.reason` becomes an error. This is the whole
            // point of the discriminant.
            if matches!(b.operator, B::StrictEquality | B::StrictInequality) {
                let eq = b.operator == B::StrictEquality;
                let pair = union_tag_test(&b.left, &b.right)
                    .or_else(|| union_tag_test(&b.right, &b.left));
                if let Some((obj, prop, lit)) = pair {
                    if let Some(key) = self.path_key(obj) {
                        let cur = match self.narrowed.get(&key) {
                            Some(t) => t.clone(),
                            None => self.path_ty(obj),
                        };
                        if let Ty::Union(u) = cur.inner() {
                            let info = self.a.unions[*u as usize].clone();
                            if prop == info.tag {
                                // The branch that took the test keeps the one
                                // member; the other branch keeps the rest.
                                let keep: Vec<(String, u32)> = info
                                    .members
                                    .iter()
                                    .filter(|(l, _)| (l == &lit) == (eq == positive))
                                    .cloned()
                                    .collect();
                                if let Some(t) = self.union_of(&info.tag, keep) {
                                    let prev = self.narrowed.insert(key.clone(), t);
                                    return vec![(key, prev)];
                                }
                            }
                        }
                    }
                }
            }
        }
        let (target, want_nonnull, remove) = match test {
            Expression::Identifier(_) | Expression::StaticMemberExpression(_) => {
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
        if !cur.is_opt() || matches!(cur, Ty::Null | Ty::Undef) {
            return Vec::new();
        }
        if want_nonnull != positive {
            return Vec::new();
        }
        let Some(have) = cur.nullish() else { return Vec::new() };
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
            return Vec::new();
        }
        let prev = self.narrowed.insert(key.clone(), narrowed);
        vec![(key, prev)]
    }

    /// The type a subset of a union's members makes: one member is that
    /// member's layout, several are a union of them, and none is nothing to
    /// narrow to.
    pub(super) fn union_of(&mut self, tag: &str, mut members: Vec<(String, u32)>) -> Option<Ty> {
        match members.len() {
            0 => None,
            1 => Some(Ty::Shape(members.remove(0).1)),
            _ => {
                members.sort();
                if let Some(u) =
                    self.a.unions.iter().position(|u| u.tag == tag && u.members == members)
                {
                    return Some(Ty::Union(u as u32));
                }
                self.a.unions.push(UnionInfo { tag: tag.to_string(), members });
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
    fn callable_field(&self, recv: &Ty, prop: &str) -> Option<(Box<crate::ty::FnTy>, bool)> {
        let ty = match recv {
            Ty::Shape(i) => self.a.shapes.get(*i as usize)?.field(prop).map(|(_, f)| &f.ty),
            Ty::Class(c) => self.a.classes.get(c)?.field(prop).map(|(_, f)| &f.ty),
            _ => None,
        }?;
        match ty.inner() {
            Ty::Fn(f) => Some((f.clone(), ty.is_opt())),
            _ => None,
        }
    }

    /// The declared type of an access path, ignoring any narrowing.
    fn path_ty(&mut self, e: &Expression<'_>) -> Ty {
        match e {
            Expression::Identifier(id) => self
                .sym_of(id)
                .and_then(|s| self.a.var_ty.get(&s).cloned())
                .unwrap_or(Ty::Num),
            Expression::ThisExpression(_) => {
                self.this_sym.last().cloned().unwrap_or(Ty::Num)
            }
            Expression::StaticMemberExpression(m) => {
                let obj = self.path_ty(&m.object);
                let prop = m.property.name.as_str();
                match obj.inner() {
                    Ty::Shape(i) => self.a.shapes[*i as usize]
                        .field(prop)
                        .map(|(_, f)| f.ty.clone())
                        .unwrap_or(Ty::Num),
                    Ty::Class(c) => self
                        .a
                        .classes
                        .get(c)
                        .and_then(|ci| ci.field(prop))
                        .map(|(_, f)| f.ty.clone())
                        .unwrap_or(Ty::Num),
                    _ => Ty::Num,
                }
            }
            Expression::ParenthesizedExpression(p) => self.path_ty(&p.expression),
            _ => Ty::Num,
        }
    }

    pub(super) fn unnarrow(&mut self, saved: Vec<(String, Option<Ty>)>) {
        for (k, t) in saved {
            match t {
                Some(t) => self.narrowed.insert(k, t),
                None => self.narrowed.remove(&k),
            };
        }
    }

    /// An options object written out at the call, whose fields are all
    /// booleans from a known set.
    ///
    /// The compiler reads these at the call site rather than laying an object
    /// out, so what it accepts has to be exactly what it can read: a literal,
    /// with `true` or `false` against a name the standard has. A misspelled
    /// option that was quietly ignored is how a `fatal` decoder stops being
    /// fatal without anything saying so.
    fn check_flag_options(&mut self, e: &'a Expression<'a>, allowed: &[&str], what: &str) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                format!("`{what}` options have to be written out here, as `{{ fatal: true }}`"),
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), format!("`{what}` options take no spread"));
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), format!("`{what}` options take a plain name"));
                continue;
            };
            if !allowed.contains(&name.as_ref()) {
                self.err(
                    e.span(),
                    format!("`{what}` has no `{name}` option; it takes {}", allowed.join(" and ")),
                );
                continue;
            }
            if !matches!(p.value, Expression::BooleanLiteral(_)) {
                self.err(e.span(), format!("`{name}` has to be written as `true` or `false` here"));
            }
        }
    }

    fn tc_new(&mut self, n: &'a NewExpression<'a>) -> Ty {
        let Some(cname) = self.new_target(&n.callee, n.span) else { return Ty::Num };
        // The synthesised `AggregateError` inherits `Error`'s constructor,
        // which takes a message and would leave `errors` empty. Rather than
        // build one that quietly answers wrongly, say so: `Promise.any` is the
        // only thing that produces one.
        if cname == "AggregateError" && self.a.builtin_error {
            self.err(
                n.span,
                "`AggregateError` is only produced by `Promise.any` here; declare a                  class of your own to construct one directly",
            );
            return Ty::Class("AggregateError".into());
        }
        if cname == "Promise" {
            let t = match &n.type_arguments {
                Some(a) => self.resolve(&a.params[0]),
                None => Ty::Void,
            };
            let resolve = if t == Ty::Void {
                Ty::Fn(Box::new(crate::ty::FnTy { params: vec![], ret: Ty::Void }))
            } else {
                Ty::Fn(Box::new(crate::ty::FnTy { params: vec![t.clone()], ret: Ty::Void }))
            };
            // An executor may take `reject` as well. A lambda that only names
            // `resolve` still satisfies this, because a function of fewer
            // parameters is assignable to one of more; the lowering passes as
            // many arguments as the executor actually declares, since a
            // closure is called through a pointer and handing it one more than
            // it takes is undefined.
            let reject = Ty::Fn(Box::new(crate::ty::FnTy {
                params: vec![Ty::Class("Error".into())],
                ret: Ty::Void,
            }));
            let exec = Ty::Fn(Box::new(crate::ty::FnTy {
                params: vec![resolve, reject],
                ret: Ty::Void,
            }));
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&exec));
                    self.check_assign(e.span(), &got, &exec);
                }
                None => self.err(n.span, "`new Promise` needs an executor"),
            }
            return Ty::Promise(Box::new(t));
        }
        if cname == "AbortController" {
            if !n.arguments.is_empty() {
                self.err(n.span, "`new AbortController` takes no arguments");
            }
            return Ty::Controller;
        }
        // `new TextDecoder(label, { fatal, ignoreBOM })`. The label is checked
        // at run time against the Encoding Standard's own table, because a
        // program may compute one; what is checked here is that it is a string
        // and that the options are the two flags the standard names.
        if cname == "TextDecoder" {
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, Some(&Ty::Str));
                if got.inner() != &Ty::Str {
                    self.err(e.span(), format!("a `TextDecoder` label is a string; this is a {got}"));
                }
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.check_flag_options(e, &["fatal", "ignoreBOM"], "TextDecoder");
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new TextDecoder` takes a label and its options");
            }
            return Ty::TextDecoder;
        }
        // `new Date()` is the clock, `new Date(ms)` an instant, and
        // `new Date(y, mo, ...)` a local civil time. The string form is absent
        // for the reason `Date.parse` is: matching node means V8's own parser,
        // and answering NaN where node answers a number is a divergence.
        if cname == "Date" {
            let n_args = n.arguments.len();
            if n_args == 1 {
                if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                    let got = self.tc_expr(e, Some(&Ty::Num));
                    if got.inner() == &Ty::Str {
                        self.err(
                            e.span(),
                            "`new Date(string)` is not built: parsing a date outside the ISO form is V8's own grammar, and answering NaN where node answers a number would be a divergence",
                        );
                    } else if got.inner() != &Ty::Num {
                        self.err(e.span(), format!("`new Date` takes a number of milliseconds; this is a {got}"));
                    }
                }
            } else {
                for arg in &n.arguments {
                    if let Some(e) = arg.as_expression() {
                        self.tc_expr(e, Some(&Ty::Num));
                    }
                }
                if n_args > 7 {
                    self.err(n.span, "`new Date` takes at most a year through milliseconds");
                }
            }
            return Ty::Date;
        }
        // `new Console(stdout, stderr)`. node also takes an options object;
        // that form needs `inspectOptions`, none of which are honoured, so it
        // is refused rather than accepted and ignored.
        if cname == "Console" {
            let n_args = n.arguments.len();
            if n_args == 0 || n_args > 2 {
                self.err(n.span, "`new Console` takes a stream to write to and optionally one for errors");
            }
            for arg in &n.arguments {
                if let Some(e) = arg.as_expression() {
                    let got = self.tc_expr(e, Some(&Ty::Stdio));
                    if got.inner() != &Ty::Stdio {
                        self.err(
                            e.span(),
                            format!("`new Console` takes a writable stream such as `process.stdout`; this is a {got}"),
                        );
                    }
                }
            }
            return Ty::Console;
        }
        if cname == "TextEncoder" {
            if !n.arguments.is_empty() {
                self.err(n.span, "`new TextEncoder` takes no arguments; it is always UTF-8");
            }
            return Ty::TextEncoder;
        }
        if cname == "Headers" {
            if !n.arguments.is_empty() {
                self.err(
                    n.span,
                    "`new Headers` takes no arguments here; set the fields you want on it",
                );
            }
            return Ty::Headers;
        }
        // `new ReadableStream({ start, pull, cancel })`. The underlying source
        // is an object literal whose fields are functions, written out at the
        // call: the names are read here, so a field this does not have is an
        // error naming it, and each function is checked against the signature
        // the standard gives it.
        //
        // Bytes, because that is what a body is and what `enqueue` takes. A
        // stream of anything else would have to infer its element from the
        // source, which is a different question and not one anything asks yet.
        if cname == "ReadableStream" {
            let elem = self.chunk_arg(n, 0, "ReadableStream");
            let ctl = Ty::StreamController(Box::new(elem.clone()));
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => self.stream_source(e, &ctl),
                None => self.err(
                    n.span,
                    "`new ReadableStream` needs a source here, as `{ pull(c) { ... } }`",
                ),
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.queuing_strategy(e);
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new ReadableStream` takes a source and a strategy, and nothing after them");
            }
            return Ty::ReadableStream(Box::new(elem));
        }
        // The writable half, and the same shape: a literal of callbacks read at
        // the call, and a strategy whose high-water mark is what `desiredSize`
        // answers.
        if cname == "WritableStream" {
            let elem = self.chunk_arg(n, 0, "WritableStream");
            let ctl = Ty::WritableController;
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => self.stream_sink(e, &elem, &ctl),
                None => self.err(
                    n.span,
                    "`new WritableStream` needs a sink here, as `{ write(chunk) { ... } }`",
                ),
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.queuing_strategy(e);
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new WritableStream` takes a sink and a strategy, and nothing after them");
            }
            return Ty::WritableStream(Box::new(elem));
        }
        // Bytes in and bytes out, for the same reason a `ReadableStream` is
        // bytes: a transform of anything else would have to infer both halves
        // from the transformer, which is a different question and not one
        // anything asks yet. The encoding streams are where a transform whose
        // halves differ comes from, and each of those is its own name.
        if cname == "TransformStream" {
            let takes = self.chunk_arg(n, 0, "TransformStream");
            let gives = self.chunk_arg(n, 1, "TransformStream");
            let ctl = Ty::TransformController(Box::new(gives.clone()));
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => self.stream_transformer(e, &takes, &ctl),
                None => self.err(
                    n.span,
                    "`new TransformStream` needs a transformer here, as `{ transform(chunk, c) { ... } }`",
                ),
            }
            for i in 1..3 {
                if let Some(e) = n.arguments.get(i).and_then(|a| a.as_expression()) {
                    self.queuing_strategy(e);
                }
            }
            if n.arguments.len() > 3 {
                self.err(n.span, "`new TransformStream` takes a transformer and two strategies, and nothing after them");
            }
            return Ty::TransformStream(Box::new(takes), Box::new(gives));
        }
        // The decoder already in `runtime/encoding.c` with the chunked path
        // turned on, so the label and the two flags are checked exactly as
        // `new TextDecoder`'s are.
        // `new ReadableStreamDefaultReader(stream)` and its writable twin,
        // which the standard has beside `getReader` and `getWriter` and which
        // are the same call: taking one locks the stream either way.
        if cname == "ReadableStreamDefaultReader" || cname == "WritableStreamDefaultWriter" {
            let readable = cname == "ReadableStreamDefaultReader";
            let what = if readable { "ReadableStream" } else { "WritableStream" };
            let mut elem = Ty::TypedArray(crate::ty::Prim::U8);
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, None);
                    let ok = match (readable, got.inner()) {
                        (true, Ty::ReadableStream(t)) | (false, Ty::WritableStream(t)) => {
                            elem = (**t).clone();
                            true
                        }
                        _ => false,
                    };
                    if !ok {
                        self.err(e.span(), format!("`new {cname}` takes a `{what}`; this is a {got}"));
                    }
                }
                None => self.err(n.span, format!("`new {cname}` needs a `{what}` to lock")),
            }
            if n.arguments.len() > 1 {
                self.err(n.span, format!("`new {cname}` takes a stream and nothing else"));
            }
            return if readable {
                Ty::StreamReader(Box::new(elem))
            } else {
                Ty::StreamWriter(Box::new(elem))
            };
        }
        if cname == "TextDecoderStream" {
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, Some(&Ty::Str));
                self.check(e.span(), &got, &Ty::Str);
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.check_flag_options(e, &["fatal", "ignoreBOM"], "TextDecoderStream");
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new TextDecoderStream` takes a label and its options, and nothing after them");
            }
            return Ty::TextDecoderStream;
        }
        // `new URL(input, base)`, and the free-standing query it carries.
        // Both take strings and nothing else: the record and array-of-pairs
        // forms of a `URLSearchParams` init are arguments the table cannot
        // spell, and each says so by name.
        if cname == "URL" || cname == "URLSearchParams" {
            let most = if cname == "URL" { 2 } else { 1 };
            for i in 0..most {
                if let Some(e) = n.arguments.get(i).and_then(|a| a.as_expression()) {
                    let got = self.tc_expr(e, Some(&Ty::Str));
                    if got.inner() != &Ty::Str {
                        self.err(
                            e.span(),
                            format!("`new {cname}` takes a string here; this is a {got}"),
                        );
                    }
                }
            }
            if cname == "URL" && n.arguments.is_empty() {
                self.err(n.span, "`new URL` needs a URL to parse");
            }
            if n.arguments.len() > most {
                self.err(
                    n.span,
                    format!("`new {cname}` takes {most} argument(s) here and was given {}", n.arguments.len()),
                );
            }
            return if cname == "URL" { Ty::Url } else { Ty::SearchParams };
        }
        if cname == "TextEncoderStream" {
            if !n.arguments.is_empty() {
                self.err(n.span, "`new TextEncoderStream` takes no arguments; it is always UTF-8");
            }
            return Ty::TextEncoderStream;
        }
        if cname == "Response" {
            // A string body or a byte one, which are the two forms the
            // standard's own body extraction produces and the two the runtime
            // can write. The second argument is `{ status, headers }`, which
            // is an object literal the runtime would have to be handed a
            // layout for; `response.headers.set(...)` is how a header is added
            // meanwhile, and it is what the specification's own mutable
            // `Headers` is for.
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, None);
                let ok = matches!(
                    got.inner(),
                    Ty::Str | Ty::TypedArray(_) | Ty::ReadableStream(_)
                );
                if !ok {
                    self.err(
                        e.span(),
                        format!(
                            "`new Response` takes a string, a `Uint8Array` or a `ReadableStream` body here; this is a {got}"
                        ),
                    );
                }
            }
            // `{ status, headers }`, written out at the call. The names are
            // read here rather than at run time, so a misspelling is an error
            // naming it rather than a default nobody asked for; the values are
            // ordinary expressions of the type each option takes.
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.response_init(e);
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new Response` takes a body and an init, and nothing after them");
            }
            return Ty::Response;
        }
        if let Some(p) = crate::ty::Prim::from_name(&cname) {
            // A length, and only a length. The other constructors JavaScript
            // has take a buffer or an array to copy, and neither exists here
            // yet; naming that is better than accepting one and quietly
            // producing an empty array of the wrong size.
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&Ty::Num));
                    if got.inner() != &Ty::Num {
                        self.err(
                            e.span(),
                            format!("`new {}` takes a length; this is a {got}", p.name()),
                        );
                    }
                }
                None => self.err(n.span, format!("`new {}` needs a length", p.name())),
            }
            if n.arguments.len() > 1 {
                self.err(n.span, format!("`new {}` takes one argument here", p.name()));
            }
            return Ty::TypedArray(p);
        }
        if cname == "AbortSignal" {
            self.err(
                n.span,
                "an `AbortSignal` comes from an `AbortController`; `new AbortSignal` is not constructible",
            );
            return Ty::Signal;
        }
        if cname == "Map" || cname == "Set" {
            for arg in &n.arguments {
                if let Some(e) = arg.as_expression() {
                    self.tc_expr(e, None);
                }
            }
            let args: Vec<Ty> = match &n.type_arguments {
                Some(a) => a.params.iter().map(|p| self.resolve(p)).collect(),
                None => Vec::new(),
            };
            if cname == "Set" {
                let t = args.first().cloned().unwrap_or_else(|| {
                    self.err(n.span, "`new Set` needs a type argument here");
                    Ty::Num
                });
                return Ty::Set(Box::new(t));
            }
            if args.len() < 2 {
                self.err(n.span, "`new Map` needs two type arguments here");
                return Ty::Map(Box::new(Ty::Str), Box::new(Ty::Num));
            }
            return Ty::Map(Box::new(args[0].clone()), Box::new(args[1].clone()));
        }
        if cname == "Array" {
            let elem = match &n.type_arguments {
                Some(a) => self.resolve(&a.params[0]),
                None => Ty::Num,
            };
            for arg in &n.arguments {
                if let Some(e) = arg.as_expression() {
                    self.tc_expr(e, Some(&Ty::Num));
                }
            }
            return Ty::Array(Box::new(elem));
        }
        // The rest of the Streams Standard, named rather than unknown. A
        // program reaching for one is told what it is waiting on, which is the
        // difference between a gap and a typo.
        if let Some(why) = stream_not_built(&cname) {
            self.err(n.span, why.to_string());
            return Ty::Num;
        }
        let Some(info) = self.a.classes.get(&cname) else {
            if crate::api::has_surface(&cname) {
                self.err(n.span, format!("`{cname}` is declared but not implemented yet"));
            } else {
                self.err(n.span, format!("unknown class `{cname}`"));
            }
            return Ty::Num;
        };
        let params = info.ctor.clone().unwrap_or_default();
        let min = info.ctor_min;
        if n.arguments.len() < min || n.arguments.len() > params.len() {
            self.err(
                n.span,
                format!(
                    "`new {cname}` expects {}..{} argument(s), got {}",
                    min,
                    params.len(),
                    n.arguments.len()
                ),
            );
        }
        for (arg, want) in n.arguments.iter().zip(&params) {
            if let Some(e) = arg.as_expression() {
                let got = self.tc_expr(e, Some(want));
                self.check(e.span(), &got, want);
            }
        }
        Ty::Class(cname)
    }

    fn tc_call(&mut self, c: &'a CallExpression<'a>) -> Ty {
        if matches!(&c.callee, Expression::Super(_)) {
            // `super(...)` runs the base constructor on the same object.
            let Some(FnKey::Ctor(cls)) = self.cur_fn.clone() else {
                self.err(c.span, "`super()` is only valid in a constructor");
                return Ty::Void;
            };
            let base = self.a.classes.get(&cls).and_then(|ci| ci.base.clone());
            let Some(base) = base else {
                self.err(c.span, format!("`{cls}` has no base class"));
                return Ty::Void;
            };
            let params = self.a.classes[&base].ctor.clone().unwrap_or_default();
            for (arg, want) in c.arguments.iter().zip(&params) {
                if let Some(e) = arg.as_expression() {
                    let got = self.tc_expr(e, Some(want));
                    self.check_assign(e.span(), &got, want);
                }
            }
            return Ty::Void;
        }
        if let Expression::StaticMemberExpression(m) = &c.callee {
            let prop = m.property.name.as_str().to_string();
            if matches!(&m.object, Expression::Super(_)) {
                // `super.m(...)` bypasses the vtable and calls the base body.
                let cls = match self.cur_fn.clone() {
                    Some(FnKey::Method(c, _)) | Some(FnKey::Ctor(c)) => c,
                    _ => {
                        self.err(m.span, "`super` is only valid inside a class");
                        return Ty::Num;
                    }
                };
                let base = self.a.classes.get(&cls).and_then(|ci| ci.base.clone());
                let Some(base) = base else {
                    self.err(m.span, format!("`{cls}` has no base class"));
                    return Ty::Num;
                };
                let Some(sig) = self.a.classes[&base].methods.get(&prop).cloned() else {
                    self.err(m.span, format!("`{base}` has no method `{prop}`"));
                    return Ty::Num;
                };
                for (arg, want) in c.arguments.iter().zip(&sig.params) {
                    if let Some(e) = arg.as_expression() {
                        let got = self.tc_expr(e, Some(want));
                        self.check_assign(e.span(), &got, want);
                    }
                }
                return sig.ret;
            }
            // `util.types.isDate(x)`, whose object is itself a member
            // expression rather than a namespace. The surface is named for the
            // pair, so nothing else has to know it is nested.
            if let Expression::StaticMemberExpression(outer) = &m.object {
                if let Some(Dep::Builtin(base)) = self.module_of(&outer.object) {
                    let nested = format!("{base}.{}", outer.property.name);
                    // `SURFACES` is per-file, so the table itself is what says
                    // whether this pair names one.
                    if crate::api::has_surface(&nested) {
                        let Some(entry) = crate::api::find(&nested, &prop) else {
                            self.err(m.span, format!("`{nested}.{prop}` is not supported"));
                            return Ty::Num;
                        };
                        if matches!(entry.lower, crate::api::Lower::Todo) {
                            self.err(
                                m.span,
                                format!("`{nested}.{prop}` is declared but not implemented yet"),
                            );
                            return Ty::Num;
                        }
                        let sg = entry.sig(&Ty::Void);
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                self.tc_expr(e, None);
                            }
                        }
                        return sg.ret;
                    }
                }
            }
            if let Some(dep) = self.module_of(&m.object) {
                return self.tc_module_call(dep, &prop, c, m.span);
            }
            if let Some(cls) = self.class_value(&m.object) {
                let Some(sg) = self.a.static_method(&cls, &prop) else {
                    return self.static_member_ty(&cls, &prop, m.span);
                };
                let what = format!("`{cls}.{prop}`");
                if c.arguments.len() < sg.min_args || c.arguments.len() > sg.params.len() {
                    self.err(
                        c.span,
                        format!("{what} takes {}..{} argument(s)", sg.min_args, sg.params.len()),
                    );
                }
                return self.tc_call_args(c, &sg.params, sg.ret, &what);
            }
            if let Some(g) = self.global_name(&m.object) {
                // The table is the inventory of the whole surface, including
                // what is declared and not built. Reaching one of those is an
                // error naming it rather than a member that is silently not
                // there, which is the difference between a gap and a mystery.
                if let Some(entry) = crate::api::find(&g, &prop) {
                    if matches!(entry.lower, crate::api::Lower::Todo) {
                        self.err(
                            m.span,
                            format!("`{g}.{prop}` is declared but not implemented yet"),
                        );
                        return (entry.ret)(&Ty::Void);
                    }
                }
                match g.as_str() {
                    // What `stringify` takes is any type at all and what it
                    // answers depends on which, so neither half is a line of
                    // table: this checks the argument is a type the walk can
                    // write, and `build.rs` emits the walk.
                    "JSON" if prop == "stringify" => return self.json_stringify(c, m.span),
                    // The members whose whole job is a counter or a label
                    // table come off the table like any other; only the ones
                    // that print their arguments are checked here, because
                    // what console refuses to print is part of its surface.
                    "console"
                        if crate::api::find("console", &prop).is_some_and(|m| {
                            matches!(m.lower, crate::api::Lower::Rt(..))
                        }) =>
                    {
                        let entry = crate::api::find("console", &prop).expect("checked");
                        let sg = entry.sig(&Ty::Void);
                        let n = c.arguments.len();
                        if !sg.variadic && n > sg.params.len() {
                            self.err(
                                c.span,
                                format!(
                                    "`console.{prop}` takes at most {} argument(s), got {n}",
                                    sg.params.len()
                                ),
                            );
                        }
                        for (arg, want) in c.arguments.iter().zip(&sg.params) {
                            if let Some(e) = arg.as_expression() {
                                self.tc_expr(e, Some(want));
                            }
                        }
                        return sg.ret;
                    }
                    "console"
                        if matches!(
                            prop.as_str(),
                            "log" | "error" | "warn" | "info" | "debug" | "dir"
                                | "group" | "groupCollapsed" | "assert"
                                | "table"
                        ) =>
                    {
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                let t = self.tc_expr(e, None);
                                // An array, an object and a tuple print
                                // through the `util.inspect` walk `build.rs`
                                // emits. What is left here is what has no
                                // written form yet, and each says so by name.
                                if matches!(
                                    t.inner(),
                                    Ty::TypedArray(_) | Ty::Class(_) | Ty::Void
                                ) {
                                    self.err(e.span(), format!("console.log cannot print a `{t}`"));
                                }
                            }
                        }
                        return Ty::Void;
                    }
                    "Array" if prop == "from" => {
                        let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                            self.err(c.span, "`Array.from` needs an argument");
                            return Ty::Num;
                        };
                        let t = self.tc_expr(e, None);
                        return match t.inner() {
                            Ty::Array(x) | Ty::Iter(x) | Ty::Set(x) => Ty::Array(x.clone()),
                            Ty::Str => Ty::Array(Box::new(Ty::Str)),
                            other => {
                                self.err(e.span(), format!("`Array.from` cannot take a `{other}`"));
                                Ty::Num
                            }
                        };
                    }
                    "Number" => {
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                self.tc_expr(e, Some(&Ty::Num));
                            }
                        }
                        return match prop.as_str() {
                            "isInteger" | "isFinite" | "isNaN" | "isSafeInteger" => Ty::Bool,
                            "parseFloat" | "parseInt" => Ty::Num,
                            _ => {
                                self.err(m.span, format!("`Number.{prop}` is not supported"));
                                Ty::Num
                            }
                        };
                    }
                    "Object" => {
                        let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                            self.err(c.span, format!("`Object.{prop}` needs an argument"));
                            return Ty::Num;
                        };
                        let t = self.tc_expr(e, None);
                        let Ty::Shape(i) = t.inner() else {
                            self.err(e.span(), format!("`Object.{prop}` needs an object, got `{t}`"));
                            return Ty::Num;
                        };
                        let sh = self.a.shapes[*i as usize].clone();
                        return match prop.as_str() {
                            "keys" => Ty::Array(Box::new(Ty::Str)),
                            "values" => {
                                let first = sh.fields.first().map(|f| f.ty.clone());
                                match first {
                                    Some(ft) if sh.fields.iter().all(|f| f.ty == ft) => {
                                        Ty::Array(Box::new(ft))
                                    }
                                    _ => {
                                        self.err(
                                            c.span,
                                            "`Object.values` needs every property to have the same type",
                                        );
                                        Ty::Num
                                    }
                                }
                            }
                            "entries" => {
                                let first = sh.fields.first().map(|f| f.ty.clone());
                                match first {
                                    Some(ft) if sh.fields.iter().all(|f| f.ty == ft) => {
                                        Ty::Array(Box::new(Ty::Tuple(vec![Ty::Str, ft])))
                                    }
                                    _ => {
                                        self.err(
                                            c.span,
                                            "`Object.entries` needs every property to have the same type",
                                        );
                                        Ty::Num
                                    }
                                }
                            }
                            _ => {
                                self.err(m.span, format!("`Object.{prop}` is not supported"));
                                Ty::Num
                            }
                        };
                    }
                    // `ReadableStream.from(iterable)` takes an iterable of
                    // anything and answers a stream of it, which is a chunk
                    // type this compiler would have to be given rather than
                    // read off a source.
                    "ReadableStream" if prop == "from" => {
                        self.err(
                            m.span,
                            "`ReadableStream.from` is not built yet; `new ReadableStream({ start(c) { ... } })` is what enqueues a known sequence",
                        );
                        return Ty::ReadableStream(Box::new(Ty::TypedArray(crate::ty::Prim::U8)));
                    }
                    // `URL.canParse` and `URL.parse`, which are the two ways
                    // to ask without a `try`. The second answers `null` rather
                    // than throwing, which is what makes it worth having.
                    "URL" if prop == "canParse" || prop == "parse" => {
                        for i in 0..2 {
                            if let Some(e) = c.arguments.get(i).and_then(|a| a.as_expression()) {
                                let got = self.tc_expr(e, Some(&Ty::Str));
                                self.check(e.span(), &got, &Ty::Str);
                            }
                        }
                        if c.arguments.is_empty() {
                            self.err(m.span, format!("`URL.{prop}` needs a URL"));
                        }
                        if c.arguments.len() > 2 {
                            self.err(m.span, format!("`URL.{prop}` takes a URL and a base"));
                        }
                        return if prop == "canParse" {
                            Ty::Bool
                        } else {
                            Ty::Url.opt_with(crate::ty::Nullish::NULL)
                        };
                    }
                    // Every `Date` static off the table, so adding one is
                    // a line in `src/api/date.rs` and nothing here.
                    "Date" => {
                        let Some(entry) = crate::api::find("Date", &prop) else {
                            self.err(m.span, format!("`Date.{prop}` is not a member of `Date`"));
                            return Ty::Num;
                        };
                        if matches!(entry.lower, crate::api::Lower::Todo) {
                            self.err(
                                m.span,
                                format!("`Date.{prop}` is declared but not implemented yet"),
                            );
                            return Ty::Num;
                        }
                        let sg = entry.sig(&Ty::Void);
                        let n = c.arguments.len();
                        if n < sg.min || (!sg.variadic && n > sg.params.len()) {
                            self.err(
                                c.span,
                                format!(
                                    "`Date.{prop}` takes {}..{} argument(s), got {n}",
                                    sg.min,
                                    sg.params.len()
                                ),
                            );
                        }
                        for (arg, want) in c.arguments.iter().zip(&sg.params) {
                            if let Some(e) = arg.as_expression() {
                                self.tc_expr(e, Some(want));
                            }
                        }
                        return sg.ret;
                    }
                    "Promise" => {
                        let arg = c.arguments.first().and_then(|a| a.as_expression());
                        return match prop.as_str() {
                            "all" => {
                                let t = arg.map(|e| self.tc_expr(e, None)).unwrap_or(Ty::Num);
                                match t {
                                    Ty::Array(inner) => match *inner {
                                        Ty::Promise(v) => Ty::Promise(Box::new(Ty::Array(v))),
                                        other => Ty::Promise(Box::new(Ty::Array(Box::new(other)))),
                                    },
                                    _ => {
                                        self.err(c.span, "`Promise.all` needs an array of promises");
                                        Ty::Num
                                    }
                                }
                            }
                            "resolve" => {
                                let t = arg.map(|e| self.tc_expr(e, None)).unwrap_or(Ty::Void);
                                Ty::Promise(Box::new(t))
                            }
                            // Nothing ever comes back out of a rejection, so
                            // there is no value type to name. `never` is
                            // assignable to whatever the context wanted.
                            "reject" => {
                                if let Some(e) = arg {
                                    self.tc_expr(e, None);
                                }
                                Ty::Promise(Box::new(Ty::Never))
                            }
                            "race" => {
                                let t = arg.map(|e| self.tc_expr(e, None)).unwrap_or(Ty::Num);
                                match t.inner() {
                                    Ty::Array(inner) => match inner.inner() {
                                        Ty::Promise(v) => Ty::Promise(v.clone()),
                                        other => Ty::Promise(Box::new(other.clone())),
                                    },
                                    _ => {
                                        self.err(c.span, "`Promise.race` needs an array of promises");
                                        Ty::Num
                                    }
                                }
                            }
                            "allSettled" => {
                                let t = arg.map(|e| self.tc_expr(e, None)).unwrap_or(Ty::Num);
                                match t.inner() {
                                    Ty::Array(inner) => {
                                        let v = match inner.inner() {
                                            Ty::Promise(v) => (**v).clone(),
                                            other => other.clone(),
                                        };
                                        let u = self.settled_union(v);
                                        Ty::Promise(Box::new(Ty::Array(Box::new(u))))
                                    }
                                    _ => {
                                        self.err(
                                            c.span,
                                            "`Promise.allSettled` needs an array of promises",
                                        );
                                        Ty::Num
                                    }
                                }
                            }
                            "withResolvers" => {
                                let t = match &c.type_arguments {
                                    Some(a) if !a.params.is_empty() => self.resolve(&a.params[0]),
                                    _ => {
                                        self.err(
                                            m.span,
                                            "`Promise.withResolvers` needs its value type \
                                             written out, as in \
                                             `Promise.withResolvers<number>()`: there is no \
                                             argument to infer it from",
                                        );
                                        Ty::Num
                                    }
                                };
                                let resolve = Ty::Fn(Box::new(crate::ty::FnTy {
                                    params: vec![t.clone()],
                                    ret: Ty::Void,
                                }));
                                let reject = Ty::Fn(Box::new(crate::ty::FnTy {
                                    params: vec![Ty::Class("Error".into())],
                                    ret: Ty::Void,
                                }));
                                let fields = vec![
                                    Field {
                                        name: "promise".into(),
                                        ty: Ty::Promise(Box::new(t)),
                                        repr: Repr::F64,
                                    },
                                    Field { name: "reject".into(), ty: reject, repr: Repr::F64 },
                                    Field { name: "resolve".into(), ty: resolve, repr: Repr::F64 },
                                ];
                                Ty::Shape(self.intern_shape(fields))
                            }
                            "any" => {
                                let t = arg.map(|e| self.tc_expr(e, None)).unwrap_or(Ty::Num);
                                if !self.a.classes.contains_key("AggregateError") {
                                    self.err(
                                        m.span,
                                        "`Promise.any` rejects with an `AggregateError`, and \
                                         this program declares an `Error` of its own, so there \
                                         is no `Error` to extend",
                                    );
                                    return Ty::Num;
                                }
                                match t.inner() {
                                    Ty::Array(inner) => match inner.inner() {
                                        Ty::Promise(v) => Ty::Promise(v.clone()),
                                        other => Ty::Promise(Box::new(other.clone())),
                                    },
                                    _ => {
                                        self.err(c.span, "`Promise.any` needs an array of promises");
                                        Ty::Num
                                    }
                                }
                            }
                            _ => {
                                self.err(m.span, format!("`Promise.{prop}` is not supported"));
                                Ty::Num
                            }
                        };
                    }
                    // The table is the whole of what these are, arity and
                    // lowering together. `Math` used to be two lists that did
                    // not agree: `log10` was declared as an intrinsic and
                    // refused here, because this one had never heard of it.
                    // Anything else with a static half joins by being declared,
                    // rather than by growing an arm of its own here.
                    "Math" | "String" => {
                        let surface = g.as_str();
                        let Some(member) = crate::api::find(surface, &prop) else {
                            self.err(m.span, format!("`{surface}.{prop}` is not supported"));
                            return Ty::Num;
                        };
                        if matches!(member.lower, crate::api::Lower::Todo) {
                            self.err(
                                m.span,
                                format!("`{surface}.{prop}` is declared and not built yet"),
                            );
                        }
                        let sig = member.sig(&Ty::Void);
                        let n = c.arguments.len();
                        let ok = if member.is_variadic {
                            n >= sig.min
                        } else {
                            n >= sig.min && n <= sig.params.len()
                        };
                        if !ok {
                            let want = if member.is_variadic {
                                format!("at least {}", sig.min)
                            } else if sig.min == sig.params.len() {
                                format!("{}", sig.min)
                            } else {
                                format!("{} to {}", sig.min, sig.params.len())
                            };
                            self.err(
                                c.span,
                                format!("`{surface}.{prop}` takes {want} argument(s)"),
                            );
                        }
                        // A variadic member repeats its last parameter, which
                        // is what lets one line describe any number of them.
                        for (i, arg) in c.arguments.iter().enumerate() {
                            if let Some(e) = arg.as_expression() {
                                let want = sig
                                    .params
                                    .get(i)
                                    .or_else(|| sig.params.last())
                                    .cloned()
                                    .unwrap_or(Ty::Num);
                                let t = self.tc_expr(e, Some(&want));
                                let fits = match &want {
                                    Ty::Array(_) => matches!(t.inner(), Ty::Array(_)),
                                    _ => t.is_num(),
                                };
                                if !fits {
                                    self.err(e.span(), format!("expected `{want}`, found `{t}`"));
                                }
                            }
                        }
                        return sig.ret;
                    }
                    _ => {}
                }
            }
            let obj = self.tc_expr(&m.object, None);
            let opt_call = m.optional || c.optional;
            if obj.is_opt() && !matches!(obj, Ty::Null | Ty::Undef) && !opt_call {
                self.err(m.span, format!("`{obj}` may be null; use `?.` or narrow it"));
            }
            // `a?.m()` is `undefined` when `a` is nullish.
            let make_opt = opt_call && obj.is_opt();
            let recv = obj.widen_lits().inner().clone();

            // Methods whose result type comes from a callback have to type the
            // callback first, so they are not in the signature table.
            if let Ty::Array(elem) = &recv {
                let e = (**elem).clone();
                match prop.as_str() {
                    "map" => {
                        let hint = Ty::Fn(Box::new(crate::ty::FnTy {
                            params: vec![e, Ty::Num],
                            ret: Ty::Never,
                        }));
                        let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) else {
                            self.err(c.span, "`map` needs a callback");
                            return Ty::Num;
                        };
                        let got = self.tc_expr(cb, Some(&hint));
                        let Ty::Fn(f) = got.inner() else {
                            self.err(cb.span(), "`map` needs a function");
                            return Ty::Num;
                        };
                        return Ty::Array(Box::new(f.ret.clone()));
                    }
                    "reduce" => {
                        let Some(init) = c.arguments.get(1).and_then(|a| a.as_expression()) else {
                            self.err(c.span, "`reduce` needs an initial value here");
                            return Ty::Num;
                        };
                        let acc = self.tc_expr(init, None);
                        let hint = Ty::Fn(Box::new(crate::ty::FnTy {
                            params: vec![acc.clone(), e, Ty::Num],
                            ret: acc.clone(),
                        }));
                        if let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) {
                            let got = self.tc_expr(cb, Some(&hint));
                            self.check_assign(cb.span(), &got, &hint);
                        }
                        return acc;
                    }
                    "find" => {
                        let hint = Ty::Fn(Box::new(crate::ty::FnTy {
                            params: vec![e.clone(), Ty::Num],
                            ret: Ty::Bool,
                        }));
                        if let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) {
                            let got = self.tc_expr(cb, Some(&hint));
                            self.check_assign(cb.span(), &got, &hint);
                        }
                        return e.opt();
                    }
                    _ => {}
                }
            }

            // `p.then(f)` is `await` through a different door: it becomes a
            // task that awaits `p` and calls `f`, so there is one suspension
            // mechanism rather than two. The chained promise is the task's own.
            if let Ty::Promise(v) = &recv {
                let value = (**v).clone();
                if prop == "then" {
                    let cb = Ty::Fn(Box::new(crate::ty::FnTy {
                        params: vec![value.clone()],
                        ret: Ty::Void,
                    }));
                    let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(m.span, "`then` takes a callback");
                        return Ty::Num;
                    };
                    if c.arguments.len() > 1 {
                        self.err(
                            m.span,
                            "`then` with a second callback is not supported; use                              `.catch(...)` after it, which is the same thing and                              reads better",
                        );
                        return Ty::Num;
                    }
                    let got = self.tc_expr(e, Some(&cb));
                    let Ty::Fn(f) = got.inner() else {
                        self.err(e.span(), format!("`then` takes a function, found `{got}`"));
                        return Ty::Num;
                    };
                    if f.params.len() > 1 {
                        self.err(e.span(), "`then`'s callback takes one argument");
                    }
                    if let Some(want) = f.params.first() {
                        if !self.compatible(&value, want) {
                            self.err(
                                e.span(),
                                format!("`then`'s callback takes `{want}`, but the                                          promise settles with `{value}`"),
                            );
                        }
                    }
                    return Ty::Promise(Box::new(f.ret.clone()));
                }
                if prop == "catch" {
                    let cb = Ty::Fn(Box::new(crate::ty::FnTy {
                        params: vec![Ty::Class("Error".into())],
                        ret: value.clone(),
                    }));
                    let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(m.span, "`catch` takes a handler");
                        return Ty::Num;
                    };
                    let got = self.tc_expr(e, Some(&cb));
                    let Ty::Fn(f) = got.inner() else {
                        self.err(e.span(), format!("`catch` takes a function, found `{got}`"));
                        return Ty::Num;
                    };
                    if f.params.len() > 1 {
                        self.err(e.span(), "`catch`'s handler takes one argument");
                    }
                    // TypeScript answers `Promise<T | U>` here. A union of two
                    // unrelated types has no single representation, so the
                    // handler has to answer with something the promise could
                    // already have settled with, and a mismatch is named.
                    //
                    // A handler answering with nothing used to be let through,
                    // which is how `p.catch(() => {})` on a `Promise<number>`
                    // compiled: the reaction then read a double the handler had
                    // never written and trapped on it. Where the promise itself
                    // settles with nothing there is nothing to answer with and
                    // `compatible` says so, so this needs no exception for it.
                    if !self.compatible(&f.ret, &value) {
                        let ret = f.ret.clone();
                        self.err(
                            e.span(),
                            format!(
                                "`catch`'s handler answers with `{ret}`, but the promise settles with `{value}`; a union of the two has no single representation here"
                            ),
                        );
                    }
                    return Ty::Promise(Box::new(value));
                }
                if prop == "finally" {
                    let cb = Ty::Fn(Box::new(crate::ty::FnTy { params: vec![], ret: Ty::Void }));
                    let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(m.span, "`finally` takes a callback");
                        return Ty::Num;
                    };
                    let got = self.tc_expr(e, Some(&cb));
                    let Ty::Fn(f) = got.inner() else {
                        self.err(e.span(), format!("`finally` takes a function, found `{got}`"));
                        return Ty::Num;
                    };
                    if !f.params.is_empty() {
                        self.err(e.span(), "`finally`'s callback takes no arguments");
                    }
                    return Ty::Promise(Box::new(value));
                }
            }

            if recv == Ty::Controller || recv == Ty::Signal {
                return self.tc_abort_method(&recv, &prop, c, m.span);
            }

            if let Ty::Group(t) = &recv {
                let elem = (**t).clone();
                match prop.as_str() {
                    "spawn" => {
                        // A thunk rather than a promise, so the group is what
                        // decides when the work starts. It starts it now,
                        // because calling an async function runs it to its
                        // first suspension point and that is what everything
                        // else here does.
                        let want = Ty::Fn(Box::new(crate::ty::FnTy {
                            params: vec![],
                            ret: Ty::Promise(Box::new(elem)),
                        }));
                        match c.arguments.first().and_then(|a| a.as_expression()) {
                            Some(e) => {
                                let got = self.tc_expr(e, Some(&want));
                                self.check_assign(e.span(), &got, &want);
                            }
                            None => self.err(m.span, "`spawn` needs a function to run"),
                        }
                        return Ty::Void;
                    }
                    "collect" => {
                        if !c.arguments.is_empty() {
                            self.err(m.span, "`collect` takes no arguments");
                        }
                        return Ty::Promise(Box::new(Ty::Array(Box::new(elem))));
                    }
                    _ => {
                        self.err(m.span, format!("`{recv}` has no method `{prop}`"));
                        return Ty::Num;
                    }
                }
            }

            // The same `{ value, done }` an async generator's `next()`
            // answers, because it is the same question: one more or the end.
            if let Ty::StreamReader(t) = &recv {
                if prop == "read" {
                    if !c.arguments.is_empty() {
                        self.err(
                            m.span,
                            "`read` with a view is the BYOB reader, which is not built yet",
                        );
                    }
                    let fields = vec![
                        Field { name: "value".into(), ty: (**t).clone().opt(), repr: Repr::F64 },
                        Field { name: "done".into(), ty: Ty::Bool, repr: Repr::F64 },
                    ];
                    let step = Ty::Shape(self.intern_shape(fields));
                    return Ty::Promise(Box::new(step));
                }
            }

            if let Ty::ReadableStream(t) = &recv {
                if prop == "getReader" && !c.arguments.is_empty() {
                    self.err(
                        m.span,
                        "`getReader({ mode: \"byob\" })` is the BYOB reader, which is not built yet: `read(view)` answers a view over the caller's own buffer, and that is the aliasing question `subarray` also waits on",
                    );
                    return Ty::StreamReader(t.clone());
                }
            }

            // `pipeThrough` is the one member of a stream whose answer depends
            // on its argument rather than on its receiver, so the table cannot
            // spell it: `ReadableStream<In>` through a `TransformStream<In,
            // Out>` is a `ReadableStream<Out>`, and the encoding streams are
            // transforms whose two halves differ.
            if let Ty::ReadableStream(t) = &recv {
                if prop == "pipeThrough" {
                    let elem = (**t).clone();
                    let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(m.span, "`pipeThrough` needs a transform to pipe through");
                        return Ty::ReadableStream(Box::new(elem));
                    };
                    let got = self.tc_expr(e, None);
                    let (takes, gives) = match got.inner() {
                        Ty::TransformStream(..) | Ty::TextDecoderStream | Ty::TextEncoderStream => {
                            (crate::api::in_of(&got), crate::api::out_of(&got))
                        }
                        other => {
                            self.err(
                                e.span(),
                                format!("`pipeThrough` takes a `TransformStream`, a `TextDecoderStream` or a `TextEncoderStream`; this is a {other}"),
                            );
                            return Ty::ReadableStream(Box::new(elem));
                        }
                    };
                    if takes != elem {
                        self.err(
                            e.span(),
                            format!("this transform takes a {takes} and the stream carries a {elem}"),
                        );
                    }
                    if c.arguments.len() > 1 {
                        self.err(m.span, "`pipeThrough` takes a transform and its options, and the options are not built yet");
                    }
                    return Ty::ReadableStream(Box::new(gives));
                }
            }

            // `decode(bytes, { stream: true })`. The option is read off the
            // literal at the call site, exactly as the constructor's two are,
            // so the second argument is an object here rather than the flag it
            // becomes.
            if recv == Ty::TextDecoder && prop == "decode" {
                if let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) {
                    let want = Ty::TypedArray(crate::ty::Prim::U8);
                    let got = self.tc_expr(e, Some(&want));
                    self.check(e.span(), &got, &want);
                }
                if let Some(e) = c.arguments.get(1).and_then(|a| a.as_expression()) {
                    self.check_flag_options(e, &["stream"], "decode");
                }
                if c.arguments.len() > 2 {
                    self.err(m.span, "`decode` takes bytes and its options, and nothing after them");
                }
                return Ty::Str;
            }

            if let Ty::AsyncGen(t) = &recv {
                if prop == "next" {
                    if !c.arguments.is_empty() {
                        self.err(m.span, "`next` with an argument is not supported: nothing here reads what a `yield` is sent");
                    }
                    let fields = vec![
                        Field { name: "value".into(), ty: (**t).clone().opt(), repr: Repr::F64 },
                        Field { name: "done".into(), ty: Ty::Bool, repr: Repr::F64 },
                    ];
                    let step = Ty::Shape(self.intern_shape(fields));
                    return Ty::Promise(Box::new(step));
                }
                self.err(m.span, format!("`{recv}` has no method `{prop}`"));
                return Ty::Num;
            }

            if let Ty::Gen(t) = &recv {
                if prop == "next" {
                    if !c.arguments.is_empty() {
                        self.err(m.span, "`next` with an argument is not supported: nothing here reads what a `yield` is sent");
                    }
                    let fields = vec![
                        Field { name: "value".into(), ty: (**t).clone().opt(), repr: Repr::F64 },
                        Field { name: "done".into(), ty: Ty::Bool, repr: Repr::F64 },
                    ];
                    return Ty::Shape(self.intern_shape(fields));
                }
                self.err(m.span, format!("`{recv}` has no method `{prop}`"));
                return Ty::Num;
            }

            if let Ty::Iter(t) = &recv {
                if prop == "next" {
                    // `{ done: boolean; value: T | undefined }`
                    let fields = vec![
                        Field { name: "value".into(), ty: (**t).clone().opt(), repr: Repr::F64 },
                        Field { name: "done".into(), ty: Ty::Bool, repr: Repr::F64 },
                    ];
                    return Ty::Shape(self.intern_shape(fields));
                }
                self.err(m.span, format!("`{recv}` has no method `{prop}`"));
                return Ty::Num;
            }
            // Every receiver surface is in the table now, so this is the only
            // place a method's signature comes from. A type the table does not
            // name falls through to the arms below, which is where the
            // iterator, generator, promise and group methods still are.
            if let Some(sg) = crate::api::method(&recv, &prop).map(|m| m.sig(&recv)) {
                let n = c.arguments.len();
                if n < sg.min || (!sg.variadic && n > sg.params.len()) {
                    self.err(
                        c.span,
                        format!("`{prop}` takes {}..{} argument(s), got {n}", sg.min, sg.params.len()),
                    );
                }
                for (i, arg) in c.arguments.iter().enumerate() {
                    let Some(e) = arg.as_expression() else { continue };
                    match sg.params.get(i) {
                        Some(want) => {
                            let got = self.tc_expr(e, Some(want));
                            self.check_assign(e.span(), &got, want);
                        }
                        // Past the declared parameters, which is where a
                        // variadic member's arguments live. They still have to
                        // be typed: `build.rs` reads the type of each to decide
                        // how to write it, and one nobody typed is a literal
                        // with no layout.
                        None => {
                            self.tc_expr(e, None);
                        }
                    }
                }
                return if make_opt { sg.ret.opt() } else { sg.ret };
            }

            // A field holding a function is callable through the property that
            // names it. It is not a method: there is no receiver, and the call
            // goes through the closure the field holds.
            if let Some((ft, optional)) = self.callable_field(&recv, &prop) {
                for (arg, want) in c.arguments.iter().zip(&ft.params) {
                    if let Some(e) = arg.as_expression() {
                        let got = self.tc_expr(e, Some(want));
                        self.check_assign(e.span(), &got, want);
                    }
                }
                if c.arguments.len() != ft.params.len() {
                    self.err(
                        c.span,
                        format!(
                            "`{prop}` takes {} argument(s), given {}",
                            ft.params.len(),
                            c.arguments.len()
                        ),
                    );
                }
                // A field that may not hold a function has to be called with
                // `?.()`, and then the answer may be `undefined` too.
                if optional && !c.optional {
                    self.err(c.span, format!("`{prop}` may be undefined; call it with `?.()`"));
                }
                return if optional || make_opt { ft.ret.clone().opt() } else { ft.ret.clone() };
            }

            let Ty::Class(cname) = &recv else {
                self.err(m.span, format!("`{recv}` has no method `{prop}`"));
                return Ty::Num;
            };
            let Some(sig) = self.a.classes.get(cname).and_then(|ci| ci.methods.get(&prop)).cloned()
            else {
                self.err(m.span, format!("`{cname}` has no method `{prop}`"));
                return Ty::Num;
            };
            let what = format!("`{cname}.{prop}`");
            return self.tc_sig_call(c, &sig, &what);
        }

        if let Expression::Identifier(id) = &c.callee {
            let name = id.name.as_str().to_string();
            if let Some(sym) = self.sym_of(id) {
                if let Some((module, member)) = self.a.imports.get(&sym).cloned() {
                    let Some(sg) = crate::api::callable(&module, &member) else {
                        self.err(c.span, format!("`{module}.{member}` is not callable"));
                        return Ty::Num;
                    };
                    let n = c.arguments.len();
                    if n < sg.min || (!sg.variadic && n > sg.params.len()) {
                        self.err(c.span, format!("`{member}` takes {}..{} argument(s)", sg.min, sg.params.len()));
                    }
                    for (arg, want) in c.arguments.iter().zip(&sg.params) {
                        if let Some(e) = arg.as_expression() {
                            let got = self.tc_expr(e, Some(want));
                            self.check_assign(e.span(), &got, want);
                        }
                    }
                    return sg.ret;
                }
            }
            if self.sym_of(id).is_none() && name == "taskGroup" {
                return self.tc_task_group(c);
            }
            if self.sym_of(id).is_none() && name == "Array" {
                self.err(c.span, "call `Array.from(...)` rather than `Array(...)`");
                return Ty::Num;
            }
            if self.sym_of(id).is_none() {
                if let Some(entry) = crate::api::find("", &name) {
                    if matches!(entry.lower, crate::api::Lower::Todo) {
                        self.err(
                            c.span,
                            format!("`{name}` is declared but not implemented yet"),
                        );
                        return (entry.ret)(&Ty::Void);
                    }
                }
                if let Some(sg) = crate::api::callable("", &name) {
                    let n = c.arguments.len();
                    if n < sg.min || (!sg.variadic && n > sg.params.len()) {
                        self.err(c.span, format!("`{name}` takes {}..{} argument(s)", sg.min, sg.params.len()));
                    }
                    for (arg, want) in c.arguments.iter().zip(&sg.params) {
                        if let Some(e) = arg.as_expression() {
                            // `String(x)` accepts anything printable.
                            let hint = if name == "String" { None } else { Some(want) };
                            let got = self.tc_expr(e, hint);
                            if name != "String" {
                                self.check_assign(e.span(), &got, want);
                            }
                        }
                    }
                    return sg.ret;
                }
            }
            let shadowed = self.sym_of(id).is_some_and(|s| self.a.var_ty.contains_key(&s));
            if let Some(sig) = self.fn_sig(&name).cloned().filter(|_| !shadowed) {
                let what = format!("`{name}`");
                return self.tc_sig_call(c, &sig, &what);
            }
        }
        // Anything else must evaluate to a function value.
        let callee = self.tc_expr(&c.callee, None);
        let Ty::Fn(ft) = callee.inner().clone() else {
            self.err(c.span, format!("`{callee}` is not callable"));
            return Ty::Num;
        };
        // `f?.(x)` is the callee itself being the optional link, so a nullish
        // one is the answer rather than an error, and the answer is then
        // `undefined` on that branch.
        if callee.is_opt() && !c.optional {
            self.err(c.span, "this value may be null; narrow it before calling");
        }
        let ret = self.tc_call_args(c, &ft.params, ft.ret.clone(), "this function");
        if c.optional && callee.is_opt() { ret.opt() } else { ret }
    }

    /// Checks a call against a signature. Everything past the fixed parameters
    /// goes to the rest, so `f(a, b, c)` against `f(a, ...more)` checks `b`
    /// and `c` against the element type rather than against nothing.
    fn tc_sig_call(&mut self, c: &'a CallExpression<'a>, sig: &FnSig, what: &str) -> Ty {
        let fixed = if sig.rest { sig.params.len() - 1 } else { sig.params.len() };
        let Some(flat) = self.flat_args(c) else { return sig.ret.clone() };
        let n = flat.len();
        if n < sig.min_args {
            self.err(
                c.span,
                format!("{what} expects at least {} argument(s), got {n}", sig.min_args),
            );
        } else if !sig.rest && n > sig.params.len() {
            self.err(
                c.span,
                format!(
                    "{what} expects {}..{} argument(s), got {n}",
                    sig.min_args,
                    sig.params.len()
                ),
            );
        }
        let rest_elem = match sig.params.last() {
            Some(Ty::Array(e)) if sig.rest => Some((**e).clone()),
            _ => None,
        };
        for (i, arg) in flat.iter().enumerate() {
            let want = if i < fixed { sig.params.get(i).cloned() } else { rest_elem.clone() };
            match arg {
                Flat::Expr(e) => match want {
                    Some(w) => {
                        let got = self.tc_expr(e, Some(&w));
                        self.check_assign(e.span(), &got, &w);
                    }
                    None => {
                        self.tc_expr(e, None);
                    }
                },
                Flat::Spread(span, t) => {
                    if let Some(w) = want {
                        self.check_assign(*span, t, &w);
                    }
                }
            }
        }
        // The body returns `T` and the caller gets `Promise<T>`. Doing it here
        // rather than at each kind of call site is what makes an `async`
        // method behave like an `async` function, which it did not.
        if sig.is_generator {
            return if sig.is_async {
                Ty::AsyncGen(Box::new(sig.yields.clone()))
            } else {
                Ty::Gen(Box::new(sig.yields.clone()))
            };
        }
        if sig.is_async {
            return Ty::Promise(Box::new(sig.ret.clone()));
        }
        sig.ret.clone()
    }

    /// `taskGroup<T>(async (group) => { ... })`.
    ///
    /// One type parameter and a fixed shape. The body answers with the group's
    /// results, which is what `collect` produces, so there is no second type
    /// parameter for a body that answers with something else: that would be a
    /// wrong answer waiting to happen rather than a feature, and it is a
    /// compile error naming itself instead.
    fn tc_task_group(&mut self, c: &'a CallExpression<'a>) -> Ty {
        let elem = match &c.type_arguments {
            Some(a) if !a.params.is_empty() => self.resolve(&a.params[0]),
            _ => {
                self.err(
                    c.span,
                    "`taskGroup` needs its element type written out, as `taskGroup<number>(...)`: nothing here infers it from the body",
                );
                Ty::Num
            }
        };
        let results = Ty::Array(Box::new(elem.clone()));
        let want = Ty::Fn(Box::new(crate::ty::FnTy {
            params: vec![Ty::Group(Box::new(elem))],
            ret: Ty::Promise(Box::new(results.clone())),
        }));
        match c.arguments.first().and_then(|a| a.as_expression()) {
            Some(e) => {
                let got = self.tc_expr(e, Some(&want));
                self.check_assign(e.span(), &got, &want);
            }
            None => self.err(c.span, "`taskGroup` needs a body"),
        }
        if c.arguments.len() > 1 {
            self.err(c.span, "`taskGroup` takes one argument");
        }
        Ty::Promise(Box::new(results))
    }

    /// `controller.abort(reason)` and `signal.throwIfAborted()`.
    ///
    /// `abort` takes its reason rather than defaulting one. Node's default is
    /// a `DOMException` whose message reads "This operation was aborted" and
    /// bun's reads "The operation was aborted." -- there is no default this
    /// compiler could pick that agrees with both engines, and picking a third
    /// would be a divergence from each of them rather than a feature.
    fn tc_abort_method(
        &mut self,
        recv: &Ty,
        prop: &str,
        c: &'a CallExpression<'a>,
        span: Span,
    ) -> Ty {
        match (recv, prop) {
            (Ty::Controller, "abort") => {
                let want = Ty::Class("Error".into());
                match c.arguments.first().and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let got = self.tc_expr(e, Some(&want));
                        self.check_assign(e.span(), &got, &want);
                    }
                    None => self.err(
                        span,
                        "`abort` needs a reason here: node and bun disagree about the default one, so there is no default that matches both",
                    ),
                }
                Ty::Void
            }
            (Ty::Signal, "throwIfAborted") => {
                if !c.arguments.is_empty() {
                    self.err(span, "`throwIfAborted` takes no arguments");
                }
                Ty::Void
            }
            _ => {
                self.err(span, format!("`{recv}` has no method `{prop}`"));
                Ty::Num
            }
        }
    }

    /// The arguments a call passes once a tuple spread is written out. A tuple
    /// has a length this compiler knows, so spreading one keeps the call the
    /// fixed-arity call it was; an array does not, and names itself instead of
    /// becoming a variadic ABI.
    fn flat_args(&mut self, c: &'a CallExpression<'a>) -> Option<Vec<Flat<'a>>> {
        let mut out = Vec::new();
        for arg in &c.arguments {
            match arg {
                Argument::SpreadElement(sp) => {
                    let t = self.tc_expr(&sp.argument, None);
                    match t.inner() {
                        Ty::Tuple(es) => {
                            for e in es {
                                out.push(Flat::Spread(sp.span, e.clone()));
                            }
                        }
                        other => {
                            self.err(
                                sp.span,
                                format!("a spread of `{other}` has no length this compiler knows; spread a tuple or pass the arguments"),
                            );
                            return None;
                        }
                    }
                }
                other => match other.as_expression() {
                    Some(e) => out.push(Flat::Expr(e)),
                    None => {
                        self.err(c.span, "this argument form is outside the supported subset");
                        return None;
                    }
                },
            }
        }
        Some(out)
    }

    fn tc_call_args(
        &mut self,
        c: &'a CallExpression<'a>,
        params: &[Ty],
        ret: Ty,
        what: &str,
    ) -> Ty {
        if c.arguments.len() != params.len() {
            self.err(
                c.span,
                format!("{what} expects {} argument(s), got {}", params.len(), c.arguments.len()),
            );
        }
        for (arg, want) in c.arguments.iter().zip(params) {
            if let Some(e) = arg.as_expression() {
                let got = self.tc_expr(e, Some(want));
                self.check_assign(e.span(), &got, want);
            } else {
                self.err(c.span, "spread arguments are not supported");
            }
        }
        ret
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

/// The string a literal writes for a given property, when it writes one
/// directly. This is how an object literal says which member of a union it is.
/// The Streams Standard's remaining constructors, each with what it is waiting
/// on rather than a shrug.
///
/// Declaring the whole surface is what makes a gap countable, and the two
/// queuing strategies are the case that would otherwise be silently wrong: a
/// program writing `new CountQueuingStrategy({ highWaterMark: 4 })` and being
/// told the class is unknown learns nothing about `{ highWaterMark: 4 }` being
/// the thing to write instead.
fn stream_not_built(name: &str) -> Option<&'static str> {
    Some(match name {
        "ReadableStreamBYOBReader" | "ReadableByteStreamController"
        | "ReadableStreamBYOBRequest" => {
            "the BYOB reader is not built yet: `read(view)` answers a view over the caller's own buffer, which is the aliasing question `subarray` also waits on"
        }
        "CountQueuingStrategy" => {
            "`CountQueuingStrategy` is not built yet; write the strategy out as `{ highWaterMark: n }`, which is what a chunk counting as one already means here"
        }
        "ByteLengthQueuingStrategy" => {
            "`ByteLengthQueuingStrategy` is not built yet: a chunk counts as one here, and counting its bytes instead is the `size` a strategy would carry"
        }
        "CompressionStream" | "DecompressionStream" => {
            "the compression streams are not built yet; they need a deflate implementation this runtime does not have"
        }
        _ => return None,
    })
}

fn object_literal_str(o: &ObjectExpression<'_>, name: &str) -> Option<String> {
    for prop in &o.properties {
        let ObjectPropertyKind::ObjectProperty(pr) = prop else { continue };
        if pr.computed || prop_name(&pr.key).as_deref() != Some(name) {
            continue;
        }
        if let Expression::StringLiteral(sl) = &pr.value {
            return Some(sl.value.as_str().to_string());
        }
    }
    None
}

/// `x.tag === "lit"` decomposed into the object, the property and the literal.
fn union_tag_test<'a>(
    member: &'a Expression<'a>,
    lit: &Expression<'a>,
) -> Option<(&'a Expression<'a>, String, String)> {
    let Expression::StaticMemberExpression(m) = member else { return None };
    let Expression::StringLiteral(sl) = lit else { return None };
    Some((
        &m.object,
        m.property.name.as_str().to_string(),
        sl.value.as_str().to_string(),
    ))
}
