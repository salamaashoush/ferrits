// WASI 0.3: the asynchronous canonical ABI, over the host in `wasi.c`.
// `wasi_host.h` has the design.
//
// What 0.3 adds to 0.2 is not a second host but a second way of waiting. A
// call may answer a subtask instead of a value, a stream or a future carries
// bytes between the guest and the host in either direction, and a waitable
// set is what the guest blocks on until one of them makes progress. This
// unit is that machinery, defined the way the canonical ABI's own reference
// defines it, plus the `wasi:*@0.3` interfaces laid out over the same
// descriptors, sockets and streams every other version reaches.
//
// One thread runs the guest, and the host makes progress only when the
// guest is inside a call here: a copy that cannot finish now is recorded
// with what it waits on, a descriptor or a deadline, and `waitable-set.wait`
// polls those and completes them. A wait on a set holding nothing the host
// can finish is a deadlock, and it traps rather than hangs.
#include "wasi_host.h"

#include "fds.h"

#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

// The codes the canonical ABI fixes: an event's kind, a subtask's state, a
// copy's result, and the `BLOCKED` an async built-in answers instead.
enum { EV_NONE = 0, EV_SUBTASK = 1, EV_STREAM_READ = 2, EV_STREAM_WRITE = 3, EV_FUTURE_READ = 4, EV_FUTURE_WRITE = 5 };
enum { ST_STARTING = 0, ST_STARTED = 1, ST_RETURNED = 2, ST_CANCELLED_BEFORE_STARTED = 3, ST_CANCELLED_BEFORE_RETURNED = 4 };
enum { CR_COMPLETED = 0, CR_DROPPED = 1, CR_CANCELLED = 2 };
enum { COPY_IDLE, COPY_COPYING, COPY_CANCELLING, COPY_DONE };
enum { CB_EXIT = 0, CB_YIELD = 1, CB_WAIT = 2 };
#define BLOCKED ((int32_t)0xffffffff)

// How the linker describes a stream's or a future's element: its alignment
// in the low byte, whether it is a number or the empty type, which is what
// may be copied between two guest buffers by bytes, and whether it holds
// pointers into its own memory.
#define KIND_ALIGN(k) ((k) & 0xff)
#define KIND_NUMBER 0x100
#define KIND_POINTERS 0x200

// What a waitable is waiting for from the host: nothing the host can move
// on its own, a deadline, or a descriptor's readiness.
enum { OP_NONE, OP_TIMER, OP_FD, OP_READY };

static int32_t fs3(int e);

typedef struct Waitable Waitable;
typedef struct Shared Shared;

struct Waitable {
  int32_t handle;
  int kind;
  int32_t wset;
  int has_sync_waiter;
  int has_event;
  int32_t ev_code;
  int32_t ev_payload;
  // The host operation behind it, and what completes it.
  int op;
  int fd;
  short events;
  int64_t deadline;
  void (*complete)(Waitable *w);
  // A subtask.
  int state;
  int resolve_delivered;
  TsWasmMemory *mem;
  TsWasiRealloc realloc_fn;
  int32_t retptr;
  TsWasiSock *sock;
  TsSockAddr addr;
  socklen_t addr_len;
  // A copy in progress on a stream or future end: the guest buffer and
  // how far the copy has gone.
  Shared *shared;
  int is_write;
  int copy_state;
  int32_t buf_ptr;
  int32_t buf_len;
  int32_t progress;
  int32_t elem_size;
  int elem_kind;
  // A host call that finishes once something only the guest does has
  // happened, which `ready` answers.
  int (*ready)(void *);
  void *ctx;
};

// The host may own one end of a stream: producing what the guest reads, or
// consuming what the guest writes.
enum { HOST_NONE, HOST_WRITES, HOST_READS };
// What a host-produced stream yields: bytes off a descriptor, directory
// entries, accepted sockets, bytes the host already holds, or nothing at
// all.
enum { PR_NONE, PR_BYTES, PR_DIRENT, PR_ACCEPT, PR_MEM };
// Which `error-code` a host-resolved future carries.
enum { ERR_FS, ERR_NET, ERR_CLI, ERR_HTTP };

struct Shared {
  int is_future;
  int r_dropped;
  int w_dropped;
  Waitable *reader;
  Waitable *writer;
  int host_side;
  int producer;
  TsWasiStream stream;
  DIR *dir;
  TsWasiSock *listen;
  int closed;
  // The future the host resolves when the stream it owns an end of is
  // over, and how: with `ok` at the end of the bytes, with an error code
  // of the interface's own where a read or a write failed.
  Waitable *done;
  int done_kind;
  int resolved;
  int failed;
  int32_t code;
  // For such a future, the stream it settles for, while that stream lives.
  Shared *over;
  // Bytes the host produces from memory, for a body it already holds.
  char *mem_bytes;
  int64_t mem_len;
  int64_t mem_pos;
  // Bytes the host consumes into memory, for a body it will hand on whole.
  int sink_on;
  char *sink;
  int64_t sink_len;
  int64_t sink_cap;
  // Whether a message of the host's still reads the sink, which keeps the
  // stream past both of the guest's ends.
  int host_holds;
  // For a future the guest writes and the host reads, what the host does
  // with the value, if anything.
  void (*on_value)(const char *, int64_t);
};

typedef struct {
  int32_t *members;
  int n;
  int cap;
  int waiting;
} WSet;

// ------------------------------------------------------------- the table

static Waitable *wt(int32_t h, int kind) {
  return tsi_wasi_handle(h, kind)->u.p3;
}

static Waitable *waitable_new(int kind) {
  Waitable *w = calloc(1, sizeof *w);
  if (!w) trap("out of memory in a WASI component");
  w->handle = tsi_wasi_handle_new(kind);
  w->kind = kind;
  tsi_wasi_handle_at(w->handle)->u.p3 = w;
  return w;
}

static int is_waitable_kind(int kind) {
  switch (kind) {
    case TSI_WASI_H_SUBTASK: case TSI_WASI_H_STREAM_R: case TSI_WASI_H_STREAM_W:
    case TSI_WASI_H_FUTURE_R: case TSI_WASI_H_FUTURE_W:
      return 1;
    default: return 0;
  }
}

static Waitable *any_waitable(int32_t h) {
  int kind = tsi_wasi_handle_kind(h);
  if (!is_waitable_kind(kind)) ts_wasm_trap("a waitable handle nothing owns");
  return tsi_wasi_handle_at(h)->u.p3;
}

static WSet *wset(int32_t h) {
  return tsi_wasi_handle(h, TSI_WASI_H_WSET)->u.p3;
}

static void wset_remove(WSet *s, int32_t h) {
  for (int i = 0; i < s->n; i++) {
    if (s->members[i] == h) {
      s->members[i] = s->members[--s->n];
      return;
    }
  }
}

static void waitable_join(Waitable *w, int32_t set) {
  if (w->wset) wset_remove(wset(w->wset), w->handle);
  w->wset = set;
  if (!set) return;
  WSet *s = wset(set);
  if (s->n == s->cap) {
    s->cap = s->cap ? s->cap * 2 : 8;
    s->members = realloc(s->members, (size_t)s->cap * sizeof *s->members);
    if (!s->members) trap("out of memory in a WASI component");
  }
  s->members[s->n++] = w->handle;
}

static void waitable_free(Waitable *w) {
  if (w->wset) wset_remove(wset(w->wset), w->handle);
  tsi_wasi_handle_free(w->handle);
  free(w);
}

static void set_event(Waitable *w, int32_t code, int32_t payload) {
  w->has_event = 1;
  w->ev_code = code;
  w->ev_payload = payload;
  w->op = OP_NONE;
}

// --------------------------------------------------------------- waiting

// Whether a waitable's host operation is ready now, what to poll where it
// is not, and how long the nearest deadline leaves.
static int op_probe(Waitable *w, struct pollfd *pfd, int64_t *wait_ns) {
  switch (w->op) {
    case OP_TIMER: {
      int64_t now = tsi_wasi_now(CLOCK_MONOTONIC);
      if (now >= w->deadline) return 1;
      int64_t left = w->deadline - now;
      if (*wait_ns < 0 || left < *wait_ns) *wait_ns = left;
      return 0;
    }
    case OP_FD:
      pfd->fd = w->fd;
      pfd->events = w->events;
      return -1;
    default: return 0;
  }
}

// Makes progress on these waitables until one has an event, or answers
// without waiting where `block` is off. Every waitable with a host
// operation is polled together, and the ready ones complete.
static void make_progress(Waitable **ws, int n, int block) {
  struct pollfd *pfds = malloc((size_t)(n > 0 ? n : 1) * sizeof *pfds);
  int *slot = malloc((size_t)(n > 0 ? n : 1) * sizeof *slot);
  if (!pfds || !slot) trap("out of memory polling");
  for (;;) {
    int any_event = 0;
    int npfd = 0;
    int64_t wait_ns = -1;
    int can_progress = 0;
    for (int i = 0; i < n; i++) {
      Waitable *w = ws[i];
      if (w->has_event) {
        any_event = 1;
        continue;
      }
      if (w->op == OP_NONE) continue;
      // A call that finishes once the guest has done something only it
      // does is ready now or has nothing to wait for: a wait on it alone
      // is a wait on this instance, which the trap below says.
      if (w->op == OP_READY) {
        if (w->ready(w->ctx)) {
          w->complete(w);
          any_event |= w->has_event;
        }
        continue;
      }
      can_progress = 1;
      pfds[npfd].fd = -1;
      pfds[npfd].events = 0;
      pfds[npfd].revents = 0;
      int now = op_probe(w, &pfds[npfd], &wait_ns);
      if (now == 1) {
        w->complete(w);
        any_event |= w->has_event;
      } else if (now == -1) {
        slot[npfd++] = i;
      }
    }
    if (any_event || !block) {
      if (npfd) {
        // A descriptor that is ready now completes even where nothing
        // asked to wait, so a poll sees what a wait would have.
        int got;
        while ((got = poll(pfds, (nfds_t)npfd, 0)) < 0 && errno == EINTR) {}
        if (got > 0) {
          for (int k = 0; k < npfd; k++) {
            if (pfds[k].revents) ws[slot[k]]->complete(ws[slot[k]]);
          }
        }
      }
      break;
    }
    if (!can_progress) {
      free(pfds);
      free(slot);
      ts_wasm_trap("a wait on nothing the host can finish: every waitable in the set is waiting on this instance");
    }
    int ms;
    if (wait_ns < 0) {
      ms = -1;
    } else {
      // Rounded up, because a whole-millisecond wait truncated to zero
      // spins.
      int64_t up = (wait_ns + 999999) / 1000000;
      ms = up > 2147483647 ? 2147483647 : (int)up;
    }
    if (npfd) {
      int got;
      while ((got = poll(pfds, (nfds_t)npfd, ms)) < 0 && errno == EINTR) {}
      if (got > 0) {
        for (int k = 0; k < npfd; k++) {
          if (pfds[k].revents) ws[slot[k]]->complete(ws[slot[k]]);
        }
      }
    } else if (ms > 0) {
      struct timespec ts = { (time_t)(ms / 1000), (long)(ms % 1000) * 1000000 };
      while (nanosleep(&ts, &ts) != 0 && errno == EINTR) {}
    }
  }
  free(pfds);
  free(slot);
}

// Waits on one waitable until it has an event.
static void block_on(Waitable *w) {
  if (w->wset) ts_wasm_trap("a synchronous wait on a waitable that a waitable set also waits on");
  w->has_sync_waiter = 1;
  make_progress(&w, 1, 1);
  w->has_sync_waiter = 0;
  if (!w->has_event) ts_wasm_trap("a wait on nothing the host can finish");
}

// The event a waitable delivers, written into the guest's two words.
static int32_t deliver(TsWasmMemory *m, int32_t ptr, Waitable *w) {
  char *p = tsi_wasi_area(m, ptr, 8);
  tsi_wasi_put_u32(p, (uint32_t)w->handle);
  tsi_wasi_put_u32(p + 4, (uint32_t)w->ev_payload);
  int32_t code = w->ev_code;
  w->has_event = 0;
  if (w->kind == TSI_WASI_H_SUBTASK) w->resolve_delivered = 1;
  return code;
}

