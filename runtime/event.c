// The Web platform's event objects. See `event.h` for why there is one struct
// and four surfaces.
//
// Every accessor answering a counted value takes a reference before it hands
// it over: what a program does with `ev.data` is its own, and the event goes
// on holding what it carries until the event itself goes.
#include "event.h"

#include "arraybuffer.h"
#include "blob.h"
#include "text.h"

#include <string.h>

enum { EV_PLAIN = 0, EV_MESSAGE = 1, EV_CLOSE = 2, EV_ERROR = 3 };

struct TsEvent {
  int32_t rc;
  int32_t kind;
  int32_t which;
  int32_t data_kind;
  TsString *type;
  // A message's payload, under whichever of the three `data_kind` names.
  void *data;
  TsString *origin;
  TsString *last_id;
  // A close: the code both ends settled on and the reason with it.
  TsString *reason;
  int32_t code;
  int32_t clean;
  int32_t prevented;
  // An error, and the program's own `Error` behind it.
  TsString *message;
  void *error;
};

static void event_data_drop(TsEvent *e) {
  if (!e->data) return;
  switch (e->data_kind) {
    case TS_EVDATA_STRING: ts_str_drop(e->data); break;
    case TS_EVDATA_BUFFER: ts_buffer_drop(e->data); break;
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
  event_data_drop(e);
  if (e->type) ts_str_drop(e->type);
  if (e->origin) ts_str_drop(e->origin);
  if (e->last_id) ts_str_drop(e->last_id);
  if (e->reason) ts_str_drop(e->reason);
  if (e->message) ts_str_drop(e->message);
  if (e->error) ts_obj_release(e->error);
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
  e->error = error;
  if (error) ts_obj_dup(error);
  return e;
}

// ------------------------------------------------------------ the accessors

static TsString *borrowed(TsString *s) {
  TsString *out = s ? s : ts_str_new_lit("");
  if (s) ts_str_dup(out);
  return out;
}

TsString *ts_event_type(TsEvent *e) { return borrowed(e->type); }

// Neither is true of anything this constructs: an event a socket fires has no
// tree to travel up and no default to stop. They are here because a program
// that reads them gets the answer the standard gives rather than an error, and
// `preventDefault` on an event that is not cancelable does nothing there too.
int32_t ts_event_bubbles(TsEvent *e) { (void)e; return 0; }
int32_t ts_event_cancelable(TsEvent *e) { (void)e; return 0; }
int32_t ts_event_default_prevented(TsEvent *e) { return e->prevented; }
void ts_event_prevent_default(TsEvent *e) {
  if (ts_event_cancelable(e)) e->prevented = 1;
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

TsString *ts_event_origin(TsEvent *e) { return borrowed(e->origin); }
TsString *ts_event_last_id(TsEvent *e) { return borrowed(e->last_id); }

double ts_event_code(TsEvent *e) { return (double)e->code; }
TsString *ts_event_reason(TsEvent *e) { return borrowed(e->reason); }
int32_t ts_event_was_clean(TsEvent *e) { return e->clean; }

TsString *ts_event_message(TsEvent *e) { return borrowed(e->message); }

void *ts_event_error(TsEvent *e) {
  if (!e->error) return NULL;
  ts_obj_dup(e->error);
  return e->error;
}
