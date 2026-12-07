//! `Atomics`: the operations on memory another thread can see.
//!
//! Which width and signedness an element has is decided while compiling, so
//! every member here is `Custom`: the receiver of an atomic operation is its
//! *first argument* rather than a receiver, and its type is what says whether
//! this is an `i32` or a `u8` and whether it is an integer view at all. A
//! float view or a `Uint8ClampedArray` is a compile error naming the type,
//! where an engine raises a `TypeError` at the call.
//!
//! The array need not be over a `SharedArrayBuffer`. Node has allowed an
//! ordinary typed array since ES2020 and so does this: what an atomic
//! operation is on one thread is a load and a store nobody could have seen
//! part-way through, which is what it says on a shared one too.
//!
//! `pause` is the one member that needs no other thread. It is a hint to the
//! processor inside a spin loop, and doing nothing is a valid implementation
//! of it.

use std::sync::Arc;
use super::*;

fn wait_async_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let val = r.intern_sum(vec![Ty::Str, Ty::Promise(Arc::new(Ty::Str))]);
    let shape = r.intern_shape(vec![
        crate::infer::Field {
            optional: false,
            name: "async".into(),
            ty: Ty::Bool,
            repr: crate::ty::Repr::Int,
        },
        crate::infer::Field {
            optional: false,
            name: "value".into(),
            ty: val,
            repr: crate::ty::Repr::F64,
        },
    ]);
    Ok(Ty::Shape(shape))
}

members! {
    "Atomics" {
        // The six read-modify-writes, which differ only in the builtin they
        // reach and share one lowering and one helper. Each answers the value
        // that was there before it.
        fn add(_, Num, Num) -> Num = Lower::Custom(crate::build::lower::atomics::rmw);
        fn and(_, Num, Num) -> Num = Lower::Custom(crate::build::lower::atomics::rmw);
        fn or(_, Num, Num) -> Num = Lower::Custom(crate::build::lower::atomics::rmw);
        fn sub(_, Num, Num) -> Num = Lower::Custom(crate::build::lower::atomics::rmw);
        fn xor(_, Num, Num) -> Num = Lower::Custom(crate::build::lower::atomics::rmw);
        fn exchange(_, Num, Num) -> Num = Lower::Custom(crate::build::lower::atomics::rmw);

        fn load(_, Num) -> Num = Lower::Custom(crate::build::lower::atomics::load);
        // Answers what was written rather than what was there, which is the
        // one operation on this surface that does not report the old value.
        fn store(_, Num, Num) -> Num = Lower::Custom(crate::build::lower::atomics::store);
        fn compareExchange(_, Num, Num, Num) -> Num =
            Lower::Custom(crate::build::lower::atomics::compare_exchange);

        // One, two, four and eight bytes, on every machine this runtime
        // targets and in node. The argument is a size rather than a view, so
        // it needs no element type and is an ordinary call.
        fn isLockFree(Num) -> Bool = Lower::Rt("ts_atomics_is_lock_free", &[At(0)]);

        // The parking pair. `wait` blocks whichever thread calls it, the main
        // one included, which is what node 26 does: the restriction it used to
        // carry is gone. It answers `"ok"`, `"not-equal"` or `"timed-out"`.
        opt2 wait(_, Num, Num, Num) -> Str = Lower::Custom(crate::build::lower::atomics::wait);
        opt1 notify(_, Num, Num) -> Num = Lower::Custom(crate::build::lower::atomics::notify);

        opt2 waitAsync(_, Num, Num, Num) -> _ from wait_async_ty =
            Lower::Custom(crate::build::lower::atomics::wait_async);

        // ES2027, and the one member here that needs no memory at all.
        // `Have(0)` is whether an argument was written, which a default cannot
        // stand in for: `pause(undefined)` is allowed and `pause(NaN)` is a
        // `TypeError`.
        opt0 pause(Num) -> Void =
            Lower::Rt("ts_atomics_pause", &[AtOr(0, F(0.0)), Have(0)]);
    }
}
