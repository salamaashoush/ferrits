#include <node_api.h>
#include <stdlib.h>
// A Node-API addon covering what the boundary carries today: a number in and
// out, a string both ways, a boolean, a call that answers nothing, and a
// throw, plus the promises the asynchronous half settles. Built by plain
// clang against node's headers, with nothing this project wrote inside it.
#include <string.h>
#include <stdio.h>
#include <stdbool.h>
static napi_value add(napi_env env, napi_callback_info info) {
  size_t argc = 2; napi_value argv[2];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  double a = 0, b = 0;
  napi_get_value_double(env, argv[0], &a);
  napi_get_value_double(env, argv[1], &b);
  napi_value out; napi_create_double(env, a + b, &out);
  return out;
}
static napi_value shout(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  char buf[256]; size_t n = 0;
  napi_get_value_string_utf8(env, argv[0], buf, sizeof buf, &n);
  for (size_t i = 0; i < n; i++) if (buf[i] >= 'a' && buf[i] <= 'z') buf[i] -= 32;
  napi_value out; napi_create_string_utf8(env, buf, n, &out);
  return out;
}
static napi_value isEven(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  double a = 0; napi_get_value_double(env, argv[0], &a);
  napi_value out; napi_get_boolean(env, ((long)a % 2) == 0, &out);
  return out;
}
static napi_value note(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  char buf[256]; size_t n = 0;
  napi_get_value_string_utf8(env, argv[0], buf, sizeof buf, &n);
  printf("note: %s\n", buf);
  return NULL;
}
static napi_value boom(napi_env env, napi_callback_info info) {
  (void)info;
  napi_throw_error(env, NULL, "the addon said no");
  return NULL;
}
// An object in and an object out, which is what every real addon's options bag
// and result is. The compiler converts a layout field by field at the
// boundary, in the layout's own order, so nothing here has to agree with it
// about anything but the names.
static napi_value describe(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  napi_value w, h, label;
  napi_get_named_property(env, argv[0], "width", &w);
  napi_get_named_property(env, argv[0], "height", &h);
  napi_get_named_property(env, argv[0], "label", &label);
  double a = 0, b = 0; char buf[128]; size_t n = 0;
  napi_get_value_double(env, w, &a);
  napi_get_value_double(env, h, &b);
  napi_get_value_string_utf8(env, label, buf, sizeof buf, &n);
  napi_value out, area, summary, square;
  napi_create_object(env, &out);
  napi_create_double(env, a * b, &area);
  napi_set_named_property(env, out, "area", area);
  char msg[192];
  snprintf(msg, sizeof msg, "%s is %gx%g", buf, a, b);
  napi_create_string_utf8(env, msg, NAPI_AUTO_LENGTH, &summary);
  napi_set_named_property(env, out, "summary", summary);
  napi_get_boolean(env, a == b, &square);
  napi_set_named_property(env, out, "square", square);
  return out;
}

// An array both ways, whose elements go through the same conversion any other
// value does: the compiler emits the loop and the element's own conversion
// inside it.
static napi_value words(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  char buf[256]; size_t n = 0;
  napi_get_value_string_utf8(env, argv[0], buf, sizeof buf, &n);
  napi_value out; napi_create_array(env, &out);
  uint32_t k = 0; char *save = NULL;
  for (char *w = strtok_r(buf, " ", &save); w; w = strtok_r(NULL, " ", &save)) {
    napi_value s; napi_create_string_utf8(env, w, NAPI_AUTO_LENGTH, &s);
    napi_set_element(env, out, k++, s);
  }
  return out;
}

static napi_value total(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  uint32_t len = 0; napi_get_array_length(env, argv[0], &len);
  double sum = 0;
  for (uint32_t i = 0; i < len; i++) {
    napi_value e; napi_get_element(env, argv[0], i, &e);
    double d = 0; napi_get_value_double(env, e, &d);
    sum += d;
  }
  napi_value out; napi_create_double(env, sum, &out);
  return out;
}

// A class: a constructor, two accessors and two methods, which is the shape
// napi-rs generates for every `#[napi]` type. What a program holds is the
// object on the addon's side, and each member is that addon's own callback.
typedef struct { double w, h; } Rect;

