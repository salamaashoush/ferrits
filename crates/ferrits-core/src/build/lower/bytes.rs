//! Typed arrays. Every method but `at` is a memset, a memcpy or a memchr.

use std::sync::Arc;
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

        // Inline arrow `forEach` directly into a zero-allocation indexed loop
        // (covers both statically typed TypedArrays and polymorphic `described_call`
        // dispatch arms such as `unknown.forEach((v, i) => ...)`).
        if prop == "forEach"
            && !prim.is_big()
            && c.arguments.len() == 1
            && let Some(cb) = c.arguments[0].as_expression()
            && self.inlinable_foreach_callback(cb, prim)
        {
            let elem_ty = prim.elem_ty();
            let recv_ty = Ty::TypedArray(prim);
            let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
            let idx = self.temp(Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(Operand::Const(Const::Int(0)))));
            let (head, body_b, done_b) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::Goto(head));
            self.start(head);
            let cond = self.into_temp(
                RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
                Ty::Bool,
                Repr::Int,
            );
            self.terminate(Term::If { cond, then: body_b, else_: done_b });
            self.start(body_b);
            let item = self.into_temp(
                RValue::Load(Place::Index { base, index: Box::new(Operand::Copy(Place::Local(idx))) }),
                elem_ty.clone(),
                elem_repr,
            );
            let feed = [
                (item, elem_ty, elem_repr),
                (Operand::Copy(Place::Local(idx)), Ty::Num, Repr::Int),
                (recv, recv_ty, Repr::F64),
            ];
            let recv_narrow = match c.callee.without_parentheses() {
                Expression::StaticMemberExpression(m) => match m.object.without_parentheses() {
                    Expression::Identifier(id) => self.sym_of_ref(id).map(|sym| (sym, base)),
                    _ => None,
                },
                _ => None,
            };
            self.inline_foreach_body(cb, &feed, recv_narrow)?;
            let next = self.into_temp(
                RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(idx)), Operand::Const(Const::Int(1))),
                Ty::Num,
                Repr::Int,
            );
            self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(next)));
            self.terminate(Term::Goto(head));
            self.start(done_b);
            return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
        }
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
            // A sixty-four bit element does not round-trip through a double,
            // so the `BigInt64Array` pair sorts its raw payload with the
            // comparison its signedness asks for, and has no comparator.
            if prim.is_big() && !c.arguments.is_empty() {
                return err(
                    self.file,
                    span,
                    format!(
                        "`{prop}` with a comparator over a `{}` needs a body over bigints, which this does not build yet",
                        prim.name()
                    ),
                );
            }
            // With no comparator the order is numeric, which is what a typed
            // array's own `sort` answers and is the one place it differs from
            // an ordinary array's. With one it is the program's, through the
            // same stable merge `ferrits:parallel`'s sort uses as its leaf.
            let cmp = match c.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, t, r) = self.expr(e)?;
                    self.materialise(rv, t, r)
                }
                None => Operand::Const(Const::Undef),
            };
            let helper = match (prop, prim.is_big()) {
                ("sort", false) => "ts_bytes_sort",
                ("sort", true) => "ts_bytes_sort_big",
                (_, false) => "ts_bytes_to_sorted",
                (_, true) => "ts_bytes_to_sorted_big",
            };
            let mut args = vec![recv, Operand::Const(Const::Int(prim.tag()))];
            if !prim.is_big() {
                args.push(cmp);
            }
            let rv = self.rt_call(helper, args, ty.clone(), repr);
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
/// `{ alphabet, lastChunkHandling }`, as the two constants the runtime takes.
///
/// Both base64 members read the same options object, and each is a literal at
/// the call site rather than anything the program computes, so what reaches the
/// runtime is a pair of constants. Written once because two copies would be two
/// places for `base64url` to be spelled.
fn base64_options<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    span: Span,
) -> R<(i64, i64)> {
    let url = match b.literal_str(opts, "alphabet", span)?.as_deref() {
        None | Some("base64") => 0,
        Some("base64url") => 1,
        Some(other) => {
            return err(
                b.file,
                span,
                format!("`{other}` is not an alphabet; it is `base64` or `base64url`"),
            )
        }
    };
    let chunk = match b.literal_str(opts, "lastChunkHandling", span)?.as_deref() {
        None | Some("loose") => 0,
        Some("strict") => 1,
        Some("stop-before-partial") => 2,
        Some(other) => {
            return err(
                b.file,
                span,
                format!(
                    "`{other}` is not a last-chunk handling; it is `loose`, `strict` or `stop-before-partial`"
                ),
            )
        }
    };
    Ok((url, chunk))
}

pub fn from_base64<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(text) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`Uint8Array.fromBase64` needs a string");
    };
    let (rv, t, r) = b.expr_as(text, &Ty::Str, Repr::F64)?;
    let text = b.materialise(rv, t, r);
    let opts = cx.call.arguments.get(1).and_then(|a| a.as_expression());
    let (url, chunk) = base64_options(b, opts, cx.span)?;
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

