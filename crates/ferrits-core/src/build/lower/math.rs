//! The `Math` members that are not one intrinsic.

use std::sync::Arc;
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
                                items: args, on_stack: false
                            },
                            Ty::Array(Arc::new(Ty::Num)),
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
                let a = (args[0].clone(), Ty::Num, self.operand_repr(&args[0]));
                let b = (args[1].clone(), Ty::Num, self.operand_repr(&args[1]));
                Ok(self.bitwise(BinOp::Mul, a, b, ty, repr))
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
    let spread = cx.call.arguments.iter().any(|a| matches!(a, Argument::SpreadElement(_)));
    if spread && matches!(cx.name(), "min" | "max") {
        return spread_fold(b, cx.name(), &cx.call.arguments, &cx.ty, cx.repr, cx.span);
    }
    // The runtime's hypot over an array takes the reduction V8 takes for the
    // count it finds, which a spread only decides when it runs.
    if spread && cx.name() == "hypot" {
        let array = b.rest_array(cx.call, 0, &Ty::Num, Repr::F64)?;
        let rv = b.rt_call("ts_math_hypot", vec![array], Ty::Num, Repr::F64);
        return Ok(b.convert(rv, Ty::Num, Repr::F64, &cx.ty, cx.repr));
    }
    let sig = cx.member.sig(&Ty::Void);
    let last = sig.params.last().cloned().unwrap_or(Ty::Num);
    let params: Vec<Ty> = if cx.member.is_variadic {
        vec![last; cx.call.arguments.len()]
    } else {
        sig.params
    };
    let held: Vec<Repr> = cx.call.arguments.iter().map(|arg| {
        arg.as_expression().map_or(Repr::F64, |e| b.node_repr(e.node_id()))
    }).collect();
    // Over integers there is no NaN and no -0, so the IEEE ordering is the
    // integer one, and an `smin` is what lets LLVM bound a loop by it:
    // `Math.min(bytes.length, i + 256)` as a double min kept the bounds check
    // on every byte of the scan it limits.
    if matches!(cx.name(), "min" | "max") && !held.is_empty() && held.iter().all(|r| *r == Repr::Int) {
        let args = b.args_as(cx.call, &params, &held)?;
        let intr = if cx.name() == "min" { "llvm.smin.i64" } else { "llvm.smax.i64" };
        let mut it = args.into_iter();
        let mut acc = it.next().expect("an argument");
        for next in it {
            acc = b.into_temp(
                RValue::Call { func: Callee::Intrinsic(intr.into(), "i64"), args: vec![acc, next] },
                Ty::Num,
                Repr::Int,
            );
        }
        return Ok(b.convert(RValue::Use(acc), Ty::Num, Repr::Int, &cx.ty, cx.repr));
    }
    let reprs = if cx.name() == "imul" { held } else { vec![Repr::F64; params.len()] };
    let args = b.args_as(cx.call, &params, &reprs)?;
    b.math_custom(cx.call, cx.name(), args, cx.ty, cx.repr)
}

