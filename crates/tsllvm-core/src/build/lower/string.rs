//! `string`.

use std::sync::Arc;

use super::super::*;
use super::Cx;

/// A string is already itself. These two are in the table for their
/// signatures and lower to the receiver, because a helper that took
/// a reference and handed the same one back would be a call for
/// nothing.
pub fn identity<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let (_, ty, repr, _) = (cx.call, cx.ty.clone(), cx.repr, cx.span);
    // A `String` object answers the primitive it wraps, which is a string
    // `typeof` and `===` read as one. The rest of the time this is the value.
    if b.a.string_objects {
        let rv = b.rt_call("ts_string_primitive", vec![recv], Ty::Str, Repr::F64);
        return Ok(b.convert(rv, Ty::Str, Repr::F64, &ty, repr));
    }
    Ok(b.convert(RValue::Use(recv), Ty::Str, Repr::F64, &ty, repr))
}

/// `String.prototype.valueOf` held as a value (`String.prototype.valueOf.call(x)`).
/// Returns the primitive string if `this` is a string, otherwise throws `TypeError`.
pub fn proto_value_of_value<'a>(
    b: &mut Builder<'a>,
    values: &[(Operand, Ty, Repr)],
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let Some((recv, _, _)) = values.first() else {
        return err(b.file, span, "`String.prototype.valueOf` needs a receiver");
    };
    let out = b.temp(Ty::Str, Repr::F64);
    let (bad, check, join) = (b.fresh(), b.fresh(), b.fresh());
    let is_nullish = b.is_nullish(recv.clone(), &Ty::Unknown);
    b.terminate(Term::If { cond: is_nullish, then: bad, else_: check });
    b.start(check);
    if let Some((_, str_tag)) = b.a.slot_of(&Ty::Unknown, &Ty::Str) {
        let tag = b.into_temp(RValue::SumTag(recv.clone()), Ty::Num, Repr::Int);
        let is_str = b.into_temp(
            RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(str_tag)))),
            Ty::Bool,
            Repr::Int,
        );
        let hit = b.fresh();
        b.terminate(Term::If { cond: is_str, then: hit, else_: bad });
        b.start(hit);
        let raw = b.into_temp(b.sum_get(&Ty::Unknown, &Ty::Str, recv.clone()), Ty::Str, Repr::F64);
        let val = if b.a.string_objects {
            b.rt_call("ts_string_primitive", vec![raw], Ty::Str, Repr::F64)
        } else {
            RValue::Use(raw)
        };
        b.emit(StmtKind::Assign(Place::Local(out), val));
        b.terminate(Term::Goto(join));
    } else {
        b.terminate(Term::Goto(bad));
    }
    b.start(bad);
    let msg = Operand::Const(Const::Str(b.intern("String.prototype.valueOf requires that 'this' be a String")));
    let throws = b.rt_call("ts_type_error", vec![msg], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(throws));
    b.terminate(Term::Unreachable);
    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Str, Repr::F64))
}

/// `normalize`, with a canonical form written at the call taken apart.
///
/// NFC and NFD take `ts_str_canonical`, because their tables are compiled
/// into ICU and the slicer leaves the compatibility forms' table out of a
/// program that never reaches `ts_str_normalize`.
pub fn normalize<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let form = cx.call.arguments.first().and_then(|a| a.as_expression());
    let written = match form {
        None => Some("NFC"),
        Some(Expression::StringLiteral(s)) => Some(s.value.as_str()),
        Some(_) => None,
    };
    let rv = match (written, form) {
        (Some(f @ ("NFC" | "NFD")), _) => {
            let decompose = Operand::Const(Const::Int(i64::from(f == "NFD")));
            b.rt_call("ts_str_canonical", vec![recv, decompose], Ty::Str, Repr::F64)
        }
        (_, Some(form)) => {
            let (rv, t, r) = b.expr_as(form, &Ty::Str, Repr::F64)?;
            let form = b.materialise(rv, t, r);
            b.rt_call("ts_str_normalize", vec![recv, form], Ty::Str, Repr::F64)
        }
        (_, None) => unreachable!("an absent form is NFC"),
    };
    Ok(b.convert(rv, Ty::Str, Repr::F64, &cx.ty, cx.repr))
}

