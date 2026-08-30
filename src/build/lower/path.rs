//! `node:path`.

use super::super::*;
use super::Cx;


/// `join` and `resolve`, which take any number of segments, so they are packed
/// into an array the runtime walks rather than an argument per position.
pub fn join<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let sig = cx.member.sig(&Ty::Void);
    let n = cx.call.arguments.len();
    let params = vec![Ty::Str; n];
    let reprs = vec![Repr::F64; n];
    let args = b.args_as(cx.call, &params, &reprs)?;
    let arr = b.into_temp(
        RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items: args },
        Ty::Array(Box::new(Ty::Str)),
        Repr::F64,
    );
    let ret = sig.ret;
    let rv = b.rt_call("ts_path_join", vec![arr], ret.clone(), cx.repr);
    Ok((rv, ret, cx.repr))
}
