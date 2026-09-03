#include <node_api.h>
// A Node-API addon covering what the boundary carries today: a number in and
// out, a string both ways, a boolean, a call that answers nothing, and a
// throw. Built by plain clang against node's headers, with nothing this
// project wrote inside it.
#include <string.h>
#include <stdio.h>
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
  return exports;
}
