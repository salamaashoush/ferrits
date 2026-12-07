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

/// `String.prototype.{match, matchAll, search}` for string/omitted patterns.
///
/// Compiles `new RegExp(pattern, flags)` at run time and delegates to the
/// dynamic regex matcher, matching Node.
pub fn pattern<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let name = cx.name().to_string();
    let recv = cx.receiver(b)?;
    let pat = match cx.call.arguments.first().and_then(|a| a.as_expression()) {
        Some(arg) => {
            let (rv, t, r) = b.expr(arg)?;
            let op = b.materialise(rv, t.clone(), r);
            if matches!(t.inner(), Ty::Undef | Ty::Void) {
                Operand::Const(Const::Str(b.intern("")))
            } else {
                b.to_string_op(op, &t, r, arg.span())?
            }
        }
        None => Operand::Const(Const::Str(b.intern(""))),
    };
    let flags = Operand::Const(Const::Str(b.intern(if name == "matchAll" { "g" } else { "" })));
    let rx_rv = b.rt_call("ts_regexp_new", vec![pat, flags], Ty::RegExp, Repr::F64);
    let rx = b.materialise(rx_rv, Ty::RegExp, Repr::F64);
    let fnref = Operand::Const(Const::Undef);
    let rv = match name.as_str() {
        "search" => b.rt_call("ts_re_search", vec![recv, fnref, rx], cx.ty.clone(), cx.repr),
        "matchAll" => {
            b.runtime_array(&Ty::MatchResult, "matchAll", cx.span)?;
            b.rt_call(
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
            )
        }
        "match" => {
            b.runtime_array(&Ty::Str, "match", cx.span)?;
            b.rt_call("ts_re_match_dyn", vec![recv, rx], cx.ty.clone(), cx.repr)
        }
        other => return err(b.file, cx.span, format!("unexpected string pattern method `{other}`")),
    };
    Ok((rv, cx.ty, cx.repr))
}
