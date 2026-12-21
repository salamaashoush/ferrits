// The Web platform's event objects. See `event.h` for why there is one struct
// and four surfaces.
//
// Every accessor answering a counted value takes a reference before it hands
// it over: what a program does with `ev.data` is its own, and the event goes
// on holding what it carries until the event itself goes.
#include "event.h"

#include "arraybuffer.h"
#include "blob.h"
#include "collections.h"
#include "except.h"
#include "text.h"

#include <math.h>
#include <string.h>

enum { EV_PLAIN = 0, EV_MESSAGE = 1, EV_CLOSE = 2, EV_ERROR = 3, EV_CUSTOM = 4 };

struct TsEvent {
  int32_t rc;
  int32_t kind;
  // What a program's own subclass keeps beside the event: an object the
  // compiler laid out, owned by the event and released with it. At this
  // offset in every value a class may extend, which is where the emitter
  // reads it from; `tsi_native_ext` is the same read.
  void *ext;
  int32_t which;
  int32_t data_kind;
  TsString *type;
  // A message's payload, under whichever `data_kind` names, released through
  // `data_ops`: a port's is the `unknown` cell the message crossed as.
  void *data;
  const TsElemOps *data_ops;
  TsString *origin;
  TsString *last_id;
  // A close: the code both ends settled on and the reason with it.
  TsString *reason;
  int32_t code;
  int32_t clean;
  int32_t prevented;
  // What the constructor was told, rather than the constant an event a socket
  // fires answers: `preventDefault` does nothing unless `cancelable`, and
  // `dispatchEvent` answers whether it did.
  int32_t bubbles;
  int32_t cancelable;
  // `composed` travels the same way and decides nothing here: it says whether
  // an event would cross a shadow boundary, and there is no tree to cross.
  // Answering what the constructor was told is still what a program sees.
  int32_t composed;
  // Whether the platform fired this or a program constructed it. Node's rule
  // exactly: `new Event("x").isTrusted` is false and the `abort` an
  // `AbortController` fires is true.
  int32_t trusted;
  // `NONE` outside a dispatch and `AT_TARGET` inside one. There is no tree, so
  // those are the only two an event here is ever in.
  int32_t phase;
  // Set by `stopImmediatePropagation`, which is the one of the two that does
  // anything here: the walk stops before the next listener on the same object.
  // `stopPropagation` is about a tree there is none of.
  int32_t stopped;
  // `performance.now()` at construction, which is what node reports and the
  // only member here whose value an example cannot pin.
  double time_stamp;
  // An error: its message, where it was raised, and what was thrown, which
  // is the program's own `Error` where a socket fired it and whatever a
  // constructor was handed otherwise. `error_ops` says which, so the read
  // boxes it as the `unknown` node types it and only a program reading it
  // needs the encoding that takes.
  TsString *message;
  TsString *filename;
  double lineno;
  double colno;
  void *error;
  const TsElemOps *error_ops;
  // A `CustomEvent`'s payload, held as an `unknown`, which is the honest type
  // for a value the program chose and nothing here knows the shape of. Node
  // types it `any`.
  void *detail;
  TsEventTarget *target;
  TsEventTarget *current_target;
  TsEventTarget *source;
  TsArray *ports;
};

// The head every value a program's class may extend begins with, which is
// what lets one attach and one release serve all of them.
typedef struct {
  int32_t rc;
  int32_t kind;
  void *ext;
} TsNativeHead;

// A subclass's fields handed to the value they extend, which owns them from
// here on: the constructor's own reference to the block is this one.
void ts_native_attach(void *native, void *ext) {
  ((TsNativeHead *)native)->ext = ext;
}

// The block is a class the compiler laid out in a hierarchy, so its first
// word is its vtable, and slot zero of that is the block's exact release.
void tsi_native_release(void *ext) {
  if (!ext) return;
  void (*release)(void *) = (void (*)(void *))(*(void ***)ext)[0];
  release(ext);
}

static void event_data_drop(TsEvent *e) {
  if (!e->data) return;
  switch (e->data_kind) {
    case TS_EVDATA_STRING: ts_str_drop(e->data); break;
    case TS_EVDATA_BUFFER: ts_buffer_drop(e->data); break;
    case TS_EVDATA_VALUE:
      if (e->data_ops && e->data_ops->drop) e->data_ops->drop(e->data);
      else ts_str_drop(e->data);
      break;
    default: ts_blob_drop(e->data); break;
  }
  e->data = NULL;
}

