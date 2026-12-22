//! `node:worker_threads`, which is the shared-nothing half of the
//! parallelism decision.
//!
//! One loop per thread sharing no heap needs none of the whole-program
//! sharing analysis stage 7 of `NEXT-CONCURRENCY.md` wants.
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
//! **A message describes itself.** It is copied by the type the sender holds
//! it at, with that type's element operations, and the other end is handed
//! the `unknown` cell it crossed as, read at the listener's own annotation by
//! the checked read any `unknown` gets. So a send and a listener that disagree
//! are a `TypeError` where the listener is handed the message, as a cast that
//! lied is, rather than a reading of the wrong bytes.
//!
//! `Ty::Worker` and `Ty::MessagePort` still carry a pair, what this end sends
//! and what its listener is handed, and `src/infer/ports.rs` fills it from the
//! listeners' annotations and the sends. It is a typing hint only: what a
//! literal argument and an unannotated listener are typed against. Two handles
//! of one kind are one type whatever their pairs say.

use std::sync::Arc;
use super::*;

fn worker_cpu_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(record::ty(r, "CpuUsage")?)))
}

fn worker_heap_stats_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let f64_field = |name: &str| crate::infer::Field {
        optional: false,
        name: name.into(),
        ty: Ty::Num,
        repr: crate::ty::Repr::F64,
    };
    let shape = r.intern_shape(vec![
        f64_field("total_heap_size"),
        f64_field("total_heap_size_executable"),
        f64_field("total_physical_size"),
        f64_field("total_available_size"),
        f64_field("used_heap_size"),
        f64_field("heap_size_limit"),
        f64_field("malloced_memory"),
        f64_field("peak_malloced_memory"),
        crate::infer::Field {
            optional: false,
            name: "does_zap_garbage".into(),
            ty: Ty::Bool,
            repr: crate::ty::Repr::Int,
        },
        f64_field("number_of_native_contexts"),
        f64_field("number_of_detached_contexts"),
        f64_field("total_global_handles_size"),
        f64_field("used_global_handles_size"),
        f64_field("external_memory"),
        f64_field("total_allocated_bytes"),
    ]);
    Ok(Ty::Promise(Arc::new(Ty::Shape(shape))))
}

/// What `postMessage` answers, once the message is one that can cross: it is
/// cloned by the type the sender holds it at and read back at the other end's
/// annotation, so all this asks is that the copy can be written and the type
/// has the id the message carries.
fn message_sent(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(t) = r.args().first().cloned() else {
        return Err("`postMessage` needs the message".into());
    };
    r.message(&t).map_err(|why| format!("this cannot cross a port: {why}"))?;
    Ok(Ty::Void)
}

/// What `receiveMessageOnPort` answers: the port's own message type wrapped in
/// the one-field record node puts it in, or `undefined`.
///
/// The record is interned into the program's own shape table rather than named
/// here, which is what every rule answering a record does: a layout is the
/// program's, and two rules answering the same fields have to answer the same
/// layout.
fn receive_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(port) = r.args().first().cloned() else {
        return Err("`receiveMessageOnPort` needs a port".into());
    };
    if !matches!(port.inner(), Ty::MessagePort(..)) {
        return Err(format!(
            "`receiveMessageOnPort` takes a `MessagePort`, and this is a `{port}`"
        ));
    }
    let carried = crate::api::sent_to(&port);
    let repr = if matches!(carried, Ty::Bool) { crate::ty::Repr::Int } else { crate::ty::Repr::F64 };
    let shape = r.intern_shape(vec![crate::infer::Field {
        optional: false,
        name: "message".into(),
        ty: carried,
        repr,
    }]);
    Ok(Ty::Shape(shape).opt_with(crate::ty::Nullish::UNDEF))
}

