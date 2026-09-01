// The Web platform's event objects: what `addEventListener` and the `on*`
// setters hand a listener, as against the positional arguments `on` hands one.
//
// One struct under four surfaces. `Event`, `MessageEvent`, `CloseEvent` and
// `ErrorEvent` differ in which fields are filled rather than in what a value
// is, which is the same argument that gives `Hash` and `Hmac` one `TsHash`;
// the type checker is what keeps a `CloseEvent`'s `code` off a `MessageEvent`,
// and it does that at compile time from the surface the listener declared.
//
// None of this owns a descriptor or leaves work on the loop.
#ifndef TS_EVENT_H
#define TS_EVENT_H

#include "rt.h"

typedef struct TsEvent TsEvent;

void ts_event_dup(void *p);
void ts_event_drop(void *p);
extern const TsElemOps ts_elem_event;

// Which of the three `MessageEvent.data` holds. The opcode decides whether it
// is text, and the socket's `binaryType` decides which of the other two binary
// is: that is a property of the socket rather than of the message, which is
// why `data` is a union read at the access rather than a type per event.
enum { TS_EVDATA_STRING = 0, TS_EVDATA_BUFFER = 1, TS_EVDATA_BLOB = 2 };

// Each takes a reference of its own to whatever it is given, so the caller
// still owns what it passed in.
TsEvent *tsi_event_new(const char *type);
TsEvent *tsi_message_event(int32_t data_kind, void *data, TsString *origin,
                           TsString *last_id);
TsEvent *tsi_close_event(int32_t code, TsString *reason, int32_t clean);
// `error` is the program's own `Error`, or NULL where it declares none.
TsEvent *tsi_error_event(TsString *message, void *error);

#endif
