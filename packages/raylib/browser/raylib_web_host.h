// Raylib browser host Wasm imports (supplied by `browser/raylib-host.js`).
#pragma once

#include <stdint.h>

#define RL_WEB_IMPORT(name) __attribute__((import_module("raylib"), import_name(name)))
#define TS_WEB_EXPORT(name) __attribute__((export_name(name), used))

RL_WEB_IMPORT("canvas_init") int32_t tsi_web_canvas_init(int32_t width, int32_t height, float scale);
RL_WEB_IMPORT("canvas_size") void tsi_web_canvas_size(int32_t *width, int32_t *height);
RL_WEB_IMPORT("canvas_resize") void tsi_web_canvas_resize(int32_t width, int32_t height, float scale);
RL_WEB_IMPORT("canvas_close") void tsi_web_canvas_close(void);
RL_WEB_IMPORT("screen_size") void tsi_web_screen_size(int32_t *width, int32_t *height);
RL_WEB_IMPORT("device_pixel_ratio") float tsi_web_device_pixel_ratio(void);
RL_WEB_IMPORT("set_title") void tsi_web_set_title(const char *title);
RL_WEB_IMPORT("fullscreen") void tsi_web_fullscreen(int32_t on);
RL_WEB_IMPORT("cursor_show") void tsi_web_cursor_show(int32_t shown);
RL_WEB_IMPORT("cursor_lock") void tsi_web_cursor_lock(int32_t locked);
RL_WEB_IMPORT("cursor_kind") void tsi_web_cursor_kind(int32_t kind);
RL_WEB_IMPORT("open_url") void tsi_web_open_url(const char *url);
RL_WEB_IMPORT("clipboard_set") void tsi_web_clipboard_set(const char *text);
RL_WEB_IMPORT("clipboard_get") int32_t tsi_web_clipboard_get(char *buf, int32_t cap);

#define TS_WEB_GAMEPAD_WORDS 27
RL_WEB_IMPORT("gamepads") int32_t tsi_web_gamepads(float *state, int32_t pads);
RL_WEB_IMPORT("gamepad_name") int32_t tsi_web_gamepad_name(int32_t pad, char *buf, int32_t cap);
RL_WEB_IMPORT("gamepad_vibrate") void tsi_web_gamepad_vibrate(int32_t pad, float left, float right, float ms);

RL_WEB_IMPORT("audio_open") int32_t tsi_web_audio_open(int32_t channels, int32_t rate, int32_t chunk);
RL_WEB_IMPORT("audio_start") void tsi_web_audio_start(void);
RL_WEB_IMPORT("audio_stop") void tsi_web_audio_stop(void);
RL_WEB_IMPORT("audio_close") void tsi_web_audio_close(void);
