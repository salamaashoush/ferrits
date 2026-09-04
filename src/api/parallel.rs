//! `tsllvm:parallel`: a map, a loop and a reduction that run on every core.
//!
//! Node has nothing like this, so it takes this project's own prefix. What it
//! replaces is `benchmarks/threads/map.ts`, which is thirty lines to say "map
//! this array eight ways": a second file, `workerData` wiring, slot numbers
//! handed out by `postMessage`, and a message count to know when it is done.
//! That is not an API, it is a protocol the programmer implements each time.
//!
//! **The callback is a thread entry point, and there is no second file.** The
//! compiler already turns a worker's module top level into a body of its own;
//! a callback's body is the same trick one rung smaller. `lower::parallel`
//! writes a kernel per call site whose loop calls the lifted lambda directly,
//! so LLVM inlines it and vectorises the result, and what reaches the runtime
//! is a function pointer and a range. There is no `postMessage`, no message
//! loop and no file for the programmer to write.
//!
//! **The pool is persistent.** `new Worker` is 0.14 ms, which is fine once and
//! ruinous per call: a `parMap` over a one-millisecond workload cannot afford
//! eight of them. `runtime/parallel.c` starts one thread per core on the first
//! call and parks them on a condition variable in between, and carries no
//! `Flag::LOOP`, a call having nothing left in flight when it returns.
//!
//! **The split is static.** rayon splits recursively and pays a `join` per
//! level because it cannot know the work is uniform. A `parMap` over a typed
//! array is uniform by construction, so slice `k` of `W` is arithmetic: no
//! deque, no stealing, no atomic per element.
//!
//! **What a body may capture is checked while compiling.** The environment
//! layout is known, so the rule is that it captures nothing counted: a number,
//! a boolean and a typed array are what several threads may read at once, and
//! anything else is a compile error naming the variable. That is the `Send`
//! question restricted to one closure's environment, which is far smaller than
//! "which values are shared" and needs no whole-program field graph.

use super::*;

members! {
    "tsllvm:parallel" {
        // The array in, a new array of the same width out. Its element type
        // is the argument's, so `parMap` over an `Int32Array` answers one:
        // a rule rather than a written type, because a member has one
        // signature and there are thirteen widths.
        fn parMap(_, (Fn(Num) -> Num)) -> _ from map_ty =
            Lower::Custom(crate::build::lower::parallel::map);
        // The general one, and the only one that needs no array at all: it
        // hands the body an index and the body indexes whatever it captured.
        fn parFor(Num, Num, (Fn(Num) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::parallel::each);
        // A fold whose combining step has to be associative, because the
        // slices are folded independently and their partials folded after.
        // That is rayon's `reduce` and not JavaScript's `reduce`, and the name
        // is different for exactly that reason.
        fn parReduce(_, Num, (Fn(Num, Num) -> Num)) -> Num =
            Lower::Custom(crate::build::lower::parallel::reduce);
        // How many ways a call splits, which is this machine's thread count or
        // whatever `TSLLVM_PAR_THREADS` says. A program that wants to size
        // something per slice needs it, and a program that does not never
        // starts the pool by asking.
        fn width() -> Num = Lower::Rt("ts_par_width", &[]);
    }
}

/// A `parMap` answers an array of the same width as the one it was given.
///
/// The element type is a number at every width this compiler has, so what the
/// rule carries is the width rather than a type the signature could not spell.
fn map_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().map(Ty::inner) {
        Some(Ty::TypedArray(p)) => Ok(Ty::TypedArray(*p)),
        Some(other) => Err(format!(
            "`parMap` needs a typed array, and this is a `{other}`: the slices are \
             ranges of one allocation, which is what lets several threads write it \
             at once without a lock"
        )),
        None => Err("`parMap` needs an array and a function of one element".into()),
    }
}