/// `String.prototype.toLocaleUpperCase(locales?)` and
/// `String.prototype.toLocaleLowerCase(locales?)`.
pub fn locale_case<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let helper = if cx.name() == "toLocaleUpperCase" { "ts_str_upper" } else { "ts_str_lower" };
    let recv = cx.receiver(b)?;
    let locale_arg = cx.call.arguments.first().and_then(|a| a.as_expression());
    let recv = b.snapshot(recv, &Ty::Str, Repr::F64, b.rest_impure(std::iter::once(locale_arg)));
    if let Some(arg) = locale_arg {
        let (rv, ty, repr) = b.expr(arg)?;
        b.materialise(rv, ty, repr);
    }
    let rv = b.rt_call(helper, vec![recv], Ty::Str, Repr::F64);
    Ok(b.convert(rv, Ty::Str, Repr::F64, &cx.ty, cx.repr))
}

/// Annex B HTML wrapper methods that take an optional attribute value
/// (`anchor`, `link`, `fontcolor`, `fontsize`).
pub fn html<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let (tag, attr) = match cx.name() {
        "anchor" => ("a", "name"),
        "link" => ("a", "href"),
        "fontcolor" => ("font", "color"),
        "fontsize" => ("font", "size"),
        other => return err(b.file, cx.span, format!("unknown HTML wrapper `{other}`")),
    };
    let val = match cx.call.arguments.first().and_then(|a| a.as_expression()) {
        Some(expr) => {
            let (rv, ty, r) = b.expr(expr)?;
            let op = b.materialise(rv, ty.clone(), r);
            b.to_string_op(op, &ty, r, expr.span())?
        }
        None => {
            let i = b.intern("undefined");
            Operand::Const(Const::Str(i))
        }
    };
    let tag_op = Operand::Const(Const::Str(b.intern(tag)));
    let attr_op = Operand::Const(Const::Str(b.intern(attr)));
    let rv = b.rt_call("ts_str_html", vec![recv, tag_op, attr_op, val], Ty::Str, Repr::F64);
    Ok(b.convert(rv, Ty::Str, Repr::F64, &cx.ty, cx.repr))
}

/// `String.raw(template, ...substitutions)` called as a regular function.
///
/// The tagged-template form `String.raw\`...\`` is lowered directly by
/// `Builder::tagged`; this handles `String.raw({ raw: [...] }, ...subs)`,
/// `String.raw({ raw: "str" }, ...subs)`, and `String.raw(templateStrings, ...subs)`.
pub fn raw<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(first_arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`String.raw` expects a template object");
    };
    let (rv0, ty0, r0) = b.expr(first_arg)?;
    let tpl = b.materialise(rv0, ty0.clone(), r0);

    let mut sub_items: Vec<Operand> = Vec::new();
    for arg in cx.call.arguments.iter().skip(1) {
        let Some(expr) = arg.as_expression() else {
            return err(b.file, cx.span, "spread in `String.raw` is not supported yet");
        };
        let (rv, ty, r) = b.expr(expr)?;
        let op = b.materialise(rv, ty.clone(), r);
        sub_items.push(b.to_string_op(op, &ty, r, expr.span())?);
    }
    let str_arr_ty = Ty::Array(Arc::new(Ty::Str));
    let subs = b.into_temp(
        RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items: sub_items, on_stack: false },
        str_arr_ty.clone(),
        Repr::F64,
    );

    let call_rv = match ty0.inner() {
        Ty::TemplateStrings => {
            let raw_rv = b.rt_call("ts_template_strings_raw", vec![tpl], str_arr_ty.clone(), Repr::F64);
            let raw_op = b.materialise(raw_rv, str_arr_ty, Repr::F64);
            b.rt_call("ts_str_raw", vec![raw_op, subs], Ty::Str, Repr::F64)
        }
        Ty::Shape(s) => {
            let Some(base) = tpl.local() else {
                return err(b.file, cx.span, "`String.raw` template must be in a local");
            };
            let shape = b.a.shapes[*s as usize].clone();
            let Some((idx, field)) = shape.field("raw") else {
                return err(b.file, cx.span, "`String.raw` template object has no `raw` property");
            };
            let field_ty = field.ty.clone();
            let field_repr = field.repr;
            let raw_op = b.into_temp(
                RValue::Load(Place::Field { base, index: idx as u32, owner: FieldOwner::Shape(*s) }),
                field_ty.clone(),
                field_repr,
            );
            match field_ty.inner() {
                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                    b.rt_call("ts_str_raw_str", vec![raw_op, subs], Ty::Str, Repr::F64)
                }
                Ty::Array(e) if matches!(e.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => {
                    b.rt_call("ts_str_raw", vec![raw_op, subs], Ty::Str, Repr::F64)
                }
                Ty::TemplateStrings | Ty::MatchResult => {
                    b.rt_call("ts_str_raw", vec![raw_op, subs], Ty::Str, Repr::F64)
                }
                Ty::Tuple(items) => {
                    let Some(tup_base) = raw_op.local() else {
                        return err(b.file, cx.span, "`String.raw` raw tuple must be in a local");
                    };
                    let shape = b.a.tuple_shape[items.as_slice()];
                    let mut raw_elems = Vec::with_capacity(items.len());
                    for (i, item_ty) in items.iter().enumerate() {
                        let it = item_ty.clone();
                        let ir = b.a.elem_repr(&it);
                        let elem = b.into_temp(
                            RValue::Load(Place::Field {
                                base: tup_base,
                                index: i as u32,
                                owner: FieldOwner::Tuple(shape),
                            }),
                            it.clone(),
                            ir,
                        );
                        raw_elems.push(b.to_string_op(elem, &it, ir, cx.span)?);
                    }
                    let raw_arr = b.into_temp(
                        RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items: raw_elems, on_stack: false },
                        str_arr_ty,
                        Repr::F64,
                    );
                    b.rt_call("ts_str_raw", vec![raw_arr, subs], Ty::Str, Repr::F64)
                }
                other => {
                    return err(
                        b.file,
                        cx.span,
                        format!("`String.raw` expects `raw` to be a string or string[], found `{}`", b.a.show(other)),
                    );
                }
            }
        }
        other => {
            return err(
                b.file,
                cx.span,
                format!("`String.raw` expects an object with `raw`, found `{}`", b.a.show(other)),
            );
        }
    };
    Ok(b.convert(call_rv, Ty::Str, Repr::F64, &cx.ty, cx.repr))
}