/// `Math.min` or `Math.max` over arguments some of which are arrays whose
/// length is not known here: `Math.max(0, ...xs)`.
///
/// The seed is the identity the specification gives for no arguments at all,
/// and a `NaN` anywhere answers `NaN`, which is what makes this a fold written
/// out rather than a chain of `llvm.maxnum`: that intrinsic returns the other
/// operand for a `NaN` and JavaScript does not. An argument written out takes
/// one step of the same fold a spread takes one of per element.
fn spread_fold<'a>(
    b: &mut Builder<'a>,
    name: &str,
    args: &'a [Argument<'a>],
    want: &Ty,
    want_repr: Repr,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let is_max = name == "max";
    let acc = b.body.new_temp(Ty::Num, Repr::F64);
    let seed = if is_max { f64::NEG_INFINITY } else { f64::INFINITY };
    b.emit(StmtKind::Assign(
        Place::Local(acc),
        RValue::Use(Operand::Const(Const::F64(seed.to_bits()))),
    ));
    let finish = b.fresh();
    // One value into the fold. A `NaN` is not greater or less than anything,
    // so it would be skipped by the comparison alone; the specification says
    // it wins, and nothing after it is compared.
    let step = |b: &mut Builder<'a>, v: Operand| {
        let nan = b.into_temp(RValue::Binary(BinOp::Ne, v.clone(), v.clone()), Ty::Bool, Repr::Int);
        let (is_nan, cmp) = (b.fresh(), b.fresh());
        b.terminate(Term::If { cond: nan, then: is_nan, else_: cmp });
        b.start(is_nan);
        b.emit(StmtKind::Assign(Place::Local(acc), RValue::Use(Operand::Const(Const::F64(f64::NAN.to_bits())))));
        b.terminate(Term::Goto(finish));
        b.start(cmp);
        let op = if is_max { BinOp::Gt } else { BinOp::Lt };
        let better = b.into_temp(RValue::Binary(op, v.clone(), Operand::Copy(Place::Local(acc))), Ty::Bool, Repr::Int);
        let (take, next) = (b.fresh(), b.fresh());
        b.terminate(Term::If { cond: better, then: take, else_: next });
        b.start(take);
        b.emit(StmtKind::Assign(Place::Local(acc), RValue::Use(v)));
        b.terminate(Term::Goto(next));
        b.start(next);
    };
    for arg in args {
        let Argument::SpreadElement(sp) = arg else {
            let Some(e) = arg.as_expression() else { continue };
            let (rv, _, _) = b.expr_as(e, &Ty::Num, Repr::F64)?;
            let v = b.materialise(rv, Ty::Num, Repr::F64);
            step(b, v);
            continue;
        };
        let (from, sty, _) = b.spread_source(sp)?;
        // A tuple's elements are known here, so they fold as if written out.
        if let Ty::Tuple(items) = sty.inner().clone() {
            if let Some(other) = items.iter().find(|t| !t.is_num()) {
                return err(b.file, span, format!("`Math.{name}` spreads numbers, found `{other}`"));
            }
            b.walk_tuple(&from, &items, |b, _, ty, load| {
                let v = b.into_temp(load, ty.clone(), Repr::F64);
                step(b, v);
                Ok(())
            })?;
            continue;
        }
        let Some(elem) = sty.inner().clone().into_elem() else {
            return err(b.file, span, format!("`Math.{name}` can spread an array, and this is not one"));
        };
        if !elem.is_num() {
            return err(b.file, span, format!("`Math.{name}` spreads an array of numbers, found `{elem}`"));
        }
        let Some(base) = from.local() else {
            return err(b.file, span, "this spread needs its array in a local");
        };
        let elem_repr = b.elem_r(&elem);
        let idx = b.body.new_temp(Ty::Num, Repr::Int);
        b.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(Operand::Const(Const::Int(0)))));
        let (head, body_b, exit) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::Goto(head));
        b.start(head);
        let len = b.into_temp(RValue::Len(from), Ty::Num, Repr::Int);
        let more = b.into_temp(RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len), Ty::Bool, Repr::Int);
        b.terminate(Term::If { cond: more, then: body_b, else_: exit });
        b.start(body_b);
        let item = b.into_temp(
            RValue::Load(Place::Index { base, index: Box::new(Operand::Copy(Place::Local(idx))) }),
            elem,
            elem_repr,
        );
        let v = b.coerce(item, Ty::Num, elem_repr, Repr::F64);
        step(b, v);
        b.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(idx)), Operand::Const(Const::Int(1))),
        ));
        b.terminate(Term::Goto(head));
        b.start(exit);
    }
    b.terminate(Term::Goto(finish));
    b.start(finish);
    Ok(b.convert(
        RValue::Use(Operand::Copy(Place::Local(acc))),
        Ty::Num,
        Repr::F64,
        want,
        want_repr,
    ))
}
