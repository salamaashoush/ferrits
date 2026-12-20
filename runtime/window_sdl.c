#include "window.h"

#include <limits.h>
#include <stdlib.h>
#include <string.h>

typedef struct WindowEvent {
  struct WindowEvent *next;
  SDL_Event event;
  char *text;
  char *source;
  char **strings;
  const char **views;
  int count;
} WindowEvent;

struct TsiWindow {
  struct TsiWindow *next;
  SDL_Window *native;
  WindowEvent *head;
  WindowEvent *tail;
  WindowEvent *current;
  SDL_Cursor *cursor;
  SDL_SystemCursor cursor_kind;
  const void *renderer;
  unsigned leases;
  // Bumped where SDL says the pixel size changed, so a renderer can ask
  // whether its surface is still the window's size without a platform call a
  // frame. `webgpu_surface.c` is the reader.
  uint64_t pixels;
  bool open;
  bool closing;
  bool cursor_visible;
  bool cursor_changing;
};

static TsiWindow *windows;
static bool initialized;
static bool gamepads;
static bool pumping;
static bool initializing;
static unsigned platform_depth;

static bool main_thread(void) {
  if (SDL_IsMainThread()) return true;
  return SDL_SetError("window operations require the main thread");
}

bool tsi_window_init(void) {
  if (!main_thread()) return false;
  if (initialized) return true;
  if (initializing) return SDL_SetError("window initialization cannot be reentered");
  if (SDL_GetVersion() < SDL_VERSIONNUM(3, 4, 16))
    return SDL_SetError("windows require SDL 3.4.16 or newer");
  initializing = true;
  // SDL turns SIGINT and SIGTERM into a quit event unless told not to, and a
  // program that reads no events then runs on after either. node takes the
  // default action for a signal nothing has asked to handle, which is to die
  // of it, and `process.on` is where a program asks otherwise.
  SDL_SetHint(SDL_HINT_NO_SIGNAL_HANDLERS, "1");
  bool ok = SDL_InitSubSystem(SDL_INIT_VIDEO);
  initializing = false;
  if (!ok) return false;
  initialized = true;
  return true;
}

// The gamepad subsystem enumerates every input device udev knows about, which
// is 173 million instructions on this machine against the 28 million a window
// costs without it. A program that reads a gamepad asks for it; one that draws
// a triangle should not pay for a device scan it never reads.
bool tsi_window_gamepads(void) {
  if (!tsi_window_init()) return false;
  if (gamepads) return true;
  if (initializing) return SDL_SetError("window initialization cannot be reentered");
  initializing = true;
  bool ok = SDL_InitSubSystem(SDL_INIT_GAMEPAD);
  initializing = false;
  if (!ok) return false;
  gamepads = true;
  return true;
}

static void shutdown_unused(void) {
  if (initialized && !windows && !platform_depth && !pumping) {
    SDL_QuitSubSystem(gamepads ? (SDL_INIT_VIDEO | SDL_INIT_GAMEPAD) : SDL_INIT_VIDEO);
    initialized = false;
    gamepads = false;
  }
}

static void free_event(WindowEvent *event) {
  if (!event) return;
  free(event->text);
  free(event->source);
  for (int i = 0; i < event->count; i++) free(event->strings[i]);
  free(event->strings);
  free(event->views);
  free(event);
}

static void clear_events(TsiWindow *window) {
  while (window->head) {
    WindowEvent *event = window->head;
    window->head = event->next;
    free_event(event);
  }
  window->tail = NULL;
  free_event(window->current);
  window->current = NULL;
}

TsiWindow *tsi_window_open(const char *title, int width, int height, SDL_WindowFlags flags) {
  if (!tsi_window_init()) return NULL;
  TsiWindow *window = calloc(1, sizeof(*window));
  if (!window) {
    shutdown_unused();
    SDL_OutOfMemory();
    return NULL;
  }
  platform_depth++;
  window->native = SDL_CreateWindow(title, width, height, flags);
  platform_depth--;
  if (!window->native) {
    free(window);
    shutdown_unused();
    return NULL;
  }
  window->open = true;
  window->cursor_visible = true;
  window->next = windows;
  windows = window;
  return window;
}

SDL_Window *tsi_window_sdl(TsiWindow *window) {
  return window ? window->native : NULL;
}

bool tsi_window_is_open(const TsiWindow *window) {
  return window && window->open;
}

uint64_t tsi_window_pixels(const TsiWindow *window) {
  return window ? window->pixels : 0;
}