/// Convert a `string | RegExp | undefined` pattern operand into a `TsRegExp*`.
fn pattern_to_regexp<'a>(
    b: &mut Builder<'a>,
    op: Operand,
    ty: Ty,
    repr: Repr,
    flags: Operand,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    if matches!(ty.inner(), Ty::Undef | Ty::Void) {
        let empty = Operand::Const(Const::Str(b.intern("")));
        let rv = b.rt_call("ts_regexp_new", vec![empty, flags], Ty::RegExp, Repr::F64);
        return Ok((rv, Ty::RegExp, Repr::F64));
    }
    if ty.is_opt() {
        let out = b.temp(Ty::RegExp, Repr::F64);
        let nullish = b.is_nullish(op.clone(), &ty);
        let (absent_bb, present_bb, join_bb) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::If { cond: nullish, then: absent_bb, else_: present_bb });
        b.start(absent_bb);
        let empty = Operand::Const(Const::Str(b.intern("")));
        let rv = b.rt_call("ts_regexp_new", vec![empty, flags.clone()], Ty::RegExp, Repr::F64);
        b.emit(StmtKind::Assign(Place::Local(out), rv));
        b.terminate(Term::Goto(join_bb));
        b.start(present_bb);
        let inner = ty.inner().clone();
        let (urv, ut, ur) = b.convert(RValue::Use(op), ty, repr, &inner, Repr::F64);
        let u = b.materialise(urv, ut.clone(), ur);
        let (rv, _, _) = pattern_to_regexp(b, u, ut, ur, flags, span)?;
        b.emit(StmtKind::Assign(Place::Local(out), rv));
        b.terminate(Term::Goto(join_bb));
        b.start(join_bb);
        return Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::RegExp, Repr::F64));
    }
    match ty.inner() {
        Ty::RegExp => Ok((RValue::Use(op), Ty::RegExp, Repr::F64)),
        Ty::Sum(_) => b.dispatch_members(op, &ty, Ty::RegExp, Repr::F64, span, |b, member_op, member_ty| {
            pattern_to_regexp(b, member_op, member_ty, Repr::F64, flags.clone(), span)
        }),
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
            let (srv, _, _) = b.convert(RValue::Use(op), ty, repr, &Ty::Str, Repr::F64);
            let pat = b.materialise(srv, Ty::Str, Repr::F64);
            let rv = b.rt_call("ts_regexp_new", vec![pat, flags], Ty::RegExp, Repr::F64);
            Ok((rv, Ty::RegExp, Repr::F64))
        }
        _ => {
            let pat = b.to_string_op(op, &ty, repr, span)?;
            let rv = b.rt_call("ts_regexp_new", vec![pat, flags], Ty::RegExp, Repr::F64);
            Ok((rv, Ty::RegExp, Repr::F64))
        }
    }
}

