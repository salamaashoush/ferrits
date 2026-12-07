/* tsllvm/window.h — Shared SDL3 window-platform host SDK for native packages.
 *
 * Opted into via `capabilities = ["window"]` in a package's `tsllvm.toml`.
 * Allows native graphics/UI packages (raylib, bgfx, sokol, ImGui, custom
 * OpenGL/Vulkan/Metal renderers) to share SDL3 initialization, event routing,
 * and window lifetime leases with `tsllvm:window`, `tsllvm:canvas`, and
 * `tsllvm:webgpu`.
 */
#ifndef TSLLVM_WINDOW_H
#define TSLLVM_WINDOW_H

#include "../tsllvm.h"
#include <SDL3/SDL.h>

TSLLVM_EXTERN_C_BEGIN

typedef struct tsllvm_window_s tsllvm_window;

bool           tsllvm_window_init(void);
bool           tsllvm_window_gamepads(void);
tsllvm_window *tsllvm_window_open(const char *title, int width, int height, SDL_WindowFlags flags);
tsllvm_window *tsllvm_window_acquire_id(double id);
SDL_Window    *tsllvm_window_sdl(tsllvm_window *window);
bool           tsllvm_window_acquire(tsllvm_window *window);
void           tsllvm_window_release(tsllvm_window *window);
bool           tsllvm_window_claim_renderer(tsllvm_window *window, const void *owner);
void           tsllvm_window_unclaim_renderer(tsllvm_window *window, const void *owner);
void           tsllvm_window_close(tsllvm_window *window);
bool           tsllvm_window_is_open(const tsllvm_window *window);
uint64_t       tsllvm_window_pixels(const tsllvm_window *window);
double         tsllvm_window_frame_interval(double id);
bool           tsllvm_window_set_cursor(tsllvm_window *window, SDL_SystemCursor kind, bool visible);
bool           tsllvm_window_pump(void);
bool           tsllvm_window_wait(void);
bool           tsllvm_window_poll(tsllvm_window *window, SDL_Event *event);

TSLLVM_EXTERN_C_END

#endif /* TSLLVM_WINDOW_H */