void ts_event_dup(void *p) {
  TsEvent *e = p;
  if (!e || e->rc == TS_RC_PERSISTENT) return;
  e->rc++;
}

void ts_event_drop(void *p) {
  TsEvent *e = p;
  if (!e || e->rc == TS_RC_PERSISTENT) return;
  if (--e->rc > 0) return;
  tsi_native_release(e->ext);
  event_data_drop(e);
  if (e->type) ts_str_drop(e->type);
  if (e->origin) ts_str_drop(e->origin);
  if (e->last_id) ts_str_drop(e->last_id);
  if (e->reason) ts_str_drop(e->reason);
  if (e->message) ts_str_drop(e->message);
  if (e->filename) ts_str_drop(e->filename);
  if (e->error && e->error_ops) e->error_ops->drop(e->error);
  if (e->detail) tsi_unknown_ops->drop(e->detail);
  if (e->target) ts_target_drop(e->target);
  if (e->current_target) ts_target_drop(e->current_target);
  if (e->source) ts_target_drop(e->source);
  if (e->ports) ts_array_drop(e->ports);
  ts_free(e, (int64_t)sizeof(TsEvent));
}

TS_ELEM_OPS(ts_elem_event, void, ts_event_dup, ts_event_drop);

static TsEvent *event_alloc(const char *type, int32_t which) {
  TsEvent *e = ts_alloc((int64_t)sizeof(TsEvent));
  memset(e, 0, sizeof *e);
  e->rc = 1;
  e->kind = TS_OBJ_EVENT;
  e->which = which;
  e->type = ts_str_new_lit(type);
  return e;
}

TsEvent *tsi_event_new(const char *type) {
  return event_alloc(type, EV_PLAIN);
}

TsEvent *tsi_message_event(int32_t data_kind, void *data, TsString *origin,
                           TsString *last_id) {
  TsEvent *e = event_alloc("message", EV_MESSAGE);
  e->data_kind = data_kind;
  e->data = data;
  if (data) {
    switch (data_kind) {
      case TS_EVDATA_STRING: ts_str_dup(data); break;
      case TS_EVDATA_BUFFER: ts_buffer_dup(data); break;
      default: ts_blob_dup(data); break;
    }
  }
  e->origin = origin ? origin : ts_str_new_lit("");
  if (origin) ts_str_dup(origin);
  e->last_id = last_id ? last_id : ts_str_new_lit("");
  if (last_id) ts_str_dup(last_id);
  return e;
}

TsEvent *tsi_port_event(void *cell) {
  TsEvent *e = event_alloc("message", EV_MESSAGE);
  e->data_kind = TS_EVDATA_VALUE;
  if (cell) {
    e->data = cell;
    e->data_ops = tsi_unknown_ops;
    tsi_unknown_ops->dup(cell);
  }
  e->origin = ts_str_new_lit("");
  e->last_id = ts_str_new_lit("");
  return e;
}

TsEvent *tsi_close_event(int32_t code, TsString *reason, int32_t clean) {
  TsEvent *e = event_alloc("close", EV_CLOSE);
  e->code = code;
  e->reason = reason ? reason : ts_str_new_lit("");
  if (reason) ts_str_dup(reason);
  e->clean = clean ? 1 : 0;
  return e;
}

TsEvent *tsi_error_event(TsString *message, void *error) {
  TsEvent *e = event_alloc("error", EV_ERROR);
  e->message = message ? message : ts_str_new_lit("");
  if (message) ts_str_dup(message);
  if (error && tsi_error_ops) {
    ts_obj_dup(error);
    e->error = error;
    e->error_ops = tsi_error_ops;
  }
  return e;
}

// The two a program constructs itself, whose name is a value rather than a
// literal the runtime wrote.
// The clock `performance.now()` reads, which is `sys.c`'s and which no header
// exports: nothing else in the runtime has needed one.
double ts_perf_now(void);

