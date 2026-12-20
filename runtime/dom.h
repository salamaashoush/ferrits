// What the DOM's two units share: the value the page holds by number, and
// the three things that cross beside one.
//
// `runtime/dom.c` is the model and the listeners; `runtime/dom_api.c` is the
// generated wrapper per member, which `runtime/browser/genidl.py` writes from
// the WebIDL beside it along with the imports in `runtime/browser/dom.h` and
// the page's side of them. Both units are a page's alone: every other target
// refuses `ferrits:dom` by name, there being no document anywhere else.
#ifndef TS_DOM_H
#define TS_DOM_H

#include "browser/dom.h"
#include "async.h"
#include "rt.h"

// A value the page holds, by its index in the page's table. Index 0 is the
// `null` a nullable member answers, which `tsi_js_wrap` hands back as the
// runtime's own sentinel and `tsi_js_idx` reads back as 0.
typedef struct TsJsValue {
  int32_t rc;
  int32_t kind;
  int32_t idx;
} TsJsValue;

TsJsValue *tsi_js_wrap(int32_t idx);
int32_t tsi_js_idx(const TsJsValue *v);
void ts_js_dup(void *p);
void ts_js_drop(void *p);
extern const TsElemOps ts_elem_js;

// The string the page has just written into the room, or the runtime's
// `null` where it answered -1, which is a nullable member's `null`. Read immediately
// after the import that filled it, since one room serves every call.
TsString *tsi_js_string(int32_t len);
void *tsi_js_error(int32_t len);
void tsi_js_check(int32_t error);
void tsi_js_check_callbacks(int32_t error, const int32_t *callbacks, int32_t count);

// A sequence the page answered, written into the room as a count and then
// each item: a string as its length and bytes, a handle as its index.
TsArray *tsi_js_str_array(int32_t len);
TsArray *tsi_js_value_array(int32_t len);

// A promise the page answered, by the number it holds the page's own under;
// the page settles it through `ferrits_dom_settle` with a value of this kind.
enum { TS_JSP_VOID = 0, TS_JSP_STR = 1, TS_JSP_OBJ = 2, TS_JSP_NUM = 3 };
TsPromise *tsi_js_promise(int32_t id, int32_t kind);

#endif
