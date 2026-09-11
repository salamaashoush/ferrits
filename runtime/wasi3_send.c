// `wasi:http/client.send`, hosted through the runtime's own `fetch`.
//
// A unit of its own for the reason `httpc.c` is apart from `http.c`:
// `fetch` is where the record layer is linked, and a component that only
// answers requests would otherwise carry 1.2 MB of BoringSSL it never
// calls. This is the one place the WASI host names `fetch`; the request
// and the response are `wasi3_http.c`'s, which is handed the call.
#include "wasi_host.h"
#include "http.h"

#include <stddef.h>

static TsMessage *fetch_now(TsString *url, TsString *method, TsHeaders *headers, TsArray *body) {
  TsMessage *req = ts_request_new(url, method, headers, NULL, body, 0);
  TsPromise *p = ts_fetch_request(req, 1, NULL);
  ts_msg_drop(req);
  return tsi_wasi3_http_settle(p);
}

int32_t ts_wasi3_http_client_send(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t req, int32_t ret) {
  return tsi_wasi3_http_send(m, realloc_fn, req, ret, fetch_now);
}
