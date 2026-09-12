// The DOM, which is the page's own objects held by number.
//
// A JavaScript value has no shape a WebAssembly module can hold. What crosses
// is an index into a table the page keeps, and what this side holds is a
// `TsJsValue`: a counted object with that index in it, whose drop tells the
// page to forget the entry. That is the whole value model, and every call
// under `tsllvm:dom` is a call over it. One type for every interface rather
// than one per interface: which interface a handle is, is the TypeScript over
// it in `lib/@tsllvm/dom/`, where an `Element` is a class holding one of
// these, exactly as a `Texture` is a class holding raylib's handle.
//
// Three things cross beside a handle, and each has one rule.
//
//   a string in    the bytes and their length, which the page decodes
//   a string out   the page writes into the room below and answers its
//                  length, or -1 for the `null` a nullable member may
//                  answer; it calls `tsllvm_dom_room` from inside the
//                  import, which is a module re-entered from a page and
//                  is what wasm-bindgen's own allocator call is
//   a listener     a closure this file keeps and the page calls back by
//                  number, with the event as a handle
//
// `runtime/dom_api.c` is the generated half, one wrapper per member, and
// `runtime/browser/genidl.py` writes it from the WebIDL beside it.

#include "dom.h"

#include "async.h"
#include "collections.h"
#include "except.h"
#include "rt.h"
#include "text.h"

#include <stdlib.h>
#include <string.h>

// ------------------------------------------------------------ the value

// Index 0 is the `null` a nullable member answers, and it is the runtime's
// own sentinel rather than a null pointer, since that is what a `T | null`
// value is everywhere else here.
TsJsValue *tsi_js_wrap(int32_t idx) {
  if (idx == 0) return tsi_null;
  TsJsValue *v = ts_alloc((int64_t)sizeof(TsJsValue));
  v->rc = 1;
  v->kind = TS_OBJ_JS;
  v->idx = idx;
  return v;
}

int32_t tsi_js_idx(const TsJsValue *v) { return v && (const void *)v != tsi_null ? v->idx : 0; }

void ts_js_dup(void *p) {
  TsJsValue *v = p;
  if (v && p != tsi_null) v->rc++;
}

void ts_js_drop(void *p) {
  TsJsValue *v = p;
  if (!v || p == tsi_null || --v->rc > 0) return;
  // The page's entry goes with the last reference here, which is what makes
  // a handle nobody holds collectable there.
  tsi_web_js_drop(v->idx);
  ts_free(v, (int64_t)sizeof(TsJsValue));
}

TS_ELEM_OPS(ts_elem_js, void, ts_js_dup, ts_js_drop);

// ------------------------------------------------------------- the room

// Where the page writes a string it is answering with. It asks for the room
// from inside the import, fills it, and answers the length; this side reads
// it the moment the import returns, so one buffer serves every call and
// nothing else runs in between.
static char *dom_room;
static int64_t dom_room_cap;

TS_WEB_EXPORT("tsllvm_dom_room") char *tsi_web_dom_room(int32_t len) {
  if (len < 0) return NULL;
  // A payload of no bytes still wants a pointer that is not null, which is
  // the page's test for "no room", so the room is never smaller than one.
  if ((int64_t)len > dom_room_cap || !dom_room) {
    int64_t want = len > 0 ? len : 1;
    char *grown = realloc(dom_room, (size_t)want);
    if (!grown) return NULL;
    dom_room = grown;
    dom_room_cap = want;
  }
  return dom_room;
}

TsString *tsi_js_string(int32_t len) {
  if (len < 0) return tsi_null;
  char *buf = tsi_bump_k((size_t)len + 1, TS_K_STR_DATA);
  memcpy(buf, dom_room, (size_t)len);
  buf[len] = '\0';
  return tsi_str_alloc(buf, len);
}

// ---------------------------------------------------------- the listeners

