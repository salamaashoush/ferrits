//! The `Math` members that are not one intrinsic.

use super::super::*;
use super::Cx;

impl<'a> Builder<'a> {
    /// The members whose lowering is not a call: an ordering, a fold, or
    /// arithmetic that would be wrong as one.
    pub(in crate::build) fn math_custom(
        &mut self,
        c: &'a CallExpression<'a>,
        prop: &str,
        args: Vec<Operand>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let f64c = |v: f64| Operand::Const(Const::F64(v.to_bits()));
        match prop {
            // `llvm.minimum` and `llvm.maximum` are IEEE 754-2019's, which is
            // what JavaScript asks for: a NaN operand wins, and -0 is below
            // +0. `minnum` and `maxnum`, which were here, do neither, so
            // `Math.min(0, -0)` answered +0 where node answers -0.
            "min" | "max" => {
                let intr = if prop == "min" { "minimum" } else { "maximum" };
                let empty = if prop == "min" { f64::INFINITY } else { f64::NEG_INFINITY };
                let mut it = args.into_iter();
                let Some(first) = it.next() else {
                    return Ok(self.convert(
                        RValue::Use(f64c(empty)),
                        Ty::Num,
                        Repr::F64,
                        &ty,
                        repr,
                    ));
                };
                let mut acc = first;
                for next in it {
                    acc = self.into_temp(
                        RValue::Call {
                            func: Callee::Intrinsic(format!("llvm.{intr}.f64"), "double"),
                            args: vec![acc, next],
                        },
                        Ty::Num,
                        Repr::F64,
                    );
                }
                Ok(self.convert(RValue::Use(acc), Ty::Num, Repr::F64, &ty, repr))
            }
            // node does not call anything for a squaring: `Math.pow(x, 2)` is
            // lowered to `x * x`, and for a value like 24.000000000000004 that
            // is a different answer from this machine's `pow`. Every other
            // exponent agreed with node over three hundred values, so the
            // intrinsic stands for them.
            "pow" => {
                if args.len() != 2 {
                    return err(self.file, c.span, "`Math.pow` takes two arguments");
                }
                let squares = matches!(
                    c.arguments.get(1).and_then(|a| a.as_expression()),
                    Some(Expression::NumericLiteral(n)) if n.value == 2.0
                );
                let call = if squares {
                    RValue::Binary(BinOp::Mul, args[0].clone(), args[0].clone())
                } else {
                    RValue::Call {
                        func: Callee::Intrinsic("llvm.pow.f64".into(), "double"),
                        args,
                    }
                };
                Ok(self.convert(call, Ty::Num, Repr::F64, &ty, repr))
            }
            // The arity decides the answer and not only the work: V8 has one
            // reduction for up to three arguments and a compensated sum for
            // more, and the two do not agree to the last bit.
            "hypot" => {
                let rv = match args.len() {
                    0 => RValue::Use(f64c(0.0)),
                    1 => RValue::Call {
                        func: Callee::Intrinsic("llvm.fabs.f64".into(), "double"),
                        args,
                    },
                    2 => self.rt_call("ts_math_hypot2", args, Ty::Num, Repr::F64),
                    3 => self.rt_call("ts_math_hypot3", args, Ty::Num, Repr::F64),
                    _ => {
                        let arr = self.into_temp(
                            RValue::Array {
                                elem: Ty::Num,
                                elem_repr: Repr::F64,
                                items: args,
                            },
                            Ty::Array(Box::new(Ty::Num)),
                            Repr::F64,
                        );
                        self.rt_call("ts_math_hypot", vec![arr], Ty::Num, Repr::F64)
                    }
                };
                Ok(self.convert(rv, Ty::Num, Repr::F64, &ty, repr))
            }
            // NaN and both zeros answer themselves, so the sign of the result
            // is the sign of the argument and only the magnitude changes.
            "sign" => {
                if args.len() != 1 {
                    return err(self.file, c.span, "`Math.sign` takes one argument");
                }
                let x = args[0].clone();
                let one = self.into_temp(
                    RValue::Call {
                        func: Callee::Intrinsic("llvm.copysign.f64".into(), "double"),
                        args: vec![f64c(1.0), x.clone()],
                    },
                    Ty::Num,
                    Repr::F64,
                );
                // `x != x` is NaN and `x == 0` is either zero; both keep `x`.
                let is_nan = self.into_temp(
                    RValue::Binary(BinOp::Ne, x.clone(), x.clone()),
                    Ty::Bool,
                    Repr::Int,
                );
                let is_zero = self.into_temp(
                    RValue::Binary(BinOp::Eq, x.clone(), f64c(0.0)),
                    Ty::Bool,
                    Repr::Int,
                );
                let keep = self.into_temp(
                    RValue::Binary(BinOp::BitOr, is_nan, is_zero),
                    Ty::Bool,
                    Repr::Int,
                );
                let out = self.temp(Ty::Num, Repr::F64);
                let (as_is, scaled, join) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::If { cond: keep, then: as_is, else_: scaled });
                self.start(as_is);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(x)));
                self.terminate(Term::Goto(join));
                self.start(scaled);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(one)));
                self.terminate(Term::Goto(join));
                self.start(join);
                Ok(self.convert(
                    RValue::Use(Operand::Copy(Place::Local(out))),
                    Ty::Num,
                    Repr::F64,
                    &ty,
                    repr,
                ))
            }
            // A 32-bit multiply, which is a truncate, a multiply and a sign
            // extension rather than anything floating point.
            "imul" => {
                if args.len() != 2 {
                    return err(self.file, c.span, "`Math.imul` takes two arguments");
                }
                let a = self.coerce(args[0].clone(), Ty::Num, Repr::F64, Repr::Int);
                let b = self.coerce(args[1].clone(), Ty::Num, Repr::F64, Repr::Int);
                let prod = self.into_temp(RValue::Binary(BinOp::Mul, a, b), Ty::Num, Repr::Int);
                let wrapped =
                    self.into_temp(RValue::Unary(UnOp::Trunc32, prod), Ty::Num, Repr::Int);
                Ok(self.convert(RValue::Use(wrapped), Ty::Num, Repr::Int, &ty, repr))
            }
            "random" => {
                let rv = self.rt_call("ts_math_random", vec![], Ty::Num, Repr::F64);
                Ok(self.convert(rv, Ty::Num, Repr::F64, &ty, repr))
            }
            _ => err(self.file, c.span, format!("`Math.{prop}` is declared and not built yet")),
        }
    }
}

