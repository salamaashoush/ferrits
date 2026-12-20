#include "async.h"
#include "bigint.h"
#include "collections.h"
#include "except.h"
#include "frame.h"
#include "text.h"
#include "window_client.h"
#ifdef TS_BROWSER
#include "browser/window.h"
#include "dom.h"
#else
#include "window.h"
#include "window_keys.h"
#endif

#include <limits.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>

int32_t ts_worker_is_main(void);
double ts_perf_now(void);

typedef struct {
  double button;
  double buttons;
  bool candidateHorizontal;
  double candidateIndex;
  TsArray *candidates;
  TsString *code;
  TsString *deltaUnit;
  double deltaX;
  double deltaY;
  TsBigInt *deviceId;
  double height;
  TsString *key;
  double length;
  double modifiers;
  TsBigInt *pointerId;
  double pressure;
  bool repeat;
  double start;
  TsString *text;
  double timeStamp;
  TsString *type;
  double width;
  double windowId;
  double x;
  double y;
} TsRecWindowEvent;

typedef struct {
  TsString *source;
  double timeStamp;
} TsRecWindowFrame;

typedef struct {
  bool current;
  double height;
  double id;
  TsString *name;
  bool positionKnown;
  double refreshRate;
  double scale;
  double width;
  bool workAreaKnown;
  double workHeight;
  double workWidth;
  double workX;
  double workY;
  double x;
  double y;
} TsRecWindowMonitor;

typedef struct WindowRead {
  struct WindowRead *next;
  struct WindowRead *previous;
  struct WindowClient *client;
  TsPromise *promise;
  TsSignal *signal;
  bool frame;
} WindowRead;

typedef struct WindowClient {
  struct WindowClient *next;
  uint64_t id;
#ifdef TS_BROWSER
  int32_t window;
#else
  TsiWindow *window;
  Uint32 mouse_buttons;
#endif
  WindowRead *head;
  WindowRead *tail;
  WindowRead *frame_head;
  WindowRead *frame_tail;
  TsiFrameRequest *frame_request;
  double frame_due;
  double last_frame_due;
  int cursor_index;
  double interval;
  bool refed;
} WindowClient;

static WindowClient *clients;
static uint64_t next_id = 1;
static TsiLoopSource *source;

#ifndef TS_BROWSER
[[noreturn]] static void fail(void) {
  tsi_throw_message(SDL_GetError());
}
#endif

static void main_thread(void) {
#ifndef TS_BROWSER
  if (!ts_worker_is_main() || !SDL_IsMainThread())
    tsi_throw_message("windows require the main thread");
#endif
}

static int integer(double value, int minimum, int maximum) {
  if (!isfinite(value) || trunc(value) != value || value < minimum || value > maximum)
    tsi_throw_named("RangeError", "window argument is outside its integer range");
  return (int)value;
}

static WindowClient *find(double id) {
  main_thread();
  if (!isfinite(id) || trunc(id) != id || id < 1 || id >= (double)next_id)
    tsi_throw_named("RangeError", "invalid window handle");
  for (WindowClient *client = clients; client; client = client->next)
    if (client->id == (uint64_t)id) return client;
  return NULL;
}

static WindowClient *require(double id) {
  WindowClient *client = find(id);
  if (!client) tsi_throw_message("the window is closed");
  return client;
}

#ifdef TS_BROWSER
int32_t tsi_window_canvas(double id) { return require(id)->window; }
#else
TsiWindow *tsi_window_acquire_id(double id) {
  TsiWindow *window = require(id)->window;
  if (!tsi_window_acquire(window)) fail();
  return window;
}

static void finish_native(TsiWindow *window, bool ok) {
  char *error = ok ? NULL : SDL_strdup(SDL_GetError());
  tsi_window_release(window);
  if (!ok) {
    if (!error) trap("out of memory preserving a window error");
    SDL_SetError("%s", error);
    SDL_free(error);
    fail();
  }
}

#endif

static void update_ref(void) {
  bool refed = false;
  for (WindowClient *client = clients; client; client = client->next)
    refed |= client->refed;
  tsi_loop_source_ref(source, refed);
}

static void unlink_read(WindowRead *read) {
  WindowClient *client = read->client;
  WindowRead **head = read->frame ? &client->frame_head : &client->head;
  WindowRead **tail = read->frame ? &client->frame_tail : &client->tail;
  if (read->previous) read->previous->next = read->next;
  else *head = read->next;
  if (read->next) read->next->previous = read->previous;
  else *tail = read->previous;
  if (read->signal) tsi_signal_unwatch(read->signal, read);
}

static void release_read(WindowRead *read) {
  if (read->signal) ts_signal_drop(read->signal);
  ts_promise_drop(read->promise);
  free(read);
}

static void reject_aborted(TsPromise *promise, TsSignal *signal) {
  void *reason = ts_signal_reason(signal);
  if (reason) tsi_promise_reject_owned(promise, reason);
  else tsi_promise_reject_owned(promise, tsi_error_named("AbortError", "This operation was aborted"));
}

