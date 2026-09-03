//! Reading a member off an object a Node-API addon made.
//!
//! Everything else about this boundary is emitted in `src/emit.rs`, because a
//! wrapper is written as IR and never goes through the MIR. This is the one
//! half that does: a member read is written where the program writes it, so it
//! is an expression like any other and the MIR carries it.
//!
//! What it costs is a call. napi-rs declares an accessor for every field of a
//! `#[napi]` class, so `result.program` is the addon's own getter running, and
//! no arrangement here makes it a load. What the declaration buys is that the
//! call is direct and the conversion is decided while compiling.

use super::super::*;

/// `obj.prop` where `obj` is an addon's object.
///
/// A scope of its own, because this is not inside a wrapper: the handles the
/// getter takes are released when the read finishes, and what survives is
/// whatever the conversion built out of them.
pub fn member<'a>(
    b: &mut Builder<'a>,
    obj: Operand,
    class: &str,
    prop: &str,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let own = b.a.addon_classes.clone();
    let ci = b.a.classes.get(class).cloned();
    let declared = ci
        .as_ref()
        .and_then(|ci| ci.getters.get(prop).map(|g| g.ret.clone()))
        .or_else(|| ci.as_ref().and_then(|ci| ci.field(prop).map(|(_, f)| f.ty.clone())));
    let Some(declared) = declared else {
        return err(b.file, span, format!("`{class}` has no property `{prop}`"));
    };
    let ty = crate::infer::decl::addon_ty(&declared, &own);
    let repr = if ty.is_num() { Repr::F64 } else { Repr::Int };

    let mark = b.rt_call("ts_napi_scope_open", vec![], Ty::Num, Repr::Int);
    let mark = b.into_temp(mark, Ty::Num, Repr::Int);
    // A handle is a pointer the scope owns and nothing here counts, which is
    // what `Ty::Undef` holds: `json.rs` carries its writer the same way.
    let handle = b.rt_call("ts_napi_handle", vec![obj], Ty::Undef, Repr::F64);
    let handle = b.into_temp(handle, Ty::Undef, Repr::F64);
    let name = b.intern(prop);
    let got = b.rt_call(
        "ts_napi_get_of",
        vec![handle, Operand::Const(Const::Str(name)), mark.clone()],
        Ty::Undef,
        Repr::F64,
    );
    let got = b.into_temp(got, Ty::Undef, Repr::F64);
    // The conversion is the same walk a wrapper's answer takes, so it is
    // written once: `RValue::NapiFrom` carries the type and `emit` reads it.
    let value = b.into_temp(
        RValue::NapiFrom(Box::new((got, ty.clone(), repr, mark.clone()))),
        ty.clone(),
        repr,
    );
    let close = b.rt_call("ts_napi_scope_close", vec![mark], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(close));
    Ok((RValue::Use(value), ty, repr))
}
