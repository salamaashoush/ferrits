// What a browser build asks of the page, and what the page calls back.
//
// A WebAssembly module reaches JavaScript only through its imports, so
// everything the runtime and raylib's platform need of a page is a function
// declared here under the module `ferrits`, and `ferrits.js` supplies each.
// The other direction is an export: the page delivers a key, a frame or a
// resize by calling one. Both are named at the boundary rather than by the C
// symbol, so the JavaScript reads `ferrits.canvas_init` and never a mangled
// name.

#pragma once

#include <stdint.h>

#define TS_WEB_IMPORT(name) __attribute__((import_module("ferrits"), import_name(name)))
// `used` is what keeps an export through the release link: LTO internalises
// a definition nothing in the module names before the backend reads
// `export_name`, and a page then finds no `ferrits_frame` to call. Naming
// them to the linker instead extracts the archive member that defines each,
// so a program with no window linked raylib's platform for the sake of a
// key event it can never get.
#define TS_WEB_EXPORT(name) __attribute__((export_name(name), used))

// The loop. `request_frame` asks for one animation frame, which the page
// answers by calling `ferrits_frame`; `exit` is `proc_exit` with the
// standard streams flushed first.
TS_WEB_IMPORT("request_frame") void tsi_web_request_frame(double id, int32_t owner, int32_t *error);
TS_WEB_IMPORT("cancel_frame") void tsi_web_cancel_frame(double id, int32_t *error);

// A nested pump with nothing left to run, waiting for something only the
// page can deliver: a response, a frame, an event, a timer `ms` away (or -1
// for none). Under JSPI the page suspends the module here and answers 1
// when it has delivered something; without it, or where the wait is not
// one it can take, it answers 0 at once and the pump exits 13 as node does
// for an unsettled wait.
TS_WEB_IMPORT("wait") int32_t tsi_web_wait(double ms);

// `fetch`, which is the page's own: the request crosses in pieces and the
// response comes back through the exports in `runtime/fetch_web.c`. `begin`
// names the id every later call carries, `pull` is the consumer's appetite
// turned into whether the page keeps reading, and `close` is this side
// letting the page's own state go.
TS_WEB_IMPORT("fetch_begin") void tsi_web_fetch_begin(int32_t id, const char *url, int32_t url_len,
                                                      const char *method, int32_t method_len,
                                                      int32_t follow);
TS_WEB_IMPORT("fetch_header") void tsi_web_fetch_header(int32_t id, const char *name, int32_t name_len,
                                                        const char *value, int32_t value_len);
TS_WEB_IMPORT("fetch_body") void tsi_web_fetch_body(int32_t id, const char *bytes, int32_t len);
TS_WEB_IMPORT("fetch_send") void tsi_web_fetch_send(int32_t id);
TS_WEB_IMPORT("fetch_pull") void tsi_web_fetch_pull(int32_t id, int32_t on);
TS_WEB_IMPORT("fetch_abort") void tsi_web_fetch_abort(int32_t id);
TS_WEB_IMPORT("fetch_close") void tsi_web_fetch_close(int32_t id);
// The document's URL, which a relative URL a page writes is resolved against:
// `new Request("data.json")` names a file beside the page. Answers its length.
TS_WEB_IMPORT("base_url") int32_t tsi_web_base_url(char *buf, int32_t cap);

// `WebSocket`, which is the page's own: `runtime/ws_web.c` is the two ends,
// and the messages come back through the exports there. `open` answers 0,
// or 1 where the page's constructor refused the URL; `close` answers 0, or
// 1 where the page refused the code.
TS_WEB_IMPORT("ws_open") int32_t tsi_web_ws_open(int32_t id, const char *url, int32_t url_len,
                                                 const char *protocols, int32_t protocols_len);
TS_WEB_IMPORT("ws_send") void tsi_web_ws_send(int32_t id, const char *bytes, int32_t len, int32_t binary);
TS_WEB_IMPORT("ws_close") int32_t tsi_web_ws_close(int32_t id, int32_t code, const char *reason,
                                                   int32_t reason_len);
TS_WEB_IMPORT("ws_buffered") double tsi_web_ws_buffered(int32_t id);
