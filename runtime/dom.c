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
  if ((int64_t)len > dom_room_cap) {
    char *grown = realloc(dom_room, (size_t)len);
    if (!grown) return NULL;
    dom_room = grown;
    dom_room_cap = len;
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
// the number is what comes back when the event fires. The table is grown
// rather than reused, because a page that removes a listener and adds
// another must not be handed the same number for both: an event already in
// flight would land on the new one.
typedef struct {
  void *closure;
  int32_t live;
} DomListener;

static DomListener *dom_listeners;
static int32_t dom_listener_count;
static int32_t dom_listener_cap;

static int32_t dom_listener_new(void *closure) {
  if (dom_listener_count == dom_listener_cap) {
    int32_t cap = dom_listener_cap ? dom_listener_cap * 2 : 16;
    DomListener *grown = realloc(dom_listeners, (size_t)cap * sizeof(DomListener));
    if (!grown) tsi_throw_message("out of memory adding an event listener");
    dom_listeners = grown;
    dom_listener_cap = cap;
  }
  int32_t at = dom_listener_count++;
  dom_listeners[at].closure = closure;
  dom_listeners[at].live = 1;
  ts_obj_dup(closure);
  return at + 1;
}

// The page fired one. The event is a handle this side wraps, hands to the
// closure and then releases, so a listener that keeps the event keeps the
// page's entry alive with it.
TS_WEB_EXPORT("tsllvm_dom_fire") void tsi_web_dom_fire(int32_t id, int32_t event) {
  if (id <= 0 || id > dom_listener_count) return;
  DomListener *l = &dom_listeners[id - 1];
  if (!l->live) {
    tsi_web_js_drop(event);
    return;
  }
  TsJsValue *v = tsi_js_wrap(event);
  TsClosureRef *c = l->closure;
  ((void (*)(void *, void *, int64_t))c->code)(c->env, v, 1);
  ts_js_drop(v);
}

// `addEventListener`, which is the one member of the surface that takes a
// function. It is written by hand rather than generated because a closure is
// not a value the page can hold: what crosses is the number above.
double ts_dom_add_listener(TsJsValue *target, TsString *type, void *closure, int32_t once) {
  int32_t id = dom_listener_new(closure);
  tsi_web_dom_listen(tsi_js_idx(target), tsi_bytes(type), (int32_t)type->len, id, once);
  return (double)id;
}

// `removeEventListener`, by the number `addEventListener` answered. The
// closure is released here and the slot stays taken, for the reason above.
void ts_dom_remove_listener(TsJsValue *target, TsString *type, double id) {
  int32_t at = (int32_t)id;
  if (at <= 0 || at > dom_listener_count) return;
  DomListener *l = &dom_listeners[at - 1];
  if (!l->live) return;
  l->live = 0;
  tsi_web_dom_unlisten(tsi_js_idx(target), tsi_bytes(type), (int32_t)type->len, at);
  ts_closure_drop(l->closure);
  l->closure = NULL;
}

// ------------------------------------------------------------- the roots

// Where a handle comes from. Everything else in the surface is reached
// through one of these two, which is what a page's own globals are.
TsJsValue *ts_dom_window(void) { return tsi_js_wrap(tsi_web_dom_window()); }
TsJsValue *ts_dom_document(void) { return tsi_js_wrap(tsi_web_dom_document()); }
