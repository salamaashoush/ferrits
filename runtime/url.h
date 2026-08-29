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

#endif