// A listener is a closure this side keeps and a number the page holds, and
// the number is what comes back when the event fires. IDs never repeat, so
// a delayed event cannot reach a replacement. An ID is chosen only when its
// low bits name a free slot; doubling the table preserves that uniqueness.
typedef struct {
  void *closure;
  int32_t id;
  int32_t once;
} DomListener;

static DomListener *dom_listeners;
static int32_t dom_listener_count;
static int32_t dom_listener_cap;
static uint32_t dom_listener_next = 1;

static DomListener *dom_listener(int32_t id) {
  if (id <= 0 || !dom_listener_cap) return NULL;
  DomListener *l = &dom_listeners[id & (dom_listener_cap - 1)];
  return l->id == id ? l : NULL;
}

int32_t tsi_dom_listener_new(void *closure) {
  if (dom_listener_count >= dom_listener_cap / 2) {
    if (dom_listener_cap >= INT32_MAX / 2)
      tsi_throw_message("too many active DOM callbacks");
    int32_t cap = dom_listener_cap ? dom_listener_cap * 2 : 16;
    DomListener *grown = calloc((size_t)cap, sizeof(DomListener));
    if (!grown) tsi_throw_message("out of memory adding an event listener");
    for (int32_t i = 0; i < dom_listener_cap; i++) {
      DomListener l = dom_listeners[i];
      if (l.id) grown[l.id & (cap - 1)] = l;
    }
    free(dom_listeners);
    dom_listeners = grown;
    dom_listener_cap = cap;
  }
  int32_t id;
  DomListener *l;
  do {
    if (dom_listener_next > INT32_MAX) tsi_throw_message("DOM callback IDs exhausted");
    id = (int32_t)dom_listener_next++;
    l = &dom_listeners[id & (dom_listener_cap - 1)];
  } while (l->id);
  *l = (DomListener){.closure = closure, .id = id};
  dom_listener_count++;
  ts_obj_dup(closure);
  return id;
}

TS_WEB_EXPORT("tsllvm_dom_forget") void tsi_web_dom_forget(int32_t id) {
  DomListener *l = dom_listener(id);
  if (!l) return;
  void *closure = l->closure;
  *l = (DomListener){0};
  dom_listener_count--;
  ts_closure_drop(closure);
}

typedef struct {
  TsClosureRef *closure;
  TsJsValue *value;
  TsArray *entries;
} DomCall;

TS_WEB_EXPORT("tsllvm_dom_release") void tsi_web_dom_release(DomCall *call) {
  if (!call) return;
  ts_closure_drop(call->closure);
  ts_js_drop(call->value);
  ts_array_drop(call->entries);
  ts_free(call, sizeof(*call));
}

// JavaScript owns this invocation until its export returns or rejects. C's
// cleanup attribute emits the Itanium landingpad form even under wasm EH;
// the browser's try/finally also covers foreign throws and JSPI suspension.
TS_WEB_EXPORT("tsllvm_dom_prepare") DomCall *tsi_web_dom_prepare(int32_t id, int32_t value,
                                                               int32_t len, int32_t consume) {
  DomCall *call = ts_alloc(sizeof(*call));
  call->value = tsi_js_wrap(value);
  call->entries = len >= 0 ? tsi_js_value_array(len) : NULL;
  DomListener *l = dom_listener(id);
  if (!l) {
    tsi_web_dom_release(call);
    return NULL;
  }
  call->closure = l->closure;
  ts_obj_dup(call->closure);
  if (consume || l->once) tsi_web_dom_forget(id);
  return call;
}

TS_WEB_EXPORT("tsllvm_dom_fire") void tsi_web_dom_fire(DomCall *call) {
  TsClosureRef *c = call->closure;
  ((void (*)(void *, void *, int64_t))c->code)(c->env, call->value, 1);
}

// `addEventListener`, which is the one member of the surface that takes a
// function. It is written by hand rather than generated because a closure is
// not a value the page can hold: what crosses is the number above.
double ts_dom_add_listener(TsJsValue *target, TsString *type, void *closure, int32_t once) {
  int32_t id = tsi_dom_listener_new(closure);
  dom_listener(id)->once = once;
  tsi_web_dom_listen(tsi_js_idx(target), tsi_bytes(type), (int32_t)type->len, id, once);
  return (double)id;
}