/// `bytes.setFromBase64(text, opts)`, which decodes into the receiver.
///
/// The receiver is what makes this a lowering rather than a table line: the
/// options are read at the call site the way `fromBase64`'s are, and the two
/// constants they become cannot be spelled by `Arg`.
pub fn set_from_base64<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(text) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`setFromBase64` needs a string");
    };
    let (rv, t, r) = b.expr_as(text, &Ty::Str, Repr::F64)?;
    let text = b.materialise(rv, t, r);
    let opts = cx.call.arguments.get(1).and_then(|a| a.as_expression());
    let (url, chunk) = base64_options(b, opts, cx.span)?;
    let rv = b.rt_call(
        "ts_bytes_set_from_base64",
        vec![
            recv,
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

/// `Int32Array.from(xs)` and `Int32Array.of(a, b, c)`.
///
/// Both build the same thing: an array of numbers, converted at the receiving
/// width by the store that width uses. `of` has its values written out, so the
/// array is the argument list; `from` has one already and it is packed the
/// same way, which is what makes a `Set`, an iterator and a string all reach
/// this as an array of numbers.
///
/// node's second argument to `from` is a mapping function. It is refused by
/// name rather than ignored: mapping and not mapping answer different arrays.
pub fn static_from<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Ty::TypedArray(p) = cx.ty.inner().clone() else {
        return err(b.file, cx.span, format!("`{}` does not answer a typed array", cx.name()));
    };
    let is_bigint = matches!(p, crate::ty::Prim::I64 | crate::ty::Prim::U64);
    let elem_ty = if is_bigint { Ty::BigInt } else { Ty::Num };
    let src = if cx.name() == "of" {
        let n = cx.call.arguments.len();
        let items = b.args_as(cx.call, &vec![elem_ty.clone(); n], &vec![Repr::F64; n])?;
        b.into_temp(
            RValue::Array { elem: elem_ty.clone(), elem_repr: Repr::F64, items, on_stack: false },
            Ty::Array(Arc::new(elem_ty)),
            Repr::F64,
        )
    } else {
        let arr_ty = Ty::Array(Arc::new(elem_ty));
        let (rv, t, r) = b.array_from(cx.call, arr_ty.clone(), Repr::F64, cx.span)?;
        let (rv, t, r) = b.convert(rv, t, r, &arr_ty, Repr::F64);
        b.materialise(rv, t, r)
    };
    let ty = Ty::TypedArray(p);
    let src_int = !is_bigint && b.a.elem_repr(&Ty::Num) == Repr::Int;
    let rv = b.rt_call(
        "ts_bytes_from_array",
        vec![
            src,
            Operand::Const(Const::Int(p.size())),
            Operand::Const(Const::Int(p.tag())),
            Operand::Const(Const::Bool(src_int)),
        ],
        ty.clone(),
        Repr::F64,
    );
    Ok((rv, ty, Repr::F64))
}

/// `set(source[, offset])`.
///
/// Two shapes underneath: the same width on both sides is a `memmove`, and
/// anything else is an element-at-a-time conversion at the receiving width.
/// A `number[]` is the second, its elements being eight-byte doubles, which is
/// the `F64` width under another name.
pub fn set<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Ty::TypedArray(dst) = cx.recv_ty.inner().clone() else {
        return err(b.file, cx.span, format!("`set` needs a typed array, not a `{}`", cx.recv_ty));
    };
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`set` needs something to read from");
    };
    let (rv, src_ty, r) = b.expr(e)?;
    let src = b.materialise(rv, src_ty.clone(), r);
    let at = match cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
        Some(x) => {
            let (rv, t, r) = b.expr_as(x, &Ty::Num, Repr::F64)?;
            b.materialise(rv, t, r)
        }
        None => Operand::Const(Const::F64(0f64.to_bits())),
    };
    let from = match src_ty.inner() {
        Ty::TypedArray(p) if *p == dst => {
            let rv = b.rt_call("ts_bytes_set", vec![recv, src, at], Ty::Void, Repr::Int);
            return Ok((rv, Ty::Void, Repr::Int));
        }
        Ty::TypedArray(p) => p.tag(),
        // A `number[]` holds its elements at whichever width the analysis
        // chose for a numeric array, and that is not always the double this
        // read `F64` for: under the integer representation the payload is
        // eight-byte integers, so every element read as a double came back a
        // denormal and `set([1, 2, 3])` wrote three zeroes.
        Ty::Array(elem) if elem.is_num() => {
            if b.a.elem_repr(elem) == Repr::Int {
                crate::ty::Prim::I64.tag()
            } else {
                crate::ty::Prim::F64.tag()
            }
        }
        other => {
            return err(
                b.file,
                cx.span,
                format!("`set` reads from a typed array or a `number[]`, and this is a `{other}`"),
            )
        }
    };
    let rv = b.rt_call(
        "ts_bytes_set_wide",
        vec![
            recv,
            src,
            at,
            Operand::Const(Const::Int(dst.tag())),
            Operand::Const(Const::Int(from)),
        ],
        Ty::Void,
        Repr::Int,
    );
    Ok((rv, Ty::Void, Repr::Int))
}