static void rect_free(napi_env env, void *d, void *hint) {
  (void)env;
  (void)hint;
  free(d);
}

static Rect *rect_of(napi_env env, napi_callback_info info, size_t *argc,
                     napi_value *argv) {
  napi_value self;
  napi_get_cb_info(env, info, argc, argv, &self, NULL);
  Rect *r = NULL;
  napi_unwrap(env, self, (void **)&r);
  return r;
}

static napi_value rect_ctor(napi_env env, napi_callback_info info) {
  size_t argc = 2;
  napi_value argv[2], self;
  napi_get_cb_info(env, info, &argc, argv, &self, NULL);
  Rect *r = malloc(sizeof *r);
  napi_get_value_double(env, argv[0], &r->w);
  napi_get_value_double(env, argv[1], &r->h);
  napi_wrap(env, self, r, rect_free, NULL, NULL);
  return self;
}

static napi_value rect_area(napi_env env, napi_callback_info info) {
  Rect *r = rect_of(env, info, NULL, NULL);
  napi_value out;
  napi_create_double(env, r->w * r->h, &out);
  return out;
}

static napi_value rect_label(napi_env env, napi_callback_info info) {
  Rect *r = rect_of(env, info, NULL, NULL);
  char buf[64];
  snprintf(buf, sizeof buf, "%gx%g", r->w, r->h);
  napi_value out;
  napi_create_string_utf8(env, buf, NAPI_AUTO_LENGTH, &out);
  return out;
}

static napi_value rect_scaled(napi_env env, napi_callback_info info) {
  size_t argc = 1;
  napi_value argv[1];
  Rect *r = rect_of(env, info, &argc, argv);
  double k = 1;
  napi_get_value_double(env, argv[0], &k);
  napi_value out;
  napi_create_double(env, r->w * r->h * k, &out);
  return out;
}

// An accessor answering an array, which is the shape `oxc-parser`'s
// `ParseResult.errors` has: what a member read builds goes through the MIR
// rather than through a wrapper, and it is the one path there.
static napi_value rect_edges(napi_env env, napi_callback_info info) {
  Rect *r = rect_of(env, info, NULL, NULL);
  napi_value out;
  napi_create_array(env, &out);
  for (uint32_t i = 0; i < 2; i++) {
    char buf[32];
    snprintf(buf, sizeof buf, "%g", i == 0 ? r->w : r->h);
    napi_value s;
    napi_create_string_utf8(env, buf, NAPI_AUTO_LENGTH, &s);
    napi_set_element(env, out, i, s);
  }
  return out;
}

static napi_value rect_named(napi_env env, napi_callback_info info) {
  size_t argc = 1;
  napi_value argv[1];
  Rect *r = rect_of(env, info, &argc, argv);
  char pre[32] = "";
  size_t n = 0;
  napi_get_value_string_utf8(env, argv[0], pre, sizeof pre, &n);
  char buf[96];
  snprintf(buf, sizeof buf, "%s:%gx%g", pre, r->w, r->h);
  napi_value out;
  napi_create_string_utf8(env, buf, NAPI_AUTO_LENGTH, &out);
  return out;
}

// A promise the addon settles before it answers, which is what an addon
// wrapping a synchronous result in one does and what every napi-rs `async fn`
// with nothing to wait for compiles to.
static napi_value soon(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  double a = 0;
  napi_get_value_double(env, argv[0], &a);
  napi_deferred d; napi_value p;
  napi_create_promise(env, &d, &p);
  napi_value v; napi_create_double(env, a * 2, &v);
  napi_resolve_deferred(env, d, v);
  return p;
}

// The same for a string, and for an object, so the conversion behind a settle
// is the recursive one rather than a special case for numbers.
static napi_value greet(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  char buf[128]; size_t n = 0;
  napi_get_value_string_utf8(env, argv[0], buf, sizeof buf, &n);
  char msg[192];
  snprintf(msg, sizeof msg, "hello, %s", buf);
  napi_deferred d; napi_value p;
  napi_create_promise(env, &d, &p);
  napi_value v; napi_create_string_utf8(env, msg, NAPI_AUTO_LENGTH, &v);
  napi_resolve_deferred(env, d, v);
  return p;
}