static int32_t set_wait(TsWasmMemory *m, int32_t set, int32_t ptr, int block) {
  WSet *s = wset(set);
  s->waiting++;
  Waitable **ws = malloc((size_t)(s->n > 0 ? s->n : 1) * sizeof *ws);
  if (!ws) trap("out of memory polling");
  int n = s->n;
  for (int i = 0; i < n; i++) ws[i] = any_waitable(s->members[i]);
  make_progress(ws, n, block);
  s->waiting--;
  int32_t code = EV_NONE;
  for (int i = 0; i < n; i++) {
    if (ws[i]->has_event) {
      code = deliver(m, ptr, ws[i]);
      break;
    }
  }
  free(ws);
  if (block && code == EV_NONE) ts_wasm_trap("a wait that ended with no event");
  return code;
}

int32_t ts_wasi3_waitable_set_new(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  WSet *s = calloc(1, sizeof *s);
  if (!s) trap("out of memory in a WASI component");
  int32_t h = tsi_wasi_handle_new(TSI_WASI_H_WSET);
  tsi_wasi_handle_at(h)->u.p3 = s;
  return h;
}

int32_t ts_wasi3_waitable_set_wait(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t set, int32_t ptr) {
  (void)realloc_fn;
  return set_wait(m, set, ptr, 1);
}

int32_t ts_wasi3_waitable_set_poll(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t set, int32_t ptr) {
  (void)realloc_fn;
  return set_wait(m, set, ptr, 0);
}

void ts_wasi3_waitable_set_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t set) {
  (void)m;
  (void)realloc_fn;
  WSet *s = wset(set);
  if (s->n > 0) ts_wasm_trap("a waitable set dropped with waitables still in it");
  if (s->waiting > 0) ts_wasm_trap("a waitable set dropped while it is waited on");
  free(s->members);
  free(s);
  tsi_wasi_handle_free(set);
}

void ts_wasi3_waitable_join(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t w, int32_t set) {
  (void)m;
  (void)realloc_fn;
  Waitable *x = any_waitable(w);
  if (x->has_sync_waiter) ts_wasm_trap("a waitable joined to a set while a call waits on it");
  if (set) wset(set);
  waitable_join(x, set);
}

// -------------------------------------------------------------- subtasks

// A call of an `async func` that could not finish now: a subtask carrying
// the operation, answered as `STARTED` with its index.
static int32_t subtask_pending(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t retptr, void (*complete)(Waitable *)) {
  Waitable *w = waitable_new(TSI_WASI_H_SUBTASK);
  w->state = ST_STARTED;
  w->mem = m;
  w->realloc_fn = realloc_fn;
  w->retptr = retptr;
  w->complete = complete;
  return ST_STARTED | (w->handle << 4);
}

static void subtask_returned(Waitable *w) {
  w->state = ST_RETURNED;
  set_event(w, EV_SUBTASK, ST_RETURNED);
}

int32_t ts_wasi3_subtask_cancel(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t is_async, int32_t h) {
  (void)m;
  (void)realloc_fn;
  (void)is_async;
  Waitable *w = wt(h, TSI_WASI_H_SUBTASK);
  if (w->resolve_delivered) ts_wasm_trap("`subtask.cancel` of a subtask that already returned");
  if (w->wset) ts_wasm_trap("`subtask.cancel` of a subtask a waitable set waits on");
  if (w->state == ST_STARTED) {
    // The host's own operations all stop where they stand, so
    // cancellation is immediate and nothing was returned.
    w->state = ST_CANCELLED_BEFORE_RETURNED;
    set_event(w, EV_SUBTASK, w->state);
  }
  w->has_event = 0;
  w->resolve_delivered = 1;
  return w->state;
}

void ts_wasi3_subtask_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  Waitable *w = wt(h, TSI_WASI_H_SUBTASK);
  if (!w->resolve_delivered) ts_wasm_trap("`subtask.drop` before the subtask's return was delivered");
  waitable_free(w);
}

// A synchronous lowering of an `async func`: what the helper answered is a
// status, and a call that has not returned is waited out here, its result
// landing where the guest asked for it before the call returns.
void ts_wasi3_block(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t status) {
  (void)m;
  (void)realloc_fn;
  if ((status & 0xf) == ST_RETURNED) return;
  Waitable *w = wt(status >> 4, TSI_WASI_H_SUBTASK);
  block_on(w);
  w->has_event = 0;
  w->resolve_delivered = 1;
  waitable_free(w);
}

void *ts_wasi3_args(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ptr, int32_t size) {
  (void)realloc_fn;
  return tsi_wasi_area(m, ptr, size);
}

void ts_wasi3_store(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ptr, int64_t v, int32_t width) {
  (void)realloc_fn;
  char *p = tsi_wasi_area(m, ptr, width);
  switch (width) {
    case 1: p[0] = (char)v; break;
    case 2: tsi_wasi_put_u16(p, (uint16_t)v); break;
    case 4: tsi_wasi_put_u32(p, (uint32_t)v); break;
    default: tsi_wasi_put_u64(p, (uint64_t)v); break;
  }
}

// ------------------------------------------------------- the task's state

// What the task an async-lifted export runs returned through
// `task.return`, for the host that called it.
static struct {
  int returned;
  int n;
  int64_t vals[16];
} task;

int32_t ts_wasi3_context_get(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t i) {
  (void)m;
  (void)realloc_fn;
  return tsi_wasi_context()[i & 1];
}

void ts_wasi3_context_set(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t i, int32_t v) {
  (void)m;
  (void)realloc_fn;
  tsi_wasi_context()[i & 1] = v;
}

// A call of an export from the host starts a task on a thread of its own,
// whose context slots begin at zero, and what the caller's slots held is
// there again once the task and its `post-return` are done.
static _Thread_local int32_t entered[2];

void ts_wasi3_task_enter(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  int32_t *ctx = tsi_wasi_context();
  entered[0] = ctx[0];
  entered[1] = ctx[1];
  ctx[0] = 0;
  ctx[1] = 0;
}

void ts_wasi3_task_leave(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  int32_t *ctx = tsi_wasi_context();
  ctx[0] = entered[0];
  ctx[1] = entered[1];
}

static int32_t backpressure;

void ts_wasi3_backpressure_inc(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  if (++backpressure == 0x10000) ts_wasm_trap("backpressure raised past what a component may hold");
}

void ts_wasi3_backpressure_dec(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  if (backpressure-- == 0) ts_wasm_trap("backpressure lowered below zero");
}

void ts_wasi3_task_return(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t n, void *vals) {
  (void)m;
  (void)realloc_fn;
  if (task.returned) ts_wasm_trap("`task.return` called twice");
  if (n < 0 || n > 16) ts_wasm_trap("`task.return` with more flat values than a result has");
  task.returned = 1;
  task.n = n;
  if (n) memcpy(task.vals, vals, (size_t)n * sizeof(int64_t));
}

void ts_wasi3_task_cancel(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  // Nothing here ever asks a task to cancel, so no task may confirm it.
  ts_wasm_trap("`task.cancel` without a cancellation delivered");
}

int32_t ts_wasi3_thread_yield(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return 0;
}

// The event loop of an `async callback` lift, one turn: what the export's
// last code asked for, answered as the next event and its payload.
int32_t ts_wasi3_callback_event(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t packed, void *out) {
  (void)realloc_fn;
  int32_t code = packed & 0xf;
  int32_t set = packed >> 4;
  int32_t *words = out;
  words[0] = 0;
  words[1] = 0;
  switch (code) {
    case CB_YIELD: return EV_NONE;
    case CB_WAIT: {
      WSet *s = wset(set);
      s->waiting++;
      Waitable **ws = malloc((size_t)(s->n > 0 ? s->n : 1) * sizeof *ws);
      if (!ws) trap("out of memory polling");
      int n = s->n;
      for (int i = 0; i < n; i++) ws[i] = any_waitable(s->members[i]);
      make_progress(ws, n, 1);
      s->waiting--;
      int32_t ev = EV_NONE;
      for (int i = 0; i < n; i++) {
        if (ws[i]->has_event) {
          words[0] = ws[i]->handle;
          words[1] = ws[i]->ev_payload;
          ev = ws[i]->ev_code;
          ws[i]->has_event = 0;
          if (ws[i]->kind == TSI_WASI_H_SUBTASK) ws[i]->resolve_delivered = 1;
          break;
        }
      }
      free(ws);
      (void)m;
      return ev;
    }
    default: ts_wasm_trap("an async callback answering a code the ABI does not have");
  }
}

int32_t ts_wasi3_task_result(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  if (!task.returned) ts_wasm_trap("an async export that finished without `task.return`");
  task.returned = 0;
  return task.n ? (int32_t)task.vals[0] : 0;
}

// -------------------------------------------------------- error contexts

int32_t ts_wasi3_error_context_new(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ptr, int32_t len) {
  (void)realloc_fn;
  const char *text = tsi_wasi_area(m, ptr, len);
  char *copy = malloc((size_t)len + 1);
  if (!copy) trap("out of memory in a WASI component");
  memcpy(copy, text, (size_t)len);
  copy[len] = 0;
  int32_t h = tsi_wasi_handle_new(TSI_WASI_H_ERRCTX);
  tsi_wasi_handle_at(h)->u.p3 = copy;
  return h;
}

void ts_wasi3_error_context_debug_message(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ptr) {
  const char *text = tsi_wasi_handle(h, TSI_WASI_H_ERRCTX)->u.p3;
  tsi_wasi_put_str(m, realloc_fn, ptr, text);
}

void ts_wasi3_error_context_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  free(tsi_wasi_handle(h, TSI_WASI_H_ERRCTX)->u.p3);
  tsi_wasi_handle_free(h);
}

// ------------------------------------------------------ streams, futures
//
// A stream has two ends and a shared middle. A guest reading and a guest
// writing rendezvous in the middle, which copies between their buffers; a
// host-owned end produces into the guest's buffer or consumes from it as
// the descriptor allows, and records what it waits on where it cannot.

static Shared *shared_new(int is_future) {
  Shared *s = calloc(1, sizeof *s);
  if (!s) trap("out of memory in a WASI component");
  s->is_future = is_future;
  return s;
}

// A stream or future is gone once neither end is held: the guest's ends
// once dropped, the host's once the host is done with them.
static void shared_release(Shared *s) {
  int reader_gone = s->r_dropped || s->host_side == HOST_READS;
  int writer_gone = s->w_dropped || s->host_side == HOST_WRITES;
  if (!reader_gone || !writer_gone || s->host_holds) return;
  free(s->mem_bytes);
  free(s->sink);
  if (s->done) s->done->shared->over = NULL;
  if (s->over) s->over->done = NULL;
  if (s->producer == PR_DIRENT && s->dir) closedir(s->dir);
  if (s->listen) tsi_wasi_sock_unref(s->listen);
  if (s->stream.sock) tsi_wasi_sock_unref(s->stream.sock);
  if (s->stream.owns && s->stream.fd >= 0) close(s->stream.fd);
  free(s);
}

static Waitable *end_new(Shared *sh, int kind, int is_write) {
  Waitable *w = waitable_new(kind);
  w->shared = sh;
  w->is_write = is_write;
  w->copy_state = COPY_IDLE;
  if (is_write) sh->writer = w;
  else sh->reader = w;
  return w;
}

// A stream or future whose readable end is the guest's and whose writable
// end is the host's: what a host function answers.
static int32_t host_readable(Shared *sh, int is_future) {
  sh->host_side = HOST_WRITES;
  Waitable *r = end_new(sh, is_future ? TSI_WASI_H_FUTURE_R : TSI_WASI_H_STREAM_R, 0);
  return r->handle;
}

// A future of `result<_, error-code>` the host resolves when a stream it
// owns an end of is over.
static int32_t done_future(Shared *over, int err_kind) {
  Shared *f = shared_new(1);
  f->done_kind = err_kind;
  f->over = over;
  int32_t h = host_readable(f, 1);
  over->done = f->reader;
  over->done_kind = err_kind;
  return h;
}

static void write_done(TsWasmMemory *m, int32_t ptr, Shared *f, int done_kind);
static void copy_done(Waitable *e, int32_t result);

static void resolve(Shared *f, int failed, int32_t code) {
  if (!f || f->resolved) return;
  f->resolved = 1;
  f->failed = failed;
  f->code = code;
  // A guest already waiting on the future gets its value now.
  Waitable *r = f->reader;
  if (r && r->copy_state == COPY_COPYING && !r->has_event) {
    write_done(r->mem, r->buf_ptr, f, f->done_kind);
    r->progress = 1;
    copy_done(r, CR_COMPLETED);
  }
}

