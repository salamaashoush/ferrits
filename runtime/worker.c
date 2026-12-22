// A worker is a thread, not an isolate.
//
// Node's worker is a V8 isolate with a heap, a module loader and a bytecode
// compiler of its own, which is why `new Worker` costs 15.3 ms there. Every
// entry point this program can start was compiled into the binary before it
// ran, so what is left here is a `pthread`, an event loop of its own and a
// queue at each end: 0.036 ms on the machine `NEXT-CONCURRENCY.md` measures
// on, which is 425 times cheaper.
//
// Shared-nothing, which is what `crates/ferrits/src/api/worker_threads.rs` chose so that the
// whole-program sharing analysis stage 7 wants is not a prerequisite for
// having workers at all. The two threads share no counted value: the bump
// arena is per thread, the loop is per thread, and a message is bytes. What
// may cross is decided while compiling, so a value that may not is a compile
// error naming it rather than a data race nothing can find.
//
// A message is a completion on the receiving loop and nothing else. That is
// not a shortcut: `tsi_pool_post` is the call a thread the pool does not own
// already uses to reach a loop, `napi_call_threadsafe_function` has gone
// through it since the addon work, and a second mechanism for one invariant is
// the one that ends up leaking.
#include "arraybuffer.h"
#include "async.h"
#include "emitter.h"
#include "event.h"
#include "except.h"
#include "fds.h"
#include "http.h"

#include <setjmp.h>
#include <unistd.h>
#include <unwind.h>
#include "poll.h"
#include "pool.h"
#include "rt.h"
#include "text.h"

#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#if defined(__linux__)
#include <sys/prctl.h>
#endif
#if defined(__GLIBC__) && !defined(__wasi__)
#include <malloc.h>
#endif

typedef void (*TsWorkerEntry)(void);

// `environmentData`, which is a *per thread* table and not a shared one.
//
// That is node's semantics and was measured rather than assumed: a
// `setEnvironmentData` after a worker started is invisible to it, and a
// worker's own is invisible to its parent. So what a worker gets is a snapshot
// taken where `new Worker` runs, and each thread's table is its own from then
// on. Nothing is shared, so nothing needs a lock.
//
// The values are strings, which is narrower than node's `any` and is what one
// type for the whole program can be without a second checking round. A key or
// a value that is not one is a compile error naming it.
typedef struct TsEnvEntry {
  struct TsEnvEntry *next;
  TsString *key;
  TsString *val;
} TsEnvEntry;

static _Thread_local TsEnvEntry *env_data;

static TsEnvEntry *env_find(TsString *k) {
  for (TsEnvEntry *e = env_data; e; e = e->next) {
    if (ts_str_eq(e->key, k)) return e;
  }
  return NULL;
}

void ts_env_data_set(void *kp, void *vp) {
  TsString *k = kp, *v = vp;
  TsEnvEntry *e = env_find(k);
  if (e) {
    ts_str_dup(v);
    ts_str_drop(e->val);
    e->val = v;
    return;
  }
  e = xalloc(sizeof(TsEnvEntry));
  ts_str_dup(k);
  ts_str_dup(v);
  e->key = k;
  e->val = v;
  e->next = env_data;
  env_data = e;
}

void *ts_env_data_get(void *kp) {
  TsEnvEntry *e = env_find(kp);
  if (!e) return NULL;
  ts_str_dup(e->val);
  return e->val;
}

// The snapshot a worker is started with, built on the thread that starts it
// and adopted by the thread that runs. Both halves share every string they
// carry, which is what makes the copy a store rather than a walk.
static TsEnvEntry *env_snapshot(void) {
  TsEnvEntry *out = NULL;
  for (TsEnvEntry *e = env_data; e; e = e->next) {
    TsEnvEntry *c = xalloc(sizeof(TsEnvEntry));
    ts_share_str(e->key);
    ts_share_str(e->val);
    ts_str_dup(e->key);
    ts_str_dup(e->val);
    c->key = e->key;
    c->val = e->val;
    c->next = out;
    out = c;
  }
  return out;
}

static void env_free(TsEnvEntry *list) {
  while (list) {
    TsEnvEntry *next = list->next;
    ts_str_drop(list->key);
    ts_str_drop(list->val);
    tsi_stat_release(sizeof(TsEnvEntry));
    free(list);
    list = next;
  }
}

typedef struct TsWorker TsWorker;

typedef struct {
  int32_t fd;
  size_t n;
  char bytes[];
} StdioChunk;

enum {
  TS_MSG_VALUE = 0,
  TS_MSG_EXIT = 1,
  TS_MSG_ONLINE = 2,
  TS_MSG_STR = 3,
  TS_MSG_OBJ = 4,
  // A `boolean`, which is neither a double nor a pointer and so cannot ride
  // in either of the two above. One word either way; what differs is the
  // listener's own parameter, and calling a closure through the wrong one is
  // reading the value out of the wrong register.
  TS_MSG_BOOL = 6,
  // One end telling the other it has gone. It goes through the queue every
  // message goes through rather than beside it, so `close` cannot arrive
  // before the last message the closing end sent.
  TS_MSG_CLOSE = 5,
  // What the worker threw and nothing caught, just ahead of its `exit`: an
  // `Error` where `value` is one, and otherwise the text node prints for it.
  TS_MSG_ERROR = 7,
  // What the worker wrote to its standard output or error, which the parent's
  // loop writes through its own stream: see `tsi_stdio_forward`. Through this
  // queue, so a worker's last line cannot arrive after its `exit`.
  TS_MSG_STDIO = 8,
};

// The two ends of a conversation.
//
// `TS_END_HOST` is the thread that started it, which for a worker is the one
// that wrote `new Worker` and for a channel is whichever end the program
// called `port1`. `TS_END_GUEST` is the other. Everything about a conversation
// is symmetric between them except a worker's own bookkeeping -- the exit
// code, the `online` event, the thread -- which belongs to the host end.
enum { TS_END_HOST = 0, TS_END_GUEST = 1 };

// Every emitted structured clone has this shape: the value, and the memo that
// spans the walk. Declared as a function pointer rather than a `void *`
// because C has no portable cast between the two and `-Wpedantic` is on.
typedef void *(*TsCloneFn)(void *, void *);
void *ts_clone_value_with(void *p, TsCloneFn f, void *transfers, const TsElemOps *ops);

// One message, in the receiving loop's completion queue.
//
// `TsWork` first, so the pointer the queue hands back casts to this. `run` is
// never entered: there is no work to do on a pool thread, the sending thread
// having already done it, and what is left is the half that has to be on the
// receiver's.
typedef struct TsMessage {
  TsWork work;
  // Counted. A worker whose parent dropped its last reference while a message
  // was in flight would otherwise be freed under the delivery.
  TsWorker *w;
  double value;
  // The counted value a message carries, where it carries one. The message
  // owns a reference and the delivery gives it back, the listener borrowing
  // exactly as every other emit's pointer argument is borrowed.
  //
  // A string is *shared* rather than copied, and that is sound because a
  // string here is immutable: `ts_share_str` moves its count into the
  // encoding's negative half, so every dup and drop of it from either thread
  // is atomic, and what node's structured clone would have produced is a
  // second string nothing can tell from this one.
  //
  // Anything else is the copy `runtime/clone.c` and the emitted walk made, and
  // it is copied because node's structured clone is: a sender that keeps its
  // value sees an unchanged one. The copy is made on the sending thread and
  // freed on the receiving one, which is the case `core.c` already describes,
  // and nothing counts it from two threads because the sender never names it.
  void *val;
  // How to let go of `val`, which is null for a string and the layout's own
  // pair for a copy. It is the only thing the two deliveries differ by.
  const TsElemOps *ops;
  // Which of the kinds above this is. `TS_MSG_VALUE` and its two counted
  // spellings are a `postMessage`; the rest are bookends, sent once each, and
  // they go through this queue rather than beside it so that `online` cannot
  // arrive after the first message and `exit` cannot arrive before the last.
  int32_t kind;
  // Which end this is for, which is the only thing a delivery needs to know to
  // reach the right listener list. One `deliver` for both directions rather
  // than one each, because the two differed only in which list they read.
  int32_t to;
  // Whether `receiveMessageOnPort` took it before the loop turned. The message
  // is on two lists at once, the receiving loop's completion queue and the
  // inbox below, and this is how the two consumers agree which of them got it.
  int32_t taken;
  // The pending list before the worker has a loop, and the held list once a
  // message has reached an end that has not started: never both at once.
  struct TsMessage *qnext;
  // The inbox is doubly linked, because the synchronous take unlinks from the
  // middle: a program may drain one message while several are waiting.
  struct TsMessage *inext, *iprev;
} TsMessage;

struct TsWorker {
  // Both threads hold a reference, so this one count is atomic where every
  // other count in the runtime is not. It is one word per worker touched a
  // handful of times, not the encoding's negative half: a type with its own
  // dup and drop pair never reaches the generic path, so nothing else pays.
  int32_t rc;
  int32_t kind;

  // A thread `serve({ workers })` started: the listening socket it joins
  // when its entry reaches the `serve` call. Its descriptor is -1 otherwise.
  TsServeJoin serve;
  // Where a thread that joined one goes back to once it is stopped: past
  // the rest of the file, which was the first thread's to run. The frame
  // address is where the unwind back to it stops.
  jmp_buf serve_back;
  uintptr_t serve_frame;

