// Promises, the task scheduler and the timer list it waits on, and the state
// machines `coro.rs` builds: generators, async generators and the task groups
// that own them.
#include "async.h"
#include "child.h"
#include "poll.h"
#include "pool.h"
#include "readline.h"
#include "rt.h"
#include "collections.h"
#include "except.h"
#include "dgram.h"
#include "dns.h"
#include "emitter.h"
#include "event.h"
#include "http.h"
#include "net.h"
#include "pg.h"
#include "stream_wrap.h"
#include "quic.h"
#include "text.h"

#include <stdatomic.h>
#include <time.h>
#include <unistd.h>

// ---------------------------------------------------------- async runtime
//
// Async functions are state machines, not threads. The compiler splits a body
// at every `await`: the locals live across one are spilled into a heap frame,
// an integer says where to carry on, and the body returns to whoever called
// it. Resuming is a call to that same body, which switches on the integer.
//
// So a task owns no stack, saves no registers and switches no context. What
// is left of it is a function pointer, a frame and the promise it settles.
// That also removes the one thing table-driven unwinding could not cope with:
// there is no separate stack for an exception to fail to walk out of, because
// a task is now an ordinary chain of calls.

typedef struct TsTask TsTask;
typedef struct TsAsyncGen TsAsyncGen;
typedef struct TsAlsFrame TsAlsFrame;

// The async context, which every task, timer and microtask captures where it
// is made and installs where it runs. Defined further down, beside
// `AsyncLocalStorage` itself; declared here because the scheduler above that
// point is what does the capturing.
TsAlsFrame *tsi_als_capture(void);
void tsi_als_release(TsAlsFrame *f);
TsAlsFrame *tsi_als_install(TsAlsFrame *f);
void tsi_als_restore(TsAlsFrame *was);

// Counted, and laid out by the runtime, so the count and kind are its first
// two fields the way a string's and an array's are. Nothing freed a promise
// before this: forty bytes an `await`, which on a million of them was the
// whole of what `benchmarks/micro/await.ts` had left live.
typedef struct TsPromise {
  int32_t rc;
  int32_t kind;
  int32_t state;  // 0 pending, 1 fulfilled, 2 rejected
  // Set by an async generator's step promise, and read by the `{ value, done }`
  // the compiler builds once it settles: the step that ends the body settles
  // fulfilled with no value, exactly as the step before it settles fulfilled
  // *with* one, so the two are not otherwise distinguishable. Four bytes of
  // padding that were already here.
  int32_t agen_done;
  uint64_t value;
  // How to count what `value` holds. A promise owns the value it settles
  // with: every `await` of it takes a reference of its own, so the one the
  // resolving `return` handed over stays the promise's until it is dropped.
  // Without that, awaiting a string leaked it, once per await.
  const TsElemOps *value_ops;
  void *error;
  // How to count `error`. A rejected promise can be awaited any number of
  // times and each `await` throws, so each one needs its own reference: the
  // promise keeps one of its own and hands out copies.
  const TsElemOps *error_ops;
  TsTask **waiters;
  int32_t nwaiters, wcap;
  // Whether anything ever took the outcome: an `await`, a parked task, or a
  // `catch`. A rejected promise that reaches a count of zero without this set
  // is node's unhandled rejection, which prints and exits non-zero rather than
  // being swallowed.
  int32_t handled;
  // The groups this promise is an input of, where it is one.
  //
  // A list rather than a pointer, because a promise may be in more than one:
  // `Promise.all([p, q])` beside `Promise.race([p, r])` is legal and node
  // takes it. The links come one per input in a block the group owns, so a
  // group over a hundred thousand inputs is one allocation and not a hundred
  // thousand.
  //
  // It exists because that wait used to be a scan: every input looked at after
  // every turn of the loop, and one input settles per turn, so a hundred
  // thousand timers each resolving one of them was quadratic. Seven seconds
  // against node's fifty milliseconds, and the whole of it was the rescan.
  struct TsGroupReg *groups;
} TsPromise;

typedef struct TsGroupWait TsGroupWait;

/// One input's membership of one group, in the block that group owns.
typedef struct TsGroupReg {
  TsGroupWait *g;
  struct TsGroupReg *next;
} TsGroupReg;

/// Which combinator a group is, which decides when it is done and what it
/// answers with.
enum {
  TS_GROUP_ALL = 0,
  TS_GROUP_RACE = 1,
  TS_GROUP_ANY = 2,
  // The two whose *answer* is a layout only the compiler knows, so the group
  // is the wait alone: it fulfils with nothing and the coroutine the lowering
  // writes builds the value once it has. `allSettled` waits for all of them
  // and `any` for the first to fulfil.
  TS_GROUP_SETTLED = 3,
  TS_GROUP_FIRST_OK = 4,
};

/// What a `Promise.all` is still waiting for: how many of its inputs have not
/// settled, and whether one of them rejected. Both are written by the settle
/// rather than read by a scan.
///
/// **The wait is a registration and not a stack frame.** These used to drive a
/// nested `pump_once` from the call, which meant an `async` body doing
/// `await Promise.all(...)` blocked the loop rather than parking: node runs
/// every other task in the meantime and this ran none of them, which is a
/// divergence a program can see and `examples/conformance/combinator_order.ts`
/// pins. So a group holds the promise it settles, settles it from
/// `group_finish` a microtask after its last input, and the `await` on it
/// parks the way an `await` on anything else does.
struct TsGroupWait {
  int64_t pending;
  int32_t failed;
  int32_t kind;
  // The input that rejected, which is the first *in time* and not the lowest
  // index: node answers the one that rejected first, and a pump can settle
  // more than one, so a scan afterwards would answer whichever came earlier in
  // the array. Borrowed; the array being waited on holds the reference.
  TsPromise *bad;
  // The same the other way round, which `Promise.any` waits for.
  TsPromise *good;
  // The first to settle however it settled, which is what `race` answers.
  TsPromise *first;
  // What this group settles once it is done, and the inputs it reads its
  // answer out of. Both counted: the caller may let go of either the moment
  // the call returns.
  TsPromise *out;
  TsArray *inputs;
  const TsElemOps *vops;
  void (*all_store)(TsPromise *, TsArray *, int64_t);
  void *(*all_finish)(TsArray *);
  TsGroupReg *regs;
  // Set where the completion is already on the queue, so a second input
  // settling after the group was done does not queue a second one.
  int32_t queued;
};

struct TsTask {
  void (*resume)(void *);   // the body, re-entered at its dispatch switch
  void *frame;              // the counted heap frame it reads its state from
  void (*drop_frame)(void *);
  TsPromise *promise;
  int32_t parked;           // set by ts_task_park, cleared before each entry
  int32_t done;
  // The promise this task is on the waiter list of, so that abandoning the
  // task can take it back off. A waiter list holds bare pointers, so a task
  // freed while still on one is a use-after-free the next time that promise
  // settles.
  TsPromise *waiting_on;
  // The async generator this task drives, if any. A generator's task outlives
  // any one `next()`: it is entered again for each, and only the end of the
  // body finishes it.
  TsAsyncGen *agen;
  // Cancellation, which is cooperative and observed at suspension points.
  //
  // Atomic because stage four's scheduler runs tasks on more than one thread
  // and the thread that cancels is not the thread that observes. Relaxed is
  // all that is needed: the flag is the whole message, nothing is published
  // alongside it, and a task that misses one turn observes it at the next
  // suspension point. Deciding this now is cheaper than deciding it twice.
  _Atomic int32_t cancelled;
  // What a cancelled task throws when it next reaches a suspension point:
  // whatever `abort` was given, or a `CancellationError` when the cancellation
  // came from a parent rather than a signal.
  void *cancel_reason;
  const TsElemOps *cancel_reason_ops;
  // The task that started this one, and the ones it started, as a tree.
  // Cancelling a task cancels its descendants, and a tree walks that subtree
  // in time proportional to its size. A flat list of every live task would
  // have been a scan per cancellation and a scan per teardown, which for a
  // group of a thousand children is quadratic in the size of the group.
  TsTask *parent;
  TsTask *child_head;
  TsTask *sibling_next, *sibling_prev;
  // The group this task was spawned into, if any. A group's children are
  // reparented onto the group's own task, so they outlive the body that
  // spawned them and are still reachable when the group is joined; this says
  // which of that task's children are the group's rather than its own.
  struct TsGroup *group;
  TsTask *next;
  // The async context this task was started in, which is what makes a store
  // survive an `await`: the body is entered again later, with nothing of the
  // original call left on the stack, and this is where the context it should
  // see comes from. Owned.
  TsAlsFrame *als_ctx;
  // The promise this task was parked on before its body ever ran, which is
  // what `then` does: the turn a reaction owes is spent at registration, so
  // the `await` its body starts with has already been paid for and takes the
  // value rather than yielding again. Cleared the first time it is used.
  TsPromise *reaction_src;
  // Whether this task is a microtask. A promise reaction is; the callback half
  // of `node:fs` and its neighbours is not, node running one of those in the
  // poll phase, and what the difference decides is whether the tick queue is
  // drained before the next microtask. Both ride the ready queue and only this
  // tells them apart.
  int32_t macro;
};

typedef struct TsGroup TsGroup;

// What a task cancelled at a suspension point leaves for its handler.
// `ts_await_value` is the only caller and raises it; the checked half beside
// it branches on the flag instead.
static void set_cancelled(TsTask *t);
static void task_unbind(TsTask *t);
static TsTask *group_owner(TsGroup *g);
typedef struct TsSignal TsSignal;

// One queued `next()`, and the promise it will settle. Requests queue because
// `next()` may be called again before the last one has settled, and running
// one state machine twice at once would interleave it with itself.
//
// `how` is which of the three asked: 0 `next()`, 1 `return()`, 2 `throw(e)`,
// with `e` in `bits` until the body is entered to throw it.
typedef struct AgenStep {
  TsPromise *p;
  struct AgenStep *next;
  int32_t how;
  uint64_t bits;
  const TsElemOps *ops;
} AgenStep;

// An `async function*`. The same state machine `coro.rs` builds for a plain
// generator, suspending at `await` as well as at `yield`, so it needs a task
// underneath: between two yields it can park on a promise and be resumed by
// the scheduler with nobody on the stack.
struct TsAsyncGen {
  int32_t rc;
  int32_t kind;
  void (*resume)(void *);
  void *frame;
  void (*drop_frame)(void *);
  uint64_t value;              // what the last `yield` handed over, as raw bits
  const TsElemOps *value_ops;
  int32_t yielded;             // set by ts_agen_yield, cleared before each entry
  int32_t done;
  int32_t running;             // the body is on the stack right now
  int32_t started;             // entered at least once, so parked at a `yield`
  int32_t closing;             // a `return()` is resuming it, read at the `yield`
  int32_t throwing;            // a `throw(e)` is, with `e` in `pending`
  uint64_t pending;
  const TsElemOps *pending_ops;
  TsTask *task;
  AgenStep *qhead, *qtail;
  // One over something that already answers a step: a stream, whose read is
  // the same promise and the same question about the end. There is no body
  // and no frame; a step is the source's own.
  TsPromise *(*source_step)(void *);
  void *source;
  void (*source_drop)(void *);
};

// What `setTimeout` and `setInterval` answer and what `clearTimeout` takes.
//
// A counted object rather than a number, because that is what node's is and a
// number would have to be looked up in a table this loop does not keep. It
// holds the timer while the timer is armed and is told when it fires, so
// clearing one that has already gone is the no-op node makes it rather than a
// use after free.
typedef struct TsTimeout {
  int32_t rc;
  int32_t kind;
  // Null once the timer has fired or been cleared. Borrowed: the timer heap
  // owns the timer and this only names it.
  struct Timer *timer;
} TsTimeout;

// `setImmediate`, which is node's check phase: a callback that runs after the
// poll and before the next batch of timers.
//
// A list of its own rather than a timer with a zero delay, because a timer is
// ordered against every other timer in the program and this is not: the
// ordering is the whole of what the name is for. The handle and the queue
// entry are one object, which is what node's `Immediate` is, so there is no
// back pointer to keep in step the way `TsTimeout` and `Timer` have one.
typedef struct TsImmediate {
  int32_t rc;
  int32_t kind;
  // The closure, held. Released as soon as it has run or been cleared, so a
  // program holding the handle afterwards holds nothing the callback captured.
  void *cb;
  // The async context it was queued in, which is what the callback sees. Node's
  // rule is where it was scheduled and not where it runs, exactly as for a
  // timer.
  TsAlsFrame *ctx;
  // Whether the loop counts it as work. Node's is referenced until `unref`.
  int32_t refed;
  int32_t cancelled;
  struct TsImmediate *next;
} TsImmediate;

typedef struct Timer {
  double due_ms;
  TsPromise *promise;
  // `setTimeout` used to be a task that awaited a timer and then called back.
  // A task cannot wait inside a C frame any more, and it never needed to: the
  // callback belongs to the timer, and firing it is what the loop already does.
  //
  // The closure is held, not copied. Copying the struct left the environment
  // owned by a value the caller released on the next line, so the callback ran
  // against freed captures the moment it closed over anything.
  void *cb;
  // The same thing for a repeating action of this runtime's own rather than a
  // program's. `fs.watchFile` is one: node polls a stat every interval and
  // there is no descriptor for the poller to hold, so the loop's timer list is
  // where it belongs. `ndrop` releases whatever `nctx` is a reference to.
  void (*native)(void *ctx);
  void *nctx;
  void (*ndrop)(void *ctx);
  // Two timers with the same deadline fire in the order they were made, which
  // `due_ms` cannot say on its own: `setTimeout(f, 0)` twice in a row reads
  // the same clock twice. Node fires those in creation order, and the list
  // used to be a stack, so it fired them backwards.
  uint64_t seq;
  // The async context this timer was armed in, which is what a callback sees
  // when it runs. Node's rule is where it was scheduled and not where it fires,
  // and a timer is the one thing here that is not a task.
  TsAlsFrame *ctx;
  // When it was armed, so `refresh` can work out the delay it was made with
  // without a field for it: the deadline minus this is what was asked for.
  double armed_ms;
  // A repeating timer's period, and zero for one that fires once. `setInterval`
  // re-arms after the callback returns rather than on a fixed grid, which is
  // node's rule: a callback that takes longer than the period does not queue
  // its next call behind itself.
  double repeat_ms;
  // The handle a program holds, so `clearTimeout` can find this timer without
  // a scan and a fired one can say it has already gone. Borrowed: the handle
  // holds the timer, not the other way round, and the timer clears the back
  // pointer before it is freed.
  struct TsTimeout *handle;
  // Whether the loop counts this one as work. `unref` is what a program uses
  // to say a timer should not by itself keep the process up.
  int32_t refed;
  // A timer that will not fire. Nothing used to remove one except firing it,
  // which is why this exists: a five second DNS timeout armed beside a query
  // that answers in two milliseconds would hold the loop open for the other
  // four thousand nine hundred and ninety eight, because a pending timer is
  // one of the four things `ts_run_loop` waits for.
  int32_t cancelled;
} Timer;

// Everything one event loop owns.
//
// There is one today and it is a file-scope object, so `cur_loop()` folds away
// and a field costs what the global it replaced cost. The struct is what keeps
// a second one possible: a loop per thread, sharing nothing, is how a server
// reaches more than one core without the whole-program sharing analysis stage 7
// of `NEXT-CONCURRENCY.md` needs. State that is a property of the *program*
// rather than of one loop stays outside it, which is why the CancellationError
// layout below is not a field.
typedef struct TsGen TsGen;

// One binding of one `AsyncLocalStorage` to one value, and the context it was
// entered from.
//
// A context is a linked list of these rather than a map, because it is copied
// far more often than it is read: every task, timer and microtask captures the
// one in force, and a capture has to be O(1). A read walks the list, which is
// as deep as the program's `run` calls are nested, and that is one or two.
//
// Immutable once built, so a capture is a reference and nothing is ever
// written through two owners.
struct TsAlsFrame {
  int32_t rc;
  int32_t kind;
  struct TsAlsFrame *prev;
  // Which storage this binds. Identity only, never dereferenced and never
  // counted: a frame that kept its storage alive would make an
  // `AsyncLocalStorage` outlive the program's last reference to it, and what
  // decides whether a binding is still readable is whether the program can
  // still name the storage at all.
  const void *als;
  // The storage's generation when this frame was made. A `disable()` moves the
  // storage on and leaves every frame behind it unreadable.
  int32_t generation;
  // The store as a word: a pointer's bits, or a `number`'s own with no
  // operations beside it. A word rather than a pointer because a double is
  // sixty-four bits on every target and a pointer is not.
  uint64_t value;
  const TsElemOps *ops;
};

struct TsiLoopSource {
  struct TsiLoopSource *next;
  struct TsLoop *owner;
  double (*poll)(void *);
  void (*drop)(void *);
  void *ctx;
  double due_ms;
  uint64_t seq;
  bool refed;
  bool running;
  bool removed;
  bool scheduled;
};

typedef enum SourcePhase {
  SOURCE_IDLE,
  SOURCE_POLL,
  SOURCE_CHECK,
  SOURCE_TIMERS,
} SourcePhase;

typedef struct TsLoop {
  // Set for the duration of one `group.spawn(f)`, so the task `f` starts is
  // adopted by the group instead of by whoever called `spawn`. Only the first
  // such task: anything it starts in turn is its own child, which is what makes
  // cancelling the group reach a whole subtree rather than one level.
  TsGroup *adopting;
  TsTask *adopting_caller;
  // Whether this program contains cancellation at all.
  //
  // Set at startup by `ts_set_cancel_layout`, which the emitter calls exactly
  // where it synthesised a `CancellationError`, which it does exactly where the
  // source can reach `AbortController` or `AbortSignal`. So this is a property
  // of the program rather than of what has happened so far, and a program with
  // no cancellation in it never has a task in the tree at all.
  //
  // Deciding it statically rather than on the first `new AbortController()`
  // matters: a task created before that call would otherwise be outside the
  // tree, and cancelling it later would not reach the children it had already
  // started. That is a wrong answer rather than a missing feature.
  //
  // Measured on `benchmarks/micro/await.ts`, a million spawn-and-await pairs:
  // 14 ms without the tree and 16 ms with it, so this is 14% of that benchmark
  // and none of it for a program that does not cancel.
  int32_t cancel_armed;
  // Every live signal. A task holds no reference to what governs it, so this is
  // how a task being freed finds the lists it is on.
  TsSignal *all_signals;
  TsTask *cur_task;
  TsTask *ready_head, *ready_tail;
  // `process.nextTick`, which is not the microtask queue and runs ahead of it:
  // node drains this one to exhaustion before a promise reaction, a timer or a
  // completion callback, and a tick queued from a tick joins the same drain.
  // `ready_head` is the microtask queue, so `queueMicrotask` goes there
  // instead and keeps its place in line among the promise reactions.
  TsTask *tick_head, *tick_tail;
  // The check queue, in two halves. `imm_head` is the batch this turn's check
  // phase runs and `imm_next_head` is what has been queued since it opened: an
  // immediate queued from inside an immediate callback waits for the next turn
  // of the loop rather than joining the batch it came from, which is node's
  // rule and was read off it rather than out of the documentation.
  TsImmediate *imm_head, *imm_tail;
  TsImmediate *imm_next_head, *imm_next_tail;
  // The pool's completions were delivered and the check phase that follows a
  // poll has not opened since. See `pump_once`.
  int polled;
  // The completions of the batch being delivered that have not run yet.
  // Here rather than in a local so one that throws leaves the rest to the
  // next pump.
  TsWork *batch;
  // Close callbacks, run after the check phase. See `tsi_loop_closing`.
  struct TsClosing *closing_head, *closing_tail;
  // How many polls the loop has made, which is what says a close callback's
  // turn has come: libuv runs one at the end of the iteration it was asked
  // for in, after that iteration's poll and check phases.
  uint64_t polls;
  // Whether the loop is past this iteration's poll, in its poll or check
  // phase, so a close asked for now is this iteration's. A timer firing or a
  // close callback running ends it.
  int32_t poll_phase;
  // How many across both halves keep the loop up, which is every one that has
  // neither been cleared nor been `unref`'d. Counted rather than walked,
  // because it is asked at every one of the places that decide whether there
  // is any work left.
  int64_t imm_refed;
  // Handles that keep the loop up on their own, which is node's rule for a
  // socket that is open: it need not be registered with the poller, a
  // paused one being registered for nothing, and it still holds the
  // process until it is closed or `unref`'d. `tsi_loop_ref` and its pair.
  int64_t handles;
  TsiLoopSource *sources;
  uint64_t source_seq;
  SourcePhase source_phase;
  int64_t live_tasks;
  // The pending timers, as a four-ary min-heap on (due_ms, seq).
  //
  // A sorted list made creating one O(n), which is what a server holding a
  // timeout per connection pays on every connection. Four children rather than
  // two because the heap is then shallower and a level is one cache line.
  // Nothing ever removes a timer except firing it, there being no
  // `clearTimeout` here, so no timer has to know where it sits.
  Timer **timers;
  int64_t ntimers, timers_cap;
  // How many of `ntimers` are cancelled, so that a loop holding nothing but
  // those knows it has nothing left to wait for. They are taken off the heap
  // at the top rather than removed where they sit: a cancelled timer under a
  // live one is not what the loop is waiting for anyway.
  int64_t ncancelled;
  uint64_t timer_seq;
  // The timer whose callback is running, innermost first. It is off the heap
  // for the length of the call and node still counts it: a `Timeout` stops
  // being one after its callback returns, which `getActiveResourcesInfo`
  // read from inside that callback shows.
  struct TimerRun *timer_run;
  // The first rejection that reached a count of zero with nothing having taken
  // it, held until the turn it happened in is over. See `ts_promise_drop`.
  void *unhandled_err;
  const TsElemOps *unhandled_err_ops;
  // The generator being driven, so `yield` can reach it without the compiler
  // threading a second argument through every resume point. The same shape as
  // `cur_task`, and for the same reason.
  TsGen *cur_gen;
  // Descriptors, which is the loop's second wakeup source. A zeroed one is
  // unopened, so a program that never registers anything never opens a poller
  // and its waits stay the sleep they always were.
  TsPoll poll;
  // Work finished on a pool thread and posted back here. The third thing that
  // can make a stalled loop move, alongside a timer and a descriptor.
  TsQueue pool;
  // Whether the task now running was resumed by the scheduler rather than
  // entered by a caller that is still on the stack. It decides whether an
  // `await` may skip its turn: a caller waiting below is something that would
  // have run in that turn, and the ready queue does not know about it.
  int32_t from_scheduler;
  // The async context in force right now, which is what `AsyncLocalStorage`
  // reads. Owned: a frame is counted and this is one of the references.
  //
  // It belongs to the loop rather than being a file-scope pointer for the same
  // reason `cur_task` does: two loops on two threads have two of everything a
  // running body can see, and a context is exactly that.
  TsAlsFrame *als_cur;
  // How long this loop has spent waiting for something to happen, and when it
  // started. `performance.eventLoopUtilization` is the whole reason: node
  // reads libuv's `uv_metrics_idle_time`, which is the time in the event
  // provider, and this is the same instant either side of the same wait.
  //
  // The `nanosleep` in `ts_loop_pump` counts too. It stands in for a poll of
  // under a millisecond and is idle by any reading; leaving it out would make
  // a frame loop look busy for the time it spent asleep.
  double idle_ms;
  double loop_start_ms;
  // Coarse monotonic timestamp (ms) cached per poll turn, mirroring libuv's
  // `uv_now(loop)` so timeout bookkeeping avoids per-request `clock_gettime`.
  double now_ms;
  // Whether the microtask queue is part-way through a drain. Node's shape is
  // `do { drain the tick queue; runMicrotasks(); } while (ticks)`, so ticks go
  // first at a turn boundary and not between two microtasks: one queued from
  // inside a microtask joins the next pass. Without this a tick queued beside
  // a `then` ran ahead of it, which is the order after an `await` and not the
  // order at the top of a turn.
  int32_t in_micro;
} TsLoop;

// One per thread. A worker is a `pthread` running this program's own compiled
// code with a loop of its own, so every field above is a property of the
// thread rather than of the process, and the struct being thread-local is what
// makes that true without a pointer being threaded through the runtime.
//
// It costs the same addressing mode the per-thread arena costs and for the
// same reason; `runtime/core.c` has the measurement, which is 1.6% of
// `benchmarks/micro/await.ts` for the two together.
//
// A thread that is not a loop thread must never reach this. It would get a
// zeroed loop of its own, which is silently a second loop rather than a crash,
// so `--rc-check` traps instead: `tsi_loop_claim` is called by the two places
// a loop thread starts and nowhere else.
TSI_PER_THREAD(TsLoop, the_loop, {0});

#ifdef TS_RC_CHECK
static _Thread_local int32_t loop_claimed;
// The main thread owns one before the program's first statement, and a
// constructor is where that is true without the emitter having to say it.
__attribute__((constructor)) static void loop_claim_main(void) { loop_claimed = 1; }
void tsi_loop_claim(void) { loop_claimed = 1; }
[[noreturn]] static void loop_unclaimed(void) {
  fputs("ferrits: the event loop was reached from a thread that does not own one\n", stderr);
  abort();
}
static inline TsLoop *cur_loop(void) {
  if (!loop_claimed) loop_unclaimed();
  return TSI_HERE(the_loop);
}
#else
void tsi_loop_claim(void) {}
static inline TsLoop *cur_loop(void) { return TSI_HERE(the_loop); }
#endif


static double now_ms_f(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return (double)t.tv_sec * 1000.0 + (double)t.tv_nsec / 1e6;
}

TsPromise *ts_promise_new(void) {
  // `tsi_bump_k` rather than `tsi_xalloc_k`, because this is now freed. The
  // free list is segregated by a size rounded up to sixteen, so a block
  // `calloc`ed at exactly `sizeof(TsPromise)` comes back out of it as a larger
  // one: 56 bytes handed to something that writes 64.
  TsPromise *p = tsi_bump_k(sizeof(TsPromise), TS_K_MISC);
  memset(p, 0, sizeof(TsPromise));
  p->rc = 1;
  p->kind = TS_OBJ_PROMISE;
  return p;
}