// The stream a host end belongs to is over: the future beside it settles.
static void stream_over(Shared *s, int failed, int32_t code) {
  s->closed = 1;
  if (s->done) resolve(s->done->shared, failed, code);
}

// The payload of a `result<_, error-code>` a future answers, in the layout
// of the interface's own error type: two bytes for `wasi:cli`'s enum,
// twenty for the filesystem's and the sockets' variants, whose last case
// carries an `option<string>` this host never fills, and forty for
// `wasi:http`'s, whose error sits at eight because one of its payloads is
// a `u64`. The same forty bytes are `result<option<trailers>, error-code>`
// with no trailers, so a body's trailers future is written by this too.
static void write_done(TsWasmMemory *m, int32_t ptr, Shared *f, int done_kind) {
  int32_t size = done_kind == ERR_CLI ? 2 : done_kind == ERR_HTTP ? 40 : 20;
  char *p = tsi_wasi_area(m, ptr, size);
  memset(p, 0, (size_t)size);
  if (!f->failed) return;
  p[0] = 1;
  if (done_kind == ERR_CLI) p[1] = (char)f->code;
  else if (done_kind == ERR_HTTP) p[8] = (char)f->code;
  else p[4] = (char)f->code;
}

// The bytes a guest buffer of `n` elements spans.
static char *guest_buffer(TsWasmMemory *m, int32_t ptr, int32_t n, int32_t elem_size, int kind) {
  int64_t bytes = (int64_t)n * elem_size;
  if (n > 0 && (ptr % KIND_ALIGN(kind)) != 0) ts_wasm_trap("a stream buffer not aligned to its element");
  return tsi_wasi_area(m, ptr, bytes);
}

static int32_t packed(int32_t result, int32_t progress) {
  return result | (progress << 4);
}

// The event an end delivers when its copy is done, and the state it leaves
// the end in: dropped is final, anything else is idle again.
static void copy_done(Waitable *e, int32_t result) {
  e->copy_state = result == CR_DROPPED ? COPY_DONE : COPY_IDLE;
  int32_t code;
  if (e->shared->is_future) {
    code = e->is_write ? EV_FUTURE_WRITE : EV_FUTURE_READ;
    if (result == CR_COMPLETED) e->copy_state = COPY_DONE;
    set_event(e, code, result);
  } else {
    code = e->is_write ? EV_STREAM_WRITE : EV_STREAM_READ;
    set_event(e, code, packed(result, e->progress));
  }
}

// A guest end waiting to rendezvous, told the other end made a copy: its
// buffer is reclaimed and its event carries what was copied so far.
static void notify_copy(Waitable *e) {
  copy_done(e, CR_COMPLETED);
}

// Between two guest buffers: up to `n` elements from the writer's memory
// into the reader's. An element with pointers in it only means the same
// thing in the memory it was written in.
static int32_t copy_between(Waitable *r, Waitable *w, int32_t n) {
  int32_t left_r = r->buf_len - r->progress;
  int32_t left_w = w->buf_len - w->progress;
  if (n > left_r) n = left_r;
  if (n > left_w) n = left_w;
  if (n <= 0) return 0;
  if ((r->elem_kind & KIND_POINTERS) && r->mem != w->mem) {
    ts_wasm_trap("a stream of strings or lists between two instances, which this host does not relower");
  }
  // What the canonical ABI forbids for now, and wasmtime refuses the same
  // way: a value that is not a number copied between two ends of one
  // instance, whose lowering could alias the memory it is lifted from.
  if (!(r->elem_kind & KIND_NUMBER) && r->mem == w->mem) {
    ts_wasm_trap("a stream or future of a type that is not a number between two ends of one instance, which the canonical ABI forbids");
  }
  int32_t size = r->elem_size;
  char *dst = tsi_wasi_area(r->mem, r->buf_ptr + r->progress * size, (int64_t)n * size);
  const char *src = tsi_wasi_area(w->mem, w->buf_ptr + w->progress * size, (int64_t)n * size);
  memcpy(dst, src, (size_t)n * (size_t)size);
  r->progress += n;
  w->progress += n;
  return n;
}

static int pending_copy(Waitable *e) {
  return e && e->copy_state == COPY_COPYING && !e->has_event;
}

// ---------------------------------------------------- the host's side

static void bytes_read_complete(Waitable *r);
static void bytes_write_complete(Waitable *w);
static void mem_read_complete(Waitable *r);
static void sink_write_complete(Waitable *w);
static void dirent_complete(Waitable *r);
static void accept_complete(Waitable *r);

// Reads what the host produces into the guest's buffer: as many bytes as
// one read gives, or whatever entries and connections are waiting. Sets
// the end's event, or leaves it copying with what it waits on recorded.
static void produce(Waitable *r) {
  Shared *s = r->shared;
  if (s->closed) {
    copy_done(r, CR_DROPPED);
    return;
  }
  switch (s->producer) {
    case PR_BYTES: bytes_read_complete(r); break;
    case PR_DIRENT: dirent_complete(r); break;
    case PR_ACCEPT: accept_complete(r); break;
    case PR_MEM: mem_read_complete(r); break;
    default:
      stream_over(s, 0, 0);
      copy_done(r, CR_DROPPED);
      break;
  }
}

static void bytes_read_complete(Waitable *r) {
  Shared *s = r->shared;
  int32_t want = r->buf_len - r->progress;
  if (want == 0) {
    // A zero-length read asks whether anything is there: it completes
    // once the descriptor is readable.
    if (s->stream.positional || tsi_wasi_fd_ready(s->stream.fd, POLLIN, 0)) {
      copy_done(r, CR_COMPLETED);
    } else {
      r->op = OP_FD;
      r->fd = s->stream.fd;
      r->events = POLLIN;
      r->complete = bytes_read_complete;
    }
    return;
  }
  char *dst = tsi_wasi_area(r->mem, r->buf_ptr + r->progress, want);
  int err = 0;
  int64_t got = tsi_wasi_stream_read(&s->stream, dst, want, 0, &err);
  if (got > 0) {
    r->progress += (int32_t)got;
    copy_done(r, CR_COMPLETED);
    return;
  }
  if (got == 0) {
    r->op = OP_FD;
    r->fd = s->stream.fd;
    r->events = POLLIN;
    r->complete = bytes_read_complete;
    return;
  }
  if (got == -1) stream_over(s, 0, 0);
  else stream_over(s, 1, s->done_kind == ERR_NET ? tsi_wasi_net_code(err) : fs3(err));
  copy_done(r, CR_DROPPED);
}

// Writes what the guest wrote to the host's descriptor: as much as the
// descriptor takes now, the rest when it is writable again.
static void bytes_write_complete(Waitable *w) {
  Shared *s = w->shared;
  if (s->closed) {
    copy_done(w, CR_DROPPED);
    return;
  }
  if (s->sink_on) {
    sink_write_complete(w);
    return;
  }
  for (;;) {
    int32_t left = w->buf_len - w->progress;
    if (left == 0) {
      copy_done(w, CR_COMPLETED);
      return;
    }
    const char *src = tsi_wasi_area(w->mem, w->buf_ptr + w->progress, left);
    if (s->stream.fd == 1 || s->stream.fd == 2) tsi_log_flush();
    int64_t put = tsi_wasi_stream_write_some(&s->stream, src, left);
    if (put > 0) {
      w->progress += (int32_t)put;
      continue;
    }
    if (put == 0) {
      if (w->progress > 0) {
        // Something went: the guest hears how much, and writes the rest
        // when it likes.
        copy_done(w, CR_COMPLETED);
        return;
      }
      w->op = OP_FD;
      w->fd = s->stream.fd;
      w->events = POLLOUT;
      w->complete = bytes_write_complete;
      return;
    }
    int e = (int)-put;
    int32_t code = s->done_kind == ERR_NET ? tsi_wasi_net_code(e)
                 : s->done_kind == ERR_CLI ? (e == EPIPE ? 2 : 0)
                 : fs3(e);
    stream_over(s, 1, code);
    copy_done(w, CR_DROPPED);
    return;
  }
}

// A `directory-entry` is twenty-four bytes: the type, a variant whose
// `other` case carries an `option<string>` this host leaves empty, and the
// name. The two entries a directory names itself by are left out, as
// wasmtime leaves them out; the guest's libc puts them back.
static void dirent_complete(Waitable *r) {
  Shared *s = r->shared;
  while (r->progress < r->buf_len) {
    errno = 0;
    struct dirent *e = readdir(s->dir);
    if (!e) {
      if (errno) {
        stream_over(s, 1, fs3(errno));
        copy_done(r, r->progress ? CR_COMPLETED : CR_DROPPED);
        return;
      }
      if (r->progress == 0) {
        stream_over(s, 0, 0);
        copy_done(r, CR_DROPPED);
        return;
      }
      break;
    }
    if (strcmp(e->d_name, ".") == 0 || strcmp(e->d_name, "..") == 0) continue;
    int t = 0;
#ifdef DT_REG
    switch (e->d_type) {
      case DT_BLK: t = 1; break;
      case DT_CHR: t = 2; break;
      case DT_DIR: t = 3; break;
      case DT_FIFO: t = 4; break;
      case DT_LNK: t = 5; break;
      case DT_REG: t = 6; break;
      case DT_SOCK: t = 7; break;
      default: t = 0; break;
    }
#endif
    if (t == 0) {
      struct stat st;
      if (fstatat(dirfd(s->dir), e->d_name, &st, AT_SYMLINK_NOFOLLOW) == 0) t = tsi_wasi_fs_type(st.st_mode);
    }
    char name[256];
    size_t nl = strlen(e->d_name);
    if (nl >= sizeof name) nl = sizeof name - 1;
    memcpy(name, e->d_name, nl);
    name[nl] = 0;
    int32_t at = r->buf_ptr + r->progress * 24;
    tsi_wasi_put_bytes(r->mem, r->realloc_fn, at + 16, name, (int64_t)nl);
    char *p = tsi_wasi_area(r->mem, at, 16);
    memset(p, 0, 16);
    // 0.3 numbers the kinds from block-device, with `other` last.
    p[0] = (char)(t == 0 ? 7 : t - 1);
    r->progress++;
  }
  copy_done(r, CR_COMPLETED);
}

// A `stream<tcp-socket>` off a listening socket: each element is the
// handle of a connection.
static void accept_complete(Waitable *r) {
  Shared *s = r->shared;
  while (r->progress < r->buf_len) {
    TsWasiSock *c = NULL;
    int32_t e = tsi_wasi_sock_accept(s->listen, &c);
    if (e == TSI_WASI_NET_WOULD_BLOCK) {
      if (r->progress > 0) break;
      r->op = OP_FD;
      r->fd = s->listen->fd;
      r->events = POLLIN;
      r->complete = accept_complete;
      return;
    }
    if (e) {
      // A connection that failed before it was accepted is the next one's
      // business, not the stream's.
      if (e == 16) continue;
      stream_over(s, 1, e);
      copy_done(r, r->progress ? CR_COMPLETED : CR_DROPPED);
      return;
    }
    int32_t h = tsi_wasi_handle_new(TSI_WASI_H_TCP);
    tsi_wasi_handle_at(h)->u.sock = c;
    tsi_wasi_put_u32(tsi_wasi_area(r->mem, r->buf_ptr + r->progress * 4, 4), (uint32_t)h);
    r->progress++;
  }
  copy_done(r, CR_COMPLETED);
}

// The host has read what the guest wrote into a stream it consumes, and
// the guest dropped its end: the stream is over, and the future beside it
// says it went well unless a write already said otherwise. Over a socket
// that is the end of the guest's writing, which the peer is told, as
// wasmtime tells it.
static void consumed_all(Shared *s) {
  if (!s->closed) stream_over(s, 0, 0);
  if (s->stream.sock) tsi_wasi_sock_shutdown(s->stream.sock, 1);
}

// --------------------------------------------------------- the built-ins

static int32_t stream_or_future_new(int is_future, int32_t size, int32_t kind, int64_t *out) {
  Shared *sh = shared_new(is_future);
  Waitable *r = end_new(sh, is_future ? TSI_WASI_H_FUTURE_R : TSI_WASI_H_STREAM_R, 0);
  Waitable *w = end_new(sh, is_future ? TSI_WASI_H_FUTURE_W : TSI_WASI_H_STREAM_W, 1);
  r->elem_size = size;
  r->elem_kind = kind;
  w->elem_size = size;
  w->elem_kind = kind;
  *out = (int64_t)(uint32_t)r->handle | ((int64_t)w->handle << 32);
  return 0;
}

