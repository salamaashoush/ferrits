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

/// The path a library is opened by.
///
/// `null` is the running image, and what the runtime reads for it is the null
/// pointer rather than the singleton a program calls `null`: those are two
/// different addresses here, and handing the singleton over means flattening
/// it as a string.
pub fn path_of<'a>(b: &mut Builder<'a>, e: &'a Expression<'a>) -> R<Operand> {
    if matches!(b.node_ty(e.node_id()).inner(), Ty::Null) {
        return Ok(Operand::Const(Const::Undef));
    }
    let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
    Ok(b.materialise(rv, t, r))
}

/// `dlopen(path, definitions)`.
///
/// One `ts_ffi_open`, then one `ts_ffi_sym` per symbol, then the two records:
/// `{ lib, functions }`, where `functions` holds the addresses. Everything
/// after this is a call through a field.
pub fn dlopen<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(path) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`dlopen` needs a path, or `null` for this image");
    };
    let path = path_of(b, path)?;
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
        addresses.push(resolve(b, &lib, &f.name, &f.ty));
    }
    let present = if inner_sh.fields.len() >= 32 {
        u32::MAX
    } else {
        (1u32 << inner_sh.fields.len()) - 1
    };
    let functions = b.into_temp(
        RValue::Object { shape: *inner, fields: addresses, present, spread: Vec::new(), on_stack: false },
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
        RValue::Object { shape: *outer, fields, present: 0b11, spread: Vec::new(), on_stack: false },
        ty,
        Repr::F64,
    ))
}

/// `lib.getFunctions(definitions)`, which is `dlopen`'s record without the
/// open: the handle already exists and this resolves into it.
pub fn get_functions<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let lib = cx.receiver(b)?;
    let ty = b.node_ty(cx.call.node_id());
    let Ty::Shape(shape) = ty.inner() else {
        return err(b.file, cx.span, "`getFunctions` answers a record");
    };
    let Some(sh) = b.a.shapes.get(*shape as usize).cloned() else {
        return err(b.file, cx.span, "`getFunctions`'s answer has no layout");
    };
    let mut addresses = Vec::with_capacity(sh.fields.len());
    for f in &sh.fields {
        addresses.push(resolve(b, &lib, &f.name, &f.ty));
    }
    let present =
        if sh.fields.len() >= 32 { u32::MAX } else { (1u32 << sh.fields.len()) - 1 };
    Ok((
        RValue::Object { shape: *shape, fields: addresses, present, spread: Vec::new(), on_stack: false },
        ty,
        Repr::F64,
    ))
}

/// `lib.getFunction(name, signature)`, which is one of those.
pub fn get_function<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let lib = cx.receiver(b)?;
    let ty = b.node_ty(cx.call.node_id());
    let Ty::Foreign(sig) = ty.inner() else {
        return err(b.file, cx.span, "`getFunction` answers a C function");
    };
    let symbol = sig.symbol.clone();
    Ok((RValue::Use(resolve(b, &lib, &symbol, &ty)), ty, Repr::F64))
}

/// `lib.getSymbol(name)` and `ffi.dlsym(lib, name)`, which answer the address
/// itself rather than something to call: what crosses is a `bigint`, the same
/// as any other `pointer`.
pub fn get_symbol<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let lib = cx.receiver(b)?;
    address(b, cx, lib, 0)
}

pub fn dlsym<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`dlsym` needs a library");
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Library, Repr::F64)?;
    let lib = b.materialise(rv, t, r);
    address(b, cx, lib, 1)
}

