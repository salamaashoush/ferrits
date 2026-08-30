//! Typed arrays. Every method but `at` is a memset, a memcpy or a memchr.

use super::super::*;
use super::Cx;

impl<'a> Builder<'a> {
    /// The typed-array methods whose lowering is control flow rather than a
    /// call. Everything else on `Uint8Array` is a `memset`, a `memcpy` or a
    /// `memchr` and is a line of `src/api/bytes.rs`.
    pub(in crate::build) fn bytes_method(
        &mut self,
        prop: &str,
        recv: Operand,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        if prop != "at" {
            return err(self.file, span, format!("a typed array has no method `{prop}`"));
        }
        let Some(base) = recv.local() else {
            return err(self.file, span, "this receiver is not supported yet in the MIR builder");
        };
        let elem_repr = match self.body.locals[base as usize].ty.inner() {
            Ty::TypedArray(p) => p.repr(),
            _ => Repr::Int,
        };
        let args = self.args_as(c, &[Ty::Num], &[Repr::Int])?;
        let Some(idx) = args.into_iter().next() else {
            return err(self.file, span, "`at` needs an index");
        };
        let idx = self.to_int(idx);
        let len = self.into_temp(RValue::Len(recv), Ty::Num, Repr::Int);

        // `at(-1)` is the last element, so a negative index is folded back
        // before the range test rather than failing it. That fold is the whole
        // difference from `b[i]`, which treats a negative index as outside.
        let at = self.temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(at), RValue::Use(idx.clone())));
        let neg = self.into_temp(
            RValue::Binary(BinOp::Lt, idx, Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );
        let wrap = self.fresh();
        let test = self.fresh();
        self.terminate(Term::If { cond: neg, then: wrap, else_: test });

        self.start(wrap);
        self.emit(StmtKind::Assign(
            Place::Local(at),
            RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(at)), len.clone()),
        ));
        self.terminate(Term::Goto(test));

        self.start(test);
        let nonneg = self.into_temp(
            RValue::Binary(BinOp::Ge, Operand::Copy(Place::Local(at)), Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );
        let below = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(at)), len),
            Ty::Bool,
            Repr::Int,
        );
        let in_range =
            self.into_temp(RValue::Binary(BinOp::BitAnd, nonneg, below), Ty::Bool, Repr::Int);
        let have = self.fresh();
        let missing = self.fresh();
        let join = self.fresh();
        let out = self.temp(ty.clone(), repr);
        self.terminate(Term::If { cond: in_range, then: have, else_: missing });

        self.start(have);
        // The element arrives in whatever representation its width reads back
        // as, which is not what the whole program decided a `number` is;
        // `convert` is what boxes it into the option.
        let load = RValue::Load(Place::Index {
            base,
            index: Box::new(Operand::Copy(Place::Local(at))),
        });
        let (boxed, _, _) = self.convert(load, Ty::Num, elem_repr, &ty, repr);
        self.emit(StmtKind::Assign(Place::Local(out), boxed));
        self.terminate(Term::Goto(join));

        self.start(missing);
        self.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::Undef)),
        ));
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }
}

pub fn method<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    b.bytes_method(cx.name(), recv, cx.call, cx.ty, cx.repr, cx.span)
}
