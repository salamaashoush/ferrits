/* ferrits/window.h — Shared SDL3 window-platform host SDK for native packages.
 *
 * Opted into via `capabilities = ["window"]` in a package's `ferrits.toml`.
 * Allows native graphics/UI packages (raylib, bgfx, sokol, ImGui, custom
 * OpenGL/Vulkan/Metal renderers) to share SDL3 initialization, event routing,
 * and window lifetime leases with `ferrits:window`, `ferrits:canvas`, and
 * `ferrits:webgpu`.
 */
#ifndef FERRITS_WINDOW_H
#define FERRITS_WINDOW_H

#include "../ferrits.h"
#include <SDL3/SDL.h>

FERRITS_EXTERN_C_BEGIN

typedef struct ferrits_window_s ferrits_window;

bool           ferrits_window_init(void);
bool           ferrits_window_gamepads(void);
ferrits_window *ferrits_window_open(const char *title, int width, int height, SDL_WindowFlags flags);
ferrits_window *ferrits_window_acquire_id(double id);
SDL_Window    *ferrits_window_sdl(ferrits_window *window);
bool           ferrits_window_acquire(ferrits_window *window);
void           ferrits_window_release(ferrits_window *window);
bool           ferrits_window_claim_renderer(ferrits_window *window, const void *owner);
void           ferrits_window_unclaim_renderer(ferrits_window *window, const void *owner);
void           ferrits_window_close(ferrits_window *window);
bool           ferrits_window_is_open(const ferrits_window *window);
uint64_t       ferrits_window_pixels(const ferrits_window *window);
double         ferrits_window_frame_interval(double id);
bool           ferrits_window_set_cursor(ferrits_window *window, SDL_SystemCursor kind, bool visible);
bool           ferrits_window_pump(void);
bool           ferrits_window_wait(void);
bool           ferrits_window_poll(ferrits_window *window, SDL_Event *event);

FERRITS_EXTERN_C_END

#endif /* FERRITS_WINDOW_H */