int64_t ts_wasi3_stream_new(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t size, int32_t kind) {
  (void)m;
  (void)realloc_fn;
  int64_t out = 0;
  stream_or_future_new(0, size, kind, &out);
  return out;
}

int64_t ts_wasi3_future_new(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t size, int32_t kind) {
  (void)m;
  (void)realloc_fn;
  int64_t out = 0;
  stream_or_future_new(1, size, kind, &out);
  return out;
}

// The checks every copy starts with, and the buffer it is handed.
static Waitable *copy_begin(TsWasmMemory *m, TsWasiRealloc realloc_fn, int kind, int32_t size, int32_t ekind, int32_t is_async, int32_t h, int32_t ptr, int32_t n) {
  Waitable *e = wt(h, kind);
  if (e->copy_state != COPY_IDLE) ts_wasm_trap("a read or write on a stream end with a copy in progress");
  if (e->wset && !is_async) ts_wasm_trap("a synchronous copy on a stream end a waitable set waits on");
  if (n < 0 || n > (1 << 28) - 1) ts_wasm_trap("a stream buffer longer than the ABI allows");
  guest_buffer(m, ptr, n, size, ekind);
  e->mem = m;
  e->realloc_fn = realloc_fn;
  e->buf_ptr = ptr;
  e->buf_len = n;
  e->progress = 0;
  e->elem_size = size;
  e->elem_kind = ekind;
  e->copy_state = COPY_COPYING;
  e->op = OP_NONE;
  return e;
}

// What a copy answers: its event now, `BLOCKED` where the caller may wait
// later, and a synchronous wait where it may not.
static int32_t copy_finish(Waitable *e, int32_t is_async) {
  if (!e->has_event) {
    if (is_async) return BLOCKED;
    if (e->op == OP_NONE) ts_wasm_trap("a synchronous copy on a stream this instance is the other end of");
    block_on(e);
  }
  e->has_event = 0;
  return e->ev_payload;
}

int32_t ts_wasi3_stream_read(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t size, int32_t kind, int32_t is_async, int32_t h, int32_t ptr, int32_t n) {
  Waitable *r = copy_begin(m, realloc_fn, TSI_WASI_H_STREAM_R, size, kind, is_async, h, ptr, n);
  Shared *s = r->shared;
  if (s->host_side == HOST_WRITES) {
    produce(r);
  } else if (s->w_dropped) {
    copy_done(r, CR_DROPPED);
  } else if (pending_copy(s->writer)) {
    Waitable *w = s->writer;
    if (w->buf_len - w->progress > 0) {
      if (n > 0) {
        copy_between(r, w, n);
        notify_copy(w);
      }
      copy_done(r, CR_COMPLETED);
    } else {
      // A zero-length write completes when a read arrives, and the read
      // stays for a write that carries something.
      notify_copy(w);
    }
  }
  return copy_finish(r, is_async);
}

int32_t ts_wasi3_stream_write(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t size, int32_t kind, int32_t is_async, int32_t h, int32_t ptr, int32_t n) {
  Waitable *w = copy_begin(m, realloc_fn, TSI_WASI_H_STREAM_W, size, kind, is_async, h, ptr, n);
  Shared *s = w->shared;
  if (s->host_side == HOST_READS) {
    if (s->closed) copy_done(w, CR_DROPPED);
    else bytes_write_complete(w);
  } else if (s->r_dropped) {
    copy_done(w, CR_DROPPED);
  } else if (pending_copy(s->reader)) {
    Waitable *r = s->reader;
    if (r->buf_len - r->progress > 0) {
      if (n > 0) {
        copy_between(r, w, n);
        notify_copy(r);
      }
      copy_done(w, CR_COMPLETED);
    } else if (n == 0) {
      copy_done(w, CR_COMPLETED);
    } else {
      notify_copy(r);
    }
  }
  return copy_finish(w, is_async);
}

int32_t ts_wasi3_future_read(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t size, int32_t kind, int32_t is_async, int32_t h, int32_t ptr) {
  Waitable *r = copy_begin(m, realloc_fn, TSI_WASI_H_FUTURE_R, size, kind, is_async, h, ptr, 1);
  Shared *s = r->shared;
  if (s->host_side == HOST_WRITES) {
    if (s->resolved) {
      write_done(m, ptr, s, s->done_kind);
      r->progress = 1;
      copy_done(r, CR_COMPLETED);
    } else {
      // The host settles this future when the stream beside it is over,
      // which is the guest's own doing, so there is nothing to poll.
      r->op = OP_NONE;
    }
  } else if (pending_copy(s->writer)) {
    Waitable *w = s->writer;
    copy_between(r, w, 1);
    copy_done(w, CR_COMPLETED);
    copy_done(r, CR_COMPLETED);
  }
  return copy_finish(r, is_async);
}

int32_t ts_wasi3_future_write(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t size, int32_t kind, int32_t is_async, int32_t h, int32_t ptr) {
  Waitable *w = copy_begin(m, realloc_fn, TSI_WASI_H_FUTURE_W, size, kind, is_async, h, ptr, 1);
  Shared *s = w->shared;
  if (s->host_side == HOST_READS) {
    // The host reads it here and now, from the guest's buffer.
    s->resolved = 1;
    if (s->on_value) s->on_value(tsi_wasi_area(w->mem, w->buf_ptr, w->elem_size), w->elem_size);
    copy_done(w, CR_COMPLETED);
  } else if (s->r_dropped) {
    copy_done(w, CR_DROPPED);
  } else if (pending_copy(s->reader)) {
    Waitable *r = s->reader;
    copy_between(r, w, 1);
    copy_done(r, CR_COMPLETED);
    copy_done(w, CR_COMPLETED);
  }
  return copy_finish(w, is_async);
}

static int32_t cancel_copy(int kind, int32_t is_async, int32_t h) {
  Waitable *e = wt(h, kind);
  if (e->copy_state != COPY_COPYING || e->has_sync_waiter) ts_wasm_trap("a cancel of a stream end with no copy in progress");
  if (e->wset && !is_async) ts_wasm_trap("a synchronous cancel on a stream end a waitable set waits on");
  e->copy_state = COPY_CANCELLING;
  if (!e->has_event) {
    // The host's operations stop where they stand and the guest's buffer is
    // its own again, so a cancel never waits.
    e->op = OP_NONE;
    e->copy_state = COPY_IDLE;
    if (e->shared->is_future) {
      set_event(e, e->is_write ? EV_FUTURE_WRITE : EV_FUTURE_READ, CR_CANCELLED);
    } else {
      set_event(e, e->is_write ? EV_STREAM_WRITE : EV_STREAM_READ, packed(CR_CANCELLED, e->progress));
    }
  }
  e->has_event = 0;
  return e->ev_payload;
}

int32_t ts_wasi3_stream_cancel_read(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t is_async, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return cancel_copy(TSI_WASI_H_STREAM_R, is_async, h);
}

int32_t ts_wasi3_stream_cancel_write(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t is_async, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return cancel_copy(TSI_WASI_H_STREAM_W, is_async, h);
}

int32_t ts_wasi3_future_cancel_read(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t is_async, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return cancel_copy(TSI_WASI_H_FUTURE_R, is_async, h);
}

int32_t ts_wasi3_future_cancel_write(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t is_async, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return cancel_copy(TSI_WASI_H_FUTURE_W, is_async, h);
}

static void drop_end(int kind, int32_t h) {
  Waitable *e = wt(h, kind);
  if (e->copy_state == COPY_COPYING || e->copy_state == COPY_CANCELLING) ts_wasm_trap("a stream end dropped with a copy in progress");
  Shared *s = e->shared;
  if (s->is_future && e->is_write && e->copy_state != COPY_DONE) {
    ts_wasm_trap("a future's writable end dropped before a value was written");
  }
  if (e->is_write) {
    s->w_dropped = 1;
    s->writer = NULL;
    if (s->host_side == HOST_READS) consumed_all(s);
    if (pending_copy(s->reader)) copy_done(s->reader, CR_DROPPED);
  } else {
    s->r_dropped = 1;
    s->reader = NULL;
    if (s->host_side == HOST_WRITES) {
      // A stream dropped unread is over, and the future beside it says so: a
      // body's trailers, or the result of a descriptor's read-via-stream,
      // which wasi-libc waits on after a read of nothing and which waited
      // forever when only the end of the file settled it.
      stream_over(s, 0, 0);
      s->closed = 1;
      if (s->producer == PR_BYTES && s->stream.sock) tsi_wasi_sock_shutdown(s->stream.sock, 0);
    }
    if (pending_copy(s->writer)) copy_done(s->writer, CR_DROPPED);
  }
  waitable_free(e);
  shared_release(s);
}

void ts_wasi3_stream_drop_readable(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  drop_end(TSI_WASI_H_STREAM_R, h);
}

void ts_wasi3_stream_drop_writable(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  drop_end(TSI_WASI_H_STREAM_W, h);
}

void ts_wasi3_future_drop_readable(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  drop_end(TSI_WASI_H_FUTURE_R, h);
}

void ts_wasi3_future_drop_writable(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  drop_end(TSI_WASI_H_FUTURE_W, h);
}

// ------------------------------------------------------------- layouts
//
// A `result<T, error-code>` in 0.3 puts its discriminant at zero and the
// payload at the wider of `T`'s alignment and the error's, which is four:
// the filesystem's and the sockets' error codes are variants whose last
// case carries an `option<string>` this host never fills, so an error is
// its case byte at the payload offset and zeros after it. `wasi:cli`'s is a
// plain enum of three.

static void fail3(TsWasmMemory *m, int32_t ret, int32_t total, int32_t at, int32_t code) {
  char *p = tsi_wasi_area(m, ret, total);
  memset(p, 0, (size_t)total);
  p[0] = 1;
  p[at] = (char)code;
}

// A `result<_, error-code>` of the filesystem's or the sockets' kind:
// twenty bytes, the error at four.
static void unit3(TsWasmMemory *m, int32_t ret, int32_t code, int failed) {
  char *p = tsi_wasi_area(m, ret, 20);
  memset(p, 0, 20);
  if (failed) {
    p[0] = 1;
    p[4] = (char)code;
  }
}

// The filesystem's 0.3 `error-code` from the 0.2 numbering the host
// answers: 0.3 dropped `would-block`, which was second, so every case past
// `access` moves down one, and an `EAGAIN` becomes `in-progress`.
static int32_t fs3(int e) {
  int32_t c = tsi_wasi_fs_code(e);
  if (c == 1) return 9;
  return c >= 2 ? c - 1 : c;
}

static void fs_unit(TsWasmMemory *m, int32_t ret, int e) {
  unit3(m, ret, fs3(e), e != 0);
}

// The sockets' 0.3 `error-code` from the 0.2 numbering the host answers:
// what 0.3 dropped becomes `invalid-state` or `other`.
static int32_t net3(int32_t c) {
  static const int8_t map[21] = { 14, 0, 1, 2, 3, 4, 5, 5, 14, 5, 3, 6, 7, 8, 9, 11, 12, 13, 14, 14, 14 };
  return (c >= 0 && c < 21) ? map[c] : 14;
}

static void net_unit(TsWasmMemory *m, int32_t ret, int32_t code) {
  unit3(m, ret, net3(code), code != 0);
}

// `ip-name-lookup`'s own error code.
static int32_t lookup3(int32_t c) {
  switch (c) {
    case 1: return 0;
    case 3: return 1;
    case 18: return 2;
    case 19: return 3;
    case 20: return 4;
    default: return 5;
  }
}

// A `tuple<stream<T>, future<result<_, error-code>>>`: the two handles.
static void pair_write(TsWasmMemory *m, int32_t ret, int32_t stream, int32_t future) {
  char *p = tsi_wasi_area(m, ret, 8);
  tsi_wasi_put_u32(p, (uint32_t)stream);
  tsi_wasi_put_u32(p + 4, (uint32_t)future);
}

// A `descriptor-type` in 0.3 numbers the kinds from `block-device` and
// ends with `other`, where 0.2 began with `unknown`.
static int32_t fs_type3(mode_t mode) {
  int t = tsi_wasi_fs_type(mode);
  return t == 0 ? 7 : t - 1;
}