static void cancel_read(void *context) {
  WindowRead *read = context;
  WindowClient *client = read->client;
  unlink_read(read);
  void *error = NULL;
  if (read->frame && !client->frame_head) {
    TsiFrameRequest *request = client->frame_request;
    client->frame_request = NULL;
    error = tsi_frame_cancel(request);
  }
  reject_aborted(read->promise, read->signal);
  release_read(read);
  if (error) {
    // Logical cancellation succeeded. A physical cleanup failure must not stop
    // the signal's remaining abort algorithms or replace their abort reasons.
    tsi_print_error("Frame cancellation failed", error);
    tsi_error_ops->drop(error);
  }
}

static void release_reads(WindowRead *reads) {
  while (reads) {
    WindowRead *next = reads->next;
    release_read(reads);
    reads = next;
  }
}

static void close_client(WindowClient *client) {
  WindowClient **link = &clients;
  while (*link != client) link = &(*link)->next;
  *link = client->next;
  TsiFrameRequest *request = client->frame_request;
  client->frame_request = NULL;
  void *frame_error = tsi_frame_cancel(request);
  WindowRead *finished = NULL;
  while (client->head || client->frame_head) {
    WindowRead *read = client->head ? client->head : client->frame_head;
    unlink_read(read);
    tsi_promise_settle_ptr(read->promise, tsi_null);
    read->next = finished;
    finished = read;
  }
  release_reads(finished);
#ifdef TS_BROWSER
  int32_t error = 0;
  tsi_web_window_close(client->window, &error);
#else
  tsi_window_close(client->window);
#endif
  free(client);
  if (!clients) {
    tsi_loop_source_remove(source);
    source = NULL;
  } else update_ref();
#ifdef TS_BROWSER
  if (frame_error) {
    if (error) tsi_error_ops->drop(tsi_js_error(error));
    ts_throw(frame_error, tsi_error_ops);
  }
  tsi_js_check(error);
#else
  if (frame_error) ts_throw(frame_error, tsi_error_ops);
#endif
}

static void close_all(void) {
  while (clients) close_client(clients);
}

#ifndef TS_BROWSER
static double utf16_index(const char *text, int64_t position) {
  if (position < 0) return -1;
  const char *at = text;
  size_t left = strlen(text);
  double units = 0;
  for (int64_t i = 0; i < position && left; i++)
    units += SDL_StepUTF8(&at, &left) > 0xffff ? 2 : 1;
  return units;
}

static double modifiers(SDL_Keymod value) {
  return ((value & SDL_KMOD_SHIFT) ? 1 : 0) | ((value & SDL_KMOD_CTRL) ? 2 : 0)
      | ((value & SDL_KMOD_ALT) ? 4 : 0) | ((value & SDL_KMOD_GUI) ? 8 : 0)
      | ((value & SDL_KMOD_CAPS) ? 16 : 0) | ((value & SDL_KMOD_NUM) ? 32 : 0);
}

static double buttons(Uint32 value) {
  return (double)((value & 1U) | ((value & 2U) << 1) | ((value & 4U) >> 1) | (value & ~7U));
}

static const char *event_type(Uint32 type) {
  switch (type) {
    case SDL_EVENT_QUIT: return "quitRequest";
    case SDL_EVENT_WINDOW_CLOSE_REQUESTED: return "closeRequest";
    case SDL_EVENT_WINDOW_RESIZED: return "resized";
    case SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED: return "pixelSizeChanged";
    case SDL_EVENT_WINDOW_MOVED: return "moved";
    case SDL_EVENT_WINDOW_SHOWN: return "shown";
    case SDL_EVENT_WINDOW_HIDDEN: return "hidden";
    case SDL_EVENT_WINDOW_EXPOSED: return "exposed";
    case SDL_EVENT_WINDOW_FOCUS_GAINED: return "focus";
    case SDL_EVENT_WINDOW_FOCUS_LOST: return "blur";
    case SDL_EVENT_WINDOW_MOUSE_ENTER: return "pointerEnter";
    case SDL_EVENT_WINDOW_MOUSE_LEAVE: return "pointerLeave";
    case SDL_EVENT_WINDOW_MINIMIZED: return "minimized";
    case SDL_EVENT_WINDOW_MAXIMIZED: return "maximized";
    case SDL_EVENT_WINDOW_RESTORED: return "restored";
    case SDL_EVENT_WINDOW_DISPLAY_CHANGED: return "displayChanged";
    case SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED: return "scaleChanged";
    case SDL_EVENT_WINDOW_ENTER_FULLSCREEN: return "enterFullscreen";
    case SDL_EVENT_WINDOW_LEAVE_FULLSCREEN: return "leaveFullscreen";
    case SDL_EVENT_KEY_DOWN: return "keyDown";
    case SDL_EVENT_KEY_UP: return "keyUp";
    case SDL_EVENT_TEXT_INPUT: return "textInput";
    case SDL_EVENT_TEXT_EDITING: return "composition";
    case SDL_EVENT_TEXT_EDITING_CANDIDATES: return "compositionCandidates";
    case SDL_EVENT_SCREEN_KEYBOARD_SHOWN: return "screenKeyboardShown";
    case SDL_EVENT_SCREEN_KEYBOARD_HIDDEN: return "screenKeyboardHidden";
    case SDL_EVENT_MOUSE_MOTION: return "pointerMove";
    case SDL_EVENT_MOUSE_BUTTON_DOWN: return "pointerDown";
    case SDL_EVENT_MOUSE_BUTTON_UP: return "pointerUp";
    case SDL_EVENT_MOUSE_WHEEL: return "wheel";
    case SDL_EVENT_FINGER_DOWN: return "touchDown";
    case SDL_EVENT_FINGER_UP: return "touchUp";
    case SDL_EVENT_FINGER_MOTION: return "touchMove";
    case SDL_EVENT_FINGER_CANCELED: return "touchCancel";
    case SDL_EVENT_DROP_BEGIN: return "dropBegin";
    case SDL_EVENT_DROP_COMPLETE: return "dropComplete";
    case SDL_EVENT_DROP_POSITION: return "dropPosition";
    case SDL_EVENT_DROP_FILE: return "dropFile";
    case SDL_EVENT_DROP_TEXT: return "dropText";
    case SDL_EVENT_CLIPBOARD_UPDATE: return "clipboardChanged";
    default: return NULL;
  }
}