fn address<'a>(
    b: &mut Builder<'a>,
    cx: Cx<'a>,
    lib: Operand,
    at: usize,
) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.get(at).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{}` needs a symbol to resolve", cx.name()));
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
    let name = b.materialise(rv, t, r);
    let raw = b.rt_call("ts_ffi_addr", vec![lib, name], Ty::Num, Repr::Int);
    let raw = b.into_temp(raw, Ty::Num, Repr::Int);
    let rv = b.rt_call("ts_bigint_from_i64", vec![raw], Ty::BigInt, Repr::F64);
    Ok((rv, Ty::BigInt, Repr::F64))
}

/// One `dlsym`, typed as the C function the signature named.
fn resolve<'a>(b: &mut Builder<'a>, lib: &Operand, name: &str, ty: &Ty) -> Operand {
    let sym = b.intern(name);
    let rv = b.rt_call(
        "ts_ffi_sym",
        vec![lib.clone(), Operand::Const(Const::Str(sym))],
        ty.clone(),
        Repr::F64,
    );
    b.into_temp(rv, ty.clone(), Repr::F64)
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
        // A `pointer` may be null and the other two 64-bit widths may not, so
        // the first goes through the helper that answers the singleton for a
        // zero address and the other two straight into a `bigint`.
        let ty = sig.ret.ts_ret();
        let helper = if sig.ret == crate::ty::CType::Pointer {
            "ts_ffi_ptr_value"
        } else {
            "ts_bigint_from_i64"
        };
        let rv = b.rt_call(helper, vec![raw], ty.clone(), Repr::F64);
        return Ok((rv, ty, Repr::F64));
    }
    let ret = sig.ret.ts_ret();
    Ok((RValue::Call { func, args }, ret, sig.ret.repr()))
}

/// Whether this C type crosses as a `bigint`.
///
/// Node's own rule and not a choice here: `noop()` returning a `long` answers
/// `42n` there, because a 64-bit integer is not a value a double holds.
fn bigint_shaped(ct: crate::ty::CType) -> bool {
    matches!(ct, crate::ty::CType::I64 | crate::ty::CType::U64 | crate::ty::CType::Pointer)
}

/// The address a `get*`, `set*` or `to*` reads through, which is a `bigint`
/// and crosses as the machine word inside it.
fn addr_of<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, at: usize) -> R<Operand> {
    let Some(e) = cx.call.arguments.get(at).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{}` needs an address", cx.name()));
    };
    let (rv, t, r) = b.expr_as(e, &Ty::BigInt, Repr::F64)?;
    let v = b.materialise(rv, t, r);
    let rv = b.rt_call("ts_bigint_to_i64_wrap", vec![v], Ty::Num, Repr::Int);
    Ok(b.into_temp(rv, Ty::Num, Repr::Int))
}

fn num_arg<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, at: usize, or: f64) -> R<Operand> {
    match cx.call.arguments.get(at).and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
            Ok(b.materialise(rv, t, r))
        }
        None => Ok(Operand::Const(Const::F64(or.to_bits()))),
    }
}

/// Which width and which sign the member's own name says, and what a value of
/// it crosses as.
fn width(name: &str) -> Option<(&'static str, Ty, Repr)> {
    Some(match name.trim_start_matches("get").trim_start_matches("set") {
        "Int8" => ("i8", Ty::Num, Repr::F64),
        "Uint8" => ("u8", Ty::Num, Repr::F64),
        "Int16" => ("i16", Ty::Num, Repr::F64),
        "Uint16" => ("u16", Ty::Num, Repr::F64),
        "Int32" => ("i32", Ty::Num, Repr::F64),
        "Uint32" => ("u32", Ty::Num, Repr::F64),
        "Int64" => ("i64", Ty::BigInt, Repr::F64),
        "Uint64" => ("u64", Ty::BigInt, Repr::F64),
        "Float32" => ("f32", Ty::Num, Repr::F64),
        "Float64" => ("f64", Ty::Num, Repr::F64),
        _ => return None,
    })
}

