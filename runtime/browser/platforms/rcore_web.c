// raylib's platform over a page: the canvas is the window, WebGL 2 is the
// driver, and the page's events are the input.
//
// `rcore.c` under `PLATFORM_WEB` includes `platforms/rcore_web.c` by that
// relative name. The vendored tree carries no such file, raylib's own being
// written against Emscripten, so the include falls through to this
// directory, which `crates/tsllvm/src/runtime/units.rs` puts on the path
// for the browser target and for nothing else.
//
// Nothing here waits. raylib's own web platform hands `emscripten_set_main_loop`
// a frame function and lets Emscripten unwind the stack; here the frame is a
// promise `ts_loop_frame_gap` in `runtime/async.c` makes and the page
// settles from `requestAnimationFrame`, so the loop in
// `lib/@tsllvm/gfx/loop.ts` is the same loop it is on a desktop. Input
// arrives between frames, each event an export the page calls, written into
// `CORE.Input` exactly where raylib's Emscripten platform writes it, and
// `PollInputEvents` rotates the state the way that platform's does.

#include "host.h"

#include <time.h>

typedef struct {
  int unused;
} PlatformData;

static PlatformData platform = {0};

bool WindowShouldClose(void) {
  if (CORE.Window.ready) return CORE.Window.shouldClose;
  return true;
}

void ToggleFullscreen(void) {
  bool on = !FLAG_IS_SET(CORE.Window.flags, FLAG_FULLSCREEN_MODE);
  tsi_web_fullscreen(on);
  if (on) FLAG_SET(CORE.Window.flags, FLAG_FULLSCREEN_MODE);
  else FLAG_CLEAR(CORE.Window.flags, FLAG_FULLSCREEN_MODE);
}

void ToggleBorderlessWindowed(void) { ToggleFullscreen(); }
void MaximizeWindow(void) {}
void MinimizeWindow(void) {}
void RestoreWindow(void) {}

void SetWindowState(unsigned int flags) {
  if (flags & FLAG_FULLSCREEN_MODE) tsi_web_fullscreen(1);
  if (flags & FLAG_WINDOW_HIDDEN) {}
  CORE.Window.flags |= flags;
}

void ClearWindowState(unsigned int flags) {
  if (flags & FLAG_FULLSCREEN_MODE) tsi_web_fullscreen(0);
  CORE.Window.flags &= ~flags;
}

void SetWindowIcon(Image image) { (void)image; }
void SetWindowIcons(Image *images, int count) { (void)images; (void)count; }
void SetWindowTitle(const char *title) {
  CORE.Window.title = title;
  tsi_web_set_title(title);
}
void SetWindowPosition(int x, int y) { (void)x; (void)y; }
void SetWindowMonitor(int monitor) { (void)monitor; }
void SetWindowMinSize(int width, int height) {
  CORE.Window.screenMin.width = width;
  CORE.Window.screenMin.height = height;
}
void SetWindowMaxSize(int width, int height) {
  CORE.Window.screenMax.width = width;
  CORE.Window.screenMax.height = height;
}

void SetWindowSize(int width, int height) {
  tsi_web_canvas_resize(width, height);
  CORE.Window.screen.width = width;
  CORE.Window.screen.height = height;
  CORE.Window.render.width = width;
  CORE.Window.render.height = height;
  CORE.Window.currentFbo.width = width;
  CORE.Window.currentFbo.height = height;
  SetupViewport(width, height);
}

void SetWindowOpacity(float opacity) { (void)opacity; }
void SetWindowFocused(void) {}
void *GetWindowHandle(void) { return NULL; }

int GetMonitorCount(void) { return 1; }
int GetCurrentMonitor(void) { return 0; }
Vector2 GetMonitorPosition(int monitor) { (void)monitor; return (Vector2){0, 0}; }
int GetMonitorWidth(int monitor) {
  (void)monitor;
  int32_t w = 0, h = 0;
  tsi_web_screen_size(&w, &h);
  return w;
}
int GetMonitorHeight(int monitor) {
  (void)monitor;
  int32_t w = 0, h = 0;
  tsi_web_screen_size(&w, &h);
  return h;
}
int GetMonitorPhysicalWidth(int monitor) { (void)monitor; return 0; }
int GetMonitorPhysicalHeight(int monitor) { (void)monitor; return 0; }
// A page cannot ask the display its rate; what it has is the animation
// frame, which arrives at that rate whatever this answers, and the frame
// loop paces by the frame rather than by this number under a browser.
int GetMonitorRefreshRate(int monitor) { (void)monitor; return 60; }
const char *GetMonitorName(int monitor) { (void)monitor; return "canvas"; }
Vector2 GetWindowPosition(void) { return (Vector2){0, 0}; }
Vector2 GetWindowScaleDPI(void) {
  float s = tsi_web_device_pixel_ratio();
  return (Vector2){s, s};
}