static TsRecWindowEvent *read_event(WindowClient *client) {
  SDL_Event event;
  const char *type = NULL;
  while (tsi_window_poll(client->window, &event)) {
    type = event_type(event.type);
    if (type) break;
  }
  if (!type) return NULL;
  if (event.type == SDL_EVENT_WINDOW_FOCUS_LOST) client->mouse_buttons = 0;
  TsRecWindowEvent *out = ts_alloc((int64_t)sizeof(*out));
  *out = (TsRecWindowEvent){0};
  const char *code = "", *key = "", *text = "", *delta_unit = "";
  uint64_t device = 0, pointer = 0;
  out->candidates = ts_array_new((int64_t)sizeof(void *), 0, &ts_elem_str);
  out->candidateIndex = -1;
  out->button = -1;
  out->start = -1;
  out->length = -1;
  out->type = ts_str_new_lit(type);
  out->windowId = (double)client->id;
  out->timeStamp = ts_perf_now() + ((double)event.common.timestamp - (double)SDL_GetTicksNS()) / 1000000.0;
  if (event.type >= SDL_EVENT_WINDOW_FIRST && event.type <= SDL_EVENT_WINDOW_LAST) {
    out->width = event.window.data1;
    out->height = event.window.data2;
    if (event.type == SDL_EVENT_WINDOW_MOVED) {
      out->x = event.window.data1;
      out->y = event.window.data2;
    }
  } else if (event.type == SDL_EVENT_KEY_DOWN || event.type == SDL_EVENT_KEY_UP) {
    code = tsi_window_key_code(event.key.scancode);
    key = SDL_GetKeyName(event.key.key);
    out->modifiers = modifiers(event.key.mod);
    out->repeat = event.key.repeat;
    device = event.key.which;
  } else if (event.type == SDL_EVENT_TEXT_INPUT) text = event.text.text ? event.text.text : "";
  else if (event.type == SDL_EVENT_TEXT_EDITING) {
    text = event.edit.text ? event.edit.text : "";
    out->start = utf16_index(text, event.edit.start);
    if (event.edit.start >= 0 && event.edit.length >= 0)
      out->length = utf16_index(text, (int64_t)event.edit.start + event.edit.length) - out->start;
  } else if (event.type == SDL_EVENT_TEXT_EDITING_CANDIDATES) {
    out->candidateIndex = event.edit_candidates.selected_candidate;
    out->candidateHorizontal = event.edit_candidates.horizontal;
    for (int i = 0; i < event.edit_candidates.num_candidates; i++)
      ts_store_ptr(ts_array_push_slot(out->candidates), ts_str_new_lit(event.edit_candidates.candidates[i]));
  } else if (event.type == SDL_EVENT_MOUSE_MOTION) {
    delta_unit = "pixel";
    client->mouse_buttons = event.motion.state;
    out->x = (double)event.motion.x;
    out->y = (double)event.motion.y;
    out->deltaX = (double)event.motion.xrel;
    out->deltaY = (double)event.motion.yrel;
    out->buttons = buttons(client->mouse_buttons);
    device = event.motion.which;
  } else if (event.type == SDL_EVENT_MOUSE_BUTTON_DOWN || event.type == SDL_EVENT_MOUSE_BUTTON_UP) {
    out->x = (double)event.button.x;
    out->y = (double)event.button.y;
    out->button = event.button.button - 1;
    if (event.button.button >= 1 && event.button.button <= 32) {
      Uint32 mask = UINT32_C(1) << (event.button.button - 1);
      if (event.type == SDL_EVENT_MOUSE_BUTTON_DOWN) client->mouse_buttons |= mask;
      else client->mouse_buttons &= ~mask;
    }
    out->buttons = buttons(client->mouse_buttons);
    device = event.button.which;
  } else if (event.type == SDL_EVENT_MOUSE_WHEEL) {
    delta_unit = "step";
    double direction = event.wheel.direction == SDL_MOUSEWHEEL_FLIPPED ? -1 : 1;
    out->deltaX = (double)event.wheel.x * direction;
    out->deltaY = (double)event.wheel.y * direction;
    out->x = (double)event.wheel.mouse_x;
    out->y = (double)event.wheel.mouse_y;
    out->buttons = buttons(client->mouse_buttons);
    device = event.wheel.which;
  } else if (event.type >= SDL_EVENT_FINGER_DOWN && event.type <= SDL_EVENT_FINGER_CANCELED) {
    delta_unit = "pixel";
    int width = 0, height = 0;
    SDL_GetWindowSize(tsi_window_sdl(client->window), &width, &height);
    out->x = (double)event.tfinger.x * width;
    out->y = (double)event.tfinger.y * height;
    out->deltaX = (double)event.tfinger.dx * width;
    out->deltaY = (double)event.tfinger.dy * height;
    out->pressure = (double)event.tfinger.pressure;
    device = event.tfinger.touchID;
    pointer = event.tfinger.fingerID;
  } else if (event.type >= SDL_EVENT_DROP_FILE && event.type <= SDL_EVENT_DROP_POSITION) {
    out->x = (double)event.drop.x;
    out->y = (double)event.drop.y;
    text = event.drop.data ? event.drop.data : "";
  }
  out->code = ts_str_new_lit(code);
  out->deltaUnit = ts_str_new_lit(delta_unit);
  out->key = ts_str_new_lit(key);
  out->text = ts_str_new_lit(text);
  out->pointerId = ts_bigint_from_u64((int64_t)pointer);
  out->deviceId = ts_bigint_from_u64((int64_t)device);
  return out;
}
#else
static TsRecWindowEvent *read_event(WindowClient *client) {
  double values[17] = {0};
  int64_t ids[2] = {0};
  int32_t error = 0;
  int32_t length = tsi_web_window_read(client->window, values, ids, &error);
  tsi_js_check(error);
  if (length < 0) return NULL;
  double now = ts_perf_now();
  TsArray *strings = tsi_js_str_array(length);
  if (strings->len < 5) trap("invalid window event packet");
  TsRecWindowEvent *out = ts_alloc((int64_t)sizeof(*out));
  *out = (TsRecWindowEvent){
    .button = values[0], .buttons = values[1], .candidateHorizontal = values[2] != 0,
    .candidateIndex = values[3], .deltaX = values[4], .deltaY = values[5], .height = values[6],
    .length = values[7], .modifiers = values[8], .pressure = values[9], .repeat = values[10] != 0,
    .start = values[11], .timeStamp = now + values[12], .width = values[13], .windowId = (double)client->id,
    .x = values[15], .y = values[16],
    .deviceId = ts_bigint_from_i64(ids[0]), .pointerId = ts_bigint_from_i64(ids[1]),
    .candidates = ts_array_new(TS_PTR, 0, &ts_elem_str),
  };
  TsString **fields[] = {&out->code, &out->deltaUnit, &out->key, &out->text, &out->type};
  for (int i = 0; i < 5; i++) {
    *fields[i] = ts_load_ptr(strings->data + i * TS_PTR);
    ts_str_dup(*fields[i]);
  }
  for (int64_t i = 5; i < strings->len; i++) {
    TsString *value = ts_load_ptr(strings->data + i * TS_PTR);
    ts_str_dup(value);
    ts_store_ptr(ts_array_push_slot(out->candidates), value);
  }
  ts_array_drop(strings);
  return out;
}