  TsWorkerEntry entry;
  // What lets go of the bindings `entry` made, run once the loop has drained.
  // See `Builder::build_worker_end`: a worker's module globals are per thread
  // and the thread ends while the process runs, so nothing else would.
  TsWorkerEntry end;
  pthread_t thread;
  double id;
  // What `new Worker(f, { name })` called it. Node answers this at both ends:
  // `w.threadName` in the thread that started it and `threadName` inside. It
  // is the parent's string shared rather than copied, for the reason a message
  // that is one is: a string here is immutable.
  TsString *name;
  // What `new Worker(f, { workerData })` sent, held as the message it would
  // have been: a number, a boolean, a shared string, or the copy the thread
  // that started the worker made, with the pair that lets go of it. Written
  // before the thread exists and the thread's own from then on: it becomes
  // the cell `workerData` reads as where the worker first asks, and is let
  // go there where it never does.
  int32_t has_data;
  int32_t data_kind;
  double data_value;
  void *data;
  const TsElemOps *data_ops;
  // The file a worker chosen by a value was started on, where the compiler
  // compiled no such file: the thread then fails as node's does for a file
  // that is not there, and `entry` is null.
  TsString *missing;
  // The `environmentData` this worker was started with, built by the thread
  // that started it and adopted by the thread that runs.
  TsEnvEntry *env;

  // What both threads touch, under one lock. It is taken once per message
  // until the worker is online and never again, plus once at each end of its
  // life.
  pthread_mutex_t lock;
  // The worker's own completions, once it has a loop to have them.
  TsQueue *child;
  // Posted before it did. `new Worker(...)` returns without waiting for the
  // thread to reach its first statement, exactly as node's does, so a
  // `postMessage` on the next line has nowhere to go yet.
  TsMessage *pending, *pending_tail;
  // Read by the worker at every turn of its loop and written by `terminate`.
  // Relaxed is all it needs: the flag is the whole message, nothing is
  // published alongside it, and a turn that misses it observes it at the next
  // one. That is the same decision `TsTask`'s cancelled flag was made under.
  int32_t stop;

  // Each end's listener list and each end's `close` list, by side. Arrays
  // rather than a pair of names because everything a message does is
  // symmetric between the two, and a delivery that had to ask which thread it
  // was on is a delivery that can get it wrong.
  TsListener *on_message[2];
  TsListener *on_messageerror[2];
  TsListener *on_close[2];
  // Whether each end is closing. A closing end sends nothing, which is node's
  // answer: `postMessage` after `close` is a silent no-op there and is one
  // here. It still hears what reaches it before its close phase, `told`
  // below being when it stops.
  //
  // Written by whichever thread closes and read by both, so every access goes
  // through the atomic builtins. Relaxed is all it needs: the flag is the
  // whole message, nothing is published alongside it, and a send that misses
  // one turn is dropped at the delivery instead. That is the same decision
  // `stop` below was made under, and it is a plain `int32_t` for the same
  // reason: clang refuses `__atomic_*` on an `_Atomic`-qualified type.
  int32_t closed[2];
  // Whether each end's close phase has run, which is when it stops hearing:
  // node disentangles a port in its close callback, so a message the far end
  // sends in the same turn as the `close` still arrives. Touched only on that
  // end's own thread.
  int32_t told[2];
  // The messages each end has been sent and has not yet handed over.
  //
  // A message is on two lists at once: the receiving loop's completion queue,
  // which is what makes it a callback, and this one, which is what lets
  // `receiveMessageOnPort` take it before the loop turns. Both consumers run
  // on the receiving thread, so what this list is against is the *sender*, and
  // `w->lock` is what it is under.
  TsMessage *inbox[2], *inbox_tail[2];

  // The parent's side, touched only on the parent's thread.
  TsQueue *parent;
  TsListener *on_exit;
  TsListener *on_error;
  TsListener *on_online;
  TsPromise **terminating;
  int32_t nterminating, terminating_cap;
  int32_t exited;
  double exit_code;
  // Whether each end is a reason for its own loop to stay up, by side.
  //
  // The two are taken for different reasons and given back at different
  // moments, which is what makes them one array rather than one flag. The host
  // end's is taken by `new Worker` and held until the thread exits, because
  // node keeps a parent alive until its workers do. The guest end's follows
  // its listener list, because a worker whose whole body is
  // `parentPort.on("message", ...)` would otherwise run out of work at the end
  // of its first turn.
  int32_t holds[2];
  // Whether the program asked for the port not to hold this loop up, by side.
  // It is an override rather than a hold given back, because a port's hold
  // follows its listener list and a listener added later would take it again.
  int32_t port_unrefed[2];
  // Whether something else decides how long this conversation keeps a loop
  // up, so neither end's listener takes a hold and neither `ref` nor `start`
  // gives one back: a worklet node's port lives exactly as long as the
  // context that made it keeps the program up, which that context holds.
  int32_t owned;
  // Whether each end hands a message to its listeners as it arrives, by side.
  // A `MessagePort` starts when it gains a `message` listener or is asked to
  // `start()`, and stops again when it loses the last one; until then what
  // reaches it waits in `held`, in order, which is node's port and the
  // standard's port message queue. A worker's own handle is started from the
  // first: node re-emits its port's messages from a listener of its own, so
  // one with no listener of the program's is dropped there. Each touched only
  // on its end's thread.
  int32_t started[2];
  TsMessage *held[2], *held_tail[2];
  // How many `MessagePort` values name each end, which is how an end nobody
  // can start lets go of what it holds. Each touched only on its end's thread.
  int32_t ports[2];

  // What the worker threw that nothing caught, made on its thread and handed
  // to the parent's. An `Error` copied into the parent's layout, or the text
  // node prints for any other value. Written by the worker before its last
  // message, which is the happens-before the parent reads it after.
  void *failure;
  int32_t failure_is_error;
  // Whether the worker's loop has gone, after which `child` is null and a
  // message for that end is let go by whoever sent it. Under `lock`.
  int32_t child_gone;

};

// Which listener list, which queue and which hold belong to an end.
//
// The three used to be a pair of names each and a delivery had to know which
// thread it was on to pick. `child` is null until the worker's thread has a
// loop, which `post_to` is what handles.
static TsListener **listeners_at(TsWorker *w, int32_t side) {
  return &w->on_message[side];
}

static TsQueue *queue_at(TsWorker *w, int32_t side) {
  return side == TS_END_HOST ? w->parent : w->child;
}

// One end of a conversation, as a value a program holds.
//
// `TsWorker` is the conversation: both queues, both listener lists, and for a
// worker the thread under it. What it cannot hold is *which end* a value
// stands for, and that is the whole of this: `postMessage` on one end delivers
// to the other, and both ends of a `MessageChannel` are `MessagePort`s, so the
// side cannot be told from the object.
//
// The count is this thread's own. A port never crosses a port, so unlike the
// worker underneath it only one thread ever holds one.
typedef struct TsPort {
  int32_t rc;
  int32_t kind;
  TsWorker *w;
  int32_t side;
} TsPort;

// Whether an end keeps its own loop up.
//
// A port's hold follows its listener list rather than its birth, which is what
// stops a worker whose whole body is `parentPort.on("message", ...)` running
// out of work before the first message arrives. `unref` is therefore an
// *override* rather than a hold given back: without the flag a listener
// registered after it would take the hold again, which is neither what the
// program wrote nor what node does.
static void port_hold(TsWorker *w, int32_t side, int take, int give_back) {
  TsQueue *q = queue_at(w, side);
  if (take && q && !w->holds[side] && !w->port_unrefed[side] && !w->owned &&
      !__atomic_load_n(&w->closed[side], __ATOMIC_RELAXED)) {
    tsi_pool_hold(q, 1);
    w->holds[side] = 1;
  } else if (give_back && w->holds[side] && q) {
    tsi_pool_hold(q, -1);
    w->holds[side] = 0;
  }
}

// The worker this thread is, and its id. Null and zero on the main thread,
// which is what makes `isMainThread` a question about the thread rather than
// about the program.
static _Thread_local TsWorker *self;
static _Thread_local double this_thread_id;

static int64_t next_thread_id = 1;

// The persistent check is an atomic load and not a plain one, which
// `--tsan` is what found. Every *write* to this count is already atomic, both
// threads holding a reference, so a plain read beside them is a data race by
// the memory model even though the answer here is always the same: a
// `TsWorker` is allocated with a count of one and nothing ever makes it
// persistent. Relaxed is all it needs, the question being about one word and
// nothing being published alongside it.
static void worker_dup(TsWorker *w) {
  if (!w || __atomic_load_n(&w->rc, __ATOMIC_RELAXED) == TS_RC_PERSISTENT) return;
  __atomic_fetch_add(&w->rc, 1, __ATOMIC_RELAXED);
}

static void worker_free(TsWorker *w) {
  if (w->env) env_free(w->env);
  if (w->data) {
    if (w->data_ops && w->data_ops->drop) w->data_ops->drop(w->data);
    else ts_str_drop(w->data);
  }
  if (w->missing) ts_str_drop(w->missing);
  if (w->name) ts_str_drop(w->name);
  tsi_listeners_free(&w->on_message[TS_END_HOST]);
  tsi_listeners_free(&w->on_messageerror[TS_END_HOST]);
  tsi_listeners_free(&w->on_exit);
  tsi_listeners_free(&w->on_error);
  tsi_listeners_free(&w->on_online);
  tsi_listeners_free(&w->on_message[TS_END_GUEST]);
  tsi_listeners_free(&w->on_messageerror[TS_END_GUEST]);
  if (w->failure) {
    if (w->failure_is_error) tsi_error_ops->drop(w->failure);
    else ts_str_drop(w->failure);
  }
  free(w->terminating);
  pthread_mutex_destroy(&w->lock);
  ts_free(w, (int64_t)sizeof(TsWorker));
}