bool tsi_window_acquire(TsiWindow *window) {
  if (!main_thread()) return false;
  if (!window || !window->open) return SDL_SetError("the window is closed");
  if (window->leases == UINT_MAX) return SDL_SetError("too many window surface leases");
  window->leases++;
  return true;
}

bool tsi_window_claim_renderer(TsiWindow *window, const void *owner) {
  if (!main_thread()) return false;
  if (!window || !window->open) return SDL_SetError("the window is closed");
  if (!owner) return SDL_SetError("a window renderer needs an owner");
  if (window->renderer && window->renderer != owner)
    return SDL_SetError("the window already has a renderer");
  window->renderer = owner;
  return true;
}

void tsi_window_unclaim_renderer(TsiWindow *window, const void *owner) {
  if (!main_thread()) return;
  if (!window || !owner || window->renderer != owner) {
    SDL_SetError("the window renderer belongs to another owner");
    return;
  }
  window->renderer = NULL;
}

static bool apply_cursor(TsiWindow *window, SDL_Cursor *cursor, bool visible) {
  if (!window->open) return false;
  if (SDL_GetMouseFocus() != window->native) return true;
  if (!cursor) cursor = SDL_GetDefaultCursor();
  if (!SDL_SetCursor(cursor)) return false;
  if (!window->open) return false;
  if (SDL_GetMouseFocus() != window->native) return true;
  bool ok = visible ? SDL_ShowCursor() : SDL_HideCursor();
  return ok && window->open;
}

static void restore_mouse_cursor(void) {
  SDL_Window *focus = SDL_GetMouseFocus();
  for (TsiWindow *window = windows; window; window = window->next) {
    if (!window->open || window->native != focus) continue;
    if (!tsi_window_acquire(window)) return;
    apply_cursor(window, window->cursor, window->cursor_visible);
    tsi_window_release(window);
    return;
  }
  SDL_SetCursor(SDL_GetDefaultCursor());
  SDL_ShowCursor();
}

static void free_cursor(SDL_Cursor *cursor) {
  if (!cursor) return;
  if (SDL_GetCursor() == cursor) restore_mouse_cursor();
  SDL_DestroyCursor(cursor);
}

static void destroy_closed(TsiWindow *window) {
  if (window->open || window->leases || window->closing || pumping) return;
  TsiWindow **link = &windows;
  while (*link != window) link = &(*link)->next;
  *link = window->next;
  platform_depth++;
  free_cursor(window->cursor);
  SDL_DestroyWindow(window->native);
  platform_depth--;
  free(window);
  shutdown_unused();
}

void tsi_window_release(TsiWindow *window) {
  if (!main_thread() || !window) return;
  if (!window->leases) {
    SDL_SetError("the window has no surface lease to release");
    return;
  }
  window->leases--;
  destroy_closed(window);
}

void tsi_window_close(TsiWindow *window) {
  if (!main_thread() || !window || !window->open) return;
  window->open = false;
  // SDL's hide notification can synchronously release a renderer's last lease.
  window->closing = true;
  platform_depth++;
  SDL_HideWindow(window->native);
  if (window->cursor && SDL_GetCursor() == window->cursor) restore_mouse_cursor();
  platform_depth--;
  clear_events(window);
  window->closing = false;
  // A renderer must release its surface before the last lease destroys the
  // native handle. In particular, unconfiguring a Dawn surface is not release.
  destroy_closed(window);
}

bool tsi_window_set_cursor(TsiWindow *window, SDL_SystemCursor kind, bool visible) {
  if (!tsi_window_acquire(window)) return false;
  if ((unsigned)kind >= SDL_SYSTEM_CURSOR_COUNT || window->cursor_changing) {
    bool changing = window->cursor_changing;
    tsi_window_release(window);
    return SDL_SetError(changing ? "window cursor changes cannot be reentered" : "invalid system cursor");
  }
  window->cursor_changing = true;
  platform_depth++;
  SDL_Cursor *old = window->cursor;
  SDL_Cursor *next = old;
  if (!old || window->cursor_kind != kind) next = SDL_CreateSystemCursor(kind);
  bool ok = next && apply_cursor(window, next, visible);
  char *error = !ok && window->open ? SDL_strdup(SDL_GetError()) : NULL;
  if (ok) {
    window->cursor = next;
    window->cursor_kind = kind;
    window->cursor_visible = visible;
    if (old != next) free_cursor(old);
  } else if (next) {
    if (window->open) apply_cursor(window, old, window->cursor_visible);
    if (next != old) free_cursor(next);
  }
  bool closed = !window->open;
  window->cursor_changing = false;
  platform_depth--;
  tsi_window_release(window);
  if (error) {
    SDL_SetError("%s", error);
    SDL_free(error);
  }
  if (closed) return SDL_SetError("the window closed while changing its cursor");
  return ok;
}