TS_WEB_EXPORT("ferrits_window_ready") void tsi_web_window_ready(void) {
  if (source) tsi_loop_source_schedule(source, 0);
}
#endif

static double pump(void *context) {
  (void)context;
  double interval = -1;
  WindowRead *finished = NULL;
#ifndef TS_BROWSER
  for (WindowClient *client = clients; client; client = client->next)
    if (interval < 0 || client->interval < interval) interval = client->interval;
  if (!tsi_window_pump()) {
    for (WindowClient *client = clients; client; client = client->next) {
      while (client->head) {
        WindowRead *read = client->head;
        unlink_read(read);
        tsi_promise_settle_error(read->promise, SDL_GetError());
        read->next = finished;
        finished = read;
      }
      client->tail = NULL;
    }
    release_reads(finished);
    return interval;
  }
#endif
  for (WindowClient *client = clients; client; client = client->next) {
    while (client->head) {
      TsRecWindowEvent *event = read_event(client);
      if (!event) break;
      WindowRead *read = client->head;
      unlink_read(read);
      tsi_promise_settle_ptr(read->promise, event);
      read->next = finished;
      finished = read;
    }
  }
  // A signal's native view finalizer can change the window list.
  release_reads(finished);
  return interval;
}

double ts_window_open(double width, double height, TsString *title, double options, double interval) {
  main_thread();
  int w = integer(width, 1, INT_MAX), h = integer(height, 1, INT_MAX);
  int config = integer(options, 0, 255);
  if (!(interval > 0) || !isfinite(interval))
    tsi_throw_named("RangeError", "eventIntervalMs must be finite and positive");
  if (next_id > UINT64_C(9007199254740991))
    tsi_throw_named("RangeError", "window handle space exhausted");
#ifndef TS_BROWSER
  SDL_WindowFlags flags = 0;
  if (config & 1) flags |= SDL_WINDOW_RESIZABLE;
  if (!(config & 2)) flags |= SDL_WINDOW_HIDDEN;
  if (config & 4) flags |= SDL_WINDOW_HIGH_PIXEL_DENSITY;
  if (config & 8) flags |= SDL_WINDOW_BORDERLESS;
  if (config & 16) flags |= SDL_WINDOW_ALWAYS_ON_TOP;
  if (config & 32) flags |= SDL_WINDOW_NOT_FOCUSABLE;
  if (config & 64) flags |= SDL_WINDOW_TRANSPARENT;
#endif
  WindowClient *client = calloc(1, sizeof(*client));
  if (!client) trap("out of memory creating a window");
  client->id = next_id++;
#ifdef TS_BROWSER
  int32_t error = 0;
  client->window = tsi_web_window_open((double)client->id, w, h, tsi_bytes(title), (int32_t)title->len, config, &error);
  if (error) { free(client); tsi_js_check(error); }
#else
  // Asked for before the window, so a failure leaves nothing to undo.
  if ((config & 128) && !tsi_window_gamepads()) { free(client); fail(); }
  client->window = tsi_window_open(tsi_cstr(title), w, h, flags);
  if (!client->window) { free(client); fail(); }
#endif
  if (!source) source = tsi_loop_source_new(pump, NULL, NULL);
  if (!source) {
#ifdef TS_BROWSER
    tsi_web_window_close(client->window, &error);
#else
    tsi_window_close(client->window);
#endif
    free(client);
    tsi_throw_message("the window event source could not be registered");
  }
  client->interval = interval;
  client->refed = true;
  client->next = clients;
  clients = client;
  update_ref();
  tsi_loop_source_schedule(source, 0);
  static bool hooked;
  if (!hooked) { atexit(close_all); hooked = true; }
  return (double)client->id;
}