static void worker_release(TsWorker *w) {
  if (!w || __atomic_load_n(&w->rc, __ATOMIC_RELAXED) == TS_RC_PERSISTENT) return;
  // Acquire-release, unlike the relaxed increment: whoever runs the free has
  // to see every write the other thread made through this object before it let
  // go of it.
  if (__atomic_fetch_sub(&w->rc, 1, __ATOMIC_ACQ_REL) != 1) return;
  worker_free(w);
}

void ts_worker_dup(void *p) { worker_dup(p); }
void ts_worker_drop(void *p) { worker_release(p); }

TS_ELEM_OPS(ts_elem_worker, void, ts_worker_dup, ts_worker_drop);

// A port's own count, which is thread-local where the worker's is atomic: a
// port never crosses a port, so one is only ever held by the thread that made
// it.
void ts_port_dup(void *p) {
  TsPort *port = p;
  if (port) tsi_rc_dup(&port->rc);
}

static void held_free(TsWorker *w, int32_t side);

void ts_port_drop(void *p) {
  TsPort *port = p;
  if (!port || !tsi_rc_release(&port->rc)) return;
  TsWorker *w = port->w;
  // Nothing can start this end any more, and what it holds holds the
  // conversation, so it goes with the last port.
  if (--w->ports[port->side] == 0) held_free(w, port->side);
  worker_release(w);
  ts_free(port, (int64_t)sizeof(TsPort));
}

TS_ELEM_OPS(ts_elem_port, void, ts_port_dup, ts_port_drop);

// The port a thread answers `parentPort` with, made once and handed out with a
// reference each time. Without the cache every mention of `parentPort` in a
// worker's body would allocate one.
static _Thread_local TsPort *self_port;

static TsPort *port_new(TsWorker *w, int32_t side) {
  TsPort *port = ts_alloc((int64_t)sizeof(TsPort));
  port->rc = 1;
  port->kind = TS_OBJ_PORT;
  port->w = w;
  port->side = side;
  w->ports[side]++;
  worker_dup(w);
  return port;
}

static void free_message(TsMessage *m) {
  TsWorker *w = m->w;
  // A message nobody delivered still owns the reference its value took. The
  // delivery clears this first, so what reaches here holding one is a message
  // that never ran.
  if (m->val) {
    if (m->ops && m->ops->drop) m->ops->drop(m->val);
    else ts_str_drop(m->val);
  }
  tsi_bump_free(m, sizeof(TsMessage));
  worker_release(w);
}

// What a listener registered the standard's way is handed instead of the
// value: a `MessageEvent` holding it, built only where one is listening.
typedef struct {
  TsListener **head;
  int32_t kind;
  double v;
  void *val;
  const TsElemOps *ops;
} PortDelivery;

// What a message is to the program: the `unknown` cell its value and type
// make, which is node's `any` and what every listener reads at its own
// annotation. It takes the reference the message held.
static void *message_cell(int32_t kind, double v, void *val, const TsElemOps *ops) {
  switch (kind) {
    case TS_MSG_BOOL: return tsi_unknown(v != 0 ? tsi_unknown_true : tsi_unknown_false, TSI_UNK_BOOL);
    case TS_MSG_STR: return val ? tsi_unknown(val, TSI_UNK_STR) : NULL;
    case TS_MSG_OBJ: return ts_exc_unknown_of(val, ops);
    default: return tsi_unknown_num(v);
  }
}

static void *port_event_of(void *ctx) {
  PortDelivery *d = ctx;
  return tsi_port_event(d->val);
}

static void delivered(void *p) {
  PortDelivery *d = p;
  if (d->val) tsi_unknown_ops->drop(d->val);
}

static void emit_port(void *p) {
  PortDelivery *d = p;
  tsi_emit1_at(d->head, d->val, port_event_of, ts_event_drop, tsi_event_phase, d);
}

// The one value a delivery has to hand over and then let go of: the cell the
// message makes. Every emitter here passes a pointer argument borrowed, so the
// reference is the delivery's to give back, as a cleanup because a listener
// may throw.
static void emit_message(TsListener **head, int32_t kind, double v, void *val,
                         const TsElemOps *ops) {
  PortDelivery d = {.head = head, .kind = kind, .v = v, .val = message_cell(kind, v, val, ops), .ops = tsi_unknown_ops};
  tsi_protected(emit_port, delivered, &d);
}

// Off the inbox, under the lock. The loop's delivery and
// `receiveMessageOnPort` are both consumers of one list and both run on the
// receiving thread; what the lock is against is the sender appending to it.
// Whether a message goes on the inbox as well as on the receiving loop's
// queue.
//
// Written once before the program's first statement, by the emitter, and read
// from every thread after that, so a plain read is not a race. What it saves
// is 90 instructions each way on the message path of every program that never
// calls `receiveMessageOnPort`, which is nearly all of them.
static int32_t inbox_wanted;

void ts_port_want_inbox(void) { inbox_wanted = 1; }

static void inbox_unlink(TsWorker *w, TsMessage *m) {
  int32_t to = m->to;
  if (m->iprev) m->iprev->inext = m->inext;
  else if (w->inbox[to] == m) w->inbox[to] = m->inext;
  if (m->inext) m->inext->iprev = m->iprev;
  else if (w->inbox_tail[to] == m) w->inbox_tail[to] = m->iprev;
  m->inext = NULL;
  m->iprev = NULL;
}

static void worker_exited(TsWorker *w, double code);
static void worker_failed(TsWorker *w);
static void post_to(TsWorker *w, int32_t to, TsMessage *m);

typedef struct {
  TsWorker *w;
  void *failure;
} Failed;

static void emit_failure(void *p) {
  Failed *f = p;
  tsi_emit1(&f->w->on_error, f->failure);
}

static void drop_failure(void *p) { tsi_error_ops->drop(((Failed *)p)->failure); }


static void port_closing(TsWorker *w, int32_t side, int32_t tell_other);

// Whether an end is a worker's own handle rather than a port. A port holds
// its loop up while it has a `message` listener and lets go when it closes; a
// handle holds its loop until the thread has gone, whatever its port does,
// which is what keeps a parent there to hear `exit`. A channel has no thread
// and so no id.
static int32_t is_handle(TsWorker *w, int32_t side) {
  return side == TS_END_HOST && w->id != 0;
}

// One end told, on that end's own thread and in its loop's close phase.
static void end_closed(TsWorker *w, int32_t side) {
  __atomic_store_n(&w->closed[side], 1, __ATOMIC_RELAXED);
  w->told[side] = 1;
  held_free(w, side);
  if (w->holds[side] && !is_handle(w, side)) {
    TsQueue *q = queue_at(w, side);
    if (q) tsi_pool_hold(q, -1);
    w->holds[side] = 0;
  }
  tsi_emit0(&w->on_close[side]);
  tsi_listeners_free(&w->on_close[side]);
  tsi_listeners_free(listeners_at(w, side));
}

// On the receiving thread, from the queue. One function for both directions:
// the two differed only in which listener list they read, and a delivery that
// has to ask which thread it is on is a delivery that can get it wrong.
//
// A reference of the delivery's own, taken before the message gives its back.
// A listener list holds closures, and a closure that captured the worker it is
// registered on holds a reference to it. So letting go of the message can be
// the release that frees the worker, and everything below reads one. It cost
// an afternoon: without it `worker_exited` freed `on_message`, that release
// freed the worker, and `tsi_listeners_free(&w->on_exit)` on the next line
// walked a poisoned header. Only `--rc-check` saw it, because an ordinary
// build reads the freed bytes and finds a plausible null.
typedef struct {
  TsWorker *w;
  double v;
  void *val;
  const TsElemOps *ops;
  int32_t kind;
  int32_t to;
} Delivery;

static void deliver_to(void *p) {
  Delivery *d = p;
  TsWorker *w = d->w;
  int32_t to = d->to;
  switch (d->kind) {
    case TS_MSG_EXIT: worker_exited(w, d->v); break;
    case TS_MSG_ERROR: worker_failed(w); break;
    // No value, so an empty emit: node's `online` listener takes none either.
    case TS_MSG_ONLINE: tsi_emit0(&w->on_online); break;
    case TS_MSG_STDIO: {
      StdioChunk *c = d->val;
      tsi_stdio_forwarded(c->fd, c->bytes, c->n);
      free(c);
      break;
    }
    // The far end has closed, so this one closes as well, in a close phase
    // of its own, which is the turn node gives it.
    case TS_MSG_CLOSE:
      if (!__atomic_exchange_n(&w->closed[to], 1, __ATOMIC_RELAXED)) port_closing(w, to, 0);
      break;
    default:
      if (!w->told[to]) {
        int had = *listeners_at(w, to) != NULL;
        emit_message(listeners_at(w, to), d->kind, d->v, d->val, d->ops);
        // A `once` listener goes as it is handed its message, and a port
        // that lost its last listener that way stops holding its loop up as
        // one that lost it to `off` does: a worker whose whole body is
        // `parentPort.once("message", ...)` exits after the one.
        if (!is_handle(w, to) && had && !*listeners_at(w, to)) {
          port_hold(w, to, 0, 1);
          w->started[to] = 0;
        }
      } else if (d->ops && d->ops->drop) d->ops->drop(d->val);
      else if (d->val) ts_str_drop(d->val);
      break;
  }
}

// The delivery's own reference, let go of whether the listener returned or
// threw.
static void delivery_done(void *p) { worker_release(((Delivery *)p)->w); }

static bool carries_value(int32_t kind) {
  return kind == TS_MSG_VALUE || kind == TS_MSG_STR || kind == TS_MSG_OBJ || kind == TS_MSG_BOOL;
}

