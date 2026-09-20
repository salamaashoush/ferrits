#include <SDL3/SDL.h>
#include <stdint.h>
#include <string.h>

int32_t window_test_send(void);

int32_t window_test_send(void) {
  int window_count = 0;
  SDL_Window **windows = SDL_GetWindows(&window_count);
  if (!windows) return -1;
  SDL_WindowID id = 0;
  for (int i = 0; i < window_count; i++) {
    if (strcmp(SDL_GetWindowTitle(windows[i]), "salama typed events") == 0)
      id = SDL_GetWindowID(windows[i]);
  }
  SDL_free(windows);
  if (!id) return -1;

  int32_t count = 0;
  SDL_Event event = {0};
#define PUSH() do { \
  if (!SDL_PushEvent(&event)) return -count - 2; \
  count++; \
} while (0)

  event.type = SDL_EVENT_KEY_DOWN;
  event.key.windowID = id;
  event.key.which = UINT32_C(0xfedcba98);
  event.key.scancode = SDL_SCANCODE_A;
  event.key.key = SDLK_A;
  event.key.mod = SDL_KMOD_LSHIFT | SDL_KMOD_RCTRL | SDL_KMOD_LALT
      | SDL_KMOD_RGUI | SDL_KMOD_CAPS | SDL_KMOD_NUM;
  event.key.down = true;
  event.key.repeat = true;
  PUSH();

  event = (SDL_Event){0};
  event.type = SDL_EVENT_KEY_UP;
  event.key.windowID = id;
  event.key.which = UINT32_C(0xfedcba98);
  event.key.scancode = SDL_SCANCODE_A;
  event.key.key = SDLK_A;
  event.key.mod = SDL_KMOD_CAPS;
  PUSH();

  event = (SDL_Event){0};
  event.type = SDL_EVENT_TEXT_INPUT;
  event.text.windowID = id;
  event.text.text = "A\xc3\xa9\xe2\x82\xac\xf0\x90\x8d\x88";
  PUSH();

  event = (SDL_Event){0};
  event.type = SDL_EVENT_TEXT_EDITING;
  event.edit.windowID = id;
  event.edit.text = "a" "\xf0\x90\x8d\x88" "\xc3\xa9" "\xf0\x90\x8d\x89" "z";
  event.edit.start = 2;
  event.edit.length = 2;
  PUSH();
  event.common.timestamp = 0;
  event.edit.start = -1;
  event.edit.length = -1;
  PUSH();

  static const char *const candidates[] = {"salama", "\xf0\x90\x8d\x88", "\xc3\xa9"};
  event = (SDL_Event){0};
  event.type = SDL_EVENT_TEXT_EDITING_CANDIDATES;
  event.edit_candidates.windowID = id;
  event.edit_candidates.candidates = candidates;
  event.edit_candidates.num_candidates = 3;
  event.edit_candidates.selected_candidate = 2;
  event.edit_candidates.horizontal = true;
  PUSH();

  event = (SDL_Event){0};
  event.type = SDL_EVENT_MOUSE_MOTION;
  event.motion.windowID = id;
  event.motion.which = UINT32_C(0xf1234567);
  event.motion.state = SDL_BUTTON_LMASK | SDL_BUTTON_MMASK;
  event.motion.x = 12.5f;
  event.motion.y = -4.25f;
  event.motion.xrel = 1.5f;
  event.motion.yrel = -2.5f;
  PUSH();

  event = (SDL_Event){0};
  event.type = SDL_EVENT_MOUSE_WHEEL;
  event.wheel.windowID = id;
  event.wheel.which = 123;
  event.wheel.x = 1.5f;
  event.wheel.y = -2.25f;
  event.wheel.direction = SDL_MOUSEWHEEL_FLIPPED;
  event.wheel.mouse_x = 33.5f;
  event.wheel.mouse_y = 17.25f;
  PUSH();

  event = (SDL_Event){0};
  event.type = SDL_EVENT_DROP_TEXT;
  event.drop.windowID = id;
  event.drop.source = "salama source";
  event.drop.data = "salama\r\n\xf0\x90\x8d\x88";
  event.drop.x = -2.5f;
  event.drop.y = 8.25f;
  PUSH();

  event = (SDL_Event){0};
  event.type = SDL_EVENT_FINGER_DOWN;
  event.tfinger.windowID = id;
  event.tfinger.touchID = UINT64_C(0x0020000000000001);
  event.tfinger.fingerID = UINT64_C(0xf123456789abcdef);
  event.tfinger.x = 0.25f;
  event.tfinger.y = 0.75f;
  event.tfinger.dx = -0.125f;
  event.tfinger.dy = 0.0625f;
  event.tfinger.pressure = 0.625f;
  PUSH();
  event.common.timestamp = 0;
  event.type = SDL_EVENT_FINGER_UP;
  event.tfinger.x = 0.5f;
  event.tfinger.y = 0.25f;
  event.tfinger.dx = 0;
  event.tfinger.dy = 0;
  event.tfinger.pressure = 0;
  PUSH();

  event = (SDL_Event){0};
  event.type = SDL_EVENT_WINDOW_CLOSE_REQUESTED;
  event.window.windowID = id;
  PUSH();
  event = (SDL_Event){0};
  event.type = SDL_EVENT_MOUSE_BUTTON_DOWN;
  event.button.windowID = id;
  event.button.which = UINT32_C(0xf1234567);
  event.button.button = SDL_BUTTON_RIGHT;
  event.button.down = true;
  event.button.x = 12.5f;
  event.button.y = -4.25f;
  PUSH();
  event.common.timestamp = 0;
  event.type = SDL_EVENT_MOUSE_BUTTON_UP;
  event.button.button = SDL_BUTTON_LEFT;
  event.button.down = false;
  PUSH();
#undef PUSH
  return count;
}