static char *copy_text(const char *text) {
  if (!text) return NULL;
  size_t size = strlen(text) + 1;
  char *copy = malloc(size);
  if (copy) memcpy(copy, text, size);
  return copy;
}

static bool copy_strings(WindowEvent *copy, const char *const *strings, int count) {
  if (count < 0 || (count && !strings)) return SDL_SetError("invalid window event string list");
  if (!count) return true;
  copy->strings = calloc((size_t)count, sizeof(*copy->strings));
  copy->views = calloc((size_t)count, sizeof(*copy->views));
  if (!copy->strings || !copy->views) return SDL_OutOfMemory();
  copy->count = count;
  for (int i = 0; i < count; i++) {
    copy->strings[i] = copy_text(strings[i]);
    if (strings[i] && !copy->strings[i]) return SDL_OutOfMemory();
    copy->views[i] = copy->strings[i];
  }
  return true;
}

static WindowEvent *copy_event(const SDL_Event *event) {
  WindowEvent *copy = calloc(1, sizeof(*copy));
  if (!copy) { SDL_OutOfMemory(); return NULL; }
  copy->event = *event;
  const char *text = NULL;
  const char *source = NULL;
  if (event->type == SDL_EVENT_TEXT_INPUT) text = event->text.text;
  else if (event->type == SDL_EVENT_TEXT_EDITING) text = event->edit.text;
  else if (event->type >= SDL_EVENT_DROP_FILE && event->type <= SDL_EVENT_DROP_POSITION) {
    text = event->drop.data;
    source = event->drop.source;
  }
  copy->text = copy_text(text);
  copy->source = copy_text(source);
  if ((text && !copy->text) || (source && !copy->source)) {
    SDL_OutOfMemory();
    free_event(copy);
    return NULL;
  }
  if (event->type == SDL_EVENT_TEXT_INPUT) copy->event.text.text = copy->text;
  else if (event->type == SDL_EVENT_TEXT_EDITING) copy->event.edit.text = copy->text;
  else if (event->type >= SDL_EVENT_DROP_FILE && event->type <= SDL_EVENT_DROP_POSITION) {
    copy->event.drop.data = copy->text;
    copy->event.drop.source = copy->source;
  } else if (event->type == SDL_EVENT_TEXT_EDITING_CANDIDATES) {
    if (!copy_strings(copy, event->edit_candidates.candidates, event->edit_candidates.num_candidates)) {
      free_event(copy);
      return NULL;
    }
    copy->event.edit_candidates.candidates = copy->views;
  } else if (event->type == SDL_EVENT_CLIPBOARD_UPDATE) {
    if (!copy_strings(copy, event->clipboard.mime_types, event->clipboard.num_mime_types)) {
      free_event(copy);
      return NULL;
    }
    copy->event.clipboard.mime_types = copy->views;
  }
  return copy;
}

static bool broadcast_event(const SDL_Event *event) {
  Uint32 type = event->type;
  return (type >= SDL_EVENT_QUIT && type <= SDL_EVENT_SYSTEM_THEME_CHANGED)
      || (type >= SDL_EVENT_DISPLAY_FIRST && type <= SDL_EVENT_DISPLAY_LAST)
      || (type >= SDL_EVENT_JOYSTICK_AXIS_MOTION && type <= SDL_EVENT_JOYSTICK_UPDATE_COMPLETE)
      || (type >= SDL_EVENT_GAMEPAD_AXIS_MOTION && type <= SDL_EVENT_GAMEPAD_STEAM_HANDLE_UPDATED)
      || (type >= SDL_EVENT_AUDIO_DEVICE_ADDED && type <= SDL_EVENT_AUDIO_DEVICE_FORMAT_CHANGED)
      || (type >= SDL_EVENT_CAMERA_DEVICE_ADDED && type <= SDL_EVENT_CAMERA_DEVICE_DENIED)
      || type == SDL_EVENT_KEYMAP_CHANGED || type == SDL_EVENT_KEYBOARD_ADDED
      || type == SDL_EVENT_SCREEN_KEYBOARD_SHOWN || type == SDL_EVENT_SCREEN_KEYBOARD_HIDDEN
      || type == SDL_EVENT_KEYBOARD_REMOVED || type == SDL_EVENT_MOUSE_ADDED
      || type == SDL_EVENT_MOUSE_REMOVED || type == SDL_EVENT_CLIPBOARD_UPDATE
      || type == SDL_EVENT_SENSOR_UPDATE
      || (type >= SDL_EVENT_USER && event->user.windowID == 0);
}