TsPromise *ts_promise_new_of(const TsElemOps *value_ops) {
  TsPromise *p = ts_promise_new();
  p->value_ops = value_ops;
  return p;
}

void ts_promise_dup(TsPromise *p) {
  tsi_stat_rc(TS_RCS_PROMISE, TS_RCS_DUP);
  if (!p || p->rc == TS_RC_PERSISTENT) {
    tsi_stat_rc(TS_RCS_PROMISE, TS_RCS_INERT);
    return;
  }
#ifdef TS_RC_CHECK
  if (p->rc < 0) rc_fail("dup of a promise whose count is already negative", p);
  if (p->kind != TS_OBJ_PROMISE)
    rc_fail("dup of a promise with a corrupt kind, probably already freed", p);
#endif
  p->rc++;
}

// Reports the rejection recorded above, if there is one, and ends the process
// as node does. Called at each point the event loop is between turns.
static void check_unhandled(void) {
  TsLoop *lp = cur_loop();
  if (!lp->unhandled_err) return;
  void *err = lp->unhandled_err;
  const TsElemOps *ops = lp->unhandled_err_ops;
  lp->unhandled_err = NULL;
  lp->unhandled_err_ops = NULL;
  tsi_uncaught(err, ops, 1);
}

void ts_promise_drop(TsPromise *p) {
  TsLoop *lp = cur_loop();
  tsi_stat_rc(TS_RCS_PROMISE, TS_RCS_DROP);
  if (!p || p->rc == TS_RC_PERSISTENT) {
    tsi_stat_rc(TS_RCS_PROMISE, TS_RCS_INERT);
    return;
  }
#ifdef TS_RC_CHECK
  if (p->rc < 0) rc_fail("drop of a promise whose count is already negative", p);
  if (p->kind != TS_OBJ_PROMISE)
    rc_fail("drop of a promise with a corrupt kind, probably already freed", p);
#endif
  if (--p->rc > 0) return;
  tsi_stat_rc(TS_RCS_PROMISE, TS_RCS_FREED);
  // The references the promise kept for what it settled with go with it. For
  // a rejection that is also what stops an unhandled one leaking its value.
  if (p->state == 1 && p->value_ops && p->value_ops->drop && p->value) {
    void *v;
    memcpy(&v, &p->value, sizeof v);
    p->value_ops->drop(v);
  }
  p->value = 0;
  // A rejection nobody ever took. Node treats that as fatal by default and so
  // does this: printing nothing and exiting zero loses the error entirely,
  // which is the difference between a bug you see and one you do not.
  //
  // Recorded rather than reported, because the promise usually dies part way
  // through a turn and node reports at the end of one. Exiting here instead
  // swallowed whatever the rest of the turn was going to print. The error is
  // held rather than released: the process is about to end and this is the
  // value it has to print.
  if (p->state == 2 && !p->handled && !lp->unhandled_err) {
    lp->unhandled_err = p->error;
    lp->unhandled_err_ops = p->error_ops;
    p->error = NULL;
    p->error_ops = NULL;
  }
  if (p->error_ops && p->error) p->error_ops->drop(p->error);
  p->error = NULL;
  free(p->waiters);
  p->waiters = NULL;
  tsi_bump_free(p, sizeof(TsPromise));
}

TS_ELEM_OPS(ts_elem_promise, TsPromise, ts_promise_dup, ts_promise_drop);

// `new Promise`'s `resolve`. Its environment is the promise, and it outlives
// the local the promise arrived in as a matter of course: `setTimeout(resolve,
// ms)` parks it on the timer list. So it owns a reference rather than
// borrowing one, which is what stops the timer writing into a freed promise.
// A shim rather than a cast, for the same reason the element tables use one:
// calling through a converted function pointer is undefined and is what
// control-flow integrity checks for.
static void promise_edrop(void *p) { ts_promise_drop((TsPromise *)p); }

void *ts_promise_closure(void *code, void *promise) {
  TsClosureRef *c = ts_closure_new(code, promise);
  c->edrop = promise_edrop;
  ts_promise_dup((TsPromise *)promise);
  return c;
}

// A task joins its parent's child list when it is created and leaves when it
// is freed. `parent` is whoever was running at the time, which is what makes
// cancelling a scope reach the work it started.
static void task_register(TsTask *t) {
  TsLoop *lp = cur_loop();
  if (!lp->cancel_armed) return;
  TsTask *p = lp->cur_task;
  if (lp->adopting && p == lp->adopting_caller) {
    t->group = lp->adopting;
    p = group_owner(lp->adopting);
    lp->adopting = NULL;
  }
  t->parent = p;
  if (!p) return;
  t->sibling_next = p->child_head;
  if (p->child_head) p->child_head->sibling_prev = t;
  p->child_head = t;
  // A task started by a task that is already cancelled is born cancelled:
  // otherwise the child would run to completion after its parent gave up.
  if (atomic_load_explicit(&p->cancelled, memory_order_relaxed)) {
    atomic_store_explicit(&t->cancelled, 1, memory_order_relaxed);
    t->cancel_reason = p->cancel_reason;
    t->cancel_reason_ops = p->cancel_reason_ops;
    if (t->cancel_reason_ops && t->cancel_reason) t->cancel_reason_ops->dup(t->cancel_reason);
  }
}

static void task_unregister(TsTask *t) {
  TsLoop *lp = cur_loop();
  if (!lp->cancel_armed) return;
  if (t->sibling_prev) t->sibling_prev->sibling_next = t->sibling_next;
  else if (t->parent) t->parent->child_head = t->sibling_next;
  if (t->sibling_next) t->sibling_next->sibling_prev = t->sibling_prev;
  t->sibling_prev = t->sibling_next = NULL;
  // A child outliving its parent would be left pointing at freed memory.
  for (TsTask *c = t->child_head; c; c = c->sibling_next) c->parent = NULL;
  t->child_head = NULL;
  t->parent = NULL;
  // A signal that governs this task holds a bare pointer to it, so the task
  // takes itself off before it is freed. Programs that never make one pay a
  // null test.
  if (lp->all_signals) task_unbind(t);
  // Whatever is still waiting to be thrown at a suspension point this task
  // will never reach.
  if (t->cancel_reason_ops && t->cancel_reason) t->cancel_reason_ops->drop(t->cancel_reason);
  t->cancel_reason = NULL;
  t->cancel_reason_ops = NULL;
}

static void ready_push(TsTask *t) {
  TsLoop *lp = cur_loop();
  t->next = NULL;
  if (lp->ready_tail) lp->ready_tail->next = t;
  else lp->ready_head = t;
  lp->ready_tail = t;
}

static void tick_push(TsTask *t) {
  TsLoop *lp = cur_loop();
  t->next = NULL;
  if (lp->tick_tail) lp->tick_tail->next = t;
  else lp->tick_head = t;
  lp->tick_tail = t;
}

// What one input settling tells its group. Shared with the arming pass, which
// asks the same of an input that had already settled before the call.
static void group_note(TsGroupWait *g, TsPromise *p, int32_t state) {
  if (!g->first) g->first = p;
  if (state == 2 && !g->failed) {
    g->failed = 1;
    g->bad = p;
  }
  if (state == 1 && !g->good) g->good = p;
}

// Whether this group has its answer.
static int group_ready(const TsGroupWait *g) {
  switch (g->kind) {
    // The first to settle however it settled, so an empty race never does,
    // which is what JavaScript answers.
    case TS_GROUP_RACE: return g->first != NULL;
    // The first to fulfil, or every one of them having rejected.
    case TS_GROUP_ANY:
    case TS_GROUP_FIRST_OK: return g->good != NULL || g->pending == 0;
    // Every input, however each settled.
    case TS_GROUP_SETTLED: return g->pending == 0;
    // Every input, or the first rejection.
    default: return g->failed || g->pending == 0;
  }
}

static void group_finish(void *ctx);
static void group_free(void *ctx);

// A group whose answer is in, queued for the next microtask.
//
// A microtask rather than here, and that is the ordering rather than caution:
// node's combinators attach a reaction to each input, so the output settles
// one tick after the last input and the `await` on it resumes one tick after
// that. Settling inline would put both a tick early, which
// `examples/conformance/combinator_order.ts` can see.
static void group_wake(TsGroupWait *g) {
  if (g->queued || !g->out || !group_ready(g)) return;
  g->queued = 1;
  tsi_defer(group_finish, g, group_free);
}

static void settle(TsPromise *p, int32_t state, uint64_t v, void *err,
                   const TsElemOps *err_ops) {
  if (p->state) return;
  p->state = state;
  p->value = v;
  p->error = err;
  p->error_ops = err_ops;
  for (TsGroupReg *r = p->groups; r;) {
    TsGroupReg *next = r->next;
    TsGroupWait *g = r->g;
    r->g = NULL;
    r->next = NULL;
    g->pending--;
    group_note(g, p, state);
    group_wake(g);
    r = next;
  }
  p->groups = NULL;
  for (int32_t i = 0; i < p->nwaiters; i++) {
    p->waiters[i]->waiting_on = NULL;
    ready_push(p->waiters[i]);
  }
  p->nwaiters = 0;
}

void ts_promise_resolve(TsPromise *p, uint64_t v) { settle(p, 1, v, NULL, NULL); }

// A rejection carrying an error the caller already holds a reference to, which
// is what `ts_promise_take_error` hands over.
//
// Forwarding one promise's failure to another is what wanted it: rejecting
// with `tsi_promise_settle_error` would build a second `Error` from the first
// one's text and lose everything else about it, and `ts_reject_unknown` takes a
// reference of its own, which leaves the caller's.
void tsi_promise_reject_owned(TsPromise *p, void *err) {
  if (p->state) {
    if (tsi_error_ops && err) tsi_error_ops->drop(err);
    return;
  }
  settle(p, 2, 0, err, tsi_error_ops);
}

void tsi_promise_reject_with(TsPromise *p, void *reason, const TsElemOps *ops) {
  if (p->state) {
    if (ops && ops->drop && reason) ops->drop(reason);
    return;
  }
  settle(p, 2, 0, reason, ops);
}

static void ts_promise_reject(TsPromise *p, void *err, const TsElemOps *ops) {
  settle(p, 2, 0, err, ops);
}

// The catch-all the emitter puts at the top of every coroutine body. Anything
// escaping an async function has to become a rejected promise: the scheduler
// is not on this stack and has no way to receive an exception.
//
// The value is read from `tsi_exc` rather than passed, so nothing counted
// appears in the pad and the release pass has nothing to place there. The
// reference the `throw` handed over travels on into the promise, and whoever
// awaits it takes ownership in turn.
void ts_task_reject_current(void) {
  TsLoop *lp = cur_loop();
  if (lp->cur_task && lp->cur_task->promise)
    ts_promise_reject(lp->cur_task->promise, tsi_exc, tsi_exc_ops);
}

// Settling from outside the body: the caller lends its value, so the promise
// takes a reference of its own. A coroutine's `return` is the other case and
// hands its reference straight over, which is why `ts_task_resolve` does not
// do this.
static void promise_own_value(TsPromise *p, uint64_t v) {
  if (!p->value_ops || !p->value_ops->dup || !v) return;
  void *raw;
  memcpy(&raw, &v, sizeof raw);
  p->value_ops->dup(raw);
}

TsPromise *tsi_promise_for_str(void) { return ts_promise_new_of(&ts_elem_str); }

void tsi_promise_settle_str(TsPromise *p, TsString *s) {
  uint64_t bits = 0;
  memcpy(&bits, &s, sizeof s);
  // Handed over rather than lent: the completion built this string and holds
  // the only reference to it.
  settle(p, 1, bits, NULL, NULL);
}

TsPromise *tsi_promise_for_void(void) { return ts_promise_new_of(NULL); }

// Nothing crosses, so there is nothing to hand over: the completion has
// already done whatever the promise was waiting for.
void tsi_promise_settle_void(TsPromise *p) { settle(p, 1, 0, NULL, NULL); }

TsPromise *tsi_promise_for_array(void) { return ts_promise_new_of(&ts_elem_array); }

void tsi_promise_settle_array(TsPromise *p, TsArray *a) {
  uint64_t bits = 0;
  memcpy(&bits, &a, sizeof a);
  // Handed over rather than lent, exactly as the string case is.
  settle(p, 1, bits, NULL, NULL);
}

// A number is not counted, so the promise needs no operations for it. What it
// does need is the representation: a promise carries a `number` as the bits of
// a double, whether or not the code awaiting it holds numbers as integers, and
// `crates/ferrits/build.rs` unpacks it that way at every await.
TsPromise *tsi_promise_for_num(void) { return ts_promise_new_of(&ts_elem_f64); }

void tsi_promise_settle_num(TsPromise *p, double v) {
  uint64_t bits = 0;
  memcpy(&bits, &v, sizeof v);
  settle(p, 1, bits, NULL, NULL);
}

TsPromise *tsi_promise_for(const TsElemOps *ops) { return ts_promise_new_of(ops); }

void tsi_promise_handled(TsPromise *p) {
  if (p) p->handled = 1;
}

void ts_promise_mark_handled(TsPromise *p);
void ts_promise_mark_handled(TsPromise *p) {
  tsi_promise_handled(p);
}

// Handed over rather than lent, exactly as the string and array cases are.
void tsi_promise_settle_ptr(TsPromise *p, void *v) {
  uint64_t bits = 0;
  memcpy(&bits, &v, sizeof v);
  settle(p, 1, bits, NULL, NULL);
}

// A failure that has to reach a `catch`, laid out as the program's own `Error`
// so `instanceof` and `.message` both answer on it. The layout comes from
// `ts_set_error_layout`, exactly as a synthesised CancellationError's does.
void tsi_promise_settle_error(TsPromise *p, const char *message) {
  if (!tsi_error_size) {
    trap("a runtime call failed but the program declares no Error to reject with");
  }
  settle(p, 2, 0, tsi_error_new(message), tsi_error_ops);
}

TsPromise *ts_promise_resolved(uint64_t v, const TsElemOps *value_ops) {
  TsPromise *p = ts_promise_new_of(value_ops);
  promise_own_value(p, v);
  settle(p, 1, v, NULL, NULL);
  return p;
}

// The same as `ts_promise_resolved` for a value that is already a pointer.
//
// Handing one over as raw bits first loses its liveness: the release pass sees
// the local's last read at the conversion and releases it there, before the
// promise this hands it to has taken its own reference. Passing the pointer
// means the local dies at the call instead, which is a place the pass knows to
// put the release after.
// `ts_promise_resolved` for a value whose reference the caller is handing over
// rather than lending. `ts_promise_take_value` already took one, so duping
// again would leave the value held twice and released once.
TsPromise *ts_promise_resolved_owned(uint64_t v, const TsElemOps *value_ops) {
  TsPromise *p = ts_promise_new_of(value_ops);
  settle(p, 1, v, NULL, NULL);
  return p;
}

TsPromise *ts_promise_resolved_obj(void *v, const TsElemOps *value_ops) {
  uint64_t bits;
  memcpy(&bits, &v, sizeof bits);
  return ts_promise_resolved(bits, value_ops);
}

static void wait_on(TsPromise *p, TsTask *t) {
  p->handled = 1;
  t->waiting_on = p;
  if (p->nwaiters == p->wcap) {
    p->wcap = p->wcap ? p->wcap * 2 : 2;
    p->waiters = realloc(p->waiters, sizeof(TsTask *) * (size_t)p->wcap);
    if (!p->waiters) trap("out of memory");
  }
  p->waiters[p->nwaiters++] = t;
}

static void pump_once(int block);

typedef struct TsClosing {
  struct TsClosing *next;
  void (*fn)(void *);
  void (*discard)(void *);
  void *ctx;
  uint64_t after;
} TsClosing;

void tsi_loop_closing(void (*fn)(void *), void (*discard)(void *), void *ctx) {
  TsLoop *lp = cur_loop();
  TsClosing *c = tsi_bump_k(sizeof(TsClosing), TS_K_MISC);
  c->next = NULL;
  c->fn = fn;
  c->discard = discard;
  c->ctx = ctx;
  c->after = lp->poll_phase ? lp->polls - 1 : lp->polls;
  if (lp->closing_tail) lp->closing_tail->next = c;
  else lp->closing_head = c;
  lp->closing_tail = c;
}

// One close callback, not the batch, so the ticks and microtasks each one
// queues are drained before the next, as node does after every callback. Only
// once the loop has polled since it was asked for: a socket closed while
// another's connect is in flight hears that connect first, as under node.
static int run_one_closing(TsLoop *lp) {
  TsClosing *c = lp->closing_head;
  if (!c || c->after == lp->polls) return 0;
  lp->closing_head = c->next;
  if (!lp->closing_head) lp->closing_tail = NULL;
  lp->poll_phase = 0;
  void (*fn)(void *) = c->fn;
  void *ctx = c->ctx;
  tsi_bump_free(c, sizeof(TsClosing));
  fn(ctx);
  return 1;
}

// A task that has run to the end of its body. Its promise settles if the body
// did not settle it, and the frame it was holding is released, which is what
// releases every value spilled into it.
static void finish_task(TsTask *t) {
  if (t->promise && !t->promise->state) ts_promise_resolve(t->promise, 0);
  if (t->frame && t->drop_frame) t->drop_frame(t->frame);
  t->frame = NULL;
  ts_promise_drop(t->promise);
  t->promise = NULL;
  t->done = 1;
  tsi_als_release(t->als_ctx);
  t->als_ctx = NULL;
  task_unregister(t);
  cur_loop()->live_tasks--;
  tsi_bump_free(t, sizeof(TsTask));
}

// --------------------------------------------------- the async context
//
// `AsyncLocalStorage`, which is a value that follows a task across an `await`.
//
// The rule node states is that a callback sees the context that was in force
// where it was *scheduled*, not where it runs. So every task captures the
// current context when it is made and installs it when it is entered, and a
// timer and a microtask do the same. That is the whole mechanism: there is no
// hook list, no async id and no resource tree, and the three of those are
// refused by name in `crates/ferrits/src/api/async_hooks.rs` rather than approximated.

// The storage object itself. It holds nothing: a store lives in the context
// frames, not here, and what this is for is identity. Two `AsyncLocalStorage`
// values are different stores because they are different pointers.
typedef struct TsAls {
  int32_t rc;
  int32_t kind;
  // What `disable()` moves, and what a frame has to match to be read.
  //
  // Node describes `disable()` as removing this storage from every ongoing
  // execution, and a later `run` as bringing it back. A flag cannot say both:
  // it would make the frames a still-open `run` left behind readable again.
  // A counter does, and it costs a compare on a walk that is one or two deep.
  int32_t generation;
} TsAls;

void *ts_als_new(void) {
  TsAls *a = ts_alloc((int64_t)sizeof(TsAls));
  a->rc = 1;
  a->kind = TS_OBJ_ALS;
  a->generation = 0;
  return a;
}

void ts_als_dup(void *p) {
  TsAls *a = p;
  if (!a || a->rc == TS_RC_PERSISTENT) return;
  a->rc++;
}

void ts_als_drop(void *p) {
  TsAls *a = p;
  if (!a || a->rc == TS_RC_PERSISTENT) return;
  if (--a->rc > 0) return;
  ts_free(a, (int64_t)sizeof(TsAls));
}

TS_ELEM_OPS(ts_elem_als, void, ts_als_dup, ts_als_drop);

static void als_frame_dup(TsAlsFrame *f) {
  if (!f) return;
  f->rc++;
}

static void als_frame_drop(TsAlsFrame *f) {
  while (f && --f->rc == 0) {
    if (f->ops && f->ops->drop) f->ops->drop(tsi_word_ptr(f->value));
    TsAlsFrame *prev = f->prev;
    ts_free(f, (int64_t)sizeof(TsAlsFrame));
    f = prev;
  }
}

// The context a task, a timer or a microtask should run in, taken where it is
// scheduled. Answers a reference the caller owns.
TsAlsFrame *tsi_als_capture(void) {
  TsAlsFrame *f = cur_loop()->als_cur;
  als_frame_dup(f);
  return f;
}

void tsi_als_release(TsAlsFrame *f) { als_frame_drop(f); }

// Installs a captured context for the duration of one entry, answering what
// was there so the caller can put it back. The reference stays the caller's:
// what is installed is borrowed for the length of the call.
TsAlsFrame *tsi_als_install(TsAlsFrame *f) {
  TsLoop *lp = cur_loop();
  TsAlsFrame *was = lp->als_cur;
  lp->als_cur = f;
  return was;
}

void tsi_als_restore(TsAlsFrame *was) { cur_loop()->als_cur = was; }

// `als.run(store, fn)`: the binding is pushed, the body runs, and the binding
// is popped whether the body returned or threw. The compiler emits the pop
// twice for that reason, on the ordinary edge and on the landing pad, which is
// what `crates/ferrits/src/build/lower/async_hooks.rs` is.
//
// The frame takes its own reference to the store rather than the caller's,
// which is what `ts_map_insert` does with a key and for the same reason: the
// argument at the call is a value the program still holds, and the release
// pass has already placed a drop for it.
static void *als_enter_word(void *als, uint64_t value, const TsElemOps *ops) {
  TsLoop *lp = cur_loop();
  if (ops && ops->dup) ops->dup(tsi_word_ptr(value));
  TsAlsFrame *f = ts_alloc((int64_t)sizeof(TsAlsFrame));
  f->rc = 1;
  f->kind = TS_OBJ_ALSFRAME;
  f->prev = lp->als_cur;
  f->als = als;
  // A `run` after a `disable` brings the storage back, which is node's own
  // wording, so the frame is made at the generation the storage is on now.
  f->generation = als ? ((const TsAls *)als)->generation : 0;
  f->value = value;
  f->ops = ops;
  // The frame owns its tail, so a context captured while this one is current
  // keeps the whole chain alive.
  als_frame_dup(f->prev);
  void *was = lp->als_cur;
  lp->als_cur = f;
  return was;
}

void *ts_als_enter(void *als, void *value, const TsElemOps *ops) {
  return als_enter_word(als, tsi_ptr_word(value), ops);
}

// The other half, given what `ts_als_enter` answered. What it drops is the
// frame `enter` made, which is the one currently installed.
//
// `ts_als_exit` pushes nothing, so what is installed then is the null frame
// and the drop is a no-op, which is why one leave serves both.
void ts_als_leave(void *was) {
  TsLoop *lp = cur_loop();
  TsAlsFrame *f = lp->als_cur;
  lp->als_cur = was;
  als_frame_drop(f);
}

// `als.getStore()`, which is the walk. A reference is taken for the caller,
// because what comes back is a value the program then holds.
void *ts_als_get(void *als) {
  const TsAls *a = als;
  for (TsAlsFrame *f = cur_loop()->als_cur; f; f = f->prev) {
    if (f->als != als) continue;
    if (a && f->generation != a->generation) continue;
    void *value = tsi_word_ptr(f->value);
    if (f->ops && f->ops->dup) f->ops->dup(value);
    return value;
  }
  return NULL;
}

// The same, for a store that is a `number`.
//
// A frame's value is a word and a double is the same eight bytes, so the
// bits go in the slot with null operations: nothing counts a number and
// nothing here ever dereferences a value. `AsyncLocalStorage<number>` is an
// ordinary node program and refusing it was a divergence rather than a limit.
//
// It is a pair of helpers rather than a cast at the call because of the read:
// a stored `0` and no frame at all are the same word, so only the walk can say
// which it found, and `absent` is the caller's own encoding of `undefined` for
// a `number`.
void *ts_als_enter_num(void *als, double v) {
  uint64_t bits;
  memcpy(&bits, &v, sizeof bits);
  return als_enter_word(als, bits, NULL);
}

void ts_als_enter_with_num(void *als, double v) { (void)ts_als_enter_num(als, v); }

double ts_als_get_num(void *als, double absent) {
  const TsAls *a = als;
  for (TsAlsFrame *f = cur_loop()->als_cur; f; f = f->prev) {
    if (f->als != als) continue;
    if (a && f->generation != a->generation) continue;
    double d;
    memcpy(&d, &f->value, sizeof d);
    return d;
  }
  return absent;
}

// `als.enterWith(store)`, which node describes as entering a context for the
// rest of the current synchronous execution and everything it schedules. There
// is nothing to give back: the frame stays current until whatever entered the
// task that called this leaves.
void ts_als_enter_with(void *als, void *value, const TsElemOps *ops) {
  (void)ts_als_enter(als, value, ops);
}

// `als.exit(fn)`, which node describes as running the body outside every
// context. The empty one is the null frame, so this is `enter` with nothing to
// push: what comes back is what to put back.
void *ts_als_exit(void *unused) {
  (void)unused;
  TsLoop *lp = cur_loop();
  TsAlsFrame *was = lp->als_cur;
  lp->als_cur = NULL;
  return was;
}

void ts_als_disable(void *als) {
  TsAls *a = als;
  if (a) a->generation++;
}

// What an `AsyncResource` holds: the context in force where it was made. The
// same frame chain, under a name of its own so the surface reads as node's.
void *ts_async_resource_new(void) { return tsi_als_capture(); }

void ts_async_resource_dup(void *p) { als_frame_dup(p); }
void ts_async_resource_drop(void *p) { als_frame_drop(p); }

TS_ELEM_OPS(ts_elem_alsframe, void, ts_async_resource_dup, ts_async_resource_drop);

// `resource.runInAsyncScope(fn)`, and the restore that goes with it. The same
// two-call shape `run` has and for the same reason.
void *ts_async_resource_enter(void *ctx) { return tsi_als_install(ctx); }

void ts_async_resource_leave(void *was) { tsi_als_restore(was); }

double ts_async_resource_id(void *p) {
  return p ? (double)((((uintptr_t)p >> 4) & 0x7fffffff) + 2) : 1.0;
}

