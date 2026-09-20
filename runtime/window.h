#ifndef TS_WINDOW_H
#define TS_WINDOW_H

#include <SDL3/SDL.h>

typedef struct TsiWindow TsiWindow;

bool tsi_window_init(void);
bool tsi_window_gamepads(void);
TsiWindow *tsi_window_open(const char *title, int width, int height, SDL_WindowFlags flags);
SDL_Window *tsi_window_sdl(TsiWindow *window);
bool tsi_window_acquire(TsiWindow *window);
void tsi_window_release(TsiWindow *window);
bool tsi_window_claim_renderer(TsiWindow *window, const void *owner);
void tsi_window_unclaim_renderer(TsiWindow *window, const void *owner);
void tsi_window_close(TsiWindow *window);
bool tsi_window_is_open(const TsiWindow *window);
// How many pixel-size changes this window has delivered.
uint64_t tsi_window_pixels(const TsiWindow *window);
bool tsi_window_set_cursor(TsiWindow *window, SDL_SystemCursor kind, bool visible);
bool tsi_window_pump(void);
bool tsi_window_wait(void);
// Event payloads remain valid until the next poll on this window or its close.
bool tsi_window_poll(TsiWindow *window, SDL_Event *event);

#endif
