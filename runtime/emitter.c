// Listeners. See `emitter.h` for the rules this exists to keep in one place
// rather than in one copy per emitter.
#include "emitter.h"

#include <stdlib.h>

struct TsListener {
  TsListener *next;
  void *cb;
  // Removed when it runs, which is what `once` is.
  int32_t once;
  // Which shape it is called through: `TS_SHAPE_ARGS` or `TS_SHAPE_EVENT`.
  int32_t shape;
  // Put here by an `on*` setter rather than by `addEventListener`, so the next
  // assignment replaces this one in place instead of appending a second.
  int32_t handler;
};

static void add(TsListener **head, void *cb, int once, int shape, int handler) {
  // The standard's spelling registers a function once. `addEventListener`
  // keys a registration on the type and the callback, so adding the same one
  // twice is the second call doing nothing; node's `EventEmitter.on` is the
  // opposite and appends, which is why this is the shape and not the mode.
  // `runtime/event.c` keeps the same rule for an `EventTarget`, which is
  // where it was read off node.
  if (shape == TS_SHAPE_EVENT && !handler) {
    for (TsListener *l = *head; l; l = l->next) {
      if (ts_closure_identity(l->cb) == ts_closure_identity(cb)
          && l->shape == shape && !l->handler) return;
    }
  }
  TsListener *l = calloc(1, sizeof *l);
  if (!l) trap("out of memory registering a listener");
  ts_obj_dup(cb);
  l->cb = cb;
  l->once = once;
  l->shape = shape;
  l->handler = handler;
  // Appended, because node calls listeners in the order they were registered
  // and that order is observable: `on("listening", a)` before a `listen`
  // callback `b` has to run `a` first.
  while (*head) head = &(*head)->next;
  *head = l;
}

// Node matches by function identity and removes one. A lambda written at the
// `off` call is a different closure from the one that was registered, so it
// removes nothing there and nothing here.
//
// The shape has to match as well. `removeEventListener(f)` and `off("x", f)`
// name different registrations even where `f` is the same function, one of
// them being called with the event and the other with its arguments.
// Answers whether there was one to remove, which is what node's
// `channel.unsubscribe` reports: a listener that was never registered is
// `false` rather than a silent no-op.
static int remove_one(TsListener **head, void *cb, int shape) {
  for (; *head; head = &(*head)->next) {
    if (ts_closure_identity((*head)->cb) != ts_closure_identity(cb)
        || (*head)->shape != shape) continue;
    TsListener *dead = *head;
    *head = dead->next;
    ts_closure_drop(dead->cb);
    free(dead);
    return 1;
  }
  return 0;
}

// `ws.onmessage = f`, which the standard makes one slot rather than another
// registration: the assignment replaces what the last one put there and keeps
// the position it had, so a listener registered before it still runs before
// it. Assigning twice therefore does not deliver twice.
static void set_handler(TsListener **head, void *cb, int shape) {
  for (TsListener *l = *head; l; l = l->next) {
    if (!l->handler || l->shape != shape) continue;
    ts_obj_dup(cb);
    ts_closure_drop(l->cb);
    l->cb = cb;
    l->once = 0;
    return;
  }
  add(head, cb, 0, shape, 1);
}

// Answers whether an `off` removed anything; every other mode answers one,
// there being nothing for them to fail to find.
static int32_t listen(TsListener **head, void *cb, int32_t mode, int32_t shape) {
  switch (mode) {
    case TS_LISTEN_OFF: return remove_one(head, cb, shape);
    case TS_LISTEN_SET: set_handler(head, cb, shape); return 1;
    default: add(head, cb, mode == TS_LISTEN_ONCE, shape, 0); return 1;
  }
}

int32_t tsi_listen(TsListener **head, void *cb, int32_t mode) {
  return listen(head, cb, mode, TS_SHAPE_ARGS);
}

int32_t tsi_listen_as(TsListener **head, void *cb, int32_t mode, int32_t shape) {
  return listen(head, cb, mode, shape);
}

int tsi_listening(const TsListener *head) { return head != NULL; }