double ts_async_resource_trigger_id(void *p) {
  TsAlsFrame *f = (TsAlsFrame *)p;
  if (!f || !f->prev) return 1.0;
  return (double)((((uintptr_t)f->prev >> 4) & 0x7fffffff) + 2);
}

void *ts_async_resource_emit_destroy(void *p) {
  ts_async_resource_dup(p);
  return p;
}

static void agen_after_step(TsAsyncGen *g);

// Enter a body, at its start or at whichever `await` parked it. The body
// returns either because it parked again or because it finished, and `parked`
// is how it says which.
//
// An async generator has a third way out: it reached a `yield`, which neither
// parks nor finishes. Its task is entered once per `next()` rather than once,
// so what happens afterwards is its own.
// `scheduled` is whether this is the loop resuming a parked task, as against a
// spawner running a body up to its first `await`. Only the first kind may skip
// an empty turn: the second has a caller on the stack waiting to carry on, and
// carrying on is what the turn is for.
static void enter_as(TsTask *t, int scheduled) {
  TsLoop *lp = cur_loop();
  TsTask *prev = lp->cur_task;
  int32_t was = lp->from_scheduler;
  // The context a body sees is the one that was in force where the task was
  // made, not where it happens to be resumed. That is the whole of what makes
  // an `AsyncLocalStorage` store survive an `await`.
  TsAlsFrame *was_ctx = lp->als_cur;
  lp->als_cur = t->als_ctx;
  lp->from_scheduler = scheduled;
  lp->cur_task = t;
  t->parked = 0;
  TsAsyncGen *agen = t->agen;
  int32_t was_running = agen ? agen->running : 0;
  if (agen) {
    agen->yielded = 0;
    agen->running = 1;
  }
  t->resume(t->frame);
  lp->cur_task = prev;
  lp->als_cur = was_ctx;
  lp->from_scheduler = was;
  if (agen) {
    agen->running = was_running;
    agen_after_step(agen);
    return;
  }
  if (!t->parked) finish_task(t);
}

// Everything but the scheduler enters a body with a caller behind it.
static void enter(TsTask *t) { enter_as(t, 0); }

// JavaScript runs an async body synchronously up to its first `await`, so the
// spawner enters it here rather than queueing it.
TsPromise *ts_spawn(void (*entry)(void *), void *frame, void (*drop_frame)(void *),
                    const TsElemOps *value_ops) {
  TsTask *t = tsi_bump_k(sizeof(TsTask), TS_K_TASK);
  memset(t, 0, sizeof(TsTask));
  // Taken where the task is made rather than where it runs, which is node's
  // rule for what a callback sees.
  t->als_ctx = tsi_als_capture();
  t->resume = entry;
  t->frame = frame;
  t->drop_frame = drop_frame;
  t->promise = ts_promise_new_of(value_ops);
  // Two owners: this task, until it finishes, and whoever the spawner hands
  // the promise back to.
  ts_promise_dup(t->promise);
  task_register(t);
  cur_loop()->live_tasks++;
  TsPromise *p = t->promise;
  enter(t);
  return p;
}

// A continuation the runtime itself owns, entered when `p` settles.
//
// Everything that waits in this loop is either compiled code with a resume
// point or a completion posted from a pool thread. This is the third kind, and
// it exists because the HTTP server calls a handler that may answer a promise:
// there was no way for C to say "carry on when this settles" without one.
//
// A task is the right shape for it. `resume` is a C function rather than a
// body the compiler split at an `await`, and the scheduler cannot tell the
// difference: it enters the task when the promise settles, and `finish_task`
// releases `ctx` through `drop` afterwards. So `resume` reads what it needs and
// leaves the freeing alone.
void tsi_promise_continue(TsPromise *p, void (*resume)(void *), void *ctx,
                          void (*drop)(void *)) {
  TsTask *t = tsi_bump_k(sizeof(TsTask), TS_K_TASK);
  memset(t, 0, sizeof(TsTask));
  // Taken where the task is made rather than where it runs, which is node's
  // rule for what a callback sees.
  t->als_ctx = tsi_als_capture();
  t->resume = resume;
  t->frame = ctx;
  t->drop_frame = drop;
  task_register(t);
  cur_loop()->live_tasks++;
  // This is what takes the outcome, so a rejection it is about to look at is
  // not also reported as one nobody did.
  p->handled = 1;
  t->parked = 1;
  // A promise that has already settled readied its waiters when it did, so
  // there is no list left to join.
  if (p->state) ready_push(t);
  else wait_on(p, t);
}

// `ts_spawn` for a `then` reaction.
//
// Two things separate a reaction from an ordinary task, and both matter for
// ordering.
//
// It never runs in the turn that registered it. `ts_spawn` enters the body,
// because JavaScript runs an async body up to its first `await`; entering here
// would call the callback inside `then` itself whenever the source had already
// settled, so `p.then(f); console.log("after")` printed them the wrong way
// round.
//
// But it *registers* in that turn. Queueing it instead would put it on the
// source's waiter list only once it ran, so an `await` of the same promise
// written after the `then` would be registered first and resume first. Node
// attaches the reaction immediately and defers only the callback, so this
// parks the task on the source here, in the order the `then`s are written.
static TsPromise *spawn_reaction(void (*entry)(void *), void *frame,
                                 void (*drop_frame)(void *),
                                 const TsElemOps *value_ops, TsPromise *src,
                                 int32_t macro) {
  TsTask *t = tsi_bump_k(sizeof(TsTask), TS_K_TASK);
  memset(t, 0, sizeof(TsTask));
  t->macro = macro;
  // Taken where the task is made rather than where it runs, which is node's
  // rule for what a callback sees.
  t->als_ctx = tsi_als_capture();
  t->resume = entry;
  t->frame = frame;
  t->drop_frame = drop_frame;
  t->promise = ts_promise_new_of(value_ops);
  ts_promise_dup(t->promise);
  task_register(t);
  cur_loop()->live_tasks++;
  TsPromise *p = t->promise;
  // Either way the task has now spent the turn a reaction owes, which is what
  // `ts_await_ready` reads: its body starts with an `await` of this promise
  // and that `await` must not yield a second time.
  t->reaction_src = src;
  if (src->state) {
    // Already settled, so there is no list to join: it runs next turn. A
    // callback node did not have to wait for is one it defers with
    // `process.nextTick`, `dns.lookup` of a host that is already an address
    // being the one here, so it joins the tick queue in the order it was
    // registered rather than the microtasks.
    src->handled = 1;
    if (macro) tick_push(t);
    else ready_push(t);
  } else {
    wait_on(src, t);
    t->parked = 1;
  }
  return p;
}

// `then`, `catch` and `finally`, whose reactions are microtasks.
TsPromise *ts_spawn_reaction(void (*entry)(void *), void *frame,
                             void (*drop_frame)(void *),
                             const TsElemOps *value_ops, TsPromise *src) {
  return spawn_reaction(entry, frame, drop_frame, value_ops, src, 0);
}

// The callback half of `node:fs` and its neighbours, which is the promise half
// plus a continuation here and a poll-phase callback in node.
//
// The difference a program can see is one thing: a `process.nextTick` queued
// inside one runs *before* a `then` queued beside it there, and a microtask
// says the drain is part-way through, so the tick queue is not looked at again
// until it is exhausted. Everything else about the two is the same.
TsPromise *ts_spawn_callback(void (*entry)(void *), void *frame,
                             void (*drop_frame)(void *),
                             const TsElemOps *value_ops, TsPromise *src) {
  return spawn_reaction(entry, frame, drop_frame, value_ops, src, 1);
}

void ts_task_resolve(uint64_t v) {
  TsLoop *lp = cur_loop();
  if (lp->cur_task && lp->cur_task->promise)
    ts_promise_resolve(lp->cur_task->promise, v);
}

int32_t ts_promise_settled(TsPromise *p) { return p->state != 0; }

// Which way it settled, for a completion written in C that has to forward one
// promise's outcome to another. `ts_promise_settled` answers whether, not
// which, and reading it as the state is what made a rejected handshake resolve
// its caller with a null socket.
int32_t tsi_promise_state(const TsPromise *p) { return p->state; }

// The slow half of `await`: the promise is still pending, so this task goes on
// its waiter list and the body returns. Everything live across the `await` is
// already in the frame by the time this runs.
void ts_task_park(TsPromise *p) {
  TsLoop *lp = cur_loop();
  if (!lp->cur_task) return;
  // A cancelled task must not join a waiter list: the promise may never settle
  // and the cancellation would then never be observed. It is queued instead,
  // so the scheduler re-enters the body at its resume point and
  // `ts_await_value` raises there, through a terminator that has a landing
  // pad. Raising here would not do: this is a plain call in the park block
  // with no unwind edge, so the exception would walk past the frame's
  // cleanups and out of `enter` into the event loop, which has no handler.
  //
  if (lp->cancel_armed
      && atomic_load_explicit(&lp->cur_task->cancelled, memory_order_relaxed)) {
    // Nothing is going to take this outcome, and the task did ask for it, so
    // it is not an unhandled rejection either.
    p->handled = 1;
    lp->cur_task->parked = 1;
    ready_push(lp->cur_task);
    return;
  }
  // A promise that has already settled has no waiter list left to join: it
  // readied everyone at the moment it settled. The task goes straight back on
  // the ready queue instead, which is what makes `await` of a settled promise
  // still cost a turn.
  //
  // It has to cost one. `await` yields whatever it is given, so
  // `f(); console.log(2)` where `f` awaits a resolved promise prints 2 before
  // whatever follows the await, and taking the value inline printed it after.
  // That is promise ordering, which the contract says is node's, and it was
  // wrong here for the sake of a fast path that skipped the turn.
  if (p->state) {
    lp->cur_task->parked = 1;
    ready_push(lp->cur_task);
    return;
  }
  wait_on(p, lp->cur_task);
  lp->cur_task->parked = 1;
}

// Whether this `await` may take its value without yielding.
//
// Only one shape may: a `then` reaction, whose body is an `await` of the
// promise it was registered on. `ts_spawn_reaction` parked it on that promise
// before the body ever ran, so the turn the reaction owes has already been
// spent and entering the body *is* the resumption. Yielding again would put it
// behind an `await` of the same promise written after the `then`, which is the
// opposite of the order node produces.
//
// Every other `await` yields, settled or not. That is what `await` means.
int32_t ts_await_ready(TsPromise *p) {
  TsLoop *lp = cur_loop();
  if (!p->state) return 0;
  if (lp->cur_task && lp->cur_task->reaction_src == p) {
    lp->cur_task->reaction_src = NULL;
    return 1;
  }
  // The other case, and the one that costs nothing to be right about: a turn
  // is observable only if something else could run in it. Two things could.
  // The ready queue is the microtask queue, and node drains that before it
  // looks at a timer or a completed read, so an empty one means no other task
  // may run first. And a body entered by a spawner has that spawner waiting on
  // the stack below it, which is what `from_scheduler` asks about: yielding
  // there returns to a caller that goes on to do observable things, and
  // `resolved(); log("after")` prints them the wrong way round without it.
  //
  // With both answered, yielding to an empty queue and being resumed by the
  // loop is the same program as carrying on, and carrying on is a third
  // faster. `tests/conformance/await_ordering.ts` holds every line of this
  // paragraph, one section each.
  return lp->from_scheduler && !lp->ready_head && !lp->tick_head;
}

// The fast half, and the only half a settled promise ever reaches.
// Handing the value over with a reference already taken.
//
// The bits are just an integer, so nothing downstream knows the promise is
// what keeps the value alive: the release pass sees the promise die at this
// very call and frees the value before the caller has read it out. Taking the
// reference here, rather than leaving the caller to, is what makes the order
// stop mattering. `produces_owned` says the same thing on the other side.
// The outcome of an `await`, reported rather than raised.
//
// A rejection crossing this frame is `_Unwind_RaiseException` and the
// `_Unwind_Find_FDE` search under it, which `perf` puts at 40% of an `await`
// that rejects, and the search is for a handler the compiler has already
// found: `Term::Await` carries the pad it would unwind into. So a caller whose
// handler is in its own frame asks for the outcome and branches, and what it
// reads is `tsi_exc` and `tsi_exc_ops`, which is what the raise would have set
// before it started looking.
//
// `*failed` is written on both paths, so a caller need not clear it first.
uint64_t ts_await_value_or(TsPromise *p, int32_t *failed) {
  TsLoop *lp = cur_loop();
  *failed = 0;
  // Every suspension point is a cancellation point, whether the promise had
  // settled or the task parked on it and was resumed.
  if (lp->cancel_armed && lp->cur_task
      && atomic_load_explicit(&lp->cur_task->cancelled, memory_order_relaxed)) {
    set_cancelled(lp->cur_task);
    *failed = 1;
    return 0;
  }
  p->handled = 1;
  if (p->state == 2) {
    // The promise keeps its own reference, so awaiting the same rejection
    // twice hands over a live value both times rather than a freed one the
    // second.
    if (p->error_ops && p->error) p->error_ops->dup(p->error);
    tsi_exc = p->error;
    tsi_exc_ops = p->error_ops;
    *failed = 1;
    return 0;
  }
  if (p->value_ops && p->value_ops->dup && p->value) {
    void *raw;
    memcpy(&raw, &p->value, sizeof raw);
    p->value_ops->dup(raw);
  }
  return p->value;
}

// The same, raising, which is what a frame with no handler of its own needs.
// One body under both, so the two cannot come to disagree about what an
// `await` of a rejection settles with.
uint64_t ts_await_value(TsPromise *p) {
  int32_t failed;
  uint64_t v = ts_await_value_or(p, &failed);
  if (failed) ts_throw(tsi_exc, tsi_exc_ops);
  return v;
}

const TsElemOps *ts_promise_value_ops(const TsPromise *p) {
  return p->value_ops;
}

// The reference an `await` handed over, given back where the program holds
// the answer as `void`. A function typed to answer `Promise<void>` may answer
// a promise of anything, as a handler read through `Function` does, and what
// that promise settled with is still counted.
void ts_promise_release_value(TsPromise *p, uint64_t bits) {
  if (!bits || !p->value_ops || !p->value_ops->drop) return;
  void *raw;
  memcpy(&raw, &bits, sizeof raw);
  p->value_ops->drop(raw);
}

// A promise this runtime made, told the type the program holds its value at.
//
// `made` is what the runtime gave it, the one table every array has here, and
// `held` is the program's for the type, which counts the value the same way
// and is what a read of the promise through another type looks for. A promise
// that was made with anything else was handed its table and keeps it.
void ts_promise_holds(TsPromise *p, const TsElemOps *made, const TsElemOps *held) {
  if (p && p->value_ops == made) p->value_ops = held;
}

// `await` with no task to park, which is a module's top level, and the
// runtime's own waiting. Driving the loop is re-entrant: this task is running
// rather than ready, so nothing here can re-enter it.
//
// A ready queue with nothing on it and no timer pending means nothing can ever
// settle this promise: `pump_once` returns at once and the loop burns a core
// forever. `Promise.race` over an empty array produces exactly that promise,
// and so does an executor that never calls its resolve. Node calls this an
// unfinished top-level await and exits 13 without a message, which is what
// `tests/divergent/unsettled_await.ts` pins.
// Defined with the timer heap below, and needed before it: a cancelled timer
// is not one of the things that can still happen.
static int64_t timers_live(TsLoop *lp);
static double source_delay(TsLoop *lp);

// The check queue, whose three answers the loop needs before the file gets to
// them: whether it is holding the loop up, one callback out of it, and the
// point at which a turn takes the whole of it.
static int immediates_live(TsLoop *lp);
static int run_one_immediate(TsLoop *lp);
static void open_check_phase(TsLoop *lp);

// Nothing that can still happen means no input can ever settle, and that is
// `tsi_loop_alive` wherever it is asked. Each wait used to spell the list out
// for itself, and each copy lost something: the tick queue, so `await new
// Promise(done => process.nextTick(done))` exited 13 without a word, and a
// close callback, so a socket closed after the turn's close phase never heard
// `close` and the `await` on it never settled.
#if TS_BROWSER
#include "browser/host.h"
void ts_loop_pump(double ms);

// A page cannot wait, and a nested pump is a wait: everything ready now and
// every due timer runs, and what is left is something only the page can
// deliver. So the pump asks the page to suspend it, with the next timer's
// distance so the page can wake it for that too, and continues from here
// when the page has delivered something. That is JSPI, and where the
// browser has not got it, or the wait is one the page cannot take, the
// answer is 0 and the exit is node's 13, the page having said why.
static int web_nested_wait(TsLoop *lp) {
  ts_loop_pump(0);
  bool alive = tsi_loop_alive();
  double ms = alive && lp->ntimers ? lp->timers[0]->due_ms - now_ms_f() : -1;
  if (ms < 0 && alive && lp->ntimers) ms = 0;
  double external = alive ? source_delay(lp) : -1;
  if (external >= 0 && (ms < 0 || external < ms)) ms = external;
  return tsi_web_wait(ms);
}

// A stack for a call the page starts while another activation is suspended.
//
// wasi-libc keeps one shadow stack, and what is on it is the C runtime's
// address-taken locals. A suspended activation's frames stay where they
// are and the pointer stays where the suspension left it, so a call entered
// after it starts below and overlaps nothing. What does overlap is the
// first one resuming: it carries on below its own suspension point, which
// is where the second one's frames are. So the page gives such a call a
// block of its own and switches `__stack_pointer` to it for its length,
// and the block is the module's to allocate because a page may not
// allocate in the module's memory. Zero where there is none, which the
// page reads as a wait it cannot take rather than a stack it can share.
TS_WEB_EXPORT("ferrits_stack_alloc") uint32_t tsi_web_stack_alloc(uint32_t size) {
  return (uint32_t)(uintptr_t)malloc((size_t)size);
}
#endif

// Whether a watched descriptor keeps the loop up, which a weak one does not.
static int watched_live(const TsLoop *lp) { return lp->poll.watched > lp->poll.weak; }

static void await_settled(TsPromise *p) {
  while (!p->state) {
#if TS_BROWSER
    if (!web_nested_wait(cur_loop())) {
      if (p->state) break;
      exit(13);
    }
#else
    if (!tsi_loop_alive()) exit(13);
    pump_once(1);
#endif
  }
}

uint64_t ts_await(TsPromise *p) {
  TsLoop *lp = cur_loop();
  await_settled(p);
  // Settling put every task waiting on this promise on the ready queue, and
  // those were registered before this `await` was reached. A task would be on
  // that list itself and resume in turn; this is the top level, which drives
  // the loop instead, so it runs them here rather than returning ahead of them.
  //
  // Only what is already queued: pumping until the queue drains would run work
  // this `await` should be ahead of.
  int64_t ahead = 0;
  for (TsTask *t = lp->ready_head; t; t = t->next) ahead++;
  while (ahead-- > 0 && lp->ready_head) pump_once(0);
  return ts_await_value(p);
}

// `Promise.allSettled` waits for an outcome without taking it. `ts_await`
// throws on a rejection, and allSettled has to build an object for it instead,
// so the wait and the read are separate here.
//
// Awaiting at all counts as handling: a rejection allSettled reports is not an
// unhandled one.
int32_t ts_promise_await_settled(TsPromise *p) {
  p->handled = 1;
  await_settled(p);
  return p->state;
}

// The two halves of reading a settled promise, each handing over a reference
// already taken, for the same reason `ts_await_value` does: the value is
// `uint64_t` and nothing downstream can see that the promise is what was
// keeping it alive.
uint64_t ts_promise_take_value(TsPromise *p) {
  if (p->value_ops && p->value_ops->dup && p->value) {
    void *raw;
    memcpy(&raw, &p->value, sizeof raw);
    p->value_ops->dup(raw);
  }
  return p->value;
}

void *ts_promise_take_error(TsPromise *p) {
  if (p->error_ops && p->error) p->error_ops->dup(p->error);
  return p->error;
}

void *tsi_promise_take_rejection(TsPromise *p, const TsElemOps **ops) {
  *ops = p->error_ops;
  return ts_promise_take_error(p);
}

// The same reason as an `unknown`, boxed by the counting pair it travelled
// with: a promise rejects with whatever it was handed, and a reader that
// wants an `Error` checks it came out as one.
void *ts_promise_take_reason(TsPromise *p) {
  return ts_exc_unknown_of(ts_promise_take_error(p), p->error_ops);
}

static int timer_before(const Timer *a, const Timer *b) {
  if (a->due_ms != b->due_ms) return a->due_ms < b->due_ms;
  // Two timers due in the same millisecond fire in creation order, which node
  // does and `due_ms` alone cannot say: `setTimeout(f, 0)` twice in a row
  // reads the same clock twice.
  return a->seq < b->seq;
}

static void timer_sift_up(TsLoop *lp, int64_t i) {
  Timer *t = lp->timers[i];
  while (i > 0) {
    int64_t parent = (i - 1) / 4;
    if (!timer_before(t, lp->timers[parent])) break;
    lp->timers[i] = lp->timers[parent];
    i = parent;
  }
  lp->timers[i] = t;
}

static void timer_sift_down(TsLoop *lp, int64_t i) {
  Timer *t = lp->timers[i];
  for (;;) {
    int64_t first = i * 4 + 1;
    if (first >= lp->ntimers) break;
    int64_t last = first + 4 < lp->ntimers ? first + 4 : lp->ntimers;
    int64_t best = first;
    for (int64_t c = first + 1; c < last; c++) {
      if (timer_before(lp->timers[c], lp->timers[best])) best = c;
    }
    if (!timer_before(lp->timers[best], t)) break;
    lp->timers[i] = lp->timers[best];
    i = best;
  }
  lp->timers[i] = t;
}

static void timer_push(TsLoop *lp, Timer *t) {
  if (lp->ntimers == lp->timers_cap) {
    int64_t cap = lp->timers_cap ? lp->timers_cap * 2 : 8;
    Timer **grown = realloc(lp->timers, (size_t)cap * sizeof(Timer *));
    if (!grown) trap("out of memory growing the timer heap");
    lp->timers = grown;
    lp->timers_cap = cap;
  }
  lp->timers[lp->ntimers++] = t;
  timer_sift_up(lp, lp->ntimers - 1);
}

static Timer *timer_pop(TsLoop *lp) {
  Timer *t = lp->timers[0];
  lp->ntimers--;
  if (lp->ntimers) {
    lp->timers[0] = lp->timers[lp->ntimers];
    timer_sift_down(lp, 0);
  }
  return t;
}

// Cancelled timers at the top of the heap, taken off before anything reads a
// deadline or decides the loop has nothing left to do.
//
// One buried under a live timer is left for `timer_sweep`: the live one is the
// deadline the loop would wait for regardless, and this runs again when that
// one fires.
// A timer that is finished with, whichever way it ended. The handle is told
// first, because a program holding one may outlive the timer by any amount and
// a stale pointer there is what `clearTimeout` would follow.
static void timer_free(Timer *t) {
  if (t->handle) {
    t->handle->timer = NULL;
    t->handle = NULL;
  }
  if (t->ndrop) t->ndrop(t->nctx);
  t->ndrop = NULL;
  t->nctx = NULL;
  if (t->cb) ts_closure_drop(t->cb);
  tsi_als_release(t->ctx);
  ts_promise_drop(t->promise);
  tsi_bump_free(t, sizeof(Timer));
}

static void timer_prune(TsLoop *lp) {
  while (lp->ntimers && lp->timers[0]->cancelled) {
    Timer *t = timer_pop(lp);
    lp->ncancelled--;
    timer_free(t);
  }
}

// The buried ones, swept out once they are half the heap. Buried is free for a
// short timer and holds a long one for its whole delay: a server re-arms a
// connection's five-second keep-alive clock per request and cancels the last
// one, so a busy one would hold five seconds of requests' timers where node
// unlinks each as it is cleared. The running timer is off the heap, and every
// holder of one is told at the free, so this is safe wherever a timer is
// cancelled. `all` is the loop having nothing left, where what is left behind
// is only what the program let go of.
static void timer_sweep(TsLoop *lp, int all) {
  if (!all && (lp->ncancelled < 32 || lp->ncancelled * 2 < lp->ntimers)) return;
  int64_t kept = 0;
  for (int64_t i = 0; i < lp->ntimers; i++) {
    Timer *t = lp->timers[i];
    if (t->cancelled) timer_free(t);
    else lp->timers[kept++] = t;
  }
  lp->ntimers = kept;
  lp->ncancelled = 0;
  for (int64_t i = kept / 2; i-- > 0;) timer_sift_down(lp, i);
}

// Whether the loop still has a timer that can fire, which is not the same
// question as whether it has a timer.
static int64_t timers_live(TsLoop *lp) {
  timer_prune(lp);
  // An `unref`'d timer still fires if the loop is up for another reason; what
  // it does not do is keep the loop up by itself, which is the whole of what
  // node's `unref` means.
  for (int64_t i = 0; i < lp->ntimers; i++) {
    if (!lp->timers[i]->cancelled && lp->timers[i]->refed) return 1;
  }
  return 0;
}

// A timer that will not fire, named by the promise it would have settled.
//
// The promise settles now rather than at the deadline, because anything
// waiting on it is a task the loop is counting and would otherwise never be
// released. What cancelling buys is the wait, not the settle.
//
// By the promise and not by the timer, because a timer that has already fired
// is freed and a caller holding a pointer to one cannot tell. A caller holding
// the promise can: a scan that finds nothing means it fired, which is the
// answer rather than a use after free. The heap is small and this happens once
// per cancelled timer, so the scan is not worth a second index to get wrong.
void tsi_loop_ref(void) { cur_loop()->handles++; }
void tsi_loop_unref(void) { cur_loop()->handles--; }

static TsLoop *source_owner(TsiLoopSource *source) {
  TsLoop *lp = cur_loop();
  if (source->owner != lp) trap("external event source belongs to another loop");
  return lp;
}