static TsEvent *event_of(TsString *type, int32_t which) {
  TsEvent *e = ts_alloc((int64_t)sizeof(TsEvent));
  memset(e, 0, sizeof *e);
  e->rc = 1;
  e->kind = TS_OBJ_EVENT;
  e->which = which;
  e->type = type ? type : ts_str_new_lit("");
  if (type) ts_str_dup(type);
  // Trusted by default, because every builder but the two a program calls is
  // the platform firing one. `ts_event_new` and `ts_custom_event_new` clear it.
  e->trusted = 1;
  e->time_stamp = ts_perf_now();
  return e;
}

TsEvent *ts_event_new(TsString *type, int32_t bubbles, int32_t cancelable,
                      int32_t composed) {
  TsEvent *e = event_of(type, EV_PLAIN);
  e->bubbles = bubbles ? 1 : 0;
  e->cancelable = cancelable ? 1 : 0;
  e->composed = composed ? 1 : 0;
  e->trusted = 0;
  return e;
}

// `new ErrorEvent(type, init)`. What an init left out is node's default: an
// empty message and filename, zero for the position, and `undefined` for the
// error, which arrives here as the null an absent `unknown` is.
TsEvent *ts_error_event_new(TsString *type, int32_t bubbles, int32_t cancelable,
                            int32_t composed, TsString *message, TsString *filename,
                            double lineno, double colno, void *error) {
  TsEvent *e = event_of(type, EV_ERROR);
  e->bubbles = bubbles ? 1 : 0;
  e->cancelable = cancelable ? 1 : 0;
  e->composed = composed ? 1 : 0;
  e->trusted = 0;
  e->message = message ? message : ts_str_new_lit("");
  if (message) ts_str_dup(message);
  e->filename = filename ? filename : ts_str_new_lit("");
  if (filename) ts_str_dup(filename);
  e->lineno = lineno;
  e->colno = colno;
  if (error) {
    tsi_unknown_ops->dup(error);
    e->error = error;
    e->error_ops = tsi_unknown_ops;
  }
  return e;
}

// A program's subclass of `Event`: the event exists before its constructor
// runs, so the fields the subclass adds have somewhere to be, and `super(...)`
// is what makes it the event it was asked to be.
TsEvent *ts_event_blank(void) {
  return event_of(NULL, EV_PLAIN);
}

void ts_event_init(TsEvent *e, TsString *type, int32_t bubbles, int32_t cancelable,
                   int32_t composed) {
  if (type) ts_str_dup(type);
  if (e->type) ts_str_drop(e->type);
  e->type = type ? type : ts_str_new_lit("");
  e->bubbles = bubbles ? 1 : 0;
  e->cancelable = cancelable ? 1 : 0;
  e->composed = composed ? 1 : 0;
  e->trusted = 0;
}

TsEvent *ts_custom_event_new(TsString *type, int32_t bubbles,
                             int32_t cancelable, int32_t composed,
                             void *detail) {
  TsEvent *e = event_of(type, EV_CUSTOM);
  e->bubbles = bubbles ? 1 : 0;
  e->cancelable = cancelable ? 1 : 0;
  e->composed = composed ? 1 : 0;
  e->trusted = 0;
  e->detail = detail;
  if (detail) tsi_unknown_ops->dup(detail);
  return e;
}

TsEvent *ts_close_event_new(TsString *type, int32_t bubbles, int32_t cancelable,
                            int32_t composed, int32_t was_clean, double code,
                            TsString *reason) {
  TsEvent *e = event_of(type, EV_CLOSE);
  e->bubbles = bubbles ? 1 : 0;
  e->cancelable = cancelable ? 1 : 0;
  e->composed = composed ? 1 : 0;
  e->trusted = 0;
  e->clean = was_clean ? 1 : 0;
  e->code = isfinite(code) ? (int32_t)fmod(trunc(code), 65536.0) : 0;
  e->reason = reason ? reason : ts_str_new_lit("");
  if (reason) ts_str_dup(reason);
  return e;
}

