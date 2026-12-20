//! `ferrits:parallel`: a map, a loop and a reduction that run on every core.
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

use std::sync::Arc;
use super::*;

members! {
    "ferrits:parallel" {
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
        opt3 parReduce(_, Num, (Fn(Num, Num) -> Num), _) -> _ hint reduce_params from reduce_ty =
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
        // A comparator is the second argument and is a parallel body like any
        // other: what it costs is a call per comparison, which is what a
        // `qsort` costs and is why the *numeric* sort beside it does not have
        // one. What is sorted with one is the array's *indices*, which is what
        // lets one sort serve a width and a pointer both.
        opt1 parSort(_, (Fn(Num, Num) -> Num)) -> _ hint sort_params from sort_ty =
            Lower::Custom(crate::build::lower::parallel::sort);

        // The predicates. `parAny` and `parAll` stop the moment the answer is
        // settled, which they may because a boolean does not depend on which
        // slice settled it; `parCount` and `parFindIndex` cannot and do not.
        //
        // `parFindIndex` answers the *lowest* index the predicate holds at,
        // which is rayon's `find_first` rather than its `find_any`: the second
        // is faster and answers a schedule, and an index a program prints has
        // to be the same twice.
        fn parCount(_, (Fn(Num) -> Bool)) -> _ hint pred_params from count_ty =
            Lower::Custom(crate::build::lower::parallel::fold);
        fn parAny(_, (Fn(Num) -> Bool)) -> _ hint pred_params from any_ty =
            Lower::Custom(crate::build::lower::parallel::fold);
        fn parAll(_, (Fn(Num) -> Bool)) -> _ hint pred_params from all_ty =
            Lower::Custom(crate::build::lower::parallel::fold);
        fn parFindIndex(_, (Fn(Num) -> Bool)) -> _ hint pred_params from find_index_ty =
            Lower::Custom(crate::build::lower::parallel::fold);

        // The elements a predicate holds at, in the order they were in. That
        // order is what makes it two passes rather than one: a slice cannot
        // know where its own output begins until every slice before it has
        // counted, so the first pass counts and the second writes. rayon's
        // `filter().collect()` is the same two passes for the same reason.
        opt2 parFilter(_, (Fn(Num) -> Bool), _) -> _ hint pred_params from filter_ty =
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
        // whatever `FERRITS_PAR_THREADS` says. A program that wants to size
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
    Ok(Ty::tuple(vec![a, b]))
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
fn map_params(args: &[Ty], _: &[Ty], _: Option<&Ty>) -> Vec<Ty> {
    // `Never` is how a hint says the return is the body's to decide, which is
    // what `map` on an array already uses it for. A typed array's `parMap`
    // answers the width it was given and a counted one answers whatever the
    // body does, and only the second of those is a type the hint could name.
    vec![Ty::Undef, cb(elem_of_arg(args), Ty::Never)]
}

/// The same for the four whose body answers a `boolean` rather than an
/// element: the parameter follows the array and the answer does not.
fn pred_params(args: &[Ty], _: &[Ty], _: Option<&Ty>) -> Vec<Ty> {
    vec![Ty::Undef, cb(elem_of_arg(args), Ty::Bool)]
}

/// And for `parReduce`, whose step takes two of the element and answers one.
fn reduce_params(args: &[Ty], _: &[Ty], _: Option<&Ty>) -> Vec<Ty> {
    let e = elem_of_arg(args);
    vec![
        Ty::Undef,
        Ty::Undef,
        Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![e.clone(), e.clone()], e))),
    ]
}

fn cb(param: Ty, ret: Ty) -> Ty {
    Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![param], ret)))
}

/// What the array at argument zero holds, or a `number` where it is a width.
fn elem_of_arg(args: &[Ty]) -> Ty {
    match args.first().map(Ty::inner) {
        Some(Ty::Array(e)) => (**e).clone(),
        _ => Ty::Num,
    }
}

/// `parSort` answers what it was given, which is the array it sorted in place.
fn sort_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let with_cmp = r.args().len() > 1;
    match r.args().first().map(Ty::inner) {
        Some(Ty::TypedArray(p)) => Ok(Ty::TypedArray(*p)),
        // An ordinary array needs an order, there being none the runtime has
        // of its own: numeric is what a typed array's `sort` answers with no
        // comparator, and `["b", "a"]` is not a numeric question.
        Some(Ty::Array(e)) if with_cmp => Ok(Ty::Array(Arc::new((**e).clone()))),
        Some(Ty::Array(_)) => Err(
            "`parSort` with no comparator orders numerically, which is what a typed array's \
             own `sort` does and is the only order the runtime has. An ordinary array needs \
             one written out"
                .into(),
        ),
        Some(other) => Err(format!(
            "`parSort` needs an array, and this is a `{other}`: the merge writes ranges of \
             one allocation, which is what lets several threads run at once without a lock"
        )),
        None => Err("`parSort` needs an array".into()),
    }
}

