//! `node:ffi`, whose whole cost is paid here.
//!
//! `dlopen` opens the library and resolves every symbol the definitions named,
//! once, and the record it answers holds those addresses. A call through one
//! is an LLVM `call` with the C types the signature gave it, which is the
//! instruction the C would have written; node builds the same call through
//! libffi every time and measures 15.19 ns against a C `dlsym` loop's 1.28.
//!
//! `src/api/ffi.rs::definitions` is the one reading of the literal, and
//! `src/infer/call.rs` is the other half that goes through it.

use super::super::*;
use super::Cx;

/// `dlopen(path, definitions)`.
///
/// One `ts_ffi_open`, then one `ts_ffi_sym` per symbol, then the two records:
/// `{ lib, functions }`, where `functions` holds the addresses. Everything
/// after this is a call through a field.
pub fn dlopen<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(path) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`dlopen` needs a path, or `null` for this image");
    };
    // `null` is the running image, and what the runtime reads for it is the
    // null pointer rather than the singleton a program calls `null`: those are
    // two different addresses here, and handing the singleton over means
    // flattening it as a string.
    let path = if matches!(b.node_ty(path.node_id()).inner(), Ty::Null) {
        Operand::Const(Const::Undef)
    } else {
        let (rv, t, r) = b.expr_as(path, &Ty::Str, Repr::F64)?;
        b.materialise(rv, t, r)
    };
    let lib = b.rt_call("ts_ffi_open", vec![path], Ty::Library, Repr::F64);
    let lib = b.into_temp(lib, Ty::Library, Repr::F64);

    // The node's own type rather than `cx.ty`. The member declares `_`, which
    // is what a result computed by a rule declares, and this one's rule is an
    // arm of `tc_call` rather than a `ret_from`: `api::Ret` deliberately
    // cannot read a nested object literal, and that is the whole of what the
    // definitions are. What the checker worked out is on the call node.
    let ty = b.node_ty(cx.call.node_id());
    let Ty::Shape(outer) = ty.inner() else {
        return err(b.file, cx.span, "`dlopen` answers a record");
    };
    let Some(outer_sh) = b.a.shapes.get(*outer as usize).cloned() else {
        return err(b.file, cx.span, "`dlopen`'s answer has no layout");
    };
    let Some((_, functions_field)) = outer_sh.field("functions") else {
        return err(b.file, cx.span, "`dlopen`'s answer has no `functions`");
    };
    let inner_ty = functions_field.ty.clone();
    let Ty::Shape(inner) = inner_ty.inner() else {
        return err(b.file, cx.span, "`dlopen`'s `functions` is a record");
    };
    let Some(inner_sh) = b.a.shapes.get(*inner as usize).cloned() else {
        return err(b.file, cx.span, "`dlopen`'s `functions` has no layout");
    };

    // One resolve per symbol, in the layout's own order, which is alphabetical
    // and not the order the definitions were written in.
    let mut addresses = Vec::with_capacity(inner_sh.fields.len());
    for f in &inner_sh.fields {
        let name = b.intern(&f.name);
        let rv = b.rt_call(
            "ts_ffi_sym",
            vec![lib.clone(), Operand::Const(Const::Str(name))],
            f.ty.clone(),
            Repr::F64,
        );
        addresses.push(b.into_temp(rv, f.ty.clone(), Repr::F64));
    }
    let present = if inner_sh.fields.len() >= 32 {
        u32::MAX
    } else {
        (1u32 << inner_sh.fields.len()) - 1
    };
    let functions = b.into_temp(
        RValue::Object { shape: *inner, fields: addresses, present, spread: Vec::new() },
        inner_ty,
        Repr::F64,
    );

    // `{ functions, lib }` in layout order, which is alphabetical.
    let fields = match (outer_sh.field("functions"), outer_sh.field("lib")) {
        (Some((0, _)), Some((1, _))) => vec![functions, lib],
        (Some((1, _)), Some((0, _))) => vec![lib, functions],
        _ => return err(b.file, cx.span, "`dlopen`'s answer has the wrong layout"),
    };
    Ok((
        RValue::Object { shape: *outer, fields, present: 0b11, spread: Vec::new() },
        ty,
        Repr::F64,
    ))
}

/// A call through one of those addresses.
///
/// The signature travels on the value, so this is the arguments converted to
/// the C types it names and one `call`. There is nothing else: no cif, no
/// trampoline, and no per-argument shim.
pub fn call<'a>(
    b: &mut Builder<'a>,
    c: &'a CallExpression<'a>,
    ptr: Operand,
    sig: &crate::ty::ForeignSig,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    if c.arguments.len() != sig.params.len() {
        return err(
            b.file,
            span,
            format!(
                "`{}` takes {} argument(s) and was given {}",
                sig.symbol,
                sig.params.len(),
                c.arguments.len()
            ),
        );
    }
    let mut args = Vec::with_capacity(sig.params.len());
    for (i, ct) in sig.params.iter().enumerate() {
        let Some(e) = c.arguments.get(i).and_then(|a| a.as_expression()) else {
            return err(b.file, span, format!("`{}` takes values, not a spread", sig.symbol));
        };
        let want = ct.ts();
        // The C type's own machine form, so an `int32` argument is an integer
        // here too and the loop around the call keeps its counter in a
        // register rather than converting one every iteration.
        let (rv, t, r) = b.expr_as(e, &want, ct.repr())?;
        let v = b.materialise(rv, t, r);
        // A `bigint` is a limb array here and a machine word there, which is
        // the one argument that is not already the bits the call wants. The
        // three C types that cross as one go through the same unwrap a
        // `BigInt64Array` store does.
        args.push(if bigint_shaped(*ct) {
            let rv = b.rt_call("ts_bigint_to_i64_wrap", vec![v], Ty::Num, Repr::Int);
            b.into_temp(rv, Ty::Num, Repr::Int)
        } else {
            v
        });
    }
    let func = Callee::Foreign { ptr, sig: Box::new(sig.clone()) };
    // The raw answer, at the width and representation the C type crosses as,
    // and then whatever this compiler holds it in. Only the 64-bit widths
    // differ: they arrive as a machine word and a `bigint` here is a limb
    // array, so one is boxed into the other.
    if bigint_shaped(sig.ret) {
        let raw = b.into_temp(RValue::Call { func, args }, Ty::Num, Repr::Int);
        let rv = b.rt_call("ts_bigint_from_i64", vec![raw], Ty::BigInt, Repr::F64);
        return Ok((rv, Ty::BigInt, Repr::F64));
    }
    let ret = sig.ret.ts();
    Ok((RValue::Call { func, args }, ret, sig.ret.repr()))
}

/// Whether this C type crosses as a `bigint`.
///
/// Node's own rule and not a choice here: `noop()` returning a `long` answers
/// `42n` there, because a 64-bit integer is not a value a double holds.
fn bigint_shaped(ct: crate::ty::CType) -> bool {
    matches!(ct, crate::ty::CType::I64 | crate::ty::CType::U64 | crate::ty::CType::Pointer)
}
