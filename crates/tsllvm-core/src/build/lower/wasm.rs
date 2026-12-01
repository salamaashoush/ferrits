//! `WASI.start`, which is the one member whose argument is a module.
//!
//! Everything else about a wasm module is settled before the builder runs:
//! the functions are IR, the exports are signatures and a call to one is
//! direct. What is left is the entry point, and naming it means naming the
//! module the `import` brought in rather than a value.

use std::sync::Arc;
use super::super::*;
use super::Cx;

/// `wasi.start(m)` and `wasi.initialize(m)`.
///
/// Node takes an `Instance` because it has one; here the module is code, so
/// what the argument names is the specifier and what this emits is a direct
/// call to the export it asks for.
pub fn start<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let want = if cx.name() == "start" { "_start" } else { "_initialize" };
    let recv = cx.receiver(b)?;
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{}` needs the module to run", cx.name()));
    };
    let Some(crate::loader::Dep::Wasm(w)) = b.module_of(arg) else {
        return err(
            b.file,
            cx.span,
            format!("`{}` takes a `.wasm` module imported as a namespace", cx.name()),
        );
    };
    let inst = b.a.wasm[w as usize].clone();
    // A component has no `_start`: what it exports is `wasi:cli/run`, which
    // is what a preview 2 host calls, and `initialize` names a reactor,
    // which a command component is not.
    let sym = match (&inst.entry, inst.wrapper(want)) {
        (Some(_), _) if want == "_start" => inst.run_symbol(),
        (Some(_), _) => {
            return err(b.file, cx.span, format!("{} is a command component, which has a `run` and no `_initialize`", inst.path));
        }
        (None, Some(sym)) => sym,
        (None, None) => return err(b.file, cx.span, format!("{} exports no `{want}`", inst.path)),
    };
    // The state the module runs with, installed before its first instruction.
    let install = b.rt_call("ts_wasi_install", vec![recv], Ty::Void, Repr::F64);
    b.emit(StmtKind::Eval(install));
    let rv = RValue::Call { func: Callee::Static(sym), args: Vec::new() };
    Ok((rv, Ty::Void, Repr::F64))
}

/// `wasi.handle(m, request)`: a component exporting `wasi:http/handler`,
/// handed one of the program's requests and answering a promise of its
/// response.
///
/// The same shape as `start`: the module is named by its specifier and the
/// call goes straight to the driver the reader wrote for the export. The
/// request is an ordinary value, the one argument a WASI member takes.
pub fn handle<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`handle` needs the component and the request");
    };
    let Some(crate::loader::Dep::Wasm(w)) = b.module_of(arg) else {
        return err(b.file, cx.span, "`handle` takes a `.wasm` component imported as a namespace");
    };
    let inst = b.a.wasm[w as usize].clone();
    if !matches!(&inst.entry, Some(e) if e.kind == crate::wasm::EntryKind::Handle) {
        return err(b.file, cx.span, format!("{} exports no `wasi:http/handler`", inst.path));
    }
    let Some(req) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`handle` needs the request to hand the component");
    };
    let (rv, ty, repr) = b.expr(req)?;
    if ty.inner() != &Ty::Request {
        return err(b.file, req.span(), format!("`handle` takes a `Request`; this is a {ty}"));
    }
    let req = b.materialise(rv, ty, repr);
    let install = b.rt_call("ts_wasi_install", vec![recv], Ty::Void, Repr::F64);
    b.emit(StmtKind::Eval(install));
    let rv = RValue::Call { func: Callee::Static(inst.handle_symbol()), args: vec![req] };
    Ok((rv, Ty::Promise(Arc::new(Ty::Response)), Repr::F64))
}
