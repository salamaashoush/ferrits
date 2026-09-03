//! `Atomics`, which is a threading model rather than a member list.
//!
//! Every count here is thread-local and the encoding's negative half is
//! designed and not implemented, which `ROADMAP.md` records under what is not
//! built. So none of this can be built before threads are, and the operations
//! below would each be a lie on one thread: `Atomics.add` on a
//! `SharedArrayBuffer` nothing else can see is `+=` with extra words.
//!
//! `pause` is the exception in kind and is still not built. It is a hint to
//! the processor inside a spin loop and needs no threads to be correct, doing
//! nothing being a valid implementation of it. What it needs is a
//! `SharedArrayBuffer` for the loop to be spinning on, and that is the part
//! that does not exist.
//!
//! Declared so the surface is one list. A program reaching one of these is
//! told which member it is waiting on rather than that `Atomics` is not a
//! name, which is the difference between a gap and a typo.

use super::*;

members! {
    "Atomics" {
        fn add(_, Num, Num) -> Num = Lower::Todo;
        fn and(_, Num, Num) -> Num = Lower::Todo;
        fn compareExchange(_, Num, Num, Num) -> Num = Lower::Todo;
        fn exchange(_, Num, Num) -> Num = Lower::Todo;
        fn isLockFree(Num) -> Bool = Lower::Todo;
        fn load(_, Num) -> Num = Lower::Todo;
        fn or(_, Num, Num) -> Num = Lower::Todo;
        fn store(_, Num, Num) -> Num = Lower::Todo;
        fn sub(_, Num, Num) -> Num = Lower::Todo;
        fn wait(_, Num, Num) -> Str = Lower::Todo;
        fn waitAsync(_, Num, Num) -> Str = Lower::Todo;
        fn notify(_, Num, Num) -> Num = Lower::Todo;
        fn xor(_, Num, Num) -> Num = Lower::Todo;
        // ES2027, and the one member here that is built. A pause is advisory
        // on every machine the runtime targets, so having no other thread to
        // yield to makes it cheap rather than wrong. `Have(0)` is whether an
        // argument was written at all, which a default cannot stand in for:
        // `pause(undefined)` is allowed and `pause(NaN)` is a `TypeError`.
        opt0 pause(Num) -> Void =
            Lower::Rt("ts_atomics_pause", &[AtOr(0, F(0.0)), Have(0)]);
    }
}
