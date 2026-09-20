#include <SDL3/SDL.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef void (*TestCallback)(void);

typedef struct {
  TestCallback callback;
  SDL_WindowID window;
} CallbackContext;

int32_t window_test_arm(TestCallback callback);
int32_t window_test_watch_resize(TestCallback callback);

static SDL_WindowID target_window(void) {
  const SDL_InitFlags required = SDL_INIT_VIDEO | SDL_INIT_EVENTS;
  if (!SDL_IsMainThread() || SDL_WasInit(required) != required) return 0;
  int count = 0;
  SDL_Window **windows = SDL_GetWindows(&count);
  if (!windows) return 0;
  SDL_WindowID id = 0;
  for (int i = 0; i < count; i++) {
    if (strcmp(SDL_GetWindowTitle(windows[i]), "salama reentrant") == 0)
      id = SDL_GetWindowID(windows[i]);
  }
  SDL_free(windows);
  return id;
}

static void SDLCALL invoke_callback(void *context) {
  CallbackContext *owned = context;
  owned->callback();
  free(owned);
}

static int SDLCALL enqueue_callback(void *context) {
  if (!SDL_RunOnMainThread(invoke_callback, context, false)) {
    free(context);
    return 0;
  }
  return 1;
}

int32_t window_test_arm(TestCallback callback) {
  SDL_WindowID window = target_window();
  if (!callback || !window) return 0;
  CallbackContext *context = malloc(sizeof(*context));
  if (!context) return 0;
  *context = (CallbackContext){callback, window};
  SDL_Thread *thread = SDL_CreateThread(enqueue_callback, "salama callback", context);
  if (!thread) {
    free(context);
    return 0;
  }
  int status = 0;
  SDL_WaitThread(thread, &status);
  return status;
}

static bool SDLCALL resize_watch(void *context, SDL_Event *event) {
  CallbackContext *owned = context;
  if (event->type == SDL_EVENT_WINDOW_RESIZED && event->window.windowID == owned->window) {
    SDL_RemoveEventWatch(resize_watch, context);
    invoke_callback(context);
  }
  return true;
}

int32_t window_test_watch_resize(TestCallback callback) {
  SDL_WindowID window = target_window();
  if (!callback || !window) return 0;
  CallbackContext *context = malloc(sizeof(*context));
  if (!context) return 0;
  *context = (CallbackContext){callback, window};
  if (!SDL_AddEventWatch(resize_watch, context)) {
    free(context);
    return 0;
  }
  return 1;
}
