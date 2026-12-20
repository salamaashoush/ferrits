// The smallest honest Node-API host: a handle is a pointer into a bump arena
// that a scope owns, and a value is a tag and a payload.
//
// Nothing here is a design proposal for ferrits. It exists to find out what the
// boundary costs and which functions a registration actually reaches, both of
// which the headers and the symbol tables do not say.
#include "shim.h"

#include <stdint.h>
#include <stdio.h>
#include <string.h>

// Every implemented function counts itself, so the report is what an addon
// reached rather than what it reached and this file happens not to have.
static int napi_index(const char *n) {
  for (int i = 0; i < napi_count; i++)
    if (!strcmp(napi_names[i], n)) return i;
  return 0;
}
int napi_trace;
#define HIT(n)                                            \
  do {                                                    \
    static int i_ = -1;                                   \
    if (i_ < 0) i_ = napi_index(#n);                      \
    napi_hits[i_]++;                                      \
    if (napi_trace) fprintf(stderr, "  %s\n", #n);        \
  } while (0)

typedef struct Val Val;
typedef struct CbInfo { size_t argc; napi_value *argv; napi_value self; void *data; } CbInfo;

// A property is a value or a pair of callbacks. The difference is the whole
// performance story on this boundary: reading a field off an addon's answer
// is a call, not a load, wherever the addon declared an accessor.
typedef struct Prop {
  const char *k; Val *v;
  napi_callback getter, setter; void *data;
  struct Prop *next;
} Prop;

struct Val {
  enum { V_UNDEF, V_NULL, V_BOOL, V_NUM, V_STR, V_OBJ, V_ARR, V_FN, V_EXT } tag;
  union {
    double num;
    int boolean;
    struct { char *p; size_t n; } str;
    struct { Val **el; size_t n, cap; } arr;
    struct { napi_callback cb; void *data; } fn;
    void *ext;
  };
  // Properties are not in the union: a function is an object too in
  // JavaScript, and a class value carries its statics on itself. Sharing the
  // storage overwrote the constructor with its own prototype method.
  Prop *props;
  // What `napi_wrap` attached, which is how a class instance carries the
  // native object its methods read back.
  void *wrapped;
};

// One arena for the whole run. A real one is per handle scope and released at
// its close; what that changes is the release, not the allocation, and the
// allocation is what a call pays.
enum { ARENA = 1 << 20 };
static Val arena[ARENA];
static size_t arena_n;
static Val *fresh(void) {
  if (arena_n >= ARENA) { fprintf(stderr, "arena full\n"); abort(); }
  Val *v = &arena[arena_n++];
  memset(v, 0, sizeof *v);
  return v;
}
static Val undef_v = { .tag = V_UNDEF }, null_v = { .tag = V_NULL };
static Val true_v = { .tag = V_BOOL, .boolean = 1 }, false_v = { .tag = V_BOOL };
static Val global_v = { .tag = V_OBJ };

size_t napi_arena_used(void) { return arena_n; }
// Closing a scope is moving the mark back, which is what makes a call's
// handles cost one store between them all. The registration's own handles sit
// below the mark a call is taken from, so they outlive every call.
void napi_arena_reset(size_t mark) { arena_n = mark; }

#define V(x) ((Val *)(x))
#define H(x) ((napi_value)(x))

napi_status napi_get_undefined(napi_env e, napi_value *r) {
  HIT(napi_get_undefined); (void)e; *r = H(&undef_v); return napi_ok; }
napi_status napi_get_null(napi_env e, napi_value *r) {
  HIT(napi_get_null); (void)e; *r = H(&null_v); return napi_ok; }
napi_status napi_get_global(napi_env e, napi_value *r) {
  HIT(napi_get_global); (void)e; *r = H(&global_v); return napi_ok; }
napi_status napi_get_boolean(napi_env e, bool b, napi_value *r) {
  HIT(napi_get_boolean);
  (void)e; *r = H(b ? &true_v : &false_v); return napi_ok;
}

napi_status napi_create_double(napi_env e, double d, napi_value *r) {
  HIT(napi_create_double);
  (void)e; Val *v = fresh(); v->tag = V_NUM; v->num = d; *r = H(v); return napi_ok;
}
napi_status napi_create_int32(napi_env e, int32_t d, napi_value *r) {
  HIT(napi_create_int32); return napi_create_double(e, d, r); }
napi_status napi_create_uint32(napi_env e, uint32_t d, napi_value *r) {
  HIT(napi_create_uint32); return napi_create_double(e, d, r); }
napi_status napi_create_int64(napi_env e, int64_t d, napi_value *r) {
  HIT(napi_create_int64); return napi_create_double(e, (double)d, r); }

napi_status napi_create_object(napi_env e, napi_value *r) {
  HIT(napi_create_object);
  (void)e; Val *v = fresh(); v->tag = V_OBJ; v->props = NULL; *r = H(v); return napi_ok;
}

napi_status napi_create_string_utf8(napi_env e, const char *s, size_t n, napi_value *r) {
  HIT(napi_create_string_utf8);
  (void)e;
  Val *v = fresh(); v->tag = V_STR;
  if (n == NAPI_AUTO_LENGTH) n = strlen(s);
  v->str.p = malloc(n + 1); memcpy(v->str.p, s, n); v->str.p[n] = 0; v->str.n = n;
  *r = H(v); return napi_ok;
}

napi_status napi_create_function(napi_env e, const char *name, size_t len,
                                 napi_callback cb, void *data, napi_value *r) {
  HIT(napi_create_function);
  (void)e; (void)name; (void)len;
  Val *v = fresh(); v->tag = V_FN; v->fn.cb = cb; v->fn.data = data;
  *r = H(v); return napi_ok;
}

napi_status napi_set_named_property(napi_env e, napi_value o, const char *k, napi_value val) {
  HIT(napi_set_named_property);
  (void)e;
  Prop *p = calloc(1, sizeof *p);
  p->k = strdup(k); p->v = V(val); p->next = V(o)->props; V(o)->props = p;
  return napi_ok;
}

napi_status napi_get_named_property(napi_env e, napi_value o, const char *k, napi_value *r) {
  HIT(napi_get_named_property);
  (void)e;
  for (Prop *p = V(o)->props; p; p = p->next)
    if (!strcmp(p->k, k)) {
      if (!p->getter) { *r = H(p->v); return napi_ok; }
      CbInfo ci = { 0, NULL, H(V(o)), p->data };
      *r = p->getter(e, (napi_callback_info)&ci);
      if (!*r) *r = H(&undef_v);
      return napi_ok;
    }
  *r = H(&undef_v); return napi_ok;
}

napi_status napi_get_value_double(napi_env e, napi_value x, double *r) {
  HIT(napi_get_value_double);
  (void)e;
  if (V(x)->tag != V_NUM) return napi_number_expected;
  *r = V(x)->num; return napi_ok;
}
napi_status napi_get_value_int32(napi_env e, napi_value x, int32_t *r) {
  HIT(napi_get_value_int32);
  double d; napi_status s = napi_get_value_double(e, x, &d); *r = (int32_t)d; return s;
}
napi_status napi_get_value_uint32(napi_env e, napi_value x, uint32_t *r) {
  HIT(napi_get_value_uint32);
  double d; napi_status s = napi_get_value_double(e, x, &d); *r = (uint32_t)d; return s;
}

napi_status napi_typeof(napi_env e, napi_value x, napi_valuetype *r) {
  HIT(napi_typeof);
  (void)e;
  // A callback that returns nothing returns a null handle, which napi-rs does
  // for every `()` method. Treating it as undefined is what node does and what
  // keeps a `void` method from being a fault here.
  if (!x) { *r = napi_undefined; return napi_ok; }
  switch (V(x)->tag) {
    case V_UNDEF: *r = napi_undefined; break;
    case V_NULL: *r = napi_null; break;
    case V_BOOL: *r = napi_boolean; break;
    case V_NUM: *r = napi_number; break;
    case V_STR: *r = napi_string; break;
    case V_FN: *r = napi_function; break;
    case V_EXT: *r = napi_external; break;
    default: *r = napi_object; break;
  }
  return napi_ok;
}

// The call boundary. A `napi_callback_info` is whatever the host wants it to
// be, and here it is the argument list itself: the callback reads it back
// through `napi_get_cb_info` and nothing is copied on the way in.

napi_status napi_get_cb_info(napi_env e, napi_callback_info info, size_t *argc,
                             napi_value *argv, napi_value *self, void **data) {
  HIT(napi_get_cb_info);
  (void)e;
  CbInfo *ci = (CbInfo *)info;
  if (argv) {
    size_t want = *argc, have = ci->argc;
    for (size_t i = 0; i < want; i++) argv[i] = i < have ? ci->argv[i] : H(&undef_v);
  }
  if (argc) *argc = ci->argc;
  if (self) *self = ci->self;
  if (data) *data = ci->data;
  return napi_ok;
}

// What a host call site compiles to, written by hand here.
napi_value napi_host_call(napi_value fn, size_t argc, napi_value *argv) {
  CbInfo ci = { argc, argv, H(&undef_v), V(fn)->fn.data };
  return V(fn)->fn.cb(NULL, (napi_callback_info)&ci);
}

void napi_report(const char *what) {
  int n = 0;
  fprintf(stderr, "== %s: stubs reached ==\n", what);
  for (int i = 0; i < napi_count; i++)
    if (napi_hits[i]) { fprintf(stderr, "  %-46s %d\n", napi_names[i], napi_hits[i]); n++; }
  fprintf(stderr, "== %d distinct ==\n", n);
}

// ---------------------------------------------------------------------------
// What a published addon's registration actually asks for, beyond the eighteen
// above. Measured rather than guessed: `napi_report` named these.

napi_status napi_define_properties(napi_env e, napi_value o, size_t n,
                                   const napi_property_descriptor *p) {
  HIT(napi_define_properties);
  for (size_t i = 0; i < n; i++) {
    // A computed key is a `napi_value` rather than a name; the spike stores
    // only the named half, which is what every registration here used.
    if (!p[i].utf8name) continue;
    napi_value v = p[i].value;
    if (p[i].method)
      napi_create_function(e, p[i].utf8name, NAPI_AUTO_LENGTH, p[i].method, p[i].data, &v);
    napi_set_named_property(e, o, p[i].utf8name, v);
    if (p[i].getter || p[i].setter) {
      Prop *q = V(o)->props;
      q->getter = p[i].getter; q->setter = p[i].setter; q->data = p[i].data;
    }
  }
  return napi_ok;
}

napi_status napi_define_class(napi_env e, const char *name, size_t len,
                              napi_callback ctor, void *data, size_t n,
                              const napi_property_descriptor *p, napi_value *r) {
  HIT(napi_define_class);
  (void)len;
  napi_value cls;
  napi_create_function(e, name, NAPI_AUTO_LENGTH, ctor, data, &cls);
  // The prototype's members hang off the class value here. A real host keeps
  // them apart; nothing in a registration reads them back.
  napi_define_properties(e, cls, n, p);
  *r = cls;
  return napi_ok;
}

// A reference is a slot holding a handle, which is what keeps a value alive
// across a scope. Counting is what a real one adds; the arena here outlives
// every scope, so the count is recorded and nothing acts on it.
typedef struct Ref { Val *v; uint32_t count; } Ref;
napi_status napi_create_reference(napi_env e, napi_value v, uint32_t init, napi_ref *r) {
  HIT(napi_create_reference); (void)e;
  Ref *ref = malloc(sizeof *ref); ref->v = V(v); ref->count = init;
  *r = (napi_ref)ref; return napi_ok;
}
napi_status napi_get_reference_value(napi_env e, napi_ref ref, napi_value *r) {
  HIT(napi_get_reference_value); (void)e;
  *r = H(((Ref *)ref)->v); return napi_ok;
}
napi_status napi_delete_reference(napi_env e, napi_ref ref) {
  HIT(napi_delete_reference); (void)e; free(ref); return napi_ok;
}
napi_status napi_reference_ref(napi_env e, napi_ref ref, uint32_t *r) {
  HIT(napi_reference_ref); (void)e;
  uint32_t c = ++((Ref *)ref)->count; if (r) *r = c; return napi_ok;
}
napi_status napi_reference_unref(napi_env e, napi_ref ref, uint32_t *r) {
  HIT(napi_reference_unref); (void)e;
  uint32_t c = --((Ref *)ref)->count; if (r) *r = c; return napi_ok;
}

napi_status node_api_symbol_for(napi_env e, const char *d, size_t n, napi_value *r) {
  HIT(node_api_symbol_for);
  return napi_create_string_utf8(e, d, n, r);
}

// The cleanup hooks a registration installs, run at exit in a real host.
enum { HOOKS = 64 };
static struct { void (*fn)(void *); void *arg; } hooks[HOOKS];
static int nhooks;
napi_status napi_add_env_cleanup_hook(node_api_basic_env e, void (*fn)(void *), void *arg) {
  HIT(napi_add_env_cleanup_hook); (void)e;
  if (nhooks < HOOKS) { hooks[nhooks].fn = fn; hooks[nhooks].arg = arg; nhooks++; }
  return napi_ok;
}
napi_status napi_remove_env_cleanup_hook(node_api_basic_env e, void (*fn)(void *), void *arg) {
  HIT(napi_remove_env_cleanup_hook); (void)e; (void)fn; (void)arg; return napi_ok;
}

// A threadsafe function is the one piece with no answer here: it is a queue
// on somebody else's event loop. What a registration wants is a handle, and
// it gets one; a call through it is where this stops.
napi_status napi_create_threadsafe_function(
    napi_env e, napi_value fn, napi_value res, napi_value name, size_t q,
    size_t threads, void *fdata, napi_finalize fin, void *ctx,
    napi_threadsafe_function_call_js call, napi_threadsafe_function *r) {
  HIT(napi_create_threadsafe_function);
  (void)e; (void)fn; (void)res; (void)name; (void)q; (void)threads;
  (void)fdata; (void)fin; (void)call;
  *r = (napi_threadsafe_function)ctx; return napi_ok;
}
napi_status napi_unref_threadsafe_function(node_api_basic_env e, napi_threadsafe_function f) {
  HIT(napi_unref_threadsafe_function); (void)e; (void)f; return napi_ok;
}
napi_status napi_ref_threadsafe_function(node_api_basic_env e, napi_threadsafe_function f) {
  HIT(napi_ref_threadsafe_function); (void)e; (void)f; return napi_ok;
}

napi_status napi_get_value_bool(napi_env e, napi_value x, bool *r) {
  HIT(napi_get_value_bool); (void)e;
  if (V(x)->tag != V_BOOL) return napi_boolean_expected;
  *r = V(x)->boolean != 0; return napi_ok;
}

napi_status napi_get_value_string_utf8(napi_env e, napi_value x, char *buf,
                                       size_t size, size_t *copied) {
  HIT(napi_get_value_string_utf8); (void)e;
  if (V(x)->tag != V_STR) return napi_string_expected;
  size_t n = V(x)->str.n;
  if (!buf) { if (copied) *copied = n; return napi_ok; }
  size_t c = n < size - 1 ? n : size - 1;
  memcpy(buf, V(x)->str.p, c); buf[c] = 0;
  if (copied) *copied = c;
  return napi_ok;
}

napi_status napi_is_exception_pending(napi_env e, bool *r) {
  HIT(napi_is_exception_pending); (void)e; *r = false; return napi_ok;
}

// The exports graph, printed: what the registration built, which is what a
// `.d.ts` claims and the only place the two can be checked against each other.
static void dump(Val *v, int depth, const char *key) {
  static const char *T[] = {"undefined","null","bool","number","string","object","array","function","external"};
  for (int i = 0; i < depth; i++) fputs("  ", stderr);
  if (!v) { fprintf(stderr, "%s: <accessor>\n", key); return; }
  fprintf(stderr, "%s: %s", key, T[v->tag]);
  if (v->tag == V_NUM) fprintf(stderr, " = %g", v->num);
  if (v->tag == V_STR) fprintf(stderr, " = %.40s", v->str.p);
  fputc('\n', stderr);
  if (depth < 2)
    for (Prop *p = v->props; p; p = p->next) dump(p->v, depth + 1, p->k);
}
void napi_dump_exports(napi_value e) { dump(V(e), 0, "exports"); }

// A class instance: the object, then the constructor run with it as `this`.
// napi-rs builds every class result this way, so nothing that returns a class
// works without it.
napi_status napi_new_instance(napi_env e, napi_value cons, size_t argc,
                              const napi_value *argv, napi_value *r) {
  HIT(napi_new_instance);
  napi_value self;
  napi_create_object(e, &self);
  // The prototype's members, which a real host reaches through a chain. Here
  // the instance gets its own copies, which is enough for a call and is where
  // a real implementation would put the chain instead.
  for (Prop *p = V(cons)->props; p; p = p->next) {
    Prop *q = malloc(sizeof *q); *q = *p; q->next = V(self)->props; V(self)->props = q;
  }
  CbInfo ci = { argc, (napi_value *)argv, self, V(cons)->fn.data };
  napi_value out = V(cons)->fn.cb(e, (napi_callback_info)&ci);
  // A constructor's answer is `this` unless it returned an object of its own,
  // which is JavaScript's own rule and what napi-rs relies on.
  napi_valuetype t; napi_typeof(e, out, &t);
  *r = (t == napi_object || t == napi_function) ? out : self;
  return napi_ok;
}

napi_status napi_wrap(napi_env e, napi_value o, void *native, napi_finalize fin,
                      void *hint, napi_ref *r) {
  HIT(napi_wrap); (void)e; (void)fin; (void)hint;
  V(o)->wrapped = native;
  if (r) napi_create_reference(e, o, 1, r);
  return napi_ok;
}

napi_status napi_unwrap(napi_env e, napi_value o, void **r) {
  HIT(napi_unwrap); (void)e;
  *r = V(o)->wrapped;
  return napi_ok;
}

napi_status napi_remove_wrap(napi_env e, napi_value o, void **r) {
  HIT(napi_remove_wrap); (void)e;
  *r = V(o)->wrapped; V(o)->wrapped = NULL; return napi_ok;
}

// The other registration protocol. `NAPI_MODULE(...)` emits a constructor that
// calls this before `main`, so the entry point is not a symbol the host looks
// up: it arrives on its own and the host has to have somewhere to put it.
// node-addon-api still emits it, which is what `bufferutil` and Tailwind's
// file watcher are.
static napi_module *pending_module;
void napi_module_register(napi_module *m) {
  HIT(napi_module_register);
  pending_module = m;
}
napi_value napi_registered_module(napi_env e, napi_value exports) {
  if (!pending_module) return NULL;
  return pending_module->nm_register_func(e, exports);
}

// A key that is a value rather than a name, which is what node-addon-api uses
// throughout: its `Object::Set` takes a `Napi::Value`. Only the string case is
// here, a symbol key having no place to go in this spike.
static const char *key_of(napi_value k) {
  return V(k)->tag == V_STR ? V(k)->str.p : "";
}
napi_status napi_set_property(napi_env e, napi_value o, napi_value k, napi_value v) {
  HIT(napi_set_property);
  return napi_set_named_property(e, o, key_of(k), v);
}
napi_status napi_get_property(napi_env e, napi_value o, napi_value k, napi_value *r) {
  HIT(napi_get_property);
  return napi_get_named_property(e, o, key_of(k), r);
}
napi_status napi_has_property(napi_env e, napi_value o, napi_value k, bool *r) {
  HIT(napi_has_property); (void)e;
  const char *n = key_of(k);
  *r = false;
  for (Prop *p = V(o)->props; p; p = p->next) if (!strcmp(p->k, n)) { *r = true; break; }
  return napi_ok;
}
napi_status napi_has_named_property(napi_env e, napi_value o, const char *k, bool *r) {
  HIT(napi_has_named_property); (void)e;
  *r = false;
  for (Prop *p = V(o)->props; p; p = p->next) if (!strcmp(p->k, k)) { *r = true; break; }
  return napi_ok;
}

// A finalizer is a destructor the host owes the addon. Recorded here and never
// run, which is exactly the question `just rc` would ask of a real one.
napi_status napi_add_finalizer(napi_env e, napi_value o, void *data, napi_finalize fin,
                               void *hint, napi_ref *r) {
  HIT(napi_add_finalizer); (void)e; (void)data; (void)fin; (void)hint;
  if (r) napi_create_reference(e, o, 0, r);
  return napi_ok;
}