// A `descriptor-stat`, 104 bytes: the type at zero, a sixteen-byte variant,
// the link count at sixteen, the size at twenty-four and three optional
// instants at thirty-two, fifty-six and eighty.
static void stat3_write(char *s, const struct stat *st) {
  memset(s, 0, 104);
  s[0] = (char)fs_type3(st->st_mode);
  tsi_wasi_put_u64(s + 16, (uint64_t)st->st_nlink);
  tsi_wasi_put_u64(s + 24, (uint64_t)st->st_size);
#if defined(__APPLE__)
  struct timespec a = st->st_atimespec, mt = st->st_mtimespec, c = st->st_ctimespec;
#else
  struct timespec a = st->st_atim, mt = st->st_mtim, c = st->st_ctim;
#endif
  s[32] = 1;
  tsi_wasi_instant_write(s + 40, &a);
  s[56] = 1;
  tsi_wasi_instant_write(s + 64, &mt);
  s[80] = 1;
  tsi_wasi_instant_write(s + 88, &c);
}

// A stream the host writes bytes into off a descriptor, and the future
// beside it, handed to the guest as the pair `read-via-stream` answers.
static void reader_pair(TsWasmMemory *m, int32_t ret, int fd, int positional, int64_t pos, TsWasiSock *sock, int err_kind) {
  Shared *s = shared_new(0);
  s->producer = PR_BYTES;
  s->stream.fd = fd;
  s->stream.positional = positional;
  s->stream.pos = pos;
  s->stream.sock = sock;
  if (sock) tsi_wasi_sock_ref(sock);
  int32_t r = host_readable(s, 0);
  int32_t f = done_future(s, err_kind);
  pair_write(m, ret, r, f);
}

// A stream already over, and a future that says why.
static void failed_pair(TsWasmMemory *m, int32_t ret, int err_kind, int32_t code) {
  Shared *s = shared_new(0);
  s->producer = PR_NONE;
  s->closed = 1;
  int32_t r = host_readable(s, 0);
  int32_t f = done_future(s, err_kind);
  resolve(s->done->shared, 1, code);
  pair_write(m, ret, r, f);
}

// The host takes the readable end of a stream the guest writes and drains
// it into a descriptor; the future it answers settles when the guest drops
// its writable end, or when a write fails.
static int32_t consumer_future(int32_t data, int fd, int positional, int64_t pos, int append, TsWasiSock *sock, int err_kind, int32_t fail_code) {
  Waitable *r = wt(data, TSI_WASI_H_STREAM_R);
  Shared *s = r->shared;
  if (s->host_side != HOST_NONE) ts_wasm_trap("a stream the host produces handed back to the host, which this host does not splice");
  if (r->copy_state != COPY_IDLE) ts_wasm_trap("a stream handed to the host with a read in progress");
  s->reader = NULL;
  s->r_dropped = 1;
  s->host_side = HOST_READS;
  waitable_free(r);
  s->stream.fd = fd;
  s->stream.positional = positional;
  s->stream.pos = pos;
  s->stream.append = append;
  s->stream.sock = sock;
  if (sock) tsi_wasi_sock_ref(sock);
  int32_t f = done_future(s, err_kind);
  if (fail_code >= 0) {
    stream_over(s, 1, fail_code);
  } else if (s->w_dropped) {
    consumed_all(s);
  } else if (pending_copy(s->writer)) {
    bytes_write_complete(s->writer);
  }
  shared_release(s);
  return f;
}

// ----------------------------------------------------------------- cli

void ts_wasi3_environment_get_environment(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  TsWasiHost *host = tsi_wasi_host();
  int n = host->envc;
  int32_t list = tsi_wasi_galloc(m, realloc_fn, 4, (int64_t)n * 16);
  for (int i = 0; i < n; i++) {
    const char *kv = host->envp[i];
    const char *eq = strchr(kv, '=');
    size_t kn = eq ? (size_t)(eq - kv) : strlen(kv);
    tsi_wasi_put_bytes(m, realloc_fn, list + i * 16, kv, (int64_t)kn);
    tsi_wasi_put_str(m, realloc_fn, list + i * 16 + 8, eq ? eq + 1 : "");
  }
  char *p = tsi_wasi_area(m, ret, 8);
  tsi_wasi_put_u32(p, (uint32_t)list);
  tsi_wasi_put_u32(p + 4, (uint32_t)n);
}

void ts_wasi3_environment_get_arguments(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  TsWasiHost *host = tsi_wasi_host();
  int n = host->argc;
  int32_t list = tsi_wasi_galloc(m, realloc_fn, 4, (int64_t)n * 8);
  for (int i = 0; i < n; i++) tsi_wasi_put_str(m, realloc_fn, list + i * 8, host->argv[i]);
  char *p = tsi_wasi_area(m, ret, 8);
  tsi_wasi_put_u32(p, (uint32_t)list);
  tsi_wasi_put_u32(p + 4, (uint32_t)n);
}

// `none`: what wasmtime answers a component too, and what leaves the guest
// libc's working directory at its root.
void ts_wasi3_environment_get_initial_cwd(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  char *p = tsi_wasi_area(m, ret, 12);
  memset(p, 0, 12);
}

void ts_wasi3_exit_exit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t status) {
  (void)m;
  (void)realloc_fn;
  tsi_log_flush();
  exit(status ? 1 : 0);
}

void ts_wasi3_exit_exit_with_code(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t code) {
  (void)m;
  (void)realloc_fn;
  tsi_log_flush();
  exit(code & 0xff);
}

void ts_wasi3_stdin_read_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  reader_pair(m, ret, 0, 0, 0, NULL, ERR_CLI);
}

int32_t ts_wasi3_stdout_write_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t data) {
  (void)m;
  (void)realloc_fn;
  return consumer_future(data, 1, 0, 0, 0, NULL, ERR_CLI, -1);
}

int32_t ts_wasi3_stderr_write_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t data) {
  (void)m;
  (void)realloc_fn;
  return consumer_future(data, 2, 0, 0, 0, NULL, ERR_CLI, -1);
}

// `option<terminal-*>`: some where the descriptor is a terminal.
static void terminal_get(TsWasmMemory *m, int32_t ret, int fd, int kind) {
  char *p = tsi_wasi_area(m, ret, 8);
  memset(p, 0, 8);
  if (isatty(fd)) {
    int32_t h = tsi_wasi_handle_new(kind);
    p = tsi_wasi_area(m, ret, 8);
    p[0] = 1;
    tsi_wasi_put_u32(p + 4, (uint32_t)h);
  }
}

void ts_wasi3_terminal_stdin_get_terminal_stdin(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  terminal_get(m, ret, 0, TSI_WASI_H_TERM_IN);
}

void ts_wasi3_terminal_stdout_get_terminal_stdout(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  terminal_get(m, ret, 1, TSI_WASI_H_TERM_OUT);
}

void ts_wasi3_terminal_stderr_get_terminal_stderr(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  terminal_get(m, ret, 2, TSI_WASI_H_TERM_OUT);
}

void ts_wasi3_terminal_input_terminal_input_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  tsi_wasi_handle(h, TSI_WASI_H_TERM_IN);
  tsi_wasi_handle_free(h);
}

void ts_wasi3_terminal_output_terminal_output_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  tsi_wasi_handle(h, TSI_WASI_H_TERM_OUT);
  tsi_wasi_handle_free(h);
}

// -------------------------------------------------------------- clocks

int64_t ts_wasi3_monotonic_clock_now(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return tsi_wasi_now(CLOCK_MONOTONIC);
}

int64_t ts_wasi3_monotonic_clock_get_resolution(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return tsi_wasi_resolution(CLOCK_MONOTONIC);
}

static void timer_complete(Waitable *w) {
  subtask_returned(w);
}

static int32_t wait_deadline(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t deadline) {
  if (tsi_wasi_now(CLOCK_MONOTONIC) >= deadline) return ST_RETURNED;
  int32_t status = subtask_pending(m, realloc_fn, 0, timer_complete);
  Waitable *w = wt(status >> 4, TSI_WASI_H_SUBTASK);
  w->op = OP_TIMER;
  w->deadline = deadline;
  return status;
}

int32_t ts_wasi3_monotonic_clock_wait_until(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t when) {
  return wait_deadline(m, realloc_fn, when);
}

int32_t ts_wasi3_monotonic_clock_wait_for(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t how_long) {
  int64_t now = tsi_wasi_now(CLOCK_MONOTONIC);
  return wait_deadline(m, realloc_fn, how_long > INT64_MAX - now ? INT64_MAX : now + how_long);
}

void ts_wasi3_system_clock_now(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  struct timespec ts;
  clock_gettime(CLOCK_REALTIME, &ts);
  tsi_wasi_instant_write(tsi_wasi_area(m, ret, 16), &ts);
}

int64_t ts_wasi3_system_clock_get_resolution(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return tsi_wasi_resolution(CLOCK_REALTIME);
}

// -------------------------------------------------------------- random

static void random_list(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t len, int32_t ret) {
  if (len < 0 || len > (1 << 26)) ts_wasm_trap("a request for more random bytes than the guest can hold");
  int32_t p = tsi_wasi_galloc(m, realloc_fn, 1, len);
  if (len) tsi_random_bytes(tsi_wasi_area(m, p, len), (size_t)len);
  char *r = tsi_wasi_area(m, ret, 8);
  tsi_wasi_put_u32(r, (uint32_t)p);
  tsi_wasi_put_u32(r + 4, (uint32_t)len);
}

void ts_wasi3_random_get_random_bytes(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t len, int32_t ret) {
  random_list(m, realloc_fn, len, ret);
}

int64_t ts_wasi3_random_get_random_u64(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return tsi_wasi_random_u64();
}

void ts_wasi3_insecure_get_insecure_random_bytes(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t len, int32_t ret) {
  random_list(m, realloc_fn, len, ret);
}

int64_t ts_wasi3_insecure_get_insecure_random_u64(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return tsi_wasi_random_u64();
}

void ts_wasi3_insecure_seed_get_insecure_seed(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  char *p = tsi_wasi_area(m, ret, 16);
  tsi_wasi_put_u64(p, (uint64_t)tsi_wasi_random_u64());
  tsi_wasi_put_u64(p + 8, (uint64_t)tsi_wasi_random_u64());
}

// ---------------------------------------------------------- filesystem

static TsWasiDesc *desc3(int32_t h) {
  return &tsi_wasi_handle(h, TSI_WASI_H_DESC)->u.desc;
}

void ts_wasi3_preopens_get_directories(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  TsWasiHost *host = tsi_wasi_host();
  int n = 0;
  for (int i = 0; i < host->nfds; i++) n += host->fds[i].used && host->fds[i].is_preopen;
  int32_t list = tsi_wasi_galloc(m, realloc_fn, 4, (int64_t)n * 12);
  int k = 0;
  for (int i = 0; i < host->nfds; i++) {
    if (!host->fds[i].used || !host->fds[i].is_preopen) continue;
    int fd = dup(host->fds[i].host);
    int32_t h = tsi_wasi_desc_new(fd, 1);
    TsWasiDesc *f = desc3(h);
    f->is_preopen = 1;
    f->guest_name = tsi_wasi_strdup(host->fds[i].guest_name);
    f->real_root = tsi_wasi_strdup(host->fds[i].real_root);
    tsi_wasi_put_str(m, realloc_fn, list + k * 12 + 4, host->fds[i].guest_name);
    tsi_wasi_put_u32(tsi_wasi_area(m, list + k * 12, 4), (uint32_t)h);
    k++;
  }
  char *p = tsi_wasi_area(m, ret, 8);
  tsi_wasi_put_u32(p, (uint32_t)list);
  tsi_wasi_put_u32(p + 4, (uint32_t)n);
}

void ts_wasi3_fs_descriptor_read_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t offset, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc3(h);
  if (f->is_dir) {
    failed_pair(m, ret, ERR_FS, fs3(EISDIR));
    return;
  }
  reader_pair(m, ret, f->host, 1, offset, NULL, ERR_FS);
}

int32_t ts_wasi3_fs_descriptor_write_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t data, int64_t offset) {
  (void)m;
  (void)realloc_fn;
  TsWasiDesc *f = desc3(h);
  return consumer_future(data, f->host, 1, offset, 0, NULL, ERR_FS, f->is_dir ? fs3(EISDIR) : -1);
}

int32_t ts_wasi3_fs_descriptor_append_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t data) {
  (void)m;
  (void)realloc_fn;
  TsWasiDesc *f = desc3(h);
  return consumer_future(data, f->host, 0, 0, 1, NULL, ERR_FS, f->is_dir ? fs3(EISDIR) : -1);
}

