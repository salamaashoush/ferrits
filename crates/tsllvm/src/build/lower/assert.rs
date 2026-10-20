//! `node:assert`: the comparison, emitted where the call is.
//!
//! Nothing here walks a value at run time. The two types are known at the call,
//! so `strictEqual` on two numbers is one comparison, `deepStrictEqual` on a
//! shape is that shape's fields in order, and a pair of types that cannot be
//! compared at all is a compile error naming both. `JSON.stringify` in
//! `json.rs` is the same decision and the same shape of walk.
//!
//! `util.isDeepStrictEqual` is this walk answering a boolean instead of
//! throwing. It is the same function on purpose: `crypto::is_secret` is what
//! the project has to remember about writing one list twice.

use std::sync::Arc;
use super::super::*;
use super::Cx;

/// Which assertion failed, as `runtime/assert.c` numbers them. The two lists
/// are one thing written twice, so `assert_op` in that file names each of
/// these back.
mod op {
    pub const EQUAL: i64 = 0;
    pub const NOT_EQUAL: i64 = 1;
    pub const STRICT_EQUAL: i64 = 2;
    pub const NOT_STRICT_EQUAL: i64 = 3;
    pub const DEEP_EQUAL: i64 = 4;
    pub const NOT_DEEP_EQUAL: i64 = 5;
    pub const DEEP_STRICT_EQUAL: i64 = 6;
    pub const NOT_DEEP_STRICT_EQUAL: i64 = 7;
    pub const PARTIAL_DEEP_STRICT_EQUAL: i64 = 8;
    /// Two objects that compare deep-equal and are not the same reference,
    /// which is the one `strictEqual` failure with a message of its own.
    pub const STRICT_EQUAL_OBJECT: i64 = 9;
}

/// The pattern an assertion was given.
///
/// A pattern written down is compiled where it is written and reached by
/// calling the matcher the emitter wrote; one built at run time is a value the
/// runtime parsed and matches through `ts_regexp_test`. Both are reachable, so
/// a wrapper taking a `RegExp` parameter works: `t.assert.match(s, re)` is one,
/// and refusing it would have taken `match` off the test context entirely.
enum Matcher {
    None,
    Written(u32),
    Built(Operand),
}

/// One side of a comparison: the value, what its type says it is, and how it
/// is held. The three travel together everywhere here, a walk taking two of
/// them rather than six loose arguments.
#[derive(Clone)]
struct Side {
    o: Operand,
    ty: Ty,
    repr: Repr,
}

impl Side {
    /// What the type is under any optional wrapper, which is what every arm of
    /// the walk dispatches on.
    fn kind(&self) -> Ty {
        self.ty.inner().clone()
    }
}

/// How the two values are being compared, which decides both the test and the
/// message. `partial` only differs for an object: every other type compares
/// the same way whichever of the three asked.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Loose,
    Strict,
    Partial,
}

impl<'a> Builder<'a> {
    /// One value as `util.inspect` writes it, which is what node's assertion
    /// messages are made of. The walk is `console`'s, so a value reads the
    /// same in a failure as it does in a `console.log` of it.
    pub(in crate::build) fn assert_inspect(&mut self, o: Operand, ty: &Ty, repr: Repr) -> R<Operand> {
        self.ins_one(o, ty, repr)?;
        let s = self.rt_call("ts_ins_take", vec![], Ty::Str, Repr::F64);
        Ok(self.into_temp(s, Ty::Str, Repr::F64))
    }

    /// The message argument, or `undefined` where the call left it off.
    ///
    /// Node reads a string here and an `Error` to throw instead of the
    /// assertion error; the second is refused by the table, which declares
    /// this position `string`.
    fn assert_message(&mut self, c: &'a CallExpression<'a>, at: usize) -> R<Operand> {
        let Some(e) = c.arguments.get(at).and_then(|a| a.as_expression()) else {
            return Ok(Operand::Const(Const::Undef));
        };
        let (rv, t, r) = self.expr(e)?;
        let o = self.materialise(rv, t.clone(), r);
        if t.inner() != &Ty::Str && !matches!(t.inner(), Ty::StrLit(_) | Ty::StrSet(_)) {
            return err(
                self.file,
                e.span(),
                format!("an assertion message is a string here, and this one is `{}`", self.a.show(&t)),
            );
        }
        Ok(o)
    }

    /// Whether the walk that follows lays every field on a line of its own and
    /// sorts what it can, which is how node renders the two sides of a
    /// comparison and not how it renders anything else.
    fn assert_expand(&mut self, on: bool) {
        let rv = self.rt_call(
            "ts_ins_expand",
            vec![Operand::Const(Const::Bool(on))],
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(rv));
    }

    /// The failure path of a comparison: build node's message from the two
    /// inspected values and throw it. Control does not come back.
    fn assert_fail_cmp(
        &mut self,
        which: i64,
        kinds: i64,
        actual: Operand,
        expected: Operand,
        message: Operand,
    ) {
        let call = self.rt_call(
            "ts_assert_fail_cmp",
            vec![
                Operand::Const(Const::Int(which)),
                Operand::Const(Const::Int(kinds)),
                actual,
                expected,
                message,
            ],
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(call));
        self.terminate(Term::Unreachable);
    }