/// `String.prototype.{match, matchAll, search}` for string, `RegExp`,
/// `string | RegExp`, or omitted patterns.
///
/// Compiles `new RegExp(pattern, flags)` at run time for strings and passes
/// `TsRegExp*` values through directly, matching Node.
pub fn pattern<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let name = cx.name().to_string();
    let recv = cx.receiver(b)?;
    let arg_expr = cx.call.arguments.first().and_then(|a| a.as_expression());
    let recv = b.snapshot(recv, &Ty::Str, Repr::F64, b.rest_impure(std::iter::once(arg_expr)));
    let flags = Operand::Const(Const::Str(b.intern(if name == "matchAll" { "g" } else { "" })));
    let rx_rv = match arg_expr {
        Some(arg) => {
            let (rv, t, r) = b.expr(arg)?;
            let op = b.materialise(rv, t.clone(), r);
            pattern_to_regexp(b, op, t, r, flags, arg.span())?.0
        }
        None => {
            let empty = Operand::Const(Const::Str(b.intern("")));
            b.rt_call("ts_regexp_new", vec![empty, flags], Ty::RegExp, Repr::F64)
        }
    };
    let rx = b.materialise(rx_rv, Ty::RegExp, Repr::F64);
    let fnref = Operand::Const(Const::Undef);
    match name.as_str() {
        "search" => {
            let rv = b.rt_call("ts_re_search", vec![recv, fnref, rx], Ty::Num, Repr::F64);
            Ok(b.convert(rv, Ty::Num, Repr::F64, &cx.ty, cx.repr))
        }
        "matchAll" => {
            b.runtime_array(&Ty::MatchResult, "matchAll", cx.span)?;
            let rv = b.rt_call(
                "ts_re_match_iter",
                vec![
                    recv,
                    fnref,
                    rx,
                    Operand::Const(Const::Int(0)),
                    Operand::Const(Const::Undef),
                ],
                cx.ty.clone(),
                cx.repr,
            );
            Ok((rv, cx.ty, cx.repr))
        }
        "match" => {
            b.runtime_array(&Ty::Str, "match", cx.span)?;
            let rv = b.rt_call("ts_re_match_dyn", vec![recv, rx], cx.ty.clone(), cx.repr);
            Ok((rv, cx.ty, cx.repr))
        }
        other => err(b.file, cx.span, format!("unexpected string pattern method `{other}`")),
    }
}

fn split_with_rx<'a>(
    b: &mut Builder<'a>,
    recv: Operand,
    rx: Operand,
    limit: Operand,
    has_limit: bool,
    arr_ty: Ty,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    b.runtime_array(&Ty::Str, "split", span)?;
    let fnref = Operand::Const(Const::Undef);
    let rv = b.rt_call("ts_re_split", vec![recv, fnref, rx], arr_ty.clone(), Repr::F64);
    if !has_limit {
        return Ok((rv, arr_ty, Repr::F64));
    }
    let res = b.materialise(rv, arr_ty.clone(), Repr::F64);
    let out = b.temp(arr_ty.clone(), Repr::F64);
    let apply = b.into_temp(
        RValue::Binary(BinOp::Ge, limit.clone(), Operand::Const(Const::F64(0.0f64.to_bits()))),
        Ty::Bool,
        Repr::Int,
    );
    let (cut_bb, keep_bb, join_bb) = (b.fresh(), b.fresh(), b.fresh());
    b.terminate(Term::If { cond: apply, then: cut_bb, else_: keep_bb });
    b.start(cut_bb);
    let sliced = b.rt_call(
        "ts_array_slice",
        vec![
            res.clone(),
            Operand::Const(Const::F64(0.0f64.to_bits())),
            limit,
            Operand::Const(Const::Bool(true)),
        ],
        arr_ty.clone(),
        Repr::F64,
    );
    b.emit(StmtKind::Assign(Place::Local(out), sliced));
    b.terminate(Term::Goto(join_bb));
    b.start(keep_bb);
    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(res)));
    b.terminate(Term::Goto(join_bb));
    b.start(join_bb);
    Ok((RValue::Use(Operand::Copy(Place::Local(out))), arr_ty, Repr::F64))
}