static double source_due(double delay_ms) {
  if (delay_ms == -1) return -1;
  if (!isfinite(delay_ms) || delay_ms < 0)
    trap("external event source delay must be finite and nonnegative, or -1");
  return now_ms_f() + delay_ms;
}

TsiLoopSource *tsi_loop_source_new(double (*poll)(void *), void (*drop)(void *),
                                  void *ctx) {
  TsLoop *lp = cur_loop();
  if (!poll) trap("external event source requires a poll callback");
  // A referenced source may be disarmed. An unopened poller would return
  // immediately for its infinite wait and spin instead of sleeping.
  if (!tsi_poll_ensure(&lp->poll)) return NULL;
  TsiLoopSource *source = tsi_bump_k(sizeof(*source), TS_K_MISC);
  *source = (TsiLoopSource){
    .next = lp->sources, .owner = lp, .poll = poll, .drop = drop, .ctx = ctx,
    .due_ms = now_ms_f(), .seq = lp->source_seq++, .refed = true,
  };
  lp->sources = source;
  lp->handles++;
  return source;
}

static void source_free(TsiLoopSource *source) {
  if (source->drop) source->drop(source->ctx);
  tsi_bump_free(source, sizeof(*source));
}

void tsi_loop_source_remove(TsiLoopSource *source) {
  if (!source) return;
  TsLoop *lp = source_owner(source);
  if (source->removed) return;
  source->removed = true;
  TsiLoopSource **link = &lp->sources;
  while (*link != source) link = &(*link)->next;
  *link = source->next;
  if (source->refed) lp->handles--;
  // No list traversal survives a callback, so only the source whose poll is
  // currently on the stack needs deferred destruction.
  if (!source->running) source_free(source);
}

void tsi_loop_source_ref(TsiLoopSource *source, int32_t on) {
  if (!source) return;
  TsLoop *lp = source_owner(source);
  if (source->removed || source->refed == (on != 0)) return;
  source->refed = on != 0;
  lp->handles += source->refed ? 1 : -1;
}

void tsi_loop_source_schedule(TsiLoopSource *source, double delay_ms) {
  if (!source) return;
  TsLoop *lp = source_owner(source);
  if (source->removed) return;
  source->due_ms = source_due(delay_ms);
  source->seq = lp->source_seq++;
  source->scheduled = true;
}

static TsiLoopSource *source_next(TsLoop *lp) {
  TsiLoopSource *next = NULL;
  for (TsiLoopSource *source = lp->sources; source; source = source->next) {
    if (source->running || source->due_ms < 0) continue;
    if (!next || source->due_ms < next->due_ms ||
        (source->due_ms == next->due_ms && source->seq < next->seq)) next = source;
  }
  return next;
}

static double source_delay(TsLoop *lp) {
  TsiLoopSource *source = source_next(lp);
  if (!source) return -1;
  double delay = source->due_ms - now_ms_f();
  return delay > 0 ? delay : 0;
}

static int run_one_source(TsLoop *lp) {
  TsiLoopSource *source = source_next(lp);
  if (!source || source->due_ms > now_ms_f()) return 0;
  source->running = true;
  source->scheduled = false;
  double delay = source->poll(source->ctx);
  source->running = false;
  if (source->removed) source_free(source);
  else if (!source->scheduled) {
    source->due_ms = source_due(delay);
    source->seq = lp->source_seq++;
  }
  return 1;
}

void tsi_timer_cancel(TsPromise *p) {
  TsLoop *lp = cur_loop();
  for (int64_t i = 0; i < lp->ntimers; i++) {
    Timer *t = lp->timers[i];
    if (t->promise != p || t->cancelled) continue;
    t->cancelled = 1;
    lp->ncancelled++;
    ts_promise_resolve(p, 0);
    timer_sweep(lp, 0);
    return;
  }
}

// A timer that fires if the loop is up for another reason and does not keep
// it up by itself, named by its promise: what `unref` means.
void tsi_timer_unref(TsPromise *p) {
  TsLoop *lp = cur_loop();
  for (int64_t i = 0; i < lp->ntimers; i++) {
    Timer *t = lp->timers[i];
    if (t->promise != p || t->cancelled) continue;
    t->refed = 0;
    return;
  }
}

// Fire the earliest timer if it is due, and answer whether one was fired.
//
// One, not every due one. Node drains the microtask queue between two timer
// callbacks, so a `setTimeout` that resolves a promise lets whoever awaited it
// run before the next callback does. Firing every due timer in a single pass
// ran the second callback while the first one's continuation was still on the
// ready queue, which is a different program order and not node's.
// What a timer's callback leaves to be done, which a cleanup does whether the
// callback returned or threw.
typedef struct TimerRun {
  TsLoop *lp;
  TsAlsFrame *was;
  Timer *t;
  // The callback this one is running inside, where a callback pumps the loop.
  struct TimerRun *outer;
} TimerRun;

static void timer_call(void *p) {
  Timer *t = ((TimerRun *)p)->t;
  ts_promise_resolve(t->promise, 0);
  if (t->native) {
    t->native(t->nctx);
  } else if (t->cb) {
    TsClosureRef *c = t->cb;
    void (*f)(void *, int64_t) = (void (*)(void *, int64_t))c->code;
    f(c->env, 0);
  }
}

static void timer_ran(void *p) {
  TimerRun *r = p;
  TsLoop *lp = r->lp;
  Timer *t = r->t;
  lp->als_cur = r->was;
  lp->timer_run = r->outer;
  // A repeating timer is armed again from here rather than on a fixed grid,
  // which is node's rule: a callback that takes longer than the period does
  // not queue its next call behind itself. A callback that cleared its own
  // interval is what `cancelled` says, and that one stops.
  if (t->repeat_ms > 0 && !t->cancelled) {
    t->due_ms = now_ms_f() + t->repeat_ms;
    t->seq = lp->timer_seq++;
    tsi_als_release(t->ctx);
    t->ctx = tsi_als_capture();
    timer_push(lp, t);
    return;
  }
  if (t->cb) ts_closure_drop(t->cb);
  t->cb = NULL;
  timer_free(t);
}

static int fire_one_timer(void) {
  TsLoop *lp = cur_loop();
  timer_prune(lp);
  if (!lp->ntimers || lp->timers[0]->due_ms > now_ms_f()) return 0;
  // Taken off the heap before the callback runs: a callback that makes another
  // timer must not have it fired by this same pass.
  Timer *t = timer_pop(lp);
  lp->poll_phase = 0;
  TimerRun run = {lp, lp->als_cur, t, lp->timer_run};
  lp->als_cur = t->ctx;
  lp->timer_run = &run;
  tsi_protected(timer_call, timer_ran, &run);
  return 1;
}

// `process.getActiveResourcesInfo()`: node's name for each thing it counts as
// keeping the loop up, of which this answers the two kinds node itself counts
// rather than walks. A `Timeout` is a `setTimeout` or a `setInterval` that is
// referenced and not cleared, the one whose callback is running included; an
// `Immediate` is one still queued and referenced. Timeouts first, as node
// lists them.
//
// Node puts its requests and its handles in front of those, a file operation
// in flight and a socket and a standard stream among them, and none is here:
// what holds this loop open is a count and a poller, which name nothing, so
// there is no creation order to answer them in. A timer of the runtime's own,
// a socket's timeout or a watched file's poll, is not a `Timeout` in node
// either and is not counted.
static int is_timeout(const Timer *t) { return t->cb && t->refed && !t->cancelled; }

TsArray *ts_active_resources(void) {
  TsLoop *lp = cur_loop();
  int64_t timeouts = 0;
  for (int64_t i = 0; i < lp->ntimers; i++) timeouts += is_timeout(lp->timers[i]);
  for (const TimerRun *r = lp->timer_run; r; r = r->outer) timeouts += is_timeout(r->t);
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  for (int64_t i = 0; i < timeouts; i++)
    ts_store_ptr(ts_array_push_slot(out), ts_str_new_lit("Timeout"));
  for (int64_t i = 0; i < lp->imm_refed; i++)
    ts_store_ptr(ts_array_push_slot(out), ts_str_new_lit("Immediate"));
  return out;
}

// The poller a foreign thread wakes this loop through, written once.
//
// Only this loop's own thread writes it and it always writes the same address,
// but a *pool* thread and a worker both read it, and the second write of a
// value that is already there is a data race by the memory model however
// harmless the answer. `--tsan` is what found that. Testing first turns every
// call after the first into a read, and the one write there is happens before
// the queue is published to any other thread.
static void set_wake(TsLoop *lp) {
  if (lp->pool.wake != &lp->poll) lp->pool.wake = &lp->poll;
}

// One step of the loop: a ready task if there is one, otherwise the earliest
// timer once it is due. Tasks first, because a timer callback's continuation
// lands on that queue and has to run before the next timer fires.
int tsi_loop_submit(TsWork *w) {
  TsLoop *lp = cur_loop();
  // The completion arrives through the wake, and a program that only reads
  // files registers no descriptor, so without this it would post to a poller
  // nobody can wake and then sleep for ever.
  if (!tsi_poll_ensure(&lp->poll)) return 0;
  set_wake(lp);
  return tsi_pool_submit(&lp->pool, w);
}

// The `serve({ workers })` a thread joins, set by `worker.c` before the
// thread's entry runs and taken by `http.c`'s `serve`. Defined here because a
// WebAssembly build may carry either of those units without the other, and
// every build carries the loop.
_Thread_local TsServeJoin *tsi_serve_join;

TsQueue *tsi_loop_queue(void) {
  TsLoop *lp = cur_loop();
  // The same two lines a submit does. A threadsafe function is posted to from
  // a thread this loop does not own, so the poller it will be woken through
  // has to exist before that thread is told about the queue.
  if (!tsi_poll_ensure(&lp->poll)) return NULL;
  if (!tsi_pool_arm(&lp->pool)) return NULL;
  set_wake(lp);
  return &lp->pool;
}

int tsi_loop_watch(int fd, int was, int mask, void *tag) {
  return tsi_poll_set(&cur_loop()->poll, fd, was, mask, tag);
}

int tsi_loop_watch_weak(int fd, int was, int mask, void *tag) {
  TsLoop *lp = cur_loop();
  if (!tsi_poll_set(&lp->poll, fd, was, mask, tag)) return 0;
  lp->poll.weak += (mask != 0) - (was != 0);
  return 1;
}

// One batch of events, handed to whoever the tags belong to.
//
// The hazard this shape exists for: an event can name a watcher that an
// earlier event in the same batch freed, and reading its tag then is a
// use-after-free that appears under load and nowhere else. Holding a reference
// on every tag before any of them is handled is what removes it. Deferring
// closes would do the same job and is subtler, because it needs a second list
// and a point in the turn at which draining it is safe.
//
// A tag of NULL is the wake, which belongs to no watcher.
//
// Two things own watched descriptors, a socket and an HTTP connection, and the
// poller has one kind of tag for both. The `kind` in the first eight bytes of
// every value the runtime lays out is what tells them apart, which is why the
// routing is here rather than in either of them: the loop owns the poller, so
// the loop is what knows the list.
// Operations registered per `TS_OBJ_*` tag kind by whichever subsystems the
// program actually uses. Keeping this table dynamic instead of a hardcoded
// switch over every subsystem avoids pulling HTTP/3, BoringSSL, WebSockets,
// Postgres, etc. into binaries that only use timers, files, or TCP.
static _Atomic(const TsPollTagOps *) poll_tag_ops[256];
static _Atomic(void (*)(void)) loop_pre_poll_hook;

void tsi_loop_register_tag(uint8_t kind, const TsPollTagOps *ops) {
  atomic_store_explicit(&poll_tag_ops[kind], ops, memory_order_release);
}

void tsi_loop_register_pre_poll(void (*fn)(void)) {
  atomic_store_explicit(&loop_pre_poll_hook, fn, memory_order_release);
}

static void tag_dup(void *t) {
  uint8_t kind = (uint8_t)(((const TsCounted *)t)->kind & TS_KIND_MASK);
  const TsPollTagOps *ops = atomic_load_explicit(&poll_tag_ops[kind], memory_order_acquire);
  if (ops && ops->dup) ops->dup(t);
}

static void tag_drop(void *t) {
  uint8_t kind = (uint8_t)(((const TsCounted *)t)->kind & TS_KIND_MASK);
  const TsPollTagOps *ops = atomic_load_explicit(&poll_tag_ops[kind], memory_order_acquire);
  if (ops && ops->drop) ops->drop(t);
}

static void deliver(TsPollEvent *evs, int n) {
  for (int i = 0; i < n; i++) {
    if (evs[i].tag) tag_dup(evs[i].tag);
  }
  for (int i = 0; i < n; i++) {
    if (!evs[i].tag) continue;
    uint8_t kind = (uint8_t)(((const TsCounted *)evs[i].tag)->kind & TS_KIND_MASK);
    const TsPollTagOps *ops = atomic_load_explicit(&poll_tag_ops[kind], memory_order_acquire);
    if (ops && ops->event) ops->event(evs[i].tag, evs[i].what, evs[i].err);
  }
  for (int i = 0; i < n; i++) {
    if (evs[i].tag) tag_drop(evs[i].tag);
  }
}

// One poll's events, delivered. A close their callbacks or the ticks after
// them ask for is this iteration's, as libuv's close phase follows its poll
// and check phases, so the FIN a shutdown sent from here cannot be seen by a
// peer before the `close` it led to. Every poll counts, the source turn's and
// a frame loop's as well as the blocking one, or a close asked for after one
// of those waits for an unrelated descriptor.
static void poll_deliver(TsLoop *lp, TsPollEvent *evs, int n) {
  lp->polls++;
  lp->poll_phase = 1;
  deliver(evs, n);
}

// A source is poll-phase work, not a microtask. Its continuation must reach
// descriptors, immediates and timers before another zero-delay source runs.
// Returning after each callback lets the normal tick/microtask drain interleave.
static int finish_source_turn(TsLoop *lp) {
  if (lp->source_phase == SOURCE_POLL) {
    lp->source_phase = SOURCE_CHECK;
    if (lp->poll.watched) {
      TsPollEvent evs[32];
      int n = tsi_poll_wait(&lp->poll, 0, evs, 32);
      poll_deliver(lp, evs, n);
      if (n) return 1;
    }
  }
  if (lp->source_phase == SOURCE_CHECK) {
    lp->source_phase = SOURCE_TIMERS;
    open_check_phase(lp);
    if (run_one_immediate(lp)) return 1;
  }
  if (lp->source_phase == SOURCE_TIMERS) {
    lp->source_phase = SOURCE_IDLE;
    if (fire_one_timer()) return 1;
  }
  return 0;
}

// When the loop began and how long of that it has been idle.
//
// The start is the first pump and not `ts_run_loop`, because that one is not
// where the loop always begins: a top-level `await` drives `pump_once` from
// `ts_await` long before the body it is in returns, so a program that awaited
// anything reported a loop that had never run. Node's `loopStart` is its own
// first iteration for the same reason.
static void loop_started(TsLoop *lp) {
  if (lp->loop_start_ms == 0.0) {
    double now = now_ms_f();
    lp->loop_start_ms = now;
    lp->now_ms = now;
  }
}

double tsi_loop_idle_ms(void) { return cur_loop()->idle_ms; }

// Zero until the loop has actually begun rather than the instant a program
// first asked. Node reports that state instead of measuring it: every
// `eventLoopUtilization` call made before `loopStart` answers zeroes and a
// utilisation of zero, whatever readings it was handed, and the top level runs
// ahead of the loop in both.
int32_t tsi_loop_running(void) { return cur_loop()->loop_start_ms != 0.0; }

double tsi_loop_elapsed_ms(void) {
  TsLoop *lp = cur_loop();
  if (lp->loop_start_ms == 0.0) return 0.0;
  return now_ms_f() - lp->loop_start_ms;
}

double ts_uv_now(void) {
  TsLoop *lp = cur_loop();
  if (lp->now_ms > 0.0) return lp->now_ms;
  double now = now_ms_f();
  lp->now_ms = now;
  return now;
}

// Every completion the pool had posted when this was called, and whether
// there was one. Whoever drives the loop takes them through here, because
// having delivered any is what makes the check phase due before the next lot.
//
// The list is taken whole before any of it runs, which is libuv's
// `uv__work_done`. A completion that hands the pool more work, a stream's
// open finding it was destroyed and closing, would otherwise meet that work
// already finished in the same pass wherever the pool runs it at once, and
// its callback ran ahead of an immediate queued before either.
static int deliver_completions(TsLoop *lp) {
  if (!lp->batch) lp->batch = tsi_pool_take_all(&lp->pool);
  if (!lp->batch) return 0;
  while (lp->batch) {
    TsWork *w = lp->batch;
    lp->batch = w->next;
    w->next = NULL;
    tsi_pool_delivered(&lp->pool);
    w->done(w);
  }
  lp->polled = 1;
  return 1;
}

static void pump_once(int block) {
  TsLoop *lp = cur_loop();
  loop_started(lp);
  // The tick queue first, and the whole of it: node drains `process.nextTick`
  // to exhaustion before anything else runs, and a tick queued from inside a
  // tick joins the same drain rather than waiting for the next turn.
  //
  // The microtask queue next, and ahead of anything the loop delivers. Node
  // drains it after every callback and before the next phase, so a promise
  // that a pool thread will settle cannot overtake a `queueMicrotask` queued
  // before it, however fast the pool was.
  //
  // This used to come after the completions, which made the order a race:
  // `subtle.digest(...).then(f)` followed by two nested microtasks printed
  // `f` first whenever the digest finished before the last statement did.
  // It showed up once in a hundred runs, on a machine running the whole gate
  // at once, and it was a divergence rather than a scheduling detail.
  //
  // One task rather than the whole queue, which is what puts the drain between
  // two timer callbacks the way node does.
  //
  // `in_micro` is what keeps the two queues in node's order rather than in
  // priority order. Node's is `do { ticks; runMicrotasks(); } while (ticks)`:
  // the tick queue goes first at a turn boundary and is not looked at again
  // until the microtasks are exhausted. Draining it before every microtask ran
  // a tick queued *inside* one ahead of a `then` queued beside it, which is
  // node's order at the top of a turn and not after an `await`.
  // Whether a tick ran, which is progress for the same reason a completion is
  // below: the tick may have settled what the caller waits on, so the caller
  // looks before this waits. `await new Promise(done => server.listen(0, done))`
  // at a module's top level slept on the listening socket with the promise
  // settled by the `listening` tick.
  int ticked = 0;
  for (;;) {
    if (!lp->in_micro) {
      while (lp->tick_head) {
        TsTask *t = lp->tick_head;
        lp->tick_head = t->next;
        if (!lp->tick_head) lp->tick_tail = NULL;
        enter_as(t, 1);
        ticked = 1;
      }
    }
    if (lp->ready_head) {
      TsTask *t = lp->ready_head;
      lp->ready_head = t->next;
      if (!lp->ready_head) lp->ready_tail = NULL;
      // A microtask says the drain is part-way through, so the tick queue is
      // not looked at again until it is exhausted. A callback node runs in the
      // poll phase says nothing of the kind, and its ticks go first.
      if (!t->macro) lp->in_micro = 1;
      enter_as(t, 1);
      return;
    }
    // The drain is over, so whatever those microtasks queued gets its pass.
    if (lp->in_micro) {
      lp->in_micro = 0;
      continue;
    }
    break;
  }
  // The check phase a poll owes, ahead of the pool's next completions. A
  // completion is the poll phase's, and node runs every immediate queued by
  // then before it polls again. Taking completions first whenever one was
  // there made that a race the pool usually lost and sometimes won: a
  // callback that queued an immediate and then more work for the pool saw the
  // work's callback first if the work finished before this thread came back
  // round, which a busy machine makes likely and a busy callback certain.
  if (lp->polled) {
    lp->polled = 0;
    open_check_phase(lp);
  }
  if (lp->imm_head && run_one_immediate(lp)) return;
  // Completions, on this thread. A `done` settles a promise, which puts its
  // waiters on the ready queue; like an event, it never resumes a task from
  // here, which is what keeps one task per pump.
  int ran = deliver_completions(lp);
  // Having run one is progress, and what it settled may be exactly what the
  // caller is waiting on, so the caller gets to look before this waits again.
  //
  // Without it, a completion that registers a descriptor is followed by a wait
  // on that descriptor in the same call, with the answer already in hand.
  // `await serve(...)` at a module's top level hung on precisely that: the
  // listening socket was armed by the completion and the loop then slept on it
  // for ever, holding a settled promise nobody was going to look at. It
  // happened only sometimes, because a loop that stole the work instead ran
  // `done` and returned before it could reach the wait, and it could not
  // happen at all while the only thing a completion did was settle.
  if (ran || ticked) return;
  if (run_one_closing(lp)) return;
  if (finish_source_turn(lp)) return;
  if (!tsi_loop_alive()) return;
  if (run_one_source(lp)) {
    lp->source_phase = SOURCE_POLL;
    return;
  }
  // The root of the heap is the earliest. With no timer at all the wait is
  // open-ended, which only happens once something is registered.
  //
  // `ntimers` rather than `timers`, which is the heap's storage and stays
  // allocated after the last timer has fired. Asking the array whether a timer
  // is pending answered yes for the rest of the process, so a loop that had
  // ever used `setTimeout` and was then waiting on a descriptor alone skipped
  // the wait, fired no timer, and returned having done nothing: a spin on a
  // core with the event sitting in the poller unread. A second request on a
  // kept-alive connection is what walks that path, because every program here
  // wrote its requests in one go and read the answers back without a timer in
  // between.
  timer_prune(lp);
  double wait = -1;
  if (lp->ntimers) {
    double now = now_ms_f();
    lp->now_ms = now;
    wait = lp->timers[0]->due_ms - now;
    if (wait < 0) wait = 0;
  }
  double external = source_delay(lp);
  if (external >= 0 && (wait < 0 || external < wait)) wait = external;
  // Never asleep with one queued. Node's poll phase takes a zero timeout when
  // the check queue has anything in it, so what a descriptor that is already
  // readable costs is a pass rather than a wait.
  // A close callback waiting on this poll is the same: libuv's timeout is
  // zero while one is pending.
  int checks = lp->imm_next_head != NULL || lp->closing_head != NULL;
  if (checks) {
    if (lp->poll.watched) {
      TsPollEvent evs[32];
      int n = tsi_poll_wait(&lp->poll, 0, evs, 32);
      poll_deliver(lp, evs, n);
    } else {
      lp->polls++;
      lp->poll_phase = 1;
    }
    wait = 0;
  }
  if (wait != 0 && (wait > 0 || !lp->ntimers)) {
    if (!block) return;
    // With no timer pending and no descriptor registered, a pool completion is
    // the only thing that could wake this loop. Running one of them here, on
    // this thread, therefore delays nothing: there is no other work this
    // thread could have done while it slept. What it saves is both thread
    // hand-offs, which is around fifty microseconds a call and is most of what
    // a small file operation costs.
    //
    // A loop with a socket registered or a timer pending does not take this
    // path, and neither does one whose work another thread has already
    // started, so a server keeps its guarantee that the loop never blocks in a
    // syscall.
    if (!lp->ntimers && !lp->poll.watched && external < 0) {
      TsWork *mine = tsi_pool_steal(&lp->pool);
      if (mine) {
        mine->run(mine);
        mine->done(mine);
        lp->polled = 1;
        return;
      }
    }
    // Anything a connection rendered and held back goes out here, because
    // this is the moment holding it stops being free: everything that could
    // have added to the batch has run, and the next thing this thread does is
    // sleep. Answers to one batch therefore leave in one `send` whether the
    // handlers parked or not, and a handler that turns out to be slow costs
    // the answers ahead of it nothing.
#if TS_HAS_SOCKETS
    void (*pre_poll)(void) = atomic_load_explicit(&loop_pre_poll_hook, memory_order_acquire);
    if (pre_poll) pre_poll();
#endif
    // An event never resumes a task from here: a handler settles a promise,
    // which pushes its waiters onto the ready queue and returns. That is what
    // keeps one task per pump and so puts the microtask drain between two
    // timer callbacks the way node does.
    TsPollEvent evs[32];
    double waited = now_ms_f();
    int n = tsi_poll_wait(&lp->poll, wait, evs, 32);
    double after = now_ms_f();
    lp->now_ms = after;
    lp->idle_ms += after - waited;
    poll_deliver(lp, evs, n);
  }
  // After the poll, which is where node's check phase is, and before the
  // timers of the next turn.
  open_check_phase(lp);
  fire_one_timer();
}