/// `ffi.getInt32(address, offset)` and its nine siblings.
pub fn peek<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some((w, ty, repr)) = width(cx.name()) else {
        return err(b.file, cx.span, format!("`{}` is not one of the accessors", cx.name()));
    };
    let at = addr_of(b, &cx, 0)?;
    let off = num_arg(b, &cx, 1, 0.0)?;
    let helper: &'static str = Box::leak(format!("ts_ffi_get_{w}").into_boxed_str());
    if ty == Ty::BigInt {
        // A 64-bit width answers a machine word, and a `bigint` here is a limb
        // array: the same box a column read builds.
        let raw = b.rt_call(helper, vec![at, off], Ty::Num, Repr::Int);
        let raw = b.into_temp(raw, Ty::Num, Repr::Int);
        let rv = b.rt_call("ts_bigint_from_i64", vec![raw], Ty::BigInt, Repr::F64);
        return Ok((rv, Ty::BigInt, Repr::F64));
    }
    let rv = b.rt_call(helper, vec![at, off], ty.clone(), repr);
    Ok((rv, ty, repr))
}

/// `ffi.setInt32(address, offset, value)` and its nine siblings.
pub fn poke<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some((w, ty, _)) = width(cx.name()) else {
        return err(b.file, cx.span, format!("`{}` is not one of the accessors", cx.name()));
    };
    let at = addr_of(b, &cx, 0)?;
    let off = num_arg(b, &cx, 1, 0.0)?;
    let Some(e) = cx.call.arguments.get(2).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{}` needs a value to write", cx.name()));
    };
    let value = if ty == Ty::BigInt {
        let (rv, t, r) = b.expr_as(e, &Ty::BigInt, Repr::F64)?;
        let v = b.materialise(rv, t, r);
        let rv = b.rt_call("ts_bigint_to_i64_wrap", vec![v], Ty::Num, Repr::Int);
        b.into_temp(rv, Ty::Num, Repr::Int)
    } else {
        let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
        b.materialise(rv, t, r)
    };
    let helper: &'static str = Box::leak(format!("ts_ffi_set_{w}").into_boxed_str());
    let rv = b.rt_call(helper, vec![at, off, value], Ty::Void, Repr::Int);
    Ok((rv, Ty::Void, Repr::Int))
}

/// `ffi.toArrayBuffer(address, length)` and `ffi.toBuffer`.
pub fn to_bytes<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let at = addr_of(b, &cx, 0)?;
    let len = num_arg(b, &cx, 1, 0.0)?;
    let ty = if cx.name() == "toBuffer" {
        Ty::TypedArray(crate::ty::Prim::U8B)
    } else {
        Ty::ArrayBuffer
    };
    let rv = b.rt_call("ts_ffi_to_bytes", vec![at, len], ty.clone(), Repr::F64);
    Ok((rv, ty, Repr::F64))
}

/// `ffi.toString(address[, length])`, which reads to the NUL where no length
/// is given, exactly as node does.
pub fn to_string<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let at = addr_of(b, &cx, 0)?;
    let ty = Ty::Str.opt_with(crate::ty::Nullish::NULL);
    let rv = b.rt_call("ts_ffi_to_string", vec![at], ty.clone(), Repr::F64);
    Ok((rv, ty, Repr::F64))
}

/// `ffi.exportBuffer(bytes, address, length)` and its two siblings.
pub fn export_bytes<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{}` needs something to write", cx.name()));
    };
    let want = if cx.name() == "exportArrayBuffer" {
        Ty::ArrayBuffer
    } else {
        Ty::TypedArray(crate::ty::Prim::U8)
    };
    let (rv, t, r) = b.expr_as(e, &want, Repr::F64)?;
    let bytes = b.materialise(rv, t, r);
    let at = addr_of(b, &cx, 1)?;
    let len = num_arg(b, &cx, 2, 0.0)?;
    let rv = b.rt_call("ts_ffi_export_bytes", vec![bytes, at, len], Ty::Void, Repr::Int);
    Ok((rv, Ty::Void, Repr::Int))
}

