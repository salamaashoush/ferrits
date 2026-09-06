//! `f.call(this, ...)` and `f.apply(this, args)`, written out at the call.
//!
//! Neither is dynamic here. The receiver is a closure whose type declares how
//! many parameters it takes, so the call is the one the program could have
//! written directly: `f.call(t, a, b)` is `f(a, b)`, and `f.apply(t, args)` is
//! `f(args[0], args[1])` at that same arity. What separates them is only where
//! the arguments come from, one written out and one read out of an array by
//! index.
//!
//! The receiver argument goes nowhere. A function value here is a code pointer
//! and an environment, with no `this` slot to rebind: an arrow already closed
//! over the one it was written beside, and a bound method carries its receiver
//! in the environment `bind` built. So a `this` other than the one the value
//! already has cannot be honoured and is refused by name rather than dropped
//! quietly, `dual`'s `body.apply(this, arguments)` passing the `this` of a
//! function that has none.

use super::super::*;
use super::Cx;

impl<'a> Builder<'a> {
    /// The closure the receiver is, and the signature it declares.
    fn applied_callee(&mut self, cx: &Cx<'a>) -> R<(Operand, crate::ty::FnTy)> {
        let Ty::Fn(sig) = cx.recv_ty.inner().clone() else {
            return err(self.file, cx.span, "`call` and `apply` are on a function");
        };
        let Some(recv) = cx.recv.clone() else {
            return err(self.file, cx.span, "`call` and `apply` need the function itself");
        };
        Ok((recv, *sig))
    }

    /// The `this` written at argument zero, evaluated and dropped.
    ///
    /// A function value here is a code pointer and an environment with no
    /// receiver slot: an arrow closed over the `this` it was written beside,
    /// and a `function` expression reading `this` is refused where it is
    /// written. So nothing a body can do observes which receiver was named,
    /// and dropping it is what node would be indistinguishable from. The
    /// expression still runs, a program that writes a call there meaning it
    /// to.
    ///
    /// The day a `function` expression binds its own `this`, this is where
    /// that has to be honoured rather than dropped.
    fn applied_this(&mut self, cx: &Cx<'a>) -> R<()> {
        let Some(first) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
            return Ok(());
        };
        if matches!(
            first,
            Expression::NullLiteral(_)
                | Expression::ThisExpression(_)
                | Expression::Identifier(_)
        ) {
            return Ok(());
        }
        let (rv, t, r) = self.expr(first)?;
        self.into_temp(rv, t, r);
        Ok(())
    }

    /// `f.call(this, a, b)`, which is `f(a, b)`.
    pub(in crate::build) fn function_call(
        &mut self,
        cx: Cx<'a>,
    ) -> R<(RValue, Ty, Repr)> {
        let (recv, sig) = self.applied_callee(&cx)?;
        self.applied_this(&cx)?;
        let written = cx.call.arguments.len().saturating_sub(1);
        // A rest takes what is left as one array, which is what a direct call
        // through the same signature packs.
        if sig.rest {
            let rest = self.rest_of_call(&cx, &sig)?;
            let ret = sig.ret.clone();
            let rv =
                self.closure_call(Callee::Closure(recv), rest, written, ret.clone(), Repr::F64);
            return Ok((rv, ret, Repr::F64));
        }
        let mut args = Vec::new();
        for (i, want) in sig.params.iter().enumerate() {
            match cx.call.arguments.get(i + 1).and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, t, r) = self.expr_as(e, want, Repr::F64)?;
                    args.push(self.materialise(rv, t, r));
                }
                None => args.push(zero_of(want, Repr::F64)),
            }
        }
        let ret = sig.ret.clone();
        let rv = self.closure_call(Callee::Closure(recv), args, written, ret.clone(), Repr::F64);
        Ok((rv, ret, Repr::F64))
    }

    /// `f.apply(this, args)`, which is `f(args[0], ..., args[n-1])` at the
    /// arity `f` declares.
    ///
    /// The count is the array's own length rather than that arity, so a body
    /// reading `arguments.length` behind this sees what the array held. An
    /// element past its end is `undefined`, which is what JavaScript passes a
    /// parameter nothing filled.
    pub(in crate::build) fn function_apply(
        &mut self,
        cx: Cx<'a>,
    ) -> R<(RValue, Ty, Repr)> {
        let (recv, sig) = self.applied_callee(&cx)?;
        self.applied_this(&cx)?;
        let Some(list) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
            return err(self.file, cx.span, "`apply` takes the arguments as an array");
        };
        let (rv, lt, lr) = self.expr(list)?;
        let elem = match lt.inner() {
            Ty::Array(e) => (**e).clone(),
            Ty::Arguments => Ty::Unknown,
            other => {
                let shown = self.a.show(other);
                return err(
                    self.file,
                    list.span(),
                    format!(
                        "`apply` reads its arguments out of an array by index, and a \
                         `{shown}` is not one"
                    ),
                );
            }
        };
        let held = self.materialise(rv, lt.clone(), lr);
        let Some(base) = held.local() else {
            return err(self.file, list.span(), "`apply`'s array needs a local");
        };
        let len = self.into_temp(RValue::Len(held.clone()), Ty::Num, Repr::Int);
        // A signature that is nothing but a rest takes one argument and it is
        // the array, so `apply` hands over the one it was given. That is
        // `Function`'s own shape, and `pipe`'s `ab.apply(this, arguments)` is
        // what needs it: an `IArguments` and an `unknown[]` are one `TsArray`
        // under two names, which is why this retypes rather than converts.
        if sig.rest && sig.params.len() == 1 {
            let want = sig.params[0].clone();
            // The two arrays have to hold the same thing. A `number[]` handed
            // where an `unknown[]` is wanted is a payload of raw doubles read
            // as tagged words, and widening it is a loop over a length nobody
            // knows here; the program can build the array it means to pass.
            let same = match (&want, &elem) {
                (Ty::Array(w), e) => **w == *e,
                _ => false,
            };
            if !same {
                let (w, g) = (self.a.show(&want), self.a.show(&lt));
                return err(
                    self.file,
                    list.span(),
                    format!(
                        "`apply` hands the array over as the rest parameter, so it has to \
                         hold what one holds: this is a `{g}` where a `{w}` is wanted"
                    ),
                );
            }
            let one = self.into_temp(RValue::Use(held), want, Repr::F64);
            let ret = sig.ret.clone();
            let rv = self.closure_call_n(
                Callee::Closure(recv),
                vec![one],
                len,
                ret.clone(),
                Repr::F64,
            );
            return Ok((rv, ret, Repr::F64));
        }
        let mut args = Vec::new();
        for (i, want) in sig.params.iter().enumerate() {
            let slot = self.body.new_local(want.clone(), Repr::F64, Some(format!("ap{i}")));
            let short = self.fresh();
            let present = self.fresh();
            let join = self.fresh();
            let have = self.into_temp(
                RValue::Binary(BinOp::Gt, len.clone(), Operand::Const(Const::Int(i as i64))),
                Ty::Bool,
                Repr::Int,
            );
            self.terminate(Term::If { cond: have, then: present, else_: short });
            self.start(short);
            self.emit(StmtKind::Assign(Place::Local(slot), RValue::Use(zero_of(want, Repr::F64))));
            self.terminate(Term::Goto(join));
            self.start(present);
            let raw = RValue::Load(Place::Index {
                base,
                index: Box::new(Operand::Const(Const::Int(i as i64))),
            });
            let (rv, _, _) = self.adapt_one(raw, elem.clone(), want, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(slot), rv));
            self.terminate(Term::Goto(join));
            self.start(join);
            args.push(Operand::Copy(Place::Local(slot)));
        }
        let ret = sig.ret.clone();
        let rv = self.closure_call_n(
            Callee::Closure(recv),
            args,
            len,
            ret.clone(),
            Repr::F64,
        );
        Ok((rv, ret, Repr::F64))
    }
}