// The loop, pumped for at most this many milliseconds, waiting for whatever
// comes first.
//
// This is what makes a frame loop coexist with the rest of a program without
// either of them giving anything up, and the two things it is not are the
// point of it:
//
//   * **Not blocked.** A socket that becomes readable wakes this the moment it
//     does, because the wait is `epoll` on the loop's own descriptors with the
//     frame deadline as its timeout. A `fetch` in flight while a game renders
//     completes at its own latency, not at the next frame.
//   * **Not paced by a timer.** How long to wait is the caller's: at the
//     monitor's refresh rate it comes from `GetMonitorRefreshRate`, and a
//     caller that wants every frame the GPU will give passes zero, which makes
//     this a drain and nothing else. `setTimeout` clamps to a millisecond and
//     could not express 6.94 ms at 144 Hz; this is a `double` throughout.
//
// A duration rather than an instant, and that is not a detail: `performance.now`
// counts from the process starting and `CLOCK_MONOTONIC` counts from the
// machine booting, so an absolute deadline would have to name which clock it
// was on. It was written that way first, the two epochs were days apart, every
// deadline was already in the past, and a sixty-frame budget ran at four
// thousand. A duration has one clock in it and cannot be read wrong.
//
// The last millisecond is a `nanosleep` rather than an `epoll_wait`, because
// epoll takes whole milliseconds and rounds a fractional wait up: at 144 Hz
// that is a frame every 7 ms instead of every 6.94, which is 1% of the frames
// on the floor for nothing. Where a descriptor is watched the poll takes all
// but that last millisecond, so an arriving byte still wins the race.
//
// The bound on the microtask drain is what stops a microtask that queues a
// microtask from holding a frame for ever. Reaching it drops nothing: what is
// left is still queued and gets the next frame.
static void loop_pump(void *arg) {
  double ms = *(double *)arg;
  TsLoop *lp = cur_loop();
  const double deadline_ms = now_ms_f() + (ms > 0 ? ms : 0);
  for (;;) {
    for (int i = 0;
         i < 1024 && (lp->tick_head || lp->ready_head || immediates_live(lp) || lp->closing_head);
         i++) {
      pump_once(0);
    }
    deliver_completions(lp);
    if (lp->source_phase != SOURCE_IDLE) {
      if (lp->tick_head || lp->ready_head) continue;
      if (finish_source_turn(lp)) continue;
    }
    // The ticks and microtasks between two timer callbacks, which is where
    // node drains them: a second timer due at the same moment runs after
    // what the first queued, not before it. Firing every due timer and
    // draining once after printed `t1 t2 m1 m2` for node's `t1 m1 t2 m2`,
    // and a page under load has two timers due together on most turns.
    timer_prune(lp);
    while (lp->ntimers && lp->timers[0]->due_ms <= now_ms_f()) {
      fire_one_timer();
      for (int i = 0; i < 1024 && (lp->tick_head || lp->ready_head); i++) {
        pump_once(0);
      }
      timer_prune(lp);
    }
    if (lp->tick_head || lp->ready_head || immediates_live(lp) || lp->closing_head) continue;
    if (run_one_source(lp)) {
      lp->source_phase = SOURCE_POLL;
      for (int i = 0; i < 1024 && (lp->tick_head || lp->ready_head); i++) {
        pump_once(0);
      }
      check_unhandled();
      if (now_ms_f() >= deadline_ms) return;
      continue;
    }
    check_unhandled();

    double left = deadline_ms - now_ms_f();
    if (left <= 0) return;
    // A timer due before the frame is shortens the wait to its own deadline,
    // so `setTimeout` inside a game keeps firing on time rather than being
    // rounded to the frame.
    if (lp->ntimers) {
      double until_timer = lp->timers[0]->due_ms - now_ms_f();
      if (until_timer < left) left = until_timer;
    }
    double external = source_delay(lp);
    if (external >= 0 && external < left) left = external;
    if (left <= 0) continue;
    if (left > 1.0 && (lp->poll.watched || tsi_pool_outstanding(&lp->pool))) {
      TsPollEvent evs[32];
      double waited = now_ms_f();
      int n = tsi_poll_wait(&lp->poll, left - 1.0, evs, 32);
      double after = now_ms_f();
      lp->now_ms = after;
      lp->idle_ms += after - waited;
      poll_deliver(lp, evs, n);
      continue;
    }
    // The last stretch is slept all but a slice and then spun out.
    //
    // `nanosleep` wakes when the scheduler next gets round to it, which at
    // 144 Hz showed as a worst frame of 7.49 ms against raylib's 6.99 and a
    // best of 6.41: half a millisecond of jitter either way on a 6.94 ms
    // budget. raylib reserves five per cent of every wait for the same reason,
    // in `WaitTime`'s `SUPPORT_PARTIALBUSY_WAIT_LOOP`.
    //
    // The reserve is a fifth of a millisecond rather than a percentage,
    // because what has to be covered is the scheduler's granularity and that
    // does not scale with the frame. At 144 Hz it is three per cent of a
    // frame, which is what steady pacing costs; the spin drains the queues
    // rather than only burning, so a microtask due in that window still runs.
    const double reserve = 0.2;
    if (left > reserve) {
      double nap = left - reserve;
      struct timespec ts;
      ts.tv_sec = (time_t)(nap / 1000.0);
      ts.tv_nsec = (long)((nap - (double)ts.tv_sec * 1000.0) * 1e6);
      double slept = now_ms_f();
      nanosleep(&ts, NULL);
      double after = now_ms_f();
      lp->now_ms = after;
      lp->idle_ms += after - slept;
      continue;
    }
    double spun = now_ms_f();
    double spin_deadline = now_ms_f() + left;
    if (spin_deadline > deadline_ms) spin_deadline = deadline_ms;
    while (now_ms_f() < spin_deadline) {
      if (lp->tick_head || lp->ready_head || immediates_live(lp)) pump_once(0);
    }
    lp->idle_ms += now_ms_f() - spun;
    if (now_ms_f() >= deadline_ms) return;
  }
}

void ts_loop_pump(double ms) {
  if (tsi_guarded(loop_pump, &ms)) tsi_uncaught_caught();
}

// Whether this loop has anything left that could still happen, and one turn of
// it.
//
// The pair exists because a worker's loop has a second reason to stop, which
// is its parent asking it to, and `runtime/worker.c` drives its own loop for
// that. Written here rather than there so that what "still has work" means is
// one expression: `ts_run_loop` is the same two lines.
int32_t tsi_loop_alive(void) {
  TsLoop *lp = cur_loop();
  return lp->tick_head || lp->ready_head || immediates_live(lp) || lp->closing_head
         || timers_live(lp) || lp->handles || watched_live(lp)
         || tsi_pool_outstanding(&lp->pool);
}

// The end of a turn that did not go through `tsi_loop_turn`, which is a
// body's top level: a rejection it left behind is reported here, as node
// reports one at the end of the turn it happened in.
void tsi_loop_turn_ended(void) { check_unhandled(); }

static void immediate_unwork(TsLoop *lp, TsImmediate *i);

static void run_done(void *arg) {
  TsWork *w = arg;
  w->done(w);
}

// A loop thread that is ending, after its last turn.
//
// Work a pool thread still holds posts back here, so it is waited for and its
// completion runs, under the guard: the thread has nothing left to report to,
// and what one throws goes where a terminated worker's code goes, nowhere.
// Then what was still waiting to run is let go, and the poller is closed,
// which is two descriptors a finished worker otherwise kept for the life of
// the process: three hundred workers had left six hundred open.
// What was queued to run on a loop that will not turn again: each frame is let
// go of as a finished task's is, without being resumed, which is node's rule
// for a terminated thread's pending callbacks. A continuation the runtime
// parked on a timer it has just cancelled is the one this exists for: its
// context is a server, held until it runs. An async generator's step belongs
// to the generator and is left to it.
static void drop_queued(TsLoop *lp) {
  for (int round = 0; round < 64 && (lp->ready_head || lp->tick_head); round++) {
    TsTask *queues[2] = {lp->ready_head, lp->tick_head};
    lp->ready_head = lp->ready_tail = lp->tick_head = lp->tick_tail = NULL;
    for (int k = 0; k < 2; k++) {
      for (TsTask *t = queues[k]; t;) {
        TsTask *next = t->next;
        t->next = NULL;
        if (!t->agen) finish_task(t);
        t = next;
      }
    }
  }
}

void tsi_loop_retire(void) {
  TsLoop *lp = cur_loop();
  tsi_pool_quiesce(&lp->pool);
  while (lp->batch) {
    TsWork *w = lp->batch;
    lp->batch = w->next;
    w->next = NULL;
    tsi_pool_delivered(&lp->pool);
    if (tsi_guarded(run_done, w)) ts_discard_exc();
  }
  for (TsWork *w = tsi_pool_take(&lp->pool); w; w = tsi_pool_take(&lp->pool)) {
    if (tsi_guarded(run_done, w)) ts_discard_exc();
  }
  drop_queued(lp);
  while (lp->ntimers) timer_free(timer_pop(lp));
  free(lp->timers);
  lp->timers = NULL;
  lp->timers_cap = 0;
  lp->ncancelled = 0;
  TsImmediate *queues[2] = {lp->imm_head, lp->imm_next_head};
  lp->imm_head = lp->imm_tail = lp->imm_next_head = lp->imm_next_tail = NULL;
  for (int k = 0; k < 2; k++) {
    for (TsImmediate *i = queues[k]; i;) {
      TsImmediate *next = i->next;
      i->next = NULL;
      immediate_unwork(lp, i);
      ts_immediate_drop(i);
      i = next;
    }
  }
  for (TsClosing *c = lp->closing_head; c;) {
    TsClosing *next = c->next;
    if (c->discard) c->discard(c->ctx);
    tsi_bump_free(c, sizeof(TsClosing));
    c = next;
  }
  lp->closing_head = lp->closing_tail = NULL;
  tsi_poll_close(&lp->poll);
}

static void pump_blocking(void *arg) {
  (void)arg;
  pump_once(1);
}

// A turn, under the program's catch-all: a callback that throws and that
// nothing caught ends here, with every frame between unwound, and this
// thread's rule for an uncaught exception says what happens next.
void tsi_loop_turn(void) {
  if (tsi_guarded(pump_blocking, NULL)) tsi_uncaught_caught();
  check_unhandled();
}

#if TS_BROWSER
// When the last turn ended, so the time the page held between two turns
// is counted as the loop's idle time, which is what a native loop spends
// inside its wait and what `eventLoopUtilization` reads.
static double web_turn_ended;
#endif

void ts_run_loop(void) {
  // The top-level body has just finished, which ends the first turn.
  check_unhandled();
#if TS_BROWSER
  loop_started(cur_loop());
  web_turn_ended = now_ms_f();
#else
  while (tsi_loop_alive()) tsi_loop_turn();
  timer_sweep(cur_loop(), 1);
#endif
}

#if TS_BROWSER
#include "browser/host.h"

// A page cannot wait, so the loop runs a turn at a time from the page's own
// schedulers. `ts_run_loop` above returns as soon as the top level has, and
// the page calls this whenever a timer it set fires, a frame arrives or a
// promise it holds settles. A turn is `ts_loop_pump(0)`: everything ready
// now and every timer due, never a wait. It answers when the loop next has
// something of its own to do, which the page turns into a `setTimeout`:
// zero with a task still queued, the milliseconds to the earliest timer, or
// -1 with nothing at all, which is what node exits on once the page holds
// nothing either. The export the page calls is `ferrits_turn`, which the
// emitter writes around this with the catch-all `main` has, so a callback
// that throws is reported the way node reports it rather than surfacing in
// the page as a `WebAssembly.Exception`.
double tsi_web_turn(void) {
  TsLoop *lp = cur_loop();
  double now = now_ms_f();
  if (web_turn_ended != 0.0) lp->idle_ms += now - web_turn_ended;
  ts_loop_pump(0);
  web_turn_ended = now_ms_f();
  if (lp->tick_head || lp->ready_head || immediates_live(lp) || lp->closing_head) return 0;
  double wait = -1;
  bool alive = tsi_loop_alive();
  if (alive && lp->ntimers) {
    double d = lp->timers[0]->due_ms - now_ms_f();
    wait = d > 0 ? d : 0;
  }
  double external = alive ? source_delay(lp) : -1;
  if (external >= 0 && (wait < 0 || external < wait)) wait = external;
  if (wait >= 0) return wait;
  if (lp->poll.watched || tsi_pool_outstanding(&lp->pool)) return 0;
  return wait;
}

#endif

static Timer *timer_arm(double ms) {
  TsLoop *lp = cur_loop();
  Timer *t = tsi_bump_k(sizeof(Timer), TS_K_MISC);
  memset(t, 0, sizeof(Timer));
  t->armed_ms = now_ms_f();
  t->due_ms = t->armed_ms + ms;
  t->seq = lp->timer_seq++;
  t->ctx = tsi_als_capture();
  t->promise = ts_promise_new();
  t->refed = 1;
  timer_push(lp, t);
  return t;
}

static Timer *timer_new(double ms) {
  // node clamps anything that is not at least a millisecond, and anything a
  // 32-bit signed integer cannot hold, to one. That is not a rounding detail:
  // `setTimeout(f, 0)` written after `setTimeout(g, 1)` fires second there,
  // and fired first here, because 0 sorted ahead of 1. The comparison is
  // written so that NaN takes the same path.
  if (!(ms >= 1.0) || ms > 2147483647.0) ms = 1.0;
  return timer_arm(ms);
}

TsPromise *ts_timer(double ms) {
  Timer *t = timer_new(ms);
  // One reference for the timer list, one for the caller.
  ts_promise_dup(t->promise);
  return t->promise;
}

/// `Promise.all`: resolves once every input has, preserving order.
// An already-rejected promise. The value's counting operations travel with it
// exactly as they do through a `throw`, because whoever awaits this takes
// ownership of what it carries and may do so more than once.
TsPromise *ts_promise_rejected(void *err, const TsElemOps *err_ops) {
  TsPromise *p = ts_promise_new();
  if (err_ops && err) err_ops->dup(err);
  settle(p, 2, 0, err, err_ops);
  return p;
}

// The same, for a rejection nobody named.
//
// `Promise.try` runs its callback now and catches a synchronous throw, and at
// that point what was thrown is in `tsi_exc` with its counting operations
// beside it. The compiler cannot name its type: a `throw` site knows what it
// threw and this catch does not, which is the same reason `ts_discard_exc`
// exists. So the pair travels the way it does through every other throw.
//
// The reference is let go here because `ts_promise_rejected` takes its own and
// the throw handed this one over, exactly as a bare `catch` hands one over.
TsPromise *ts_promise_reject_current(void) {
  void *v = tsi_exc;
  const TsElemOps *ops = tsi_exc_ops;
  tsi_exc = NULL;
  tsi_exc_ops = NULL;
  TsPromise *p = ts_promise_rejected(v, ops);
  if (v && ops && ops->drop) ops->drop(v);
  return p;
}

// What a `new Promise` executor threw, handed to the promise it was building:
// the standard calls that promise's own `reject` with it, which does nothing
// to one the executor had already resolved or rejected.
void ts_promise_reject_current_into(TsPromise *p) {
  void *v = tsi_exc;
  const TsElemOps *ops = tsi_exc_ops;
  tsi_exc = NULL;
  tsi_exc_ops = NULL;
  if (p->state) {
    if (v && ops && ops->drop) ops->drop(v);
    return;
  }
  settle(p, 2, 0, v, ops);
}

// A group over these inputs, with the promise it will settle.
//
// Both the inputs and the output are counted here: the call returns before
// either has an answer, so the caller may let go of the array at the next
// statement and of the promise once it has awaited it.
static TsGroupWait *group_new(TsArray *ps, int32_t kind, const TsElemOps *out_ops, int with_out) {
  TsGroupWait *g = tsi_bump_k(sizeof *g, TS_K_TASK);
  memset(g, 0, sizeof *g);
  g->kind = kind;
  g->inputs = ps;
  ts_array_dup(ps);
  if (with_out) {
    g->out = ts_promise_new_of(out_ops);
    // Two owners: this group until it finishes, and the caller.
    ts_promise_dup(g->out);
  }
  if (ps->len > 0) {
    size_t n = sizeof(TsGroupReg) * (size_t)ps->len;
    g->regs = tsi_bump_k(n, TS_K_TASK);
    memset(g->regs, 0, n);
  }
  return g;
}

// Every input told to report, and every one that has already settled read now.
//
// A combinator attaches a reaction to each of its inputs, which is also what
// makes a loser's rejection *handled*: without it the first loser to reject
// would be reported as unhandled when the array died.
//
// The pre-settled ones are read in index order, so `bad`, `good` and `first`
// answer the lowest index among them, which is the order node's own
// registration gives. One that settles later is by time, which is the order
// node gives that.
static void group_arm(TsGroupWait *g) {
  TsArray *ps = g->inputs;
  for (int64_t i = 0; i < ps->len; i++) {
    TsPromise *p = ts_load_ptr(ps->data + i * TS_PTR);
    p->handled = 1;
    if (p->state) {
      group_note(g, p, p->state);
      continue;
    }
    TsGroupReg *r = &g->regs[i];
    r->g = g;
    r->next = p->groups;
    p->groups = r;
    g->pending++;
  }
  group_wake(g);
}

// The answer, one microtask after the input that completed the group.
static void group_finish(void *ctx) {
  TsGroupWait *g = ctx;
  TsArray *ps = g->inputs;
  TsPromise *out = g->out;
  TsPromise *bad = NULL;
  if (g->kind == TS_GROUP_RACE) {
    TsPromise *w = g->first;
    if (!w) return;
    if (w->state == 2) {
      bad = w;
    } else {
      out->value_ops = w->value_ops;
      promise_own_value(out, w->value);
      settle(out, 1, w->value, NULL, NULL);
      return;
    }
  } else if (g->kind == TS_GROUP_ALL) {
    if (g->bad) {
      bad = g->bad;
    } else {
      int64_t width = tsi_elem_width(g->vops);
      TsArray *vals = ts_array_new(width, ps->len, g->vops);
      for (int64_t i = 0; i < ps->len; i++) {
        TsPromise *p = ts_load_ptr(ps->data + i * TS_PTR);
        if (g->all_store) {
          g->all_store(p, vals, i);
          continue;
        }
        // Handed over with a reference already taken, and that reference is
        // the one the array keeps.
        uint64_t v = ts_promise_take_value(p);
        memcpy(vals->data + i * width, &v, (size_t)width);
      }
      void *result = g->all_finish ? g->all_finish(vals) : vals;
      uint64_t bits = tsi_ptr_word(result);
      // The promise takes its own, so the one `ts_array_new` handed over is
      // this frame's to release.
      promise_own_value(out, bits);
      settle(out, 1, bits, NULL, NULL);
      if (g->all_finish && out->value_ops && out->value_ops->drop)
        out->value_ops->drop(result);
      ts_array_drop(vals);
      return;
    }
  }
  if (bad) {
    void *e = bad->error;
    const TsElemOps *ops = bad->error_ops;
    if (e && ops && ops->dup) ops->dup(e);
    settle(out, 2, 0, e, ops);
    return;
  }
  // The two whose answer the compiler builds: these only say the wait is over,
  // and the coroutine reading the inputs is what turns them into a value.
  //
  // `any` carries the winning index across, because which input fulfilled
  // first is a fact about *time* and the group is the only thing that saw it:
  // a scan afterwards would answer the lowest index instead. Minus one where
  // every one of them rejected, which is the `AggregateError` case.
  if (g->kind == TS_GROUP_FIRST_OK) {
    int64_t at = -1;
    for (int64_t i = 0; i < ps->len; i++) {
      if ((TsPromise *)ts_load_ptr(ps->data + i * TS_PTR) == g->good) {
        at = i;
        break;
      }
    }
    uint64_t bits;
    memcpy(&bits, &at, sizeof at);
    settle(out, 1, bits, NULL, NULL);
    return;
  }
  if (g->kind == TS_GROUP_SETTLED) {
    settle(out, 1, 0, NULL, NULL);
  }
}

// What is left of the group once its answer is out, which the deferred task
// runs after `group_finish` whether or not that settled anything.
//
// Every registration still on an input is taken off first: a group freed while
// an input still points at it is a write through memory that has gone the next
// time that input settles.
static void group_free(void *ctx) {
  TsGroupWait *g = ctx;
  TsArray *ps = g->inputs;
  for (int64_t i = 0; i < ps->len; i++) {
    TsPromise *p = ts_load_ptr(ps->data + i * TS_PTR);
    for (TsGroupReg **pp = &p->groups; *pp;) {
      if ((*pp)->g == g) *pp = (*pp)->next;
      else pp = &(*pp)->next;
    }
  }
  if (g->regs) tsi_bump_free(g->regs, sizeof(TsGroupReg) * (size_t)ps->len);
  ts_array_drop(ps);
  if (g->out) ts_promise_drop(g->out);
  tsi_bump_free(g, sizeof *g);
}

// `Promise.race`: the first to settle, however it settles.
//
// A registration on each input rather than a nested pump, for the reason
// `TsGroupWait` gives: the call returns a pending promise and the `await` on
// it parks, so everything else the loop had to do still runs.
TsPromise *ts_promise_race(TsArray *ps, const TsElemOps *value_ops) {
  TsGroupWait *g = group_new(ps, TS_GROUP_RACE, value_ops, 1);
  group_arm(g);
  return g->out;
}

// `Promise.any`: the index of the first input to *fulfil*, or -1 once every
// one of them has rejected.
//
// The same poll `race` drives, with the settled test inverted, so the answer is
// the first to fulfil in time rather than the first by position. Awaiting each
// in turn would give a different one whenever an earlier input settles later.
//
// The rejection `any` produces is an `AggregateError` holding every reason, and
// that is a layout only the compiler knows, so building it is left to the
// caller. This only says which input won, or that none did.
int64_t ts_promise_any_wait(TsArray *ps) {
  // Still a nested pump, and the last of the four that is. What `any` answers
  // is an index, because the `AggregateError` it rejects with is a layout only
  // the compiler knows, so the wait and the value it produces are on two sides
  // of a boundary a registration cannot cross: the group would have to build
  // that error itself. Handing the runtime the layout, the way
  // `ts_set_error_layout` already hands it `Error`'s, is what would close it.
  TsGroupWait *g = group_new(ps, TS_GROUP_ANY, NULL, 0);
  group_arm(g);
  while (!g->good && g->pending > 0) {
#if TS_BROWSER
    if (!web_nested_wait(cur_loop())) {
      if (g->good || g->pending == 0) break;
      exit(13);
    }
#else
    if (!tsi_loop_alive()) exit(13);
    pump_once(1);
#endif
  }
  int64_t at = -1;
  for (int64_t i = 0; i < ps->len; i++) {
    if ((TsPromise *)ts_load_ptr(ps->data + i * TS_PTR) == g->good) {
      at = i;
      break;
    }
  }
  group_free(g);
  return at;
}

// A promise that fulfils once every input has settled, however each did.
//
// `Promise.allSettled` answers an array of `{ status, value }` and
// `{ status, reason }` objects, which are layouts only the compiler knows. So
// this is the wait on its own: the coroutine the lowering writes awaits it and
// reads the inputs, which have all settled by then.
TsPromise *ts_group_settled(TsArray *ps) {
  TsGroupWait *g = group_new(ps, TS_GROUP_SETTLED, NULL, 1);
  group_arm(g);
  return g->out;
}

// The same for `Promise.any`: fulfils once one input has fulfilled or every
// one of them has rejected. Which index won, and the `AggregateError` for the
// case where none did, are both the compiler's to work out afterwards.
TsPromise *ts_group_first_ok(TsArray *ps) {
  TsGroupWait *g = group_new(ps, TS_GROUP_FIRST_OK, NULL, 1);
  group_arm(g);
  return g->out;
}

TsPromise *ts_promise_all(TsArray *ps, const TsElemOps *value_ops,
                          void (*store)(TsPromise *, TsArray *, int64_t),
                          const TsElemOps *result_ops, void *(*finish)(TsArray *)) {
  // The counting operations for what the output array holds, taken from the
  // inputs where the type is known. Taking `ps->eops` instead gave it the
  // *promise* operations, and releasing it then ran `ts_promise_drop` over a
  // row of doubles.
  const TsElemOps *vops = NULL;
  for (int64_t i = 0; i < ps->len && !vops; i++) {
    vops = ((TsPromise *)ts_load_ptr(ps->data + i * TS_PTR))->value_ops;
  }
  TsGroupWait *g = group_new(ps, TS_GROUP_ALL, result_ops, 1);
  g->vops = store ? value_ops : vops;
  g->all_store = store;
  g->all_finish = finish;
  group_arm(g);
  return g->out;
}

// Closures handed to a promise executor: the environment is the promise.
//
// Each is a closure *entry* rather than an ordinary helper, so each takes the
// count the caller wrote as its last parameter the way a compiled body does.
// None of them looks at it: what a `resolve` does with one argument and with
// none is the same thing, and the promise already knows which.
void ts_resolve_f64(void *env, double v, int64_t argc) {
  (void)argc;
  uint64_t bits;
  memcpy(&bits, &v, 8);
  ts_promise_resolve((TsPromise *)env, bits);
}
void ts_resolve_ptr(void *env, void *v, int64_t argc) {
  (void)argc;
  uint64_t bits = tsi_ptr_word(v);
  TsPromise *p = env;
  if (!p->state) promise_own_value(p, bits);
  ts_promise_resolve(p, bits);
}
// A `boolean` is not a `double` and must not travel as one. The promise keeps
// sixty-four bits and the `await` reads them back by the value's own type, so
// a `true` stored as the bits of `1.0` came back as whatever the low bit of
// `0x3FF0000000000000` is, which is zero: every `new Promise<boolean>` settled
// `false` whichever way it was resolved.
void ts_resolve_bool(void *env, int32_t v, int64_t argc) {
  (void)argc;
  ts_promise_resolve((TsPromise *)env, v ? 1u : 0u);
}
// The value is the word every call to a `(value: void) => void` passes for
// its one parameter, null where nothing was written, and is not read. It is
// in the signature because the closure's callers pass it: a native call
// would leave it in a register nobody looked at, and a WebAssembly
// `call_indirect` refuses a callee whose type leaves it out.
void ts_resolve_void(void *env, void *value, int64_t argc) {
  (void)value;
  (void)argc;
  ts_promise_resolve((TsPromise *)env, 0);
}

// `new Promise((resolve, reject) => ...)`'s second argument, and the `reject`
// half of `Promise.withResolvers`. Its environment is the promise, exactly as
// `resolve`'s is.
//
// The value is always an `Error`, because that is how the executor's parameter
// is typed, so the counting operations for it are the ones the compiler hands
// over at startup rather than something this has to be told per call.
// `reject(reason)`, where the reason is whatever the program handed it: node
// takes any value, so it arrives as an `unknown` and settles as one, and a
// handler reads it back out as the type it declared.
void ts_reject_unknown(void *env, void *reason, int64_t argc) {
  (void)argc;
  TsPromise *p = env;
  if (p->state) return;
  if (tsi_unknown_ops && reason) tsi_unknown_ops->dup(reason);
  settle(p, 2, 0, reason, tsi_unknown_ops);
}

// The handle, which is what a program holds and what `clearTimeout` takes.
void ts_timeout_dup(void *p) {
  TsTimeout *h = p;
  if (!h || h->rc == TS_RC_PERSISTENT) return;
  h->rc++;
}

