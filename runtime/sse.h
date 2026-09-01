// The `text/event-stream` framing, which both ends need and neither owns.
//
// The writer is `runtime/sse.c` with the `ServerSentEvents` object and the
// reader is used from `runtime/eventsource.c`, which is a separate unit for
// the reason `httpc.c` is separate from `http.c`: the client reaches `ts_fetch`
// and `ts_fetch` is where the record layer is linked, so a program that only
// serves an event stream would otherwise carry 1.2 MB of BoringSSL it never
// calls.
#ifndef TS_SSE_H
#define TS_SSE_H

#include "rt.h"

typedef struct TsSseParser TsSseParser;

// What a parsed stream hands back. `event` is one dispatched event, with the
// type the server named or nothing where it named none; `id` and `retry` are
// state the client keeps and the parser does not.
typedef struct TsSseSink {
  void (*event)(void *owner, const char *data, size_t dlen, const char *type,
                size_t tlen);
  void (*id)(void *owner, const char *p, size_t n);
  void (*retry)(void *owner, double ms);
} TsSseSink;

TsSseParser *tsi_sse_parser_new(void *owner, const TsSseSink *ops);
void tsi_sse_parse(TsSseParser *p, const char *b, size_t n);
void tsi_sse_parser_free(TsSseParser *p);

#endif
