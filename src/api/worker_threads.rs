//! `node:worker_threads`, which is the shared-nothing half of the
//! parallelism decision: one loop per thread sharing no heap needs none of the
//! whole-program sharing analysis stage 7 of `NEXT-CONCURRENCY.md` wants.
//!
//! A worker here is a `pthread` running an entry point this binary already
//! has. `new Worker("./w.ts")` names a file, the loader resolves it while
//! compiling, and its module top level becomes a function of its own; starting
//! one is a thread and a condvar rather than an isolate, a module loader and a
//! bytecode compiler, which is 0.036 ms against node's 15.3. See
//! `runtime/worker.c` and `NEXT-CONCURRENCY.md`.
//!
//! `isMainThread` and `threadId` were constants while a program could not make
//! a worker and are a thread-local read now that it can. They are the two
//! members here that a worker answers differently from the thread that started
//! it, and a constant would have been wrong in exactly the file the feature
//! exists for.
//!
//! **What crosses is in the type.** A member's signature is `(self.params)(recv)`,
//! a function of its receiver and of nothing else, so `postMessage`'s parameter
//! can only come from the type it is called on: `Ty::Worker` and
//! `Ty::MessagePort` carry what this end sends and what its `message` listener
//! is handed, and `src/infer/ports.rs` fills the pair from the annotation on
//! that listener at each end.
//!
//! A `number` crosses as a word and a `string` crosses by being *shared*: it is
//! immutable, so the second one node's structured clone would have made is one
//! no program can tell from this, and `ts_share_str` moves its count into the
//! encoding's negative half. An array or an object would have to be copied
//! through a function the emitter does not write, so it is a compile error
//! naming the annotation that asked for it: the alternative to a divergence is
//! stopping.

use super::*;

members! {
    "worker_threads" {
        prop isMainThread() -> Bool = Lower::Rt("ts_worker_is_main", &[]);
        prop threadId() -> Num = Lower::Rt("ts_worker_current_id", &[]);
        // The empty string, which is what node's main thread answers: a name
        // is something `new Worker(..., { name })` gives, and this compiler
        // has no `name` option to give one.
        prop threadName() -> Str = Lower::Const(S(""));
        // False, and node's own answer for every thread a program can see:
        // the ones this is true of are node's own.
        prop isInternalThread() -> Bool = Lower::Const(B(false));

        // The port back to whoever started this thread. Null on the main
        // thread, which is what makes a file able to ask which end of the
        // conversation it is on without a flag of its own.
        prop parentPort() -> (Null<MessagePort>) =
            Lower::Rt("ts_worker_parent_port", &[]);
        // What `new Worker(f, { workerData })` sent, which here is a
        // `SharedArrayBuffer` or nothing.
        //
        // Node's is `any` and its own documentation shows a
        // `SharedArrayBuffer` going through it, because that is the one value
        // that may cross a thread without being copied: the bytes are what
        // both threads are meant to read and the count is atomic for exactly
        // this. Anything else is refused where the option is written, which
        // makes the type here one rather than a union nothing could narrow.
        //
        // Null where nothing was sent and on the main thread, which is what
        // node answers. A program reads it as `workerData!`, and so does the
        // same program under `tsc --strict` against node's `any`.
        prop workerData() -> (Null<SharedArrayBuffer>) = Lower::Rt("ts_worker_data", &[]);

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

    // The parent's handle on a worker.
    "Worker.prototype" {
        // What this end sends, which the type carries: a member's signature is
        // a function of its receiver, so the pair has to be in the type rather
        // than in two type arguments `tsc --strict` would refuse.
        // `src/infer/ports.rs` is what fills it, off the annotation on the
        // `message` listener at each end.
        fn postMessage(Sends) -> Void = Lower::Custom(crate::build::lower::worker::post);
        // Node's answers a promise carrying the exit code, and so does this:
        // 1 for a worker its parent stopped, which is what node reports for
        // the same call.
        fn terminate() -> (Promise<Num>) = Lower::Rt("ts_worker_terminate", &[Recv]);
        prop threadId() -> Num = Lower::Rt("ts_worker_thread_id", &[Recv]);

        // `message` and `exit`, whose listener signatures are in
        // `src/api/event.rs` beside every other emitter's.
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);

        // The rest of node's surface, each needing something this does not
        // have yet. `ref` and `unref` are whether a worker keeps its parent's
        // loop up, which it always does here; `stdin`, `stdout` and `stderr`
        // are the `stdio: true` option; `resourceLimits` and
        // `performance` are a worker's own accounting; `threadName` is what
        // `new Worker(..., { name })` gave it and there is no `name` option
        // yet; `cpuUsage` is this thread's share of the process's, which is
        // `pthread_getcpuclockid` and a record to put it in.
        prop threadName() -> Str = Lower::Todo;
        fn cpuUsage() -> _ = Lower::Todo;
        fn ref() -> Self = Lower::Todo;
        fn unref() -> Self = Lower::Todo;
        fn getHeapSnapshot() -> _ = Lower::Todo;
        fn getHeapStatistics() -> _ = Lower::Todo;
        prop stdin() -> _ = Lower::Todo;
        prop stdout() -> _ = Lower::Todo;
        prop stderr() -> _ = Lower::Todo;
        prop resourceLimits() -> _ = Lower::Todo;
        prop performance() -> _ = Lower::Todo;
    }

    // The worker's own end, which `parentPort` answers.
    //
    // The same object as the `Worker` underneath, seen from the other side.
    // Node has two because it has two heaps; one struct with a listener list
    // at each end says the same thing and cannot get the pairing wrong.
    "MessagePort.prototype" {
        fn postMessage(Sends) -> Void = Lower::Custom(crate::build::lower::worker::post);

        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);

        // `close` and the pair that decide whether a port keeps its loop up.
        // A port here is ref'd exactly while it has a `message` listener,
        // which is what `runtime/worker.c` does and what node's own default
        // is; what is not built is saying otherwise.
        fn close() -> Void = Lower::Todo;
        fn ref() -> Void = Lower::Todo;
        fn unref() -> Void = Lower::Todo;
        fn start() -> Void = Lower::Todo;
    }
}
