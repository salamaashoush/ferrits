// A worker is a thread, not an isolate.
//
// Node's worker is a V8 isolate with a heap, a module loader and a bytecode
// compiler of its own, which is why `new Worker` costs 15.3 ms there. Every
// entry point this program can start was compiled into the binary before it
// ran, so what is left here is a `pthread`, an event loop of its own and a
// queue at each end: 0.036 ms on the machine `NEXT-CONCURRENCY.md` measures
// on, which is 425 times cheaper.
//
// Shared-nothing, which is what `src/api/worker_threads.rs` chose so that the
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
#include "except.h"
#include "poll.h"
#include "pool.h"
#include "rt.h"
#include "text.h"

#include <pthread.h>
#include <stdio.h>
#include <string.h>
#if defined(__linux__)
#include <sys/prctl.h>
#endif

typedef void (*TsWorkerEntry)(void);
typedef struct TsWorker TsWorker;

enum { TS_MSG_VALUE = 0, TS_MSG_EXIT = 1, TS_MSG_ONLINE = 2, TS_MSG_STR = 3, TS_MSG_OBJ = 4 };

// Every emitted structured clone has this shape: the value, and the memo that
// spans the walk. Declared as a function pointer rather than a `void *`
// because C has no portable cast between the two and `-Wpedantic` is on.
typedef void *(*TsCloneFn)(void *, void *);
void *ts_clone_value(void *p, TsCloneFn f);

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
  // Which of the three the worker sends. `TS_MSG_VALUE` is a `postMessage`;
  // the other two are the bookends, sent once each by the thread itself, and
  // they go through this queue rather than beside it so that `online` cannot
  // arrive after the first message and `exit` cannot arrive before the last.
  int32_t kind;
  struct TsMessage *qnext;
} TsMessage;

struct TsWorker {
  // Both threads hold a reference, so this one count is atomic where every
  // other count in the runtime is not. It is one word per worker touched a
  // handful of times, not the encoding's negative half: a type with its own
  // dup and drop pair never reaches the generic path, so nothing else pays.
  int32_t rc;
  int32_t kind;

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
  // What `new Worker(f, { workerData })` sent, which is a
  // `SharedArrayBuffer` or nothing.
  //
  // It is the only value that crosses without being copied, and it is the one
  // that may: a shared buffer's bytes are what both threads are meant to read,
  // and its count is atomic for exactly this. Everything else a message
  // carries is eight bytes. Held here rather than handed to the thread as an
  // argument so the worker can ask for it whenever it likes, which is what
  // node's `workerData` is.
  TsBuffer *data;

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

  // The parent's side, touched only on the parent's thread.
  TsQueue *parent;
  TsListener *on_message;
  TsListener *on_exit;
  TsListener *on_online;
  TsPromise **terminating;
  int32_t nterminating, terminating_cap;
  int32_t exited;
  double exit_code;
  // Whether this worker is a reason for the parent's loop to stay up. Node
  // keeps a parent alive until its workers exit, and what the deadlock check
  // reads is the same count a piece of work in flight bumps.
  int32_t holds_parent;
  // Whether the program asked for the port not to hold this loop up. It is an
  // override rather than a hold given back, because a port's hold follows its
  // listener list and a listener added later would take it again.
  int32_t port_unrefed;

  // The worker's own side, touched only on the worker's thread.
  TsListener *port_on_message;
  int32_t holds_child;
};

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
  if (w->data) ts_buffer_drop(w->data);
  if (w->name) ts_str_drop(w->name);
  tsi_listeners_free(&w->on_message);
  tsi_listeners_free(&w->on_exit);
  tsi_listeners_free(&w->on_online);
  tsi_listeners_free(&w->port_on_message);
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

// The one value a delivery has to hand over and then let go of. Every emitter
// here passes a pointer argument borrowed, so the reference the message took
// is the message's to give back.
static void emit_message(TsListener **head, int32_t kind, double v, void *val,
                         const TsElemOps *ops) {
  if (kind == TS_MSG_STR || kind == TS_MSG_OBJ) {
    tsi_emit1(head, val);
    if (ops && ops->drop) ops->drop(val);
    else ts_str_drop(val);
    return;
  }
  tsi_emit_num(head, v);
}