// A message for an end that has not started, kept whole: it stays on the
// inbox, so `receiveMessageOnPort` can still take it, and goes back on the
// loop when the end starts.
static bool held_push(TsWorker *w, TsMessage *m) {
  int32_t to = m->to;
  if (w->started[to] || w->told[to] || !carries_value(m->kind)) return false;
  if (inbox_wanted) {
    pthread_mutex_lock(&w->lock);
    int32_t taken = m->taken;
    pthread_mutex_unlock(&w->lock);
    if (taken) return false;
  }
  m->qnext = NULL;
  if (w->held_tail[to]) w->held_tail[to]->qnext = m;
  else w->held[to] = m;
  w->held_tail[to] = m;
  return true;
}

// An end starting, on its own thread: what it held goes back on its loop, in
// the order it arrived, to be delivered in turns of its own as node's are.
static void port_started(TsWorker *w, int32_t side) {
  if (w->started[side]) return;
  w->started[side] = 1;
  TsMessage *m = w->held[side];
  w->held[side] = w->held_tail[side] = NULL;
  TsQueue *q = queue_at(w, side);
  while (m) {
    TsMessage *next = m->qnext;
    m->qnext = NULL;
    if (q) tsi_pool_post(q, &m->work);
    else free_message(m);
    m = next;
  }
}

static void held_free(TsWorker *w, int32_t side) {
  TsMessage *m = w->held[side];
  w->held[side] = w->held_tail[side] = NULL;
  while (m) {
    TsMessage *next = m->qnext;
    if (inbox_wanted) {
      pthread_mutex_lock(&w->lock);
      inbox_unlink(w, m);
      pthread_mutex_unlock(&w->lock);
    }
    free_message(m);
    m = next;
  }
}

static void deliver(TsWork *work) {
  TsMessage *m = (TsMessage *)work;
  TsWorker *w = m->w;
  if (held_push(w, m)) return;
  int32_t taken = 0;
  if (inbox_wanted) {
    pthread_mutex_lock(&w->lock);
    taken = m->taken;
    inbox_unlink(w, m);
    pthread_mutex_unlock(&w->lock);
  }
  double v = m->value;
  void *val = m->val;
  const TsElemOps *ops = m->ops;
  int32_t kind = m->kind;
  int32_t to = m->to;
  m->val = NULL;
  worker_dup(w);
  free_message(m);
  // `receiveMessageOnPort` got there first, and took the value with it. The
  // message is still the loop's to free, which is why the two consumers agree
  // through a flag rather than by one of them removing the work.
  if (taken) {
    worker_release(w);
    return;
  }
  Delivery d = {.w = w, .v = v, .val = val, .ops = ops, .kind = kind, .to = to};
  tsi_protected(deliver_to, delivery_done, &d);
}

// The parent's half of a worker's uncaught exception, just ahead of `exit`.
//
// Node emits `error` with what was thrown, and with no listener the parent
// fails the way an uncaught exception of its own would. A value that is not an
// `Error` is handed over as it is there, and a listener here takes an `Error`,
// so with a listener that one stops the program rather than arrive as
// something it is not.
static void worker_failed(TsWorker *w) {
  void *failure = w->failure;
  int32_t is_error = w->failure_is_error;
  w->failure = NULL;
  if (!failure) return;
  if (!is_error) {
    TsString *text = failure;
    if (w->on_error) {
      fputs("a worker threw ", stderr);
      fwrite(ts_str_flatten(text), 1, (size_t)text->len, stderr);
      fputs(", which is not an Error, and its `error` listener is handed an Error\n", stderr);
    } else {
      fwrite(ts_str_flatten(text), 1, (size_t)text->len, stderr);
      fputc('\n', stderr);
    }
    ts_str_drop(text);
    exit(1);
  }
  if (!w->on_error) {
    tsi_uncaught(failure, tsi_error_ops, 0);
    return;
  }
  Failed f = {w, failure};
  tsi_protected(emit_failure, drop_failure, &f);
}

static void worker_exited(TsWorker *w, double code) {
  w->exited = 1;
  w->exit_code = code;
  if (w->holds[TS_END_HOST]) {
    tsi_pool_hold(w->parent, -1);
    w->holds[TS_END_HOST] = 0;
  }
  for (int32_t i = 0; i < w->nterminating; i++) {
    tsi_promise_settle_num(w->terminating[i], code);
    ts_promise_drop(w->terminating[i]);
  }
  w->nterminating = 0;
  tsi_emit_num(&w->on_exit, code);
  // The listeners go here rather than at the last release, because one that
  // captured the worker it is registered on is a cycle no count can break.
  tsi_listeners_free(&w->on_message[TS_END_HOST]);
  tsi_listeners_free(&w->on_exit);
  tsi_listeners_free(&w->on_error);
  tsi_listeners_free(&w->on_online);
}

static TsMessage *message_new(TsWorker *w, double v, int32_t to) {
  TsMessage *m = tsi_bump_k(sizeof(TsMessage), TS_K_MISC);
  memset(m, 0, sizeof *m);
  m->work.done = deliver;
  worker_dup(w);
  m->w = w;
  m->value = v;
  m->to = to;
  return m;
}

static void chunk_keep(void *p) { (void)p; }
static void chunk_free(void *p) { free(p); }
static const TsElemOps stdio_chunk_ops = {chunk_keep, chunk_free, TSI_ANY_NONE, TS_CHILD_NONE, 0, -1};

// A worker's write to a standard stream, copied and sent to the parent.
static int forward_stdio(int fd, const char *p, size_t n) {
  TsWorker *w = self;
  if (!w) return 0;
  StdioChunk *c = malloc(sizeof *c + n);
  if (!c) return 0;
  c->fd = fd;
  c->n = n;
  memcpy(c->bytes, p, n);
  TsMessage *m = message_new(w, 0, TS_END_HOST);
  m->kind = TS_MSG_STDIO;
  m->val = c;
  m->ops = &stdio_chunk_ops;
  post_to(w, TS_END_HOST, m);
  return 1;
}

// What a profile shows, set by the thread on itself.
//
// From inside rather than from `pthread_create`, for the reason
// `parallel.c`'s `name_self` is: the two platforms spell the outside version
// differently and glibc's is behind `_GNU_SOURCE`, which this runtime is
// deliberately compiled without. `pthread_setname_np` takes fifteen characters
// and a terminator and fails silently on a longer one, so this truncates.
static void name_thread(TsString *name) {
  if (!name) return;
  const char *c = tsi_cstr(name);
  if (!c || !*c) return;
  char buf[16];
  snprintf(buf, sizeof buf, "%s", c);
#if defined(__APPLE__)
  pthread_setname_np(buf);
#elif defined(__linux__)
  prctl(PR_SET_NAME, buf, 0, 0, 0);
#endif
}

// A worker's rule for an exception nothing caught: the parent is told, and
// this thread runs nothing more. The copy is made here, on the thread that
// owns what was thrown, into the program's `Error` layout under the same
// name, which is a builtin subclass where the name is one and an `Error`
// carrying the name where it is the program's own, as node's copy is. Its
// strings are shared first, the parent holding them from then on.
static void worker_uncaught(void *exc, const TsElemOps *ops, int32_t rejection) {
  (void)rejection;
  TsWorker *w = self;
  if (w && !w->failure) {
    void *err = tsi_error_of(exc, ops);
    if (err) {
      TsString *msg = tsi_error_message_of(err);
      TsString *name = tsi_error_name_of(err);
      TsString *empty = NULL;
      if (!msg) msg = empty = ts_str_new_lit("");
      TsString *base = NULL;
      if (!name) name = base = ts_str_new_lit("Error");
      ts_share_str(msg);
      ts_share_str(name);
      const char *type = tsi_cstr(name);
      w->failure = tsi_error_strings(type ? type : "Error", name, msg);
      w->failure_is_error = w->failure != NULL;
      if (empty) ts_str_drop(empty);
      if (base) ts_str_drop(base);
    }
    if (!w->failure) {
      TsString *text = tsi_thrown_text(exc, ops);
      if (text) ts_share_str(text);
      w->failure = text;
      w->failure_is_error = 0;
    }
  }
  if (exc && ops && ops->drop) ops->drop(exc);
  if (w) __atomic_store_n(&w->stop, 1, __ATOMIC_RELAXED);
}

// What `workerData` reads as on this thread: the cell a message of that value
// would have been delivered as, made once so every read is the same object.
static _Thread_local void *worker_data;

static void run_entry(void *arg) {
  TsWorker *w = arg;
  if (w->entry) {
    w->entry();
    return;
  }
  // Node's own message, for a file that is not there. Its error also carries
  // `code` and `requireStack`, which an `Error` here has no property for.
  char text[4352];
  snprintf(text, sizeof text, "Cannot find module '%s'", tsi_cstr(w->missing));
  tsi_throw_named("Error", text);
}