void SetClipboardText(const char *text) { tsi_web_clipboard_set(text); }
const char *GetClipboardText(void) {
  static char text[4096];
  int32_t n = tsi_web_clipboard_get(text, (int32_t)sizeof text);
  if (n < 0) n = 0;
  text[n] = 0;
  return text;
}
Image GetClipboardImage(void) {
  Image image = {0};
  TRACELOG(LOG_WARNING, "GetClipboardImage() not implemented on target platform");
  return image;
}

void ShowCursor(void) {
  tsi_web_cursor_show(1);
  CORE.Input.Mouse.cursorHidden = false;
}
void HideCursor(void) {
  tsi_web_cursor_show(0);
  CORE.Input.Mouse.cursorHidden = true;
}
void EnableCursor(void) {
  tsi_web_cursor_lock(0);
  CORE.Input.Mouse.cursorHidden = false;
}
void DisableCursor(void) {
  tsi_web_cursor_lock(1);
  CORE.Input.Mouse.cursorHidden = true;
}

// The page presents when the animation frame returns; there is no buffer
// to swap and nothing to wait for.
void SwapScreenBuffer(void) {}

double GetTime(void) {
  struct timespec ts = {0};
  clock_gettime(CLOCK_MONOTONIC, &ts);
  unsigned long long nanoSeconds =
      (unsigned long long)ts.tv_sec * 1000000000LLU + (unsigned long long)ts.tv_nsec;
  return (double)(nanoSeconds - CORE.Time.base) * 1e-9;
}

void OpenURL(const char *url) {
  if (strchr(url, '\'') != NULL) {
    TRACELOG(LOG_WARNING, "SYSTEM: Provided URL could be potentially malicious, avoid [\'] character");
    return;
  }
  tsi_web_open_url(url);
}

int SetGamepadMappings(const char *mappings) { (void)mappings; return 0; }
void SetGamepadVibration(int gamepad, float leftMotor, float rightMotor, float duration) {
  (void)gamepad; (void)leftMotor; (void)rightMotor; (void)duration;
}

void SetMousePosition(int x, int y) {
  CORE.Input.Mouse.currentPosition = (Vector2){(float)x, (float)y};
  CORE.Input.Mouse.previousPosition = CORE.Input.Mouse.currentPosition;
}
void SetMouseCursor(int cursor) {
  CORE.Input.Mouse.cursor = cursor;
  tsi_web_cursor_kind(cursor);
}
const char *GetKeyName(int key) { (void)key; return ""; }

void PollInputEvents(void) {
#if SUPPORT_GESTURES_SYSTEM
  UpdateGestures();
#endif
  CORE.Input.Keyboard.keyPressedQueueCount = 0;
  CORE.Input.Keyboard.charPressedQueueCount = 0;
  CORE.Input.Gamepad.lastButtonPressed = 0;
  for (int i = 0; i < MAX_KEYBOARD_KEYS; i++) {
    CORE.Input.Keyboard.previousKeyState[i] = CORE.Input.Keyboard.currentKeyState[i];
    CORE.Input.Keyboard.keyRepeatInFrame[i] = 0;
  }
  for (int i = 0; i < MAX_MOUSE_BUTTONS; i++) {
    CORE.Input.Mouse.previousButtonState[i] = CORE.Input.Mouse.currentButtonState[i];
  }
  CORE.Input.Mouse.previousWheelMove = CORE.Input.Mouse.currentWheelMove;
  CORE.Input.Mouse.currentWheelMove = (Vector2){0.0f, 0.0f};
  CORE.Input.Mouse.previousPosition = CORE.Input.Mouse.currentPosition;
  for (int i = 0; i < MAX_TOUCH_POINTS; i++) {
    CORE.Input.Touch.previousTouchState[i] = CORE.Input.Touch.currentTouchState[i];
  }
}

// ------------------------------------------------------------ the page's
// half: what it calls with an event. Each writes what raylib's Emscripten
// platform writes for the same event.