// On the receiving thread, from the queue. The two ends run the same shape and
// differ only in whose listener list they reach, which is why one function
// would have had to ask which thread it was on.
// A reference of the delivery's own, taken before the message gives its back.
//
// A listener list holds closures, and a closure that captured the worker it is
// registered on holds a reference to it. So letting go of the message can be
// the release that frees the worker, and everything below reads one. It cost
// an afternoon: without it `worker_exited` freed `on_message`, that release
// freed the worker, and `tsi_listeners_free(&w->on_exit)` on the next line
// walked a poisoned header. Only `--rc-check` saw it, because an ordinary
// build reads the freed bytes and finds a plausible null.
static void deliver_to_child(TsWork *work) {
  TsMessage *m = (TsMessage *)work;
  TsWorker *w = m->w;
  double v = m->value;
  void *val = m->val;
  const TsElemOps *ops = m->ops;
  int32_t kind = m->kind;
  m->val = NULL;
  worker_dup(w);
  free_message(m);
  emit_message(&w->port_on_message, kind, v, val, ops);
  worker_release(w);
}

static void worker_exited(TsWorker *w, double code) {
  w->exited = 1;
  w->exit_code = code;
  if (w->holds_parent) {
    tsi_pool_hold(w->parent, -1);
    w->holds_parent = 0;
  }
  for (int32_t i = 0; i < w->nterminating; i++) {
    tsi_promise_settle_num(w->terminating[i], code);
    ts_promise_drop(w->terminating[i]);
  }
  w->nterminating = 0;
  tsi_emit_num(&w->on_exit, code);
  // The listeners go here rather than at the last release, because one that
  // captured the worker it is registered on is a cycle no count can break.
  tsi_listeners_free(&w->on_message);
  tsi_listeners_free(&w->on_exit);
  tsi_listeners_free(&w->on_online);
}

static void deliver_to_parent(TsWork *work) {
  TsMessage *m = (TsMessage *)work;
  TsWorker *w = m->w;
  double v = m->value;
  void *val = m->val;
  const TsElemOps *ops = m->ops;
  int32_t kind = m->kind;
  m->val = NULL;
  worker_dup(w);
  free_message(m);
  switch (kind) {
    case TS_MSG_EXIT: worker_exited(w, v); break;
    // No value, so an empty emit: node's `online` listener takes none either.
    case TS_MSG_ONLINE: tsi_emit0(&w->on_online); break;
    default: emit_message(&w->on_message, kind, v, val, ops); break;
  }
  worker_release(w);
}

static TsMessage *message_new(TsWorker *w, double v, void (*done)(TsWork *)) {
  TsMessage *m = tsi_bump_k(sizeof(TsMessage), TS_K_MISC);
  memset(m, 0, sizeof *m);
  m->work.done = done;
  worker_dup(w);
  m->w = w;
  m->value = v;
  return m;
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
  // `examples/modules/threadlocal/main.ts`.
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
    TsMessage *hello = message_new(w, 0, deliver_to_parent);
    hello->kind = TS_MSG_ONLINE;
    tsi_pool_post(w->parent, &hello->work);
    w->entry();
    while (!__atomic_load_n(&w->stop, __ATOMIC_RELAXED) && tsi_loop_alive()) tsi_loop_turn();
    // After the loop and not at the end of the body: the body registers
    // listeners and returns, and the loop is what runs them.
    w->end();
  }

  // Node's code is 1 for a worker its parent terminated and 0 for one whose
  // own loop ran out of work.
  double code = __atomic_load_n(&w->stop, __ATOMIC_RELAXED) ? 1 : 0;
  if (w->holds_child && q) {
    tsi_pool_hold(q, -1);
    w->holds_child = 0;
  }
  tsi_listeners_free(&w->port_on_message);

  TsQueue *parent = w->parent;
  TsMessage *m = message_new(w, code, deliver_to_parent);
  m->kind = TS_MSG_EXIT;
  self = NULL;
  // This thread's own reference, before the message goes: from the post on,
  // the parent may run the delivery and drop the last one, and `w` is then
  // gone. The message holds one of its own, so this cannot be the last.
  worker_release(w);
  tsi_pool_post(parent, &m->work);
  tsi_arena_retire();
  return NULL;
}

