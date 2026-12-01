// What the rest of the runtime needs from the loop.
#ifndef TS_ASYNC_H
#define TS_ASYNC_H

#include "pool.h"
#include "rt.h"

// Hands work to the threadpool on behalf of the current loop, opening its
// poller first so the completion has something to wake. Answers zero when the
// work could not be started, in which case the caller still owns it.
int tsi_loop_submit(TsWork *w);

// The completion queue of the loop this thread is running, which is what work
// submitted through the call above is keyed on. `napi_async.c` needs it to
// take a piece back out again: an addon cancelling its own async work is the
// one caller that has to name the queue rather than the loop.
TsQueue *tsi_loop_queue(void);

// Sets what this loop watches `fd` for, given what it watches it for today.
// The socket layer is the only caller and holds `was` itself, which is what
// keeps the loop free of a table keyed on descriptors.
int tsi_loop_watch(int fd, int was, int mask, void *tag);
// The same for a descriptor that wakes the loop and does not keep it up.
int tsi_loop_watch_weak(int fd, int was, int mask, void *tag);

// Operations for one polled tag kind, registered by the subsystem that owns it
// so the event loop does not statically link every network/IO subsystem.
typedef struct {
  void (*dup)(void *);
  void (*drop)(void *);
  void (*event)(void *, int32_t what, int32_t err);
} TsPollTagOps;

void tsi_loop_register_tag(uint8_t kind, const TsPollTagOps *ops);
void tsi_loop_register_pre_poll(void (*fn)(void));
// A signal arrived for a `process.on` listener: see `runtime/procsig.c`.
void tsi_procsig_ready(void *tag, int32_t what);
// `fs.watch`'s descriptor, which `runtime/fs.c` reads.
void tsi_fswatch_ready(void *tag, int32_t what);
// `process.on("exit")`'s listeners, run once as the process exits.
void tsi_procsig_exit(int code);

typedef struct TsPromise TsPromise;

// A timer, given the promise it would have settled, that will not fire.
//
// The promise settles now: anything waiting on it is a task the loop counts
// and would otherwise never be released, so what this buys is the wait rather
// than the settle. A promise whose timer has already fired is not found, which
// is the answer rather than an error.
typedef struct TsSignal TsSignal;

// What the runtime waits on an `AbortSignal` for, where the waiter is not a
// task: an HTTP request in flight is a chain of promise continuations and has
// no frame to cancel, so what it needs is to be told. Answers whether the
// signal had already been aborted, in which case nothing was registered and
// the caller acts now.
//
// The reason is the signal's own, read with `ts_signal_reason`: `abort()` here
// requires one, because node's default and bun's differ.
// The object something outside this runtime holds for a signal, and how to let
// go of it. Node-API is the only caller: an addon handed a signal gets an
// object carrying it, and that object has to live as long as the signal does.
void *tsi_signal_view(TsSignal *s);
void tsi_signal_set_view(TsSignal *s, void *view, void (*drop)(void *));

int32_t tsi_signal_watch(TsSignal *s, void (*on_abort)(void *), void *ctx);
void tsi_signal_unwatch(TsSignal *s, void *ctx);
int32_t ts_signal_aborted(TsSignal *s);
void *ts_signal_reason(TsSignal *s);
void ts_signal_dup(TsSignal *s);
void ts_signal_drop(TsSignal *s);

void tsi_timer_cancel(TsPromise *p);
void tsi_timer_unref(TsPromise *p);
TsPromise *ts_timer(double ms);

// A handle that keeps the loop up on its own, the way node's open socket
// does whether or not it is being read: taken while the handle is open and
// `ref`'d, given back when it closes or `unref`s.
void tsi_loop_ref(void);
void tsi_loop_unref(void);

// Registration, scheduling and removal belong to the current loop's thread.
// A successful registration owns ctx until removal; NULL leaves it with the
// caller. The source initially keeps the loop alive and is due immediately.
// poll must not block, throw or invoke user callbacks directly. It returns a
// finite nonnegative delay in milliseconds, or -1 to wait for explicit schedule.
// schedule during poll overrides its returned delay. Removal invalidates the
// handle; self-removal defers drop(ctx) until poll returns. Unref affects loop
// liveness, not delivery while another reference or an explicit frame drives it.
typedef struct TsiLoopSource TsiLoopSource;
TsiLoopSource *tsi_loop_source_new(double (*poll)(void *), void (*drop)(void *),
                                  void *ctx);
void tsi_loop_source_remove(TsiLoopSource *source);
void tsi_loop_source_ref(TsiLoopSource *source, int32_t on);
void tsi_loop_source_schedule(TsiLoopSource *source, double delay_ms);

// `setImmediate` and the handle it answers, which is node's `Immediate` and
// not its `Timeout`: each clear takes only its own kind there, so the two
// cannot be one type here either.
void *ts_set_immediate(void *closure);
void ts_clear_immediate(void *p);
void ts_immediate_dup(void *p);
void ts_immediate_drop(void *p);
void ts_immediate_ref(void *p);
void ts_immediate_unref(void *p);
int32_t ts_immediate_has_ref(void *p);

