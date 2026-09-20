#include "window.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHECK(condition) do { \
  if (!(condition)) { \
    fprintf(stderr, "%s:%d: %s failed: %s\n", __FILE__, __LINE__, #condition, SDL_GetError()); \
    abort(); \
  } \
} while (0)

struct SDL_Cursor { SDL_SystemCursor kind; };
typedef struct { SDL_Cursor *cursor; bool alive; } CursorRecord;
static CursorRecord records[64];
static size_t created;
static size_t destroyed;
static SDL_Cursor default_cursor = {SDL_SYSTEM_CURSOR_DEFAULT};
static SDL_Cursor *active = &default_cursor;
static SDL_Window *mouse_focus;
static bool shown = true;
static bool fail_create;
static bool fail_set;
static bool fail_show;
static TsiWindow *close_on_set;
static TsiWindow *close_on_show;

static CursorRecord *live_cursor(SDL_Cursor *cursor) {
  for (size_t i = created; i > 0; i--) {
    if (records[i - 1].cursor == cursor && records[i - 1].alive) return &records[i - 1];
  }
  CHECK(false);
  return NULL;
}

static SDL_Cursor *fake_create(SDL_SystemCursor kind) {
  if (fail_create) {
    fail_create = false;
    SDL_SetError("Salama cursor creation failed");
    return NULL;
  }
  CHECK(created < sizeof(records) / sizeof(records[0]));
  SDL_Cursor *cursor = malloc(sizeof(*cursor));
  CHECK(cursor);
  cursor->kind = kind;
  records[created++] = (CursorRecord){cursor, true};
  return cursor;
}

static void close_during_cursor_call(TsiWindow **pending) {
  TsiWindow *window = *pending;
  if (!window) return;
  *pending = NULL;
  SDL_Window *native = tsi_window_sdl(window);
  SDL_WindowID id = SDL_GetWindowID(native);
  tsi_window_close(window);
  CHECK(!tsi_window_is_open(window));
  CHECK(SDL_GetWindowFromID(id) == native);
}

static bool fake_set(SDL_Cursor *cursor) {
  if (fail_set) {
    fail_set = false;
    return SDL_SetError("Salama cursor selection failed");
  }
  if (cursor && cursor != &default_cursor) live_cursor(cursor);
  if (cursor) active = cursor;
  close_during_cursor_call(&close_on_set);
  if (cursor && cursor != &default_cursor) live_cursor(cursor);
  return true;
}

static bool fake_show(void) {
  shown = true;
  if (fail_show) {
    fail_show = false;
    return SDL_SetError("Salama cursor visibility failed");
  }
  close_during_cursor_call(&close_on_show);
  return true;
}

static bool fake_hide(void) { shown = false; return true; }
static SDL_Cursor *fake_current(void) { return active; }
static SDL_Cursor *fake_default(void) { return &default_cursor; }
static SDL_Window *fake_focus(void) { return mouse_focus; }

static void fake_destroy(SDL_Cursor *cursor) {
  CHECK(cursor && cursor != &default_cursor);
  CHECK(active != cursor);
  live_cursor(cursor)->alive = false;
  destroyed++;
  free(cursor);
}

#define SDL_CreateSystemCursor fake_create
#define SDL_SetCursor fake_set
#define SDL_ShowCursor fake_show
#define SDL_HideCursor fake_hide
#define SDL_GetCursor fake_current
#define SDL_GetDefaultCursor fake_default
#define SDL_GetMouseFocus fake_focus
#define SDL_DestroyCursor fake_destroy
#include "../../runtime/window_sdl.c"
#undef SDL_CreateSystemCursor
#undef SDL_SetCursor
#undef SDL_ShowCursor
#undef SDL_HideCursor
#undef SDL_GetCursor
#undef SDL_GetDefaultCursor
#undef SDL_GetMouseFocus
#undef SDL_DestroyCursor

static TsiWindow *open_window(void) {
  TsiWindow *window = tsi_window_open("Salama cursor", 32, 32, SDL_WINDOW_HIDDEN);
  CHECK(window);
  return window;
}

static void enter(TsiWindow *window, Uint32 type) {
  mouse_focus = tsi_window_sdl(window);
  SDL_Event event = {0};
  event.type = type;
  event.window.windowID = SDL_GetWindowID(mouse_focus);
  CHECK(SDL_PushEvent(&event));
  CHECK(tsi_window_pump());
  bool delivered = false;
  while (tsi_window_poll(window, &event)) {
    if (event.type == type) delivered = true;
  }
  CHECK(delivered);
}