/// `String.prototype.split(separator, limit?)` accepting `string`, `RegExp`,
/// or `string | RegExp`.
pub fn split<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(pat_expr) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`split` needs a separator");
    };
    let limit_expr = cx.call.arguments.get(1).and_then(|a| a.as_expression());
    let recv = b.snapshot(
        recv,
        &Ty::Str,
        Repr::F64,
        b.rest_impure([Some(pat_expr), limit_expr].into_iter()),
    );
    let (prv, pty, pr) = b.expr(pat_expr)?;
    let pat = b.materialise(prv, pty.clone(), pr);
    let pat = b.snapshot(pat, &pty, pr, b.rest_impure(std::iter::once(limit_expr)));
    let (limit, has_limit) = match limit_expr {
        None => (Operand::Const(Const::F64((-1.0f64).to_bits())), false),
        Some(le) => {
            let (lrv, lty, lr) = b.expr(le)?;
            if matches!(lty.inner(), Ty::Undef | Ty::Void) {
                let _ = b.materialise(lrv, lty, lr);
                (Operand::Const(Const::F64((-1.0f64).to_bits())), false)
            } else if lty.is_opt() {
                let lop = b.materialise(lrv, lty.clone(), lr);
                let lim_out = b.temp(Ty::Num, Repr::F64);
                let absent = b.is_nullish(lop.clone(), &lty);
                let (none_bb, some_bb, join_bb) = (b.fresh(), b.fresh(), b.fresh());
                b.terminate(Term::If { cond: absent, then: none_bb, else_: some_bb });
                b.start(none_bb);
                b.emit(StmtKind::Assign(
                    Place::Local(lim_out),
                    RValue::Use(Operand::Const(Const::F64((-1.0f64).to_bits()))),
                ));
                b.terminate(Term::Goto(join_bb));
                b.start(some_bb);
                let (nrv, _, _) = b.convert(RValue::Use(lop), lty, lr, &Ty::Num, Repr::F64);
                b.emit(StmtKind::Assign(Place::Local(lim_out), nrv));
                b.terminate(Term::Goto(join_bb));
                b.start(join_bb);
                (Operand::Copy(Place::Local(lim_out)), true)
            } else {
                let (nrv, nt, nr) = b.convert(lrv, lty, lr, &Ty::Num, Repr::F64);
                (b.materialise(nrv, nt, nr), true)
            }
        }
    };
    let arr_ty = Ty::Array(Arc::new(Ty::Str));
    let (rv, rt, rr) = match pty.inner() {
        Ty::RegExp => split_with_rx(b, recv, pat, limit, has_limit, arr_ty, cx.span)?,
        Ty::Sum(_) => b.dispatch_members(pat, &pty, arr_ty.clone(), Repr::F64, cx.span, |b, member_op, member_ty| {
            match member_ty.inner() {
                Ty::RegExp => split_with_rx(
                    b,
                    recv.clone(),
                    member_op,
                    limit.clone(),
                    has_limit,
                    arr_ty.clone(),
                    cx.span,
                ),
                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Ok((
                    b.rt_call(
                        "ts_str_split",
                        vec![recv.clone(), member_op, limit.clone()],
                        arr_ty.clone(),
                        Repr::F64,
                    ),
                    arr_ty.clone(),
                    Repr::F64,
                )),
                _ => {
                    let (srv, _, _) = b.convert(RValue::Use(member_op), member_ty, Repr::F64, &Ty::Str, Repr::F64);
                    let sep = b.materialise(srv, Ty::Str, Repr::F64);
                    Ok((
                        b.rt_call(
                            "ts_str_split",
                            vec![recv.clone(), sep, limit.clone()],
                            arr_ty.clone(),
                            Repr::F64,
                        ),
                        arr_ty.clone(),
                        Repr::F64,
                    ))
                }
            }
        })?,
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => (
            b.rt_call("ts_str_split", vec![recv, pat, limit], arr_ty.clone(), Repr::F64),
            arr_ty,
            Repr::F64,
        ),
        _ => {
            let (srv, _, _) = b.convert(RValue::Use(pat), pty, pr, &Ty::Str, Repr::F64);
            let sep = b.materialise(srv, Ty::Str, Repr::F64);
            (
                b.rt_call("ts_str_split", vec![recv, sep, limit], arr_ty.clone(), Repr::F64),
                arr_ty,
                Repr::F64,
            )
        }
    };
    Ok(b.convert(rv, rt, rr, &cx.ty, cx.repr))
}