void ts_timeout_drop(void *p) {
  TsTimeout *h = p;
  if (!h || h->rc == TS_RC_PERSISTENT) return;
  if (--h->rc > 0) return;
  // The timer, if it is still armed, keeps running: node's does too. What goes
  // away is the program's way of naming it, so the back pointer is cleared
  // rather than the timer cancelled.
  if (h->timer) h->timer->handle = NULL;
  ts_free(h, (int64_t)sizeof(TsTimeout));
}

TS_ELEM_OPS(ts_elem_timeout, void, ts_timeout_dup, ts_timeout_drop);

static void *timeout_handle(Timer *t) {
  TsTimeout *h = ts_alloc((int64_t)sizeof(TsTimeout));
  h->rc = 1;
  h->kind = TS_OBJ_TIMEOUT;
  h->timer = t;
  t->handle = h;
  return h;
}

void *ts_set_timeout(void *closure, double ms) {
  Timer *t = timer_new(ms);
  ts_obj_dup(closure);
  t->cb = closure;
  return timeout_handle(t);
}

// The same, repeating. Node clamps the period the way it clamps a delay, and
// the clamp is `timer_new`'s so there is one of it.
void *ts_set_interval(void *closure, double ms) {
  Timer *t = timer_new(ms);
  ts_obj_dup(closure);
  t->cb = closure;
  t->repeat_ms = (!(ms >= 1.0) || ms > 2147483647.0) ? 1.0 : ms;
  return timeout_handle(t);
}

// ------------------------------------------------------------ the check queue

void ts_immediate_dup(void *p) {
  TsImmediate *i = p;
  if (!i || i->rc == TS_RC_PERSISTENT) return;
  i->rc++;
}

void ts_immediate_drop(void *p) {
  TsImmediate *i = p;
  if (!i || i->rc == TS_RC_PERSISTENT) return;
  if (--i->rc > 0) return;
  if (i->cb) ts_closure_drop(i->cb);
  tsi_als_release(i->ctx);
  ts_free(i, (int64_t)sizeof(TsImmediate));
}

TS_ELEM_OPS(ts_elem_immediate, void, ts_immediate_dup, ts_immediate_drop);

// Off the loop's count, once and only once. A cleared immediate, an `unref`'d
// one and one that has run are all the same to the loop.
static void immediate_unwork(TsLoop *lp, TsImmediate *i) {
  if (!i->refed) return;
  i->refed = 0;
  lp->imm_refed--;
}

// `setImmediate(fn)`. Two references: the queue's and the caller's, which is
// the handle `clearImmediate` takes.
void *ts_set_immediate(void *closure) {
  TsLoop *lp = cur_loop();
  TsImmediate *i = ts_alloc((int64_t)sizeof(TsImmediate));
  i->rc = 2;
  i->kind = TS_OBJ_IMMEDIATE;
  ts_obj_dup(closure);
  i->cb = closure;
  i->ctx = tsi_als_capture();
  i->refed = 1;
  i->cancelled = 0;
  i->next = NULL;
  if (lp->imm_next_tail) lp->imm_next_tail->next = i;
  else lp->imm_next_head = i;
  lp->imm_next_tail = i;
  lp->imm_refed++;
  return i;
}

// `clearImmediate`. Not `clearTimeout`, which node leaves an immediate alone:
// the two are separate types there and each clear takes only its own, so
// `clearTimeout(setImmediate(f))` runs `f` under node and has to here.
void ts_clear_immediate(void *p) {
  TsImmediate *i = p;
  if (!i || i->cancelled) return;
  i->cancelled = 1;
  immediate_unwork(cur_loop(), i);
  // The closure goes now rather than when the queue reaches this entry: a
  // cleared immediate will not run, and holding its environment until then
  // keeps whatever it captured alive for nothing.
  if (i->cb) {
    ts_closure_drop(i->cb);
    i->cb = NULL;
  }
}

void ts_immediate_ref(void *p) {
  TsImmediate *i = p;
  if (!i || i->refed || i->cancelled || !i->cb) return;
  i->refed = 1;
  cur_loop()->imm_refed++;
}

void ts_immediate_unref(void *p) {
  TsImmediate *i = p;
  if (i) immediate_unwork(cur_loop(), i);
}

int32_t ts_immediate_has_ref(void *p) {
  TsImmediate *i = p;
  return i && i->refed;
}

// The check phase opens with the queue as it stood. Everything queued while it
// runs lands on the other half and waits for the next turn, which is what node
// does: an immediate that queues an immediate does not spin the check phase.
static void open_check_phase(TsLoop *lp) {
  if (lp->imm_head || !lp->imm_next_head) return;
  lp->imm_head = lp->imm_next_head;
  lp->imm_tail = lp->imm_next_tail;
  lp->imm_next_head = NULL;
  lp->imm_next_tail = NULL;
}

// One immediate, not the batch. Node drains the ticks and the microtasks after
// each of these before running the next, and returning to the top of the pump
// is what does that here, exactly as it does between two timer callbacks.
//
// Answers whether a callback ran. A cleared entry is skipped without spending
// the turn on it.
// What an immediate's callback leaves to be put back, which a cleanup puts
// back whether the callback returned or threw.
typedef struct {
  TsLoop *lp;
  TsAlsFrame *was;
  void *cb;
  TsImmediate *i;
} ImmediateRun;

static void immediate_call(void *p) {
  TsClosureRef *c = ((ImmediateRun *)p)->cb;
  void (*f)(void *, int64_t) = (void (*)(void *, int64_t))c->code;
  f(c->env, 0);
}

static void immediate_ran(void *p) {
  ImmediateRun *r = p;
  r->lp->als_cur = r->was;
  ts_closure_drop(r->cb);
  // The queue's own reference, which the program may or may not still hold
  // beside.
  ts_immediate_drop(r->i);
}

static int run_one_immediate(TsLoop *lp) {
  while (lp->imm_head) {
    TsImmediate *i = lp->imm_head;
    lp->imm_head = i->next;
    if (!lp->imm_head) lp->imm_tail = NULL;
    i->next = NULL;
    immediate_unwork(lp, i);
    void *cb = i->cb;
    i->cb = NULL;
    if (!i->cancelled && cb) {
      ImmediateRun run = {lp, lp->als_cur, cb, i};
      lp->als_cur = i->ctx;
      tsi_protected(immediate_call, immediate_ran, &run);
      return 1;
    }
    if (cb) ts_closure_drop(cb);
    ts_immediate_drop(i);
  }
  return 0;
}

// Whether the check queue is holding the loop up.
static int immediates_live(TsLoop *lp) { return lp->imm_refed > 0; }

// `clearTimeout` and `clearInterval`, which are one operation: node's are the
// same function and either name clears either kind. Clearing one that has
// already fired is a no-op, which is what the null back pointer says.
void ts_clear_timeout(void *p) {
  TsTimeout *h = p;
  if (!h || !h->timer) return;
  Timer *t = h->timer;
  if (t->cancelled) return;
  t->cancelled = 1;
  t->repeat_ms = 0;
  cur_loop()->ncancelled++;
  ts_promise_resolve(t->promise, 0);
  timer_sweep(cur_loop(), 0);
}

// A repeating action of this runtime's own, on the loop's own timer list.
//
// The handle is the timer, which is safe to hold only because a repeating one
// is freed nowhere but the cancel below: it re-arms itself otherwise. Whoever
// cancels clears its own pointer on the next line, so the window in which a
// pruned timer is still named is one in which nothing reads it.
//
// A period is libuv's and not `setInterval`'s: one past what a 32-bit integer
// holds is that long, which is node's `monitorEventLoopDelay` and
// `fs.watchFile` both, where `setInterval` would read it as one millisecond.
void *tsi_repeat_new(double ms, void (*fn)(void *), void (*drop)(void *),
                     void *ctx) {
  if (!(ms >= 1.0)) ms = 1.0;
  Timer *t = timer_arm(ms);
  t->native = fn;
  t->ndrop = drop;
  t->nctx = ctx;
  t->repeat_ms = ms;
  return t;
}

void tsi_repeat_cancel(void *h) {
  Timer *t = h;
  if (!t || t->cancelled) return;
  t->cancelled = 1;
  t->repeat_ms = 0;
  cur_loop()->ncancelled++;
  ts_promise_resolve(t->promise, 0);
  // Released here rather than at the free. A cancelled timer is pruned only
  // once it reaches the head of the heap or is swept with others, so a
  // program that cancels one and then ends would hold what the timer captured
  // until a prune that never comes.
  if (t->ndrop) t->ndrop(t->nctx);
  t->native = NULL;
  t->ndrop = NULL;
  t->nctx = NULL;
  timer_sweep(cur_loop(), 0);
}

void tsi_repeat_ref(void *h, int32_t on) {
  Timer *t = h;
  if (t) t->refed = on ? 1 : 0;
}

// `unref` and `ref`. A timer that is not referenced still fires if the loop is
// up for another reason; what it does not do is keep the loop up by itself.
void ts_timeout_unref(void *p) {
  TsTimeout *h = p;
  if (h && h->timer) h->timer->refed = 0;
}

void ts_timeout_ref(void *p) {
  TsTimeout *h = p;
  if (h && h->timer) h->timer->refed = 1;
}

int32_t ts_timeout_has_ref(void *p) {
  TsTimeout *h = p;
  return h && h->timer && h->timer->refed ? 1 : 0;
}

// `refresh`, which restarts the timer from now with the delay it was made
// with. A timer that has already fired stays fired, which is node's answer.
void ts_timeout_refresh(void *p) {
  TsTimeout *h = p;
  if (!h || !h->timer || h->timer->cancelled) return;
  TsLoop *lp = cur_loop();
  Timer *t = h->timer;
  double ms = t->repeat_ms > 0 ? t->repeat_ms : t->due_ms - t->armed_ms;
  if (!(ms >= 1.0)) ms = 1.0;
  t->due_ms = now_ms_f() + ms;
  t->armed_ms = now_ms_f();
  t->seq = lp->timer_seq++;
  // The heap orders on the deadline, so a timer whose deadline moved has to be
  // put back rather than left where it sits.
  for (int64_t i = 0; i < lp->ntimers; i++) {
    if (lp->timers[i] != t) continue;
    lp->timers[i] = lp->timers[lp->ntimers - 1];
    lp->ntimers--;
    if (i < lp->ntimers) {
      timer_sift_up(lp, i);
      timer_sift_down(lp, i);
    }
    timer_push(lp, t);
    return;
  }
}

// A callback the scheduler runs rather than a body the compiler split, which
// is what `tsi_promise_continue` already is: a task whose `resume` is C and
// whose frame is what it needs. Here the frame is the closure itself, so
// `finish_task` releasing the frame is what releases the captures.
static void closure_task(void *frame) {
  TsClosureRef *c = frame;
  ((void (*)(void *, int64_t))c->code)(c->env, 0);
}

static TsTask *callback_task(void *closure) {
  ts_obj_dup(closure);
  TsTask *t = tsi_bump_k(sizeof(TsTask), TS_K_TASK);
  memset(t, 0, sizeof(TsTask));
  // Taken where the task is made rather than where it runs, which is node's
  // rule for what a callback sees.
  t->als_ctx = tsi_als_capture();
  t->resume = closure_task;
  t->frame = closure;
  t->drop_frame = ts_closure_drop;
  // No promise: nothing awaits one of these, and `finish_task` leaves a null
  // one alone. `tsi_promise_continue` builds the same shape.
  task_register(t);
  cur_loop()->live_tasks++;
  return t;
}

// Carrying on next turn, in C, with no promise to wait on.
//
// `tsi_promise_continue` is the same shape and needs a promise; this is for a
// caller that only wants the turn. `readline` over a regular file is what asks:
// a file cannot be registered with a poller at all, so the read is done on the
// loop rather than woken by one, and doing it inline would deliver a line
// inside the call that asked for it.
void tsi_defer(void (*run)(void *), void *ctx, void (*drop)(void *)) {
  TsTask *t = tsi_bump_k(sizeof(TsTask), TS_K_TASK);
  memset(t, 0, sizeof(TsTask));
  // Taken where the task is made rather than where it runs, which is node's
  // rule for what a callback sees.
  t->als_ctx = tsi_als_capture();
  t->resume = run;
  t->frame = ctx;
  t->drop_frame = drop;
  task_register(t);
  cur_loop()->live_tasks++;
  ready_push(t);
}

TsString *ts_title(void);

static void warning_write(void *line) { fputs(line, stderr); }

// node's own warning line, which is `(name:pid) Warning: text` on stderr.
// `process.title` stands in for `process.release.name`, which is `node` there
// and is the name of the running program here. Written on the next tick, as
// node's `process.emitWarning` writes it from `process.nextTick`: the
// statement after the call prints first, on stdout and on stderr alike.
void ts_emit_warning(TsString *text, TsString *type) {
  TsString *t = ts_title();
  const char *kind = type && type->len ? tsi_cstr(type) : "Warning";
  const char *title = tsi_cstr(t);
  int pid = (int)getpid();
  int n = snprintf(NULL, 0, "(%s:%d) %s: %.*s\n", title, pid, kind, (int)text->len, ts_str_flatten(text));
  char *line = n >= 0 ? malloc((size_t)n + 1) : NULL;
  if (line) {
    snprintf(line, (size_t)n + 1, "(%s:%d) %s: %.*s\n", title, pid, kind, (int)text->len, ts_str_flatten(text));
    tsi_defer_tick(warning_write, line, free);
  }
  ts_str_drop(t);
}

// The same on the tick queue, which runs ahead of every promise reaction: a
// message node corks at a `write` is uncorked from there.
void tsi_defer_tick(void (*run)(void *), void *ctx, void (*drop)(void *)) {
  TsTask *t = tsi_bump_k(sizeof(TsTask), TS_K_TASK);
  memset(t, 0, sizeof(TsTask));
  t->als_ctx = tsi_als_capture();
  t->resume = run;
  t->frame = ctx;
  t->drop_frame = drop;
  task_register(t);
  cur_loop()->live_tasks++;
  tick_push(t);
}

// `queueMicrotask(cb)`.
//
// The ready queue, because that is this loop's microtask queue: a promise
// reaction lands there too, and node runs the two in the order they were
// queued. This used to be a zero-millisecond timer, which put it after every
// promise reaction and after every timer already armed:
// `queueMicrotask(a); Promise.resolve().then(b)` printed `b` then `a` where
// node prints `a` then `b`.
void ts_queue_microtask(void *closure) { ready_push(callback_task(closure)); }

// `process.nextTick(cb)`, which is ahead of the microtask queue rather than
// part of it.
void ts_next_tick(void *closure) { tick_push(callback_task(closure)); }

// --------------------------------------------------------------- generators
//
// A `function*` is the same state machine an `async function` is: the compiler
// splits the body at every `yield`, spills what is live across one into a heap
// frame, and returns. What differs is who drives it. A task is driven by the
// scheduler when the promise it waits on settles; a generator is driven by
// whoever calls `next()`, one value at a time, and may never end.

#define TS_GEN_YIELDED     (1u << 0) // set by ts_gen_yield, cleared before each entry
#define TS_GEN_DONE        (1u << 1)
#define TS_GEN_STARTED     (1u << 2)
#define TS_GEN_RETURNED    (1u << 3) // set by ts_gen_return: `value` is what the body returned
#define TS_GEN_FAILED      (1u << 4)
#define TS_GEN_HAS_PENDING (1u << 5)
#define TS_GEN_THROWING    (1u << 6)
#define TS_GEN_CLOSING     (1u << 7)
#define TS_GEN_VALUE_DUP   (1u << 8) // cached `value_ops && value_ops->dup`
#define TS_GEN_VALUE_DROP  (1u << 9) // cached `value_ops && value_ops->drop`

typedef struct TsGen {
  // Cache line 0 (64 bytes): everything touched on a hot turn.
  int32_t rc;
  int32_t kind;
  void (*resume)(void *);
  void *frame;
  // The value the last `yield` handed over, as raw bits, and how to count it,
  // from the yielded type. Once the body has returned a value it is that
  // value and its type's operations instead, until the step reporting the end
  // has been read.
  uint64_t value;
  // What `next(v)` sent, which the `yield` it resumes reads, tagged with the
  // operations of the type the caller sent it as. The body takes it during
  // that resumption or it is released when the resumption ends.
  uint64_t sent;
  const TsElemOps *sent_ops;
  // Cached `{ done, value }` step object (`iter_step_shape`) for Perceus
  // in-place reuse across consecutive generator turns when the caller did not
  // retain the previous step (`rc == 1`). Always NULL once `TS_GEN_DONE` is set.
  void *step_cache;
  uint32_t flags;
  uint32_t pad_;
  // Cache line 1: cold / teardown / abnormal-completion fields.
  const TsElemOps *value_ops;
  void (*drop_frame)(void *);
  // What `return(v)` or `throw(e)` handed over, held for the resumption it
  // asks for: the value the step reports where the body leaves without a
  // `return` of its own, or the error its `yield` throws.
  uint64_t pending;
  const TsElemOps *pending_ops;
  const TsElemOps *step_cache_ops;
} TsGen;

static inline void gen_set_value_ops(TsGen *g, const TsElemOps *ops) {
  g->value_ops = ops;
  uint32_t f = g->flags & ~(TS_GEN_VALUE_DUP | TS_GEN_VALUE_DROP);
  if (ops) {
    if (ops->dup) f |= TS_GEN_VALUE_DUP;
    if (ops->drop) f |= TS_GEN_VALUE_DROP;
  }
  g->flags = f;
}

void *ts_gen_new(void (*resume)(void *), void *frame, void (*drop_frame)(void *),
                 const TsElemOps *value_ops) {
  TsGen *g = tsi_bump_k(sizeof(TsGen), TS_K_MISC);
  memset(g, 0, sizeof(TsGen));
  g->rc = 1;
  g->kind = TS_OBJ_GEN;
  g->resume = resume;
  g->frame = frame;
  g->drop_frame = drop_frame;
  gen_set_value_ops(g, value_ops);
  return g;
}

static void gen_release_bits(uint64_t *bits, const TsElemOps *ops) {
  uint64_t raw = *bits;
  if (!raw) return;
  *bits = 0;
  if (!ops || !ops->drop) return;
  void *v;
  memcpy(&v, &raw, sizeof v);
  ops->drop(v);
}

__attribute__((noinline))
static void gen_drop_value(TsGen *g) {
  uint64_t raw = g->value;
  g->value = 0;
  void *v;
  memcpy(&v, &raw, sizeof v);
#if !defined(TS_STATS) && !defined(TS_RC_CHECK) && TSI_NUM_INLINE
  if (g->value_ops->any == TSI_ANY_UNKNOWN && (intptr_t)v <= 0) return;
#endif
  g->value_ops->drop(v);
}

// What the generator is still holding from its last `yield` or its `return`.
static void gen_release_value(TsGen *g) {
  uint64_t raw = g->value;
  g->flags &= ~TS_GEN_RETURNED;
  if (!raw) return;
  if (g->flags & TS_GEN_VALUE_DROP) {
    gen_drop_value(g);
    return;
  }
  g->value = 0;
}

static void gen_release_sent(TsGen *g) {
  uint64_t raw = g->sent;
  const TsElemOps *ops = g->sent_ops;
  g->sent = 0;
  g->sent_ops = NULL;
  if (raw && ops && ops->drop) {
    void *v;
    memcpy(&v, &raw, sizeof v);
    ops->drop(v);
  }
}

static void gen_release_step_cache(TsGen *g) {
  if (!g->step_cache) return;
  void *p = g->step_cache;
  const TsElemOps *ops = g->step_cache_ops;
  g->step_cache = NULL;
  g->step_cache_ops = NULL;
  if (ops && ops->drop) ops->drop(p);
}

// Perceus in-place reuse of the generator's cached `{ done, value }` step
// object (`iter_step_shape`). Succeeds only while the generator is still live
// and `g->step_cache` is uniquely held by this cache (`rc == 1`), returning
// an owned reference (`rc == 2`: 1 kept by cache, 1 handed to caller) so the
// caller can overwrite `done` and `value` in place with zero allocation.
//
// Every path that sets `TS_GEN_DONE` releases `g->step_cache` to NULL and
// `ts_gen_step_cache_set` refuses to cache once done, so `!p` also covers done.
void *ts_gen_step_try_reuse(TsGen *g) {
  if (__builtin_expect(!g, 0)) return NULL;
  void *p = g->step_cache;
  if (__builtin_expect(!p, 0)) return NULL;
  TsHeader *h = ts_header(p);
  if (__builtin_expect(tsi_rc_read(&h->rc) != 1, 0)) return NULL;
#if defined(TS_STATS) || defined(TS_RC_CHECK)
  ts_obj_dup(p);
#else
  h->rc = 2;
#endif
  return p;
}

// Cache a freshly allocated `iter_step_shape` object on `g` for reuse on the
// next turn. Releases any previously cached (escaped) step object.
void ts_gen_step_cache_set(TsGen *g, void *step, const TsElemOps *ops) {
  if (__builtin_expect(!g || (g->flags & TS_GEN_DONE) || !step || !ops ||
                           !ops->dup || !ops->drop,
                       0))
    return;
  if (g->step_cache == step) return;
  ops->dup(step);
  gen_release_step_cache(g);
  g->step_cache = step;
  g->step_cache_ops = ops;
}

void ts_gen_dup(TsGen *g) {
  if (__builtin_expect(!g || g->rc == TS_RC_PERSISTENT, 0)) return;
#ifdef TS_RC_CHECK
  if (g->rc < 0) rc_fail("dup of a generator whose count is already negative", g);
  if (g->kind != TS_OBJ_GEN)
    rc_fail("dup of a generator with a corrupt kind, probably already freed", g);
#endif
  g->rc++;
}

__attribute__((noinline))
static void gen_destroy(TsGen *g) {
  gen_release_value(g);
  gen_release_sent(g);
  gen_release_bits(&g->pending, g->pending_ops);
  gen_release_step_cache(g);
  if (g->frame && g->drop_frame) g->drop_frame(g->frame);
  g->frame = NULL;
  tsi_bump_free(g, sizeof(TsGen));
}

// A generator dropped part way through still owns everything its frame spilled
// at the `yield` it stopped at, which is what releasing the frame lets go.
void ts_gen_drop(TsGen *g) {
  if (__builtin_expect(!g || g->rc == TS_RC_PERSISTENT, 0)) return;
#ifdef TS_RC_CHECK
  if (g->rc < 0) rc_fail("drop of a generator whose count is already negative", g);
  if (g->kind != TS_OBJ_GEN)
    rc_fail("drop of a generator with a corrupt kind, probably already freed", g);
#endif
  if (--g->rc > 0) return;
  gen_destroy(g);
}

TS_ELEM_OPS(ts_elem_gen, TsGen, ts_gen_dup, ts_gen_drop);

__attribute__((noinline, cold))
static int32_t gen_next_done(TsGen *g) {
  if (!g) return 0;
  // A finished generator's steps carry nothing after the one that reported its
  // end.
  gen_release_value(g);
  gen_release_sent(g);
  return 0;
}

__attribute__((noinline, cold))
static int32_t gen_next_slow(TsGen *g) {
  // What was sent and not read is the caller's value nobody took.
  gen_release_sent(g);
  if ((g->flags & (TS_GEN_HAS_PENDING | TS_GEN_THROWING | TS_GEN_YIELDED |
                   TS_GEN_RETURNED)) == TS_GEN_HAS_PENDING) {
    // A `return(v)` the body ran its `finally` blocks for and did not
    // override with a `return` of its own reports `v`.
    gen_release_value(g);
    g->value = g->pending;
    gen_set_value_ops(g, g->pending_ops);
    g->pending = 0;
    g->flags |= TS_GEN_RETURNED;
  }
  gen_release_bits(&g->pending, g->pending_ops);
  g->flags &= ~(TS_GEN_HAS_PENDING | TS_GEN_THROWING);
  if (!(g->flags & TS_GEN_YIELDED)) {
    g->flags |= TS_GEN_DONE;
    if (!(g->flags & TS_GEN_RETURNED)) gen_release_value(g);
    gen_release_step_cache(g);
    // Nothing is live across the end of the body, so the frame can go now
    // rather than waiting for the last reference to the generator.
    if (g->frame && g->drop_frame) g->drop_frame(g->frame);
    g->frame = NULL;
  }
  if (g->flags & TS_GEN_FAILED) ts_throw(tsi_exc, tsi_exc_ops);
  return (g->flags & TS_GEN_YIELDED) != 0;
}

// Run to the next `yield`, or to the end. Answers whether a value came back.
int32_t ts_gen_next(TsGen *g) {
  if (__builtin_expect(!g || (g->flags & TS_GEN_DONE), 0))
    return gen_next_done(g);
  // The previous turn's value has been read by now, and the generator is the
  // only thing still holding it. When `TS_GEN_VALUE_DROP` is clear, every exit
  // path either overwrites `g->value` (yield / return) or zeroes it in
  // `gen_next_slow`.
  uint32_t flags = g->flags;
  g->flags = (flags & ~(TS_GEN_YIELDED | TS_GEN_RETURNED)) | TS_GEN_STARTED;
  if (__builtin_expect((flags & TS_GEN_VALUE_DROP) && g->value != 0, 0))
    gen_drop_value(g);
  TsLoop *lp = cur_loop();
  TsGen *prev = lp->cur_gen;
  lp->cur_gen = g;
  g->resume(g->frame);
  lp->cur_gen = prev;
  // Invariant: `g->pending != 0` implies `TS_GEN_HAS_PENDING` is set, so when
  // only `TS_GEN_YIELDED` is set and `g->sent == 0`, clearing `g->sent_ops`
  // completes the turn with no cold-path cleanup needed.
  uint32_t post = g->flags & (TS_GEN_YIELDED | TS_GEN_HAS_PENDING |
                              TS_GEN_THROWING | TS_GEN_FAILED);
  if (__builtin_expect(((uint64_t)(post ^ TS_GEN_YIELDED) | g->sent) == 0, 1)) {
    g->sent_ops = NULL;
    return 1;
  }
  return gen_next_slow(g);
}