static void owners_and_failures(void) {
  TsiWindow *a = open_window();
  TsiWindow *b = open_window();
  enter(a, SDL_EVENT_WINDOW_MOUSE_ENTER);
  CHECK(tsi_window_set_cursor(a, SDL_SYSTEM_CURSOR_TEXT, false));
  SDL_Cursor *text = active;
  CHECK(text->kind == SDL_SYSTEM_CURSOR_TEXT && !shown);
  CHECK(tsi_window_set_cursor(b, SDL_SYSTEM_CURSOR_POINTER, true));
  CHECK(active == text && !shown);
  enter(b, SDL_EVENT_WINDOW_MOUSE_ENTER);
  SDL_Cursor *pointer = active;
  CHECK(pointer->kind == SDL_SYSTEM_CURSOR_POINTER && shown);
  CHECK(tsi_window_set_cursor(a, SDL_SYSTEM_CURSOR_WAIT, true));
  CHECK(active == pointer && shown);
  enter(a, SDL_EVENT_WINDOW_FOCUS_GAINED);
  SDL_Cursor *wait = active;
  CHECK(wait->kind == SDL_SYSTEM_CURSOR_WAIT && shown);
  CHECK(tsi_window_set_cursor(a, SDL_SYSTEM_CURSOR_WAIT, false));
  CHECK(active == wait && !shown);

  size_t before = created;
  size_t freed = destroyed;
  CHECK(!tsi_window_set_cursor(a, SDL_SYSTEM_CURSOR_COUNT, true));
  CHECK(!tsi_window_set_cursor(a, (SDL_SystemCursor)-1, true));
  CHECK(created == before && destroyed == freed && active == wait && !shown);
  fail_create = true;
  CHECK(!tsi_window_set_cursor(a, SDL_SYSTEM_CURSOR_CROSSHAIR, true));
  CHECK(strcmp(SDL_GetError(), "Salama cursor creation failed") == 0);
  CHECK(created == before && destroyed == freed && active == wait && !shown);
  fail_set = true;
  CHECK(!tsi_window_set_cursor(a, SDL_SYSTEM_CURSOR_CROSSHAIR, true));
  CHECK(strcmp(SDL_GetError(), "Salama cursor selection failed") == 0);
  CHECK(created == before + 1 && destroyed == freed + 1 && active == wait && !shown);
  fail_show = true;
  CHECK(!tsi_window_set_cursor(a, SDL_SYSTEM_CURSOR_CROSSHAIR, true));
  CHECK(strcmp(SDL_GetError(), "Salama cursor visibility failed") == 0);
  CHECK(created == before + 2 && destroyed == freed + 2 && active == wait && !shown);
  fail_show = true;
  CHECK(!tsi_window_set_cursor(a, SDL_SYSTEM_CURSOR_WAIT, true));
  CHECK(strcmp(SDL_GetError(), "Salama cursor visibility failed") == 0);
  CHECK(active == wait && !shown);
  enter(b, SDL_EVENT_WINDOW_MOUSE_ENTER);
  CHECK(active == pointer && shown);
  enter(a, SDL_EVENT_WINDOW_MOUSE_ENTER);
  CHECK(active == wait && !shown);

  mouse_focus = tsi_window_sdl(b);
  CHECK(tsi_window_set_cursor(a, SDL_SYSTEM_CURSOR_CROSSHAIR, false));
  CHECK(active == pointer && shown);
  enter(a, SDL_EVENT_WINDOW_MOUSE_ENTER);
  CHECK(active->kind == SDL_SYSTEM_CURSOR_CROSSHAIR && !shown);
  mouse_focus = tsi_window_sdl(b);
  tsi_window_close(a);
  CHECK(active == pointer && shown);
  CHECK(tsi_window_acquire(b));
  SDL_WindowID id = SDL_GetWindowID(tsi_window_sdl(b));
  freed = destroyed;
  tsi_window_close(b);
  CHECK(active == &default_cursor && shown);
  CHECK(SDL_GetWindowFromID(id) != NULL && destroyed == freed);
  mouse_focus = NULL;
  tsi_window_release(b);
  CHECK(SDL_GetWindowFromID(id) == NULL && destroyed == freed + 1);
}

static void reentrant_close(bool during_show) {
  TsiWindow *keeper = open_window();
  TsiWindow *window = open_window();
  enter(window, SDL_EVENT_WINDOW_MOUSE_ENTER);
  CHECK(tsi_window_set_cursor(window, SDL_SYSTEM_CURSOR_TEXT, false));
  SDL_WindowID id = SDL_GetWindowID(tsi_window_sdl(window));
  size_t freed = destroyed;
  if (during_show) close_on_show = window;
  else close_on_set = window;
  CHECK(!tsi_window_set_cursor(window, SDL_SYSTEM_CURSOR_POINTER, true));
  CHECK(strcmp(SDL_GetError(), "the window closed while changing its cursor") == 0);
  CHECK(close_on_set == NULL && close_on_show == NULL);
  CHECK(SDL_GetWindowFromID(id) == NULL);
  CHECK(active == &default_cursor && shown);
  CHECK(destroyed == freed + 2);
  mouse_focus = NULL;
  tsi_window_close(keeper);
}

static void close_during_enter(void) {
  TsiWindow *keeper = open_window();
  TsiWindow *window = open_window();
  CHECK(tsi_window_set_cursor(window, SDL_SYSTEM_CURSOR_TEXT, true));
  mouse_focus = tsi_window_sdl(window);
  SDL_WindowID id = SDL_GetWindowID(mouse_focus);
  close_on_set = window;
  SDL_Event event = {0};
  event.type = SDL_EVENT_WINDOW_MOUSE_ENTER;
  event.window.windowID = id;
  CHECK(SDL_PushEvent(&event));
  CHECK(tsi_window_pump());
  CHECK(close_on_set == NULL);
  CHECK(SDL_GetWindowFromID(id) == NULL);
  CHECK(active == &default_cursor && shown);
  mouse_focus = NULL;
  tsi_window_close(keeper);
}

int main(void) {
  CHECK(SDL_SetHint(SDL_HINT_VIDEO_DRIVER, "dummy"));
  owners_and_failures();
  reentrant_close(false);
  reentrant_close(true);
  close_during_enter();
  CHECK(created == destroyed);
  for (size_t i = 0; i < created; i++) CHECK(!records[i].alive);
  CHECK(active == &default_cursor && shown);
  CHECK(SDL_WasInit(SDL_INIT_VIDEO) == 0);
  puts("window cursors: ok");
  return 0;
}