members! {
    "worker_threads" {
        prop isMainThread() -> Bool = Lower::Rt("ts_worker_is_main", &[]);
        prop threadId() -> Num = Lower::Rt("ts_worker_current_id", &[]);
        // What this thread was called, which is the empty string on the main
        // one and on a worker `new Worker` named nothing.
        prop threadName() -> Str = Lower::Rt("ts_worker_current_name", &[]);
        // False, and node's own answer for every thread a program can see:
        // the ones this is true of are node's own.
        prop isInternalThread() -> Bool = Lower::Const(B(false));

        // The port back to whoever started this thread. Null on the main
        // thread, which is what makes a file able to ask which end of the
        // conversation it is on without a flag of its own.
        prop parentPort() -> (Null<MessagePort>) =
            Lower::Rt("ts_worker_parent_port", &[]);
        // What `new Worker(f, { workerData })` sent, copied as a message is
        // and read as one: node's `any`, which is the `unknown` cell the
        // value crossed as, and a read at a type is the checked read a
        // listener's annotation makes. Null on the main thread and
        // `undefined` in a worker handed nothing, which is what node answers.
        //
        // `infer::port_property` narrows it in a worker's own file, where
        // every `new Worker` naming that file writes the same type.
        prop workerData() -> Any = Lower::CustomProp(crate::build::lower::worker::data);

        // The rest of the surface, each needing a second thread to mean
        // anything. `receiveMessageOnPort` and `postMessageToThread` name a
        // port and a thread; `markAsUntransferable`, `markAsUncloneable` and
        // `isMarkedAsUntransferable` are a bit on a value that only a
        // `postMessage` reads; `moveMessagePortToContext` is a vm context,
        // which is a second compiler.
        // One message off a port, taken rather than delivered, which is how a
        // program drains one without turning the loop. `{ message }` where
        // there was one and `undefined` where there was not, which is node's
        // shape: a message may itself be `undefined`, so the absence has to be
        // outside the value rather than the value.
        fn receiveMessageOnPort(_) -> _ from receive_ty =
            Lower::Custom(crate::build::lower::worker::receive);
        opt2 postMessageToThread(Num, _, _, Num) -> (Promise<Void>) =
            Lower::Custom(crate::build::lower::worker::post_to_thread);
        fn markAsUntransferable(_) -> Void = Lower::Todo;
        fn markAsUncloneable(_) -> Void = Lower::Todo;
        fn isMarkedAsUntransferable(_) -> Bool = Lower::Todo;
        fn moveMessagePortToContext(_, _) -> _ = Lower::Todo;

        // A keyed store a thread passes to the ones it starts, by snapshot:
        // a `setEnvironmentData` after a worker started is invisible to it and
        // a worker's own is invisible to its parent, which is node's answer
        // and was measured rather than assumed.
        //
        // The values are strings where node's are `any`. A store has one type
        // for the whole program and there is no receiver to carry a pair, so
        // `any` would be a tag on every read and a narrowing at every use; a
        // key or a value that is not a string is a compile error naming it.
        fn setEnvironmentData(Str, Str) -> Void =
            Lower::Rt("ts_env_data_set", &[At(0), At(1)]);
        fn getEnvironmentData(Str) -> (Opt<Str>) =
            Lower::Rt("ts_env_data_get", &[At(0)]);

        // `SHARE_ENV`, `locks`, `BroadcastChannel`, `resourceLimits` are
        // provided by the TypeScript overlay `lib/node/worker_threads.ts`.
    }

    // The parent's handle on a worker.
    "Worker.prototype" {
        // What this end sends, which the type carries: a member's signature is
        // a function of its receiver, so the pair has to be in the type rather
        // than in two type arguments `tsc --strict` would refuse.
        // `src/infer/ports.rs` is what fills it, off the annotation on the
        // `message` listener at each end.
        // The second is node's `transferList`, and it is a *move* under
        // another name: a buffer in it is handed over rather than copied, and
        // the sender is left with the detached buffer a transfer always
        // leaves. What expresses it is the memo the copy already keeps, seeded
        // with each buffer filed under itself.
        opt1 postMessage(Sends, [ArrayBuffer]) -> _ from message_sent =
            Lower::Custom(crate::build::lower::worker::post);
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

        prop threadName() -> Str = Lower::Rt("ts_worker_thread_name", &[Recv]);

        // The rest of node's surface, each needing something this does not
        // have yet. `ref` and `unref` are whether a worker keeps its parent's
        // loop up, which it always does here; `stdin`, `stdout` and `stderr`
        // are the `stdio: true` option; `resourceLimits` and `performance` are
        // a worker's own accounting; `cpuUsage` is this thread's share of the
        // process's, which is `pthread_getcpuclockid` and a record to put it
        // in.
        opt0 cpuUsage(Opts) -> _ from worker_cpu_ty =
            Lower::Custom(crate::build::lower::worker::cpu_usage);
        // Whether this worker keeps its parent's loop up. Node answers the
        // worker itself from both, which is what makes them chain.
        fn ref() -> Self = Lower::Rt("ts_worker_ref", &[Recv]);
        fn unref() -> Self = Lower::Rt("ts_worker_unref", &[Recv]);
        fn getHeapSnapshot() -> _ = Lower::Todo;
        fn getHeapStatistics() -> _ from worker_heap_stats_ty =
            Lower::Custom(crate::build::lower::worker::heap_statistics);
        // `stdin`, `stdout`, `stderr`, and `resourceLimits` are provided on
        // `Worker.prototype` by `lib/node/worker_threads.ts`.
        prop performance() -> _ = Lower::Todo;
    }

    // Two ports joined to each other with no thread between them.
    //
    // The conversation under it is the one a worker has, with no thread: both
    // ends drain this loop, there is no `online` and no `exit`. What that buys
    // is that a channel and a worker's port are one mechanism, so a message
    // crosses one exactly as it crosses the other.
    //
    // The two properties answer a port each and each answer is a value of its
    // own, which is what `postMessage` on one delivering to the other needs:
    // both are `MessagePort`s, so the side cannot be told from the object.
    "MessageChannel.prototype" {
        prop port1() -> (Port1) = Lower::Rt("ts_channel_port", &[Recv, Const(F(0.0))]);
        prop port2() -> (Port2) = Lower::Rt("ts_channel_port", &[Recv, Const(F(1.0))]);
    }

    // The worker's own end, which `parentPort` answers.
    //
    // The same object as the `Worker` underneath, seen from the other side.
    // Node has two because it has two heaps; one struct with a listener list
    // at each end says the same thing and cannot get the pairing wrong.
    "MessagePort.prototype" {
        opt1 postMessage(Sends, [ArrayBuffer]) -> _ from message_sent =
            Lower::Custom(crate::build::lower::worker::post);

        // The standard's half, which node's port has as well: the listener is
        // handed a `MessageEvent` whose `data` is the value, and the rows are
        // `src/api/event.rs`'s `dom` block for this surface.
        fn addEventListener(Str, _) -> Void = Lower::Custom(crate::build::lower::event::on);
        fn removeEventListener(Str, _) -> Void = Lower::Custom(crate::build::lower::event::on);
        // Assigning replaces the last assignment in place, keeping the
        // position the first one took, which is the standard's
        // `TS_LISTEN_SET` and node's.
        set onmessage((Null<(Fn(PortEvent) -> Void)>)) -> Void =
            Lower::Rt("ts_port_add_message", &[Recv, At(0), Const(F(3.0)), Ops]);
        prop onmessage() -> (Null<(Fn(PortEvent) -> Void)>) =
            Lower::Rt("ts_port_get_onmessage", &[Recv]);
        prop onmessageerror() -> (Null<(Fn(PortEvent) -> Void)>) =
            Lower::Rt("ts_port_get_onmessageerror", &[Recv]);
        set onmessageerror((Null<(Fn(PortEvent) -> Void)>)) -> Void =
            Lower::Rt("ts_port_set_onmessageerror", &[Recv, At(0)]);

        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);

        // A port is ref'd exactly while it has a `message` listener, which is
        // what node's own default is. These two say otherwise, and `unref` is
        // an override rather than a hold given back: a listener registered
        // after it would take the hold again.
        fn ref() -> Void = Lower::Rt("ts_port_ref", &[Recv]);
        fn unref() -> Void = Lower::Rt("ts_port_unref", &[Recv]);
        fn hasRef() -> Bool = Lower::Rt("ts_port_has_ref", &[Recv]);

        // Both ends stop, and both hear `close`. That the *other* end hears it
        // too was measured against node rather than assumed, and what carries
        // it is the queue every message already goes through, so a `close`
        // cannot arrive in front of the last message the closing end sent.
        fn close() -> Void = Lower::Rt("ts_port_close", &[Recv]);
        // The half of the standard's port that node's `on("message")` already
        // does here, which leaves the hold: a port that has been `unref`d and
        // then started is one the loop stays up for.
        fn start() -> Void = Lower::Rt("ts_port_start", &[Recv]);
    }
}