// `AbortSignal.abort(reason)` and `AbortSignal.any(signals)`, the two statics
// that answer a signal nothing owns a controller for.
void *ts_signal_new(void);
void *ts_signal_aborted_with(void *reason, const TsElemOps *ops);
void *ts_signal_aborted_default(void);
void ts_signal_abort(TsSignal *s, void *reason, const TsElemOps *ops);
void ts_signal_abort_default(TsSignal *s);
void *ts_signal_timeout(double ms);
void *ts_signal_any(TsArray *signals);

// A pending promise that will hold a string, and the two ways to settle one
// from outside the loop's own file. Both take the reference the caller holds
// rather than lending it, which is what a completion has to hand over.
TsPromise *tsi_promise_for_str(void);
void tsi_promise_settle_str(TsPromise *p, TsString *s);
void tsi_promise_settle_error(TsPromise *p, const char *message);
// A rejection carrying an error the caller already holds, which is what
// forwarding one promise's failure to another needs.
void tsi_promise_reject_owned(TsPromise *p, void *err);
// The same for a reason that need not be an `Error`, handed over with the
// pair that counts it. A stream rejects its reads with whatever its source
// errored it with, and a string has to arrive as that string.
void tsi_promise_reject_with(TsPromise *p, void *reason, const TsElemOps *ops);
// What a promise rejected with and the pair that counts it, the reference
// already taken. `ts_promise_take_error` is this for a caller that knows the
// reason is an `Error`, which a rejection a program wrote need not be.
void *tsi_promise_take_rejection(TsPromise *p, const TsElemOps **ops);
// Which way a promise settled: 0 pending, 1 fulfilled, 2 rejected.
// `ts_promise_settled` answers whether rather than which.
int32_t tsi_promise_state(const TsPromise *p);
// The outcome of this one is somebody's, though no task is waiting on it.
// `napi_async.c` is why: an addon's promise is read by the boundary and its
// outcome settles a promise of this compiler's, so a rejection the program
// does catch, on the promise it was actually handed, would otherwise also be
// reported as one nobody handled.
void tsi_promise_handled(TsPromise *p);

// The same pair for the other two things a completion settles with. A
// `Promise<void>` carries no value and so needs no counting operations; an
// array carries its own, because the promise owns what it holds until it is
// dropped.
TsPromise *tsi_promise_for_void(void);
void tsi_promise_settle_void(TsPromise *p);
TsPromise *tsi_promise_for_array(void);
void tsi_promise_settle_array(TsPromise *p, TsArray *a);

// The same pair for a number, which a socket read and a socket write both
// answer. A promise carries a `number` as the bits of a double whatever the
// representation the receiving code chose, so this is the one place that
// conversion is written down.
TsPromise *tsi_promise_for_num(void);
void tsi_promise_settle_num(TsPromise *p, double v);

// The same pair for any counted pointer, given the operations that release it.
// A completion that builds a `Stats` or a `FileHandle` needs no helper of its
// own, only the element table for what it built.
TsPromise *tsi_promise_for(const TsElemOps *ops);
void tsi_promise_settle_ptr(TsPromise *p, void *v);
void ts_promise_dup(TsPromise *p);
void ts_promise_drop(TsPromise *p);

// A step that ended the sequence it stepped, and the question `for await` asks
// after every one. The flag is one flag because an async generator and a
// `ReadableStream` are the same pair from this side: a promise per step and a
// question about whether it was the last, which is why a stream reuses the
// lowering written for a generator rather than needing one of its own.
void tsi_promise_end(TsPromise *p);
int32_t tsi_promise_ended(TsPromise *p);

// Carrying on next turn, with nothing to wait for. `tsi_promise_continue` is
// the same shape for a caller that has a promise; this one only wants the
// turn, which is what a descriptor no poller will take needs: the read has to
// happen on the loop rather than inside the call that asked for a line.
void tsi_defer(void (*run)(void *), void *ctx, void (*drop)(void *));
void tsi_defer_tick(void (*run)(void *), void *ctx, void (*drop)(void *));

// The outcome of an `await`, reported rather than raised, for a caller whose
// handler is in its own frame. `tsi_exc` and `tsi_exc_ops` carry the failure,
// which is where the raise would have left them.
uint64_t ts_await_value_or(TsPromise *p, int32_t *failed);

// A repeating action of this runtime's own, on the loop's own timer list.
// `fs.watchFile` is what asks: node polls a stat every interval, so there is no
// descriptor for the poller to hold. The handle is good until the cancel, a
// repeating timer being freed nowhere else.
void *tsi_repeat_new(double ms, void (*fn)(void *), void (*drop)(void *),
                     void *ctx);

// A close callback, which node runs in the phase after the check phase: what a
// handle that has closed does once the turn it closed in is over. A
// `MessagePort` is what asks, because until then it still receives.
void tsi_loop_closing(void (*fn)(void *), void (*discard)(void *), void *ctx);

