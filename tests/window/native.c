#include "window.h"
#ifdef TSI_WINDOW_RAYLIB_TEST
#include "raylib.h"
#endif

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHECK(condition) do { \
  if (!(condition)) { \
    fprintf(stderr, "%s:%d: %s failed: %s\n", __FILE__, __LINE__, #condition, SDL_GetError()); \
    abort(); \
  } \
} while (0)

static Uint32 message_type;

static SDL_WindowID window_id(TsiWindow *window) {
  CHECK(window);
  CHECK(tsi_window_is_open(window));
  SDL_WindowID id = SDL_GetWindowID(tsi_window_sdl(window));
  CHECK(id != 0);
  return id;
}

static void drain(TsiWindow *window) {
  SDL_Event event;
  while (tsi_window_poll(window, &event)) {}
}

static void push_message(SDL_WindowID id, int code) {
  SDL_Event event = {0};
  event.type = message_type;
  event.user.windowID = id;
  event.user.code = code;
  CHECK(SDL_PushEvent(&event));
}

static void expect_messages(TsiWindow *window, SDL_WindowID id, const int *codes, size_t count) {
  SDL_Event event;
  size_t seen = 0;
  while (tsi_window_poll(window, &event)) {
    if (event.type != message_type) continue;
    CHECK(seen < count);
    CHECK(event.user.code == codes[seen]);
    CHECK(event.user.windowID == id || event.user.windowID == 0);
    seen++;
  }
  CHECK(seen == count);
}

static void isolated_order(TsiWindow *a, TsiWindow *b) {
  SDL_WindowID aid = window_id(a), bid = window_id(b);
  push_message(aid, 1);
  push_message(bid, 11);
  push_message(0, 99);
  push_message(aid, 2);
  push_message(bid, 12);
  CHECK(tsi_window_pump());
  CHECK(tsi_window_wait());
  const int acodes[] = {1, 99, 2}, bcodes[] = {11, 99, 12};
  expect_messages(b, bid, bcodes, 3);
  expect_messages(a, aid, acodes, 3);

  SDL_Event event = {0};
  event.type = SDL_EVENT_SCREEN_KEYBOARD_SHOWN;
  CHECK(SDL_PushEvent(&event));
  event.type = SDL_EVENT_SCREEN_KEYBOARD_HIDDEN;
  CHECK(SDL_PushEvent(&event));
  CHECK(tsi_window_pump());
  TsiWindow *readers[] = {b, a};
  for (size_t i = 0; i < sizeof(readers) / sizeof(readers[0]); i++) {
    CHECK(tsi_window_poll(readers[i], &event));
    CHECK(event.type == SDL_EVENT_SCREEN_KEYBOARD_SHOWN);
    CHECK(tsi_window_poll(readers[i], &event));
    CHECK(event.type == SDL_EVENT_SCREEN_KEYBOARD_HIDDEN);
    CHECK(!tsi_window_poll(readers[i], &event));
  }

  enum { COUNT = 4097 };
  for (int i = 0; i < COUNT; i++) {
    push_message(aid, i);
    push_message(bid, COUNT + i);
  }
  CHECK(tsi_window_pump());
  for (int i = 0; i < COUNT; i++) {
    CHECK(tsi_window_poll(b, &event));
    CHECK(event.type == message_type && event.user.windowID == bid);
    CHECK(event.user.code == COUNT + i);
  }
  CHECK(!tsi_window_poll(b, &event));
  for (int i = 0; i < COUNT; i++) {
    CHECK(tsi_window_poll(a, &event));
    CHECK(event.type == message_type && event.user.windowID == aid);
    CHECK(event.user.code == i);
  }
  CHECK(!tsi_window_poll(a, &event));
}

static void check_payload(const SDL_Event *event, Uint32 type) {
  CHECK(event->type == type);
  switch (type) {
    case SDL_EVENT_TEXT_INPUT:
      CHECK(strcmp(event->text.text, "salama text") == 0);
      break;
    case SDL_EVENT_TEXT_EDITING:
      CHECK(strcmp(event->edit.text, "salama text") == 0);
      CHECK(event->edit.start == 2 && event->edit.length == 3);
      break;
    case SDL_EVENT_TEXT_EDITING_CANDIDATES:
      CHECK(event->edit_candidates.num_candidates == 2);
      CHECK(event->edit_candidates.selected_candidate == 1);
      CHECK(event->edit_candidates.horizontal);
      CHECK(strcmp(event->edit_candidates.candidates[0], "candidate one") == 0);
      CHECK(strcmp(event->edit_candidates.candidates[1], "candidate two") == 0);
      break;
    case SDL_EVENT_DROP_FILE:
    case SDL_EVENT_DROP_TEXT:
      CHECK(strcmp(event->drop.data, "salama text") == 0);
      CHECK(strcmp(event->drop.source, "salama source") == 0);
      CHECK(event->drop.x == 12.5f && event->drop.y == 19.25f);
      break;
    case SDL_EVENT_CLIPBOARD_UPDATE:
      CHECK(event->clipboard.owner);
      CHECK(event->clipboard.num_mime_types == 2);
      CHECK(strcmp(event->clipboard.mime_types[0], "candidate one") == 0);
      CHECK(strcmp(event->clipboard.mime_types[1], "candidate two") == 0);
      break;
    default:
      CHECK(false);
  }
}

static void payload_copies(TsiWindow *a, TsiWindow *b, Uint32 type) {
  char text[] = "salama text", source[] = "salama source";
  char first[] = "candidate one", second[] = "candidate two";
  const char *strings[] = {first, second};
  SDL_Event event = {0};
  event.type = type;
  if (type == SDL_EVENT_CLIPBOARD_UPDATE) {
    event.clipboard.owner = true;
    event.clipboard.num_mime_types = 2;
    event.clipboard.mime_types = strings;
    CHECK(SDL_PushEvent(&event));
  } else {
    for (int i = 0; i < 2; i++) {
      SDL_WindowID id = window_id(i == 0 ? a : b);
      if (type == SDL_EVENT_TEXT_INPUT) {
        event.text.windowID = id;
        event.text.text = text;
      } else if (type == SDL_EVENT_TEXT_EDITING) {
        event.edit.windowID = id;
        event.edit.text = text;
        event.edit.start = 2;
        event.edit.length = 3;
      } else if (type == SDL_EVENT_TEXT_EDITING_CANDIDATES) {
        event.edit_candidates.windowID = id;
        event.edit_candidates.candidates = strings;
        event.edit_candidates.num_candidates = 2;
        event.edit_candidates.selected_candidate = 1;
        event.edit_candidates.horizontal = true;
      } else {
        event.drop.windowID = id;
        event.drop.data = text;
        event.drop.source = source;
        event.drop.x = 12.5f;
        event.drop.y = 19.25f;
      }
      CHECK(SDL_PushEvent(&event));
    }
  }
  CHECK(tsi_window_pump());
  memset(text, 'x', sizeof(text) - 1);
  memset(source, 'x', sizeof(source) - 1);
  memset(first, 'x', sizeof(first) - 1);
  memset(second, 'x', sizeof(second) - 1);
  strings[0] = strings[1] = NULL;
  CHECK(tsi_window_pump());
  CHECK(tsi_window_pump());

  SDL_Event held, other;
  CHECK(tsi_window_poll(a, &held));
  check_payload(&held, type);
  CHECK(tsi_window_poll(b, &other));
  check_payload(&other, type);
  if (type == SDL_EVENT_CLIPBOARD_UPDATE) {
    CHECK(held.clipboard.mime_types != other.clipboard.mime_types);
    CHECK(held.clipboard.mime_types[0] != other.clipboard.mime_types[0]);
  }
  CHECK(!tsi_window_poll(b, &other));
  push_message(window_id(b), 71);
  CHECK(tsi_window_pump());
  const int codes[] = {71};
  expect_messages(b, window_id(b), codes, 1);
  check_payload(&held, type);
  CHECK(!tsi_window_poll(a, &other));
}

static void close_with_pending(TsiWindow *a, TsiWindow *b) {
  SDL_WindowID aid = window_id(a), bid = window_id(b);
  SDL_Event text = {0};
  text.type = SDL_EVENT_TEXT_INPUT;
  text.text.windowID = aid;
  text.text.text = "pending salama text";
  CHECK(SDL_PushEvent(&text));
  push_message(aid, 5);
  push_message(bid, 6);
  CHECK(tsi_window_pump());
  tsi_window_close(a);
  CHECK(SDL_GetWindowFromID(aid) == NULL);
  const int codes[] = {6};
  expect_messages(b, bid, codes, 1);
  CHECK(tsi_window_is_open(b));
  CHECK(SDL_GetWindowFromID(bid) == tsi_window_sdl(b));
  tsi_window_close(b);
}

static void leases(void) {
  TsiWindow *a = tsi_window_open("salama leased", 32, 32, 0);
  TsiWindow *b = tsi_window_open("salama observer", 32, 32, SDL_WINDOW_HIDDEN);
  SDL_WindowID aid = window_id(a), bid = window_id(b);
  SDL_Window *native = tsi_window_sdl(a);
  CHECK(tsi_window_pump());
  drain(a);
  drain(b);
  CHECK(tsi_window_acquire(a));
  CHECK(tsi_window_acquire(a));
  CHECK((SDL_GetWindowFlags(native) & SDL_WINDOW_HIDDEN) == 0);
  tsi_window_close(a);
  CHECK(!tsi_window_is_open(a));
  CHECK(SDL_GetWindowFromID(aid) == native);
  CHECK((SDL_GetWindowFlags(native) & SDL_WINDOW_HIDDEN) != 0);
  CHECK(tsi_window_sdl(a) == native);
  CHECK(!tsi_window_acquire(a));
  CHECK(SDL_GetError()[0] != '\0');
  SDL_Event event;
  CHECK(!tsi_window_poll(a, &event));
  push_message(aid, 31);
  push_message(bid, 32);
  CHECK(tsi_window_pump());
  const int codes[] = {32};
  expect_messages(b, bid, codes, 1);
  tsi_window_release(a);
  CHECK(SDL_GetWindowFromID(aid) == native);
  CHECK(!tsi_window_acquire(a));
  tsi_window_release(a);
  CHECK(SDL_GetWindowFromID(aid) == NULL);
  tsi_window_close(b);
}

typedef struct CloseWatch {
  TsiWindow *window;
  SDL_Window *native;
  SDL_WindowID id;
  bool released;
  bool destroyed;
} CloseWatch;

static bool SDLCALL release_during_hide(void *context, SDL_Event *event) {
  CloseWatch *watch = context;
  if (event->type == SDL_EVENT_WINDOW_HIDDEN && event->window.windowID == watch->id) {
    CHECK(!watch->released);
    tsi_window_release(watch->window);
    CHECK(SDL_GetWindowFromID(watch->id) == watch->native);
    watch->released = true;
  }
  if (event->type == SDL_EVENT_WINDOW_DESTROYED && event->window.windowID == watch->id) {
    CHECK(watch->released);
    watch->destroyed = true;
  }
  return true;
}

static void close_reentrancy(void) {
  TsiWindow *observer = tsi_window_open("salama observer", 32, 32, SDL_WINDOW_HIDDEN);
  TsiWindow *window = tsi_window_open("salama closing", 32, 32, 0);
  CHECK(observer && window);
  CloseWatch watch = {window, tsi_window_sdl(window), window_id(window), false, false};
  CHECK(tsi_window_acquire(window));
  CHECK(SDL_AddEventWatch(release_during_hide, &watch));
  tsi_window_close(window);
  CHECK(watch.released && watch.destroyed);
  CHECK(SDL_GetWindowFromID(watch.id) == NULL);
  SDL_RemoveEventWatch(release_during_hide, &watch);
  tsi_window_close(observer);
}

static void external_subsystem_ownership(void) {
  CHECK(SDL_InitSubSystem(SDL_INIT_VIDEO | SDL_INIT_EVENTS));
  SDL_Window *external = SDL_CreateWindow("salama external", 32, 32, SDL_WINDOW_HIDDEN);
  CHECK(external);
  SDL_WindowID id = SDL_GetWindowID(external);
  CHECK(id != 0);
  TsiWindow *managed = tsi_window_open("salama managed", 32, 32, SDL_WINDOW_HIDDEN);
  CHECK(window_id(managed) != id);
  tsi_window_close(managed);
  CHECK(SDL_WasInit(SDL_INIT_VIDEO) == SDL_INIT_VIDEO);
  CHECK(SDL_WasInit(SDL_INIT_EVENTS) == SDL_INIT_EVENTS);
  CHECK(SDL_GetWindowFromID(id) == external);
  SDL_DestroyWindow(external);
  SDL_QuitSubSystem(SDL_INIT_VIDEO | SDL_INIT_EVENTS);
  CHECK(SDL_WasInit(SDL_INIT_VIDEO | SDL_INIT_EVENTS | SDL_INIT_GAMEPAD) == 0);
}

#ifdef TSI_WINDOW_RAYLIB_TEST
static void raylib_coexistence(void) {
  TsiWindow *peer = tsi_window_open("salama peer", 64, 64, SDL_WINDOW_HIDDEN);
  SDL_WindowID peer_id = window_id(peer);
  SDL_VirtualJoystickDesc descriptor;
  SDL_INIT_INTERFACE(&descriptor);
  descriptor.type = SDL_JOYSTICK_TYPE_GAMEPAD;
  descriptor.naxes = SDL_GAMEPAD_AXIS_COUNT;
  descriptor.nbuttons = SDL_GAMEPAD_BUTTON_COUNT;
  descriptor.name = "salama virtual gamepad";
  SDL_JoystickID virtual_id = SDL_AttachVirtualJoystick(&descriptor);
  CHECK(virtual_id != 0);
  CHECK(SDL_IsGamepad(virtual_id));
  SDL_Gamepad *external = SDL_OpenGamepad(virtual_id);
  CHECK(external);
  CHECK(SDL_GetGamepadID(external) == virtual_id);
  CHECK(SDL_GamepadConnected(external));
  CHECK(tsi_window_pump());
  drain(peer);
  SetTraceLogLevel(LOG_WARNING);
  SetConfigFlags(FLAG_WINDOW_HIDDEN);
  InitWindow(64, 64, "salama raylib");
  CHECK(IsWindowReady());
  CHECK(SDL_GetWindowFromID(peer_id) == tsi_window_sdl(peer));
  int joystick_count = 0;
  SDL_JoystickID *joysticks = SDL_GetJoysticks(&joystick_count);
  CHECK(joysticks);
  int gamepad_slot = -1;
  for (int i = 0; i < joystick_count; i++) {
    if (joysticks[i] == virtual_id) gamepad_slot = i;
  }
  SDL_free(joysticks);
  CHECK(gamepad_slot >= 0);
  CHECK(IsGamepadAvailable(gamepad_slot));
  CHECK(strcmp(GetGamepadName(gamepad_slot), descriptor.name) == 0);
  int count = 0;
  SDL_Window **all = SDL_GetWindows(&count);
  CHECK(all && count == 2);
  SDL_WindowID raylib_id = 0;
  for (int i = 0; i < count; i++) {
    if (SDL_GetWindowID(all[i]) != peer_id) raylib_id = SDL_GetWindowID(all[i]);
  }
  SDL_free(all);
  CHECK(raylib_id != 0);
  PollInputEvents();
  drain(peer);
  message_type = SDL_RegisterEvents(1);
  CHECK(message_type != 0);
  push_message(peer_id, 401);
  SDL_Event event = {0};
  event.type = SDL_EVENT_KEY_DOWN;
  event.key.windowID = peer_id;
  event.key.scancode = SDL_SCANCODE_A;
  event.key.key = SDLK_A;
  event.key.down = true;
  CHECK(SDL_PushEvent(&event));
  push_message(0, 402);
  event.key.windowID = raylib_id;
  event.key.scancode = SDL_SCANCODE_B;
  event.key.key = SDLK_B;
  CHECK(SDL_PushEvent(&event));
  event = (SDL_Event){0};
  event.type = SDL_EVENT_TEXT_INPUT;
  event.text.windowID = raylib_id;
  event.text.text = "A\xc3\xa9\xe2\x82\xac\xf0\x90\x8d\x88";
  CHECK(SDL_PushEvent(&event));
  PollInputEvents();
  CHECK(IsKeyPressed(KEY_B));
  CHECK(!IsKeyPressed(KEY_A));
  const int codepoints[] = {0x41, 0xe9, 0x20ac, 0x10348};
  for (size_t i = 0; i < sizeof(codepoints) / sizeof(codepoints[0]); i++) CHECK(GetCharPressed() == codepoints[i]);
  CHECK(GetCharPressed() == 0);
  CHECK(tsi_window_poll(peer, &event));
  CHECK(event.type == message_type && event.user.code == 401);
  CHECK(event.user.windowID == peer_id);
  CHECK(tsi_window_poll(peer, &event));
  CHECK(event.type == SDL_EVENT_KEY_DOWN && event.key.windowID == peer_id);
  CHECK(event.key.scancode == SDL_SCANCODE_A);
  CHECK(tsi_window_poll(peer, &event));
  CHECK(event.type == message_type && event.user.code == 402);
  CHECK(event.user.windowID == 0);
  CHECK(!tsi_window_poll(peer, &event));
  event = (SDL_Event){0};
  event.type = SDL_EVENT_JOYSTICK_REMOVED;
  event.jdevice.which = virtual_id;
  CHECK(SDL_PushEvent(&event));
  PollInputEvents();
  CHECK(!IsGamepadAvailable(gamepad_slot));
  CHECK(SDL_GetGamepadID(external) == virtual_id);
  CHECK(SDL_GamepadConnected(external));
  push_message(peer_id, 503);
  CloseWindow();
  CHECK(!IsWindowReady());
  CHECK(tsi_window_is_open(peer));
  CHECK(SDL_GetWindowFromID(peer_id) == tsi_window_sdl(peer));
  CHECK(SDL_GetWindowFromID(raylib_id) == NULL);
  CHECK(SDL_GetGamepadID(external) == virtual_id);
  CHECK(SDL_GamepadConnected(external));
  SDL_CloseGamepad(external);
  CHECK(SDL_DetachVirtualJoystick(virtual_id));
  CHECK(tsi_window_pump());
  const int codes[] = {503};
  expect_messages(peer, peer_id, codes, 1);
  tsi_window_close(peer);
  CHECK(SDL_WasInit(SDL_INIT_VIDEO | SDL_INIT_GAMEPAD) == 0);
  SDL_Quit();
  puts("raylib window coexistence verified");
}
#endif

int main(int argc, char **argv) {
#ifdef TSI_WINDOW_RAYLIB_TEST
  if (argc == 2 && strcmp(argv[1], "--raylib-coexistence") == 0) {
    raylib_coexistence();
    return 0;
  }
#endif
  if (argc == 2 && strcmp(argv[1], "--expect-init-failure") == 0) {
    CHECK(!tsi_window_init());
    CHECK(SDL_GetError()[0] != '\0');
    CHECK(tsi_window_open("salama unavailable", 32, 32, 0) == NULL);
    CHECK(SDL_GetError()[0] != '\0');
    CHECK(SDL_WasInit(SDL_INIT_VIDEO | SDL_INIT_GAMEPAD) == 0);
    CHECK(!tsi_window_wait());
    puts("window init failure verified");
    return 0;
  }
  CHECK(argc == 1);
  for (int cycle = 0; cycle < 4; cycle++) {
    CHECK(tsi_window_init());
    CHECK(tsi_window_init());
    TsiWindow *a = tsi_window_open("salama first", 32, 32, SDL_WINDOW_HIDDEN);
    TsiWindow *b = tsi_window_open("salama second", 32, 32, SDL_WINDOW_HIDDEN);
    CHECK(window_id(a) != window_id(b));
    message_type = SDL_RegisterEvents(1);
    CHECK(message_type != 0);
    CHECK(tsi_window_pump());
    drain(a);
    drain(b);
    isolated_order(a, b);
    const Uint32 types[] = {SDL_EVENT_TEXT_INPUT, SDL_EVENT_TEXT_EDITING,
      SDL_EVENT_TEXT_EDITING_CANDIDATES, SDL_EVENT_DROP_FILE, SDL_EVENT_DROP_TEXT,
      SDL_EVENT_CLIPBOARD_UPDATE};
    for (size_t i = 0; i < sizeof(types) / sizeof(types[0]); i++) payload_copies(a, b, types[i]);
    close_with_pending(a, b);
    CHECK(SDL_WasInit(SDL_INIT_VIDEO | SDL_INIT_GAMEPAD) == 0);
    leases();
    CHECK(SDL_WasInit(SDL_INIT_VIDEO | SDL_INIT_GAMEPAD) == 0);
    CHECK(tsi_window_pump());
    CHECK(!tsi_window_wait());
  }
  close_reentrancy();
  external_subsystem_ownership();
  SDL_Quit();
  puts("native window ownership verified");
  return 0;
}
