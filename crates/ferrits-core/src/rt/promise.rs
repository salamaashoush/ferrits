//! Promises, `await`, cancellation, task groups and the loop that runs them.

use super::{Flag, Rt, f, rt, Own};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_promise_new", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    // The value a promise settles with is the promise's until it is dropped,
    // so it is given the counting operations for that value up front, where
    // the type is known.
    rt("ts_promise_new_of", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)).own(Own::RUNS),
    rt("ts_promise_resolve", "void", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_resolved", "ptr", &["i64", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_all", "ptr", &["ptr", "ptr", "ptr", "ptr", "ptr"], Flag::LOOP),
    // `Promise.allSettled` builds an object per outcome, and only the compiler
    // knows those layouts, so the loop is emitted rather than called. These
    // are the three things it needs from the runtime: wait without throwing,
    // then take the value or the error, each with a reference already taken.
    rt("ts_promise_resolved_obj", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)).own(Own::UNTOUCHED),
    rt("ts_promise_resolved_owned", "ptr", &["i64", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // A `then` reaction never runs in the turn that registered it, so the
    // task it becomes is queued rather than entered.
    rt("ts_spawn_reaction", "ptr", &["ptr", "ptr", "ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)).own(Own::UNTOUCHED),
    // The same, for the callback half of `node:fs` and its neighbours, which
    // node runs in the poll phase rather than as a microtask: what the
    // difference decides is whether the tick queue is drained before the next
    // microtask, and both ride the same ready queue.
    rt("ts_spawn_callback", "ptr", &["ptr", "ptr", "ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_any_wait", "i64", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The two combinators whose *answer* is a layout only the compiler knows,
    // split into the wait and the value. Each answers a promise that fulfils
    // when the wait is over; the coroutine the lowering writes awaits it and
    // reads the inputs, which have settled by then. Registering rather than
    // pumping is what keeps the loop running everything else, which is what
    // `Promise.all` and `race` already do.
    rt("ts_group_settled", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_group_first_ok", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_await_settled", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_take_value", "i64", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_take_error", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_take_reason", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_promise_rejected", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)).own(Own::UNTOUCHED),
    // The same, for a catch that cannot name what it caught. `Promise.try` is
    // the only caller and takes the reference the throw handed over.
    rt("ts_promise_reject_current", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_reject_current_into", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_race", "ptr", &["ptr", "ptr"], Flag::LOOP),
    // The body runs synchronously up to its first `await`, so spawning enters
    // it and anything it throws comes back out here.
    rt("ts_spawn", "ptr", &["ptr", "ptr", "ptr", "ptr"], Flag::LOOP),
    rt("ts_await", "i64", &["ptr"], Flag::LOOP),
    rt("ts_promise_settled", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Whether an `await` may take its value without yielding, which only a
    // `then` reaction may: it was parked on this promise before its body ran.
    rt("ts_await_ready", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)).own(Own::RUNS),
    rt("ts_promise_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_closure", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)).own(Own::UNTOUCHED),
    rt("ts_task_park", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)).own(Own::RUNS),
    rt("ts_await_value", "i64", &["ptr"], Flag::LOOP).own(Own::RUNS),
    rt("ts_promise_value_ops", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_promise_release_value", "void", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_holds", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_promise_mark_handled", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Cancellation. `ts_signal_check` raises where the signal has already
    // aborted, and so does `ts_await_value` for a task the signal cancelled,
    // which is why that one has never been `nounwind`.
    rt("ts_signal_new", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_signal_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_signal_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_signal_aborted", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)).own(Own::UNTOUCHED),
    rt("ts_signal_reason", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)).own(Own::UNTOUCHED),
    // Not `NOUNWIND`: aborting runs the program's own `abort` listeners, and
    // one of those may throw. Claiming otherwise deletes the landing pad and
    // the releases on it from every frame between here and the handler.
    rt("ts_signal_abort", "void", &["ptr", "ptr", "ptr"], Flag::LOOP),
    rt("ts_signal_abort_default", "void", &["ptr"], Flag::LOOP),
    rt("ts_signal_aborted_default", "ptr", &[], Flag::LOOP),
    rt("ts_signal_timeout", "ptr", &["double"], Flag::LOOP),
    // Registering one is a store into a list and calls nothing back.
    // The two statics that answer a signal nothing owns a controller for.
    // Neither claims `NOUNWIND`: both end in `ts_signal_abort`, which runs the
    // program's own listeners.
    rt("ts_signal_aborted_with", "ptr", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_signal_any", "ptr", &["ptr"], Flag::LOOP),
    rt(
        "ts_signal_add_abort",
        "void",
        &["ptr", "ptr", "double", "ptr"],
        f(Flag::NOUNWIND, Flag::LOOP),
    )
    .own(Own::UNTOUCHED),
    rt("ts_signal_get_abort", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_signal_check", "void", &["ptr"], Flag::LOOP),
    rt("ts_set_cancel_layout", "void", &["i64", "i64", "ptr", "ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Structured concurrency. `collect` and `join` raise the first child
    // failure; `drop` cancels and waits, and the releases it runs are the
    // compiler's own code, which cannot raise.
    rt("ts_group_new", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_group_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_group_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_group_spawning", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_group_add", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_group_collect", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_group_join", "void", &["ptr"], Flag::LOOP),
    rt("ts_group_abandon", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_group_size", "i64", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_task_resolve", "void", &["i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_run_loop", "void", &[], Flag::LOOP),
    // The same loop, pumped for at most as long as the caller names.
    //
    // A frame loop cannot be a timer: `setTimeout` clamps to a millisecond and
    // a 144 Hz display wants 6.94. It cannot block in the swap either, or a
    // socket waits a whole frame to be read. So this waits on the loop's own
    // descriptors with the frame budget as the timeout: an arriving byte wins
    // immediately and the deadline wins otherwise, to within the nanosecond
    // the last millisecond is slept for.
    //
    // A duration and not an instant. `performance.now` counts from the process
    // starting and the loop's clock counts from the machine booting, so an
    // absolute deadline would have to say which it was on; written that way it
    // was always already past and a sixty-frame budget ran at four thousand.
    //
    // Defined in `async.c`, which owns the loop, so it is `LOOP` for the same
    // reason `ts_run_loop` is. `lib/@ferrits/raylib/loop.ts` is what calls it.
    rt("ts_loop_pump", "void", &["double"], Flag::LOOP),
    rt("ts_loop_frame_gap", "ptr", &["double"], Flag::LOOP),
    rt("ts_timer", "ptr", &["double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_set_timeout", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_set_interval", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_clear_timeout", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The check queue. Registering and clearing call nothing back; running one
    // is the loop's own business and is not a helper the compiler names.
    // The checked half of an `await`, whose failure is a flag rather than a
    // raise. `rt::CHECKED` is the row that pairs it with `ts_await_value`.
    rt("ts_await_value_or", "i64", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_set_immediate", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_clear_immediate", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_immediate_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_immediate_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_immediate_ref", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_immediate_unref", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_immediate_has_ref", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_timeout_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_timeout_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_timeout_unref", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_timeout_ref", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_timeout_has_ref", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_timeout_refresh", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The two callback queues, which are one queue each side of the promise
    // reactions: `queueMicrotask` joins them and `process.nextTick` runs ahead
    // of them.
    rt("ts_queue_microtask", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)).own(Own::UNTOUCHED),
    rt("ts_next_tick", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_resolve_f64", "void", &["ptr", "double", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    // A `boolean` travels as itself. Through `ts_resolve_f64` its bits were
    // read as a double's and came back zero every time.
    rt("ts_resolve_bool", "void", &["ptr", "i32", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_resolve_ptr", "void", &["ptr", "ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_reject_unknown", "void", &["ptr", "ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_resolve_void", "void", &["ptr", "ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `AsyncLocalStorage` and `AsyncResource`, which are the async context.
    // `enter` and `leave` are a pair the compiler emits twice, once on each
    // edge out of the body, so a store is put back whether the body returned
    // or threw.
    rt("ts_als_new", "ptr", &[], Flag::NOUNWIND),
    rt("ts_als_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_als_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_als_enter", "ptr", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_als_exit", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_als_leave", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_als_get", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_als_enter_with", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    // The same three for a `number` store, which goes in the frame's value
    // slot as its own bits with no operations beside it. The read is its own
    // helper because a stored `0` and no frame at all are the same word.
    rt("ts_als_enter_num", "ptr", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_als_enter_with_num", "void", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_als_get_num", "double", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_als_disable", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_async_resource_new", "ptr", &[], Flag::NOUNWIND),
    rt("ts_async_resource_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_async_resource_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_async_resource_enter", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_async_resource_leave", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_async_resource_id", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_async_resource_trigger_id", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_async_resource_emit_destroy", "ptr", &["ptr"], Flag::NOUNWIND),
];
