//! `node:worker_threads`, which is the shared-nothing half of the
//! parallelism decision: one loop per thread sharing no heap needs none of the
//! whole-program sharing analysis stage 7 of `NEXT-CONCURRENCY.md` wants.
//!
//! Four of these are built, and they are built as constants because that is
//! what node answers. A program compiled here cannot make a worker, so it is
//! always the main thread: node's `isMainThread` is `true` in it, its
//! `threadId` is 0, its `threadName` is the empty string and
//! `isInternalThread` is false. Answering those is not a stand-in for workers,
//! it is the same answer node gives the same program, and it is what lets a
//! library that guards on `isMainThread` compile at all.
//!
//! What needs a worker to mean anything is declared and refused by name. Most
//! of it needs a `MessagePort` as well, which is a type this compiler has no
//! reason to have until there is a second loop to reach.

use super::*;

members! {
    "worker_threads" {
        prop isMainThread() -> Bool = Lower::Const(B(true));
        prop threadId() -> Num = Lower::Const(I(0));
        // The empty string, which is what node's main thread answers: a name
        // is something `new Worker(..., { name })` gives.
        prop threadName() -> Str = Lower::Const(S(""));
        // False, and node's own answer for every thread a program can see:
        // the ones this is true of are node's own.
        prop isInternalThread() -> Bool = Lower::Const(B(false));

        // The port back to whoever started this thread, and the data they
        // sent with it. Node answers `null` for both in the main thread,
        // which is the only thread here, and the type of the first is a
        // `MessagePort` that does not exist and of the second is `any`.
        prop parentPort() -> _ = Lower::Todo;
        prop workerData() -> _ = Lower::Todo;

        // The rest of the surface, each needing a second thread to mean
        // anything. `receiveMessageOnPort` and `postMessageToThread` name a
        // port and a thread; `markAsUntransferable`, `markAsUncloneable` and
        // `isMarkedAsUntransferable` are a bit on a value that only a
        // `postMessage` reads; `moveMessagePortToContext` is a vm context,
        // which is a second compiler.
        fn receiveMessageOnPort(_) -> _ = Lower::Todo;
        fn postMessageToThread(Num, _) -> _ = Lower::Todo;
        fn markAsUntransferable(_) -> Void = Lower::Todo;
        fn markAsUncloneable(_) -> Void = Lower::Todo;
        fn isMarkedAsUntransferable(_) -> Bool = Lower::Todo;
        fn moveMessagePortToContext(_, _) -> _ = Lower::Todo;

        // A keyed store this thread would pass to the ones it starts. Its
        // values are whatever a program put there, which is `any`, so the
        // read has nothing true to answer with.
        fn setEnvironmentData(_, _) -> Void = Lower::Todo;
        fn getEnvironmentData(_) -> _ = Lower::Todo;

        // `{}` in node's main thread, and a record of four numbers in a
        // worker. An empty layout under a name that means something else is
        // worse than saying so.
        prop resourceLimits() -> _ = Lower::Todo;
        // A symbol used as a sentinel in `new Worker(..., { env: SHARE_ENV })`.
        prop SHARE_ENV() -> _ = Lower::Todo;
        // Node 24's web locks, which are a scheduler over threads.
        prop locks() -> _ = Lower::Todo;
    }
}
