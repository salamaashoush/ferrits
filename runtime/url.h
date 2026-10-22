// `URL` and `URLSearchParams`, over the parser node itself ships.
//
// What is here is the counting and the two objects; the parsing is `ada`, in
// `vendor/ada`, and the reason it is that one is in `vendor/NOTICE`. It is not
// the fastest of the three measured there. It is the one node uses, so what a
// URL answers here is what node answers by construction rather than by chasing
// the tail: IPv4 shorthand radix rules, the six percent-encoding sets, `file:`
// URLs and IDNA.
//
// The two objects point at each other and only one direction is counted. A
// `URLSearchParams` taken off a URL holds that URL, because mutating the
// params rewrites the URL's query and it may not do that through a dangling
// pointer. The URL holds the params back borrowed, cleared when the params
// goes, which is what makes `u.searchParams === u.searchParams` true without a
// cycle neither end could break.
#ifndef TS_URL_H
#define TS_URL_H

#include "rt.h"

typedef struct TsUrl TsUrl;
typedef struct TsParams TsParams;

void ts_url_dup(void *u);
void ts_url_drop(void *u);
extern const TsElemOps ts_elem_url;
void ts_params_dup(void *p);
void ts_params_drop(void *p);
extern const TsElemOps ts_elem_params;
// The query text read into pairs and the pairs read back, which is what a
// form body is once its encoding is known.
TsParams *ts_params_new(TsString *init);
// What the URL parser serialises `input` as, a reference the caller owns, or
// null where it does not parse. `*credentials` says whether it named a user
// or a password.
TsString *tsi_url_href_of(TsString *input, int *credentials);
TsArray *ts_params_keys(TsParams *p);
TsArray *ts_params_values(TsParams *p);

// What an HTTP client needs of a URL: the origin it opens a connection to and
// the target it writes on the request line.
//
// The slices point into the parsed URL and are good until it is released,
// which is what `keep` is for: the caller holds it for as long as it reads
// them. Copying them into the struct instead would be five allocations a
// request on the one path a client has no work to spare on.
typedef struct TsUrlParts {
  const char *scheme;
  size_t scheme_len;
  const char *host;
  size_t host_len;
  // The scheme's default where the URL wrote none, which is what the
  // serialisation drops: `http://a/` has no port and connects to eighty.
  int32_t port;
  const char *path;
  size_t path_len;
  // With its `?`, or empty. Two slices rather than one because ada stores
  // them apart and joining them here would be the allocation this avoids.
  const char *query;
  size_t query_len;
  // Whether the scheme is `https:`, which is the only thing above the socket
  // that has to know.
  int32_t secure;
} TsUrlParts;

// Answers 1 for a URL this can be a request to, 0 for one that does not
// parse, and -1 for a scheme that is neither `http:` nor `https:`. The three
// are distinct because node's `fetch` rejects the second and the third with
// different messages.
// `base` is what a relative input is resolved against, which is what a
// `Location` header needs, and NULL for one that has to be absolute.
int32_t tsi_url_parts(TsString *input, TsString *base, TsUrlParts *out,
                      TsUrl **keep);
// The URL as it parsed, which is what the next redirect is resolved against
// and is not the string the caller wrote: `http://a` and `http://a/` are one
// URL and only the second is a base.
TsString *tsi_url_parts_href(TsUrl *keep);
void tsi_url_parts_free(TsUrl *keep);

// `fileURLToPath` over a URL's text, throwing node's own error for one that
// is not a file's. `glob.c` reads a `cwd` that was written as a `URL` this way.
TsString *ts_file_url_to_path(TsString *input);

#endif