__attribute__((noinline, cold))
static void gen_send_slow(TsGen *g, uint64_t bits, const TsElemOps *ops) {
  if (!g || (g->flags & TS_GEN_DONE)) {
    gen_release_bits(&bits, ops);
    return;
  }
  gen_release_sent(g);
  g->sent = bits;
  g->sent_ops = ops;
}

// `next(v)`: what the `yield` it resumes evaluates to. The generator owns it
// until that `yield` takes it.
void ts_gen_send(TsGen *g, uint64_t bits, const TsElemOps *ops) {
  if (__builtin_expect(!g, 0) ||
      __builtin_expect(((uint64_t)(g->flags & TS_GEN_DONE) | g->sent) != 0, 0)) {
    gen_send_slow(g, bits, ops);
    return;
  }
  g->sent = bits;
  g->sent_ops = ops;
}

// The value the running generator was resumed with, handed to the `yield`
// that reads it, which owns it from here. `undefined` where nothing was sent.
uint64_t ts_gen_take_sent(void) {
  TsGen *g = cur_loop()->cur_gen;
  if (__builtin_expect(!g, 0)) return 0;
  uint64_t bits = g->sent;
  g->sent = 0;
  return bits;
}

// What the sent value was sent as, which the `yield` reading it converts from.
const TsElemOps *ts_gen_sent_ops(void) {
  TsGen *g = cur_loop()->cur_gen;
  if (__builtin_expect(!g, 0)) return NULL;
  return g->sent_ops;
}

// `yield*` passing on to the generator it delegates to what the running one
// was resumed with.
void ts_gen_forward_sent(TsGen *inner) {
  TsGen *g = cur_loop()->cur_gen;
  if (__builtin_expect(!g || !inner, 0)) return;
  uint64_t bits = g->sent;
  const TsElemOps *ops = g->sent_ops;
  g->sent = 0;
  g->sent_ops = NULL;
  ts_gen_send(inner, bits, ops);
}

// `return v` out of a generator's body: the value the step reporting its end
// carries, owned by the generator until that step has been read.
void ts_gen_return(uint64_t bits, const TsElemOps *ops) {
  TsGen *g = cur_loop()->cur_gen;
  if (!g) {
    gen_release_bits(&bits, ops);
    return;
  }
  gen_release_value(g);
  g->value = bits;
  gen_set_value_ops(g, ops);
  g->flags |= TS_GEN_RETURNED;
}

// Whether the step just taken ended on a value the body returned.
int32_t ts_gen_returned(TsGen *g) {
  return g != NULL && (g->flags & TS_GEN_RETURNED) != 0;
}

void ts_gen_reject_current(void) {
  TsGen *g = cur_loop()->cur_gen;
  if (g) g->flags |= TS_GEN_FAILED;
}

// As with a promise: the reference comes with the value, because the bits
// carry nothing that would keep the generator alive until the caller has read
// them.
uint64_t ts_gen_value(TsGen *g) {
  uint64_t v = g->value;
  if ((g->flags & TS_GEN_VALUE_DUP) && v) {
    void *raw;
    memcpy(&raw, &v, sizeof raw);
#if !defined(TS_STATS) && !defined(TS_RC_CHECK) && TSI_NUM_INLINE
    if (g->value_ops->any == TSI_ANY_UNKNOWN && (intptr_t)raw <= 0) return v;
#endif
    g->value_ops->dup(raw);
  }
  return v;
}

// Transfer ownership of the last yielded or returned value directly out of
// `g`, avoiding a dup/drop pair across consecutive generator turns. Zeroing
// `g->value` makes the subsequent value release in `ts_gen_next` or
// `ts_gen_drop` skip calling `g->value_ops->drop`.
uint64_t ts_gen_take_value(TsGen *g) {
  uint64_t v = g->value;
  g->value = 0;
  return v;
}

const TsElemOps *ts_gen_value_ops(const TsGen *g) {
  return g->value_ops;
}

void ts_gen_yield(uint64_t bits) {
  TsGen *g = cur_loop()->cur_gen;
  if (__builtin_expect(!g, 0)) return;
  g->value = bits;
  g->flags |= TS_GEN_YIELDED;
}

int32_t ts_gen_done(TsGen *g) { return (g->flags & TS_GEN_DONE) != 0; }

// A generator over a builtin's iterator, which is what an array, a `Set` or a
// `Map` is held as where the program declared an `Iterable<T>` or an
// `Iterator<T>`: each step is the cursor's next slot, read at its own width,
// with a whole number the array keeps as an integer carried as the double
// every generator value is.
typedef struct GenOverIter {
  TsIter *it;
  int32_t widen;
} GenOverIter;

static void gen_over_iter_resume(void *frame) {
  GenOverIter *f = frame;
  void *slot = ts_iter_next_slot(f->it);
  if (__builtin_expect(!slot, 0)) return;
  TsGen *g = cur_loop()->cur_gen;
  uint64_t bits = 0;
  memcpy(&bits, slot, (size_t)tsi_iter_slot_width(f->it));
  if (f->widen) {
    int64_t n;
    memcpy(&n, &bits, sizeof n);
    double d = (double)n;
    memcpy(&bits, &d, sizeof bits);
  } else if ((g->flags & TS_GEN_VALUE_DUP) && bits) {
    g->value_ops->dup(tsi_word_ptr(bits));
  }
  g->value = bits;
  g->flags |= TS_GEN_YIELDED;
}

static void gen_over_iter_drop(void *frame) {
  GenOverIter *f = frame;
  ts_iter_drop(f->it);
  tsi_bump_free(f, sizeof *f);
}

// Whether a generator has `return` and `throw`, which one over a cursor has not.
int32_t ts_gen_resumable(TsGen *g) { return g->resume != gen_over_iter_resume; }

void *ts_gen_over_iter(TsIter *it, const TsElemOps *ops, int32_t widen) {
  GenOverIter *f = tsi_bump_k(sizeof *f, TS_K_MISC);
  ts_iter_dup(it);
  f->it = it;
  f->widen = widen;
  return ts_gen_new(gen_over_iter_resume, f, gen_over_iter_drop, ops);
}

// `return(v)` (1) and `throw(e)` (2): the body resumed at the `yield` it is
// waiting on, to leave as a `return` written there would, running its
// `finally` blocks, or to throw there, where it may catch it. One that has not
// started, or has finished, is done at once: a return reports `v` and a throw
// reaches the caller. Answers what `ts_gen_next` does, whether it yielded.
int32_t ts_gen_resume(TsGen *g, int32_t how, uint64_t bits, const TsElemOps *ops) {
  if (!g) return 0;
  if (g->resume == gen_over_iter_resume) {
    gen_release_bits(&bits, ops);
    tsi_throw_named("TypeError", how == 1 ? "iterator.return is not a function" : "iterator.throw is not a function");
  }
  if ((g->flags & TS_GEN_DONE) || !(g->flags & TS_GEN_STARTED)) {
    if (!(g->flags & TS_GEN_DONE)) {
      g->flags |= TS_GEN_DONE;
      gen_release_step_cache(g);
      if (g->frame && g->drop_frame) g->drop_frame(g->frame);
      g->frame = NULL;
    }
    gen_release_value(g);
    if (how == 2) {
      void *err;
      memcpy(&err, &bits, sizeof err);
      ts_throw(err, ops);
    }
    g->value = bits;
    gen_set_value_ops(g, ops);
    g->flags |= TS_GEN_RETURNED;
    return 0;
  }
  gen_release_bits(&g->pending, g->pending_ops);
  g->pending = bits;
  g->pending_ops = ops;
  g->flags |= TS_GEN_HAS_PENDING | (how == 2 ? TS_GEN_THROWING : TS_GEN_CLOSING);
  return ts_gen_next(g);
}

// The error a `throw(e)` resumed the body with, thrown at the `yield` it
// resumed, whose `catch` around it may take it.
[[noreturn]] void ts_gen_throw_pending(void) {
  TsGen *g = cur_loop()->cur_gen;
  void *err;
  memcpy(&err, &g->pending, sizeof err);
  const TsElemOps *ops = g->pending_ops;
  g->pending = 0;
  g->pending_ops = NULL;
  g->flags &= ~(TS_GEN_HAS_PENDING | TS_GEN_THROWING);
  ts_throw(err, ops);
}

// A `throw(e)` arriving at a `yield*` over another generator goes on to that
// one, whose `yield` throws it; one that has not started or has finished has
// no `yield` to throw at, so it is thrown here.
void ts_gen_forward_throw(TsGen *inner) {
  TsGen *g = cur_loop()->cur_gen;
  if (!inner || (inner->flags & TS_GEN_DONE) || !(inner->flags & TS_GEN_STARTED))
    ts_gen_throw_pending();
  gen_release_bits(&inner->pending, inner->pending_ops);
  inner->pending = g->pending;
  inner->pending_ops = g->pending_ops;
  inner->flags |= TS_GEN_HAS_PENDING | TS_GEN_THROWING;
  g->pending = 0;
  g->pending_ops = NULL;
  g->flags &= ~(TS_GEN_HAS_PENDING | TS_GEN_THROWING);
}

int32_t ts_gen_throwing(void) {
  TsGen *g = cur_loop()->cur_gen;
  if (__builtin_expect(!g, 0)) return 0;
  return (g->flags & TS_GEN_THROWING) != 0;
}

int32_t ts_gen_take_close(void) {
  TsGen *g = cur_loop()->cur_gen;
  if (__builtin_expect(!g, 0)) return 0;
  uint32_t flags = g->flags;
  if (__builtin_expect((flags & TS_GEN_CLOSING) == 0, 1)) return 0;
  g->flags = flags & ~TS_GEN_CLOSING;
  return 1;
}

void ts_gen_close(void *value) {
  TsGen *g = value;
  if (!g || (g->flags & TS_GEN_DONE)) return;
  if (!(g->flags & TS_GEN_STARTED)) {
    g->flags |= TS_GEN_DONE;
    gen_release_step_cache(g);
    if (g->frame && g->drop_frame) g->drop_frame(g->frame);
    g->frame = NULL;
    return;
  }
  g->flags |= TS_GEN_CLOSING;
  ts_gen_next(g);
}

// ------------------------------------------------------------- cancellation
//
// The first thing here JavaScript does not have. Swift's model is the one that
// fits a state machine: a task carries a flag, cancellation is cooperative,
// and it is observed at suspension points. Nothing is interrupted mid-turn,
// so a cancelled task is not a task whose invariants were broken half way
// through a statement.
//
// Where the check goes decides whether the throw is catchable.
// `ts_task_park` is a plain call in the park block with no unwind edge, so
// raising there would walk past the frame's cleanups and out of `enter` into
// the scheduler, which has no handler. `ts_await_value` is the terminator of
// the take block and already throws for a rejected promise, so it carries an
// unwind edge and a landing pad. So cancellation is observed in two steps:
// `ts_promise_settled` answers yes for a cancelled task, which sends the body
// to the take block rather than parking it, and `ts_await_value` raises there.
// That is what "checks it before registering as a waiter, and resumes into a
// throw rather than parking" comes to once the throw has to be catchable.

// Where a `CancellationError` keeps its message and how big one is, handed
// over at startup for the same reason the `Error` layout is: only the compiler
// knows, and it is synthesised only when the program can reach it.
static size_t cancel_msg_off, cancel_size;
static void *cancel_vtable;
static const TsElemOps *cancel_ops;
static int32_t cancel_kind;

void ts_set_cancel_layout(int64_t off, int64_t size, void *vtable,
                          const TsElemOps *ops, int64_t kind) {
  cur_loop()->cancel_armed = 1;
  cancel_msg_off = (size_t)off;
  cancel_size = (size_t)size;
  cancel_vtable = vtable;
  cancel_ops = ops;
  cancel_kind = (int32_t)kind;
}

// The value a task cancelled with no reason of its own throws.
static void *cancellation_error(const TsElemOps **ops_out) {
  if (!cancel_size) {
    *ops_out = NULL;
    return NULL;
  }
  TsString *msg = ts_str_new_lit("This operation was cancelled");
  void *err = ts_alloc((int64_t)cancel_size);
  if (cancel_kind) ts_header(err)->kind = cancel_kind;
  if (cancel_vtable) memcpy(err, &cancel_vtable, sizeof cancel_vtable);
  memcpy((char *)err + cancel_msg_off, &msg, sizeof msg);
  *ops_out = cancel_ops;
  return err;
}

static void task_cancel(TsTask *t, void *reason, const TsElemOps *ops) {
  if (!t || atomic_load_explicit(&t->cancelled, memory_order_relaxed)) return;
  atomic_store_explicit(&t->cancelled, 1, memory_order_relaxed);
  if (reason && ops) {
    ops->dup(reason);
    t->cancel_reason = reason;
    t->cancel_reason_ops = ops;
  }
  // A parked task is waiting on a promise that may never settle, so it has to
  // be made runnable or the cancellation is never observed.
  if (t->waiting_on) {
    TsPromise *p = t->waiting_on;
    for (int32_t i = 0; i < p->nwaiters; i++) {
      if (p->waiters[i] == t) {
        p->waiters[i] = p->waiters[p->nwaiters - 1];
        p->nwaiters--;
        break;
      }
    }
    t->waiting_on = NULL;
    ready_push(t);
  }
  // The subtree goes with it, which recursing reaches: a child cancelled here
  // may have started children of its own.
  for (TsTask *c = t->child_head; c; c = c->sibling_next) task_cancel(c, reason, ops);
}

// What this task was cancelled with, left where a handler reads it.
//
// `tsi_exc` and `tsi_exc_ops` are what `ts_throw` sets before it raises, so a
// caller that branches to its own handler instead sees the same two values.
static void set_cancelled(TsTask *t) {
  void *v = t->cancel_reason;
  const TsElemOps *ops = t->cancel_reason_ops;
  if (v && ops) {
    // The task keeps its own reference: a task can reach more than one
    // suspension point inside a `finally`, and each throw needs a live value.
    ops->dup(v);
    tsi_exc = v;
    tsi_exc_ops = ops;
    return;
  }
  const TsElemOps *o;
  void *e = cancellation_error(&o);
  if (!e) trap("a task was cancelled but the program declares no CancellationError");
  tsi_exc = e;
  tsi_exc_ops = o;
}


// `new AbortController()`. The controller and its signal are one object: the
// two are separate types to the compiler and the same eight bytes at run time,
// because `.signal` is the identity and nothing distinguishes them otherwise.
struct TsSignal {
  int32_t rc;
  int32_t kind;
  _Atomic int32_t aborted;
  void *reason;
  const TsElemOps *reason_ops;
  // The tasks that said this signal governs them, by calling
  // `throwIfAborted`. Bare pointers, so a task leaving takes itself off.
  TsTask **bound;
  int32_t nbound, bcap;
  // What the runtime itself is waiting on this signal for, which is not a
  // task: an HTTP request in flight is a chain of promise continuations and
  // has no frame to cancel. Bare pointers for the same reason the tasks are,
  // and the watcher takes itself off before it goes.
  struct SigWatch {
    void (*on_abort)(void *ctx);
    void *ctx;
  } *watchers;
  int32_t nwatch, wcap;
  void *firing_watch;
  bool dispatching_watch;
  // What the *program* is waiting on it for, which the watchers above cannot
  // be: those are C function pointers, and this is the same listener list
  // every other emitter here has, so `addEventListener("abort", f)` and
  // `signal.onabort = f` share one and run in the order they were registered.
  TsListener *on_abort;
  // The object an addon was handed for this signal, and how to let go of it.
  //
  // Node-API is the only caller and `napi_async.c` writes both fields; this
  // file only calls through them, so no symbol of that boundary is named here.
  // An addon handed a signal is handed an object carrying it and hangs its own
  // state on that object, so the object has to live exactly as long as the
  // signal: made in a wrapper's scope it would die with the call, and the
  // listener the addon registered would go with it before the abort it was
  // waiting for.
  void *view;
  void (*view_drop)(void *);
  // `AbortSignal.any`, from both ends. `sources` is what this one derives
  // from and holds a reference to each; `dependents` is what derives from this
  // one and holds none, each of those taking itself off as it goes. One
  // direction owning and the other not is what makes the pair safe without a
  // cycle: a source cannot be freed while something derived from it is alive,
  // so a bare back pointer names something that is still there.
  //
  // A list of its own rather than a `SigWatch`, and that is the standard's
  // order rather than a convenience: an abort algorithm runs *before* the
  // signal's own `abort` event and a dependent signal is aborted *after* it,
  // so the two cannot share a pass.
  struct TsSignal **sources;
  int32_t nsources;
  struct TsSignal **dependents;
  int32_t ndeps, depcap;
  struct TsSignal *sig_next;
};

// One signal derives from another, and stops. Declared here because
// `ts_signal_drop` takes the second and sits above both.
static void signal_undepend(TsSignal *src, TsSignal *dep);

static void task_unbind(TsTask *t) {
  for (TsSignal *s = cur_loop()->all_signals; s; s = s->sig_next) {
    for (int32_t i = 0; i < s->nbound; i++) {
      if (s->bound[i] == t) {
        s->bound[i] = s->bound[s->nbound - 1];
        s->nbound--;
        break;
      }
    }
  }
}

void *ts_signal_new(void) {
  TsLoop *lp = cur_loop();
  TsSignal *s = tsi_bump_k(sizeof(TsSignal), TS_K_MISC);
  memset(s, 0, sizeof *s);
  s->rc = 1;
  s->kind = TS_OBJ_SIGNAL;
  s->sig_next = lp->all_signals;
  lp->all_signals = s;
  return s;
}

void ts_signal_dup(TsSignal *s) {
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("dup of a signal whose count is already negative", s);
  if (s->kind != TS_OBJ_SIGNAL)
    rc_fail("dup of a signal with a corrupt kind, probably already freed", s);
#endif
  s->rc++;
}

void ts_signal_drop(TsSignal *s) {
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("drop of a signal whose count is already negative", s);
  if (s->kind != TS_OBJ_SIGNAL)
    rc_fail("drop of a signal with a corrupt kind, probably already freed", s);
#endif
  if (--s->rc > 0) return;
  for (TsSignal **pp = &cur_loop()->all_signals; *pp; pp = &(*pp)->sig_next) {
    if (*pp == s) {
      *pp = s->sig_next;
      break;
    }
  }
  // Before the watcher array goes, because letting go of the view is what
  // takes its watcher off this signal.
  if (s->view_drop) s->view_drop(s->view);
  s->view = NULL;
  s->view_drop = NULL;
  if (s->reason_ops && s->reason) s->reason_ops->drop(s->reason);
  s->reason = NULL;
  tsi_listeners_free(&s->on_abort);
  // The back pointer comes off before the source does, so nothing names this
  // one after it has gone.
  for (int32_t i = 0; i < s->nsources; i++) {
    signal_undepend(s->sources[i], s);
    ts_signal_drop(s->sources[i]);
  }
  free(s->sources);
  s->sources = NULL;
  s->nsources = 0;
  free(s->dependents);
  s->dependents = NULL;
  s->ndeps = s->depcap = 0;
  free(s->bound);
  s->bound = NULL;
  free(s->watchers);
  s->watchers = NULL;
  tsi_bump_free(s, sizeof(TsSignal));
}

TS_ELEM_OPS(ts_elem_signal, TsSignal, ts_signal_dup, ts_signal_drop);

int32_t ts_signal_aborted(TsSignal *s) {
  return atomic_load_explicit(&s->aborted, memory_order_relaxed) != 0;
}

// The caller takes a reference of its own, as everything that hands a counted
// value out of the runtime does.
void *ts_signal_reason(TsSignal *s) {
  if (s->reason && s->reason_ops) s->reason_ops->dup(s->reason);
  return s->reason;
}

// What a listener registered the standard's way is handed. One `Event` whose
// `type` is `abort`, built inside the walk so that a signal nothing listens to
// the standard's way allocates none.
static void *signal_abort_event(void *ctx) {
  (void)ctx;
  return tsi_event_new("abort");
}

// `abort(reason)`. The reason is required, because node's default is a
// `DOMException` reading "This operation was aborted" and bun's reads "The
// operation was aborted." -- there is no default this compiler could pick that
// agrees with both, so it asks for one rather than inventing a third.
void ts_signal_abort(TsSignal *s, void *reason, const TsElemOps *ops) {
  if (atomic_load_explicit(&s->aborted, memory_order_relaxed)) return;
  if (reason && ops) {
    ops->dup(reason);
    s->reason = reason;
    s->reason_ops = ops;
  }
  atomic_store_explicit(&s->aborted, 1, memory_order_relaxed);
  for (int32_t i = 0; i < s->nbound; i++) task_cancel(s->bound[i], reason, ops);
  s->nbound = 0;
  // Keep pending entries visible to unwatch: one callback may destroy another
  // operation before its abort callback runs. An aborted signal cannot append.
  for (int32_t i = 0; i < s->nwatch; i++) {
    struct SigWatch watch = s->watchers[i];
    s->watchers[i] = (struct SigWatch){0};
    if (watch.on_abort) {
      s->firing_watch = watch.ctx;
      s->dispatching_watch = true;
      watch.on_abort(watch.ctx);
      s->dispatching_watch = false;
      s->firing_watch = NULL;
    }
  }
  free(s->watchers);
  s->watchers = NULL;
  s->nwatch = s->wcap = 0;
  // The program's own listeners after the abort algorithms above, which is the
  // order the standard gives. The event object is built inside the walk and
  // only if something wants one.
  tsi_emit0_at(&s->on_abort, signal_abort_event, ts_event_drop, tsi_event_phase,
               NULL);
  // And the signals derived from this one last of all, so that a dependent's
  // `abort` event fires after this one's rather than inside its propagation.
  // That order was measured: `a.signal.addEventListener` beside
  // `AbortSignal.any([a.signal]).addEventListener` runs the source's first
  // under node and under bun.
  //
  // A reference on each for the length of the pass, because a listener above
  // may have been the last thing holding one, and the list is taken first so
  // that a dependent removing itself cannot walk it while it is being walked.
  int32_t nd = s->ndeps;
  TsSignal **deps = s->dependents;
  s->dependents = NULL;
  s->ndeps = s->depcap = 0;
  for (int32_t i = 0; i < nd; i++) ts_signal_dup(deps[i]);
  for (int32_t i = 0; i < nd; i++) {
    // The reason is handed on rather than rebuilt, and `ts_signal_abort` takes
    // a reference of its own.
    ts_signal_abort(deps[i], s->reason, s->reason_ops);
  }
  for (int32_t i = 0; i < nd; i++) ts_signal_drop(deps[i]);
  free(deps);
}

// One signal derives from another, which is what `AbortSignal.any` records.
// The dependent holds the source and the source names the dependent, so the
// back pointer is always to something still there.
static void signal_depend(TsSignal *src, TsSignal *dep) {
  if (src->ndeps == src->depcap) {
    src->depcap = src->depcap ? src->depcap * 2 : 2;
    src->dependents =
        realloc(src->dependents, sizeof(*src->dependents) * (size_t)src->depcap);
    if (!src->dependents) trap("out of memory deriving a signal");
  }
  src->dependents[src->ndeps++] = dep;
}

static void signal_undepend(TsSignal *src, TsSignal *dep) {
  for (int32_t i = 0; i < src->ndeps; i++) {
    if (src->dependents[i] != dep) continue;
    src->dependents[i] = src->dependents[src->ndeps - 1];
    src->ndeps--;
    return;
  }
}

// `signal.addEventListener("abort", f)`, `removeEventListener` and the
// `onabort` attribute, which is the mode the caller passes.
//
// A signal that has already aborted registers nothing new: the event fired
// once and does not fire again, so a listener added afterwards never runs.
// That is the standard's rule and node's behaviour, and it falls out of
// `ts_signal_abort` emptying nothing: the list is simply never walked again.
void ts_signal_add_abort(void *s, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen_as(&((TsSignal *)s)->on_abort, cb, (int32_t)mode, TS_SHAPE_EVENT);
}
void *ts_signal_get_abort(void *s) {
  return tsi_get_handler(((TsSignal *)s)->on_abort, TS_SHAPE_EVENT);
}

// What the runtime waits on a signal for, where the waiter is not a task.
//
// `ts_signal_check` binds the running task and cancels it at its next
// suspension point; a request in flight has no task, so what it needs is to be
// told. Answers whether it was already aborted, in which case nothing is
// registered and the caller acts now.
void *tsi_signal_view(TsSignal *s) { return s ? s->view : NULL; }

void tsi_signal_set_view(TsSignal *s, void *view, void (*drop)(void *)) {
  if (!s) return;
  if (s->view_drop) s->view_drop(s->view);
  s->view = view;
  s->view_drop = drop;
}

int32_t tsi_signal_watch(TsSignal *s, void (*on_abort)(void *), void *ctx) {
  if (atomic_load_explicit(&s->aborted, memory_order_relaxed)) return 1;
  if (s->nwatch == s->wcap) {
    int32_t kept = 0;
    for (int32_t i = 0; i < s->nwatch; i++)
      if (s->watchers[i].on_abort) s->watchers[kept++] = s->watchers[i];
    s->nwatch = kept;
  }
  if (s->nwatch == s->wcap) {
    s->wcap = s->wcap ? s->wcap * 2 : 2;
    s->watchers = realloc(s->watchers, sizeof(*s->watchers) * (size_t)s->wcap);
    if (!s->watchers) trap("out of memory watching a signal");
  }
  s->watchers[s->nwatch].on_abort = on_abort;
  s->watchers[s->nwatch].ctx = ctx;
  s->nwatch++;
  return 0;
}

