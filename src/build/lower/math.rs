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
