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
        let Some(base) = recv.local() else {
            return err(self.file, span, "this receiver is not supported yet in the MIR builder");
        };
        let prim = match self.body.locals[base as usize].ty.inner() {
            Ty::TypedArray(p) => *p,
            _ => return err(self.file, span, "this receiver is not a typed array"),
        };
        let elem_repr = prim.repr();

        // The callback-taking methods are the array loop with a different
        // element width, which `array_iter` reads off the receiver, so there
        // is one traversal here rather than a second copy of it.
        if matches!(
            prop,
            "forEach"
                | "map"
                | "filter"
                | "some"
                | "every"
                | "find"
                | "findIndex"
                | "findLast"
                | "findLastIndex"
                | "reduce"
                | "reduceRight"
        ) {
            return self.array_method(prop, recv, &prim.elem_ty(), c, ty, repr, span);
        }
        // `toBase64`, whose two options select behaviour rather than being
        // carried into it: the alphabet names one of two tables and the
        // padding is a branch, so both are constants at the call rather than
        // arguments the runtime has to switch on.
        if prop == "toBase64" {
            let opts = c.arguments.first().and_then(|a| a.as_expression());
            let alphabet = self.literal_str(opts, "alphabet", span)?;
            let url = match alphabet.as_deref() {
                None | Some("base64") => 0,
                Some("base64url") => 1,
                Some(other) => {
                    return err(
                        self.file,
                        span,
                        format!("`{other}` is not an alphabet; it is `base64` or `base64url`"),
                    )
                }
            };
            let omit = self.literal_flag(opts, "omitPadding", span)?;
            let rv = self.rt_call(
                "ts_bytes_to_base64",
                vec![
                    recv,
                    Operand::Const(Const::Int(url)),
                    Operand::Const(Const::Bool(omit)),
                ],
                ty.clone(),
                repr,
            );
            return Ok((rv, ty, repr));
        }
        if !matches!(prop, "at" | "sort" | "toSorted") {
            return err(self.file, span, format!("a typed array has no method `{prop}`"));
        }

        // The default order is numeric and the runtime has it. A comparator
        // calls back into the program once per comparison, which is a loop
        // around an indirect call rather than an argument to `qsort`, and it
        // is not built: saying which of the two this is beats sorting by the
        // wrong order.
        if prop == "sort" || prop == "toSorted" {
            if !c.arguments.is_empty() {
                return err(
                    self.file,
                    span,
                    format!("`{prop}` with a comparator is not built yet; it sorts numerically without one"),
                );
            }
            // A sixty-four bit element does not round-trip through a double,
            // so the `BigInt64Array` pair sorts its raw payload with the
            // comparison its signedness asks for.
            let helper = match (prop, prim.is_big()) {
                ("sort", false) => "ts_bytes_sort",
                ("sort", true) => "ts_bytes_sort_big",
                (_, false) => "ts_bytes_to_sorted",
                (_, true) => "ts_bytes_to_sorted_big",
            };
            let rv = self.rt_call(
                helper,
                vec![recv, Operand::Const(Const::Int(prim.tag()))],
                ty.clone(),
                repr,
            );
            return Ok((rv, ty, repr));
        }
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
        let (load, et, er) = self.elem_after_load(prim, load);
        let _ = elem_repr;
        let (boxed, _, _) = self.convert(load, et, er, &ty, repr);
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

/// `Uint8Array.fromBase64`, which is a static and so has no receiver.
///
/// `lastChunkHandling` is the third of the specification's names for what to
/// do with a group that is not four characters long, and it decides which
/// refusals the decode makes rather than anything it produces, so it is a
/// constant here like the alphabet beside it.
pub fn from_base64<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(text) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`Uint8Array.fromBase64` needs a string");
    };
    let (rv, t, r) = b.expr_as(text, &Ty::Str, Repr::F64)?;
    let text = b.materialise(rv, t, r);
    let opts = cx.call.arguments.get(1).and_then(|a| a.as_expression());
    let url = match b.literal_str(opts, "alphabet", cx.span)?.as_deref() {
        None | Some("base64") => 0,
        Some("base64url") => 1,
        Some(other) => {
            return err(
                b.file,
                cx.span,
                format!("`{other}` is not an alphabet; it is `base64` or `base64url`"),
            )
        }
    };
    let chunk = match b.literal_str(opts, "lastChunkHandling", cx.span)?.as_deref() {
        None | Some("loose") => 0,
        Some("strict") => 1,
        Some("stop-before-partial") => 2,
        Some(other) => {
            return err(
                b.file,
                cx.span,
                format!(
                    "`{other}` is not a last-chunk handling; it is `loose`, `strict` or `stop-before-partial`"
                ),
            )
        }
    };
    let rv = b.rt_call(
        "ts_bytes_from_base64",
        vec![
            text,
            Operand::Const(Const::Int(url)),
            Operand::Const(Const::Int(chunk)),
        ],
        cx.ty.clone(),
        cx.repr,
    );
    Ok((rv, cx.ty, cx.repr))
}

pub fn method<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    b.bytes_method(cx.name(), recv, cx.call, cx.ty, cx.repr, cx.span)
}