TsEvent *ts_message_event_new(TsString *type, int32_t bubbles, int32_t cancelable,
                              int32_t composed, int64_t data_kind, void *data_raw,
                              void *data_unknown, TsString *origin,
                              TsString *last_id, TsEventTarget *source,
                              TsArray *ports) {
  TsEvent *e = event_of(type, EV_MESSAGE);
  e->bubbles = bubbles ? 1 : 0;
  e->cancelable = cancelable ? 1 : 0;
  e->composed = composed ? 1 : 0;
  e->trusted = 0;
  e->data_kind = (int32_t)data_kind;
  if (data_kind == TS_EVDATA_VALUE) {
    if (data_unknown) {
      tsi_unknown_ops->dup(data_unknown);
      e->data = data_unknown;
      e->data_ops = tsi_unknown_ops;
    }
  } else {
    e->data = data_raw;
    if (data_raw) {
      switch (data_kind) {
        case TS_EVDATA_STRING: ts_str_dup(data_raw); break;
        case TS_EVDATA_BUFFER: ts_buffer_dup(data_raw); break;
        default: ts_blob_dup(data_raw); break;
      }
    }
    if (data_unknown) {
      tsi_unknown_ops->dup(data_unknown);
      e->detail = data_unknown;
    }
  }
  e->origin = origin ? origin : ts_str_new_lit("");
  if (origin) ts_str_dup(origin);
  e->last_id = last_id ? last_id : ts_str_new_lit("");
  if (last_id) ts_str_dup(last_id);
  if (source && (void *)source != tsi_null) {
    ts_target_dup(source);
    e->source = source;
  }
  if (ports) {
    TsArray *copy = ts_array_new(TS_PTR, 0, &ts_elem_target);
    for (int64_t i = 0; i < ports->len; i++) {
      TsEventTarget *p = NULL;
      memcpy(&p, ports->data + (size_t)i * sizeof(TsEventTarget *), sizeof(p));
      if (p) ts_target_dup(p);
      ts_store_ptr(ts_array_push_slot(copy), p);
    }
    e->ports = copy;
  }
  return e;
}

// ------------------------------------------------------- the dispatch window
//
// What `eventPhase` and `stopImmediatePropagation` are about, and the only
// thing either needs: an event is `AT_TARGET` while its listeners are running
// and `NONE` otherwise, and a listener that stops the walk is a flag the walk
// reads before the next one.
//
// One function rather than three because the emitter takes it as a hook and
// is not allowed to know what an event is: `TSI_EV_ENTER` opens the window,
// `TSI_EV_LEAVE` closes it, and `TSI_EV_STOPPED` asks whether to go on.
int32_t tsi_event_phase(void *p, int32_t what) {
  TsEvent *e = p;
  if (!e) return 0;
  switch (what) {
    case TSI_EV_ENTER:
      e->phase = 2;
      e->stopped = 0;
      return 0;
    case TSI_EV_LEAVE:
      e->phase = 0;
      return 0;
    default:
      return e->stopped;
  }
}

double ts_event_time_stamp(TsEvent *e) { return e ? e->time_stamp : 0; }
double ts_event_phase_of(TsEvent *e) { return e ? (double)e->phase : 0; }
int32_t ts_event_is_trusted(TsEvent *e) { return e ? e->trusted : 0; }
int32_t ts_event_composed(TsEvent *e) { return e ? e->composed : 0; }

// There is no tree, so this stops nothing and says so by doing nothing. Node's
// answer for an event dispatched at one object is the same: the walk it would
// have stopped is over listeners on other objects, and there are none.
void ts_event_stop_propagation(TsEvent *e) { (void)e; }

void ts_event_stop_immediate(TsEvent *e) {
  if (e) e->stopped = 1;
}

// ------------------------------------------------------------ the accessors

static TsString *borrowed(TsString *s) {
  TsString *out = s ? s : ts_str_new_lit("");
  if (s) ts_str_dup(out);
  return out;
}

TsString *ts_event_type(TsEvent *e) { return borrowed(e->type); }

// Both are zero on everything a socket fires: such an event has no tree to
// travel up and no default to stop, and the constructor is the only thing that
// ever sets either. `preventDefault` on an event that is not cancelable does
// nothing, here and in the standard.
int32_t ts_event_bubbles(TsEvent *e) { return e->bubbles; }
int32_t ts_event_cancelable(TsEvent *e) { return e->cancelable; }
int32_t ts_event_default_prevented(TsEvent *e) { return e->prevented; }
void ts_event_prevent_default(TsEvent *e) {
  if (ts_event_cancelable(e)) e->prevented = 1;
}
int32_t ts_event_get_cancel_bubble(TsEvent *e) { return e->stopped ? 1 : 0; }
void ts_event_set_cancel_bubble(TsEvent *e, int32_t on) {
  if (on) e->stopped = 1;
}
int32_t ts_event_get_return_value(TsEvent *e) { return e->prevented ? 0 : 1; }
void ts_event_set_return_value(TsEvent *e, int32_t ok) {
  if (!ok && ts_event_cancelable(e)) e->prevented = 1;
}