void tsi_signal_unwatch(TsSignal *s, void *ctx) {
  if (s->dispatching_watch && s->firing_watch == ctx) return;
  for (int32_t i = 0; i < s->nwatch; i++) {
    if (!s->watchers[i].on_abort || s->watchers[i].ctx != ctx) continue;
    s->watchers[i] = (struct SigWatch){0};
    return;
  }
}

// `signal.throwIfAborted()`. Standard where it throws, and the point at which
// the running task says this signal governs it: from here on the cancellation
// is observed at every suspension point rather than only where the program
// remembers to look. A program that never calls this is not affected at all,
// which is what makes the stronger guarantee something asked for rather than
// something imposed.
void ts_signal_check(TsSignal *s) {
  TsLoop *lp = cur_loop();
  if (atomic_load_explicit(&s->aborted, memory_order_relaxed)) {
    if (s->reason && s->reason_ops) {
      s->reason_ops->dup(s->reason);
      ts_throw(s->reason, s->reason_ops);
    }
    const TsElemOps *o;
    void *e = cancellation_error(&o);
    if (!e) trap("a signal was aborted but the program declares no CancellationError");
    ts_throw(e, o);
  }
  if (!lp->cur_task) return;
  for (int32_t i = 0; i < s->nbound; i++)
    if (s->bound[i] == lp->cur_task) return;
  if (s->nbound == s->bcap) {
    s->bcap = s->bcap ? s->bcap * 2 : 2;
    s->bound = realloc(s->bound, sizeof(TsTask *) * (size_t)s->bcap);
    if (!s->bound) trap("out of memory");
  }
  s->bound[s->nbound++] = lp->cur_task;
}

// `AbortSignal.abort(reason)`: one that has already aborted.
//
// The reason is required for the same measured reason `controller.abort` needs
// one: node's default reads "This operation was aborted" and bun's reads "The
// operation was aborted.", so there is no default this could pick that agrees
// with both.
void *ts_signal_aborted_with(void *reason, const TsElemOps *ops) {
  TsSignal *s = ts_signal_new();
  ts_signal_abort(s, reason, ops);
  return s;
}

// `abort()` with no reason, which is node's `AbortError` reading "This
// operation was aborted". Node's is a `DOMException`; the one `Error` here
// carries the name and the message, which is what a program reads. Bun's
// reads "The operation was aborted.", and node is the contract.
static void *signal_default_reason(void) {
  return tsi_error_named("AbortError", "This operation was aborted");
}

void ts_signal_abort_default(TsSignal *s) {
  void *reason = signal_default_reason();
  ts_signal_abort(s, reason, tsi_error_ops);
  if (reason && tsi_error_ops) tsi_error_ops->drop(reason);
}

void *ts_signal_aborted_default(void) {
  TsSignal *s = ts_signal_new();
  ts_signal_abort_default(s);
  return s;
}

// `AbortSignal.timeout(ms)`: a signal that ends when the timer does, with
// node's `TimeoutError` reading "The operation was aborted due to timeout".
// The timer holds the signal and not the loop, as node's does not: a program
// that made one and finished is not kept up by it.
typedef struct SignalTimeout {
  TsSignal *s;
  TsPromise *p;
} SignalTimeout;

static void signal_timeout_drop(void *p) {
  SignalTimeout *w = p;
  ts_promise_drop(w->p);
  ts_signal_drop(w->s);
  free(w);
}

static void signal_timed_out(void *p) {
  SignalTimeout *w = p;
  void *reason = tsi_error_named("TimeoutError", "The operation was aborted due to timeout");
  ts_signal_abort(w->s, reason, tsi_error_ops);
  if (reason && tsi_error_ops) tsi_error_ops->drop(reason);
}

void *ts_signal_timeout(double ms) {
  TsSignal *s = ts_signal_new();
  TsPromise *t = ts_timer(ms > 0 ? ms : 0);
  tsi_timer_unref(t);
  SignalTimeout *w = malloc(sizeof *w);
  if (!w) trap("out of memory arming a signal's timeout");
  w->s = s;
  ts_signal_dup(s);
  w->p = t;
  ts_promise_dup(t);
  tsi_promise_continue(t, signal_timed_out, w, signal_timeout_drop);
  ts_promise_drop(t);
  return s;
}

// `AbortSignal.any(signals)`: one that ends as soon as any of them does,
// carrying that one's reason.
void *ts_signal_any(TsArray *signals) {
  TsSignal *out = ts_signal_new();
  int64_t n = signals ? signals->len : 0;
  if (n > 0) {
    out->sources = calloc((size_t)n, sizeof *out->sources);
    if (!out->sources) trap("out of memory deriving a signal");
    for (int64_t i = 0; i < n; i++) {
      TsSignal *src = ((TsSignal **)(void *)signals->data)[i];
      if (!src) continue;
      ts_signal_dup(src);
      out->sources[out->nsources++] = src;
      signal_depend(src, out);
    }
  }
  // One that had already ended decides this one at once, and the first of them
  // wins: that is what both engines answer for a list of two already-aborted
  // signals, measured rather than read.
  for (int32_t i = 0; i < out->nsources; i++) {
    TsSignal *src = out->sources[i];
    if (!atomic_load_explicit(&src->aborted, memory_order_relaxed)) continue;
    ts_signal_abort(out, src->reason, src->reason_ops);
    break;
  }
  return out;
}

// ---------------------------------------------------- structured concurrency
//
// Swift's `TaskGroup`, Rust's `JoinSet`, C++'s `when_all`. Children are owned
// by a scope, leaving the scope waits for them, and an error in one cancels
// the rest. What that buys is that no task outlives the scope that started it,
// so "spawn and forget" stops being a way to leak work.
//
// The children are ordinary tasks, started from inside the group body's task,
// so they are already that task's children in the tree cancellation walks.
// The group holds their promises and nothing else: a task is freed the moment
// it finishes, and holding one would be a dangling pointer the first time a
// group outlived a child.

static TsTask *group_owner(TsGroup *g);

struct TsGroup {
  int32_t rc;
  int32_t kind;
  const TsElemOps *value_ops;   // how to count what a child answers with
  TsTask *owner;                // the task the group was made in
  TsPromise **kids;
  int32_t nkids, kcap;
};

static TsTask *group_owner(TsGroup *g) { return g->owner; }

void *ts_group_new(const TsElemOps *value_ops) {
  TsGroup *g = tsi_bump_k(sizeof(TsGroup), TS_K_MISC);
  memset(g, 0, sizeof *g);
  g->rc = 1;
  g->kind = TS_OBJ_GROUP;
  g->value_ops = value_ops;
  g->owner = cur_loop()->cur_task;
  return g;
}

void ts_group_dup(TsGroup *g) {
  if (!g || g->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (g->rc < 0) rc_fail("dup of a task group whose count is already negative", g);
  if (g->kind != TS_OBJ_GROUP)
    rc_fail("dup of a task group with a corrupt kind, probably already freed", g);
#endif
  g->rc++;
}

// Cancel every child of the task this group was made in.
//
// By task rather than by promise: a promise says nothing about who is settling
// it, and the tree is where the answer already is. Children started before the
// group are cancelled too, which is what a scope means -- the group is the
// scope of the task that owns it.
static void group_cancel(TsGroup *g) {
  if (!g->owner) return;
  const TsElemOps *ops;
  void *reason = cancellation_error(&ops);
  // Only this group's children, not every child the owner has. The body that
  // spawned them is a child of the same task and is not part of what the group
  // owns, so cancelling it here would stop the very code doing the collecting.
  for (TsTask *c = g->owner->child_head; c; c = c->sibling_next)
    if (c->group == g) task_cancel(c, reason, ops);
  if (reason && ops) ops->drop(reason);
}

// Wait for every child to settle, whatever the outcome. Driving the loop is
// re-entrant in the same sense `ts_await` is: the task calling this is running
// rather than ready, so nothing here can re-enter it.
//
// An empty ready queue with no timer pending is the state where nothing can
// change the answer, which is the same deadlock `ts_await` reports and node
// calls an unfinished top-level await. Exiting 13 here rather than spinning is
// the decision that had to be made before this was built.
// Answers with the index of the first child, in spawn order, to have
// rejected, or -1 if every child settled without one.
//
// `stop_on_error` is what makes "an error in one cancels the rest" mean
// anything: waiting for every child first and only then looking for a failure
// would let the siblings run to the end before noticing, which is the same as
// not cancelling them at all.
static int32_t group_wait(TsGroup *g, int stop_on_error) {
  for (;;) {
    int32_t pending = 0;
    for (int32_t i = 0; i < g->nkids; i++) {
      if (stop_on_error && g->kids[i]->state == 2) return i;
      if (!g->kids[i]->state) pending++;
    }
    if (!pending) return -1;
#if TS_BROWSER
    if (!web_nested_wait(cur_loop())) {
      int32_t still = 0;
      for (int32_t i = 0; i < g->nkids; i++) still += !g->kids[i]->state;
      if (still) exit(13);
    }
#else
    if (!tsi_loop_alive()) exit(13);
    pump_once(1);
#endif
  }
}

// Cancel the rest and wait for them, then raise what the failing child threw.
[[noreturn]] static void group_fail(TsGroup *g, int32_t bad) {
  TsPromise *p = g->kids[bad];
  group_cancel(g);
  group_wait(g, 0);
  if (p->error_ops && p->error) p->error_ops->dup(p->error);
  ts_throw(p->error, p->error_ops);
}

// A group dropped without being joined cancels what it started and waits, so
// the frames those children were holding are released here rather than living
// as long as the process. That is what makes leaving the scope wait whether by
// returning or by throwing: both go through this.
void ts_group_drop(TsGroup *g) {
  if (!g || g->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (g->rc < 0) rc_fail("drop of a task group whose count is already negative", g);
  if (g->kind != TS_OBJ_GROUP)
    rc_fail("drop of a task group with a corrupt kind, probably already freed", g);
#endif
  if (--g->rc > 0) return;
  int32_t pending = 0;
  for (int32_t i = 0; i < g->nkids; i++)
    if (!g->kids[i]->state) pending++;
  if (pending) {
    group_cancel(g);
    group_wait(g, 0);
  }
  for (int32_t i = 0; i < g->nkids; i++) ts_promise_drop(g->kids[i]);
  free(g->kids);
  g->kids = NULL;
  tsi_bump_free(g, sizeof(TsGroup));
}

TS_ELEM_OPS(ts_elem_group, TsGroup, ts_group_dup, ts_group_drop);

// `group.spawn(f)`: the caller has already run `f`, because calling an async
// function runs it to its first suspension point and that is what JavaScript
// does everywhere else here. What is new is that the promise is the group's
// from now on.
// The two halves of `group.spawn(f)`: arm the adoption, run `f`, record what
// it answered with. Split because the compiler is what calls `f`, through a
// closure the runtime knows nothing about.
void ts_group_spawning(TsGroup *g) {
  TsLoop *lp = cur_loop();
  lp->adopting = g;
  lp->adopting_caller = lp->cur_task;
}

void ts_group_add(TsGroup *g, TsPromise *p) {
  // `f` may have answered with a promise no task settles, in which case
  // nothing was adopted and the arming has to be taken back down.
  cur_loop()->adopting = NULL;
  // The group takes the outcome, so a child that rejects is not an unhandled
  // rejection even where the group cancels the rest before reading it.
  p->handled = 1;
  ts_promise_dup(p);
  if (g->nkids == g->kcap) {
    g->kcap = g->kcap ? g->kcap * 2 : 4;
    g->kids = realloc(g->kids, sizeof(TsPromise *) * (size_t)g->kcap);
    if (!g->kids) trap("out of memory");
  }
  g->kids[g->nkids++] = p;
}

// Wait for every child and answer with what they answered, in spawn order.
//
// The first child to reject is what this throws, and the rest are cancelled
// before it does: an error in one is an error in the group. The wait comes
// first, so the array is complete before anything is read out of it.
TsArray *ts_group_collect(TsGroup *g) {
  int32_t bad = group_wait(g, 1);
  if (bad >= 0) group_fail(g, bad);
  // Built with the *result* element operations, not the children's promise
  // ones: the array holds what each child answered with. Getting that wrong is
  // an array that releases its contents as promises, which is the mistake
  // `Promise.all` made and `tests/leaks/rejection_and_all.ts` pins.
  int64_t width = tsi_elem_width(g->value_ops);
  TsArray *out = ts_array_new(width, g->nkids, g->value_ops);
  for (int32_t i = 0; i < g->nkids; i++) {
    uint64_t v = ts_promise_take_value(g->kids[i]);
    memcpy(out->data + (size_t)i * (size_t)width, &v, (size_t)width);
  }
  return out;
}

// Leaving the scope on the way out of the body: wait, and raise the first
// child failure. Separate from `collect` because a body that never collected
// still may not leave children running.
void ts_group_join(TsGroup *g) {
  int32_t bad = group_wait(g, 1);
  if (bad >= 0) group_fail(g, bad);
}

// Leaving the scope with an exception already in flight: cancel, wait, and
// keep the exception that got us here. A child's own failure is not raised
// over the top of the one being handled.
void ts_group_abandon(TsGroup *g) {
  group_cancel(g);
  group_wait(g, 0);
}

int64_t ts_group_size(TsGroup *g) { return g->nkids; }

// --------------------------------------------------- asynchronous generators
//
// A plain generator is driven by whoever calls `next()`, one value at a time,
// and never leaves the caller's stack. An async generator may `await` between
// two yields, so the caller's `next()` has to return before the value exists:
// it hands back a promise instead, and the scheduler drives the gap.
//
// So the body needs a task, and the task outlives any one `next()`. What the
// task's promise is changes per step: it is whichever queued request is at the
// head, so the catch-all every coroutine carries rejects the right one.

static TsAsyncGen *cur_agen_of(TsTask *t) { return t ? t->agen : NULL; }

void ts_agen_dup(TsAsyncGen *g);
void ts_agen_drop(TsAsyncGen *g);

// An async generator over a source that steps itself, which is what makes a
// stream an `AsyncIterable` where a program asks for one. The source is the
// generator's from here on: `drop` lets go of it with the generator.
void *tsi_agen_over(TsPromise *(*step)(void *), void *source, void (*drop)(void *),
                    const TsElemOps *value_ops) {
  TsAsyncGen *g = tsi_bump_k(sizeof(TsAsyncGen), TS_K_MISC);
  memset(g, 0, sizeof *g);
  g->rc = 1;
  g->kind = TS_OBJ_AGEN;
  g->value_ops = value_ops;
  g->source_step = step;
  g->source = source;
  g->source_drop = drop;
  return g;
}

void *ts_agen_new(void (*resume)(void *), void *frame, void (*drop_frame)(void *),
                  const TsElemOps *value_ops) {
  TsAsyncGen *g = tsi_bump_k(sizeof(TsAsyncGen), TS_K_MISC);
  memset(g, 0, sizeof *g);
  g->rc = 1;
  g->kind = TS_OBJ_AGEN;
  g->resume = resume;
  g->frame = frame;
  g->drop_frame = drop_frame;
  g->value_ops = value_ops;
  return g;
}

static void agen_release_value(TsAsyncGen *g) {
  if (!g->value_ops || !g->value_ops->drop || !g->value) return;
  void *v;
  memcpy(&v, &g->value, sizeof v);
  g->value_ops->drop(v);
  g->value = 0;
}

// Take the task back off whatever list holds it. A waiter list and the ready
// queue both hold bare pointers, so freeing a task still on one is a
// use-after-free the next time that list is walked.
static void agen_detach_task(TsAsyncGen *g) {
  TsLoop *lp = cur_loop();
  TsTask *t = g->task;
  if (!t) return;
  if (t->waiting_on) {
    TsPromise *p = t->waiting_on;
    for (int32_t i = 0; i < p->nwaiters; i++) {
      if (p->waiters[i] == t) {
        p->waiters[i] = p->waiters[p->nwaiters - 1];
        p->nwaiters--;
        break;
      }
    }
    t->waiting_on = NULL;
  } else if (t->parked) {
    for (TsTask **pp = &lp->ready_head; *pp; pp = &(*pp)->next) {
      if (*pp == t) {
        *pp = t->next;
        if (lp->ready_tail == t) {
          lp->ready_tail = lp->ready_head;
          for (TsTask *w = lp->ready_head; w; w = w->next) lp->ready_tail = w;
        }
        break;
      }
    }
  }
  t->frame = NULL;
  t->promise = NULL;
  t->agen = NULL;
  task_unregister(t);
  lp->live_tasks--;
  tsi_bump_free(t, sizeof(TsTask));
  g->task = NULL;
}

// The body ran off its end. Everything it spilled goes with the frame, which
// is released now rather than when the last reference to the generator does.
static void agen_end(TsAsyncGen *g) {
  g->done = 1;
  agen_release_value(g);
  agen_detach_task(g);
  if (g->frame && g->drop_frame) g->drop_frame(g->frame);
  g->frame = NULL;
}

// Settle the request at the head of the queue and take it off.
//
// `yielded` says whether there is a value, and the generator hands its
// reference straight over rather than taking a second: nothing else is holding
// it by the time this runs.
static void agen_settle_head(TsAsyncGen *g, int yielded) {
  AgenStep *s = g->qhead;
  if (!s) return;
  g->qhead = s->next;
  if (!g->qhead) g->qtail = NULL;
  TsPromise *p = s->p;
  tsi_bump_free(s, sizeof(AgenStep));
  if (g->task) g->task->promise = NULL;
  p->agen_done = !yielded;
  if (!p->state) {
    if (yielded) {
      p->value_ops = g->value_ops;
      ts_promise_resolve(p, g->value);
      g->value = 0;
    } else {
      ts_promise_resolve(p, 0);
    }
  } else {
    // The body threw, and the catch-all rejected this promise before
    // returning. Whatever the last `yield` left is still the generator's.
    agen_release_value(g);
  }
  ts_promise_drop(p);
  ts_agen_drop(g);
}

static void agen_pump(TsAsyncGen *g);

// One entry into the body has returned. It either handed a value over, parked
// on a promise, or ran to the end, and those are the only three.
static void agen_after_step(TsAsyncGen *g) {
  if (!g->yielded && g->task && g->task->parked) return;
  ts_agen_dup(g);
  if (!g->yielded) agen_end(g);
  agen_settle_head(g, g->yielded);
  // Entered by the scheduler rather than from the loop below, so the next
  // queued request is this function's to start.
  if (!g->running) agen_pump(g);
  ts_agen_drop(g);
}

// A request answered without entering the body: it has finished, or it never
// started and a `return()` or `throw(e)` means it never will. A `throw(e)`
// rejects with `e` and the other two answer the end.
static void agen_settle_unentered(TsAsyncGen *g) {
  AgenStep *s = g->qhead;
  if (s->how == 2) {
    void *err;
    memcpy(&err, &s->bits, sizeof err);
    s->bits = 0;
    tsi_promise_reject_with(s->p, err, s->ops);
  }
  agen_settle_head(g, 0);
}

static void agen_pump(TsAsyncGen *g) {
  if (g->running || (g->task && g->task->parked)) return;
  ts_agen_dup(g);
  g->running = 1;
  while (g->qhead) {
    if (!g->done && g->qhead->how && !g->started) agen_end(g);
    if (g->done) {
      agen_settle_unentered(g);
      continue;
    }
    AgenStep *head = g->qhead;
    g->started = 1;
    g->closing = head->how == 1;
    g->throwing = head->how == 2;
    gen_release_bits(&g->pending, g->pending_ops);
    g->pending = head->bits;
    g->pending_ops = head->ops;
    head->bits = 0;
    if (!g->task) {
      TsTask *t = tsi_bump_k(sizeof(TsTask), TS_K_TASK);
      memset(t, 0, sizeof *t);
      t->resume = g->resume;
      t->frame = g->frame;
      t->agen = g;
      task_register(t);
      cur_loop()->live_tasks++;
      g->task = t;
    }
    g->task->promise = g->qhead->p;
    enter(g->task);
    // Parked on an `await`: the scheduler owns the next entry, and the head of
    // the queue is still waiting for it.
    if (g->task && g->task->parked) break;
  }
  g->running = 0;
  ts_agen_drop(g);
}

// One request, `next()`, `return()` or `throw(e)` by `how`. The promise
// settles at the next `yield`, at the end of the body, or with whatever the
// body threw. Requests queue behind one another, so a `return()` made while a
// `next()` is still running waits for it, as the specification has it.
TsPromise *ts_agen_resume(TsAsyncGen *g, int32_t how, uint64_t bits, const TsElemOps *ops) {
  if (g->source_step) {
    if (!how) return g->source_step(g->source);
    gen_release_bits(&bits, ops);
    tsi_throw_named("TypeError", "return() and throw() on an iterator over a stream are not supported yet");
  }
  TsPromise *p = ts_promise_new_of(g->value_ops);
  if (g->done && how != 2) {
    p->agen_done = 1;
    ts_promise_resolve(p, 0);
    return p;
  }
  AgenStep *s = tsi_bump_k(sizeof(AgenStep), TS_K_TASK);
  s->p = p;
  s->next = NULL;
  s->how = how;
  s->bits = bits;
  s->ops = ops;
  // A requested step outlives the iterator reference that requested it.
  // Pump guards defer its final release until no active walk still uses g.
  ts_agen_dup(g);
  ts_promise_dup(p);  // the queue's own reference, released when it settles
  if (g->qtail) g->qtail->next = s;
  else g->qhead = s;
  g->qtail = s;
  agen_pump(g);
  return p;
}

TsPromise *ts_agen_step(TsAsyncGen *g) { return ts_agen_resume(g, 0, 0, NULL); }

// What the body asks at each `yield` it resumes from, the same three
// questions a plain generator's body asks of `ts_gen_take_close` and the two
// beside it.
int32_t ts_agen_take_close(void) {
  TsAsyncGen *g = cur_agen_of(cur_loop()->cur_task);
  if (!g) return 0;
  int32_t closing = g->closing;
  g->closing = 0;
  return closing;
}

int32_t ts_agen_throwing(void) {
  TsAsyncGen *g = cur_agen_of(cur_loop()->cur_task);
  return g && g->throwing;
}

[[noreturn]] void ts_agen_throw_pending(void) {
  TsAsyncGen *g = cur_agen_of(cur_loop()->cur_task);
  void *err;
  memcpy(&err, &g->pending, sizeof err);
  const TsElemOps *ops = g->pending_ops;
  g->pending = 0;
  g->pending_ops = NULL;
  g->throwing = 0;
  ts_throw(err, ops);
}

// A `throw(e)` arriving at a `yield*` goes on to the generator it steps: a
// plain one throws it at its own `yield`, and one that has not started or has
// finished has none to throw at, so it is thrown here.
void ts_agen_forward_throw(TsGen *inner) {
  TsAsyncGen *g = cur_agen_of(cur_loop()->cur_task);
  if (!inner || (inner->flags & TS_GEN_DONE) || !(inner->flags & TS_GEN_STARTED))
    ts_agen_throw_pending();
  gen_release_bits(&inner->pending, inner->pending_ops);
  inner->pending = g->pending;
  inner->pending_ops = g->pending_ops;
  inner->flags |= TS_GEN_HAS_PENDING | TS_GEN_THROWING;
  g->pending = 0;
  g->pending_ops = NULL;
  g->throwing = 0;
}

// An async one is asked, as a request of its own, and answers a promise.
TsPromise *ts_agen_forward_throw_async(TsAsyncGen *inner) {
  TsAsyncGen *g = cur_agen_of(cur_loop()->cur_task);
  uint64_t bits = g->pending;
  const TsElemOps *ops = g->pending_ops;
  g->pending = 0;
  g->pending_ops = NULL;
  g->throwing = 0;
  return ts_agen_resume(inner, 2, bits, ops);
}

// Whether the step this promise settled was the one that ended the body.
int32_t ts_agen_step_done(TsPromise *p) { return p->agen_done; }

const TsElemOps *tsi_agen_value_ops(const TsAsyncGen *g) { return g->value_ops; }

void tsi_promise_end(TsPromise *p) {
  p->agen_done = 1;
  ts_promise_resolve(p, 0);
}

int32_t tsi_promise_ended(TsPromise *p) { return p->agen_done; }

void ts_agen_yield(uint64_t bits) {
  TsAsyncGen *g = cur_agen_of(cur_loop()->cur_task);
  if (!g) return;
  g->value = bits;
  g->yielded = 1;
}

void ts_agen_dup(TsAsyncGen *g) {
  if (!g || g->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (g->rc < 0) rc_fail("dup of an async generator whose count is already negative", g);
  if (g->kind != TS_OBJ_AGEN)
    rc_fail("dup of an async generator with a corrupt kind, probably already freed", g);
#endif
  g->rc++;
}

// An async generator dropped part way through still owns everything its frame
// spilled at the suspension it stopped at, and may still have a task parked on
// some promise's waiter list. Both go here.
void ts_agen_drop(TsAsyncGen *g) {
  if (!g || g->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (g->rc < 0) rc_fail("drop of an async generator whose count is already negative", g);
  if (g->kind != TS_OBJ_AGEN)
    rc_fail("drop of an async generator with a corrupt kind, probably already freed", g);
#endif
  if (--g->rc > 0) return;
  while (g->qhead) {
    AgenStep *s = g->qhead;
    g->qhead = s->next;
    gen_release_bits(&s->bits, s->ops);
    ts_promise_drop(s->p);
    tsi_bump_free(s, sizeof(AgenStep));
  }
  g->qtail = NULL;
  gen_release_bits(&g->pending, g->pending_ops);
  agen_release_value(g);
  // Before the frame goes: the promise this task is parked on is one of the
  // things the frame is holding, so releasing the frame first would leave this
  // walking a freed waiter list.
  agen_detach_task(g);
  if (g->frame && g->drop_frame) g->drop_frame(g->frame);
  g->frame = NULL;
  if (g->source && g->source_drop) g->source_drop(g->source);
  g->source = NULL;
  tsi_bump_free(g, sizeof(TsAsyncGen));
}

TS_ELEM_OPS(ts_elem_agen, TsAsyncGen, ts_agen_dup, ts_agen_drop);
