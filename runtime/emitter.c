// Listeners. See `emitter.h` for the four rules this exists to keep in one
// place rather than in one copy per emitter.
#include "emitter.h"

#include <stdlib.h>

struct TsListener {
  TsListener *next;
  void *cb;
  // Removed when it runs, which is what `once` is.
  int32_t once;
};

static void add(TsListener **head, void *cb, int once) {
  TsListener *l = calloc(1, sizeof *l);
  if (!l) trap("out of memory registering a listener");
  ts_obj_dup(cb);
  l->cb = cb;
  l->once = once;
  // Appended, because node calls listeners in the order they were registered
  // and that order is observable: `on("listening", a)` before a `listen`
  // callback `b` has to run `a` first.
  while (*head) head = &(*head)->next;
  *head = l;
}

// Node matches by function identity and removes one. A lambda written at the
// `off` call is a different closure from the one that was registered, so it
// removes nothing there and nothing here.
static void remove_one(TsListener **head, void *cb) {
  for (; *head; head = &(*head)->next) {
    if ((*head)->cb != cb) continue;
    TsListener *dead = *head;
    *head = dead->next;
    ts_closure_drop(dead->cb);
    free(dead);
    return;
  }
}

void tsi_listen(TsListener **head, void *cb, int32_t mode) {
  if (mode == TS_LISTEN_OFF) remove_one(head, cb);
  else add(head, cb, mode == TS_LISTEN_ONCE);
}

int tsi_listening(const TsListener *head) { return head != NULL; }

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
      void (*f)(void *) = (void (*)(void *))c->code;
      f(c->env);
      break;
    }
    case 1: {
      void (*f)(void *, void *) = (void (*)(void *, void *))c->code;
      f(c->env, args[0]);
      break;
    }
    case 2: {
      void (*f)(void *, void *, void *) =
          (void (*)(void *, void *, void *))c->code;
      f(c->env, args[0], args[1]);
      break;
    }
    // `EventSource`'s `message`, which is the widest event there is: the
    // data, the name the server chose for it, and the id it carried.
    case 3: {
      void (*f)(void *, void *, void *, void *) =
          (void (*)(void *, void *, void *, void *))c->code;
      f(c->env, args[0], args[1], args[2]);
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
// The two shapes whose arguments are not all pointers. Each walks the same
// list with the same rules; what differs is the type the call goes through,
// which has to be the one the listener was compiled as.
#define TSI_EMIT_SHAPE(name, params, call)                            \
  void name params {                                                  \
    int count = 0;                                                    \
    for (TsListener *l = *head; l; l = l->next) count++;               \
    if (!count) return;                                               \
    void *inline_cbs[4];                                              \
    void **cbs = count <= 4 ? inline_cbs : malloc((size_t)count * sizeof *cbs); \
    if (!cbs) trap("out of memory emitting an event");                \
    int taken = 0;                                                    \
    TsListener **link = head;                                         \
    while (*link) {                                                   \
      TsListener *l = *link;                                          \
      ts_obj_dup(l->cb);                                              \
      cbs[taken++] = l->cb;                                           \
      if (l->once) {                                                  \
        *link = l->next;                                              \
        ts_closure_drop(l->cb);                                       \
        free(l);                                                      \
        continue;                                                     \
      }                                                               \
      link = &l->next;                                                \
    }                                                                 \
    for (int i = 0; i < taken; i++) {                                 \
      TsClosureRef *c = cbs[i];                                       \
      call;                                                           \
    }                                                                 \
    for (int i = 0; i < taken; i++) ts_closure_drop(cbs[i]);          \
    if (cbs != inline_cbs) free(cbs);                                 \
  }

TSI_EMIT_SHAPE(tsi_emit_data,
               (TsListener **head, void *bytes, bool binary),
               ((void (*)(void *, void *, bool))c->code)(c->env, bytes, binary))

TSI_EMIT_SHAPE(tsi_emit_close,
               (TsListener **head, double code, void *reason),
               ((void (*)(void *, double, void *))c->code)(c->env, code, reason))

void tsi_emit(TsListener **head, void *const *args, int32_t n) {
  int count = 0;
  for (TsListener *l = *head; l; l = l->next) count++;
  if (!count) return;

  // Few events have more than a listener or two, so the common case does not
  // reach the allocator.
  void *inline_cbs[4];
  void **cbs = count <= 4 ? inline_cbs : malloc((size_t)count * sizeof *cbs);
  if (!cbs) trap("out of memory emitting an event");

  int taken = 0;
  TsListener **link = head;
  while (*link) {
    TsListener *l = *link;
    // Held, so that the closure survives the list being freed by one of the
    // listeners in it.
    ts_obj_dup(l->cb);
    cbs[taken++] = l->cb;
    if (l->once) {
      *link = l->next;
      ts_closure_drop(l->cb);
      free(l);
      continue;
    }
    link = &l->next;
  }

  for (int i = 0; i < taken; i++) {
    call_one(cbs[i], args, n);
  }
  for (int i = 0; i < taken; i++) {
    ts_closure_drop(cbs[i]);
  }
  if (cbs != inline_cbs) free(cbs);
}

void tsi_emit0(TsListener **head) { tsi_emit(head, NULL, 0); }

void tsi_emit1(TsListener **head, void *arg) { tsi_emit(head, &arg, 1); }