int64_t ts_event_data_kind(TsEvent *e) { return e->data_kind; }

TsString *ts_event_data_str(TsEvent *e) {
  return borrowed(e->data_kind == TS_EVDATA_STRING ? e->data : NULL);
}

void *ts_event_data_buffer(TsEvent *e) {
  if (e->data_kind != TS_EVDATA_BUFFER || !e->data) return NULL;
  ts_buffer_dup(e->data);
  return e->data;
}

void *ts_event_data_blob(TsEvent *e) {
  if (e->data_kind != TS_EVDATA_BLOB || !e->data) return NULL;
  ts_blob_dup(e->data);
  return e->data;
}

// A port's `data`, by what crossed. The checker knows which from the event's
// type, so each is a load; the value's reference is the caller's own.
void *ts_event_data_value(TsEvent *e) {
  if (e->data_kind != TS_EVDATA_VALUE) {
    if (!e->detail) return NULL;
    tsi_unknown_ops->dup(e->detail);
    return e->detail;
  }
  void *v = e->data;
  if (!v) return NULL;
  if (e->data_ops && e->data_ops->dup) e->data_ops->dup(v);
  else ts_str_dup(v);
  return v;
}

TsString *ts_event_origin(TsEvent *e) { return borrowed(e->origin); }
TsString *ts_event_last_id(TsEvent *e) { return borrowed(e->last_id); }

double ts_event_code(TsEvent *e) { return (double)e->code; }
TsString *ts_event_reason(TsEvent *e) { return borrowed(e->reason); }
int32_t ts_event_was_clean(TsEvent *e) { return e->clean; }

TsString *ts_event_message(TsEvent *e) { return borrowed(e->message); }

void *ts_event_error(TsEvent *e) {
  if (!e->error) return NULL;
  e->error_ops->dup(e->error);
  return ts_exc_unknown_of(e->error, e->error_ops);
}

TsString *ts_event_filename(TsEvent *e) { return borrowed(e->filename); }

double ts_event_lineno(TsEvent *e) { return e->lineno; }
double ts_event_colno(TsEvent *e) { return e->colno; }

void *ts_event_detail(TsEvent *e) {
  if (!e->detail) return NULL;
  tsi_unknown_ops->dup(e->detail);
  return e->detail;
}

TsString *tsi_event_type(TsEvent *e) { return e->type; }

// Which of the five surfaces an event is, asked of the value.
//
// One `TsEvent` serves all of them, so a listener handed an `Event` by an
// `EventTarget` has no other way to find out. A predicate per surface rather
// than the number in the field, so `abi-check` holds each against the table
// that names it.
int32_t ts_event_is_message(TsEvent *e) { return e->which == EV_MESSAGE; }
int32_t ts_event_is_close(TsEvent *e) { return e->which == EV_CLOSE; }
int32_t ts_event_is_error(TsEvent *e) { return e->which == EV_ERROR; }
int32_t ts_event_is_custom(TsEvent *e) { return e->which == EV_CUSTOM; }

// ---------------------------------------------------------- the target

// A registration. The name is on the entry rather than the list because an
// `EventTarget`'s set of names is open: nothing knows at compile time what a
// program will dispatch, so one list carries every name and the walk matches.
typedef struct TsTargetEntry TsTargetEntry;
struct TsTargetEntry {
  TsTargetEntry *next;
  TsString *type;
  void *cb;
  int32_t once;
  // Two ways a registration stops counting, and they are not the same one.
  // `off` is `removeEventListener`, and the standard says a listener taken off
  // during a dispatch is not called even where that dispatch already found it.
  // `spent` is a `once` listener a dispatch has taken: it still runs in that
  // one and is gone from every later one, which is why it cannot be `off`.
  int32_t off;
  int32_t spent;
};

struct TsEventTarget {
  int32_t rc;
  int32_t kind;
  // A program's subclass's fields, as `TsEvent.ext` is.
  void *ext;
  // Nested dispatches, so an entry a listener removed is unlinked when the
  // outermost walk ends rather than under the walk that is still reading it.
  int32_t walking;
  int32_t pad;
  TsTargetEntry *head;
};