void ts_window_close(double id) {
  WindowClient *client = find(id);
  if (client) close_client(client);
}

int32_t ts_window_is_open(double id) { return find(id) != NULL; }

void *ts_window_poll_event(double id, const TsElemOps *ops) {
  (void)ops;
  WindowClient *client = find(id);
  if (!client) return tsi_null;
  if (client->head) tsi_throw_message("pollEvent cannot overtake pending nextEvent reads");
#ifndef TS_BROWSER
  if (!tsi_window_pump()) fail();
#endif
  client = find(id);
  if (!client) return tsi_null;
  if (client->head) tsi_throw_message("pollEvent cannot overtake pending nextEvent reads");
  TsRecWindowEvent *event = read_event(client);
  return event ? (void *)event : tsi_null;
}

TsPromise *ts_window_next_event(double id, TsSignal *signal, const TsElemOps *ops) {
  if ((void *)signal == tsi_null) signal = NULL;
  WindowClient *client = find(id);
  TsPromise *promise = ts_promise_new_of(ops);
  if (signal && ts_signal_aborted(signal)) {
    reject_aborted(promise, signal);
    return promise;
  }
  if (!client) {
    tsi_promise_settle_ptr(promise, tsi_null);
    return promise;
  }
  WindowRead *read = calloc(1, sizeof(*read));
  if (!read) trap("out of memory waiting for a window event");
  read->promise = promise;
  read->client = client;
  read->signal = signal;
  ts_promise_dup(promise);
  read->previous = client->tail;
  if (client->tail) client->tail->next = read;
  else client->head = read;
  client->tail = read;
  if (signal) {
    ts_signal_dup(signal);
    if (tsi_signal_watch(signal, cancel_read, read)) {
      cancel_read(read);
      return promise;
    }
  }
  tsi_loop_source_schedule(source, 0);
  return promise;
}

static void deliver_window_frame(void *context, double time_stamp) {
  WindowClient *client = context;
  client->frame_request = NULL;
  client->last_frame_due = client->frame_due;
  WindowRead *finished = NULL;
  while (client->frame_head) {
    WindowRead *read = client->frame_head;
    unlink_read(read);
    TsRecWindowFrame *frame = ts_alloc((int64_t)sizeof(*frame));
#ifdef TS_BROWSER
    frame->source = ts_str_new_lit("animationFrame");
#else
    frame->source = ts_str_new_lit("deadline");
#endif
    frame->timeStamp = time_stamp;
    tsi_promise_settle_ptr(read->promise, frame);
    read->next = finished;
    finished = read;
  }
  release_reads(finished);
}

static double frame_period(WindowClient *client) {
#ifdef TS_BROWSER
  (void)client;
  return 0;
#else
  SDL_DisplayID display = SDL_GetDisplayForWindow(tsi_window_sdl(client->window));
  const SDL_DisplayMode *mode = display ? SDL_GetCurrentDisplayMode(display) : NULL;
  if (mode) {
    if (mode->refresh_rate_numerator > 0 && mode->refresh_rate_denominator > 0)
      return 1000.0 * (double)mode->refresh_rate_denominator / (double)mode->refresh_rate_numerator;
    if (isfinite(mode->refresh_rate) && mode->refresh_rate > 0)
      return 1000.0 / (double)mode->refresh_rate;
  }
  return 1000.0 / 60.0;
#endif
}

#ifndef TS_BROWSER
double tsi_window_frame_interval(double id) { return frame_period(require(id)); }
#endif