int32_t tsi_listen_shapes(const TsListener *head) {
  int32_t bits = 0;
  for (; head; head = head->next) bits |= 1 << head->shape;
  return bits;
}

void tsi_listeners_free(TsListener **head) {
  TsListener *l = *head;
  *head = NULL;
  while (l) {
    TsListener *next = l->next;
    ts_closure_drop(l->cb);
    free(l);
    l = next;
  }
}

// Walked through the head pointer rather than a copy of it, because a `once`
// listener has to be unlinked before it runs: one that makes the same event
// fire again would otherwise see itself still there and run twice.
//
// The node is held across the call so the walk can continue, and where a
// listener removed the next one the link is read again rather than trusted,
// because the list as it stands is what runs.
static void call_one(void *cb, void *const *args, int32_t n) {
  TsClosureRef *c = cb;
  switch (n) {
    case 0: {
      void (*f)(void *, int64_t) = (void (*)(void *, int64_t))c->code;
      f(c->env, 0);
      break;
    }
    case 1: {
      void (*f)(void *, void *, int64_t) = (void (*)(void *, void *, int64_t))c->code;
      f(c->env, args[0], 1);
      break;
    }
    case 2: {
      void (*f)(void *, void *, void *, int64_t) =
          (void (*)(void *, void *, void *, int64_t))c->code;
      f(c->env, args[0], args[1], 2);
      break;
    }
    // `EventSource`'s `message`, which is the widest event there is: the
    // data, the name the server chose for it, and the id it carried.
    case 3: {
      void (*f)(void *, void *, void *, void *, int64_t) =
          (void (*)(void *, void *, void *, void *, int64_t))c->code;
      f(c->env, args[0], args[1], args[2], 3);
      break;
    }
    // An event with more than three is not one anything declares. Guessing an
    // arity and calling through a pointer of a different type is undefined
    // whatever the ABI happens to do, so this stops instead.
    default: trap("an event handed a listener more arguments than any takes");
  }
}

// The list is snapshotted before anything runs, and each closure is held for
// the duration of the walk.
//
// Both halves are load-bearing. A listener may destroy the emitter it is on,
// which frees the list underneath: `server.close()` inside a `listening`
// listener is the ordinary way to write that, and following `next` afterwards
// read freed memory. And a listener may remove another, or add one, and node
// clones its handler array for exactly that reason: one added during an emit
// does not run in it, and one removed during an emit still does.
//
// `once` is unlinked here rather than after the call, so a listener that makes
// the same event fire again cannot see itself still registered.
//
// One list holds both spellings, so the walk carries each listener's shape
// alongside its closure. One registered with `addEventListener` takes the
// event object instead of the arguments, and that object is built at the
// first listener that wants it and shared by the rest: an emit that reaches
// none allocates nothing and takes the same direct call it always did.
// `event_of` is NULL wherever a surface has only the one spelling.
//
// The shapes whose arguments are not all pointers each write their own call
// here. What differs is the type the call goes through, which has to be the
// one the listener was compiled as; everything else is this one body.
#define TSI_EMIT_SHAPE(name, params, call)                                     \
  void name params {                                                           \
    int count = 0;                                                             \
    for (TsListener *l = *head; l; l = l->next) count++;                       \
    if (!count) return;                                                        \
    void *inline_cbs[4];                                                       \
    int32_t inline_shapes[4];                                                  \
    void **cbs = count <= 4 ? inline_cbs : malloc((size_t)count * sizeof *cbs); \
    int32_t *kinds =                                                           \
        count <= 4 ? inline_shapes : malloc((size_t)count * sizeof *kinds);    \
    if (!cbs || !kinds) trap("out of memory emitting an event");               \
    int taken = 0;                                                             \
    TsListener **link = head;                                                  \
    while (*link) {                                                            \
      TsListener *l = *link;                                                   \
      ts_obj_dup(l->cb);                                                       \
      kinds[taken] = l->shape;                                                 \
      cbs[taken++] = l->cb;                                                    \
      if (l->once) {                                                           \
        *link = l->next;                                                       \
        ts_closure_drop(l->cb);                                                \
        free(l);                                                               \
        continue;                                                              \
      }                                                                        \
      link = &l->next;                                                         \
    }                                                                          \
    void *event = NULL;                                                        \
    for (int i = 0; i < taken; i++) {                                          \
      TsClosureRef *c = cbs[i];                                                \
      (void)c;                                                                 \
      if (event_of && kinds[i] == TS_SHAPE_EVENT) {                            \
        if (!event) {                                                          \
          event = event_of(ctx);                                               \
          if (event_phase) event_phase(event, 1);                              \
        }                                                                      \
        ((void (*)(void *, void *, int64_t))c->code)(c->env, event, 1);                     \
        /* `stopImmediatePropagation`, which stops the plain listeners too:  */ \
        /* they are the same object's, and the standard stops all of them.   */ \
        if (event_phase && event_phase(event, -1)) break;                      \
        continue;                                                              \
      }                                                                        \
      call;                                                                    \
    }                                                                          \
    if (event) {                                                               \
      if (event_phase) event_phase(event, 0);                                  \
      event_drop(event);                                                       \
    }                                                                          \
    for (int i = 0; i < taken; i++) ts_closure_drop(cbs[i]);                   \
    if (cbs != inline_cbs) free(cbs);                                          \
    if (kinds != inline_shapes) free(kinds);                                   \
  }