static void reap_closed(void) {
  for (;;) {
    TsiWindow *closed = NULL;
    for (TsiWindow *window = windows; window; window = window->next) {
      if (!window->open && !window->leases && !window->closing) { closed = window; break; }
    }
    if (!closed) break;
    destroy_closed(closed);
  }
  shutdown_unused();
}

bool tsi_window_pump(void) {
  if (!main_thread()) return false;
  if (!initialized) return true;
  if (pumping) return SDL_SetError("window event pumping cannot be reentered");
  pumping = true;
  SDL_Event event;
  while (SDL_PollEvent(&event)) {
    SDL_Window *target = SDL_GetWindowFromEvent(&event);
    bool broadcast = !target && broadcast_event(&event);
    for (TsiWindow *window = windows; window; window = window->next) {
      if (!window->open || (!broadcast && target != window->native)) continue;
      if (event.type == SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED) window->pixels++;
      if (event.type == SDL_EVENT_WINDOW_MOUSE_ENTER || event.type == SDL_EVENT_WINDOW_FOCUS_GAINED) {
        platform_depth++;
        bool ok = apply_cursor(window, window->cursor, window->cursor_visible);
        platform_depth--;
        if (!window->open) continue;
        if (!ok) { pumping = false; reap_closed(); return false; }
      }
      WindowEvent *copy = copy_event(&event);
      if (!copy) { pumping = false; reap_closed(); return false; }
      if (window->tail) window->tail->next = copy;
      else window->head = copy;
      window->tail = copy;
    }
  }
  pumping = false;
  reap_closed();
  return true;
}

bool tsi_window_wait(void) {
  if (!main_thread()) return false;
  if (!initialized) return SDL_SetError("there are no windows to wait for");
  for (TsiWindow *window = windows; window; window = window->next) {
    if (window->head) return true;
  }
  if (pumping) return SDL_SetError("window event waiting cannot be reentered");
  pumping = true;
  bool ok = SDL_WaitEvent(NULL);
  pumping = false;
  reap_closed();
  return ok;
}

bool tsi_window_poll(TsiWindow *window, SDL_Event *event) {
  if (!main_thread() || !window || !event || !window->open) return false;
  free_event(window->current);
  window->current = window->head;
  if (!window->current) return false;
  window->head = window->current->next;
  if (!window->head) window->tail = NULL;
  *event = window->current->event;
  return true;
}

// Public host SDK surface (`<ferrits/window.h>`).
#include "include/ferrits/window.h"

bool ferrits_window_init(void) { return tsi_window_init(); }
bool ferrits_window_gamepads(void) { return tsi_window_gamepads(); }
ferrits_window *ferrits_window_open(const char *title, int width, int height, SDL_WindowFlags flags) {
  return (ferrits_window *)(void *)tsi_window_open(title, width, height, flags);
}
SDL_Window *ferrits_window_sdl(ferrits_window *window) {
  return tsi_window_sdl((TsiWindow *)(void *)window);
}
bool ferrits_window_acquire(ferrits_window *window) {
  return tsi_window_acquire((TsiWindow *)(void *)window);
}
void ferrits_window_release(ferrits_window *window) {
  tsi_window_release((TsiWindow *)(void *)window);
}
bool ferrits_window_claim_renderer(ferrits_window *window, const void *owner) {
  return tsi_window_claim_renderer((TsiWindow *)(void *)window, owner);
}
void ferrits_window_unclaim_renderer(ferrits_window *window, const void *owner) {
  tsi_window_unclaim_renderer((TsiWindow *)(void *)window, owner);
}
void ferrits_window_close(ferrits_window *window) {
  tsi_window_close((TsiWindow *)(void *)window);
}
bool ferrits_window_is_open(const ferrits_window *window) {
  return tsi_window_is_open((const TsiWindow *)(const void *)window);
}
uint64_t ferrits_window_pixels(const ferrits_window *window) {
  return tsi_window_pixels((const TsiWindow *)(const void *)window);
}
bool ferrits_window_set_cursor(ferrits_window *window, SDL_SystemCursor kind, bool visible) {
  return tsi_window_set_cursor((TsiWindow *)(void *)window, kind, visible);
}
bool ferrits_window_pump(void) { return tsi_window_pump(); }
bool ferrits_window_wait(void) { return tsi_window_wait(); }
bool ferrits_window_poll(ferrits_window *window, SDL_Event *event) {
  return tsi_window_poll((TsiWindow *)(void *)window, event);
}