    /// A whole assertion: run `cond`, and where it is false inspect both sides
    /// and throw. The inspection is on the failing edge, so a passing
    /// assertion costs the comparison and a branch.
    fn assert_guard(
        &mut self,
        cond: Operand,
        which: i64,
        sides: Option<(Side, Side)>,
        message: Operand,
    ) -> R<()> {
        let (ok, bad) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond, then: ok, else_: bad });
        self.start(bad);
        // What the message needs to know about the two values and cannot read
        // out of their renderings: whether each is something JavaScript calls
        // an object, which decides whether they go on one line, and whether
        // each is a string, whose quotes node takes back off the length it
        // measures. Both are questions about the types, so they are answered
        // here and `runtime/assert.h` numbers them.
        let kinds = sides.as_ref().map_or(0, |(l, r)| {
            let bit = |on: bool, k: i64| if on { k } else { 0 };
            bit(scalar(l.ty.inner()), 1)
                | bit(scalar(r.ty.inner()), 2)
                | bit(is_str(l.ty.inner()), 4)
                | bit(is_str(r.ty.inner()), 8)
        });
        // Node inspects the two sides of a comparison with `compact: false`
        // and `sorted: true`, which is not the layout `console.log` uses. The
        // flag goes off between the second walk and the throw, so nothing
        // downstream of a caught assertion sees it left on.
        let (a, b) = match sides {
            Some((l, r)) => {
                self.assert_expand(true);
                // `maxArrayLength: Infinity`, node's for this call: an
                // assertion on a long array is diffed whole rather than
                // stopping at a hundred and counting the rest.
                let cap = std::mem::replace(&mut self.ins_max_array, i64::MAX);
                let a = self.assert_inspect(l.o, &l.ty, l.repr)?;
                let b = self.assert_inspect(r.o, &r.ty, r.repr)?;
                self.ins_max_array = cap;
                self.assert_expand(false);
                (a, b)
            }
            None => (Operand::Const(Const::Undef), Operand::Const(Const::Undef)),
        };
        self.assert_fail_cmp(which, kinds, a, b, message);
        self.start(ok);
        Ok(())
    }

    /// Two values compared the way `===` compares them, from their types.
    ///
    /// `Object.is` rather than `===` for two numbers, which is what node's
    /// `strictEqual` uses: `NaN` is equal to itself here and `0` is not equal
    /// to `-0`. Both were measured against node rather than read off the
    /// documentation, which says `===`.
    fn strict_eq(&mut self, l: Side, r: Side, span: Span) -> R<Operand> {
        let (a, b) = (l.kind(), r.kind());
        let (lt, rt) = (l.ty.clone(), r.ty.clone());
        let (lr, rr) = (l.repr, r.repr);
        let (l, r) = (l.o, r.o);
        if lt.is_opt() || rt.is_opt()
            || matches!(a, Ty::Unknown | Ty::Sum(_)) || matches!(b, Ty::Unknown | Ty::Sum(_))
        {
            let (lv, lt, lr) = self.convert(RValue::Use(l), lt, lr, &Ty::Unknown, Repr::F64);
            let left = self.into_temp(lv, lt, lr);
            let (rv, rt, rr) = self.convert(RValue::Use(r), rt, rr, &Ty::Unknown, Repr::F64);
            let right = self.into_temp(rv, rt, rr);
            let equal = self.sum_compare_call(left, &Ty::Unknown, right, &Ty::Unknown, 2);
            return Ok(self.into_temp(equal, Ty::Bool, Repr::Int));
        }
        // Two types with no value in common. The comparison is a constant and
        // the assertion is a compile-time failure waiting to happen, which is
        // still what node answers: `strictEqual(1, "1")` throws.
        if let Some(v) = disjoint(&a, &b) {
            return Ok(Operand::Const(Const::Bool(v)));
        }
        Ok(match (&a, &b) {
            (Ty::Str | Ty::StrLit(_) | Ty::StrSet(_), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => {
                let e = self.rt_call("ts_str_eq", vec![l, r], Ty::Bool, Repr::Int);
                self.into_temp(e, Ty::Bool, Repr::Int)
            }
            (Ty::Num | Ty::NumSet(_), Ty::Num | Ty::NumSet(_)) => {
                let l = self.coerce(l, Ty::Num, lr, Repr::F64);
                let r = self.coerce(r, Ty::Num, rr, Repr::F64);
                let e = self.rt_call("ts_num_same_value", vec![l, r], Ty::Bool, Repr::Int);
                self.into_temp(e, Ty::Bool, Repr::Int)
            }
            (Ty::BigInt, Ty::BigInt) => {
                let c = self.rt_call("ts_bigint_cmp", vec![l, r], Ty::Num, Repr::Int);
                let c = self.into_temp(c, Ty::Num, Repr::Int);
                self.into_temp(
                    RValue::Binary(BinOp::Eq, c, Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                )
            }
            (Ty::Bool | Ty::BoolLit(_), Ty::Bool | Ty::BoolLit(_)) => {
                let l = self.coerce(l, Ty::Bool, lr, Repr::Int);
                let r = self.coerce(r, Ty::Bool, rr, Repr::Int);
                self.into_temp(RValue::Binary(BinOp::Eq, l, r), Ty::Bool, Repr::Int)
            }
            (Ty::Null, Ty::Null) | (Ty::Undef, Ty::Undef) => Operand::Const(Const::Bool(true)),
            // Everything else is a reference, and `===` on two of them is
            // identity. That is exactly what node answers for two objects, two
            // arrays and two class instances.
            _ if a.is_ptr() && b.is_ptr() => {
                let left = self.reference_identity(l, &lt);
                let right = self.reference_identity(r, &rt);
                self.into_temp(RValue::Binary(BinOp::Eq, left, right), Ty::Bool, Repr::Int)
            }
            _ => {
                return err(
                    self.file,
                    span,
                    format!(
                        "`{}` and `{}` cannot be compared with `===` here",
                        self.a.show(&lt),
                        self.a.show(&rt)
                    ),
                );
            }
        })
    }

    /// The same for `==`, which coerces.
    ///
    /// Only the pairs whose coercion is settled by the types are built. A
    /// `number == string` is JavaScript's own numeric coercion and is refused
    /// by name rather than approximated, because getting it wrong is a
    /// divergence in a comparison a test is asserting on.
    fn loose_eq(&mut self, l: Side, r: Side, span: Span) -> R<Operand> {
        let (a, b) = (l.kind(), r.kind());
        // `null == undefined` is true and neither is loosely equal to anything
        // else, which is the one rule `==` has that `===` does not and the one
        // a program actually writes `==` for.
        let nullish = |t: &Ty| matches!(t, Ty::Null | Ty::Undef);
        if nullish(&a) || nullish(&b) {
            if nullish(&a) && nullish(&b) {
                return Ok(Operand::Const(Const::Bool(true)));
            }
            if !l.ty.is_opt() && !r.ty.is_opt() {
                return Ok(Operand::Const(Const::Bool(false)));
            }
        }
        if same_kind(&a, &b) {
            return self.strict_eq(l, r, span);
        }
        err(
            self.file,
            span,
            format!(
                "`==` between `{}` and `{}` is JavaScript's own coercion, which is not \
                 built here: write `strictEqual` and convert one side yourself",
                self.a.show(&l.ty),
                self.a.show(&r.ty)
            ),
        )
    }

    /// Two values compared structurally, from their types.
    ///
    /// `seen` is what stops a self-referential type walking forever. The walk
    /// is emitted rather than run, so a type that contains itself has no depth
    /// at which to stop; it is refused by name instead.
    fn deep_eq(
        &mut self,
        l: Side,
        r: Side,
        mode: Mode,
        seen: &mut Vec<(Ty, Ty)>,
        span: Span,
    ) -> R<Operand> {
        if l.ty.is_opt() || r.ty.is_opt() {
            return self.deep_eq_opt(l, r, mode, seen, span);
        }
        let (a, b) = (l.kind(), r.kind());
        if let Some(v) = disjoint(&a, &b) {
            return Ok(Operand::Const(Const::Bool(v)));
        }
        let pair = (a.clone(), b.clone());
        if seen.contains(&pair) {
            return err(
                self.file,
                span,
                format!(
                    "`{}` contains itself, so a deep comparison of it has no end at \
                     compile time. Compare the parts that differ",
                    self.a.show(&l.ty)
                ),
            );
        }

        match (&a, &b) {
            (Ty::Array(ea), Ty::Array(eb)) => {
                let (ea, eb) = (ea.as_ref().clone(), eb.as_ref().clone());
                seen.push(pair);
                let out = self.deep_eq_list(&l.o, &ea, &r.o, &eb, mode, seen, span);
                seen.pop();
                out
            }
            (Ty::Tuple(ea), Ty::Tuple(eb)) => {
                let left_len = self.tuple_length(&l.o, ea);
                let right_len = self.tuple_length(&r.o, eb);
                let same_len = self.into_temp(RValue::Binary(BinOp::Eq, left_len, right_len), Ty::Bool, Repr::Int);
                let out = self.temp(Ty::Bool, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
                let present = self.fresh();
                let join = self.fresh();
                self.terminate(Term::If { cond: same_len, then: present, else_: join });
                self.start(present);
                let right_shape = self.a.tuple_shape[eb.as_slice()];
                let right_base = r.o.local().expect("a compared tuple is materialised");
                seen.push(pair);
                self.walk_tuple(&l.o, ea, |b, index, left_ty, left_load| {
                    // Equal logical lengths guarantee that positions beyond
                    // the other tuple's capacity cannot be present.
                    let Some(right_ty) = eb.get(index) else { return Ok(()) };
                    let left = b.materialise(left_load, left_ty.clone(), Repr::F64);
                    let right = b.borrow_temp(RValue::Load(Place::Field {
                        base: right_base, index: index as u32, owner: FieldOwner::Tuple(right_shape),
                    }), right_ty.clone(), Repr::F64, right_base);
                    let same = b.deep_eq(
                        Side { o: left, ty: left_ty.clone(), repr: Repr::F64 },
                        Side { o: right, ty: right_ty.clone(), repr: Repr::F64 }, mode, seen, span,
                    )?;
                    let next = b.fresh();
                    b.terminate(Term::If { cond: same, then: next, else_: join });
                    b.start(next);
                    Ok(())
                })?;
                seen.pop();
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                self.terminate(Term::Goto(join));
                self.start(join);
                Ok(Operand::Copy(Place::Local(out)))
            }
            (Ty::Shape(ia), Ty::Shape(ib)) => {
                let (ia, ib) = (*ia, *ib);
                seen.push(pair);
                let out = self.deep_eq_shape(&l.o, ia, &r.o, ib, mode, seen, span);
                seen.pop();
                out
            }
            // A value that came from outside carries its own description, so
            // this is the one pair the runtime walks. Both sides have to be
            // one: a described box and a layout have nothing in common to
            // compare field by field.
            (Ty::Unknown, Ty::Unknown) | (Ty::Sum(_), Ty::Sum(_)) => {
                let strict = i64::from(mode != Mode::Loose);
                let e = self.rt_call(
                    "ts_assert_deep_unknown",
                    vec![l.o, r.o, Operand::Const(Const::Int(strict))],
                    Ty::Bool,
                    Repr::Int,
                );
                Ok(self.into_temp(e, Ty::Bool, Repr::Int))
            }
            // Two dates are equal when their instants are, which is what node
            // compares rather than the objects.
            (Ty::Date, Ty::Date) => {
                let ta = self.rt_call("ts_date_time", vec![l.o], Ty::Num, Repr::F64);
                let ta = self.into_temp(ta, Ty::Num, Repr::F64);
                let tb = self.rt_call("ts_date_time", vec![r.o], Ty::Num, Repr::F64);
                let tb = self.into_temp(tb, Ty::Num, Repr::F64);
                let e = self.rt_call("ts_num_same_value", vec![ta, tb], Ty::Bool, Repr::Int);
                Ok(self.into_temp(e, Ty::Bool, Repr::Int))
            }
            // Two views of the same width: the length and then the bytes. One
            // call rather than an emitted loop, because there is nothing per
            // element the compiler knows that `memcmp` does not.
            (Ty::TypedArray(pa), Ty::TypedArray(pb)) if pa == pb => {
                let e = self.rt_call("ts_assert_bytes_eq", vec![l.o, r.o], Ty::Bool, Repr::Int);
                Ok(self.into_temp(e, Ty::Bool, Repr::Int))
            }
            // Two instances of one class compare field by field, which is what
            // node does once the prototypes match. Two different classes never
            // do, and `disjoint` has already answered that.
            (Ty::Class(ca), Ty::Class(cb)) if ca == cb => {
                let name = ca.clone();
                seen.push(pair);
                let out = self.deep_eq_class(&l.o, &name, &r.o, mode, seen, span);
                seen.pop();
                out
            }
            _ if same_kind(&a, &b) => self.strict_eq(l, r, span),
            _ => err(
                self.file,
                span,
                format!(
                    "a deep comparison of `{}` with `{}` is not built here",
                    self.a.show(&l.ty),
                    self.a.show(&r.ty)
                ),
            ),
        }
    }

    /// An optional on one or both sides: the absent cases first, then the walk
    /// over what is inside.
    fn deep_eq_opt(
        &mut self,
        l: Side,
        r: Side,
        mode: Mode,
        seen: &mut Vec<(Ty, Ty)>,
        span: Span,
    ) -> R<Operand> {
        let (lt, rt) = (l.ty.clone(), r.ty.clone());
        let (lr, rr) = (l.repr, r.repr);
        let (l, r) = (l.o, r.o);
        let out = self.body.new_temp(Ty::Bool, Repr::Int);
        let join = self.fresh();
        let left_missing = self.is_nullish(l.clone(), &lt);
        let right_missing = self.is_nullish(r.clone(), &rt);
        let any_missing = self.into_temp(RValue::Binary(BinOp::BitOr, left_missing.clone(), right_missing.clone()), Ty::Bool, Repr::Int);
        let missing = self.fresh();
        let present = self.fresh();
        self.terminate(Term::If { cond: any_missing, then: missing, else_: present });
        self.start(missing);
        let both_missing = self.into_temp(RValue::Binary(BinOp::BitAnd, left_missing, right_missing), Ty::Bool, Repr::Int);
        let equal = if mode == Mode::Loose { both_missing } else {
            let mut is_null = |value: &Operand, ty: &Ty| {
                if ty.nullish().is_some_and(|n| n.null) {
                    self.into_temp(RValue::Binary(BinOp::Eq, value.clone(), Operand::Const(Const::Null)), Ty::Bool, Repr::Int)
                } else { Operand::Const(Const::Bool(false)) }
            };
            let left_null = is_null(&l, &lt);
            let right_null = is_null(&r, &rt);
            let same_kind = self.into_temp(RValue::Binary(BinOp::Eq, left_null, right_null), Ty::Bool, Repr::Int);
            self.into_temp(RValue::Binary(BinOp::BitAnd, both_missing, same_kind), Ty::Bool, Repr::Int)
        };
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(equal)));
        self.terminate(Term::Goto(join));
        let li = lt.inner().clone();
        let ri = rt.inner().clone();

        self.start(present);
        // A literal nullish type has no present payload to compare.
        if matches!(lt, Ty::Null | Ty::Undef) || matches!(rt, Ty::Null | Ty::Undef) {
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok(Operand::Copy(Place::Local(out)));
        }

        let (lrv, lty, lrepr) = self.convert(RValue::Use(l), lt, lr, &li, Repr::F64);
        let lo = self.materialise(lrv, lty.clone(), lrepr);
        let (rrv, rty, rrepr) = self.convert(RValue::Use(r), rt, rr, &ri, Repr::F64);
        let ro = self.materialise(rrv, rty.clone(), rrepr);
        let inner = self.deep_eq(
            Side { o: lo, ty: lty, repr: lrepr },
            Side { o: ro, ty: rty, repr: rrepr },
            mode,
            seen,
            span,
        )?;
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(inner)));
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// Two arrays: the lengths, then every element, stopping at the first that
    /// differs.
    fn deep_eq_list(
        &mut self,
        l: &Operand,
        ea: &Ty,
        r: &Operand,
        eb: &Ty,
        mode: Mode,
        seen: &mut Vec<(Ty, Ty)>,
        span: Span,
    ) -> R<Operand> {
        let (Some(lbase), Some(rbase)) = (l.local(), r.local()) else {
            return err(self.file, span, "comparing these arrays is not supported yet in the MIR builder");
        };
        let out = self.body.new_temp(Ty::Bool, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::Bool(false))),
        ));
        let join = self.fresh();
        let la = self.into_temp(RValue::Len(l.clone()), Ty::Num, Repr::Int);
        let lb = self.into_temp(RValue::Len(r.clone()), Ty::Num, Repr::Int);
        let _ = (l, r);
        let same_len =
            self.into_temp(RValue::Binary(BinOp::Eq, la.clone(), lb), Ty::Bool, Repr::Int);
        let walk = self.fresh();
        self.terminate(Term::If { cond: same_len, then: walk, else_: join });

        self.start(walk);
        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        let (head, body_b, step, done) =
            (self.fresh(), self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::Goto(head));

        self.start(head);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), la),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: done });

        self.start(body_b);
        let (ra, rb) = (self.elem_r(ea), self.elem_r(eb));
        let load_a = RValue::Load(Place::Index {
            base: lbase,
            index: Box::new(Operand::Copy(Place::Local(idx))),
        });
        let ia = self.borrow_temp(load_a, ea.clone(), ra, lbase);
        let load_b = RValue::Load(Place::Index {
            base: rbase,
            index: Box::new(Operand::Copy(Place::Local(idx))),
        });
        let ib = self.borrow_temp(load_b, eb.clone(), rb, rbase);
        let same = self.deep_eq(
            Side { o: ia, ty: ea.clone(), repr: ra },
            Side { o: ib, ty: eb.clone(), repr: rb },
            mode,
            seen,
            span,
        )?;
        self.terminate(Term::If { cond: same, then: step, else_: join });

        self.start(step);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(idx)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));

        self.start(done);
        self.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::Bool(true))),
        ));
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// Two layouts, field by field, in the layout's own order.
    ///
    /// A strict comparison needs the same field set: node compares own keys,
    /// and a key one side has and the other has not makes them unequal
    /// whatever the shared fields hold. `partialDeepStrictEqual` is the
    /// exception and asks only about the fields the expected side names.
    fn deep_eq_shape(
        &mut self,
        l: &Operand,
        ia: u32,
        r: &Operand,
        ib: u32,
        mode: Mode,
        seen: &mut Vec<(Ty, Ty)>,
        span: Span,
    ) -> R<Operand> {
        let (Some(sa), Some(sb)) = (
            self.a.shapes.get(ia as usize).cloned(),
            self.a.shapes.get(ib as usize).cloned(),
        ) else {
            return err(self.file, span, "unknown object layout");
        };
        let mut pairs = Vec::new();
        for (j, fb) in sb.fields.iter().enumerate() {
            let Some(i) = sa.fields.iter().position(|f| f.name == fb.name) else {
                // The expected side names a field the actual side has not, so
                // no value of these two types is ever equal.
                return Ok(Operand::Const(Const::Bool(false)));
            };
            pairs.push((i as u32, j as u32, sa.fields[i].ty.clone(), fb.ty.clone()));
        }
        if mode != Mode::Partial && sa.fields.len() != sb.fields.len() {
            return Ok(Operand::Const(Const::Bool(false)));
        }
        let declared = self.deep_eq_fields(
            (l, FieldOwner::Shape(ia)),
            (r, FieldOwner::Shape(ib)),
            pairs,
            mode,
            seen,
            span,
        )?;
        if !self.may_hold_rest(ia) && !self.may_hold_rest(ib) {
            return Ok(declared);
        }
        // What either holds past its type is its own property as much as a
        // declared one is, and node compares those too.
        let (actual, expected) = (self.rest_of(l, ia)?, self.rest_of(r, ib)?);
        let (names, wanted) = (self.layout_names(ia), self.layout_names(ib));
        let how = match mode {
            Mode::Loose => 0,
            Mode::Strict => 1,
            Mode::Partial => 2,
        };
        let others = self.rt_call(
            "ts_assert_deep_rest",
            vec![actual, names, expected, wanted, Operand::Const(Const::Int(how))],
            Ty::Bool,
            Repr::Int,
        );
        let others = self.into_temp(others, Ty::Bool, Repr::Int);
        Ok(self.into_temp(RValue::Binary(BinOp::BitAnd, declared, others), Ty::Bool, Repr::Int))
    }

    /// Two instances of one class, field by field.
    fn deep_eq_class(
        &mut self,
        l: &Operand,
        name: &str,
        r: &Operand,
        mode: Mode,
        seen: &mut Vec<(Ty, Ty)>,
        span: Span,
    ) -> R<Operand> {
        let Some(ci) = self.a.classes.get(name).cloned() else {
            return err(self.file, span, format!("unknown class `{name}`"));
        };
        let pairs: Vec<(u32, u32, Ty, Ty)> = ci
            .fields
            .iter()
            .enumerate()
            .map(|(i, f)| (i as u32, i as u32, f.ty.clone(), f.ty.clone()))
            .collect();
        let owner = FieldOwner::Class(name.to_string());
        self.deep_eq_fields((l, owner.clone()), (r, owner), pairs, mode, seen, span)
    }

    /// The shared tail of every field-by-field comparison: load each pair and
    /// stop at the first that differs.
    fn deep_eq_fields(
        &mut self,
        l: (&Operand, FieldOwner),
        r: (&Operand, FieldOwner),
        pairs: Vec<(u32, u32, Ty, Ty)>,
        mode: Mode,
        seen: &mut Vec<(Ty, Ty)>,
        span: Span,
    ) -> R<Operand> {
        let ((l, lo), (r, ro)) = (l, r);
        let (Some(lbase), Some(rbase)) = (l.local(), r.local()) else {
            return err(self.file, span, "comparing these objects is not supported yet in the MIR builder");
        };
        if pairs.is_empty() {
            return Ok(Operand::Const(Const::Bool(true)));
        }
        let out = self.body.new_temp(Ty::Bool, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::Bool(false))),
        ));
        let join = self.fresh();
        let mut next = self.fresh();
        for (i, j, ta, tb) in pairs {
            let ra = self.a.elem_repr(&ta);
            let rb = self.a.elem_repr(&tb);
            let va = self.borrow_temp(
                RValue::Load(Place::Field { base: lbase, index: i, owner: lo.clone() }),
                ta.clone(),
                ra,
                lbase,
            );
            let vb = self.borrow_temp(
                RValue::Load(Place::Field { base: rbase, index: j, owner: ro.clone() }),
                tb.clone(),
                rb,
                rbase,
            );
            let same = self.deep_eq(
                Side { o: va, ty: ta, repr: ra },
                Side { o: vb, ty: tb, repr: rb },
                mode,
                seen,
                span,
            )?;
            self.terminate(Term::If { cond: same, then: next, else_: join });
            self.start(next);
            next = self.fresh();
        }
        self.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::Bool(true))),
        ));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// What `throws` was given after the function: node overloads the position
    /// between an error matcher and the message, so which was written is read
    /// here rather than declared in the table.
    ///
    /// A pattern written down is built; a class, a validation object and a
    /// predicate are each refused by name. Node compares a validation object
    /// field by field against the error, which needs the error as a value of a
    /// type this has not got.
    fn assert_matcher(&mut self, c: &'a CallExpression<'a>) -> R<(Matcher, Operand)> {
        let Some(e) = c.arguments.get(1).and_then(|a| a.as_expression()) else {
            return Ok((Matcher::None, Operand::Const(Const::Undef)));
        };
        if let Some(i) = self.regex_at(e) {
            return Ok((Matcher::Written(i), self.assert_message(c, 2)?));
        }
        let t = self.node_ty(e.node_id());
        if t.inner() == &Ty::RegExp {
            let (rv, rt, rr) = self.expr(e)?;
            let rx = self.materialise(rv, rt, rr);
            return Ok((Matcher::Built(rx), self.assert_message(c, 2)?));
        }
        if matches!(t.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
            // The two-argument form whose second argument is the message.
            return Ok((Matcher::None, self.assert_message(c, 1)?));
        }
        err(
            self.file,
            e.span(),
            format!(
                "the second argument of `throws` is a pattern written down or a message \
                 here, and this is a `{}`. A class, a validation object and a predicate \
                 each need the error as a value",
                self.a.show(&t)
            ),
        )
    }

    /// The two slots a handler puts what it caught into, seeded with nothing.
    ///
    /// The path where the body did not throw reaches the release pass with
    /// these live, so they have to hold something a drop can take: `undefined`
    /// is the null pointer and `ts_str_drop` of one is a no-op.
    fn assert_exc_slots(&mut self) -> (LocalId, LocalId) {
        let msg = self.body.new_temp(Ty::Str, Repr::F64);
        let text = self.body.new_temp(Ty::Str, Repr::F64);
        for l in [msg, text] {
            self.emit(StmtKind::Assign(
                Place::Local(l),
                RValue::Use(Operand::Const(Const::Undef)),
            ));
        }
        (msg, text)
    }

    /// The pattern a caught error has to match, where `throws` was given one.
    ///
    /// Node matches it against `String(err)` rather than the message, and
    /// reports the mismatch with the message `assert.match` uses, so this
    /// reaches the same helper `match` does.
    fn assert_pattern_check(
        &mut self,
        pattern: Matcher,
        text: LocalId,
        message: Operand,
        c: &'a CallExpression<'a>,
    ) -> R<()> {
        if matches!(pattern, Matcher::None) {
            return Ok(());
        }
        let subject = Operand::Copy(Place::Local(text));
        let hit = self.match_test(&pattern, subject.clone());
        let (ok, bad) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: hit, then: ok, else_: bad });
        self.start(bad);
        let shown = self.match_source(&pattern, c);
        let input = self.assert_inspect(subject, &Ty::Str, Repr::F64)?;
        let call = self.rt_call(
            "ts_assert_fail_match",
            vec![Operand::Const(Const::Int(0)), input, shown, message],
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(call));
        self.terminate(Term::Unreachable);
        self.start(ok);
        Ok(())
    }

    /// The same, for a call whose pattern is the argument being lowered
    /// rather than the optional matcher after a function.
    fn match_source_at(&mut self, m: &Matcher, e: &'a Expression<'a>) -> Operand {
        match m {
            Matcher::Built(rx) => {
                let s = self.rt_call(
                    "ts_regexp_to_str",
                    vec![rx.clone()],
                    Ty::Str,
                    Repr::F64,
                );
                self.into_temp(s, Ty::Str, Repr::F64)
            }
            _ => {
                let written = source_text(self, e.span());
                let i = self.intern(&written);
                Operand::Const(Const::Str(i))
            }
        }
    }

    /// Whether the pattern matches, whichever kind it is.
    fn match_test(&mut self, m: &Matcher, subject: Operand) -> Operand {
        match m {
            Matcher::Written(i) => self.into_temp(
                RValue::Call {
                    func: Callee::Static(format!("ts.re.{i}.test")),
                    args: vec![subject],
                },
                Ty::Bool,
                Repr::Int,
            ),
            Matcher::Built(rx) => {
                let e = self.rt_call(
                    "ts_regexp_test",
                    vec![rx.clone(), subject],
                    Ty::Bool,
                    Repr::Int,
                );
                self.into_temp(e, Ty::Bool, Repr::Int)
            }
            Matcher::None => Operand::Const(Const::Bool(true)),
        }
    }

    /// How the pattern is written in the message: the source text where it was
    /// written down, and `/source/flags` rebuilt from the object where it was
    /// not.
    fn match_source(&mut self, m: &Matcher, c: &'a CallExpression<'a>) -> Operand {
        match m {
            Matcher::Built(rx) => {
                let s = self.rt_call(
                    "ts_regexp_to_str",
                    vec![rx.clone()],
                    Ty::Str,
                    Repr::F64,
                );
                self.into_temp(s, Ty::Str, Repr::F64)
            }
            _ => {
                let written = c
                    .arguments
                    .get(1)
                    .and_then(|a| a.as_expression())
                    .map(|e| source_text(self, e.span()))
                    .unwrap_or_default();
                let i = self.intern(&written);
                Operand::Const(Const::Str(i))
            }
        }
    }

    /// The two arguments of a comparison, evaluated in order.
    fn assert_pair(&mut self, c: &'a CallExpression<'a>, span: Span) -> R<(Side, Side)> {
        let (Some(ea), Some(eb)) = (
            c.arguments.first().and_then(|a| a.as_expression()),
            c.arguments.get(1).and_then(|a| a.as_expression()),
        ) else {
            return err(self.file, span, "this assertion takes an actual and an expected value");
        };
        let (arv, at, ar) = self.expr(ea)?;
        let ao = self.materialise(arv, at.clone(), ar);
        let (brv, bt, br) = self.expr(eb)?;
        let bo = self.materialise(brv, bt.clone(), br);
        Ok((Side { o: ao, ty: at, repr: ar }, Side { o: bo, ty: bt, repr: br }))
    }
}