void ts_wasi3_fs_descriptor_advise(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t offset, int64_t len, int32_t advice, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc3(h);
  int a;
  switch (advice) {
    case 1: a = POSIX_FADV_SEQUENTIAL; break;
    case 2: a = POSIX_FADV_RANDOM; break;
    case 3: a = POSIX_FADV_WILLNEED; break;
    case 4: a = POSIX_FADV_DONTNEED; break;
    case 5: a = POSIX_FADV_NOREUSE; break;
    default: a = POSIX_FADV_NORMAL; break;
  }
  fs_unit(m, ret, posix_fadvise(f->host, (off_t)offset, (off_t)len, a));
}

void ts_wasi3_fs_descriptor_sync_data(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc3(h);
#if defined(__APPLE__)
  int rc = fsync(f->host);
#else
  int rc = fdatasync(f->host);
#endif
  fs_unit(m, ret, rc != 0 && errno != EINVAL ? errno : 0);
}

void ts_wasi3_fs_descriptor_sync(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc3(h);
  fs_unit(m, ret, fsync(f->host) != 0 && errno != EINVAL ? errno : 0);
}

// `result<descriptor-flags, error-code>`: twenty bytes, the flags at four.
void ts_wasi3_fs_descriptor_get_flags(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc3(h);
  int fl = fcntl(f->host, F_GETFL);
  if (fl < 0) {
    fs_unit(m, ret, errno);
    return;
  }
  int flags = 0;
  int acc = fl & O_ACCMODE;
  if (acc == O_RDONLY || acc == O_RDWR) flags |= 1;
  if (acc == O_WRONLY || acc == O_RDWR) flags |= 2;
#ifdef O_SYNC
  if ((fl & O_SYNC) == O_SYNC) flags |= 4;
#endif
#ifdef O_DSYNC
  if (fl & O_DSYNC) flags |= 8;
#endif
  if (f->is_dir) flags = 1 | 32;
  char *p = tsi_wasi_area(m, ret, 20);
  memset(p, 0, 20);
  p[4] = (char)flags;
}

// `result<descriptor-type, error-code>`: twenty bytes, the type's case at
// four. Answered now, though the interface allows waiting.
int32_t ts_wasi3_fs_descriptor_get_type(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc3(h);
  struct stat st;
  if (fstat(f->host, &st) != 0) {
    fs_unit(m, ret, errno);
    return ST_RETURNED;
  }
  char *p = tsi_wasi_area(m, ret, 20);
  memset(p, 0, 20);
  p[4] = (char)fs_type3(st.st_mode);
  return ST_RETURNED;
}

void ts_wasi3_fs_descriptor_set_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t size, int32_t ret) {
  (void)realloc_fn;
  fs_unit(m, ret, ftruncate(desc3(h)->host, (off_t)size) != 0 ? errno : 0);
}

void ts_wasi3_fs_descriptor_set_times(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t at, int64_t as, int32_t an, int32_t mt, int64_t ms, int32_t mn, int32_t ret) {
  (void)realloc_fn;
  struct timespec ts[2];
  tsi_wasi_new_timestamp(&ts[0], at, as, an);
  tsi_wasi_new_timestamp(&ts[1], mt, ms, mn);
  fs_unit(m, ret, futimens(desc3(h)->host, ts) != 0 ? errno : 0);
}

void ts_wasi3_fs_descriptor_read_directory(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc3(h);
  int fd = dup(f->host);
  DIR *d = fd < 0 ? NULL : fdopendir(fd);
  if (!d) {
    int e = errno;
    if (fd >= 0) close(fd);
    failed_pair(m, ret, ERR_FS, fs3(e));
    return;
  }
  rewinddir(d);
  Shared *s = shared_new(0);
  s->producer = PR_DIRENT;
  s->dir = d;
  int32_t r = host_readable(s, 0);
  int32_t fut = done_future(s, ERR_FS);
  pair_write(m, ret, r, fut);
}

void ts_wasi3_fs_descriptor_create_directory_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t path, int32_t len, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *dir = desc3(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, path, len, rel, sizeof rel);
  if (!e && mkdirat(dir->host, rel, 0755) != 0) e = errno;
  fs_unit(m, ret, e);
}

// `result<descriptor-stat, error-code>`, 112 bytes: the stat at eight.
static void stat_result(TsWasmMemory *m, int32_t ret, const struct stat *st, int e) {
  if (e) {
    fail3(m, ret, 112, 8, fs3(e));
    return;
  }
  char *p = tsi_wasi_area(m, ret, 112);
  memset(p, 0, 8);
  stat3_write(p + 8, st);
}

void ts_wasi3_fs_descriptor_stat(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  struct stat st;
  int e = fstat(desc3(h)->host, &st) != 0 ? errno : 0;
  stat_result(m, ret, &st, e);
}

void ts_wasi3_fs_descriptor_stat_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t flags, int32_t path, int32_t len, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *dir = desc3(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, path, len, rel, sizeof rel);
  struct stat st;
  if (!e && fstatat(dir->host, rel, &st, (flags & 1) ? 0 : AT_SYMLINK_NOFOLLOW) != 0) e = errno;
  stat_result(m, ret, &st, e);
}

void ts_wasi3_fs_descriptor_set_times_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t flags, int32_t path, int32_t len, int32_t at, int64_t as, int32_t an, int32_t mt, int64_t ms, int32_t mn, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *dir = desc3(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, path, len, rel, sizeof rel);
  struct timespec ts[2];
  tsi_wasi_new_timestamp(&ts[0], at, as, an);
  tsi_wasi_new_timestamp(&ts[1], mt, ms, mn);
  if (!e && utimensat(dir->host, rel, ts, (flags & 1) ? 0 : AT_SYMLINK_NOFOLLOW) != 0) e = errno;
  fs_unit(m, ret, e);
}

void ts_wasi3_fs_descriptor_link_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t flags, int32_t old_path, int32_t old_len, int32_t to, int32_t new_path, int32_t new_len, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *a = desc3(h);
  TsWasiDesc *b = desc3(to);
  char from[TSI_WASI_PATH_MAX];
  char dest[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, a, old_path, old_len, from, sizeof from);
  if (!e) e = tsi_wasi_desc_path(m, b, new_path, new_len, dest, sizeof dest);
  if (!e && linkat(a->host, from, b->host, dest, (flags & 1) ? AT_SYMLINK_FOLLOW : 0) != 0) e = errno;
  fs_unit(m, ret, e);
}

// `result<own<descriptor>, error-code>`: twenty bytes, the handle at four.
void ts_wasi3_fs_descriptor_open_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t path_flags, int32_t path, int32_t len, int32_t oflags, int32_t dflags, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *dir = desc3(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, path, len, rel, sizeof rel);
  if (e) {
    fs_unit(m, ret, e);
    return;
  }
  TsWasiOpen want = {
    .create = (oflags & 1) != 0, .directory = (oflags & 2) != 0, .exclusive = (oflags & 4) != 0,
    .truncate = (oflags & 8) != 0, .follow = (path_flags & 1) != 0,
    .read = (dflags & 1) != 0, .write = (dflags & 2) != 0,
    .dsync = (dflags & 8) != 0, .sync = (dflags & 20) != 0,
  };
  int host = openat(dir->host, rel, tsi_wasi_open_flags(&want), 0644);
  if (host < 0) {
    fs_unit(m, ret, errno);
    return;
  }
  struct stat st;
  int is_dir = fstat(host, &st) == 0 && S_ISDIR(st.st_mode);
  int32_t nh = tsi_wasi_desc_new(host, is_dir);
  char *p = tsi_wasi_area(m, ret, 20);
  memset(p, 0, 20);
  tsi_wasi_put_u32(p + 4, (uint32_t)nh);
}

// `result<string, error-code>`: twenty bytes, the string at four.
void ts_wasi3_fs_descriptor_readlink_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t path, int32_t len, int32_t ret) {
  TsWasiDesc *dir = desc3(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, path, len, rel, sizeof rel);
  char target[TSI_WASI_PATH_MAX];
  ssize_t got = -1;
  if (!e) {
    got = readlinkat(dir->host, rel, target, sizeof target - 1);
    if (got < 0) e = errno;
  }
  if (e) {
    fs_unit(m, ret, e);
    return;
  }
  tsi_wasi_put_bytes(m, realloc_fn, ret + 4, target, got);
  char *p = tsi_wasi_area(m, ret, 20);
  p[0] = 0;
  memset(p + 12, 0, 8);
}

void ts_wasi3_fs_descriptor_remove_directory_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t path, int32_t len, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *dir = desc3(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, path, len, rel, sizeof rel);
  if (!e && unlinkat(dir->host, rel, AT_REMOVEDIR) != 0) e = errno;
  fs_unit(m, ret, e);
}

void ts_wasi3_fs_descriptor_rename_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t old_path, int32_t old_len, int32_t to, int32_t new_path, int32_t new_len, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *a = desc3(h);
  TsWasiDesc *b = desc3(to);
  char from[TSI_WASI_PATH_MAX];
  char dest[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, a, old_path, old_len, from, sizeof from);
  if (!e) e = tsi_wasi_desc_path(m, b, new_path, new_len, dest, sizeof dest);
  if (!e && renameat(a->host, from, b->host, dest) != 0) e = errno;
  fs_unit(m, ret, e);
}

void ts_wasi3_fs_descriptor_symlink_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t old_path, int32_t old_len, int32_t new_path, int32_t new_len, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *dir = desc3(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, new_path, new_len, rel, sizeof rel);
  const char *t = tsi_wasi_area(m, old_path, old_len);
  char target[TSI_WASI_PATH_MAX];
  if (!e && (size_t)old_len + 1 > sizeof target) e = ENAMETOOLONG;
  if (!e) {
    memcpy(target, t, (size_t)old_len);
    target[old_len] = 0;
    // An absolute target is refused, as the preview 1 sandbox refuses it:
    // following it would leave the directory the descriptor names.
    if (target[0] == '/') e = EPERM;
    else if (symlinkat(target, dir->host, rel) != 0) e = errno;
  }
  fs_unit(m, ret, e);
}

void ts_wasi3_fs_descriptor_unlink_file_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t path, int32_t len, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *dir = desc3(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, path, len, rel, sizeof rel);
  if (!e && unlinkat(dir->host, rel, 0) != 0) e = errno;
  fs_unit(m, ret, e);
}

int32_t ts_wasi3_fs_descriptor_is_same_object(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a, int32_t b) {
  (void)m;
  (void)realloc_fn;
  TsWasiDesc *x = desc3(a);
  TsWasiDesc *y = desc3(b);
  struct stat sa, sb;
  if (fstat(x->host, &sa) != 0 || fstat(y->host, &sb) != 0) return 0;
  return sa.st_dev == sb.st_dev && sa.st_ino == sb.st_ino;
}

// `result<metadata-hash-value, error-code>`, twenty-four bytes: the two
// words at eight and sixteen. The inode is the lower word, which is what
// the guest's libc reports as `st_ino`, and the device the upper.
static void hash_result(TsWasmMemory *m, int32_t ret, const struct stat *st, int e) {
  if (e) {
    fail3(m, ret, 24, 8, fs3(e));
    return;
  }
  char *p = tsi_wasi_area(m, ret, 24);
  memset(p, 0, 24);
  tsi_wasi_put_u64(p + 8, (uint64_t)st->st_ino);
  tsi_wasi_put_u64(p + 16, (uint64_t)st->st_dev);
}

void ts_wasi3_fs_descriptor_metadata_hash(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  struct stat st;
  int e = fstat(desc3(h)->host, &st) != 0 ? errno : 0;
  hash_result(m, ret, &st, e);
}

void ts_wasi3_fs_descriptor_metadata_hash_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t flags, int32_t path, int32_t len, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *dir = desc3(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, path, len, rel, sizeof rel);
  struct stat st;
  if (!e && fstatat(dir->host, rel, &st, (flags & 1) ? 0 : AT_SYMLINK_NOFOLLOW) != 0) e = errno;
  hash_result(m, ret, &st, e);
}

void ts_wasi3_fs_descriptor_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  TsWasiDesc *f = desc3(h);
  if (f->dir) closedir(f->dir);
  else if (f->host >= 0) close(f->host);
  free(f->guest_name);
  free(f->real_root);
  tsi_wasi_handle_free(h);
}