/// `ffi.exportString(string, address, length)`, which writes the terminator
/// too: that is what makes the result something C's own string functions read.
pub fn export_string<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`exportString` needs a string to write");
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
    let text = b.materialise(rv, t, r);
    if let Some(e) = cx.call.arguments.get(3).and_then(|a| a.as_expression())
        && !matches!(e.without_parentheses(), Expression::StringLiteral(s) if
                     matches!(s.value.as_str(), "utf8" | "utf-8")) {
            return err(
                b.file,
                cx.span,
                "`exportString` writes UTF-8; an encoding this runtime does not hold a \
                 string in cannot be written out of one",
            );
        }
    let at = addr_of(b, &cx, 1)?;
    let len = num_arg(b, &cx, 2, 0.0)?;
    let rv = b.rt_call("ts_ffi_export_string", vec![text, at, len], Ty::Void, Repr::Int);
    Ok((rv, Ty::Void, Repr::Int))
}

/// `lib.registerCallback(fn, signature)`.
///
/// The pool for this signature is emitted once and shared, and registering is
/// taking the next free slot in it: the address that comes back is a thunk the
/// compiler wrote, which knows its own index and reads the closure out of it.
pub fn register_callback<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let _ = cx.receiver(b)?;
    let Some((e, defs)) = crate::api::ffi::callback_parts(cx.call) else {
        return err(b.file, cx.span, "`registerCallback` needs a function and a signature");
    };
    let sig = match defs {
        Some(defs) => match crate::api::ffi::one_signature("callback", defs) {
            Ok(sig) => sig,
            Err(why) => return err(b.file, cx.span, why),
        },
        None => crate::ty::ForeignSig {
            params: Vec::new(),
            ret: crate::ty::CType::Void,
            symbol: "callback".into(),
        },
    };
    let (rv, t, r) = b.expr(e)?;
    let closure = b.materialise(rv, t, r);
    // The registration outlives the statement that made it and C holds a bare
    // address into it: `unregisterCallback` is what gives it back.
    let dup = b.rt_call("ts_obj_dup", vec![closure.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(dup));
    // Typed as the signature it is the pool for: an address, pointer-shaped
    // and not counted, and the one type that says which thunks these are.
    let pool_ty = Ty::Foreign(Box::new(sig.clone()));
    let pool = b.into_temp(RValue::FfiPool(Box::new(sig)), pool_ty, Repr::F64);
    let raw = b.rt_call("ts_ffi_register", vec![pool, closure], Ty::Num, Repr::Int);
    let raw = b.into_temp(raw, Ty::Num, Repr::Int);
    let rv = b.rt_call("ts_bigint_from_i64", vec![raw], Ty::BigInt, Repr::F64);
    Ok((rv, Ty::BigInt, Repr::F64))
}

/// `lib.unregisterCallback(address)`, which frees the slot and lets go of the
/// closure.
///
/// Which pool the address belongs to is not written at the call, so
/// every pool this program has is asked; there are at most a handful.
pub fn unregister_callback<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let _ = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`unregisterCallback` needs an address");
    };
    let (rv, t, r) = b.expr_as(e, &Ty::BigInt, Repr::F64)?;
    let v = b.materialise(rv, t, r);
    let addr = b.rt_call("ts_bigint_to_i64_wrap", vec![v], Ty::Num, Repr::Int);
    let addr = b.into_temp(addr, Ty::Num, Repr::Int);
    // The signature is not written here, so the pool is the one every
    // registration in this program shares: `ts_ffi_unregister` answers nothing
    // for an address it does not hold, which is what makes asking safe.
    let sig = crate::ty::ForeignSig {
        params: Vec::new(),
        ret: crate::ty::CType::Void,
        symbol: "callback".into(),
    };
    let pool_ty = Ty::Foreign(Box::new(sig.clone()));
    let pool = b.into_temp(RValue::FfiPool(Box::new(sig)), pool_ty, Repr::F64);
    let rv = b.rt_call("ts_ffi_unregister", vec![pool, addr], Ty::Void, Repr::Int);
    Ok((rv, Ty::Void, Repr::Int))
}