static napi_value sized(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  double a = 0;
  napi_get_value_double(env, argv[0], &a);
  napi_value out, area, summary, square;
  napi_create_object(env, &out);
  napi_create_double(env, a * a, &area);
  napi_set_named_property(env, out, "area", area);
  char msg[64];
  snprintf(msg, sizeof msg, "square of %g", a);
  napi_create_string_utf8(env, msg, NAPI_AUTO_LENGTH, &summary);
  napi_set_named_property(env, out, "summary", summary);
  napi_get_boolean(env, true, &square);
  napi_set_named_property(env, out, "square", square);
  napi_deferred d; napi_value p;
  napi_create_promise(env, &d, &p);
  napi_resolve_deferred(env, d, out);
  return p;
}

// A rejection, which has to reach the program's own `catch` the way a throw
// across this boundary already does.
static napi_value nope(napi_env env, napi_callback_info info) {
  (void)info;
  napi_deferred d; napi_value p;
  napi_create_promise(env, &d, &p);
  napi_value msg, err;
  napi_create_string_utf8(env, "the addon would not", NAPI_AUTO_LENGTH, &msg);
  napi_create_error(env, NULL, msg, &err);
  napi_reject_deferred(env, d, err);
  return p;
}

// A union both ways, which is what `@napi-rs/lzma` and `swc.parse` take. The
// value carries its own tag on this side, so the conversion in switches on
// that and the one back switches on what `typeof` answers.
static napi_value sizeOf(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  napi_valuetype kind;
  napi_typeof(env, argv[0], &kind);
  double n = 0;
  if (kind == napi_string) {
    char buf[256]; size_t len = 0;
    napi_get_value_string_utf8(env, argv[0], buf, sizeof buf, &len);
    n = (double)len;
  } else {
    void *data = NULL; size_t len = 0;
    napi_get_buffer_info(env, argv[0], &data, &len);
    n = (double)len;
  }
  napi_value out;
  napi_create_double(env, n, &out);
  return out;
}

static napi_value either(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  bool b = false;
  napi_get_value_bool(env, argv[0], &b);
  napi_value out;
  if (b) napi_create_string_utf8(env, "yes", NAPI_AUTO_LENGTH, &out);
  else napi_create_double(env, 7, &out);
  return out;
}

// A `Date` and a `bigint`, each of which has a type on this side already: a
// date crosses as the milliseconds inside it and a bigint by its words.
static napi_value nextDay(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  double ms = 0;
  napi_get_date_value(env, argv[0], &ms);
  napi_value out;
  napi_create_date(env, ms + 86400000.0, &out);
  return out;
}

static napi_value bump(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  int64_t v = 0; bool lossless = false;
  napi_get_value_bigint_int64(env, argv[0], &v, &lossless);
  uint64_t word = (uint64_t)(v + 1);
  napi_value out;
  napi_create_bigint_words(env, 0, 1, &word, &out);
  return out;
}

// The count-only half of the words protocol, which is what an addon asks
// before it allocates.
static napi_value digits(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  size_t words = 0;
  napi_get_value_bigint_words(env, argv[0], NULL, &words, NULL);
  napi_value out;
  napi_create_double(env, (double)words, &out);
  return out;
}

// A record both ways, which is what `rspack` answers for its assets.
static napi_value sizes(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  napi_value keys, out;
  napi_get_property_names(env, argv[0], &keys);
  uint32_t n = 0;
  napi_get_array_length(env, keys, &n);
  napi_create_object(env, &out);
  for (uint32_t i = 0; i < n; i++) {
    napi_value k, v;
    napi_get_element(env, keys, i, &k);
    napi_get_property(env, argv[0], k, &v);
    char buf[128]; size_t len = 0;
    napi_get_value_string_utf8(env, v, buf, sizeof buf, &len);
    napi_value num;
    napi_create_double(env, (double)len, &num);
    napi_set_property(env, out, k, num);
  }
  return out;
}