TS_WEB_EXPORT("tsllvm_key") void tsi_web_key(int32_t key, int32_t down, int32_t repeat) {
  if (key <= 0 || key >= MAX_KEYBOARD_KEYS) return;
  if (down) {
    if (!repeat && CORE.Input.Keyboard.currentKeyState[key] == 0 &&
        CORE.Input.Keyboard.keyPressedQueueCount < MAX_KEY_PRESSED_QUEUE) {
      CORE.Input.Keyboard.keyPressedQueue[CORE.Input.Keyboard.keyPressedQueueCount] = key;
      CORE.Input.Keyboard.keyPressedQueueCount++;
    }
    CORE.Input.Keyboard.currentKeyState[key] = 1;
    if (repeat) CORE.Input.Keyboard.keyRepeatInFrame[key] = 1;
    if (key == CORE.Input.Keyboard.exitKey && !repeat) CORE.Window.shouldClose = true;
  } else {
    CORE.Input.Keyboard.currentKeyState[key] = 0;
  }
}

TS_WEB_EXPORT("tsllvm_char") void tsi_web_char(int32_t codepoint) {
  if (codepoint > 0 && CORE.Input.Keyboard.charPressedQueueCount < MAX_CHAR_PRESSED_QUEUE) {
    CORE.Input.Keyboard.charPressedQueue[CORE.Input.Keyboard.charPressedQueueCount] = codepoint;
    CORE.Input.Keyboard.charPressedQueueCount++;
  }
}

TS_WEB_EXPORT("tsllvm_mouse_button") void tsi_web_mouse_button(int32_t button, int32_t down) {
  int b = button == 0 ? MOUSE_BUTTON_LEFT : button == 1 ? MOUSE_BUTTON_MIDDLE
        : button == 2 ? MOUSE_BUTTON_RIGHT : -1;
  if (b < 0) return;
  CORE.Input.Mouse.currentButtonState[b] = (char)(down ? 1 : 0);
#if SUPPORT_GESTURES_SYSTEM
  GestureEvent gestureEvent = {0};
  gestureEvent.touchAction = down ? TOUCH_ACTION_DOWN : TOUCH_ACTION_UP;
  gestureEvent.pointCount = 1;
  gestureEvent.pointId[0] = 0;
  gestureEvent.position[0] = CORE.Input.Mouse.currentPosition;
  gestureEvent.position[0].x /= (float)GetScreenWidth();
  gestureEvent.position[0].y /= (float)GetScreenHeight();
  ProcessGestureEvent(gestureEvent);
#endif
}

TS_WEB_EXPORT("tsllvm_mouse_move") void tsi_web_mouse_move(float x, float y, float dx, float dy) {
  if (CORE.Input.Mouse.cursorLocked) {
    CORE.Input.Mouse.previousPosition.x = CORE.Input.Mouse.lockedPosition.x - dx;
    CORE.Input.Mouse.previousPosition.y = CORE.Input.Mouse.lockedPosition.y - dy;
    CORE.Input.Mouse.currentPosition = CORE.Input.Mouse.lockedPosition;
  } else {
    CORE.Input.Mouse.currentPosition.x = x;
    CORE.Input.Mouse.currentPosition.y = y;
  }
  CORE.Input.Touch.position[0] = CORE.Input.Mouse.currentPosition;
#if SUPPORT_GESTURES_SYSTEM
  GestureEvent gestureEvent = {0};
  gestureEvent.touchAction = TOUCH_ACTION_MOVE;
  gestureEvent.pointCount = 1;
  gestureEvent.pointId[0] = 0;
  gestureEvent.position[0] = CORE.Input.Touch.position[0];
  gestureEvent.position[0].x /= (float)GetScreenWidth();
  gestureEvent.position[0].y /= (float)GetScreenHeight();
  ProcessGestureEvent(gestureEvent);
#endif
}

TS_WEB_EXPORT("tsllvm_wheel") void tsi_web_wheel(float dx, float dy) {
  CORE.Input.Mouse.currentWheelMove.x = dx;
  CORE.Input.Mouse.currentWheelMove.y = dy;
}

TS_WEB_EXPORT("tsllvm_pointer_lock") void tsi_web_pointer_lock(int32_t locked) {
  CORE.Input.Mouse.cursorLocked = locked != 0;
  if (locked) {
    CORE.Input.Mouse.lockedPosition = CORE.Input.Mouse.currentPosition;
    CORE.Input.Mouse.previousPosition = CORE.Input.Mouse.lockedPosition;
  }
}

