//! `node:querystring`'s writer.
//!
//! The same split `JSON.stringify` makes and for the same reason: an object
//! written at the call has a layout the compiler owns and the runtime has
//! never been told, so the fields are appended one call each; a `Record`'s
//! names are only known while it runs, so that one goes over whole.

use super::super::*;
use super::Cx;

/// The separator and the equals sign, which are node's second and third
/// arguments and are the null pointer where they were left off.
fn separators<'a>(b: &mut Builder<'a>, cx: &Cx<'a>) -> R<(Operand, Operand)> {
    let mut out = Vec::new();
    for i in 1..3 {
        out.push(match cx.call.arguments.get(i).and_then(|a| a.as_expression()) {
            Some(e) => {
                let (rv, t, r) = b.expr(e)?;
                b.materialise(rv, t, r)
            }
            None => Operand::Const(Const::Undef),
        });
    }
    Ok((out[0].clone(), out[1].clone()))
}

pub fn stringify<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`querystring.stringify` needs the object to write");
    };
    let (rv, t, r) = b.expr(e)?;
    let obj = b.materialise(rv, t.clone(), r);
    let (sep, eq) = separators(b, &cx)?;

    if let Ty::Dict(vt) = t.inner() {
        let helper = match &**vt {
            Ty::Unknown => "ts_qs_stringify",
            Ty::Str => "ts_qs_stringify_str",
            other => {
                return err(
                    b.file,
                    cx.span,
                    format!(
                        "`querystring.stringify` writes a `Record` of strings or of \
                         what a `parse` answered, and this one holds a `{other}`"
                    ),
                )
            }
        };
        let rv = b.rt_call(helper, vec![obj, sep, eq], Ty::Str, cx.repr);
        return Ok((rv, Ty::Str, cx.repr));
    }

    let Ty::Shape(i) = t.inner() else {
        return err(
            b.file,
            cx.span,
            format!("`querystring.stringify` takes an object and this is a `{t}`"),
        );
    };
    b.declared_only("`querystring.stringify`", *i, cx.span)?;
    let owner = FieldOwner::Shape(*i);
    let shape = b.a.shapes[*i as usize].clone();
    let Some(base) = obj.local() else {
        return err(b.file, cx.span, "`querystring.stringify` needs the object in a local");
    };
    let w = b.rt_call("ts_qs_begin", vec![sep, eq], Ty::Undef, Repr::F64);
    let w = b.into_temp(w, Ty::Undef, Repr::F64);
    // The order is the object's own, which is the order the fields were
    // written: node walks `Object.keys` and that is what it answers.
    for (index, f) in shape.fields.iter().enumerate() {
        let key = b.intern(&f.name);
        let key = Operand::Const(Const::Str(key));
        let place = Place::Field { base, index: index as u32, owner: owner.clone() };
        let ty = f.ty.clone();
        let repr = f.repr;
        let v = b.into_temp(RValue::Load(place), ty.clone(), repr);
        let (helper, args) = match ty.inner() {
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => ("ts_qs_str", vec![w.clone(), key, v]),
            // The helper takes a double whichever representation the field
            // chose, so an integer field is widened here rather than the
            // runtime being handed two shapes of the same argument.
            Ty::Num => {
                let (rv, t, r) = b.convert(RValue::Use(v), ty.clone(), repr, &Ty::Num, Repr::F64);
                let v = b.into_temp(rv, t, r);
                ("ts_qs_num", vec![w.clone(), key, v])
            }
            Ty::Bool | Ty::BoolLit(_) => ("ts_qs_bool", vec![w.clone(), key, v]),
            Ty::Array(el) => match &**el {
                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                    ("ts_qs_arr_str", vec![w.clone(), key, v])
                }
                Ty::Num => {
                    let helper = match b.a.elem_repr(el) {
                        Repr::Int => "ts_qs_arr_i64",
                        _ => "ts_qs_arr_f64",
                    };
                    (helper, vec![w.clone(), key, v])
                }
                other => {
                    return err(
                        b.file,
                        cx.span,
                        format!(
                            "`querystring.stringify` writes an array of strings or of \
                             numbers, and `{}` holds a `{other}`",
                            f.name
                        ),
                    )
                }
            },
            // What node writes for a value it has no spelling for: the name,
            // the equals sign, and nothing after it.
            Ty::Null | Ty::Undef | Ty::Void => ("ts_qs_empty", vec![w.clone(), key]),
            other => {
                return err(
                    b.file,
                    cx.span,
                    format!(
                        "`querystring.stringify` writes a string, a number, a boolean \
                         or an array of the first two, and `{}` is a `{other}`",
                        f.name
                    ),
                )
            }
        };
        let call = b.rt_call(helper, args, Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(call));
    }
    let out = b.rt_call("ts_qs_end", vec![w], Ty::Str, cx.repr);
    Ok((out, Ty::Str, cx.repr))
}
