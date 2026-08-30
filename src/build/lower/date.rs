//! `Date`.

use super::super::*;
use super::Cx;


/// `Date.now`, which is the clock rather than an instant, so it answers a
/// number and never allocates one.
pub fn now<'a>(b: &mut Builder<'a>, _cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let rv = b.rt_call("ts_now_ms", vec![], Ty::Num, Repr::Int);
    Ok((rv, Ty::Num, Repr::Int))
}