// `removeEventListener`, by the number `addEventListener` answered. The
// closure is released here; the slot is reusable but its ID is not.
void ts_dom_remove_listener(TsJsValue *target, TsString *type, double id) {
  int32_t at = (int32_t)id;
  if (!dom_listener(at)) return;
  tsi_web_dom_unlisten(tsi_js_idx(target), tsi_bytes(type), (int32_t)type->len, at);
  tsi_web_dom_forget(at);
}

// --------------------------------------------------------- the sequences

// A list the page wrote into the room: a count, then each item. Read the
// moment the import returns, as a string is.
static const char *dom_room_i32(const char *p, const char *end, int32_t *out) {
  if (p + 4 > end) return NULL;
  memcpy(out, p, 4);
  return p + 4;
}

TsArray *tsi_js_str_array(int32_t len) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  if (len < 4) return out;
  const char *p = dom_room;
  const char *end = dom_room + len;
  int32_t n = 0;
  p = dom_room_i32(p, end, &n);
  for (int32_t i = 0; p && i < n; i++) {
    int32_t sl = 0;
    p = dom_room_i32(p, end, &sl);
    if (!p || sl < 0 || p + sl > end) break;
    char *buf = tsi_bump_k((size_t)sl + 1, TS_K_STR_DATA);
    memcpy(buf, p, (size_t)sl);
    buf[sl] = '\0';
    ts_store_ptr(ts_array_push_slot(out), tsi_str_alloc(buf, sl));
    p += sl;
  }
  return out;
}

TsArray *tsi_js_value_array(int32_t len) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_js);
  if (len < 4) return out;
  const char *p = dom_room;
  const char *end = dom_room + len;
  int32_t n = 0;
  p = dom_room_i32(p, end, &n);
  for (int32_t i = 0; p && i < n; i++) {
    int32_t idx = 0;
    p = dom_room_i32(p, end, &idx);
    if (!p) break;
    ts_store_ptr(ts_array_push_slot(out), tsi_js_wrap(idx));
  }
  return out;
}

// ---------------------------------------------------------- the promises

// A promise the page holds, and the runtime's own that stands for it here.
// The page settles it by number when its own settles, which is a turn after
// the call that made it at the earliest, so the table holds a reference
// until then and the caller has its own.
typedef struct {
  int32_t id;
  int32_t kind;
  TsPromise *p;
} DomPromise;

static DomPromise *dom_promises;
static int32_t dom_promise_count;
static int32_t dom_promise_cap;

TsPromise *tsi_js_promise(int32_t id, int32_t kind) {
  TsPromise *p;
  switch (kind) {
    case TS_JSP_STR: p = tsi_promise_for_str(); break;
    case TS_JSP_OBJ: p = tsi_promise_for(&ts_elem_js); break;
    case TS_JSP_NUM: p = tsi_promise_for_num(); break;
    default: p = tsi_promise_for_void(); break;
  }
  if (dom_promise_count == dom_promise_cap) {
    int32_t cap = dom_promise_cap ? dom_promise_cap * 2 : 8;
    DomPromise *grown = realloc(dom_promises, (size_t)cap * sizeof(DomPromise));
    if (!grown) tsi_throw_message("out of memory waiting on the page");
    dom_promises = grown;
    dom_promise_cap = cap;
  }
  dom_promises[dom_promise_count++] = (DomPromise){id, kind, p};
  ts_promise_dup(p);
  return p;
}