// ------------------------------------------------------------- sockets
//
// 0.3 has no `network` resource and no start-and-finish pairs: `bind` and
// `listen` answer now, `connect` is a subtask, and a socket's bytes are one
// stream each way, `receive` handing out what the host reads and `send`
// taking what the guest writes, each once.

static TsWasiSock *tcp3(int32_t h) { return tsi_wasi_handle(h, TSI_WASI_H_TCP)->u.sock; }
static TsWasiSock *udp3(int32_t h) { return tsi_wasi_handle(h, TSI_WASI_H_UDP)->u.sock; }

// `result<own<socket>, error-code>`: twenty bytes, the handle at four.
static void create3(TsWasmMemory *m, int32_t family, int type, int kind, int32_t ret) {
  int fd = -1;
  int32_t e = tsi_wasi_socket_open(family, type, &fd);
  if (e) {
    net_unit(m, ret, e);
    return;
  }
  int32_t h = tsi_wasi_handle_new(kind);
  tsi_wasi_handle_at(h)->u.sock = tsi_wasi_sock_new(fd, family == 1 ? AF_INET6 : AF_INET);
  char *p = tsi_wasi_area(m, ret, 20);
  memset(p, 0, 20);
  tsi_wasi_put_u32(p + 4, (uint32_t)h);
}

void ts_wasi3_tcp_create(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t family, int32_t ret) {
  (void)realloc_fn;
  create3(m, family, SOCK_STREAM, TSI_WASI_H_TCP, ret);
}

void ts_wasi3_udp_create(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t family, int32_t ret) {
  (void)realloc_fn;
  create3(m, family, SOCK_DGRAM, TSI_WASI_H_UDP, ret);
}

static void bind3(TsWasmMemory *m, TsWasiSock *s, const int32_t *a, int32_t ret) {
  TsSockAddr sa;
  socklen_t len;
  int32_t e = tsi_wasi_addr_from_flat(a, &sa, &len) < 0 ? TSI_WASI_NET_INVALID : tsi_wasi_sock_bind(s, &sa, len);
  net_unit(m, ret, e);
}

void ts_wasi3_tcp_bind(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t ret) {
  (void)realloc_fn;
  int32_t a[12] = { a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11 };
  bind3(m, tcp3(h), a, ret);
}

void ts_wasi3_udp_bind(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t ret) {
  (void)realloc_fn;
  int32_t a[12] = { a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11 };
  bind3(m, udp3(h), a, ret);
}

static void connect_complete(Waitable *w) {
  net_unit(w->mem, w->retptr, tsi_wasi_sock_connect_result(w->sock));
  subtask_returned(w);
}

int32_t ts_wasi3_tcp_connect(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t ret) {
  TsWasiSock *s = tcp3(h);
  int32_t a[12] = { a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11 };
  TsSockAddr sa;
  socklen_t len;
  int32_t e = tsi_wasi_addr_from_flat(a, &sa, &len) < 0 ? TSI_WASI_NET_INVALID : tsi_wasi_sock_connect(s, &sa, len);
  if (e) {
    net_unit(m, ret, e);
    return ST_RETURNED;
  }
  if (tsi_wasi_fd_ready(s->fd, POLLOUT, 0)) {
    net_unit(m, ret, tsi_wasi_sock_connect_result(s));
    return ST_RETURNED;
  }
  int32_t status = subtask_pending(m, realloc_fn, ret, connect_complete);
  Waitable *w = wt(status >> 4, TSI_WASI_H_SUBTASK);
  w->sock = s;
  w->op = OP_FD;
  w->fd = s->fd;
  w->events = POLLOUT;
  return status;
}

// `result<stream<tcp-socket>, error-code>`: twenty bytes, the stream at
// four, each of whose elements is a connection's handle.
void ts_wasi3_tcp_listen(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiSock *s = tcp3(h);
  int32_t e = tsi_wasi_sock_listen(s);
  if (e) {
    net_unit(m, ret, e);
    return;
  }
  Shared *sh = shared_new(0);
  sh->producer = PR_ACCEPT;
  sh->listen = s;
  tsi_wasi_sock_ref(s);
  int32_t r = host_readable(sh, 0);
  char *p = tsi_wasi_area(m, ret, 20);
  memset(p, 0, 20);
  tsi_wasi_put_u32(p + 4, (uint32_t)r);
}

int32_t ts_wasi3_tcp_send(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t data) {
  (void)m;
  (void)realloc_fn;
  TsWasiSock *s = tcp3(h);
  int32_t fail = -1;
  if (s->state != TSI_WASI_S_CONNECTED || s->send_taken) fail = net3(TSI_WASI_NET_INVALID_STATE);
  else s->send_taken = 1;
  return consumer_future(data, s->fd, 0, 0, 0, s, ERR_NET, fail);
}

void ts_wasi3_tcp_receive(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiSock *s = tcp3(h);
  if (s->state != TSI_WASI_S_CONNECTED || s->recv_taken) {
    failed_pair(m, ret, ERR_NET, net3(TSI_WASI_NET_INVALID_STATE));
    return;
  }
  s->recv_taken = 1;
  reader_pair(m, ret, s->fd, 0, 0, s, ERR_NET);
}

// `result<ip-socket-address, error-code>`, thirty-six bytes: the address
// at four.
static void addr3(TsWasmMemory *m, int32_t ret, TsWasiSock *s, int peer, int allowed) {
  if (!allowed) {
    fail3(m, ret, 36, 4, net3(TSI_WASI_NET_INVALID_STATE));
    return;
  }
  TsSockAddr sa;
  int32_t e = tsi_wasi_sock_address(s, peer, &sa);
  if (e) {
    fail3(m, ret, 36, 4, net3(e));
    return;
  }
  char *p = tsi_wasi_area(m, ret, 36);
  p[0] = 0;
  p[1] = 0;
  p[2] = 0;
  p[3] = 0;
  tsi_wasi_addr_write(p + 4, &sa);
}

void ts_wasi3_tcp_get_local_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiSock *s = tcp3(h);
  addr3(m, ret, s, 0, s->state != TSI_WASI_S_NEW);
}

void ts_wasi3_tcp_get_remote_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiSock *s = tcp3(h);
  addr3(m, ret, s, 1, s->state == TSI_WASI_S_CONNECTED);
}

int32_t ts_wasi3_tcp_get_is_listening(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return tcp3(h)->state == TSI_WASI_S_LISTENING;
}

int32_t ts_wasi3_tcp_get_address_family(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return tcp3(h)->family == AF_INET6;
}

void ts_wasi3_tcp_set_listen_backlog_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  net_unit(m, ret, tsi_wasi_sock_backlog(tcp3(h), value));
}

// A `result<T, error-code>` holding a number: `width` bytes at `at`, which
// is eight for a `u64` and four for anything narrower.
static void num_result(TsWasmMemory *m, int32_t ret, int32_t e, int64_t v, int width) {
  int32_t at = width == 8 ? 8 : 4;
  int32_t total = width == 8 ? 24 : 20;
  if (e) {
    fail3(m, ret, total, at, net3(e));
    return;
  }
  char *p = tsi_wasi_area(m, ret, total);
  memset(p, 0, (size_t)total);
  switch (width) {
    case 1: p[at] = (char)v; break;
    case 4: tsi_wasi_put_u32(p + at, (uint32_t)v); break;
    default: tsi_wasi_put_u64(p + at, (uint64_t)v); break;
  }
}

void ts_wasi3_tcp_get_keep_alive_enabled(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  int v = 0;
  int32_t e = tsi_wasi_sockopt_get(tcp3(h), SOL_SOCKET, SO_KEEPALIVE, &v);
  num_result(m, ret, e, v != 0, 1);
}

void ts_wasi3_tcp_set_keep_alive_enabled(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t value, int32_t ret) {
  (void)realloc_fn;
  net_unit(m, ret, tsi_wasi_sockopt_set(tcp3(h), SOL_SOCKET, SO_KEEPALIVE, value != 0));
}

void ts_wasi3_tcp_get_keep_alive_idle_time(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  int v = 0;
  int32_t e = tsi_wasi_sockopt_get(tcp3(h), IPPROTO_TCP, TSI_WASI_TCP_KEEPIDLE, &v);
  num_result(m, ret, e, (int64_t)v * 1000000000, 8);
}

void ts_wasi3_tcp_set_keep_alive_idle_time(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  if (value <= 0) {
    net_unit(m, ret, TSI_WASI_NET_INVALID);
    return;
  }
  net_unit(m, ret, tsi_wasi_sockopt_set(tcp3(h), IPPROTO_TCP, TSI_WASI_TCP_KEEPIDLE, tsi_wasi_to_seconds(value)));
}

void ts_wasi3_tcp_get_keep_alive_interval(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  int v = 0;
  int32_t e = tsi_wasi_sockopt_get(tcp3(h), IPPROTO_TCP, TCP_KEEPINTVL, &v);
  num_result(m, ret, e, (int64_t)v * 1000000000, 8);
}

void ts_wasi3_tcp_set_keep_alive_interval(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  if (value <= 0) {
    net_unit(m, ret, TSI_WASI_NET_INVALID);
    return;
  }
  net_unit(m, ret, tsi_wasi_sockopt_set(tcp3(h), IPPROTO_TCP, TCP_KEEPINTVL, tsi_wasi_to_seconds(value)));
}

void ts_wasi3_tcp_get_keep_alive_count(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  int v = 0;
  int32_t e = tsi_wasi_sockopt_get(tcp3(h), IPPROTO_TCP, TCP_KEEPCNT, &v);
  num_result(m, ret, e, v, 4);
}

void ts_wasi3_tcp_set_keep_alive_count(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t value, int32_t ret) {
  (void)realloc_fn;
  if (value <= 0) {
    net_unit(m, ret, TSI_WASI_NET_INVALID);
    return;
  }
  net_unit(m, ret, tsi_wasi_sockopt_set(tcp3(h), IPPROTO_TCP, TCP_KEEPCNT, value));
}

static void hop_get3(TsWasmMemory *m, int32_t ret, TsWasiSock *s) {
  int v = 0;
  int32_t e = tsi_wasi_sock_hop_limit(s, &v);
  num_result(m, ret, e, v, 1);
}

static void buffer_get3(TsWasmMemory *m, int32_t ret, TsWasiSock *s, int name) {
  int64_t v = 0;
  int32_t e = tsi_wasi_sock_buffer(s, name, &v);
  num_result(m, ret, e, v, 8);
}

void ts_wasi3_tcp_get_hop_limit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  hop_get3(m, ret, tcp3(h));
}

void ts_wasi3_tcp_set_hop_limit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t value, int32_t ret) {
  (void)realloc_fn;
  net_unit(m, ret, tsi_wasi_sock_set_hop_limit(tcp3(h), value));
}

void ts_wasi3_tcp_get_receive_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  buffer_get3(m, ret, tcp3(h), SO_RCVBUF);
}

void ts_wasi3_tcp_set_receive_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  net_unit(m, ret, tsi_wasi_sock_set_buffer(tcp3(h), SO_RCVBUF, value));
}

void ts_wasi3_tcp_get_send_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  buffer_get3(m, ret, tcp3(h), SO_SNDBUF);
}

void ts_wasi3_tcp_set_send_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  net_unit(m, ret, tsi_wasi_sock_set_buffer(tcp3(h), SO_SNDBUF, value));
}

void ts_wasi3_tcp_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  tsi_wasi_sock_unref(tcp3(h));
  tsi_wasi_handle_free(h);
}

// ----------------------------------------------------------------- UDP

void ts_wasi3_udp_connect(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t ret) {
  (void)realloc_fn;
  int32_t a[12] = { a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11 };
  TsSockAddr sa;
  socklen_t len;
  int32_t e = tsi_wasi_addr_from_flat(a, &sa, &len) < 0 ? TSI_WASI_NET_INVALID : tsi_wasi_udp_associate(udp3(h), &sa, len);
  net_unit(m, ret, e);
}

void ts_wasi3_udp_disconnect(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  net_unit(m, ret, tsi_wasi_udp_associate(udp3(h), NULL, 0));
}

// One datagram out: what the socket takes now, or a subtask that sends it
// when the socket is writable. The bytes stay the guest's, which the ABI
// promises are kept until the subtask returns.
static int32_t udp_send_now(Waitable *w) {
  const char *bytes = tsi_wasi_area(w->mem, w->buf_ptr, w->buf_len);
  int64_t put = tsi_wasi_udp_send(w->sock, bytes, (size_t)w->buf_len, w->addr_len ? &w->addr : NULL, w->addr_len);
  if (put == 0) return 0;
  net_unit(w->mem, w->retptr, put < 0 ? tsi_wasi_net_code((int)-put) : 0);
  return 1;
}