TsEventTarget *ts_target_new(void) {
  TsEventTarget *t = ts_alloc((int64_t)sizeof(TsEventTarget));
  memset(t, 0, sizeof *t);
  t->rc = 1;
  t->kind = TS_OBJ_TARGET;
  return t;
}

static void entry_free(TsTargetEntry *e) {
  if (e->type) ts_str_drop(e->type);
  if (e->cb) ts_closure_drop(e->cb);
  free(e);
}

// Everything a dispatch stopped counting, once no dispatch is reading it.
static void purge(TsEventTarget *t) {
  if (t->walking) return;
  TsTargetEntry **link = &t->head;
  while (*link) {
    TsTargetEntry *e = *link;
    if (!e->off && !e->spent) {
      link = &e->next;
      continue;
    }
    *link = e->next;
    entry_free(e);
  }
}

void ts_target_dup(void *p) {
  TsEventTarget *t = p;
  if (!t || t->rc == TS_RC_PERSISTENT) return;
  t->rc++;
}

void ts_target_drop(void *p) {
  TsEventTarget *t = p;
  if (!t || t->rc == TS_RC_PERSISTENT) return;
  if (--t->rc > 0) return;
  tsi_native_release(t->ext);
  TsTargetEntry *e = t->head;
  t->head = NULL;
  while (e) {
    TsTargetEntry *next = e->next;
    entry_free(e);
    e = next;
  }
  ts_free(t, (int64_t)sizeof(TsEventTarget));
}

TS_ELEM_OPS_CHILD(ts_elem_target, void, ts_target_dup, ts_target_drop,
                  TSI_ANY_NONE, TS_CHILD_HEAD);

static int live(const TsTargetEntry *e) { return !e->off && !e->spent; }

void ts_target_add(TsEventTarget *t, TsString *type, void *cb, int32_t once) {
  if (!t || !cb) return;
  TsTargetEntry **link = &t->head;
  for (; *link; link = &(*link)->next) {
    TsTargetEntry *e = *link;
    // The standard deduplicates on the pair, which `on` does not: registering
    // one function twice for one name registers it once, and the options the
    // second registration carried are dropped with it.
    if (live(e) && ts_closure_identity(e->cb) == ts_closure_identity(cb)
        && ts_str_eq(e->type, type)) return;
  }
  TsTargetEntry *e = calloc(1, sizeof *e);
  if (!e) trap("out of memory registering a listener");
  e->type = type;
  if (type) ts_str_dup(type);
  ts_obj_dup(cb);
  e->cb = cb;
  e->once = once ? 1 : 0;
  *link = e;
}

void ts_target_remove(TsEventTarget *t, TsString *type, void *cb) {
  if (!t || !cb) return;
  for (TsTargetEntry *e = t->head; e; e = e->next) {
    if (!live(e) || ts_closure_identity(e->cb) != ts_closure_identity(cb)
        || !ts_str_eq(e->type, type)) continue;
    e->off = 1;
    purge(t);
    return;
  }
}

