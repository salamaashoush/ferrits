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

/// The handle scope one read or one call takes, reused where the read before
/// it closed one in the same block.
///
/// Two calls around one is what a member read costs, and consecutive reads off
/// the same object are what a program actually writes:
/// `console.log(r.errors.length, r.comments.length)` opened and closed twice
/// for no reason.
///
/// The test is the block and nothing else. Ordinary statements in between are
/// no obstacle: what a close releases is handles, and what a read leaves
/// behind is a value this compiler holds, so the second read's cells simply
/// sit above the first's and one close takes both runs. Control flow is where
/// it stops, and the block is what says so: a branch, a loop edge or a join
/// all leave `cur` somewhere else, and then a fresh scope is opened.
fn scope_open<'a>(b: &mut Builder<'a>) -> Operand {
    if let Some((mark, blk, at)) = b.napi_scope.clone() {
        if blk == b.cur && at >= 1 && b.body.block(b.cur).stmts.len() >= at {
            // Statements are only ever appended to a block, so the close is
            // still where it was written.
            b.body.block(b.cur).stmts.remove(at - 1);
            b.napi_scope = None;
            return mark;
        }
    }
    let mark = b.rt_call("ts_napi_scope_open", vec![], Ty::Num, Repr::Int);
    b.into_temp(mark, Ty::Num, Repr::Int)
}

/// The close, and the note that lets the next read take it back out again.
fn scope_close<'a>(b: &mut Builder<'a>, mark: Operand) {
    let close = b.rt_call("ts_napi_scope_close", vec![mark.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(close));
    // Nothing was written where the block is already dead, so there would be
    // no close to take back out.
    if b.dead {
        b.napi_scope = None;
        return;
    }
    let at = b.body.block(b.cur).stmts.len();
    b.napi_scope = Some((mark, b.cur, at));
}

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

    let mark = scope_open(b);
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
    scope_close(b, mark);
    Ok((RValue::Use(value), ty, repr))
}

/// `obj.method(args)` where `obj` is an addon's object.
///
/// The same scope a member read opens, with the arguments converted into it
/// and the receiver handed over as `this`. `RValue::NapiInto` carries each
/// conversion the way `NapiFrom` carries the answer's: written by `emit`,
/// because it is the same walk a wrapper's arguments take.
pub fn method<'a>(
    b: &mut Builder<'a>,
    obj: Operand,
    class: &str,
    prop: &str,
    c: &'a CallExpression<'a>,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let own = b.a.addon_classes.clone();
    let Some(mut sig) = b.a.classes.get(class).and_then(|ci| ci.methods.get(prop)).cloned() else {
        return err(b.file, span, format!("`{class}` has no method `{prop}`"));
    };
    for p in sig.params.iter_mut() {
        *p = crate::infer::decl::addon_ty(p, &own);
    }
    sig.ret = crate::infer::decl::addon_ty(&sig.ret, &own);

    let mark = scope_open(b);
    let recv = b.rt_call("ts_napi_handle", vec![obj], Ty::Undef, Repr::F64);
    let recv = b.into_temp(recv, Ty::Undef, Repr::F64);
    let name = b.intern(prop);
    let fnv = b.rt_call(
        "ts_napi_get_of",
        vec![recv.clone(), Operand::Const(Const::Str(name)), mark.clone()],
        Ty::Undef,
        Repr::F64,
    );
    let fnv = b.into_temp(fnv, Ty::Undef, Repr::F64);

    // Each argument as a handle in this scope, converted by what the
    // declaration said its type is.
    let mut handles = Vec::with_capacity(sig.params.len());
    for (i, want) in sig.params.iter().enumerate() {
        let Some(e) = c.arguments.get(i).and_then(|a| a.as_expression()) else {
            // A parameter the call left off, which the declaration made
            // optional: `undefined` is what node hands the addon for one.
            let u = b.rt_call("ts_napi_undefined", vec![], Ty::Undef, Repr::F64);
            handles.push(b.into_temp(u, Ty::Undef, Repr::F64));
            continue;
        };
        let repr = if want.is_num() { Repr::F64 } else { Repr::Int };
        let (rv, t, r) = b.expr_as(e, want, repr)?;
        let v = b.materialise(rv, t, r);
        let h = b.into_temp(
            RValue::NapiInto(Box::new((v, want.clone(), repr))),
            Ty::Undef,
            Repr::F64,
        );
        handles.push(h);
    }

    let repr = if sig.ret.is_num() { Repr::F64 } else { Repr::Int };
    let out = b.into_temp(
        RValue::NapiCall(Box::new((fnv, recv, handles, mark.clone()))),
        Ty::Undef,
        Repr::F64,
    );
    let void = matches!(sig.ret.inner(), Ty::Void | Ty::Undef);
    let value = if void {
        None
    } else {
        Some(b.into_temp(
            RValue::NapiFrom(Box::new((out, sig.ret.clone(), repr, mark.clone()))),
            sig.ret.clone(),
            repr,
        ))
    };
    scope_close(b, mark);
    match value {
        Some(v) => Ok((RValue::Use(v), sig.ret, repr)),
        None => Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int)),
    }
}

