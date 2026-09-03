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
  return exports;
}