/// Whether a value of this type is a primitive, which is what decides the
/// layout node gives a failed comparison of two of them.
/// Whether a value of this type is a string, which is the question node asks
/// to take the quotes back off the length it measures the short form against.
fn is_str(t: &Ty) -> bool {
    matches!(t, Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
}

fn scalar(t: &Ty) -> bool {
    matches!(
        t,
        Ty::Num
            | Ty::NumSet(_)
            | Ty::Str
            | Ty::StrLit(_)
            | Ty::StrSet(_)
            | Ty::Bool
            | Ty::BoolLit(_)
            | Ty::BigInt
            | Ty::Null
            | Ty::Undef
    )
}

/// Whether two types can share a value at all.
///
/// `Some(false)` where nothing of one type is ever equal to anything of the
/// other, which makes the comparison a constant: `strictEqual(1, "1")` is a
/// failure the compiler can see. `None` where the answer depends on the values.
fn disjoint(a: &Ty, b: &Ty) -> Option<bool> {
    if a == b && !matches!(a, Ty::Unknown | Ty::Sum(_)) {
        return None;
    }
    if same_kind(a, b) {
        return None;
    }
    // Either side describing itself at run time can hold anything.
    if matches!(a, Ty::Unknown | Ty::Sum(_) | Ty::Never) || matches!(b, Ty::Unknown | Ty::Sum(_) | Ty::Never) {
        return None;
    }
    Some(false)
}

/// Whether two types are the same kind of thing, which is what decides whether
/// a comparison between them has an answer that is not a constant.
fn same_kind(a: &Ty, b: &Ty) -> bool {
    match (crate::ty::value_kind(a), crate::ty::value_kind(b)) {
        (Some(x), Some(y)) => {
            x == y
                && match (a, b) {
                    (Ty::Class(x), Ty::Class(y)) => x == y,
                    (Ty::TypedArray(x), Ty::TypedArray(y)) => x == y,
                    _ => true,
                }
        }
        _ => false,
    }
}

/// `assert.ok(value)` and `assert(value)`.
///
/// Node's message quotes the source of the call, which it recovers by reading
/// its own stack and the file back off disk. Here it is the text between the
/// call's own span, known while the call is being compiled.
pub fn truthy<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`assert.ok` takes a value");
    };
    let (rv, t, r) = b.expr(e)?;
    let o = b.materialise(rv, t.clone(), r);
    let cond = b.truthy(o, &t);
    let message = b.assert_message(cx.call, 1)?;
    let written = source_text(b, cx.span);
    let quoted = b.intern(&format!(
        "The expression evaluated to a falsy value:\n\n  {written}\n"
    ));
    let (ok, bad) = (b.fresh(), b.fresh());
    b.terminate(Term::If { cond, then: ok, else_: bad });
    b.start(bad);
    let call = b.rt_call(
        "ts_assert_fail",
        vec![message, Operand::Const(Const::Str(quoted))],
        Ty::Void,
        Repr::Int,
    );
    b.emit(StmtKind::Eval(call));
    b.terminate(Term::Unreachable);
    b.start(ok);
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// `assert.fail([message])`, which throws whatever it is given.
pub fn fail<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let message = b.assert_message(cx.call, 0)?;
    let default = b.intern("Failed");
    let call = b.rt_call(
        "ts_assert_fail",
        vec![message, Operand::Const(Const::Str(default))],
        Ty::Void,
        Repr::Int,
    );
    b.emit(StmtKind::Eval(call));
    b.terminate(Term::Unreachable);
    let after = b.fresh();
    b.start(after);
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Never, Repr::Int))
}

