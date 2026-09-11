// What a browser build asks of the page, and what the page calls back.
//
// A WebAssembly module reaches JavaScript only through its imports, so
// everything the runtime and raylib's platform need of a page is a function
// declared here under the module `tsllvm`, and `tsllvm.js` supplies each.
// The other direction is an export: the page delivers a key, a frame or a
// resize by calling one. Both are named at the boundary rather than by the C
// symbol, so the JavaScript reads `tsllvm.canvas_init` and never a mangled
// name.

#pragma once

#include <stdint.h>

#define TS_WEB_IMPORT(name) __attribute__((import_module("tsllvm"), import_name(name)))
#define TS_WEB_EXPORT(name) __attribute__((export_name(name)))

// The loop. `request_frame` asks for one animation frame, which the page
// answers by calling `tsllvm_frame`; `exit` is `proc_exit` with the
// standard streams flushed first.
TS_WEB_IMPORT("request_frame") void tsi_web_request_frame(void);

// The window, which is a canvas. `canvas_init` makes the WebGL 2 context
// and answers 0 where the page has none.
TS_WEB_IMPORT("canvas_init") int32_t tsi_web_canvas_init(int32_t width, int32_t height);
TS_WEB_IMPORT("canvas_size") void tsi_web_canvas_size(int32_t *width, int32_t *height);
TS_WEB_IMPORT("canvas_resize") void tsi_web_canvas_resize(int32_t width, int32_t height);
TS_WEB_IMPORT("screen_size") void tsi_web_screen_size(int32_t *width, int32_t *height);
TS_WEB_IMPORT("device_pixel_ratio") float tsi_web_device_pixel_ratio(void);
TS_WEB_IMPORT("set_title") void tsi_web_set_title(const char *title);
TS_WEB_IMPORT("fullscreen") void tsi_web_fullscreen(int32_t on);
TS_WEB_IMPORT("cursor_show") void tsi_web_cursor_show(int32_t shown);
TS_WEB_IMPORT("cursor_lock") void tsi_web_cursor_lock(int32_t locked);
TS_WEB_IMPORT("cursor_kind") void tsi_web_cursor_kind(int32_t kind);
TS_WEB_IMPORT("open_url") void tsi_web_open_url(const char *url);
TS_WEB_IMPORT("clipboard_set") void tsi_web_clipboard_set(const char *text);
TS_WEB_IMPORT("clipboard_get") int32_t tsi_web_clipboard_get(char *buf, int32_t cap);
