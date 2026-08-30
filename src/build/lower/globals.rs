//! The global functions: `parseInt`, `isNaN`, `String`, `setTimeout` and the
//! rest of what is callable without naming an object.

use super::super::*;
use super::Cx;


pub fn call<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    match b.global_fn(cx.name(), cx.call, cx.ty.clone(), cx.repr)? {
        Some(out) => Ok(out),
        None => err(b.file, cx.span, format!("`{}` is not supported", cx.name())),
    }
}