/// `assert.ifError(value)`: throws where the value is anything but `null` or
/// `undefined`, which is what a node callback's first argument is.
pub fn if_error<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`assert.ifError` takes a value");
    };
    let (rv, t, r) = b.expr(e)?;
    let o = b.materialise(rv, t.clone(), r);
    // Nothing at all: the type says so and the call is a no-op.
    if matches!(t.inner(), Ty::Null | Ty::Undef) && !t.is_opt() {
        return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
    }
    let gone = if t.is_opt() || matches!(t.inner(), Ty::Null | Ty::Undef) {
        let is_undef = b.into_temp(
            RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Undef)),
            Ty::Bool,
            Repr::Int,
        );
        let is_null = b.into_temp(
            RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Null)),
            Ty::Bool,
            Repr::Int,
        );
        b.into_temp(RValue::Binary(BinOp::BitOr, is_undef, is_null), Ty::Bool, Repr::Int)
    } else {
        Operand::Const(Const::Bool(false))
    };
    let (ok, bad) = (b.fresh(), b.fresh());
    b.terminate(Term::If { cond: gone, then: ok, else_: bad });
    b.start(bad);
    let shown = b.assert_inspect(o, &t, r)?;
    let call = b.rt_call("ts_assert_if_error", vec![shown], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    b.terminate(Term::Unreachable);
    b.start(ok);
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

pub fn same_value_call<'a>(
    b: &mut Builder<'a>, values: &[(Operand, Ty, Repr)], span: Span,
) -> R<(RValue, Ty, Repr)> {
    let side = |index: usize| {
        let (o, ty, repr) = &values[index];
        Side { o: o.clone(), ty: ty.clone(), repr: *repr }
    };
    let result = b.strict_eq(side(0), side(1), span)?;
    Ok((RValue::Use(result), Ty::Bool, Repr::Int))
}