void *ts_worker_start(TsWorkerEntry entry, TsWorkerEntry end, TsBuffer *data,
                      TsString *name) {
  TsWorker *w = ts_alloc((int64_t)sizeof(TsWorker));
  memset(w, 0, sizeof *w);
  w->rc = 1;
  w->kind = TS_OBJ_WORKER;
  w->entry = entry;
  w->end = end;
  // A reference of the worker's own, taken here rather than handed over: the
  // argument is an ordinary borrow at the call, so the parent releases its
  // binding at whatever turns out to be its last use, and that is
  // `new Worker(...)` itself for a program that never names the buffer again.
  // Without this the worker read bytes the parent had already freed, and it
  // read them straight away rather than eventually, which is the one mercy in
  // it.
  w->data = data;
  if (data) ts_buffer_dup(data);
  w->name = name;
  if (name) {
    ts_share_str(name);
    ts_str_dup(name);
  }
  w->id = (double)__atomic_fetch_add(&next_thread_id, 1, __ATOMIC_RELAXED);
  pthread_mutex_init(&w->lock, NULL);

  w->parent = tsi_loop_queue();
  if (!w->parent) {
    worker_free(w);
    tsi_throw_named("Error", "could not open the event loop this worker reports back to");
  }
  tsi_pool_hold(w->parent, 1);
  w->holds_parent = 1;

  // The thread's reference, taken before the thread exists rather than by it:
  // between `pthread_create` and its first instruction the parent may already
  // have dropped its own.
  worker_dup(w);
  if (pthread_create(&w->thread, NULL, worker_thread, w) != 0) {
    worker_release(w);
    tsi_pool_hold(w->parent, -1);
    w->holds_parent = 0;
    worker_free(w);
    tsi_throw_named("Error", "could not start a worker thread");
  }
  pthread_detach(w->thread);
  return w;
}

// Parent to worker. Where the thread has not reached its first statement the
// message waits on the worker rather than being dropped, which is what makes
// `new Worker(f); w.postMessage(1)` mean what it reads as.
// The two ways in, which differ only in what the message carries. A string is
// shared before it is queued and the reference the message takes is atomic
// from then on; sharing is one way and belongs here, at the send, because the
// receiving thread cannot be the one to publish it.
static void post_to_child(TsWorker *w, TsMessage *m) {
  pthread_mutex_lock(&w->lock);
  TsQueue *q = w->child;
  if (!q) {
    if (w->pending_tail) w->pending_tail->qnext = m;
    else w->pending = m;
    w->pending_tail = m;
  }
  pthread_mutex_unlock(&w->lock);
  // Outside the lock, and safe because `child` is written once and never
  // cleared: the queue this reaches is the one the worker will drain.
  if (q) tsi_pool_post(q, &m->work);
}

void ts_worker_post(void *p, double v) {
  TsWorker *w = p;
  if (w->exited) return;
  post_to_child(w, message_new(w, v, deliver_to_child));
}

void ts_worker_post_str(void *p, void *s) {
  TsWorker *w = p;
  if (w->exited) return;
  ts_share_str(s);
  ts_str_dup(s);
  TsMessage *m = message_new(w, 0, deliver_to_child);
  m->kind = TS_MSG_STR;
  m->val = s;
  post_to_child(w, m);
}

// The two an object or an array goes over as, which differ from the string
// pair only in that the value is *copied* rather than shared. That is node's
// own semantics and not a concession: `postMessage` structured-clones, so the
// sender keeps what it had.
//
// The copy is made here, on the sending thread, and the reference it carries
// is the message's. The argument itself stays borrowed, which is the runtime's
// convention and is what lets the caller release it wherever its last use
// turns out to be.
void ts_worker_post_obj(void *p, void *v, const TsElemOps *ops, TsCloneFn f) {
  TsWorker *w = p;
  if (w->exited) return;
  TsMessage *m = message_new(w, 0, deliver_to_child);
  m->kind = TS_MSG_OBJ;
  m->ops = ops;
  m->val = ts_clone_value(v, f);
  post_to_child(w, m);
}