/// The `Math` members node does not compute the way an intrinsic would.
///
/// Every argument is a number, so they are evaluated here rather than in each
/// arm below.
pub fn custom<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    // `Math.max(...xs)` is the fold it means. The length is not known when the
    // call is compiled, which is why a spread into an arbitrary call is still
    // refused; these two reduce, so there is somewhere to put the elements one
    // at a time.
    if let [Argument::SpreadElement(sp)] = cx.call.arguments.as_slice() {
        if matches!(cx.name(), "min" | "max") {
            return spread_fold(b, cx.name(), &sp.argument, &cx.ty, cx.repr, cx.span);
        }
    }
    let sig = cx.member.sig(&Ty::Void);
    let last = sig.params.last().cloned().unwrap_or(Ty::Num);
    let params: Vec<Ty> = if cx.member.is_variadic {
        vec![last; cx.call.arguments.len()]
    } else {
        sig.params
    };
    let reprs = vec![Repr::F64; params.len()];
    let args = b.args_as(cx.call, &params, &reprs)?;
    b.math_custom(cx.call, cx.name(), args, cx.ty, cx.repr)
}

/// `Math.min` or `Math.max` over an array whose length is not known here.
///
/// The seed is the identity the specification gives for no arguments at all,
/// and a `NaN` anywhere answers `NaN`, which is what makes this a fold written
/// out rather than a chain of `llvm.maxnum`: that intrinsic returns the other
/// operand for a `NaN` and JavaScript does not.
fn spread_fold<'a>(
    b: &mut Builder<'a>,
    name: &str,
    src: &'a Expression<'a>,
    want: &Ty,
    want_repr: Repr,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let is_max = name == "max";
    let (rv, sty, sr) = b.expr(src)?;
    let Some(elem) = sty.inner().clone().into_elem() else {
        return err(b.file, span, format!("`Math.{name}` can spread an array, and this is not one"));
    };
    if !elem.is_num() {
        return err(b.file, span, format!("`Math.{name}` spreads an array of numbers, found `{elem}`"));
    }
    let from = b.materialise(rv, sty, sr);
    let Some(base) = from.local() else {
        return err(b.file, span, "this spread needs its array in a local");
    };
    let elem_repr = b.elem_r(&elem);

    let acc = b.body.new_temp(Ty::Num, Repr::F64);
    let seed = if is_max { f64::NEG_INFINITY } else { f64::INFINITY };
    b.emit(StmtKind::Assign(
        Place::Local(acc),
        RValue::Use(Operand::Const(Const::F64(seed.to_bits()))),
    ));
    let idx = b.body.new_temp(Ty::Num, Repr::Int);
    b.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(Operand::Const(Const::Int(0)))));

    let head = b.fresh();
    let body_b = b.fresh();
    let exit = b.fresh();
    b.terminate(Term::Goto(head));

    b.start(head);
    let len = b.into_temp(RValue::Len(from.clone()), Ty::Num, Repr::Int);
    let more = b.into_temp(
        RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
        Ty::Bool,
        Repr::Int,
    );
    b.terminate(Term::If { cond: more, then: body_b, else_: exit });

    b.start(body_b);
    let item = b.into_temp(
        RValue::Load(Place::Index {
            base,
            index: Box::new(Operand::Copy(Place::Local(idx))),
        }),
        elem.clone(),
        elem_repr,
    );
    let v = b.coerce(item, Ty::Num, elem_repr, Repr::F64);
    // A `NaN` is not greater or less than anything, so it would be skipped by
    // the comparison alone; the specification says it wins.
    let nan = b.into_temp(RValue::Binary(BinOp::Ne, v.clone(), v.clone()), Ty::Bool, Repr::Int);
    let is_nan = b.fresh();
    let cmp = b.fresh();
    b.terminate(Term::If { cond: nan, then: is_nan, else_: cmp });

    b.start(is_nan);
    let nan_v = f64::NAN.to_bits();
    b.emit(StmtKind::Assign(
        Place::Local(acc),
        RValue::Use(Operand::Const(Const::F64(nan_v))),
    ));
    b.terminate(Term::Goto(exit));

    b.start(cmp);
    let op = if is_max { BinOp::Gt } else { BinOp::Lt };
    let better = b.into_temp(
        RValue::Binary(op, v.clone(), Operand::Copy(Place::Local(acc))),
        Ty::Bool,
        Repr::Int,
    );
    let take = b.fresh();
    let step = b.fresh();
    b.terminate(Term::If { cond: better, then: take, else_: step });

    b.start(take);
    b.emit(StmtKind::Assign(Place::Local(acc), RValue::Use(v)));
    b.terminate(Term::Goto(step));

    b.start(step);
    b.emit(StmtKind::Assign(
        Place::Local(idx),
        RValue::Binary(
            BinOp::Add,
            Operand::Copy(Place::Local(idx)),
            Operand::Const(Const::Int(1)),
        ),
    ));
    b.terminate(Term::Goto(head));

    b.start(exit);
    Ok(b.convert(
        RValue::Use(Operand::Copy(Place::Local(acc))),
        Ty::Num,
        Repr::F64,
        want,
        want_repr,
    ))
}
