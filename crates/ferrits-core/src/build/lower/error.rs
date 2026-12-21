//! `Error`'s statics.

use super::super::*;
use super::Cx;

/// `Error.isError(v)`, which the checker has already answered.
///
/// node reads a brand off the value, because a program there can hold one from
/// another realm or an object whose prototype is `Error.prototype` and which is
/// not an error. Neither exists here: every value has a type, and an error is a
/// class descending from `Error`. So this folds to a constant and there is
/// nothing left of the test at run time, which is the same trade
/// `util.types`'s predicates make.
///
/// The argument is still evaluated. `Error.isError(f())` has to call `f`.
pub fn is_error<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let at = match cx.call.arguments.first().and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, t, r) = b.expr(e)?;
            let _ = b.materialise(rv, t.clone(), r);
            t
        }
        None => Ty::Undef,
    };
    let answer = match at.inner() {
        Ty::Class(name) => crate::infer::Infer::derives_from(b.a, name, "Error"),
        _ => false,
    };
    Ok((RValue::Use(Operand::Const(Const::Bool(answer))), Ty::Bool, Repr::Int))
}

/// `Error.captureStackTrace(targetObject, constructorOpt?)`.
///
/// ferrits compiles away JavaScript frames so an `Error`'s stack is its
/// formatted header (`Name: message` or `Name`). For an `Error` instance whose
/// layout carries a `stack` slot (because the program writes `.stack`), this
/// stores the formatted header there; otherwise `Error.prototype.stack`'s
/// getter already produces the header. For any other object or record carrying
/// a `stack` property, it formats the header from `name`/`message` (defaulting
/// to `"Error"`) and writes it.
pub fn capture_stack_trace<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(arg0) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`Error.captureStackTrace` needs a target object");
    };
    let (rv, ty, repr) = b.expr(arg0)?;
    let target = b.materialise(rv, ty.clone(), repr);
    // Evaluate optional `constructorOpt` for side effects.
    if let Some(arg1) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
        let (crv, ct, cr) = b.expr(arg1)?;
        let _ = b.materialise(crv, ct, cr);
    }
    match ty.inner().clone() {
        Ty::Class(cname) if crate::infer::Infer::derives_from(b.a, &cname, "Error") => {
            if let Some((idx, field)) = b.a.classes.get(&cname).and_then(|c| c.field("stack")).map(|(i, f)| (i, f.clone())) {
                let header = b.rt_call("ts_error_to_str", vec![target.clone()], Ty::Str, Repr::F64);
                let (cv, ct, cr) = b.convert(header, Ty::Str, Repr::F64, &field.ty, field.repr);
                let val = b.materialise(cv, ct, cr);
                if let Some(base) = target.local() {
                    b.emit(StmtKind::Assign(
                        Place::Field { base, index: idx as u32, owner: FieldOwner::Class(cname) },
                        RValue::Use(val),
                    ));
                }
            }
            Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
        }
        Ty::Class(cname) => {
            if let Some((idx, field)) = b.a.classes.get(&cname).and_then(|c| c.field("stack")).map(|(i, f)| (i, f.clone()))
                && matches!(field.ty.inner(), Ty::Str | Ty::Unknown | Ty::Any)
            {
                let header = format_object_header(b, &target, &ty, cx.span)?;
                let (cv, ct, cr) = b.convert(RValue::Use(header), Ty::Str, Repr::F64, &field.ty, field.repr);
                let val = b.materialise(cv, ct, cr);
                if let Some(base) = target.local() {
                    b.emit(StmtKind::Assign(
                        Place::Field { base, index: idx as u32, owner: FieldOwner::Class(cname) },
                        RValue::Use(val),
                    ));
                }
            }
            Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
        }
        Ty::Shape(shape) => {
            if let Some((idx, field)) = b.a.shapes[shape as usize].field("stack").map(|(i, f)| (i, f.clone()))
                && matches!(field.ty.inner(), Ty::Str | Ty::Unknown | Ty::Any)
            {
                let header = format_object_header(b, &target, &ty, cx.span)?;
                let (cv, ct, cr) = b.convert(RValue::Use(header), Ty::Str, Repr::F64, &field.ty, field.repr);
                let val = b.materialise(cv, ct, cr);
                if let Some(base) = target.local() {
                    b.emit(StmtKind::Assign(
                        Place::Field { base, index: idx as u32, owner: FieldOwner::Shape(shape) },
                        RValue::Use(val),
                    ));
                }
            }
            Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
        }
        Ty::Dict(vty) => {
            if Ty::Str.assignable_to(&vty) {
                let header = Operand::Const(Const::Str(b.intern("Error")));
                let (cv, ct, cr) = b.convert(RValue::Use(header), Ty::Str, Repr::F64, &vty, Repr::F64);
                let val = b.materialise(cv, ct, cr);
                let key = Operand::Const(Const::Str(b.intern("stack")));
                b.dict_set_at(target, key, val, &vty);
            }
            Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
        }
        Ty::Unknown | Ty::Any | Ty::Iface(_) => {
            Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
        }
        other => err(
            b.file,
            cx.span,
            format!("`Error.captureStackTrace` takes an object, not a `{other}`"),
        ),
    }
}

/// Format `name` / `message` off a non-`Error` target object using
/// `ts_error_format`, defaulting to `"Error"` when neither is present.
fn format_object_header<'a>(
    b: &mut Builder<'a>,
    target: &Operand,
    ty: &Ty,
    span: Span,
) -> R<Operand> {
    let read_str_field = |b: &mut Builder<'a>, field_name: &str| -> R<Operand> {
        if let Some((rv, ft, fr)) = b.named_field_value(target, ty, field_name, span)?
            && matches!(ft.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
        {
            let v = b.materialise(rv, ft.clone(), fr);
            let (cv, ct, cr) = b.convert(RValue::Use(v), ft, fr, &Ty::Str.opt(), Repr::F64);
            return Ok(b.materialise(cv, ct, cr));
        }
        Ok(Operand::Const(Const::Undef))
    };
    let name = read_str_field(b, "name")?;
    let msg = read_str_field(b, "message")?;
    let rv = b.rt_call("ts_error_format", vec![name, msg], Ty::Str, Repr::F64);
    Ok(b.materialise(rv, Ty::Str, Repr::F64))
}