// The thread. Everything above the loop is startup and everything below it is
// the one message the parent is owed.
static void *worker_thread(void *arg) {
  TsWorker *w = arg;
  // A finished worker's arena rather than a fresh two-megabyte chunk, where
  // one is going spare. A chunk can never go back to the OS, so reuse is the
  // only thing that bounds what a worker costs.
  tsi_arena_adopt();
  tsi_loop_claim();
  self = w;
  this_thread_id = w->id;
  tsi_uncaught_hook = worker_uncaught;
  tsi_stdio_forward = forward_stdio;
  // Adopted rather than shared: node's `environmentData` is a snapshot taken
  // at spawn, so what this thread does to it is its own from here.
  env_data = w->env;
  w->env = NULL;
  name_thread(w->name);

  // The poller opened and the queue armed, both before the parent is told
  // where to post: a message reaching a queue whose wake does not exist yet
  // would sit there until something else woke the loop.
  TsQueue *q = tsi_loop_queue();
  pthread_mutex_lock(&w->lock);
  w->child = q;
  TsMessage *queued = w->pending;
  w->pending = NULL;
  w->pending_tail = NULL;
  // Handed over under the lock, and that is the ordering rather than a detail.
  // Publishing `child` is what makes the parent post straight to the queue, so
  // a post between the publish and this loop would land in front of a message
  // that had been waiting since before the thread existed. A port is FIFO, and
  // this showed as `2,1,3` about once in sixty runs of
  // `tests/modules/threadlocal/main.ts`.
  if (q) {
    for (TsMessage *m = queued; m;) {
      TsMessage *next = m->qnext;
      m->qnext = NULL;
      tsi_pool_post(q, &m->work);
      m = next;
    }
    queued = NULL;
  }
  pthread_mutex_unlock(&w->lock);
  // A loop that would not open, so there is nobody to deliver to. Freed
  // outside the lock: the last release of a message is the last release of the
  // worker, and that would free the mutex being held.
  for (TsMessage *m = queued; m;) {
    TsMessage *next = m->qnext;
    free_message(m);
    m = next;
  }

  if (q && !__atomic_load_n(&w->stop, __ATOMIC_RELAXED)) {
    // Before the body and after the queued messages are on this loop, which
    // is the order node has: `online` says the thread is running its own code,
    // and anything the parent sent before that is already waiting for it.
    TsMessage *hello = message_new(w, 0, TS_END_HOST);
    hello->kind = TS_MSG_ONLINE;
    post_to(w, TS_END_HOST, hello);
    int served = 0;
    if (w->serve.wanted) {
      tsi_serve_join = &w->serve;
      w->serve_frame = (uintptr_t)__builtin_frame_address(0);
      served = setjmp(w->serve_back);
    }
    if (!served) {
      if (tsi_guarded(run_entry, w)) tsi_uncaught_caught();
      tsi_serve_join = NULL;
      tsi_loop_turn_ended();
      while (!__atomic_load_n(&w->stop, __ATOMIC_RELAXED) && tsi_loop_alive()) tsi_loop_turn();
    }
    tsi_serve_join = NULL;
    // After the loop and not at the end of the body: the body registers
    // listeners and returns, and the loop is what runs them.
    if (w->end) w->end();
  }
  // `workerData`, as the cell the worker read or as what it never asked for.
  if (worker_data) {
    void *cell = worker_data;
    worker_data = NULL;
    tsi_unknown_ops->drop(cell);
  }
  if (w->data) {
    void *data = w->data;
    w->data = NULL;
    if (w->data_ops && w->data_ops->drop) w->data_ops->drop(data);
    else ts_str_drop(data);
  }
  tsi_function_properties_finish();
  // What this thread buffered as a possible cycle is its own to collect: the
  // buffer is thread-local, and only the main thread's is collected at exit,
  // so a value released here to a count above zero and later to zero would
  // otherwise wait in a buffer nothing reads again.
  tsi_cycle_finish();
  // Before the loop retires: a pooled connection is closed through it.
  tsi_thread_finish();

  // Node's code is 1 for a worker its parent terminated or that threw, and 0
  // for one whose own loop ran out of work.
  double code = __atomic_load_n(&w->stop, __ATOMIC_RELAXED) ? 1 : 0;
  tsi_uncaught_hook = NULL;
  env_free(env_data);
  env_data = NULL;
  if (w->holds[TS_END_GUEST] && q) {
    tsi_pool_hold(q, -1);
    w->holds[TS_END_GUEST] = 0;
  }
  tsi_listeners_free(&w->on_message[TS_END_GUEST]);
  // Nothing may reach this loop once it has gone. The parent reaches it
  // through `child`, under the lock, so clearing it there is where its posts
  // stop, and the retire then waits out the pool.
  pthread_mutex_lock(&w->lock);
  w->child = NULL;
  w->child_gone = 1;
  pthread_mutex_unlock(&w->lock);
  if (q) tsi_loop_retire();

  if (w->failure) {
    TsMessage *failed = message_new(w, 0, TS_END_HOST);
    failed->kind = TS_MSG_ERROR;
    post_to(w, TS_END_HOST, failed);
  }
  TsMessage *m = message_new(w, code, TS_END_HOST);
  m->kind = TS_MSG_EXIT;
  self = NULL;
  tsi_stdio_forward = NULL;
  // The port this thread answered `parentPort` with, which holds a reference
  // to the worker. Let go of it here rather than at the last release, for the
  // reason the listener lists go in `worker_exited`: it is a cycle no count
  // can break.
  if (self_port) {
    TsPort *sp = self_port;
    self_port = NULL;
    ts_port_drop(sp);
  }
  // This thread's own reference, before the message goes: from the post on,
  // the parent may run the delivery and drop the last one, and `w` is then
  // gone. The message holds one of its own, so this cannot be the last.
  worker_release(w);
  // Finish this thread's collection before publishing exit or retiring its arena.
  tsi_cycle_finish();
  post_to(w, TS_END_HOST, m);
  tsi_arena_retire();
  return NULL;
}

// `new Worker(...)` is three steps, because the middle one is a `postMessage`
// in everything but where the value lands: the worker with no thread under it
// yet, then `workerData` copied by the helper its type picks, then the thread.
// A copy can throw `DataCloneError`, and the worker is then one the caller
// holds and lets go of, never having run.
void *ts_worker_new(TsWorkerEntry entry, TsWorkerEntry end, TsString *name) {
  TsWorker *w = ts_alloc((int64_t)sizeof(TsWorker));
  memset(w, 0, sizeof *w);
  w->rc = 1;
  w->kind = TS_OBJ_WORKER;
  w->entry = entry;
  w->end = end;
  w->started[TS_END_HOST] = 1;
  w->env = env_snapshot();
  w->name = name;
  if (name) {
    ts_share_str(name);
    ts_str_dup(name);
  }
  w->id = (double)__atomic_fetch_add(&next_thread_id, 1, __ATOMIC_RELAXED);
  pthread_mutex_init(&w->lock, NULL);
  return w;
}

void ts_worker_run(void *p);

// The unwind that leaves a joined thread's file: each frame's cleanups run as
// an exception's would, its catches do not, and at the frame that set the
// jump it goes back there.
static _Unwind_Reason_Code serve_stop(int version, _Unwind_Action actions, _Unwind_Exception_Class cls,
                                      struct _Unwind_Exception *exc, struct _Unwind_Context *ctx, void *arg) {
  (void)version;
  (void)cls;
  (void)exc;
  TsWorker *w = arg;
  if ((actions & _UA_END_OF_STACK) || _Unwind_GetCFA(ctx) > w->serve_frame) longjmp(w->serve_back, 1);
  return _URC_NO_REASON;
}

static _Thread_local struct _Unwind_Exception serve_leave;

// A thread that joined `serve({ workers })` answers requests from here until
// it is stopped, and then leaves the file it was running rather than going on
// past the `serve` call, which is the first thread's code. It leaves by
// unwinding rather than jumping, so what the frames in between held is let go
// of: the call's own arguments and whatever the file's top level made first.
void tsi_serve_forever(void) {
  TsWorker *w = self;
  tsi_loop_turn_ended();
  while (!__atomic_load_n(&w->stop, __ATOMIC_RELAXED) && tsi_loop_alive()) tsi_loop_turn();
  // No more connections handed over from here, and the hold the join took
  // on this loop given back.
  pthread_mutex_lock(&w->lock);
  w->serve.ready = 0;
  TsQueue *q = w->serve.queue;
  void *server = w->serve.server;
  void (*leave)(void *) = w->serve.leave;
  w->serve.queue = NULL;
  w->serve.server = NULL;
  w->serve.leave = NULL;
  pthread_mutex_unlock(&w->lock);
  if (q) tsi_pool_hold(q, -1);
  // The server this thread made at its `serve` call, which nothing past the
  // unwind names again.
  if (server && leave) leave(server);
  memset(&serve_leave, 0, sizeof serve_leave);
  serve_leave.exception_class = 0x54534c4c53455256ULL;
  _Unwind_ForcedUnwind(&serve_leave, serve_stop, w);
  longjmp(w->serve_back, 1);
}

// The `serve` call this thread reached: from here the first thread may hand
// it connections. The hold keeps the loop waiting for one.
void tsi_serve_joined(TsServeJoin *join, void *server, void *queue, void (*leave)(void *)) {
  TsWorker *w = self;
  tsi_pool_hold(queue, 1);
  pthread_mutex_lock(&w->lock);
  join->server = server;
  join->queue = queue;
  join->leave = leave;
  join->ready = 1;
  pthread_mutex_unlock(&w->lock);
}

// A connection the first thread accepted, handed to a thread that joined.
// Answers 0 where the thread has not joined yet or has stopped, and the
// first thread keeps the connection itself.
int32_t tsi_worker_hand(void *p, TsWork *work, void **server) {
  TsWorker *w = p;
  pthread_mutex_lock(&w->lock);
  if (!w->serve.ready || !w->serve.queue || w->child_gone) {
    pthread_mutex_unlock(&w->lock);
    return 0;
  }
  *server = w->serve.server;
  tsi_pool_post(w->serve.queue, work);
  pthread_mutex_unlock(&w->lock);
  return 1;
}

// A thread `serve({ workers })` starts, running `entry` with the socket it
// is to join. The caller holds the reference this answers.
void *tsi_worker_serving(TsWorkerEntry entry, TsWorkerEntry end, const TsServeJoin *join) {
  TsWorker *w = ts_worker_new(entry, end, NULL);
  w->serve = *join;
  ts_worker_run(w);
  return w;
}