TsPromise *ts_window_next_frame(double id, TsSignal *signal, const TsElemOps *ops) {
  if ((void *)signal == tsi_null) signal = NULL;
  WindowClient *client = find(id);
  TsPromise *promise = ts_promise_new_of(ops);
  if (signal && ts_signal_aborted(signal)) {
    reject_aborted(promise, signal);
    return promise;
  }
  if (!client) {
    tsi_promise_settle_ptr(promise, tsi_null);
    return promise;
  }
  if (!client->frame_request) {
    double now = ts_perf_now();
    double period = frame_period(client);
    double due = client->last_frame_due > 0 ? client->last_frame_due + period : now + period;
    if (due < now) due = now;
    int32_t owner = 0;
#ifdef TS_BROWSER
    owner = client->window;
#endif
    void *error = NULL;
    client->frame_request = tsi_frame_request(due - now, owner, client->refed,
        deliver_window_frame, NULL, client, &error);
    if (!client->frame_request) {
      tsi_promise_reject_owned(promise, error);
      return promise;
    }
    client->frame_due = due;
  }
  WindowRead *read = calloc(1, sizeof(*read));
  if (!read) trap("out of memory waiting for a window frame");
  *read = (WindowRead){.promise = promise, .client = client, .signal = signal,
      .frame = true, .previous = client->frame_tail};
  ts_promise_dup(promise);
  if (client->frame_tail) client->frame_tail->next = read;
  else client->frame_head = read;
  client->frame_tail = read;
  if (signal) {
    ts_signal_dup(signal);
    if (tsi_signal_watch(signal, cancel_read, read)) cancel_read(read);
  }
  return promise;
}

void ts_window_ref(double id, int32_t refed) {
  WindowClient *client = require(id);
  client->refed = refed != 0;
  tsi_frame_ref(client->frame_request, client->refed);
#ifdef TS_BROWSER
  int32_t error = 0;
  tsi_web_window_ref(client->window, refed, &error);
  tsi_js_check(error);
#endif
  update_ref();
}

static const char *const cursor_names[] = {
  "default", "text", "wait", "crosshair", "progress", "nwse-resize", "nesw-resize",
  "ew-resize", "ns-resize", "move", "not-allowed", "pointer", "nw-resize", "n-resize",
  "ne-resize", "e-resize", "se-resize", "s-resize", "sw-resize", "w-resize", "none",
};

TsString *ts_window_backend(double id) {
  WindowClient *client = require(id);
#ifdef TS_BROWSER
  int32_t error = 0;
  int32_t length = tsi_web_window_backend(client->window, &error);
  tsi_js_check(error);
  return tsi_js_string(length);
#else
  (void)client;
  const char *backend = SDL_GetCurrentVideoDriver();
  return ts_str_new_lit(backend ? backend : "unknown");
#endif
}

double ts_window_capabilities(double id) {
  WindowClient *client = require(id);
#ifdef TS_BROWSER
  int32_t error = 0;
  double mask = tsi_web_window_capabilities(client->window, &error);
  tsi_js_check(error);
  return mask;
#else
  (void)client;
  uint32_t mask = (1U << 24) | (1U << 25);
  for (unsigned field = 0; field < 11; field++) mask |= 1U << (field * 2);
  const char *backend = SDL_GetCurrentVideoDriver();
  if (backend && strcmp(backend, "wayland") == 0) mask &= ~UINT32_C(3);
  return (double)mask;
#endif
}

TsString *ts_window_cursor(double id) {
  return ts_str_new_lit(cursor_names[require(id)->cursor_index]);
}

void ts_window_set_cursor(double id, TsString *cursor) {
  WindowClient *client = require(id);
  int selected = -1;
  for (size_t i = 0; i < sizeof(cursor_names) / sizeof(cursor_names[0]); i++) {
    size_t length = strlen(cursor_names[i]);
    if (cursor->len == (int64_t)length && memcmp(tsi_bytes(cursor), cursor_names[i], length) == 0) {
      selected = (int)i;
      break;
    }
  }
  if (selected < 0) tsi_throw_named("RangeError", "unknown standard window cursor");
#ifdef TS_BROWSER
  int32_t error = 0;
  tsi_web_window_cursor(client->window, tsi_bytes(cursor), (int32_t)cursor->len, &error);
  tsi_js_check(error);
#else
  bool visible = selected != 20;
  SDL_SystemCursor kind = visible ? (SDL_SystemCursor)selected : SDL_SYSTEM_CURSOR_DEFAULT;
  if (!tsi_window_set_cursor(client->window, kind, visible)) fail();
#endif
  client = find(id);
  if (client) client->cursor_index = selected;
}

#ifndef TS_BROWSER
static TsRecWindowMonitor *read_monitor(SDL_DisplayID id, SDL_DisplayID current) {
  SDL_Rect bounds;
  if (!SDL_GetDisplayBounds(id, &bounds)) return NULL;
  SDL_Rect work = bounds;
  bool work_known = SDL_GetDisplayUsableBounds(id, &work);
  const SDL_DisplayMode *mode = SDL_GetCurrentDisplayMode(id);
  double refresh = 0;
  if (mode) {
    if (mode->refresh_rate_numerator > 0 && mode->refresh_rate_denominator > 0)
      refresh = (double)mode->refresh_rate_numerator / (double)mode->refresh_rate_denominator;
    else if (isfinite(mode->refresh_rate) && mode->refresh_rate > 0)
      refresh = (double)mode->refresh_rate;
  }
  const char *name = SDL_GetDisplayName(id);
  TsRecWindowMonitor *monitor = ts_alloc((int64_t)sizeof(*monitor));
  *monitor = (TsRecWindowMonitor){
    .id = (double)id, .name = ts_str_new_lit(name ? name : ""), .current = id == current,
    .x = (double)bounds.x, .y = (double)bounds.y,
    .width = (double)bounds.w, .height = (double)bounds.h, .positionKnown = true,
    .workX = (double)work.x, .workY = (double)work.y,
    .workWidth = (double)work.w, .workHeight = (double)work.h, .workAreaKnown = work_known,
    .scale = (double)SDL_GetDisplayContentScale(id), .refreshRate = refresh,
  };
  return monitor;
}
#endif