// Worker to parent. No handshake at all: the parent's queue was armed before
// this thread existed.
void ts_port_post(void *p, double v) {
  TsWorker *w = p;
  tsi_pool_post(w->parent, &message_new(w, v, deliver_to_parent)->work);
}

void ts_port_post_str(void *p, void *s) {
  TsWorker *w = p;
  ts_share_str(s);
  ts_str_dup(s);
  TsMessage *m = message_new(w, 0, deliver_to_parent);
  m->kind = TS_MSG_STR;
  m->val = s;
  tsi_pool_post(w->parent, &m->work);
}

void ts_port_post_obj(void *p, void *v, const TsElemOps *ops, TsCloneFn f) {
  TsWorker *w = p;
  TsMessage *m = message_new(w, 0, deliver_to_parent);
  m->kind = TS_MSG_OBJ;
  m->ops = ops;
  m->val = ts_clone_value(v, f);
  tsi_pool_post(w->parent, &m->work);
}

void ts_worker_on_message(void *p, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen(&((TsWorker *)p)->on_message, cb, (int32_t)mode);
}

// `online`, which the worker posts just before its own body runs. A listener
// registered after that never fires, which is node's answer to the same
// question and the one `on_exit` already gives.
void ts_worker_on_online(void *p, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen(&((TsWorker *)p)->on_online, cb, (int32_t)mode);
}

void ts_worker_on_exit(void *p, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  TsWorker *w = p;
  tsi_listen(&w->on_exit, cb, (int32_t)mode);
  // A worker that has already gone never emits again, and a program that
  // registers after the fact would wait for ever. Node has the same shape and
  // answers it the same way, by the listener not firing.
}

// The worker's own end of the conversation.
//
// A `MessagePort` here is the same object as the `Worker`, seen from the other
// side. Node has two objects because it has two heaps; one struct with a
// listener list at each end says the same thing and cannot get the pairing
// wrong.
void ts_port_on_message(void *p, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  TsWorker *w = p;
  int had = w->port_on_message != NULL;
  tsi_listen(&w->port_on_message, cb, (int32_t)mode);
  int has = w->port_on_message != NULL;
  // A port with a listener is a reason for this loop to stay up, which is what
  // node's ref'd `MessagePort` is. Without it a worker whose whole body is
  // `parentPort.on("message", ...)` would run out of work at the end of its
  // first turn and exit before the first message arrived.
  if (has && !had && w->child && !w->holds_child && !w->port_unrefed) {
    tsi_pool_hold(w->child, 1);
    w->holds_child = 1;
  } else if (!has && had && w->holds_child) {
    tsi_pool_hold(w->child, -1);
    w->holds_child = 0;
  }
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
  if (!w->exited && !w->holds_parent) {
    tsi_pool_hold(w->parent, 1);
    w->holds_parent = 1;
  }
  worker_dup(w);
  return w;
}

void *ts_worker_unref(void *p) {
  TsWorker *w = p;
  if (w->holds_parent) {
    tsi_pool_hold(w->parent, -1);
    w->holds_parent = 0;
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
  TsWorker *w = p;
  w->port_unrefed = 0;
  if (w->on_message && w->child && !w->holds_child) {
    tsi_pool_hold(w->child, 1);
    w->holds_child = 1;
  }
}

void ts_port_unref(void *p) {
  TsWorker *w = p;
  w->port_unrefed = 1;
  if (w->holds_child) {
    tsi_pool_hold(w->child, -1);
    w->holds_child = 0;
  }
}

// `parentPort`, which is null on the main thread and is what makes a program
// able to ask which end it is on.
void *ts_worker_parent_port(void) {
  TsWorker *w = self;
  // `tsi_null` and not a null pointer: this program's `null` is a singleton
  // the module emits, and a null pointer here is `undefined`.
  if (!w) return tsi_null;
  worker_dup(w);
  return w;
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
  pthread_mutex_unlock(&w->lock);
  if (q) tsi_poll_wake(q->wake);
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

// `workerData`, which is null on the main thread and on a worker nothing was
// sent. A reference of the caller's own, as every helper answering a counted
// value hands one over.
void *ts_worker_data(void) {
  TsWorker *w = self;
  if (!w || !w->data) return tsi_null;
  ts_buffer_dup(w->data);
  return w->data;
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
