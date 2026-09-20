#ifndef TS_BROWSER_WINDOW_H
#define TS_BROWSER_WINDOW_H

#include "host.h"

TS_WEB_IMPORT("window_open") int32_t tsi_web_window_open(double id, int32_t width, int32_t height,
    const char *title, int32_t length, int32_t options, int32_t *error);
TS_WEB_IMPORT("window_close") void tsi_web_window_close(int32_t window, int32_t *error);
TS_WEB_IMPORT("window_ref") void tsi_web_window_ref(int32_t window, int32_t refed, int32_t *error);
TS_WEB_IMPORT("window_read") int32_t tsi_web_window_read(int32_t window, double *numbers, int64_t *ids, int32_t *error);
TS_WEB_IMPORT("window_dimension") double tsi_web_window_dimension(int32_t window, int32_t which, int32_t *error);
TS_WEB_IMPORT("window_flags") double tsi_web_window_flags(int32_t window, int32_t *error);
TS_WEB_IMPORT("window_backend") int32_t tsi_web_window_backend(int32_t window, int32_t *error);
TS_WEB_IMPORT("window_capabilities") double tsi_web_window_capabilities(int32_t window, int32_t *error);
TS_WEB_IMPORT("window_cursor") void tsi_web_window_cursor(int32_t window, const char *cursor, int32_t length, int32_t *error);
TS_WEB_IMPORT("window_monitor") int32_t tsi_web_window_monitor(int32_t window, double *numbers, int32_t *error);
TS_WEB_IMPORT("window_title") int32_t tsi_web_window_title(int32_t window, int32_t *error);
TS_WEB_IMPORT("window_set_title") void tsi_web_window_set_title(int32_t window, const char *title, int32_t length, int32_t *error);
TS_WEB_IMPORT("window_action") void tsi_web_window_action(int32_t window, int32_t op, double a, double b, int32_t *error);
TS_WEB_IMPORT("window_mode") int32_t tsi_web_window_mode(int32_t window, int32_t op, int32_t enabled, int32_t *error);
TS_WEB_IMPORT("window_text_input") void tsi_web_window_text_input(int32_t window, int32_t enabled,
    double x, double y, double width, double height, double cursor, int32_t *error);
TS_WEB_IMPORT("window_clipboard") int32_t tsi_web_window_clipboard(int32_t window,
    const char *text, int32_t length, int32_t *error);

#endif