// `queueMicrotask(f)`, which the audio engine also uses to run its event
// dispatcher on the next microtask.
void ts_queue_microtask(void *closure);

// Whether this loop still has something that could happen, and one turn of it.
// `runtime/worker.c` drives a loop that has a second reason to stop.
int32_t tsi_loop_alive(void);
void tsi_loop_turn(void);
void tsi_loop_turn_ended(void);
// This thread's loop, ending: see `runtime/async.c`.
void tsi_loop_retire(void);

// This thread owns an event loop of its own.
//
// The loop is thread-local, so a thread that reaches it without one gets a
// zeroed second loop rather than a crash. Under `--rc-check` that is a trap
// instead, and this is what arms it: the main thread claims one before the
// program's first statement, a worker claims one as it starts, and nothing
// else may. It compiles to nothing in an ordinary build.
void tsi_loop_claim(void);

// What `performance.eventLoopUtilization` reads: how long this loop has been
// running and how much of that it spent waiting for something to happen.
double tsi_loop_idle_ms(void);
double tsi_loop_elapsed_ms(void);
int32_t tsi_loop_running(void);
void tsi_repeat_cancel(void *h);
void tsi_repeat_ref(void *h, int32_t on);

// A generator and an async generator, stepped from C rather than by a loop
// the compiler wrote. `Readable.from` is what asks: node pulls an iterator
// from inside `read`, so when a step runs is the stream's to decide.
//
// `ts_gen_next` throws what the body threw and answers whether it yielded,
// `ts_gen_value` hands the yielded value over with a reference, and
// `ts_gen_close` is `return()`: the body resumes at its `yield` and runs each
// `finally` on the way out. An async generator answers a promise per step, and
// `ts_agen_step_done` is whether that step was the one that ended the body.
typedef struct TsGen TsGen;
typedef struct TsAsyncGen TsAsyncGen;
int32_t ts_gen_next(TsGen *g);
uint64_t ts_gen_value(TsGen *g);
const TsElemOps *ts_gen_value_ops(const TsGen *g);
void ts_gen_close(void *g);
void ts_gen_dup(TsGen *g);
void ts_gen_drop(TsGen *g);
TsPromise *ts_agen_step(TsAsyncGen *g);
TsPromise *ts_agen_resume(TsAsyncGen *g, int32_t how, uint64_t bits, const TsElemOps *ops);
int32_t ts_agen_step_done(TsPromise *p);
const TsElemOps *tsi_agen_value_ops(const TsAsyncGen *g);
void *tsi_agen_over(TsPromise *(*step)(void *), void *source, void (*drop)(void *),
                    const TsElemOps *value_ops);
void ts_agen_dup(TsAsyncGen *g);
void ts_agen_drop(TsAsyncGen *g);

// Carrying on in C when a promise settles.
//
// `resume(ctx)` is entered by the scheduler once `p` has an outcome, in a turn
// of its own, and `drop(ctx)` runs after it. Reading the outcome is
// `ts_promise_settled`, `ts_promise_take_value` and `ts_promise_take_error`,
// each of which hands over a reference already taken.
void tsi_promise_continue(TsPromise *p, void (*resume)(void *), void *ctx,
                          void (*drop)(void *));

// A promise with no value, and whether one has settled. The HTTP server holds
// one that settles only when it is closed, which is what a program awaits to
// stay up.
TsPromise *ts_promise_new_of(const TsElemOps *value_ops);
// One already settled, with a value whose reference the caller hands over
// rather than lends. Declared here as well as in the helper table because
// `napi_async.c` builds one for an addon that settled before its call
// returned, and nothing else in C had needed it.
TsPromise *ts_promise_resolved_owned(uint64_t v, const TsElemOps *value_ops);
int32_t ts_promise_settled(TsPromise *p);
uint64_t ts_promise_take_value(TsPromise *p);
void *ts_promise_take_error(TsPromise *p);
void *ts_promise_take_reason(TsPromise *p);

// A body written in C where the compiler would have split one at its `await`s.
//
// `glob.c` is why: node's `glob` is an async generator over a walk, and the
// walk is this runtime's, so what the emitter writes for an `async function*`
// is written there by hand. These are the calls an emitted body makes, under
// the names the helper table gives them: a task or a generator over a resume
// function, the park an `await` is, whether one may be skipped, the three
// ways a body hands its outcome over, and what a `yield` resumes into.
void *ts_agen_new(void (*resume)(void *), void *frame, void (*drop_frame)(void *),
                  const TsElemOps *value_ops);
void ts_agen_yield(uint64_t bits);
int32_t ts_agen_take_close(void);
int32_t ts_agen_throwing(void);
[[noreturn]] void ts_agen_throw_pending(void);
TsPromise *ts_spawn(void (*entry)(void *), void *frame, void (*drop_frame)(void *),
                    const TsElemOps *value_ops);
void ts_task_park(TsPromise *p);
int32_t ts_await_ready(TsPromise *p);
void ts_task_resolve(uint64_t v);
void ts_task_reject_current(void);

#endif
