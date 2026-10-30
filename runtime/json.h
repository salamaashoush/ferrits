// `JSON.stringify`, as a writer the compiler drives.
//
// Nothing here walks a value. The compiler knows the layout of what it was
// handed, so it emits the calls in order and this only appends bytes: no
// property enumeration, no document built first, and no per-value dispatch.
// That is what the type information buys, and it is the whole reason this is
// a writer rather than a `ts_json_stringify(value)`.
//
// The writer is not a counted object. It lives for the length of one
// `stringify` and the compiler pairs `begin` with `end`, which is the only
// call that can free it.
#ifndef TS_JSON_H
#define TS_JSON_H

#include "rt.h"

// `space` is the standard's: a number is clamped to ten spaces and a string is
// cut to its first ten characters. Either may be absent, which is no
// indentation and no spaces after a colon.
void *ts_json_begin(double space, TsString *text);

// A value, each of which writes whatever separator and indentation it owes
// before itself. That is what makes the compiler's job a flat sequence of
// calls rather than a state machine of its own.
void ts_json_str(void *w, TsString *s);
void ts_json_num(void *w, double v);
void ts_json_bool(void *w, int32_t v);
void ts_json_null(void *w);
// A `Date`, which node writes as the ISO string `Date.prototype.toJSON`
// answers and as `null` for an instant that is not one.
void ts_json_date(void *w, void *d);

// A name, and the value that follows it takes no separator of its own.
void ts_json_key(void *w, TsString *k);
void ts_json_key_str(void *w, TsString *k);
// The compact form's strategy: the name arrives with its comma and its colon
// already attached, so nothing here decides a separator. `json.c` carries why
// the call site can know that and the writer cannot.
void ts_json_lit_num(void *w, TsString *pre, double v);
void ts_json_lit_bool(void *w, TsString *pre, int32_t v);
void ts_json_lit_str(void *w, TsString *pre, TsString *v);
void ts_json_lit_key(void *w, TsString *pre);
// The same for a name the compiler already has as bytes, which is every field
// of a layout and every index of a typed array.
void ts_json_index(void *w, double i);

// A name and its value in one call, which is what a layout's field is: two
// calls meant two separators computed and two reservations for one property.
void ts_json_field_num(void *w, TsString *k, double v);
void ts_json_field_bool(void *w, TsString *k, int32_t v);
void ts_json_field_str(void *w, TsString *k, TsString *v);

// A whole array of scalars in one call, which is what the element type buys:
// the open, every element and the close, with one reservation for the lot.
void ts_json_arr_f64(void *w, TsArray *a);
void ts_json_arr_i64(void *w, TsArray *a);
void ts_json_arr_str(void *w, TsArray *a);

void ts_json_obj_open(void *w);
void ts_json_obj_close(void *w);
void ts_json_arr_open(void *w);
void ts_json_arr_close(void *w);

TsString *ts_json_end(void *w);
// `JSON.rawJSON`, which checks its text and hands it back, and the write that
// puts one out as it stands.
TsString *ts_json_raw_new(TsString *s);
void ts_json_raw(void *w, TsString *s);

// `JSON.parse`, which is the half no layout can be known for: what comes back
// is an `unknown`, the six shapes `ty::unknown_members` names under the tags
// `ts_set_unknown_layout` handed over. A document that does not parse is a
// `SyntaxError` carrying node's own wording.
void *ts_json_parse(TsString *text);

// `JSON.stringify` of one. The compiler walks every other type where the call
// is, the layout being known there; an `unknown` is made of itself, so the
// walk has to be a loop at run time and this is it.
// `described` is the program's writer for a described box, which answers a
// `boolean` and is typed as one: on wasm a call through any other type traps.
void ts_json_unknown(void *w, void *v, bool (*described)(void *w, void *v));
int32_t ts_json_unwritten(void *v, bool (*described)(void *w, void *v));

// `JSON.parse` that answers rather than raises, for `res.json()`, which
// rejects where the global throws. NULL where the document does not parse,
// with `err` carrying the message node's `SyntaxError` would have had.
void *tsi_json_try(TsString *text, char *err, size_t err_cap);

#endif
