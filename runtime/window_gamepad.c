// The Gamepad API over SDL3's gamepads, for `navigator.getGamepads()`.
//
// The standard keeps an index per pad from the moment it connects until it
// goes, the lowest one free, and a pad whose mapping is known reads in the
// standard layout: four axes, then seventeen buttons in the order the
// standard's figure numbers them. SDL3 knows the mapping of every pad it
// calls a gamepad, which is every pad this reads, so every one here is
// `"standard"`. Analog triggers are buttons six and seven with a value, as the
// standard has them, and pressed past Chrome's threshold of 30/255.
//
// State is read when the program asks rather than on every event, which is
// what the standard's own model is: `getGamepads()` updates what it answers.
// The window layer pumps SDL's queue when a window is open; with none open,
// asking pumps it, which is what notices a pad being plugged in.

#include "window.h"

#include "rt.h"
#include "text.h"
#include "arraybuffer.h"

#include <stdio.h>
#include <string.h>

enum { SLOTS = 4, AXES = 4, BUTTONS = 17, TOUCHPAD_BUTTON = 17, MAX_TOUCHES = 4 };

typedef struct {
  SDL_JoystickID id;
  SDL_Gamepad *pad;
  // What the last read saw, so `timestamp` moves only when something did.
  double last[AXES + (BUTTONS + 1) * 3];
  double stamp;
} GamepadSlot;

static GamepadSlot slots[SLOTS];
static bool started;

double ts_perf_now(void);

static int slot_of(SDL_JoystickID id) {
  for (int i = 0; i < SLOTS; i++)
    if (slots[i].pad && slots[i].id == id) return i;
  return -1;
}

// Pads that went are closed and their index freed; pads that came are opened
// into the lowest free index. More than four at once wait for a free one.
static void refresh(void) {
  if (!started) {
    if (!tsi_window_gamepads()) return;
    started = true;
  }
  tsi_window_pump();
  SDL_UpdateGamepads();
  int count = 0;
  SDL_JoystickID *ids = SDL_GetGamepads(&count);
  for (int i = 0; i < SLOTS; i++) {
    if (!slots[i].pad) continue;
    bool present = false;
    for (int j = 0; j < count; j++)
      if (ids[j] == slots[i].id) present = true;
    if (!present || !SDL_GamepadConnected(slots[i].pad)) {
      SDL_CloseGamepad(slots[i].pad);
      memset(&slots[i], 0, sizeof slots[i]);
    }
  }
  for (int j = 0; j < count; j++) {
    if (slot_of(ids[j]) >= 0) continue;
    int free_slot = -1;
    for (int i = 0; i < SLOTS && free_slot < 0; i++)
      if (!slots[i].pad) free_slot = i;
    if (free_slot < 0) break;
    SDL_Gamepad *pad = SDL_OpenGamepad(ids[j]);
    if (!pad) continue;
    slots[free_slot].id = ids[j];
    slots[free_slot].pad = pad;
    slots[free_slot].stamp = ts_perf_now();
    for (size_t k = 0; k < sizeof slots[free_slot].last / sizeof(double); k++)
      slots[free_slot].last[k] = -2;
  }
  SDL_free(ids);
}

// The standard's order, by SDL's name for each.
static const SDL_GamepadButton standard_buttons[BUTTONS] = {
  SDL_GAMEPAD_BUTTON_SOUTH, SDL_GAMEPAD_BUTTON_EAST, SDL_GAMEPAD_BUTTON_WEST,
  SDL_GAMEPAD_BUTTON_NORTH, SDL_GAMEPAD_BUTTON_LEFT_SHOULDER,
  SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER,
  // Six and seven are the triggers, which SDL has as axes.
  SDL_GAMEPAD_BUTTON_INVALID, SDL_GAMEPAD_BUTTON_INVALID,
  SDL_GAMEPAD_BUTTON_BACK, SDL_GAMEPAD_BUTTON_START, SDL_GAMEPAD_BUTTON_LEFT_STICK,
  SDL_GAMEPAD_BUTTON_RIGHT_STICK, SDL_GAMEPAD_BUTTON_DPAD_UP, SDL_GAMEPAD_BUTTON_DPAD_DOWN,
  SDL_GAMEPAD_BUTTON_DPAD_LEFT, SDL_GAMEPAD_BUTTON_DPAD_RIGHT, SDL_GAMEPAD_BUTTON_GUIDE,
};

static double axis_value(SDL_Gamepad *pad, SDL_GamepadAxis axis) {
  double v = (double)SDL_GetGamepadAxis(pad, axis) / 32767.0;
  return v < -1 ? -1 : v > 1 ? 1 : v;
}

// The pads brought up to date, and the length `getGamepads()` answers, which
// is Chrome's four whatever is plugged in.
double ts_window_gamepad_poll(void) {
  refresh();
  return SLOTS;
}