pub fn call<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    b.function_call(cx)
}

pub fn apply<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    b.function_apply(cx)
}

impl<'a> Builder<'a> {
    /// The operands a `call` through a rest signature passes: the fixed
    /// parameters written out, and everything after them in one array.
    fn rest_of_call(&mut self, cx: &Cx<'a>, sig: &crate::ty::FnTy) -> R<Vec<Operand>> {
        let fixed = sig.params.len() - 1;
        let mut out = Vec::new();
        for (i, want) in sig.params.iter().enumerate().take(fixed) {
            match cx.call.arguments.get(i + 1).and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, t, r) = self.expr_as(e, want, Repr::F64)?;
                    out.push(self.materialise(rv, t, r));
                }
                None => out.push(zero_of(want, Repr::F64)),
            }
        }
        let Some(Ty::Array(elem)) = sig.params.last().cloned() else {
            return err(self.file, cx.span, "a rest parameter is an array here");
        };
        let mut items = Vec::new();
        for arg in cx.call.arguments.iter().skip(fixed + 1) {
            let Some(e) = arg.as_expression() else {
                return err(self.file, cx.span, "a spread into `call` is not supported");
            };
            let (rv, t, r) = self.expr_as(e, &elem, Repr::F64)?;
            items.push(self.materialise(rv, t, r));
        }
        let made = self.into_temp(
            RValue::Array { elem: (*elem).clone(), elem_repr: Repr::F64, items },
            Ty::Array(elem),
            Repr::F64,
        );
        out.push(made);
        Ok(out)
    }
}