/// `new C(...)` where `C` is a class an addon declared.
///
/// The class value is a property of that addon's exports, resolved through the
/// same object a wrapper resolves an export from. `RValue::NapiExports` names
/// the global the emitter wrote for it, which nothing else in the MIR can.
pub fn construct<'a>(
    b: &mut Builder<'a>,
    class: &str,
    n: &'a NewExpression<'a>,
) -> R<(RValue, Ty, Repr)> {
    let own = b.a.addon_classes.clone();
    let Some(addon) = own.get(class).copied() else {
        return err(b.file, n.span, format!("`{class}` is not an addon's class"));
    };
    let params: Vec<Ty> = b
        .a
        .classes
        .get(class)
        .and_then(|ci| ci.ctor.clone())
        .unwrap_or_default()
        .iter()
        .map(|p| crate::infer::decl::addon_ty(p, &own))
        .collect();

    let mark = scope_open(b);
    let exports = b.into_temp(RValue::NapiExports(addon), Ty::Undef, Repr::F64);
    let name = b.intern(class);
    let cls = b.rt_call(
        "ts_napi_get_of",
        vec![exports, Operand::Const(Const::Str(name)), mark.clone()],
        Ty::Undef,
        Repr::F64,
    );
    let cls = b.into_temp(cls, Ty::Undef, Repr::F64);

    let mut handles = Vec::with_capacity(params.len());
    for (i, want) in params.iter().enumerate() {
        let Some(e) = n.arguments.get(i).and_then(|a| a.as_expression()) else {
            let u = b.rt_call("ts_napi_undefined", vec![], Ty::Undef, Repr::F64);
            handles.push(b.into_temp(u, Ty::Undef, Repr::F64));
            continue;
        };
        let repr = if want.is_num() { Repr::F64 } else { Repr::Int };
        let (rv, t, r) = b.expr_as(e, want, repr)?;
        let v = b.materialise(rv, t, r);
        handles.push(b.into_temp(
            RValue::NapiInto(Box::new((v, want.clone(), repr))),
            Ty::Undef,
            Repr::F64,
        ));
    }

    let made = b.into_temp(
        RValue::NapiNew(Box::new((cls, handles, mark.clone()))),
        Ty::Undef,
        Repr::F64,
    );
    let ty = Ty::Addon(class.to_string());
    let value = b.into_temp(
        RValue::NapiFrom(Box::new((made, ty.clone(), Repr::Int, mark.clone()))),
        ty.clone(),
        Repr::Int,
    );
    scope_close(b, mark);
    Ok((RValue::Use(value), ty, Repr::Int))
}