// What the compiler wrote for each file a worker handed its file as a value
// may run: the absolute path the file was compiled from, its top level, and
// what lets go of the bindings that top level made.
typedef struct {
  const char *path;
  TsWorkerEntry entry;
  TsWorkerEntry end;
} WorkerFile;

static const WorkerFile *worker_files;
static int64_t nworker_files;

void ts_set_worker_files(const void *table, int64_t count) {
  worker_files = table;
  nworker_files = count;
}

// The same for a file named by a value: the path a `file:` URL or a string
// came to, looked up among the files compiled into this binary. One that is
// not among them starts a worker that fails as node's does for a file that is
// not there, which for a file that is on disk and was never compiled is where
// this parts from node.
void *ts_worker_new_at(TsString *path, TsString *name) {
  const char *p = tsi_cstr(path);
  for (int64_t i = 0; i < nworker_files; i++) {
    if (strcmp(worker_files[i].path, p) == 0) {
      return ts_worker_new(worker_files[i].entry, worker_files[i].end, name);
    }
  }
  TsWorker *w = ts_worker_new(NULL, NULL, name);
  ts_share_str(path);
  ts_str_dup(path);
  w->missing = path;
  return w;
}

TsString *ts_path_resolve1(TsString *a);

// A worker's file written as a string, by node's rule and with node's
// message: an absolute path, or one relative to the working directory that
// says so.
TsString *ts_worker_path(TsString *file) {
  const char *f = tsi_cstr(file);
  if (f[0] == '/' || strncmp(f, "./", 2) == 0 || strncmp(f, "../", 3) == 0) {
    return ts_path_resolve1(file);
  }
  char text[4352];
  snprintf(text, sizeof text,
           "The worker script or module filename must be an absolute path or a relative path "
           "starting with './' or '../'.%s Received \"%s\"",
           strncmp(f, "file://", 7) == 0 ? " Wrap file:// URLs with `new URL`." : "", f);
  tsi_throw_named("TypeError", text);
}

void ts_worker_data_num(void *p, double v) {
  TsWorker *w = p;
  w->has_data = 1;
  w->data_kind = TS_MSG_VALUE;
  w->data_value = v;
}

void ts_worker_data_bool(void *p, int32_t v) {
  TsWorker *w = p;
  w->has_data = 1;
  w->data_kind = TS_MSG_BOOL;
  w->data_value = v ? 1 : 0;
}

void ts_worker_data_str(void *p, void *sv) {
  TsWorker *w = p;
  w->has_data = 1;
  w->data_kind = TS_MSG_STR;
  if (sv) {
    ts_share_str(sv);
    ts_str_dup(sv);
  }
  w->data = sv;
}

void ts_worker_data_obj(void *p, void *v, const TsElemOps *ops, TsCloneFn f) {
  TsWorker *w = p;
  void *copy = ts_clone_value_with(v, f, NULL, ops);
  w->has_data = 1;
  w->data_kind = TS_MSG_OBJ;
  w->data_ops = ops;
  w->data = copy;
}

void ts_worker_run(void *p) {
  TsWorker *w = p;
  w->parent = tsi_loop_queue();
  if (!w->parent) {
    tsi_throw_named("Error", "could not open the event loop this worker reports back to");
  }
  tsi_pool_hold(w->parent, 1);
  w->holds[TS_END_HOST] = 1;

  // The thread's reference, taken before the thread exists rather than by it:
  // between `pthread_create` and its first instruction the parent may already
  // have dropped its own.
  worker_dup(w);
  if (tsi_program_thread(&w->thread, 0, worker_thread, w) != 0) {
    worker_release(w);
    tsi_pool_hold(w->parent, -1);
    w->holds[TS_END_HOST] = 0;
    tsi_throw_named("Error", "could not start a worker thread");
  }
  pthread_detach(w->thread);
}

// One end to the other, whichever way round.
//
// The message goes on two lists. The inbox, which is what
// `receiveMessageOnPort` takes from and is what the lock is for; and the
// receiving loop's completion queue, which is what makes it a callback. Where
// the receiving end has no loop yet, which is a worker between
// `pthread_create` and its first statement, it waits on the worker instead:
// that is what makes `new Worker(f); w.postMessage(1)` mean what it reads as.
static void post_to(TsWorker *w, int32_t to, TsMessage *m) {
  pthread_mutex_lock(&w->lock);
  if (to == TS_END_GUEST && w->child_gone) {
    pthread_mutex_unlock(&w->lock);
    free_message(m);
    return;
  }
  TsQueue *q = queue_at(w, to);
  if (inbox_wanted) {
    m->iprev = w->inbox_tail[to];
    if (w->inbox_tail[to]) w->inbox_tail[to]->inext = m;
    else w->inbox[to] = m;
    w->inbox_tail[to] = m;
  }
  if (!q) {
    if (w->pending_tail) w->pending_tail->qnext = m;
    else w->pending = m;
    w->pending_tail = m;
  }
  // A worker's queue is its thread's and goes with it, so a post to that end
  // is under the lock: the worker clears `child` under it before it lets its
  // loop go, and a post that read it finishes first. A post to the parent is
  // after the unlock, because from the post on the parent may deliver it and
  // let go of the last reference, and the lock would go with it.
  if (q && to == TS_END_GUEST) tsi_pool_post(q, &m->work);
  pthread_mutex_unlock(&w->lock);
  if (q && to == TS_END_HOST) tsi_pool_post(q, &m->work);
}

// The three ways a value crosses, and the two directions, which are one
// function each because the only thing that differs is which end is which.
//
// A string is *shared* before it is queued and the reference the message takes
// is atomic from then on; sharing is one way and belongs here, at the send,
// because the receiving thread cannot be the one to publish it. An object is
// *copied*, which is node's own semantics rather than a concession:
// `postMessage` structured-clones, so the sender keeps what it had. The copy
// is made here, on the sending thread, and the argument itself stays borrowed,
// which is the runtime's convention and is what lets the caller release it
// wherever its last use turns out to be.
//
// A send on a closed end is a silent no-op, which is what node does.
static int32_t sendable(TsWorker *w, int32_t from) {
  return !w->exited && !__atomic_load_n(&w->closed[from], __ATOMIC_RELAXED);
}

static void send_num(TsWorker *w, int32_t from, double v) {
  if (!sendable(w, from)) return;
  post_to(w, 1 - from, message_new(w, v, 1 - from));
}

static void send_bool(TsWorker *w, int32_t from, int32_t v) {
  if (!sendable(w, from)) return;
  TsMessage *m = message_new(w, v ? 1 : 0, 1 - from);
  m->kind = TS_MSG_BOOL;
  post_to(w, 1 - from, m);
}

static void send_str(TsWorker *w, int32_t from, void *sv) {
  if (!sendable(w, from)) return;
  ts_share_str(sv);
  ts_str_dup(sv);
  TsMessage *m = message_new(w, 0, 1 - from);
  m->kind = TS_MSG_STR;
  m->val = sv;
  post_to(w, 1 - from, m);
}

static void send_obj(TsWorker *w, int32_t from, void *v, const TsElemOps *ops, TsCloneFn f,
                     void *transfers) {
  if (!sendable(w, from)) return;
  // The copy before the message, since a copy can throw `DataCloneError`.
  void *copy = ts_clone_value_with(v, f, transfers, ops);
  TsMessage *m = message_new(w, 0, 1 - from);
  m->kind = TS_MSG_OBJ;
  m->ops = ops;
  m->val = copy;
  post_to(w, 1 - from, m);
}

void ts_worker_post(void *p, double v) { send_num(p, TS_END_HOST, v); }

void ts_worker_post_bool(void *p, int32_t v) { send_bool(p, TS_END_HOST, v); }

void ts_port_post_bool(void *p, int32_t v) {
  TsPort *port = p;
  send_bool(port->w, port->side, v);
}

void ts_worker_post_str(void *p, void *s) { send_str(p, TS_END_HOST, s); }

void ts_worker_post_obj(void *p, void *v, const TsElemOps *ops, TsCloneFn f, void *transfers) {
  send_obj(p, TS_END_HOST, v, ops, f, transfers);
}

void ts_port_post(void *p, double v) {
  TsPort *port = p;
  send_num(port->w, port->side, v);
}

void ts_port_post_str(void *p, void *s) {
  TsPort *port = p;
  send_str(port->w, port->side, s);
}

void ts_port_post_obj(void *p, void *v, const TsElemOps *ops, TsCloneFn f, void *transfers) {
  TsPort *port = p;
  send_obj(port->w, port->side, v, ops, f, transfers);
}

void ts_worker_on_message(void *p, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen(&((TsWorker *)p)->on_message[TS_END_HOST], cb, (int32_t)mode);
}

// `online`, which the worker posts just before its own body runs. A listener
// registered after that never fires, which is node's answer to the same
// question and the one `on_exit` already gives.
void ts_worker_on_online(void *p, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen(&((TsWorker *)p)->on_online, cb, (int32_t)mode);
}

// `error`, which fires just ahead of `exit` for a worker that threw.
void ts_worker_on_error(void *p, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen(&((TsWorker *)p)->on_error, cb, (int32_t)mode);
}

void ts_worker_on_exit(void *p, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  TsWorker *w = p;
  tsi_listen(&w->on_exit, cb, (int32_t)mode);
  // A worker that has already gone never emits again, and a program that
  // registers after the fact would wait for ever. Node has the same shape and
  // answers it the same way, by the listener not firing.
}