fn replace_with_rx<'a>(
    b: &mut Builder<'a>,
    recv: Operand,
    rx: Operand,
    with: Operand,
    all: bool,
) -> (RValue, Ty, Repr) {
    let global = if all {
        Operand::Const(Const::Bool(true))
    } else {
        let g = b.rt_call("ts_regexp_global", vec![rx.clone()], Ty::Bool, Repr::Int);
        b.into_temp(g, Ty::Bool, Repr::Int)
    };
    let fnref = Operand::Const(Const::Undef);
    let rv = b.rt_call(
        "ts_re_replace",
        vec![
            recv,
            fnref,
            rx,
            Operand::Const(Const::Int(0)),
            with,
            global,
            Operand::Const(Const::Undef),
        ],
        Ty::Str,
        Repr::F64,
    );
    (rv, Ty::Str, Repr::F64)
}

/// `String.prototype.{replace, replaceAll}(searchValue, replaceValue)`
/// accepting `string`, `RegExp`, or `string | RegExp`.
pub fn replace<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let all = cx.name() == "replaceAll";
    let recv = cx.receiver(b)?;
    let Some(pat_expr) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{}` needs a pattern", cx.name()));
    };
    let Some(rep_expr) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{}` needs a replacement", cx.name()));
    };
    let recv = b.snapshot(
        recv,
        &Ty::Str,
        Repr::F64,
        b.rest_impure([Some(pat_expr), Some(rep_expr)].into_iter()),
    );
    let (prv, pty, pr) = b.expr(pat_expr)?;
    let pat = b.materialise(prv, pty.clone(), pr);
    let pat = b.snapshot(pat, &pty, pr, b.rest_impure(std::iter::once(Some(rep_expr))));
    let (rrv, rt, rr) = b.expr_as(rep_expr, &Ty::Str, Repr::F64)?;
    let with = b.materialise(rrv, rt, rr);
    let (rv, out_ty, out_r) = match pty.inner() {
        Ty::RegExp => replace_with_rx(b, recv, pat, with, all),
        Ty::Sum(_) => b.dispatch_members(pat, &pty, Ty::Str, Repr::F64, cx.span, |b, member_op, member_ty| {
            match member_ty.inner() {
                Ty::RegExp => Ok(replace_with_rx(b, recv.clone(), member_op, with.clone(), all)),
                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Ok((
                    b.rt_call(
                        "ts_str_replace",
                        vec![recv.clone(), member_op, with.clone(), Operand::Const(Const::Bool(all))],
                        Ty::Str,
                        Repr::F64,
                    ),
                    Ty::Str,
                    Repr::F64,
                )),
                _ => {
                    let (srv, _, _) = b.convert(RValue::Use(member_op), member_ty, Repr::F64, &Ty::Str, Repr::F64);
                    let from = b.materialise(srv, Ty::Str, Repr::F64);
                    Ok((
                        b.rt_call(
                            "ts_str_replace",
                            vec![recv.clone(), from, with.clone(), Operand::Const(Const::Bool(all))],
                            Ty::Str,
                            Repr::F64,
                        ),
                        Ty::Str,
                        Repr::F64,
                    ))
                }
            }
        })?,
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => (
            b.rt_call(
                "ts_str_replace",
                vec![recv, pat, with, Operand::Const(Const::Bool(all))],
                Ty::Str,
                Repr::F64,
            ),
            Ty::Str,
            Repr::F64,
        ),
        _ => {
            let (srv, _, _) = b.convert(RValue::Use(pat), pty, pr, &Ty::Str, Repr::F64);
            let from = b.materialise(srv, Ty::Str, Repr::F64);
            (
                b.rt_call(
                    "ts_str_replace",
                    vec![recv, from, with, Operand::Const(Const::Bool(all))],
                    Ty::Str,
                    Repr::F64,
                ),
                Ty::Str,
                Repr::F64,
            )
        }
    };
    Ok(b.convert(rv, out_ty, out_r, &cx.ty, cx.repr))
}