/// The comparator's parameters, which are two of the element.
fn sort_params(args: &[Ty], _: &[Ty], _: Option<&Ty>) -> Vec<Ty> {
    let e = elem_of_arg(args);
    vec![
        Ty::Undef,
        Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![e.clone(), e], Ty::Num))),
    ]
}

/// `parFilter` answers the array it was given, filtered: its element type is
/// the input's, the predicate deciding which elements rather than what they
/// become.
fn filter_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().map(Ty::inner) {
        Some(Ty::TypedArray(p)) => Ok(Ty::TypedArray(*p)),
        Some(Ty::Array(e)) => Ok(Ty::Array(Arc::new((**e).clone()))),
        Some(other) => Err(format!(
            "`parFilter` needs an array, and this is a `{other}`: the slices are ranges of \
             one allocation, which is what lets several threads write it at once without \
             a lock"
        )),
        None => Err("`parFilter` needs an array and a predicate".into()),
    }
}

/// `parReduce` answers what its step answers, which is the element type for a
/// counted array and a `number` for a width.
fn reduce_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().map(Ty::inner) {
        Some(Ty::TypedArray(_)) => Ok(Ty::Num),
        Some(Ty::Array(e)) => Ok((**e).clone()),
        Some(other) => Err(format!(
            "`parReduce` needs an array, and this is a `{other}`: the slices are folded \
             independently and their partials folded after"
        )),
        None => Err("`parReduce` needs an array, an identity and a combining step".into()),
    }
}

/// The four whose body is a predicate over the element.
///
/// Their result is a constant, so a rule looks redundant. What it is for is
/// the parameters: a hint is only read where a rule is, because a member with
/// no rule checks its arguments against what the table declared, and what the
/// table can declare for a callback over an array is `(number) => boolean`.
/// That is right for a width and wrong for every counted array.
fn pred_over(r: &mut dyn Ret, what: &str, ret: Ty) -> Result<Ty, String> {
    match r.args().first().map(Ty::inner) {
        Some(Ty::TypedArray(_) | Ty::Array(_)) => Ok(ret),
        Some(other) => Err(format!(
            "`{what}` needs an array, and this is a `{other}`: the slices are ranges of one \
             allocation, which is what lets several threads read it at once without a lock"
        )),
        None => Err(format!("`{what}` needs an array and a predicate")),
    }
}

fn count_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    pred_over(r, "parCount", Ty::Num)
}

fn any_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    pred_over(r, "parAny", Ty::Bool)
}

fn all_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    pred_over(r, "parAll", Ty::Bool)
}

fn find_index_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    pred_over(r, "parFindIndex", Ty::Num)
}

fn map_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    // What the body answers rather than what the array holds: a `parMap` over
    // a counted array may change the element type, and only the body says
    // which. A typed array cannot, its output being the same width.
    if let (Some(Ty::Array(_)), Some(Ty::Fn(f))) =
        (r.args().first().map(Ty::inner), r.args().get(1).map(Ty::inner))
    {
        return Ok(Ty::Array(Arc::new(f.ret.clone())));
    }
    match r.args().first().map(Ty::inner) {
        Some(Ty::TypedArray(p)) => Ok(Ty::TypedArray(*p)),
        // An ordinary array, whose kernel reads and writes elements as they
        // are and counts either side rather than converting to a double and
        // back. What makes it sound is that the array and everything under it
        // is handed to the threads before the pool is woken, so every count of
        // an element is atomic from then on.
        //
        // Whether a *particular* element can be handed over is a walk across
        // the shapes it reaches, which needs the whole analysis rather than
        // the arguments at one call. So the lowering is what refuses one, and
        // it names the element.
        Some(Ty::Array(e)) => Ok(Ty::Array(Arc::new((**e).clone()))),
        Some(other) => Err(format!(
            "`parMap` needs an array, and this is a `{other}`: the slices are ranges of \
             one allocation, which is what lets several threads write it at once without \
             a lock"
        )),
        None => Err("`parMap` needs an array and a function of one element".into()),
    }
}