// One pad's state into `out`, a `Float64Array` the caller owns:
//
//   [0] connected, [1] timestamp, [2] buttons, [3] touches,
//   [4..8) the four axes,
//   then three words a button, pressed, touched and value,
//   then four words a touch, its id, its surface, x and y in [-1, 1].
//
// Answers false for an index no pad holds, leaving `out` alone.
int32_t ts_window_gamepad_read(double index, TsArray *out) {
  int i = (int)index;
  if (i < 0 || i >= SLOTS || !slots[i].pad || !out) return 0;
  GamepadSlot *s = &slots[i];
  const bool touchpad = SDL_GetNumGamepadTouchpads(s->pad) > 0
      && SDL_GamepadHasButton(s->pad, SDL_GAMEPAD_BUTTON_TOUCHPAD);
  const int buttons = touchpad ? BUTTONS + 1 : BUTTONS;
  const int need = 8 + buttons * 3 + MAX_TOUCHES * 4;
  if (out->elem_size != (int64_t)sizeof(double) || out->len < need) return 0;
  tsi_view_validate(out);
  // A `Float64Array`'s offset is a multiple of eight by the standard's own
  // rule, which is what the cast cannot see.
  double *o = __builtin_assume_aligned(out->data, _Alignof(double));
  double now[AXES + (BUTTONS + 1) * 3];
  int n = 0;
  now[n++] = axis_value(s->pad, SDL_GAMEPAD_AXIS_LEFTX);
  now[n++] = axis_value(s->pad, SDL_GAMEPAD_AXIS_LEFTY);
  now[n++] = axis_value(s->pad, SDL_GAMEPAD_AXIS_RIGHTX);
  now[n++] = axis_value(s->pad, SDL_GAMEPAD_AXIS_RIGHTY);
  for (int b = 0; b < buttons; b++) {
    double value;
    if (b == 6 || b == 7) {
      value = (double)SDL_GetGamepadAxis(s->pad, b == 6 ? SDL_GAMEPAD_AXIS_LEFT_TRIGGER
                                                          : SDL_GAMEPAD_AXIS_RIGHT_TRIGGER) / 32767.0;
      if (value < 0) value = 0;
      if (value > 1) value = 1;
    } else {
      SDL_GamepadButton which = b == TOUCHPAD_BUTTON ? SDL_GAMEPAD_BUTTON_TOUCHPAD : standard_buttons[b];
      value = SDL_GetGamepadButton(s->pad, which) ? 1 : 0;
    }
    const bool pressed = (b == 6 || b == 7) ? value > 30.0 / 255.0 : value > 0;
    now[n++] = pressed ? 1 : 0;
    now[n++] = value > 0 ? 1 : 0;
    now[n++] = value;
  }
  if (memcmp(now, s->last, (size_t)n * sizeof(double)) != 0) {
    memcpy(s->last, now, (size_t)n * sizeof(double));
    s->stamp = ts_perf_now();
  }
  int touches = 0;
  double *touch = o + 8 + buttons * 3;
  const int surfaces = SDL_GetNumGamepadTouchpads(s->pad);
  for (int surface = 0; surface < surfaces && touches < MAX_TOUCHES; surface++) {
    const int fingers = SDL_GetNumGamepadTouchpadFingers(s->pad, surface);
    for (int f = 0; f < fingers && touches < MAX_TOUCHES; f++) {
      bool down = false;
      float x = 0, y = 0, pressure = 0;
      if (!SDL_GetGamepadTouchpadFinger(s->pad, surface, f, &down, &x, &y, &pressure) || !down)
        continue;
      touch[0] = (double)(surface * 16 + f);
      touch[1] = (double)surface;
      // SDL's is [0, 1] from the top left; the standard's is [-1, 1].
      touch[2] = (double)x * 2 - 1;
      touch[3] = (double)y * 2 - 1;
      touch += 4;
      touches++;
    }
  }
  o[0] = 1;
  o[1] = s->stamp;
  o[2] = buttons;
  o[3] = touches;
  memcpy(o + 4, now, (size_t)n * sizeof(double));
  return 1;
}

// Chrome's spelling, which is what a program matching on a pad's name has
// been written against: the name, then the mapping and the two USB ids.
TsString *ts_window_gamepad_id(double index) {
  int i = (int)index;
  if (i < 0 || i >= SLOTS || !slots[i].pad) return ts_str_new_lit("");
  const char *name = SDL_GetGamepadName(slots[i].pad);
  char text[256];
  snprintf(text, sizeof text, "%s (STANDARD GAMEPAD Vendor: %04x Product: %04x)",
           name ? name : "Gamepad", SDL_GetGamepadVendor(slots[i].pad),
           SDL_GetGamepadProduct(slots[i].pad));
  const size_t n = strlen(text);
  char *data = tsi_bump_k(n + 1, TS_K_STR_DATA);
  memcpy(data, text, n + 1);
  return tsi_str_alloc(data, (int64_t)n);
}

// Which of the standard's two effects the pad can play: one for rumble, two
// for trigger rumble, three for both.
double ts_window_gamepad_effects(double index) {
  int i = (int)index;
  if (i < 0 || i >= SLOTS || !slots[i].pad) return 0;
  SDL_PropertiesID props = SDL_GetGamepadProperties(slots[i].pad);
  double effects = 0;
  if (SDL_GetBooleanProperty(props, SDL_PROP_GAMEPAD_CAP_RUMBLE_BOOLEAN, false)) effects += 1;
  if (SDL_GetBooleanProperty(props, SDL_PROP_GAMEPAD_CAP_TRIGGER_RUMBLE_BOOLEAN, false))
    effects += 2;
  return effects;
}

static uint16_t magnitude(double m) {
  if (!(m > 0)) return 0;
  if (m >= 1) return 0xFFFF;
  return (uint16_t)(m * 0xFFFF);
}

// `dual-rumble` is the pad's two motors, the strong one being the low
// frequency; `trigger-rumble` is the triggers' own. A duration of nought
// stops whatever was playing, which is what `reset()` asks.
int32_t ts_window_gamepad_rumble(double index, double trigger, double strong, double weak,
                                 double left, double right, double duration) {
  int i = (int)index;
  if (i < 0 || i >= SLOTS || !slots[i].pad) return 0;
  const Uint32 ms = duration > 0 ? (Uint32)duration : 0;
  if (trigger != 0)
    return SDL_RumbleGamepadTriggers(slots[i].pad, magnitude(left), magnitude(right), ms) ? 1 : 0;
  return SDL_RumbleGamepad(slots[i].pad, magnitude(strong), magnitude(weak), ms) ? 1 : 0;
}