// A pointer the addon owns with a finalizer, which is `ExternalObject<T>` in
// the declarations napi-rs generates.
static void slot_free(napi_env env, void *d, void *hint) {
  (void)env;
  (void)hint;
  free(d);
}

static napi_value holdOn(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  double *cell = malloc(sizeof *cell);
  *cell = 0;
  napi_get_value_double(env, argv[0], cell);
  napi_value out;
  napi_create_external(env, cell, slot_free, NULL, &out);
  return out;
}

static napi_value readBack(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  double *cell = NULL;
  napi_get_value_external(env, argv[0], (void **)&cell);
  napi_value out;
  napi_create_double(env, cell ? *cell * 10 : -1, &out);
  return out;
}

// A function of the program's, called back. Every plugin host does this, and
// what it is here is a `napi_value` whose callback the compiler wrote and
// whose `data` is the closure.
static napi_value twice(napi_env env, napi_callback_info info) {
  size_t argc = 2; napi_value argv[2];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  double n = 0;
  napi_get_value_double(env, argv[0], &n);
  napi_value arg, undef, out = NULL;
  napi_create_double(env, n, &arg);
  napi_get_undefined(env, &undef);
  napi_call_function(env, undef, argv[1], 1, &arg, &out);
  double got = 0;
  napi_get_value_double(env, out, &got);
  napi_value r;
  napi_create_double(env, got * 2, &r);
  return r;
}

// The same with strings both ways, so what the callback takes and answers goes
// through the counted conversions rather than the plain ones.
static napi_value tag(napi_env env, napi_callback_info info) {
  size_t argc = 2; napi_value argv[2];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  napi_value undef, out = NULL;
  napi_get_undefined(env, &undef);
  napi_call_function(env, undef, argv[1], 1, &argv[0], &out);
  char buf[192]; size_t n = 0;
  napi_get_value_string_utf8(env, out, buf, sizeof buf, &n);
  char msg[224];
  snprintf(msg, sizeof msg, "<%s>", buf);
  napi_value r;
  napi_create_string_utf8(env, msg, NAPI_AUTO_LENGTH, &r);
  return r;
}

// The other shape a promise comes back on: work handed to a pool thread and a
// completion on the loop's, which is what every napi-rs `async fn` with
// something to wait for compiles to.
typedef struct Slow {
  napi_async_work work;
  napi_deferred deferred;
  double in, out;
} Slow;

static void slow_run(napi_env env, void *data) {
  (void)env;
  Slow *s = data;
  // Where an addon does the blocking part. No napi value is reachable here,
  // which is Node-API's own rule for this callback.
  double acc = 0;
  for (int i = 0; i < 1000; i++) acc += s->in;
  s->out = acc;
}

static void slow_done(napi_env env, napi_status status, void *data) {
  (void)status;
  Slow *s = data;
  napi_value v;
  napi_create_double(env, s->out, &v);
  napi_resolve_deferred(env, s->deferred, v);
  napi_delete_async_work(env, s->work);
  free(s);
}

static napi_value slowly(napi_env env, napi_callback_info info) {
  size_t argc = 1; napi_value argv[1];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  Slow *s = malloc(sizeof *s);
  s->in = 0;
  s->out = 0;
  napi_get_value_double(env, argv[0], &s->in);
  napi_value p, name;
  napi_create_promise(env, &s->deferred, &p);
  napi_create_string_utf8(env, "slowly", NAPI_AUTO_LENGTH, &name);
  napi_create_async_work(env, NULL, name, slow_run, slow_done, s, &s->work);
  napi_queue_async_work(env, s->work);
  return p;
}