// One end of the conversation, whichever it is.
//
// A `MessagePort` is a `TsPort`: the conversation and which end this is.
// Node has two objects because it has two heaps, and the two ends of a
// `MessageChannel` are both `MessagePort`s besides, so the side cannot be the
// object it names.
static void port_listen(TsPort *port, void *cb, int32_t mode, int32_t shape) {
  TsWorker *w = port->w;
  int32_t side = port->side;
  int had = *listeners_at(w, side) != NULL;
  tsi_listen_as(listeners_at(w, side), cb, mode, shape);
  int has = *listeners_at(w, side) != NULL;
  // A port with a listener is a reason for its loop to stay up, which is what
  // node's ref'd `MessagePort` is. Without it a worker whose whole body is
  // `parentPort.on("message", ...)` would run out of work at the end of its
  // first turn and exit before the first message arrived.
  port_hold(w, side, has && !had, !has && had);
  if (has && !had) port_started(w, side);
  else if (!has && had) w->started[side] = 0;
}

void ts_port_on_message(void *p, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  port_listen(p, cb, (int32_t)mode, TS_SHAPE_ARGS);
}

// `addEventListener("message")` and `onmessage`, on the same list as `on`, so
// the three run in the order they were registered. Node's port starts on
// either, as it does on `on`, without the `start()` the standard asks for.
void ts_port_add_message(void *p, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  port_listen(p, cb, (int32_t)mode, TS_SHAPE_EVENT);
}

void *ts_port_get_onmessage(void *p) {
  TsPort *port = p;
  return tsi_get_handler(*listeners_at(port->w, port->side), TS_SHAPE_EVENT);
}

void ts_port_set_onmessageerror(void *p, void *cb) {
  TsPort *port = p;
  tsi_listen_as(&port->w->on_messageerror[port->side], cb, TS_LISTEN_SET, TS_SHAPE_EVENT);
}

void *ts_port_get_onmessageerror(void *p) {
  TsPort *port = p;
  return tsi_get_handler(port->w->on_messageerror[port->side], TS_SHAPE_EVENT);
}

// `close`, whose listener fires on *both* ends. That was measured rather than
// assumed: `port1.close()` in node fires `close` on `port1` and on `port2`.
void ts_port_on_close(void *p, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  TsPort *port = p;
  TsWorker *w = port->w;
  int32_t side = port->side;
  int had = w->on_close[side] != NULL;
  tsi_listen(&w->on_close[side], cb, (int32_t)mode);
  port_hold(w, side, w->on_close[side] != NULL && !had, 0);
}

// Both ends stop, which is what node's `close` does: further sending is
// disabled on either side of the connection.
//
// In node's order, which a program can see. The closing end stops sending at
// once, and it stops hearing in its loop's close phase: a message the far end
// sends in the same turn still arrives, and so does everything queued ahead
// of it. `close` fires there, and the far end is told through the queue every
// message goes through, so it closes in a turn of its own after the last
// message the closing end sent.
typedef struct {
  TsWorker *w;
  int32_t side;
  int32_t tell_other;
} PortClosing;

static void end_closed_now(void *ctx);
static void port_close_dropped(void *ctx);

static void port_closed(void *ctx) {
  PortClosing *c = ctx;
  TsWorker *w = c->w;
  int32_t side = c->side;
  int32_t other = 1 - side;
  int32_t tell = c->tell_other;
  // The far end is told before this end's listeners run, so one that throws
  // does not leave it open.
  if (tell && !w->exited && !__atomic_load_n(&w->closed[other], __ATOMIC_RELAXED)) {
    TsMessage *m = message_new(w, 0, other);
    m->kind = TS_MSG_CLOSE;
    post_to(w, other, m);
  }
  tsi_protected(end_closed_now, port_close_dropped, c);
}

static void end_closed_now(void *ctx) {
  PortClosing *c = ctx;
  end_closed(c->w, c->side);
}

// What a close phase holds, let go of after it ran or threw, and the whole of
// one the loop will not reach because its thread is ending.
static void port_close_dropped(void *ctx) {
  PortClosing *c = ctx;
  TsWorker *w = c->w;
  tsi_bump_free(c, sizeof(PortClosing));
  worker_release(w);
}

static void port_closing(TsWorker *w, int32_t side, int32_t tell_other) {
  PortClosing *c = tsi_bump_k(sizeof(PortClosing), TS_K_MISC);
  worker_dup(w);
  c->w = w;
  c->side = side;
  c->tell_other = tell_other;
  tsi_loop_closing(port_closed, port_close_dropped, c);
}

void ts_port_close(void *p) {
  TsPort *port = p;
  TsWorker *w = port->w;
  if (__atomic_exchange_n(&w->closed[port->side], 1, __ATOMIC_RELAXED)) return;
  port_closing(w, port->side, 1);
}

// `start`, which begins delivery on a port no listener has started and takes
// the hold a listener would, so a port that has been `unref`d and then started
// is one the loop stays up for.
void ts_port_start(void *p) {
  TsPort *port = p;
  port->w->port_unrefed[port->side] = 0;
  port_hold(port->w, port->side, 1, 0);
  port_started(port->w, port->side);
}

// The first message on this end's inbox that nobody has taken, or null.
//
// Only a `postMessage`: the bookends go through the same list so that ordering
// is one question rather than two, and none of them is a message a program can
// receive.
static TsMessage *first_message(TsWorker *w, int32_t side) {
  TsMessage *m = w->inbox[side];
  while (m && (m->taken || (m->kind != TS_MSG_VALUE && m->kind != TS_MSG_STR &&
                            m->kind != TS_MSG_OBJ))) {
    m = m->inext;
  }
  return m;
}

// One message off this end's inbox, taken rather than delivered.
//
// The loop's delivery is the other consumer of the same list and the two agree
// through `taken`: this takes the value and leaves the message for the
// delivery to free, because the message is the loop's work item and removing
// it from the queue is not something this side can do.
//
// Two helpers rather than one with a tag, because the compiler already knows
// which shape the port carries: a number cannot be told from a pointer by a
// return value, `null` being a message a `string | null` may be.
int32_t ts_port_has_message(void *p) {
  TsPort *port = p;
  pthread_mutex_lock(&port->w->lock);
  TsMessage *m = first_message(port->w, port->side);
  pthread_mutex_unlock(&port->w->lock);
  return m != NULL;
}

// The next message's cell, the same one a listener would have been handed.
void *ts_port_receive(void *p) {
  TsPort *port = p;
  pthread_mutex_lock(&port->w->lock);
  TsMessage *m = first_message(port->w, port->side);
  void *cell = NULL;
  if (m) {
    m->taken = 1;
    // The reference the message held is the cell's now, which is why the
    // delivery finds nothing to release.
    cell = message_cell(m->kind, m->value, m->val, m->ops);
    m->val = NULL;
  }
  pthread_mutex_unlock(&port->w->lock);
  return cell;
}

// Whether a worker keeps the loop that started it up.
//
// The hold is the one `new Worker` took and holds until the thread exits, so
// this is that hold given back and taken again rather than a count of its own:
// node's `unref` lets the process exit with the worker still running, and its
// `ref` puts it back. Both are the parent's thread only, which is the same
// thread `worker_exited` runs on, so the flag needs no atomic.
void *ts_worker_ref(void *p) {
  TsWorker *w = p;
  if (!w->exited && !w->holds[TS_END_HOST]) {
    tsi_pool_hold(w->parent, 1);
    w->holds[TS_END_HOST] = 1;
  }
  worker_dup(w);
  return w;
}

void *ts_worker_unref(void *p) {
  TsWorker *w = p;
  if (w->holds[TS_END_HOST]) {
    tsi_pool_hold(w->parent, -1);
    w->holds[TS_END_HOST] = 0;
  }
  worker_dup(w);
  return w;
}

// The same question for the port a worker reaches back through, and it has an
// answer of its own because a port's hold is taken by its listener rather than
// by its birth: a port with a `message` listener is a reason for the loop to
// stay up, which is what stops a worker whose whole body is one from running
// out of work before the first message arrives.
//
// So `unref` is an override rather than a hold given back. Without the flag a
// listener registered after it would take the hold again and the port would be
// ref'd once more, which is neither what the program wrote nor what node does.
void ts_port_ref(void *p) {
  TsPort *port = p;
  port->w->port_unrefed[port->side] = 0;
  port_hold(port->w, port->side, 1, 0);
}

void ts_port_unref(void *p) {
  TsPort *port = p;
  port->w->port_unrefed[port->side] = 1;
  port_hold(port->w, port->side, 0, 1);
}

int32_t ts_port_has_ref(void *p) {
  TsPort *port = p;
  TsWorker *w = port->w;
  int32_t side = port->side;
  if (__atomic_load_n(&w->closed[side], __ATOMIC_RELAXED)) return 0;
  return w->holds[side] ? 1 : 0;
}

// `parentPort`, which is null on the main thread and is what makes a program
// able to ask which end it is on. One port per thread, cached: every mention
// of the name would otherwise allocate.
void *ts_worker_parent_port(void) {
  TsWorker *w = self;
  // `tsi_null` and not a null pointer: this program's `null` is a singleton
  // the module emits, and a null pointer here is `undefined`.
  if (!w) return tsi_null;
  if (!self_port) self_port = port_new(w, TS_END_GUEST);
  ts_port_dup(self_port);
  return self_port;
}