pub fn same_value<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let mut values = Vec::with_capacity(2);
    for (index, argument) in cx.call.arguments.iter().enumerate() {
        let Some(expression) = argument.as_expression() else {
            return err(b.file, cx.span, "Object.is with spread arguments is not supported yet");
        };
        let (rv, ty, repr) = if b.node_ty(expression.node_id()).is_num() {
            b.expr_as(expression, &Ty::Num, Repr::F64)?
        } else {
            b.expr(expression)?
        };
        let value = b.materialise(rv, ty.clone(), repr);
        if index < 2 { values.push((value, ty, repr)); }
    }
    while values.len() < 2 {
        values.push((Operand::Const(Const::Undef), Ty::Undef, Repr::F64));
    }
    same_value_call(b, &values, cx.span)
}

/// `equal`, `notEqual`, `strictEqual` and `notStrictEqual`.
pub fn compare<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let name = cx.name();
    let strict = cx.member.surface == "assert.strict" || name.contains("strict") || name.contains("Strict");
    let negated = name.starts_with("not");
    let (l, r) = b.assert_pair(cx.call, cx.span)?;
    let message = b.assert_message(cx.call, 2)?;
    let same = if strict {
        b.strict_eq(l.clone(), r.clone(), cx.span)?
    } else {
        b.loose_eq(l.clone(), r.clone(), cx.span)?
    };
    let cond = if negated {
        b.into_temp(RValue::Unary(UnOp::Not, same), Ty::Bool, Repr::Int)
    } else {
        same
    };
    let which = match (strict, negated) {
        (true, false) => op::STRICT_EQUAL,
        (true, true) => op::NOT_STRICT_EQUAL,
        (false, false) => op::EQUAL,
        (false, true) => op::NOT_EQUAL,
    };
    // Two objects that are not the same reference but hold the same thing get
    // node's own message for it, which says what the ordinary one cannot: the
    // structures match and the references do not.
    let which = if which == op::STRICT_EQUAL && l.ty.inner().is_ptr() && r.ty.inner().is_ptr() {
        op::STRICT_EQUAL_OBJECT
    } else {
        which
    };
    b.assert_guard(cond, which, Some((l, r)), message)?;
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// The five deep comparisons, which are one walk with a mode and a sense.
pub fn deep<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let name = cx.name();
    let strict = cx.member.surface == "assert.strict" || name.contains("Strict");
    let negated = name.starts_with("not");
    let mode = match (name, strict) {
        ("partialDeepStrictEqual", _) => Mode::Partial,
        (_, true) => Mode::Strict,
        (_, false) => Mode::Loose,
    };
    let (l, r) = b.assert_pair(cx.call, cx.span)?;
    let message = b.assert_message(cx.call, 2)?;
    let mut seen = Vec::new();
    let same = b.deep_eq(l.clone(), r.clone(), mode, &mut seen, cx.span)?;
    let cond = if negated {
        b.into_temp(RValue::Unary(UnOp::Not, same), Ty::Bool, Repr::Int)
    } else {
        same
    };
    let which = match (mode, negated) {
        (Mode::Partial, _) => op::PARTIAL_DEEP_STRICT_EQUAL,
        (Mode::Strict, false) => op::DEEP_STRICT_EQUAL,
        (Mode::Strict, true) => op::NOT_DEEP_STRICT_EQUAL,
        (Mode::Loose, false) => op::DEEP_EQUAL,
        (Mode::Loose, true) => op::NOT_DEEP_EQUAL,
    };
    b.assert_guard(cond, which, Some((l, r)), message)?;
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// `util.isDeepStrictEqual(a, b)`: the same walk, answering rather than
/// throwing. Declared in `src/api/util.rs` and lowered here so the two cannot
/// disagree about what counts as equal.
pub fn is_deep_strict_equal<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (l, r) = b.assert_pair(cx.call, cx.span)?;
    let mut seen = Vec::new();
    let same = b.deep_eq(l, r, Mode::Strict, &mut seen, cx.span)?;
    Ok((RValue::Use(same), Ty::Bool, Repr::Int))
}