NAPI_MODULE_INIT() {
  napi_value f;
  napi_create_function(env, "add", NAPI_AUTO_LENGTH, add, NULL, &f);
  napi_set_named_property(env, exports, "add", f);
  napi_create_function(env, "shout", NAPI_AUTO_LENGTH, shout, NULL, &f);
  napi_set_named_property(env, exports, "shout", f);
  napi_create_function(env, "isEven", NAPI_AUTO_LENGTH, isEven, NULL, &f);
  napi_set_named_property(env, exports, "isEven", f);
  napi_create_function(env, "note", NAPI_AUTO_LENGTH, note, NULL, &f);
  napi_set_named_property(env, exports, "note", f);
  napi_create_function(env, "boom", NAPI_AUTO_LENGTH, boom, NULL, &f);
  napi_set_named_property(env, exports, "boom", f);
  napi_create_function(env, "describe", NAPI_AUTO_LENGTH, describe, NULL, &f);
  napi_set_named_property(env, exports, "describe", f);
  napi_create_function(env, "words", NAPI_AUTO_LENGTH, words, NULL, &f);
  napi_set_named_property(env, exports, "words", f);
  napi_create_function(env, "total", NAPI_AUTO_LENGTH, total, NULL, &f);
  napi_set_named_property(env, exports, "total", f);
  napi_create_function(env, "soon", NAPI_AUTO_LENGTH, soon, NULL, &f);
  napi_set_named_property(env, exports, "soon", f);
  napi_create_function(env, "greet", NAPI_AUTO_LENGTH, greet, NULL, &f);
  napi_set_named_property(env, exports, "greet", f);
  napi_create_function(env, "sized", NAPI_AUTO_LENGTH, sized, NULL, &f);
  napi_set_named_property(env, exports, "sized", f);
  napi_create_function(env, "nope", NAPI_AUTO_LENGTH, nope, NULL, &f);
  napi_set_named_property(env, exports, "nope", f);
  napi_create_function(env, "slowly", NAPI_AUTO_LENGTH, slowly, NULL, &f);
  napi_set_named_property(env, exports, "slowly", f);
  napi_create_function(env, "twice", NAPI_AUTO_LENGTH, twice, NULL, &f);
  napi_set_named_property(env, exports, "twice", f);
  napi_create_function(env, "tag", NAPI_AUTO_LENGTH, tag, NULL, &f);
  napi_set_named_property(env, exports, "tag", f);
  napi_create_function(env, "sizeOf", NAPI_AUTO_LENGTH, sizeOf, NULL, &f);
  napi_set_named_property(env, exports, "sizeOf", f);
  napi_create_function(env, "either", NAPI_AUTO_LENGTH, either, NULL, &f);
  napi_set_named_property(env, exports, "either", f);
  napi_create_function(env, "nextDay", NAPI_AUTO_LENGTH, nextDay, NULL, &f);
  napi_set_named_property(env, exports, "nextDay", f);
  napi_create_function(env, "bump", NAPI_AUTO_LENGTH, bump, NULL, &f);
  napi_set_named_property(env, exports, "bump", f);
  napi_create_function(env, "digits", NAPI_AUTO_LENGTH, digits, NULL, &f);
  napi_set_named_property(env, exports, "digits", f);
  napi_create_function(env, "sizes", NAPI_AUTO_LENGTH, sizes, NULL, &f);
  napi_set_named_property(env, exports, "sizes", f);
  napi_create_function(env, "holdOn", NAPI_AUTO_LENGTH, holdOn, NULL, &f);
  napi_set_named_property(env, exports, "holdOn", f);
  napi_create_function(env, "readBack", NAPI_AUTO_LENGTH, readBack, NULL, &f);
  napi_set_named_property(env, exports, "readBack", f);

  napi_property_descriptor members[] = {
    { "area", NULL, NULL, rect_area, NULL, NULL, napi_default, NULL },
    { "label", NULL, NULL, rect_label, NULL, NULL, napi_default, NULL },
    { "edges", NULL, NULL, rect_edges, NULL, NULL, napi_default, NULL },
    { "scaled", NULL, rect_scaled, NULL, NULL, NULL, napi_default, NULL },
    { "nameOf", NULL, rect_named, NULL, NULL, NULL, napi_default, NULL },
  };
  napi_value cls;
  napi_define_class(env, "Rect", NAPI_AUTO_LENGTH, rect_ctor, NULL, 5, members, &cls);
  napi_set_named_property(env, exports, "Rect", cls);
  return exports;
}