// One touch point of a batch; `count` closes the batch, and a point past
// the count is lifted.
TS_WEB_EXPORT("tsllvm_touch_point") void tsi_web_touch_point(int32_t i, int32_t id, float x, float y, int32_t down) {
  if (i < 0 || i >= MAX_TOUCH_POINTS) return;
  CORE.Input.Touch.pointId[i] = id;
  CORE.Input.Touch.position[i] = (Vector2){x, y};
  CORE.Input.Touch.currentTouchState[i] = (char)(down ? 1 : 0);
}

TS_WEB_EXPORT("tsllvm_touch_count") void tsi_web_touch_count(int32_t count, int32_t action) {
  if (count > MAX_TOUCH_POINTS) count = MAX_TOUCH_POINTS;
  CORE.Input.Touch.pointCount = count;
  for (int i = count; i < MAX_TOUCH_POINTS; i++) CORE.Input.Touch.currentTouchState[i] = 0;
#if SUPPORT_GESTURES_SYSTEM
  GestureEvent gestureEvent = {0};
  gestureEvent.touchAction = action;
  gestureEvent.pointCount = count;
  for (int i = 0; i < count; i++) {
    gestureEvent.pointId[i] = CORE.Input.Touch.pointId[i];
    gestureEvent.position[i] = CORE.Input.Touch.position[i];
    gestureEvent.position[i].x /= (float)GetScreenWidth();
    gestureEvent.position[i].y /= (float)GetScreenHeight();
  }
  ProcessGestureEvent(gestureEvent);
#else
  (void)action;
#endif
}

TS_WEB_EXPORT("tsllvm_resize") void tsi_web_resize(int32_t width, int32_t height) {
  if (!CORE.Window.ready) return;
  CORE.Window.screen.width = width;
  CORE.Window.screen.height = height;
  CORE.Window.render.width = width;
  CORE.Window.render.height = height;
  CORE.Window.currentFbo.width = width;
  CORE.Window.currentFbo.height = height;
  CORE.Window.resizedLastFrame = true;
  SetupViewport(width, height);
}

TS_WEB_EXPORT("tsllvm_focus") void tsi_web_focus(int32_t focused) {
  if (focused) FLAG_CLEAR(CORE.Window.flags, FLAG_WINDOW_UNFOCUSED);
  else FLAG_SET(CORE.Window.flags, FLAG_WINDOW_UNFOCUSED);
}

TS_WEB_EXPORT("tsllvm_fullscreen_change") void tsi_web_fullscreen_change(int32_t on) {
  if (on) FLAG_SET(CORE.Window.flags, FLAG_FULLSCREEN_MODE);
  else FLAG_CLEAR(CORE.Window.flags, FLAG_FULLSCREEN_MODE);
}

int InitPlatform(void) {
  if (!tsi_web_canvas_init(CORE.Window.screen.width, CORE.Window.screen.height)) {
    TRACELOG(LOG_FATAL, "PLATFORM: the page has no canvas or no WebGL 2 context");
    return -1;
  }
  if (CORE.Window.title != NULL) tsi_web_set_title(CORE.Window.title);
  int32_t dw = 0, dh = 0;
  tsi_web_screen_size(&dw, &dh);
  CORE.Window.display.width = dw;
  CORE.Window.display.height = dh;
  CORE.Window.ready = true;
  CORE.Window.render.width = CORE.Window.screen.width;
  CORE.Window.render.height = CORE.Window.screen.height;
  CORE.Window.currentFbo.width = CORE.Window.render.width;
  CORE.Window.currentFbo.height = CORE.Window.render.height;
  TRACELOG(LOG_INFO, "DISPLAY: Device initialized successfully");
  TRACELOG(LOG_INFO, "    > Display size: %i x %i", CORE.Window.display.width, CORE.Window.display.height);
  TRACELOG(LOG_INFO, "    > Screen size:  %i x %i", CORE.Window.screen.width, CORE.Window.screen.height);
  TRACELOG(LOG_INFO, "    > Render size:  %i x %i", CORE.Window.render.width, CORE.Window.render.height);
  TRACELOG(LOG_INFO, "    > Viewport offsets: %i, %i", CORE.Window.renderOffset.x, CORE.Window.renderOffset.y);
  rlLoadExtensions(NULL);
  InitTimer();
  CORE.Storage.basePath = GetWorkingDirectory();
  TRACELOG(LOG_INFO, "PLATFORM: WEB (tsllvm): Initialized successfully");
  (void)platform;
  return 0;
}

void ClosePlatform(void) {}
