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
        // The optional third is `{ minLen }`, the smallest slice worth
        // making. It is on the four that take a body, which are the ones whose
        // cost per element a program knows and this compiler does not; the
        // folds' steps are arithmetic and the default is right for them.
        opt2 parMap(_, (Fn(Num) -> Num), _) -> _ hint map_params from map_ty =
            Lower::Custom(crate::build::lower::parallel::map);
        // The general one, and the only one that needs no array at all: it
        // hands the body an index and the body indexes whatever it captured.
        opt3 parFor(Num, Num, (Fn(Num) -> Void), _) -> Void =
            Lower::Custom(crate::build::lower::parallel::each);
        // A fold whose combining step has to be associative, because the
        // slices are folded independently and their partials folded after.
        // That is rayon's `reduce` and not JavaScript's `reduce`, and the name
        // is different for exactly that reason.
        opt3 parReduce(_, Num, (Fn(Num, Num) -> Num), _) -> Num =
            Lower::Custom(crate::build::lower::parallel::reduce);
        // The folds. Each is `parReduce` with its step built in, which is
        // what lets the kernel be arithmetic rather than a call per element:
        // there is no closure to inline and no environment to read.
        //
        // A floating-point sum is not associative, so this answers what a
        // pairwise sum answers rather than what a left fold does, and which
        // pairs it made follows the pool's width. `parMin` and `parMax` have
        // no such question, `min` and `max` being associative exactly.
        fn parSum(_) -> Num = Lower::Custom(crate::build::lower::parallel::fold);
        fn parMin(_) -> Num = Lower::Custom(crate::build::lower::parallel::fold);
        fn parMax(_) -> Num = Lower::Custom(crate::build::lower::parallel::fold);

        // A sort, in place and numeric, which is `TypedArray.prototype.sort`'s
        // order rather than an ordinary array's string one. rayon's
        // `par_sort` is the same primitive and the shape is `join`'s: two
        // halves sorted at once and merged, with the merge the only new code.
        //
        // No comparator, for the reason the sequential one has none: it would
        // be a call per comparison inside a loop the runtime owns, and the
        // body would be a parallel one besides. Saying so beats sorting by the
        // wrong order.
        fn parSort(_) -> _ from sort_ty =
            Lower::Custom(crate::build::lower::parallel::sort);

        // The predicates. `parAny` and `parAll` stop the moment the answer is
        // settled, which they may because a boolean does not depend on which
        // slice settled it; `parCount` and `parFindIndex` cannot and do not.
        //
        // `parFindIndex` answers the *lowest* index the predicate holds at,
        // which is rayon's `find_first` rather than its `find_any`: the second
        // is faster and answers a schedule, and an index a program prints has
        // to be the same twice.
        fn parCount(_, (Fn(Num) -> Bool)) -> Num =
            Lower::Custom(crate::build::lower::parallel::fold);
        fn parAny(_, (Fn(Num) -> Bool)) -> Bool =
            Lower::Custom(crate::build::lower::parallel::fold);
        fn parAll(_, (Fn(Num) -> Bool)) -> Bool =
            Lower::Custom(crate::build::lower::parallel::fold);
        fn parFindIndex(_, (Fn(Num) -> Bool)) -> Num =
            Lower::Custom(crate::build::lower::parallel::fold);

        // The elements a predicate holds at, in the order they were in. That
        // order is what makes it two passes rather than one: a slice cannot
        // know where its own output begins until every slice before it has
        // counted, so the first pass counts and the second writes. rayon's
        // `filter().collect()` is the same two passes for the same reason.
        opt2 parFilter(_, (Fn(Num) -> Bool), _) -> _ from map_ty =
            Lower::Custom(crate::build::lower::parallel::filter);

        // Two pieces of work at once, which is the fork-join primitive
        // everything else here could have been written on top of. Its answer
        // is a tuple of what the two bodies answer, which a signature cannot
        // spell and a rule over the arguments can.
        fn join(_, _) -> _ from join_ty = Lower::Custom(crate::build::lower::parallel::join);
        // A number of tasks not known while compiling. The scope owns them and
        // leaving it waits, which is `taskGroup` one layer down: that one is
        // concurrency on one thread and this one is parallelism.
        fn scope((Fn(ParScope) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::parallel::scope);

        // The pool's shape, settled before it starts. Every key is optional
        // and what is left out keeps its default: this machine's thread count,
        // the system stack size, and no name.
        //
        // There is no second pool, and that is the one piece of rayon's
        // control this does not have. A `ThreadPool` object with threads of
        // its own matters where a library and its host each want one, and it
        // costs a deque table, a wake and a "which pool is this thread in" per
        // pool. One pool and a width is what a program needs.
        fn configure(_) -> Void = Lower::Custom(crate::build::lower::parallel::configure);
        // How many ways a call splits, which is this machine's thread count or
        // whatever `TSLLVM_PAR_THREADS` says. A program that wants to size
        // something per slice needs it, and a program that does not never
        // starts the pool by asking.
        fn width() -> Num = Lower::Rt("ts_par_width", &[]);
    }

    // What `scope` hands its body. `spawn` is the only thing that may be done
    // with one, and it may not outlive the body: the scope is closed on the way
    // out, which is what makes leaving it wait.
    "ParScope.prototype" {
        fn spawn((Fn() -> Void)) -> Void =
            Lower::Custom(crate::build::lower::parallel::spawn);
    }
}

