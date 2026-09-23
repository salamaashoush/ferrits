// The Web platform's event objects and the thing they are dispatched at.
//
// One struct under five surfaces. `Event`, `MessageEvent`, `CloseEvent`,
// `ErrorEvent` and `CustomEvent` differ in which fields are filled rather than
// in what a value is, which is the same argument that gives `Hash` and `Hmac`
// one `TsHash`; the type checker is what keeps a `CloseEvent`'s `code` off a
// `MessageEvent`, and it does that at compile time from the surface the
// listener declared.
//
// `TsEventTarget` is the open-set half. Every other emitter here has a closed
// set of names, so `crates/tsllvm/src/api/event.rs` resolves each listener's signature at
// compile time and `runtime/emitter.c` keeps a list per event; an
// `EventTarget` is dispatched at with a name nothing knows in advance, so its
// registrations carry the name and a listener always takes one `Event`.
//
// None of this owns a descriptor or leaves work on the loop.
#ifndef TS_EVENT_H
#define TS_EVENT_H

#include "rt.h"

typedef struct TsEvent TsEvent;

void ts_event_dup(void *p);
void ts_event_drop(void *p);
extern const TsElemOps ts_elem_event;

// What `MessageEvent.data` holds. A socket's is one of the first three: the
// opcode decides whether it is text, and the socket's `binaryType` decides
// which of the other two binary is, which is a property of the socket rather
// than of the message and is why its `data` is a union read at the access.
// A port's is the last three, whatever the other end sent, and its type is
// the event's own, so the read is a load of the one the checker knows.
enum {
  TS_EVDATA_STRING = 0,
  TS_EVDATA_BUFFER = 1,
  TS_EVDATA_BLOB = 2,
  TS_EVDATA_NUM = 3,
  TS_EVDATA_BOOL = 4,
  TS_EVDATA_VALUE = 5
};

// Each takes a reference of its own to whatever it is given, so the caller
// still owns what it passed in.
TsEvent *tsi_event_new(const char *type);
TsEvent *tsi_message_event(int32_t data_kind, void *data, TsString *origin,
                           TsString *last_id);
// A port's message: a number or a boolean in `v`, or a counted value released
// through `ops`, a null `ops` being a shared string.
TsEvent *tsi_port_event(int32_t data_kind, double v, void *val, const TsElemOps *ops);
TsEvent *tsi_close_event(int32_t code, TsString *reason, int32_t clean);
// `error` is the program's own `Error`, or NULL where it declares none.
TsEvent *tsi_error_event(TsString *message, void *error);

// `new Event(type, { bubbles, cancelable })` and `new CustomEvent(type, {
// detail })`, which are the two a program constructs itself. The flags are
// stored rather than answered constant, because `preventDefault` does nothing
// on an event that is not cancelable and `dispatchEvent` answers whether it
// did anything.
TsEvent *ts_event_new(TsString *type, int32_t bubbles, int32_t cancelable,
                      int32_t composed);
TsEvent *ts_custom_event_new(TsString *type, int32_t bubbles,
                             int32_t cancelable, int32_t composed,
                             void *detail);
TsEvent *ts_error_event_new(TsString *type, int32_t bubbles, int32_t cancelable,
                            int32_t composed, TsString *message, TsString *filename,
                            double lineno, double colno, void *error);
// A program's own `class X extends Event`: the event made before the
// constructor runs, and what its `super(type, options)` makes of it.
TsEvent *ts_event_blank(void);
// The subclass's own fields, which the value owns and releases with itself.
void ts_native_attach(void *native, void *ext);
void tsi_native_release(void *ext);
void ts_event_init(TsEvent *e, TsString *type, int32_t bubbles, int32_t cancelable,
                   int32_t composed);

// What `tsi_event_phase` is being asked. The emitter takes it as a hook and
// never learns what an event is, so the three questions are one function.
enum { TSI_EV_ENTER = 1, TSI_EV_LEAVE = 0, TSI_EV_STOPPED = -1 };
int32_t tsi_event_phase(void *event, int32_t what);
void *ts_event_detail(TsEvent *e);
// The name it fired under, without a reference: what `dispatchEvent` matches
// registrations against, and it holds the event for the whole walk.
TsString *tsi_event_type(TsEvent *e);

// Which of the five surfaces an event is, for the one place its type cannot
// say: a listener an `EventTarget` handed an `Event` asking with `instanceof`.
int32_t ts_event_is_message(TsEvent *e);
int32_t ts_event_is_close(TsEvent *e);
int32_t ts_event_is_error(TsEvent *e);
int32_t ts_event_is_custom(TsEvent *e);

typedef struct TsEventTarget TsEventTarget;

TsEventTarget *ts_target_new(void);
void ts_target_dup(void *p);
void ts_target_drop(void *p);
extern const TsElemOps ts_elem_target;

// `addEventListener` deduplicates on the pair, which the standard requires and
// `on` does not: registering one function twice for one name registers it
// once. `removeEventListener` matches the same pair and takes the first.
void ts_target_add(TsEventTarget *t, TsString *type, void *cb, int32_t once);
void ts_target_remove(TsEventTarget *t, TsString *type, void *cb);
// Answers what the standard's `dispatchEvent` answers: false where a
// cancelable event had `preventDefault` called on it, true otherwise.
int32_t ts_target_dispatch(TsEventTarget *t, TsEvent *ev);

// The collector's three, for the one runtime value besides an array that it
// walks. A registration holds a closure, and a listener that captured the
// target it is registered on is the cycle every emitter makes.
void tsi_target_trace(void *p, TsVisit visit);
void tsi_target_release(void *p);
void tsi_target_free(void *p);

#endif