TsArray *ts_window_monitors(double id, const TsElemOps *ops) {
  WindowClient *client = require(id);
#ifdef TS_BROWSER
  double values[14] = {0};
  int32_t error = 0;
  int32_t length = tsi_web_window_monitor(client->window, values, &error);
  tsi_js_check(error);
  TsRecWindowMonitor *monitor = ts_alloc((int64_t)sizeof(*monitor));
  *monitor = (TsRecWindowMonitor){
    .id = values[0], .name = tsi_js_string(length), .current = values[11] != 0,
    .x = values[1], .y = values[2], .width = values[3], .height = values[4],
    .workX = values[5], .workY = values[6], .workWidth = values[7], .workHeight = values[8],
    .scale = values[9], .refreshRate = values[10],
    .positionKnown = values[12] != 0, .workAreaKnown = values[13] != 0,
  };
  TsArray *out = ts_array_new(TS_PTR, 0, ops);
  ts_store_ptr(ts_array_push_slot(out), monitor);
#else
  int count = 0;
  SDL_DisplayID current = SDL_GetDisplayForWindow(tsi_window_sdl(client->window));
  SDL_DisplayID *displays = SDL_GetDisplays(&count);
  if (!displays) fail();
  TsArray *out = ts_array_new(TS_PTR, 0, ops);
  for (int i = 0; i < count; i++) {
    TsRecWindowMonitor *monitor = read_monitor(displays[i], current);
    if (!monitor) {
      SDL_free(displays);
      ts_array_drop(out);
      fail();
    }
    ts_store_ptr(ts_array_push_slot(out), monitor);
  }
  SDL_free(displays);
#endif
  return out;
}

double ts_window_dimension(double id, double dimension) {
#ifdef TS_BROWSER
  int32_t error = 0;
  double value = tsi_web_window_dimension(require(id)->window, integer(dimension, 0, 6), &error);
  tsi_js_check(error);
  return value;
#else
  SDL_Window *window = tsi_window_sdl(require(id)->window);
  int which = integer(dimension, 0, 6), a = 0, b = 0;
  if (which == 4) return (double)SDL_GetWindowDisplayScale(window);
  bool ok = which < 2 ? SDL_GetWindowSize(window, &a, &b)
      : which < 4 ? SDL_GetWindowSizeInPixels(window, &a, &b)
      : SDL_GetWindowPosition(window, &a, &b);
  if (!ok) fail();
  return which == 0 || which == 2 || which == 5 ? a : b;
#endif
}

double ts_window_flags(double id) {
#ifdef TS_BROWSER
  int32_t error = 0;
  double value = tsi_web_window_flags(require(id)->window, &error);
  tsi_js_check(error);
  return value;
#else
  SDL_Window *window = tsi_window_sdl(require(id)->window);
  SDL_WindowFlags flags = SDL_GetWindowFlags(window);
  return (!(flags & SDL_WINDOW_HIDDEN) ? 1 : 0) | ((flags & SDL_WINDOW_INPUT_FOCUS) ? 2 : 0)
      | ((flags & SDL_WINDOW_MINIMIZED) ? 4 : 0) | ((flags & SDL_WINDOW_MAXIMIZED) ? 8 : 0)
      | ((flags & SDL_WINDOW_FULLSCREEN) ? 16 : 0) | (SDL_GetWindowRelativeMouseMode(window) ? 32 : 0)
      | (SDL_GetWindowMouseGrab(window) ? 64 : 0);
#endif
}

TsString *ts_window_title(double id) {
#ifdef TS_BROWSER
  int32_t error = 0;
  int32_t length = tsi_web_window_title(require(id)->window, &error);
  tsi_js_check(error);
  return tsi_js_string(length);
#else
  return ts_str_new_lit(SDL_GetWindowTitle(tsi_window_sdl(require(id)->window)));
#endif
}

void ts_window_set_title(double id, TsString *title) {
#ifdef TS_BROWSER
  int32_t error = 0;
  tsi_web_window_set_title(require(id)->window, tsi_bytes(title), (int32_t)title->len, &error);
  tsi_js_check(error);
#else
  const char *text = tsi_cstr(title);
  TsiWindow *held = tsi_window_acquire_id(id);
  bool ok = SDL_SetWindowTitle(tsi_window_sdl(held), text);
  finish_native(held, ok);
#endif
}