/// The tuple `join` answers: what its two bodies answer, in order.
///
/// A member has one signature and these two do not have to agree, so the pair
/// is a rule over the arguments rather than something the table could write.
fn join_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let ret = |i: usize| match r.args().get(i).map(Ty::inner) {
        Some(Ty::Fn(f)) => Ok(f.ret.clone()),
        _ => Err(format!(
            "`join`'s {} argument has to be a function of no arguments, written at the call",
            if i == 0 { "first" } else { "second" }
        )),
    };
    let (a, b) = (ret(0)?, ret(1)?);
    Ok(Ty::Tuple(vec![a, b]))
}

/// A `parMap` answers an array of the same width as the one it was given.
///
/// The element type is a number at every width this compiler has, so what the
/// rule carries is the width rather than a type the signature could not spell.
/// What a `parMap` body is handed and what it answers, which is what the array
/// holds rather than what the declaration could write.
///
/// A module function has no receiver, so the declared `(number) => number` is
/// the only thing an unannotated lambda could infer from and is wrong for
/// every array that is not a typed one. `map_ty` still validates the call;
/// this only decides what the body infers.
fn map_params(args: &[Ty]) -> Vec<Ty> {
    let elem = match args.first().map(Ty::inner) {
        Some(Ty::Array(e)) => (**e).clone(),
        _ => Ty::Num,
    };
    vec![
        Ty::Undef,
        Ty::Fn(Box::new(crate::ty::FnTy::new(vec![elem.clone()], elem))),
    ]
}

/// `parSort` answers what it was given, which is the array it sorted in place.
fn sort_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().map(Ty::inner) {
        Some(Ty::TypedArray(p)) => Ok(Ty::TypedArray(*p)),
        Some(other) => Err(format!(
            "`parSort` needs a typed array, and this is a `{other}`: the merge writes \
             ranges of one allocation, which is what lets several threads run at once \
             without a lock"
        )),
        None => Err("`parSort` needs an array".into()),
    }
}

fn map_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().map(Ty::inner) {
        Some(Ty::TypedArray(p)) => Ok(Ty::TypedArray(*p)),
        // An ordinary array whose elements are counted, whose kernel reads and
        // writes pointers and counts either side rather than converting to a
        // double and back. A `string[]` and nothing else so far: what makes it
        // sound is that the array is handed to the threads before the pool is
        // woken, so every count of an element is atomic from then on.
        Some(Ty::Array(e)) if matches!(e.inner(), Ty::Str) => {
            Ok(Ty::Array(Box::new((**e).clone())))
        }
        Some(other) => Err(format!(
            "`parMap` needs a typed array or a `string[]`, and this is a `{other}`: the \
             slices are ranges of one allocation, which is what lets several threads \
             write it at once without a lock"
        )),
        None => Err("`parMap` needs an array and a function of one element".into()),
    }
}