TSI_EMIT_SHAPE(tsi_emit_at,
               (TsListener **head, void *const *args, int32_t n,
                TS_EMIT_HOOKS),
               call_one(cbs[i], args, n))

// A listener handed one `boolean`, which is neither a pointer nor a double.
// `postMessage(true)` is what wanted it, and `ws`'s `message(Bytes, Bool)` is
// the only other shape here that passes one.
TSI_EMIT_SHAPE(tsi_emit_bool_at, (TsListener **head, bool v, TS_EMIT_HOOKS),
               ((void (*)(void *, bool, int64_t))c->code)(c->env, v, 1))

TSI_EMIT_SHAPE(tsi_emit_data_at,
               (TsListener **head, void *bytes, bool binary, TS_EMIT_HOOKS),
               ((void (*)(void *, void *, bool, int64_t))c->code)(c->env, bytes, binary, 2))

TSI_EMIT_SHAPE(tsi_emit_close_at,
               (TsListener **head, double code, void *reason, TS_EMIT_HOOKS),
               ((void (*)(void *, double, void *, int64_t))c->code)(c->env, code, reason, 2))

TSI_EMIT_SHAPE(tsi_emit_num_at, (TsListener **head, double v, TS_EMIT_HOOKS),
               ((void (*)(void *, double, int64_t))c->code)(c->env, v, 1))

// The plain spellings, for a surface with no standard listeners to build an
// event for. One walk under all of them, so a rule cannot hold in one and not
// in the other.
void tsi_emit_data(TsListener **head, void *bytes, bool binary) {
  tsi_emit_data_at(head, bytes, binary, NULL, NULL, NULL, NULL);
}

void tsi_emit_close(TsListener **head, double code, void *reason) {
  tsi_emit_close_at(head, code, reason, NULL, NULL, NULL, NULL);
}

void tsi_emit_num(TsListener **head, double v) {
  tsi_emit_num_at(head, v, NULL, NULL, NULL, NULL);
}

void tsi_emit_bool(TsListener **head, bool v) {
  tsi_emit_bool_at(head, v, NULL, NULL, NULL, NULL);
}

void tsi_emit(TsListener **head, void *const *args, int32_t n) {
  tsi_emit_at(head, args, n, NULL, NULL, NULL, NULL);
}

void tsi_emit0(TsListener **head) { tsi_emit(head, NULL, 0); }

void tsi_emit1(TsListener **head, void *arg) { tsi_emit(head, &arg, 1); }

void tsi_emit0_at(TsListener **head, TS_EMIT_HOOKS) {
  tsi_emit_at(head, NULL, 0, event_of, event_drop, event_phase, ctx);
}

void tsi_emit1_at(TsListener **head, void *arg, TS_EMIT_HOOKS) {
  tsi_emit_at(head, &arg, 1, event_of, event_drop, event_phase, ctx);
}