void ts_window_action(double id, double operation, double a, double b) {
  int op = integer(operation, 0, 14), first = 0, second = 0;
  if (op == 0 || op == 9 || op == 13 || op == 14) {
    int lo = op == 0 ? 1 : (op == 9 ? INT_MIN : 0);
    first = integer(a, lo, INT_MAX);
    second = integer(b, lo, INT_MAX);
  }
  if (op == 10 && !(a >= 0 && a <= 1)) tsi_throw_named("RangeError", "opacity must be between zero and one");
#ifdef TS_BROWSER
  int32_t error = 0;
  int int_pair = op == 0 || op == 9 || op == 13 || op == 14;
  tsi_web_window_action(require(id)->window, op, int_pair ? first : a, int_pair ? second : b, &error);
  tsi_js_check(error);
#else
  TsiWindow *held = tsi_window_acquire_id(id);
  SDL_Window *window = tsi_window_sdl(held);
  bool ok = false;
  switch (op) {
    case 0: ok = SDL_SetWindowSize(window, first, second); break;
    case 1: ok = a != 0 ? SDL_ShowWindow(window) : SDL_HideWindow(window); break;
    case 2: ok = SDL_RaiseWindow(window); break;
    case 3: ok = SDL_MinimizeWindow(window); break;
    case 4: ok = SDL_MaximizeWindow(window); break;
    case 5: ok = SDL_RestoreWindow(window); break;
    case 6: ok = SDL_SetWindowFullscreen(window, a != 0); break;
    case 7: ok = SDL_SetWindowBordered(window, a != 0); break;
    case 8: ok = SDL_SetWindowAlwaysOnTop(window, a != 0); break;
    case 9: ok = SDL_SetWindowPosition(window, first, second); break;
    case 10:
      ok = SDL_SetWindowOpacity(window, (float)a);
      break;
    case 11: ok = SDL_SetWindowRelativeMouseMode(window, a != 0); break;
    case 12: ok = SDL_SetWindowMouseGrab(window, a != 0); break;
    case 13: ok = SDL_SetWindowMinimumSize(window, first, second); break;
    case 14: ok = SDL_SetWindowMaximumSize(window, first, second); break;
  }
  finish_native(held, ok);
#endif
  tsi_loop_source_schedule(source, 0);
}

void ts_window_text_input(double id, int32_t enabled, double x, double y, double width, double height, double cursor) {
#ifdef TS_BROWSER
  if (enabled) {
    (void)integer(x, INT_MIN, INT_MAX); (void)integer(y, INT_MIN, INT_MAX);
    (void)integer(width, 0, INT_MAX); (void)integer(height, 0, INT_MAX); (void)integer(cursor, 0, INT_MAX);
  }
  int32_t error = 0;
  tsi_web_window_text_input(require(id)->window, enabled, x, y, width, height, cursor, &error);
  tsi_js_check(error);
#else
  SDL_Rect area = {0};
  int caret = 0;
  if (enabled) {
    area = (SDL_Rect){integer(x, INT_MIN, INT_MAX), integer(y, INT_MIN, INT_MAX),
        integer(width, 0, INT_MAX), integer(height, 0, INT_MAX)};
    caret = integer(cursor, 0, INT_MAX);
  }
  TsiWindow *held = tsi_window_acquire_id(id);
  SDL_Window *window = tsi_window_sdl(held);
  bool ok;
  if (enabled) {
    ok = SDL_SetTextInputArea(window, &area, caret);
    if (ok && !tsi_window_is_open(held)) ok = SDL_SetError("the window closed during text input setup");
    if (ok) ok = SDL_StartTextInput(window);
  } else ok = SDL_StopTextInput(window);
  finish_native(held, ok);
#endif
}

TsPromise *ts_window_read_clipboard(double id) {
#ifdef TS_BROWSER
  int32_t error = 0;
  int32_t promise = tsi_web_window_clipboard(require(id)->window, NULL, -1, &error);
  tsi_js_check(error);
  return tsi_js_promise(promise, TS_JSP_STR);
#else
  TsiWindow *held = tsi_window_acquire_id(id);
  char *text = SDL_GetClipboardText();
  finish_native(held, text != NULL);
  TsString *value = ts_str_new_lit(text);
  SDL_free(text);
  TsPromise *promise = ts_promise_new_of(&ts_elem_str);
  tsi_promise_settle_ptr(promise, value);
  return promise;
#endif
}

TsPromise *ts_window_write_clipboard(double id, TsString *text) {
#ifdef TS_BROWSER
  int32_t error = 0;
  int32_t promise = tsi_web_window_clipboard(require(id)->window, tsi_bytes(text), (int32_t)text->len, &error);
  tsi_js_check(error);
  return tsi_js_promise(promise, TS_JSP_VOID);
#else
  const char *value = tsi_cstr(text);
  TsiWindow *held = tsi_window_acquire_id(id);
  bool ok = SDL_SetClipboardText(value);
  finish_native(held, ok);
  return ts_promise_resolved_owned(0, NULL);
#endif
}

TsPromise *ts_window_mode(double id, double operation, int32_t enabled) {
  int op = integer(operation, 0, 1);
#ifdef TS_BROWSER
  int32_t error = 0;
  int32_t promise = tsi_web_window_mode(require(id)->window, op, enabled, &error);
  tsi_js_check(error);
  return tsi_js_promise(promise, TS_JSP_VOID);
#else
  ts_window_action(id, op == 0 ? 6 : 11, enabled != 0, 0);
  return ts_promise_resolved_owned(0, NULL);
#endif
}

#ifndef TS_BROWSER
#include "include/ferrits/window.h"

ferrits_window *ferrits_window_acquire_id(double id) {
  return (ferrits_window *)(void *)tsi_window_acquire_id(id);
}

double ferrits_window_frame_interval(double id) {
  return tsi_window_frame_interval(id);
}
#endif