// The page's promise settled. A rejection arrives as the error's name and
// message in the room, on two lines, and becomes an error of that name
// here, so `catch (e)` reads the browser's own `DOMException` name.
TS_WEB_EXPORT("tsllvm_dom_settle") void tsi_web_dom_settle(int32_t id, int32_t ok, int32_t a, double b) {
  int32_t at = -1;
  for (int32_t i = 0; i < dom_promise_count; i++) {
    if (dom_promises[i].id == id) {
      at = i;
      break;
    }
  }
  if (at < 0) return;
  DomPromise e = dom_promises[at];
  dom_promises[at] = dom_promises[--dom_promise_count];
  if (!ok) {
    char name[64];
    char message[512];
    size_t n = a < 0 ? 0 : (size_t)a;
    const char *nl = memchr(dom_room, '\n', n);
    size_t name_len = nl ? (size_t)(nl - dom_room) : n;
    size_t msg_len = nl ? n - name_len - 1 : 0;
    if (name_len >= sizeof name) name_len = sizeof name - 1;
    if (msg_len >= sizeof message) msg_len = sizeof message - 1;
    memcpy(name, dom_room, name_len);
    name[name_len] = '\0';
    memcpy(message, nl ? nl + 1 : dom_room + n, msg_len);
    message[msg_len] = '\0';
    void *err = tsi_error_named(name_len ? name : "Error", message);
    if (err) {
      tsi_promise_reject_owned(e.p, err);
    } else {
      tsi_promise_settle_error(e.p, message);
    }
  } else {
    switch (e.kind) {
      case TS_JSP_STR: tsi_promise_settle_ptr(e.p, tsi_js_string(a)); break;
      case TS_JSP_OBJ: tsi_promise_settle_ptr(e.p, tsi_js_wrap(a)); break;
      case TS_JSP_NUM: tsi_promise_settle_num(e.p, b); break;
      default: tsi_promise_settle_void(e.p); break;
    }
  }
  ts_promise_drop(e.p);
}

// ------------------------------------------------------------- the frames

// `requestAnimationFrame`, which is a listener fired once: the closure is
// kept under a number the page holds and the page calls back with the
// frame's time. The same table as the listeners, for the same reason its
// numbers are never reused.
double ts_dom_request_frame(TsJsValue *target, void *closure) {
  (void)target;
  int32_t id = tsi_dom_listener_new(closure);
  tsi_web_dom_raf(id);
  return (double)id;
}

void ts_dom_cancel_frame(TsJsValue *target, double id) {
  (void)target;
  int32_t at = (int32_t)id;
  if (!dom_listener(at)) return;
  tsi_web_dom_raf_cancel(at);
  tsi_web_dom_forget(at);
}

TS_WEB_EXPORT("tsllvm_dom_frame") void tsi_web_dom_frame(DomCall *call, double time) {
  TsClosureRef *c = call->closure;
  ((void (*)(void *, double, int64_t))c->code)(c->env, time, 1);
}

// ----------------------------------------------------------- the observers

void ts_dom_dispose_observer(TsJsValue *observer) {
  tsi_web_dom_dispose_observer(tsi_js_idx(observer));
}

TS_WEB_EXPORT("tsllvm_dom_notify") void tsi_web_dom_notify(DomCall *call) {
  TsClosureRef *c = call->closure;
  ((void (*)(void *, void *, void *, int64_t))c->code)(c->env, call->entries, call->value, 2);
}

// ------------------------------------------------------------ the staging

// A variadic of nodes and strings, `append(a, "b", c)`, crosses as a list
// the page keeps between two calls: each item is staged, then the member is
// called and takes the whole list, so the page's own method sees one call
// with every argument, as the standard has it. Nothing runs between the
// two, the module being one thread.
void ts_dom_stage_text(TsString *s) { tsi_web_dom_stage_text(tsi_bytes(s), (int32_t)s->len); }
void ts_dom_stage_node(TsJsValue *v) { tsi_web_dom_stage_node(tsi_js_idx(v)); }

// ------------------------------------------------------------- the roots

// Where a handle comes from. Everything else in the surface is reached
// through one of these two, which is what a page's own globals are.
TsJsValue *ts_dom_window(void) { return tsi_js_wrap(tsi_web_dom_window()); }
TsJsValue *ts_dom_document(void) { return tsi_js_wrap(tsi_web_dom_document()); }