/// `match` and `doesNotMatch`.
///
/// The pattern has to be one written down: a matcher is emitted for each of
/// those, and one built from a string at run time has no function to call.
pub fn matches<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let negated = cx.name() == "doesNotMatch";
    let (Some(es), Some(ere)) = (
        cx.call.arguments.first().and_then(|a| a.as_expression()),
        cx.call.arguments.get(1).and_then(|a| a.as_expression()),
    ) else {
        return err(b.file, cx.span, "`assert.match` takes a string and a regular expression");
    };
    let (srv, st, sr) = b.expr(es)?;
    let s = b.materialise(srv, st.clone(), sr);
    let pattern = if let Some(i) = b.regex_at(ere) {
        Matcher::Written(i)
    } else if b.node_ty(ere.node_id()).inner() == &Ty::RegExp {
        let (rv, rt, rr) = b.expr(ere)?;
        Matcher::Built(b.materialise(rv, rt, rr))
    } else {
        return err(
            b.file,
            ere.span(),
            format!(
                "`assert.{}` takes a regular expression; this is a `{}`",
                cx.name(),
                b.a.show(&b.node_ty(ere.node_id()))
            ),
        );
    };
    let hit = b.match_test(&pattern, s.clone());
    let cond = if negated {
        b.into_temp(RValue::Unary(UnOp::Not, hit), Ty::Bool, Repr::Int)
    } else {
        hit
    };
    let message = b.assert_message(cx.call, 2)?;
    let (ok, bad) = (b.fresh(), b.fresh());
    b.terminate(Term::If { cond, then: ok, else_: bad });
    b.start(bad);
    let shown = b.match_source_at(&pattern, ere);
    let input = b.assert_inspect(s, &st, sr)?;
    let call = b.rt_call(
        "ts_assert_fail_match",
        vec![
            Operand::Const(Const::Int(i64::from(negated))),
            input,
            shown,
            message,
        ],
        Ty::Void,
        Repr::Int,
    );
    b.emit(StmtKind::Eval(call));
    b.terminate(Term::Unreachable);
    b.start(ok);
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// `throws` and `doesNotThrow`: run the function and see.
pub fn throws<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let wanted = cx.name() == "throws";
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`assert.throws` takes a function to run");
    };
    let (rv, t, r) = b.expr(e)?;
    let f = b.materialise(rv, t.clone(), r);
    if !matches!(t.inner(), Ty::Fn(_)) {
        return err(
            b.file,
            e.span(),
            format!("`assert.{}` takes a function; this is a `{}`", cx.name(), b.a.show(&t)),
        );
    }
    let (pattern, message) = b.assert_matcher(cx.call)?;
    let caught = b.body.new_temp(Ty::Bool, Repr::Int);
    b.emit(StmtKind::Assign(
        Place::Local(caught),
        RValue::Use(Operand::Const(Const::Bool(false))),
    ));
    // Seeded, because the path where nothing threw reaches the release pass
    // with these still live: `undefined` is the null pointer and a drop of one
    // is a no-op.
    let (caught_msg, caught_text) = b.assert_exc_slots();

    // A pad of our own around the call, which is what a `try` around it would
    // have built. `catches` has to be set before the call is emitted: the
    // unwinder decides per frame in its first pass whether to stop here at
    // all, and a pad that says only `cleanup` is passed straight over.
    let (catch_b, join) = (b.fresh(), b.fresh());
    b.body.blocks[catch_b as usize].catches = true;
    b.unwind.push(catch_b);
    let call = b.closure_call(Callee::Closure(f), vec![], 0, Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    b.unwind.pop();
    b.terminate(Term::Goto(join));

    b.start(catch_b);
    b.emit(StmtKind::Assign(
        Place::Local(caught),
        RValue::Use(Operand::Const(Const::Bool(true))),
    ));
    // Both forms node's two messages are made of, taken before the exception
    // is let go of. `doesNotThrow` prints the `message` and a pattern given to
    // `throws` is matched against `String(err)`, which is the name and the
    // message together.
    let msg = b.rt_call("ts_assert_exc_message", vec![], Ty::Str, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(caught_msg), msg));
    let text = b.rt_call("ts_assert_exc_text", vec![], Ty::Str, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(caught_text), text));
    // Nothing here binds the value to a local, so the release pass has nothing
    // to drop and the reference `ts_throw` handed over would never come back
    // down. `ts_discard_exc` is what gives it back.
    let done = b.rt_call("ts_discard_exc", vec![], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(done));
    b.terminate(Term::Goto(join));

    b.start(join);
    let threw = Operand::Copy(Place::Local(caught));
    if wanted {
        // Nothing thrown at all: node's "Missing expected exception."
        let (ran, missing) = (b.fresh(), b.fresh());
        b.terminate(Term::If { cond: threw, then: ran, else_: missing });
        b.start(missing);
        let call = b.rt_call(
            "ts_assert_throws",
            vec![
                Operand::Const(Const::Int(0)),
                Operand::Const(Const::Undef),
                message.clone(),
            ],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
        b.terminate(Term::Unreachable);
        b.start(ran);
        // A pattern `String(err)` has to match, where one was written. The
        // failure is node's own `match` message rather than one of its own.
        b.assert_pattern_check(pattern, caught_text, message, cx.call)?;
    } else {
        let (ok, bad) = (b.fresh(), b.fresh());
        b.terminate(Term::If { cond: threw, then: bad, else_: ok });
        b.start(bad);
        let call = b.rt_call(
            "ts_assert_throws",
            vec![
                Operand::Const(Const::Int(1)),
                Operand::Copy(Place::Local(caught_msg)),
                message,
            ],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
        b.terminate(Term::Unreachable);
        b.start(ok);
    }
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// `rejects` and `doesNotReject`: the same two over a promise.
///
/// The `await` is emitted into the caller, so the caller has to be a
/// coroutine. Node's answers a promise a synchronous caller could hold on to;
/// building that would mean a task of our own around a value this already has,
/// and the refusal names the construct rather than running the body somewhere
/// the ordering would differ.
pub fn rejects<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let wanted = cx.name() == "rejects";
    if !b.body.is_async {
        return err(
            b.file,
            cx.span,
            format!(
                "`assert.{}` has to be awaited inside an `async` function here",
                cx.name()
            ),
        );
    }
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`assert.{}` takes a promise", cx.name()));
    };
    let (rv, t, r) = b.expr(e)?;
    let subject = b.materialise(rv, t.clone(), r);
    // A function is called first, which is node's other form.
    let (p, pt) = match t.inner() {
        Ty::Fn(f) => {
            let out = f.ret.clone();
            let rv = b.closure_call(Callee::Closure(subject), vec![], 0, out.clone(), Repr::F64);
            let o = b.materialise(rv, out.clone(), Repr::F64);
            (o, out)
        }
        _ => (subject, t.inner().clone()),
    };
    let Ty::Promise(inner) = pt.inner().clone() else {
        return err(
            b.file,
            e.span(),
            format!(
                "`assert.{}` takes a promise or a function answering one; this is a `{}`",
                cx.name(),
                b.a.show(&pt)
            ),
        );
    };
    let (pattern, message) = b.assert_matcher(cx.call)?;
    let caught = b.body.new_temp(Ty::Bool, Repr::Int);
    b.emit(StmtKind::Assign(
        Place::Local(caught),
        RValue::Use(Operand::Const(Const::Bool(false))),
    ));
    let (caught_msg, caught_text) = b.assert_exc_slots();
    let (catch_b, join) = (b.fresh(), b.fresh());
    b.body.blocks[catch_b as usize].catches = true;
    b.unwind.push(catch_b);
    b.await_one(p, &inner, Repr::F64, cx.span)?;
    b.unwind.pop();
    b.terminate(Term::Goto(join));

    b.start(catch_b);
    b.emit(StmtKind::Assign(
        Place::Local(caught),
        RValue::Use(Operand::Const(Const::Bool(true))),
    ));
    let msg = b.rt_call("ts_assert_exc_message", vec![], Ty::Str, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(caught_msg), msg));
    let text = b.rt_call("ts_assert_exc_text", vec![], Ty::Str, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(caught_text), text));
    let done = b.rt_call("ts_discard_exc", vec![], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(done));
    b.terminate(Term::Goto(join));

    b.start(join);
    let threw = Operand::Copy(Place::Local(caught));
    if wanted {
        let (ran, missing) = (b.fresh(), b.fresh());
        b.terminate(Term::If { cond: threw, then: ran, else_: missing });
        b.start(missing);
        let call = b.rt_call(
            "ts_assert_throws",
            vec![
                Operand::Const(Const::Int(3)),
                Operand::Const(Const::Undef),
                message.clone(),
            ],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
        b.terminate(Term::Unreachable);
        b.start(ran);
        b.assert_pattern_check(pattern, caught_text, message, cx.call)?;
    } else {
        let (ok, bad) = (b.fresh(), b.fresh());
        b.terminate(Term::If { cond: threw, then: bad, else_: ok });
        b.start(bad);
        let call = b.rt_call(
            "ts_assert_throws",
            vec![
                Operand::Const(Const::Int(4)),
                Operand::Copy(Place::Local(caught_msg)),
                message,
            ],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
        b.terminate(Term::Unreachable);
        b.start(ok);
    }
    // What node answers, which a caller may `await` again without seeing a
    // different order: the assertion has already finished by this point.
    let rv = b.resolved_promise(
        Operand::Const(Const::Undef),
        Ty::Undef,
        Repr::F64,
        Ty::Promise(Arc::new(Ty::Void)),
        Repr::F64,
    );
    Ok((rv, Ty::Promise(Arc::new(Ty::Void)), Repr::F64))
}

/// The text a span covers, on one line. Node's `ok` message quotes the source
/// of the call, which it recovers by reading its own stack and the file back
/// off disk; here it is in front of the compiler already.
fn source_text(b: &Builder<'_>, span: Span) -> String {
    let src = b.graph.unit(b.file).source;
    let (s, e) = (span.start as usize, span.end as usize);
    if e <= src.len() && s <= e {
        src[s..e].split('\n').map(str::trim).collect::<Vec<_>>().join(" ")
    } else {
        String::new()
    }
}