// The listeners registered for this event's name, run in registration order.
//
// Snapshotted before anything runs, and each closure held for the walk, for
// the reasons `emitter.c` gives: a listener may take the target down, may
// register another, and may remove another. What differs from that file is the
// standard's own rule on the last of those, which was read off node 26 rather
// than out of the specification: a listener removed while the dispatch is
// running is *not* called, and one registered while it is running is not
// either.
int32_t ts_target_dispatch(TsEventTarget *t, TsEvent *ev) {
  if (!t || !ev) return 1;
  if (ev->target) ts_target_drop(ev->target);
  ts_target_dup(t);
  ev->target = t;
  TsString *type = tsi_event_type(ev);
  int count = 0;
  for (TsTargetEntry *e = t->head; e; e = e->next)
    if (live(e) && ts_str_eq(e->type, type)) count++;
  if (count) {
    TsTargetEntry *inline_es[4];
    void *inline_cbs[4];
    TsTargetEntry **es =
        count <= 4 ? inline_es : malloc((size_t)count * sizeof *es);
    void **cbs = count <= 4 ? inline_cbs : malloc((size_t)count * sizeof *cbs);
    if (!es || !cbs) trap("out of memory dispatching an event");
    int taken = 0;
    for (TsTargetEntry *e = t->head; e && taken < count; e = e->next) {
      if (!live(e) || !ts_str_eq(e->type, type)) continue;
      ts_obj_dup(e->cb);
      cbs[taken] = e->cb;
      es[taken++] = e;
      // Spent before it runs, so a listener that dispatches the same name
      // again cannot see itself still registered.
      if (e->once) e->spent = 1;
    }
    t->walking++;
    if (ev->current_target) ts_target_drop(ev->current_target);
    ts_target_dup(t);
    ev->current_target = t;
    tsi_event_phase(ev, TSI_EV_ENTER);
    for (int i = 0; i < taken; i++) {
      if (es[i]->off) continue;
      TsClosureRef *c = cbs[i];
      ((void (*)(void *, void *, int64_t))c->code)(c->env, ev, 1);
      // `stopImmediatePropagation` stops the walk before the next listener on
      // the same object, which is the whole of what it can stop here.
      if (tsi_event_phase(ev, TSI_EV_STOPPED)) break;
    }
    tsi_event_phase(ev, TSI_EV_LEAVE);
    if (ev->current_target) {
      ts_target_drop(ev->current_target);
      ev->current_target = NULL;
    }
    t->walking--;
    for (int i = 0; i < taken; i++) ts_closure_drop(cbs[i]);
    if (es != inline_es) free(es);
    if (cbs != inline_cbs) free(cbs);
    purge(t);
  }
  return ts_event_cancelable(ev) && ts_event_default_prevented(ev) ? 0 : 1;
}

// The collector's three. A registration holds a closure and a closure holds
// what it captured, so a listener that captured the target it was registered
// on is a cycle counting cannot break; this is what lets the walk through it.
void tsi_target_trace(void *p, TsTrace *t) {
  TsEventTarget *target = p;
  for (TsTargetEntry *e = target->head; e; e = e->next) {
    tsi_trace_push(t, tsi_child_of(e->cb, TS_CHILD_OBJECT));
  }
  // A program's class over the target keeps its own fields in a block the
  // compiler laid out, and a listener it holds there is the same cycle.
  tsi_trace_push(t, tsi_child_of(target->ext, TS_CHILD_OBJECT));
}

// Everything not doomed with it: a doomed closure's reference is already
// spent, and everything else here is this object's to let go of.
void tsi_target_release(void *p) {
  TsEventTarget *t = p;
  // A doomed block is on the same list; any other is this target's to let go
  // of.
  if (t->ext && !tsi_doomed(tsi_child_of(t->ext, TS_CHILD_OBJECT)))
    tsi_native_release(t->ext);
  t->ext = NULL;
  TsTargetEntry *e = t->head;
  t->head = NULL;
  while (e) {
    TsTargetEntry *next = e->next;
    if (e->type) ts_str_drop(e->type);
    if (e->cb && !tsi_doomed(tsi_child_of(e->cb, TS_CHILD_OBJECT)))
      ts_closure_drop(e->cb);
    free(e);
    e = next;
  }
}

void tsi_target_free(void *p) {
  ts_free(p, (int64_t)sizeof(TsEventTarget));
}

TsEventTarget *ts_event_target(TsEvent *e) {
  if (e && e->target) {
    ts_target_dup(e->target);
    return e->target;
  }
  return (TsEventTarget *)tsi_null;
}

TsEventTarget *ts_event_current_target(TsEvent *e) {
  if (e && e->current_target) {
    ts_target_dup(e->current_target);
    return e->current_target;
  }
  return (TsEventTarget *)tsi_null;
}

TsArray *ts_event_composed_path(TsEvent *e) {
  TsArray *a = ts_array_new(TS_PTR, 0, &ts_elem_target);
  if (e && e->current_target) {
    ts_target_dup(e->current_target);
    ts_store_ptr(ts_array_push_slot(a), e->current_target);
  }
  return a;
}

TsEventTarget *ts_event_source(TsEvent *e) {
  if (e && e->source) {
    ts_target_dup(e->source);
    return e->source;
  }
  return (TsEventTarget *)tsi_null;
}

TsArray *ts_event_ports(TsEvent *e) {
  if (e) {
    if (!e->ports) e->ports = ts_array_new(TS_PTR, 0, &ts_elem_target);
    ts_array_dup(e->ports);
    return e->ports;
  }
  return ts_array_new(TS_PTR, 0, &ts_elem_target);
}