static void udp_send_complete(Waitable *w) {
  if (udp_send_now(w)) {
    subtask_returned(w);
  }
}

int32_t ts_wasi3_udp_send(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ptr, int32_t len, int32_t some, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t ret) {
  Waitable probe;
  memset(&probe, 0, sizeof probe);
  probe.mem = m;
  probe.retptr = ret;
  probe.sock = udp3(h);
  probe.buf_ptr = ptr;
  probe.buf_len = len;
  if (some) {
    int32_t a[12] = { a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11 };
    if (tsi_wasi_addr_from_flat(a, &probe.addr, &probe.addr_len) < 0) {
      net_unit(m, ret, TSI_WASI_NET_INVALID);
      return ST_RETURNED;
    }
  }
  if (udp_send_now(&probe)) return ST_RETURNED;
  int32_t status = subtask_pending(m, realloc_fn, ret, udp_send_complete);
  Waitable *w = wt(status >> 4, TSI_WASI_H_SUBTASK);
  w->sock = probe.sock;
  w->buf_ptr = ptr;
  w->buf_len = len;
  w->addr = probe.addr;
  w->addr_len = probe.addr_len;
  w->op = OP_FD;
  w->fd = probe.sock->fd;
  w->events = POLLOUT;
  return status;
}

// `result<tuple<list<u8>, ip-socket-address>, error-code>`, forty-four
// bytes: the bytes at four and the sender at twelve.
static int32_t udp_recv_now(Waitable *w) {
  char *buf = tsi_wasi_scratch();
  TsSockAddr from;
  int64_t len = tsi_wasi_udp_recv(w->sock, buf, TSI_WASI_STREAM_CHUNK, &from);
  if (len == 0) return 0;
  if (len < 0) {
    fail3(w->mem, w->retptr, 44, 4, net3(tsi_wasi_net_code((int)-len)));
    return 1;
  }
  tsi_wasi_put_bytes(w->mem, w->realloc_fn, w->retptr + 4, buf, len);
  char *p = tsi_wasi_area(w->mem, w->retptr, 44);
  p[0] = 0;
  p[1] = 0;
  p[2] = 0;
  p[3] = 0;
  tsi_wasi_addr_write(p + 12, &from);
  return 1;
}

static void udp_recv_complete(Waitable *w) {
  if (udp_recv_now(w)) subtask_returned(w);
}

int32_t ts_wasi3_udp_receive(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  Waitable probe;
  memset(&probe, 0, sizeof probe);
  probe.mem = m;
  probe.realloc_fn = realloc_fn;
  probe.retptr = ret;
  probe.sock = udp3(h);
  if (udp_recv_now(&probe)) return ST_RETURNED;
  int32_t status = subtask_pending(m, realloc_fn, ret, udp_recv_complete);
  Waitable *w = wt(status >> 4, TSI_WASI_H_SUBTASK);
  w->sock = probe.sock;
  w->op = OP_FD;
  w->fd = probe.sock->fd;
  w->events = POLLIN;
  return status;
}

void ts_wasi3_udp_get_local_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiSock *s = udp3(h);
  addr3(m, ret, s, 0, s->state != TSI_WASI_S_NEW);
}

void ts_wasi3_udp_get_remote_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiSock *s = udp3(h);
  addr3(m, ret, s, 1, s->has_remote);
}

int32_t ts_wasi3_udp_get_address_family(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return udp3(h)->family == AF_INET6;
}

void ts_wasi3_udp_get_unicast_hop_limit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  hop_get3(m, ret, udp3(h));
}

void ts_wasi3_udp_set_unicast_hop_limit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t value, int32_t ret) {
  (void)realloc_fn;
  net_unit(m, ret, tsi_wasi_sock_set_hop_limit(udp3(h), value));
}

void ts_wasi3_udp_get_receive_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  buffer_get3(m, ret, udp3(h), SO_RCVBUF);
}

void ts_wasi3_udp_set_receive_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  net_unit(m, ret, tsi_wasi_sock_set_buffer(udp3(h), SO_RCVBUF, value));
}

void ts_wasi3_udp_get_send_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  buffer_get3(m, ret, udp3(h), SO_SNDBUF);
}

void ts_wasi3_udp_set_send_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  net_unit(m, ret, tsi_wasi_sock_set_buffer(udp3(h), SO_SNDBUF, value));
}

void ts_wasi3_udp_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  tsi_wasi_sock_unref(udp3(h));
  tsi_wasi_handle_free(h);
}

// --------------------------------------------------------- name lookup

// `result<list<ip-address>, error-code>`: twenty bytes, the list at four,
// each address eighteen bytes. The resolver runs here, on this thread, so
// the call answers now though the interface lets it wait.
void ts_wasi3_ip_name_lookup_resolve_addresses(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t name, int32_t len, int32_t ret) {
  const char *text = tsi_wasi_area(m, name, len);
  struct addrinfo *res = NULL;
  int32_t e = tsi_wasi_resolve(text, (size_t)len, &res);
  if (e) {
    fail3(m, ret, 20, 4, lookup3(e));
    return;
  }
  int n = 0;
  for (struct addrinfo *cur = res; cur; cur = cur->ai_next) {
    n += cur->ai_family == AF_INET || cur->ai_family == AF_INET6;
  }
  int32_t list = tsi_wasi_galloc(m, realloc_fn, 2, (int64_t)n * 18);
  int k = 0;
  for (struct addrinfo *cur = res; cur; cur = cur->ai_next) {
    if (cur->ai_family != AF_INET && cur->ai_family != AF_INET6) continue;
    TsSockAddr sa;
    memset(&sa, 0, sizeof sa);
    memcpy(&sa, cur->ai_addr, cur->ai_addrlen > sizeof sa ? sizeof sa : cur->ai_addrlen);
    tsi_wasi_ip_write(tsi_wasi_area(m, list + k * 18, 18), &sa);
    k++;
  }
  freeaddrinfo(res);
  char *p = tsi_wasi_area(m, ret, 20);
  memset(p, 0, 20);
  tsi_wasi_put_u32(p + 4, (uint32_t)list);
  tsi_wasi_put_u32(p + 8, (uint32_t)n);
}

// ------------------------------------------- bodies the host holds whole
//
// What `wasi:http` needs of the engine, in `wasi3_http.c`: a body the
// guest writes read into memory, a body the host holds produced from it,
// a future the guest writes and the host only reads, and a call that
// finishes once the guest has done something only it does. Behind
// `wasi_host.h` so that the engine names nothing of the HTTP objects and
// a component that never touches them links none of that.

static void sink_write_complete(Waitable *w) {
  Shared *s = w->shared;
  int32_t left = w->buf_len - w->progress;
  if (left > 0) {
    const char *src = tsi_wasi_area(w->mem, w->buf_ptr + w->progress, left);
    if (s->sink_len + left > s->sink_cap) {
      int64_t cap = s->sink_cap ? s->sink_cap * 2 : 4096;
      while (cap < s->sink_len + left) cap *= 2;
      char *grown = realloc(s->sink, (size_t)cap);
      if (!grown) trap("out of memory in a WASI component");
      s->sink = grown;
      s->sink_cap = cap;
    }
    memcpy(s->sink + s->sink_len, src, (size_t)left);
    s->sink_len += left;
    w->progress += left;
  }
  copy_done(w, CR_COMPLETED);
}

static void mem_read_complete(Waitable *r) {
  Shared *s = r->shared;
  int32_t want = r->buf_len - r->progress;
  int64_t left = s->mem_len - s->mem_pos;
  if (left == 0) {
    stream_over(s, 0, 0);
    copy_done(r, r->progress ? CR_COMPLETED : CR_DROPPED);
    return;
  }
  if (want > 0) {
    int64_t n = want < left ? want : left;
    memcpy(tsi_wasi_area(r->mem, r->buf_ptr + r->progress, n), s->mem_bytes + s->mem_pos, (size_t)n);
    s->mem_pos += n;
    r->progress += (int32_t)n;
  }
  copy_done(r, CR_COMPLETED);
}

// The guest hands the host the readable end of a stream or a future it
// made, which the host consumes from then on.
static Shared *take_reader(int32_t h, int kind) {
  Waitable *r = wt(h, kind);
  Shared *s = r->shared;
  if (s->host_side != HOST_NONE) ts_wasm_trap("a stream the host produces handed back to the host, which this host does not splice");
  if (r->copy_state != COPY_IDLE) ts_wasm_trap("a stream handed to the host with a read in progress");
  s->reader = NULL;
  s->r_dropped = 1;
  s->host_side = HOST_READS;
  waitable_free(r);
  return s;
}

TsWasiBody *tsi_wasi3_take_body(int32_t h) {
  Shared *s = take_reader(h, TSI_WASI_H_STREAM_R);
  s->sink_on = 1;
  s->host_holds = 1;
  if (s->w_dropped) stream_over(s, 0, 0);
  else if (pending_copy(s->writer)) bytes_write_complete(s->writer);
  return (TsWasiBody *)s;
}

int tsi_wasi3_body_over(TsWasiBody *b) {
  Shared *s = (Shared *)b;
  return s->closed || s->w_dropped;
}

const char *tsi_wasi3_body_bytes(TsWasiBody *b, int64_t *len) {
  Shared *s = (Shared *)b;
  *len = s->sink_len;
  return s->sink ? s->sink : "";
}

void tsi_wasi3_body_release(TsWasiBody *b) {
  Shared *s = (Shared *)b;
  s->host_holds = 0;
  shared_release(s);
}

int32_t tsi_wasi3_body_done_future(TsWasiBody *b) {
  return done_future((Shared *)b, ERR_HTTP);
}

int32_t tsi_wasi3_resolved_future(void) {
  Shared *f = shared_new(1);
  f->done_kind = ERR_HTTP;
  f->resolved = 1;
  return host_readable(f, 1);
}

void tsi_wasi3_take_future(int32_t h, void (*on_value)(const char *, int64_t)) {
  Shared *s = take_reader(h, TSI_WASI_H_FUTURE_R);
  s->on_value = on_value;
  if (pending_copy(s->writer)) {
    Waitable *w = s->writer;
    s->resolved = 1;
    if (on_value) on_value(tsi_wasi_area(w->mem, w->buf_ptr, w->elem_size), w->elem_size);
    copy_done(w, CR_COMPLETED);
  }
  shared_release(s);
}

void tsi_wasi3_mem_stream(char *bytes, int64_t len, int32_t *stream, int32_t *future) {
  Shared *s = shared_new(0);
  s->producer = PR_MEM;
  s->mem_bytes = bytes;
  s->mem_len = len;
  *stream = host_readable(s, 0);
  *future = done_future(s, ERR_HTTP);
}

typedef struct {
  void (*done)(TsWasmMemory *, TsWasiRealloc, int32_t, void *);
  int (*ready)(void *);
  void *ctx;
} Pending;

static int pending_ready(void *p) {
  Pending *q = p;
  return q->ready(q->ctx);
}

static void pending_complete(Waitable *w) {
  Pending *q = w->ctx;
  q->done(w->mem, w->realloc_fn, w->retptr, q->ctx);
  free(q);
  w->ctx = NULL;
  subtask_returned(w);
}

int32_t tsi_wasi3_pending(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret, int (*ready)(void *), void (*done)(TsWasmMemory *, TsWasiRealloc, int32_t, void *), void *ctx) {
  Pending *q = calloc(1, sizeof *q);
  if (!q) trap("out of memory in a WASI component");
  q->done = done;
  q->ready = ready;
  q->ctx = ctx;
  int32_t status = subtask_pending(m, realloc_fn, ret, pending_complete);
  Waitable *w = wt(status >> 4, TSI_WASI_H_SUBTASK);
  w->op = OP_READY;
  w->ready = pending_ready;
  w->ctx = q;
  return status;
}

void tsi_wasi3_task_begin(void) {
  task.returned = 0;
}

int tsi_wasi3_task_take(int64_t *first, int64_t *second) {
  if (!task.returned) return 0;
  task.returned = 0;
  *first = task.n > 0 ? task.vals[0] : 0;
  *second = task.n > 1 ? task.vals[1] : 0;
  return 1;
}