// `new MessageChannel()`: two ports joined to each other with no thread
// between them.
//
// The conversation is a `TsWorker` with no thread under it, which is the whole
// of the difference: both ends drain this loop, there is no `online` and no
// `exit`, and `entry` is never called. What that buys is that a channel and a
// worker's port are one mechanism, so a message crosses one exactly as it
// crosses the other.
void *ts_channel_new(void) {
  TsWorker *w = ts_alloc((int64_t)sizeof(TsWorker));
  memset(w, 0, sizeof *w);
  w->rc = 1;
  w->kind = TS_OBJ_WORKER;
  w->id = 0;
  pthread_mutex_init(&w->lock, NULL);
  w->parent = tsi_loop_queue();
  w->child = w->parent;
  if (!w->parent) {
    worker_free(w);
    tsi_throw_named("Error", "could not open the event loop this channel runs on");
  }
  return w;
}

// A conversation whose two ends are on two loop threads that are not a worker
// and its parent: an AudioWorkletNode and its processor. This thread's loop is
// the host end and `guest` is the other's queue. Each end's port is made on
// its own thread, `tsi_channel_port`, since a port is counted by one thread.
// Neither end holds its loop: the context does.
void *tsi_channel_between(TsQueue *guest) {
  TsWorker *w = ts_alloc((int64_t)sizeof(TsWorker));
  memset(w, 0, sizeof *w);
  w->rc = 1;
  w->kind = TS_OBJ_WORKER;
  w->owned = 1;
  pthread_mutex_init(&w->lock, NULL);
  w->parent = tsi_loop_queue();
  w->child = guest;
  if (!w->parent || !guest) {
    worker_free(w);
    tsi_throw_named("Error", "could not open the loops this channel joins");
  }
  return w;
}

void *tsi_channel_port(void *conversation, int32_t guest) {
  return port_new(conversation, guest ? TS_END_GUEST : TS_END_HOST);
}

// The guest's loop has gone, so what is sent to that end from here on is let
// go by its sender, as a finished worker's is.
void tsi_channel_guest_gone(void *conversation) {
  TsWorker *w = conversation;
  pthread_mutex_lock(&w->lock);
  w->child = NULL;
  w->child_gone = 1;
  pthread_mutex_unlock(&w->lock);
}

void tsi_channel_dup(void *conversation) { worker_dup(conversation); }
void tsi_channel_release(void *conversation) { worker_release(conversation); }

// The two ends, which the channel object hands out once each. It keeps no
// reference to either: a port holds the conversation, and a conversation
// holding its ports back would be a cycle no count can break.
void *ts_channel_port(void *p, double side) {
  return port_new(p, (int32_t)side == 0 ? TS_END_HOST : TS_END_GUEST);
}

void *ts_worker_terminate(void *p) {
  TsWorker *w = p;
  TsPromise *pr = tsi_promise_for_num();
  if (w->exited) {
    tsi_promise_settle_num(pr, w->exit_code);
    return pr;
  }
  __atomic_store_n(&w->stop, 1, __ATOMIC_RELAXED);
  // The flag alone is not enough: a worker with nothing to do is asleep in the
  // poll and will not look at it until something wakes it.
  pthread_mutex_lock(&w->lock);
  TsQueue *q = w->child;
  if (q) tsi_poll_wake(q->wake);
  pthread_mutex_unlock(&w->lock);
  if (w->nterminating == w->terminating_cap) {
    int32_t cap = w->terminating_cap ? w->terminating_cap * 2 : 2;
    TsPromise **grown = realloc(w->terminating, (size_t)cap * sizeof *grown);
    if (!grown) {
      // Nothing is lost that the `exit` event does not also say. The worker is
      // stopping either way and the promise stays pending, which is what a
      // program that ran out of memory here has anyway.
      return pr;
    }
    w->terminating = grown;
    w->terminating_cap = cap;
  }
  ts_promise_dup(pr);
  w->terminating[w->nterminating++] = pr;
  return pr;
}

// `workerData`: null on the main thread, `undefined` on a worker nothing was
// sent, and otherwise the `unknown` cell a message of that value would have
// been, the same one at every read, which is node's answer to all three. A
// reference of the caller's own, as every helper answering a counted value
// hands one over.
void *ts_worker_data(void) {
  TsWorker *w = self;
  if (!w) return tsi_null;
  if (w->has_data) {
    w->has_data = 0;
    void *val = w->data;
    w->data = NULL;
    worker_data = message_cell(w->data_kind, w->data_value, val, w->data_ops);
  }
  void *cell = worker_data;
  if (cell) tsi_unknown_ops->dup(cell);
  return cell;
}

double ts_worker_thread_id(void *p) { return ((TsWorker *)p)->id; }

int32_t ts_worker_is_main(void) { return self == NULL; }

double ts_worker_current_id(void) { return this_thread_id; }

// The name this thread was given, which is the empty string on the main one
// and on a worker `new Worker` named nothing. Node answers the same.
TsString *ts_worker_current_name(void) {
  TsString *n = self ? self->name : NULL;
  if (!n) return ts_str_new_lit("");
  ts_str_dup(n);
  return n;
}

// The same seen from the thread that started it.
TsString *ts_worker_thread_name(void *p) {
  TsWorker *w = p;
  if (!w->name) return ts_str_new_lit("");
  ts_str_dup(w->name);
  return w->name;
}

typedef struct {
  double system;
  double user;
} WorkerCpuUsage;

void *ts_worker_cpu_usage(void *p, double prev_user, double prev_system,
                          const TsElemOps *ops) {
  TsWorker *w = p;
  TsPromise *pr = tsi_promise_for(ops);
  if (w->exited) {
    tsi_promise_settle_error(pr, "Worker instance not running");
    return pr;
  }
  double user = 0.0;
  double system = 0.0;
#if defined(__linux__)
  clockid_t cid;
  if (pthread_getcpuclockid(w->thread, &cid) == 0) {
    struct timespec ts;
    if (clock_gettime(cid, &ts) == 0) {
      user = (double)ts.tv_sec * 1e6 + (double)ts.tv_nsec / 1e3;
    }
  }
#endif
  WorkerCpuUsage *r = ts_alloc((int64_t)sizeof *r);
  r->user = user - prev_user;
  r->system = system - prev_system;
  tsi_promise_settle_ptr(pr, r);
  return pr;
}

// Fields in exact alphabetical order to match `intern_shape` (`layout_cmp`).
typedef struct {
  bool does_zap_garbage;
  double external_memory;
  double heap_size_limit;
  double malloced_memory;
  double number_of_detached_contexts;
  double number_of_native_contexts;
  double peak_malloced_memory;
  double total_allocated_bytes;
  double total_available_size;
  double total_global_handles_size;
  double total_heap_size;
  double total_heap_size_executable;
  double total_physical_size;
  double used_global_handles_size;
  double used_heap_size;
} WorkerHeapStats;

void *ts_worker_heap_stats(void *p, const TsElemOps *ops);
void *ts_worker_heap_stats(void *p, const TsElemOps *ops) {
  TsWorker *w = p;
  TsPromise *pr = tsi_promise_for(ops);
  if (w->exited) {
    tsi_promise_settle_error(pr, "Worker instance not running");
    return pr;
  }
  double rss = 0.0;
  double heap_total = 0.0;
  double heap_used = 0.0;
  double heap_limit = 4294967296.0;
#if defined(__linux__) && !defined(__wasi__)
  FILE *f = fopen("/proc/self/statm", "r");
  if (f) {
    unsigned long total_pages = 0, resident_pages = 0;
    if (fscanf(f, "%lu %lu", &total_pages, &resident_pages) == 2) {
      long ps = sysconf(_SC_PAGESIZE);
      if (ps > 0) rss = (double)resident_pages * (double)ps;
    }
    fclose(f);
  }
  long phys_pages = sysconf(_SC_PHYS_PAGES);
  long page_size = sysconf(_SC_PAGESIZE);
  if (phys_pages > 0 && page_size > 0) {
    heap_limit = (double)phys_pages * (double)page_size;
  }
#endif
#if defined(__GLIBC__) && !defined(__wasi__)
#if __GLIBC__ > 2 || __GLIBC_MINOR__ >= 33
  struct mallinfo2 mi = mallinfo2();
  heap_total = (double)(mi.arena + mi.hblkhd);
  heap_used = (double)mi.uordblks;
#else
  extern struct mallinfo tsi_mallinfo(void) __asm__("mallinfo");
  struct mallinfo mi = tsi_mallinfo();
  heap_total = (double)(unsigned)mi.arena + (double)(unsigned)mi.hblkhd;
  heap_used = (double)(unsigned)mi.uordblks;
#endif
#endif
  if (heap_total <= 0.0) heap_total = rss;
  if (heap_used <= 0.0) heap_used = heap_total;
  double physical = rss > heap_total ? rss : heap_total;
  double available = heap_limit > heap_used ? heap_limit - heap_used : 0.0;

  WorkerHeapStats *r = ts_alloc((int64_t)sizeof *r);
  r->does_zap_garbage = false;
  r->external_memory = 0.0;
  r->heap_size_limit = heap_limit;
  r->malloced_memory = heap_used;
  r->number_of_detached_contexts = 0.0;
  r->number_of_native_contexts = 1.0;
  r->peak_malloced_memory = heap_used;
  r->total_allocated_bytes = heap_used;
  r->total_available_size = available;
  r->total_global_handles_size = 0.0;
  r->total_heap_size = heap_total;
  r->total_heap_size_executable = 0.0;
  r->total_physical_size = physical;
  r->used_global_handles_size = 0.0;
  r->used_heap_size = heap_used;
  tsi_promise_settle_ptr(pr, r);
  return pr;
}

void *ts_worker_post_to_thread(double target_id, void *value, double timeout) {
  (void)value;
  (void)timeout;
  if (target_id == this_thread_id) {
    tsi_throw_named("Error", "Cannot send a message to the same thread");
  }
  TsPromise *pr = tsi_promise_for_void();
  tsi_promise_settle_error(pr, "The target thread is not available");
  return pr;
}
