// Node-API, on this side of the boundary.
//
// A published addon is linked into the program rather than opened at run time,
// so `napi_register_module_v1` is a symbol the linker resolved and the whole
// of what happens here at startup is calling it. What that costs is the
// registration; what a call costs is the conversions the compiler emitted
// around it, which is `crates/ferrits/src/build/lower/napi.rs`.
//
// Two things are deliberately not shared with the rest of this runtime.
//
// An object here is a property list rather than a `Dict`. An addon builds its
// exports with string keys at run time and reads them back the same way, while
// a program reads a field the compiler placed at an offset; one structure
// serving both would make every field access a lookup. What crosses is
// converted where the crossing is written and a `TsNapiObj` never reaches a
// program.
//
// A handle is a cell in an arena a scope owns rather than a counted object.
// There is no collector here to hold a value against, which is the whole of
// what a handle scope exists for in an engine, so a scope is a mark and
// closing one is a walk from that mark releasing what the run took.
#include "napi.h"

#include "rt.h"
#include "except.h"
#include "text.h"
#include "bigint.h"
#include "collections.h"
#include "date.h"

#include <dlfcn.h>
#include <stdlib.h>
#include <stdio.h>
#include <string.h>

// ------------------------------------------------------------- the arena

// Blocks rather than one array, because a handle is a pointer into this and a
// `realloc` that moved would invalidate every one an addon is still holding.
enum { TSI_NAPI_BLOCK = 1024 };

typedef struct Block {
  TsNapiVal cells[TSI_NAPI_BLOCK];
} Block;

// The first block outright and a vector of the rest, rather than a chain.
//
// Every handle access is a `cell(i)` and the chain was walked from the head, so
// an addon answering a large array walked further for every element it had
// already written. The vector fixes that; the first block being a static is
// what keeps the ordinary case cheaper than the chain was, because a scope
// under a thousand handles deep is then a constant address and no load at all.
static Block block0;
static Block **block_index;
static int64_t block_count, block_cap;
static int64_t top;

static TsNapiVal *cell(int64_t i) {
  if (i < TSI_NAPI_BLOCK) return &block0.cells[i];
  int64_t b = i / TSI_NAPI_BLOCK;
  return b < block_count ? &block_index[b]->cells[i % TSI_NAPI_BLOCK] : NULL;
}

static void obj_drop(TsNapiObj *o);

static void grow_blocks(void) {
  if (block_count == 0) {
    // Block zero is the static, and the vector names it so the walk above a
    // thousand handles needs no special case of its own.
    block_cap = 8;
    block_index = ts_alloc(block_cap * (int64_t)sizeof(Block *));
    block_index[0] = &block0;
    block_count = 1;
    return;
  }
  if (block_count == block_cap) {
    int64_t want = block_cap * 2;
    Block **grown = ts_alloc(want * (int64_t)sizeof(Block *));
    memcpy(grown, block_index, (size_t)block_count * sizeof(Block *));
    ts_free(block_index, block_cap * (int64_t)sizeof(Block *));
    block_index = grown;
    block_cap = want;
  }
  block_index[block_count++] = ts_alloc((int64_t)sizeof(Block));
}

static TsNapiVal *fresh(void) {
  while (top / TSI_NAPI_BLOCK >= block_count) grow_blocks();
  TsNapiVal *v = cell(top++);
  memset(v, 0, sizeof *v);
  return v;
}

// The three a handle can name without allocating. Not in the arena, so a scope
// close never reaches them and `napi_get_undefined` costs one load.
static TsNapiVal undefined_v = { .tag = TS_NV_UNDEFINED };
static TsNapiVal null_v = { .tag = TS_NV_NULL };
static TsNapiVal true_v = { .tag = TS_NV_BOOL, .num = 1 };
static TsNapiVal false_v = { .tag = TS_NV_BOOL, .num = 0 };

// Which tags hold a counted `TsNapiObj`. A function is one of them, being an
// object in JavaScript and carrying the properties `napi_define_class` puts on
// a class value.
static int is_obj(int32_t tag) {
  // An external is one of these too. `napi_create_external` is a pointer the
  // addon owns with a finalizer, and what carries both is the object header
  // `napi_wrap` already writes into: what tells the two apart is the tag, so
  // `typeof` answers `napi_external` and everything else treats it as what it
  // is, an object with nothing on it.
  return tag == TS_NV_OBJECT || tag == TS_NV_ARRAY || tag == TS_NV_FUNCTION
         || tag == TS_NV_EXTERNAL;
}

static void val_release(TsNapiVal *v) {
  if (!v->owns) return;
  if (v->tag == TS_NV_STRING) ts_str_drop(v->p);
  if (is_obj(v->tag)) obj_drop(v->p);
  if (v->tag == TS_NV_BYTES) ts_array_drop(v->p);
  if (v->tag == TS_NV_BIGINT) ts_bigint_drop(v->p);
  v->owns = 0;
}

int64_t ts_napi_scope_open(void) { return top; }

void ts_napi_scope_close(int64_t mark) {
  for (int64_t i = top; i > mark; i--) val_release(cell(i - 1));
  top = mark;
}

// ------------------------------------------------------------- objects

static TsNapiObj *obj_new(void) {
  TsNapiObj *o = ts_alloc((int64_t)sizeof(TsNapiObj));
  o->rc = 1;
  o->kind = TS_OBJ_NAPI;
  o->tag = TS_NV_OBJECT;
  o->props = NULL;
  o->cb = NULL;
  o->cb_data = NULL;
  o->elems = NULL;
  o->len = 0;
  o->cap = 0;
  o->extra = NULL;
  return o;
}

// The rare half, made where it is not there yet. An ordinary object never
// reaches this and is fifty-six bytes smaller for it, which is what a
// conversion allocates one of per crossing.
TsNapiExtra *tsi_napi_extra(TsNapiObj *o) {
  if (!o->extra) {
    o->extra = ts_alloc((int64_t)sizeof(TsNapiExtra));
    memset(o->extra, 0, sizeof(TsNapiExtra));
  }
  return o->extra;
}

static void obj_dup(TsNapiObj *o) {
  if (o && o->rc != TS_RC_PERSISTENT) o->rc++;
}

static void obj_drop(TsNapiObj *o) {
  if (!o || o->rc == TS_RC_PERSISTENT) return;
  if (--o->rc > 0) return;
  // The finalizer the addon is owed, run before what it was attached to goes.
  // A `napi_wrap` without one leaks by the addon's own choice, which is what
  // node does too.
  if (o->extra) {
    TsNapiExtra *x = o->extra;
    // The weak reference goes blank before the finalizer runs, because the
    // finalizer is where node tells an addon to delete it and it may read it
    // on the way. node answers a collected weak reference with nothing; this
    // answers `undefined`, which is the nearest thing a handle can be.
    if (x->weak) {
      x->weak->v.tag = TS_NV_UNDEFINED;
      x->weak->v.p = NULL;
      x->weak->v.owns = 0;
      x->weak = NULL;
    }
    if (x->cb_drop) x->cb_drop(o->cb_data);
    if (x->wrap_finalize) x->wrap_finalize(NULL, x->wrapped, x->wrap_hint);
    // The promise behind `napi_create_promise`, through the pointer that unit
    // wrote rather than by naming it: see `TsNapiExtra`.
    if (x->async_drop) x->async_drop(x->async);
    ts_free(x, (int64_t)sizeof *x);
    o->extra = NULL;
  }
  TsNapiProp *p = o->props;
  while (p) {
    TsNapiProp *next = p->next;
    if (p->value.owns) val_release(&p->value);
    ts_free(p->key, (int64_t)strlen(p->key) + 1);
    ts_free(p, (int64_t)sizeof *p);
    p = next;
  }
  for (int64_t i = 0; i < o->len; i++) val_release(&o->elems[i]);
  if (o->elems) ts_free(o->elems, o->cap * (int64_t)sizeof(TsNapiVal));
  ts_free(o, (int64_t)sizeof *o);
}

// The first byte before the call, which is what makes the walk cheap without
// making the small case dearer.
//
// A hash per property was tried and is a pessimisation: the keys are short
// property names, so hashing one costs more than the `strcmp` it saves, and
// `describe` reading three fields off a three-property object went from 292 ns
// to 303. This is free for a hit and one load for a miss.
static TsNapiProp *prop_of(TsNapiObj *o, const char *key) {
  for (TsNapiProp *p = o->props; p; p = p->next)
    if (!strcmp(p->key, key)) return p;
  return NULL;
}

// A property's value is the object's, not the scope's: the handle handed back
// borrows it, which is what `owns` is for. Storing takes the reference the
// caller's handle was holding a copy of, so both are live and the release
// happens twice on two counts.
static TsNapiProp *prop_set(TsNapiObj *o, const char *key) {
  TsNapiProp *p = prop_of(o, key);
  if (p) return p;
  size_t n = strlen(key) + 1;
  p = ts_alloc((int64_t)sizeof *p);
  memset(p, 0, sizeof *p);
  p->key = ts_alloc((int64_t)n);
  memcpy(p->key, key, n);
  p->next = o->props;
  o->props = p;
  return p;
}

static void val_retain_into(TsNapiVal *dst, const TsNapiVal *src) {
  *dst = *src;
  dst->owns = 1;
  if (src->tag == TS_NV_STRING) ts_str_dup(src->p);
  else if (is_obj(src->tag)) obj_dup(src->p);
  else if (src->tag == TS_NV_BYTES) ts_array_dup(src->p);
  else if (src->tag == TS_NV_BIGINT) ts_bigint_dup(src->p);
  else dst->owns = 0;
}

// A handle onto a value somebody else owns. The scope releases nothing for it,
// which is what keeps a property read from taking a reference it never gives
// back.
static napi_value borrow(const TsNapiVal *src) {
  TsNapiVal *v = fresh();
  *v = *src;
  v->owns = 0;
  return H(v);
}

// ------------------------------------------------- the pending exception

// Node-API's protocol is a status and a pending exception checked after each
// call, and this compiler's is `_Unwind_RaiseException`. The two meet in the
// wrapper: everything here records, and `ts_napi_call` is where a recorded
// throw becomes one of ours.
static TsNapiVal pending;
static int has_pending;

static void set_pending(const TsNapiVal *v) {
  if (has_pending) return;
  val_retain_into(&pending, v);
  has_pending = 1;
}

// How long a property name this boundary copies onto the stack. Node-API's own
// limit is the addon's, and nothing in the corpus names one longer.
enum { TSI_NAPI_KEY = 256 };

// A `TsString`'s bytes as a C string.
//
// `ts_str_flatten` answers a pointer and a length and promises no terminator:
// a slice of a larger string ends where the slice does and the byte after it
// belongs to something else. Reading one with `%s` walked off the end into
// freed memory, which `--rc-check` printed as its poison and a release build
// would have printed as whatever was next.
static const char *c_str(void *str, char *buf, size_t room) {
  TsString *s = str;
  size_t n = (size_t)s->len;
  if (n >= room) n = room - 1;
  memcpy(buf, ts_str_flatten(s), n);
  buf[n] = 0;
  return buf;
}

// The message an addon's error carries, for the throw or the rejection that
// replaces it. An `Error` the addon built is an object with a `message`;
// anything else is reported as what it was.
void tsi_napi_message(const TsNapiVal *v, char *out, size_t room) {
  if (v->tag == TS_NV_OBJECT) {
    TsNapiProp *p = prop_of(v->p, "message");
    if (p && p->value.tag == TS_NV_STRING) {
      c_str(p->value.p, out, room);
      return;
    }
  }
  if (v->tag == TS_NV_STRING) {
    c_str(v->p, out, room);
    return;
  }
  snprintf(out, room, "the addon threw a value that is not an error");
}

// A throw out of the addon, as one of this compiler's. `mark` is the scope the
// wrapper opened: unwinding past its own close is what would otherwise leak
// every handle the call took.
static void take_pending(int64_t mark) {
  if (!has_pending) return;
  char msg[512];
  tsi_napi_message(&pending, msg, sizeof msg);
  has_pending = 0;
  val_release(&pending);
  memset(&pending, 0, sizeof pending);
  ts_napi_scope_close(mark);
  tsi_throw_message(msg);
}

// The same for a refusal of this side's own, which is every message below that
// says what the addon answered rather than what it threw.
[[noreturn]] static void fail(int64_t mark, const char *msg) {
  ts_napi_scope_close(mark);
  tsi_throw_message(msg);
}

// --------------------------------------------------------- registration

// The module a constructor handed over before `main`, for an addon built with
// the older `NAPI_MODULE(...)` macro: the entry is not a symbol to look up,
// it arrives on its own and this is where it lands.
static napi_module *handed_over;

void napi_module_register(napi_module *m) { handed_over = m; }

void *ts_napi_register(void *path, const char *name) {
  // The addon is already mapped: the linker made it a `NEEDED` entry and the
  // dynamic loader brought it in before `main`, along with the relocations
  // that bind its `napi_*` calls to this program. `RTLD_NOLOAD` therefore
  // costs a handle lookup and no load at all.
  //
  // A handle rather than the symbol directly, because every addon exports
  // `napi_register_module_v1` under that one name: a program naming two would
  // bind both references to whichever the loader saw first and register one of
  // them twice. What tells them apart is which image the symbol is found in.
  void *lib = dlopen((const char *)path, RTLD_NOLOAD | RTLD_NOW);
  napi_addon_register_func reg = NULL;
  if (lib) {
    *(void **)&reg = dlsym(lib, "napi_register_module_v1");
    dlclose(lib);
  }
  // The older `NAPI_MODULE(...)` macro registers from a constructor, so for
  // one of those the module arrived before `main` and there is no symbol.
  if (!reg && handed_over) reg = handed_over->nm_register_func;
  if (!reg) {
    char msg[512];
    snprintf(msg, sizeof msg,
             "%s has no Node-API entry point: neither `napi_register_module_v1` "
             "nor a module registered from a constructor. A V8-ABI addon is the "
             "usual reason, and no Node-API implementation can load one",
             name);
    tsi_throw_message(msg);
  }
  handed_over = NULL;
  TsNapiVal *exports = fresh();
  exports->tag = TS_NV_OBJECT;
  exports->owns = 1;
  exports->p = obj_new();
  napi_value out = reg(NULL, H(exports));
  // An addon may answer a different object than it was given, which node
  // takes as the module's exports. `oxc-parser` does.
  return out ? out : H(exports);
}

void *ts_napi_export(void *exports, const char *name, int64_t mark) {
  TsNapiVal *e = V(exports);
  char msg[256];
  if (e->tag != TS_NV_OBJECT) {
    snprintf(msg, sizeof msg, "the addon's exports are not an object, so `%s` "
                              "cannot be read off them", name);
    fail(mark, msg);
  }
  TsNapiProp *p = prop_of(e->p, name);
  if (!p) {
    snprintf(msg, sizeof msg,
             "`%s` is declared for this addon and the addon does not export it",
             name);
    fail(mark, msg);
  }
  // Held for the life of the program rather than for a scope: the registration
  // runs in the base scope, which never closes, so a pointer into it stays
  // valid and the wrapper resolves its own export once.
  return &p->value;
}

// ---------------------------------------------------------- conversions

void *ts_napi_undefined(void) { return H(&undefined_v); }

void *ts_napi_from_number(double v) {
  TsNapiVal *h = fresh();
  h->tag = TS_NV_NUMBER;
  h->num = v;
  return H(h);
}

void *ts_napi_from_bool(int32_t v) { return H(v ? &true_v : &false_v); }

void *ts_napi_from_string(void *s) {
  TsNapiVal *h = fresh();
  h->tag = TS_NV_STRING;
  h->owns = 1;
  h->p = s;
  ts_str_dup(s);
  return H(h);
}

double ts_napi_to_number(void *h, int64_t mark) {
  TsNapiVal *v = V(h);
  if (v->tag == TS_NV_NUMBER) return v->num;
  if (v->tag == TS_NV_BOOL) return v->num;
  if (v->tag == TS_NV_UNDEFINED || v->tag == TS_NV_NULL) return 0;
  fail(mark, "the addon answered something that is not a number");
}

int32_t ts_napi_to_bool(void *h, int64_t mark) {
  (void)mark;
  TsNapiVal *v = V(h);
  switch (v->tag) {
    case TS_NV_BOOL: return v->num != 0;
    case TS_NV_NUMBER: return v->num != 0;
    case TS_NV_UNDEFINED:
    case TS_NV_NULL: return 0;
    case TS_NV_STRING: return ((TsString *)v->p)->len != 0;
    default: return 1;
  }
}

void *ts_napi_null(void) { return H(&null_v); }

// What a value arriving under none of a union's members gets. `typeof` is the
// nearest thing to a name this side has for it, which is what the message
// carries.
[[noreturn]] void ts_napi_no_member(void *h, int64_t mark) {
  static const char *names[] = { "undefined", "null",     "a boolean",
                                 "a number",  "a string", "an object",
                                 "an array",  "a function", "an external",
                                 "a symbol",  "bytes",    "a Date",
                                 "a bigint" };
  int32_t tag = V(h)->tag;
  const char *what = tag >= 0 && tag < (int32_t)(sizeof names / sizeof *names)
                         ? names[tag]
                         : "a value";
  char msg[192];
  snprintf(msg, sizeof msg,
           "the addon answered %s, which is none of the types the union it was "
           "declared with names",
           what);
  fail(mark, msg);
}

void *ts_napi_to_string(void *h, int64_t mark) {
  TsNapiVal *v = V(h);
  if (v->tag != TS_NV_STRING)
    fail(mark, "the addon answered something that is not a string");
  // Handed over owned, because that is what a call answers here and the
  // handle holding it goes when the scope closes.
  ts_str_dup(v->p);
  return v->p;
}

int32_t ts_napi_typeof(void *h) { return V(h)->tag; }

// ----------------------------------------------------------- the call

// What a callback reads its arguments back out of. Not copied on the way in:
// the wrapper's own array is what `napi_get_cb_info` walks.
typedef struct CbInfo {
  int64_t argc;
  const napi_value *argv;
  napi_value self;
  void *data;
  napi_value new_target;
} CbInfo;

static void *call_through(TsNapiVal *f, int64_t argc, const napi_value *argv,
                          napi_value self, napi_value new_target, int64_t mark) {
  if (f->tag != TS_NV_FUNCTION || !((TsNapiObj *)f->p)->cb)
    fail(mark, "the addon's export is not a function");
  TsNapiObj *o = f->p;
  CbInfo info = { argc, argv, self, o->cb_data, new_target };
  napi_value out = o->cb(NULL, (napi_callback_info)&info);
  take_pending(mark);
  return out ? out : H(&undefined_v);
}

void *ts_napi_call(void *fn, int64_t argc, void **argv, int64_t mark) {
  return call_through(V(fn), argc, (const napi_value *)argv, H(&undefined_v), NULL,
                      mark);
}

void *ts_napi_call_on(void *fn, void *self, int64_t argc, void **argv,
                      int64_t mark) {
  return call_through(V(fn), argc, (const napi_value *)argv, self, NULL, mark);
}

// `new C(...)`, which both the compiler and an addon reach.
//
// The instance takes copies of the class's own members, which is what standing
// in for a prototype chain costs: napi-rs declares an accessor per field and a
// method per `#[napi]` function, and an instance that did not carry them would
// answer `undefined` for every one.
static void *construct(TsNapiVal *cls, int64_t argc, const napi_value *argv,
                       int64_t mark) {
  TsNapiVal *self = fresh();
  self->tag = TS_NV_OBJECT;
  self->owns = 1;
  self->p = obj_new();
  if (cls->tag == TS_NV_FUNCTION) {
    for (TsNapiProp *p = ((TsNapiObj *)cls->p)->props; p; p = p->next) {
      TsNapiProp *q = prop_set(self->p, p->key);
      q->getter = p->getter;
      q->setter = p->setter;
      q->data = p->data;
      val_retain_into(&q->value, &p->value);
    }
  }
  napi_value out = call_through(cls, argc, argv, H(self), H(self), mark);
  // JavaScript's own rule, and what napi-rs relies on: a constructor answers
  // `this` unless it answered an object of its own.
  int32_t t = V(out)->tag;
  return (t == TS_NV_OBJECT || t == TS_NV_ARRAY) ? out : H(self);
}

void *ts_napi_construct(void *cls, int64_t argc, void **argv, int64_t mark) {
  return construct(V(cls), argc, (const napi_value *)argv, mark);
}

void *ts_napi_object(void) {
  TsNapiVal *h = fresh();
  h->tag = TS_NV_OBJECT;
  h->owns = 1;
  h->p = obj_new();
  return H(h);
}

void ts_napi_set(void *obj, const char *name, void *value) {
  TsNapiProp *p = prop_set(V(obj)->p, name);
  if (p->value.owns) val_release(&p->value);
  val_retain_into(&p->value, V(value));
}

// An array on the addon's side: a vector of slots, grown to whatever index is
// written. Both sides walk one a slot at a time, so this is the one place a
// property list would have made the cost quadratic.
static void elems_room(TsNapiObj *o, int64_t want) {
  if (want <= o->cap) return;
  int64_t cap = o->cap < 8 ? 8 : o->cap;
  while (cap < want) cap *= 2;
  TsNapiVal *grown = ts_alloc(cap * (int64_t)sizeof(TsNapiVal));
  memset(grown, 0, (size_t)(cap * (int64_t)sizeof(TsNapiVal)));
  if (o->elems) {
    memcpy(grown, o->elems, (size_t)(o->len * (int64_t)sizeof(TsNapiVal)));
    ts_free(o->elems, o->cap * (int64_t)sizeof(TsNapiVal));
  }
  o->elems = grown;
  o->cap = cap;
}

void *ts_napi_array(double len) {
  TsNapiVal *h = fresh();
  h->tag = TS_NV_ARRAY;
  h->owns = 1;
  h->p = obj_new();
  ((TsNapiObj *)h->p)->tag = TS_NV_ARRAY;
  if (len > 0) elems_room(h->p, (int64_t)len);
  return H(h);
}

void ts_napi_set_index(void *arr, int64_t at, void *value) {
  TsNapiObj *o = V(arr)->p;
  elems_room(o, at + 1);
  if (at >= o->len) o->len = at + 1;
  val_release(&o->elems[at]);
  val_retain_into(&o->elems[at], V(value));
}

double ts_napi_array_len(void *arr, int64_t mark) {
  TsNapiVal *v = V(arr);
  if (v->tag != TS_NV_ARRAY) fail(mark, "the addon answered something that is not an array");
  return (double)((TsNapiObj *)v->p)->len;
}

void *ts_napi_index(void *arr, int64_t at, int64_t mark) {
  TsNapiVal *v = V(arr);
  if (v->tag != TS_NV_ARRAY) fail(mark, "an element was read off something that is not an array");
  TsNapiObj *o = v->p;
  if (at < 0 || at >= o->len) return H(&undefined_v);
  return borrow(&o->elems[at]);
}

// ------------------------------------- an addon's object as a value

// A handle lives in a scope and a scope closes at the end of the call, so an
// object a program keeps is the `TsNapiObj` under the handle, counted. Reading
// a member off one later opens a scope of its own; `crates/ferrits/src/build/lower/napi.rs`
// emits that.
void *ts_napi_take(void *h, int64_t mark) {
  TsNapiVal *v = V(h);
  if (!is_obj(v->tag))
    fail(mark, "the addon answered something that is not an object");
  obj_dup(v->p);
  return v->p;
}

// The handle takes a reference of its own, which the scope gives back.
//
// Not a borrow: the program's last read of the object is the call that makes
// this handle, so Perceus releases it there and the getter would then run
// against a finalized object. Reading `r.area` answered zero and `r.label`
// answered freed memory, which is the whole reason this counts.
void *ts_napi_handle(void *obj) {
  TsNapiVal *h = fresh();
  // The tag the object was made with, not `TS_NV_OBJECT`. It was the latter,
  // and an addon's array handed back read as an object with no elements while
  // an external read as one with no pointer.
  h->tag = ((TsNapiObj *)obj)->tag;
  h->owns = 1;
  h->p = obj;
  obj_dup(obj);
  return H(h);
}

// A function of the program's, as one the addon can call. The thunk holds the
// conversions and the closure is what it calls, which is Node-API's own
// `data` pointer doing the job `node:ffi` needed a pool of thunks for.
void *ts_napi_from_fn(void *thunk, void *closure, const void *ops) {
  const TsElemOps *o = ops;
  TsNapiVal *h = fresh();
  h->tag = TS_NV_FUNCTION;
  h->owns = 1;
  TsNapiObj *fn = obj_new();
  fn->tag = TS_NV_FUNCTION;
  h->p = fn;
  fn->cb = (napi_callback)thunk;
  fn->cb_data = closure;
  if (o) {
    // Held for as long as the addon may call it, which is as long as this
    // object lives. A program's last read of the closure is the call that
    // makes this handle, so without the count Perceus releases it there.
    o->dup(closure);
    tsi_napi_extra(fn)->cb_drop = o->drop;
  }
  return H(h);
}

// A `Date`, which crosses as the milliseconds it holds. Nothing is counted:
// what a program holds is a `TsDate` and the handle carries the one number
// inside it, which is what node's own `napi_create_date` takes too.
void *ts_napi_from_date(void *d) {
  TsNapiVal *h = fresh();
  h->tag = TS_NV_DATE;
  h->num = ts_date_time(d);
  return H(h);
}

void *ts_napi_to_date(void *h, int64_t mark) {
  TsNapiVal *v = V(h);
  if (v->tag != TS_NV_DATE)
    fail(mark, "the addon answered something that is not a Date");
  return ts_date_new(v->num);
}

// A `bigint`, which crosses by its count: it is the same value on both sides
// and nothing is copied.
void *ts_napi_from_bigint(void *b) {
  TsNapiVal *h = fresh();
  h->tag = TS_NV_BIGINT;
  h->owns = 1;
  h->p = b;
  ts_bigint_dup(b);
  return H(h);
}

void *ts_napi_to_bigint(void *h, int64_t mark) {
  TsNapiVal *v = V(h);
  if (v->tag != TS_NV_BIGINT)
    fail(mark, "the addon answered something that is not a bigint");
  ts_bigint_dup(v->p);
  return v->p;
}

// A record's key, named by one of this compiler's strings rather than a C one:
// what a `Map<string, T>` holds is a `TsString` and copying it onto the stack
// to name a property would bound the key length for no reason.
void ts_napi_set_of(void *obj, void *key, void *value) {
  char buf[TSI_NAPI_KEY];
  TsNapiProp *p = prop_set(V(obj)->p, c_str(key, buf, sizeof buf));
  if (p->value.owns) val_release(&p->value);
  val_retain_into(&p->value, V(value));
}

// The other way: an addon's object walked property by property, which is what
// a record comes back as. A `double` because that is what a `number` is here
// and the compiler holds the count as one either side of the loop.
static TsNapiProp *prop_nth(TsNapiObj *o, int64_t at) {
  // The list is built by prepending, so the walk is the reverse of insertion
  // order. That is what node's own key order is not, and it is why the two
  // ends of this pair count from the same end: a record crossing out and
  // back reads the same way round.
  int64_t n = 0;
  for (TsNapiProp *p = o->props; p; p = p->next) n++;
  int64_t want = n - 1 - at;
  int64_t i = 0;
  for (TsNapiProp *p = o->props; p; p = p->next, i++)
    if (i == want) return p;
  return NULL;
}

double ts_napi_props(void *h, int64_t mark) {
  TsNapiVal *v = V(h);
  if (!is_obj(v->tag))
    fail(mark, "the addon answered something that is not an object");
  int64_t n = 0;
  for (TsNapiProp *p = ((TsNapiObj *)v->p)->props; p; p = p->next) n++;
  return (double)n;
}

void *ts_napi_prop_key(void *h, int64_t at, int64_t mark) {
  TsNapiProp *p = prop_nth(V(h)->p, at);
  if (!p) fail(mark, "a record's key was read past the end of the object");
  return ts_str_new_lit(p->key);
}

void *ts_napi_prop_at(void *h, int64_t at, int64_t mark) {
  TsNapiProp *p = prop_nth(V(h)->p, at);
  if (!p) fail(mark, "a record's value was read past the end of the object");
  if (p->getter) return ts_napi_get(h, p->key, mark);
  return borrow(&p->value);
}

// A record's slots, walked by index because the table keeps tombstones: a
// live slot answers its key and a dead one answers nothing, which is the test
// the emitted loop makes.
int64_t ts_napi_dict_len(void *map) { return tsi_map_slots(map); }

void *ts_napi_dict_key(void *map, int64_t at) {
  TsString *k = NULL;
  void *v = NULL;
  return tsi_map_at(map, at, &k, &v) ? k : NULL;
}

// The value word of the same slot: a pointer where the value type is counted
// and the bits of a double where it is not, which is what a store into a map
// writes and what a read back out of one expects.
void *ts_napi_dict_val(void *map, int64_t at) {
  TsString *k = NULL;
  void *v = NULL;
  tsi_map_at(map, at, &k, &v);
  return v;
}

void *ts_napi_cb_data(void *info) { return ((CbInfo *)info)->data; }

void *ts_napi_cb_arg(void *info, int64_t at) {
  CbInfo *i = info;
  if (at < 0 || at >= i->argc || !i->argv[at]) return H(&undefined_v);
  return i->argv[at];
}

void ts_napi_obj_dup(void *obj) { obj_dup(obj); }
void ts_napi_obj_drop(void *obj) { obj_drop(obj); }

// -------------------------------------------------------------- bytes

// A `Buffer`, a typed array and an `ArrayBuffer` are one `TsArray` here, so
// nothing is copied crossing either way: what an addon reads is the program's
// own payload, held by a count for as long as the handle lives, and what it
// writes it wrote into an allocation this runtime made.
//
// That is the whole reason `napi_create_buffer` hands the addon a pointer
// rather than taking one: the allocation is the host's by the ABI's own
// design, so the host can make it the shape the program already has.
static void *bytes_handle(TsArray *a, int32_t kind, int owned) {
  TsNapiVal *h = fresh();
  h->tag = TS_NV_BYTES;
  h->aux = kind;
  h->owns = owned;
  h->p = a;
  if (owned) ts_array_dup(a);
  return H(h);
}

void *ts_napi_from_bytes(void *arr, int32_t kind) {
  return bytes_handle(arr, kind, 1);
}

void *ts_napi_to_bytes(void *h, int32_t kind, int64_t mark) {
  TsNapiVal *v = V(h);
  (void)kind;
  if (v->tag != TS_NV_BYTES)
    fail(mark, "the addon answered something that is not a buffer or typed array");
  TsArray *a = v->p;
  ts_array_dup(a);
  return a;
}

// How wide one element of a typed array is, which is what `ts_array_new` needs
// and what `napi_get_typedarray_info` answers a length in.
static int64_t bytes_width(int32_t kind) {
  switch (kind) {
    case napi_int16_array:
    case napi_uint16_array:
    case napi_float16_array: return 2;
    case napi_int32_array:
    case napi_uint32_array:
    case napi_float32_array: return 4;
    case napi_float64_array:
    case napi_bigint64_array:
    case napi_biguint64_array: return 8;
    default: return 1;
  }
}

static napi_status make_bytes(napi_env e, size_t len, void **data, int32_t kind,
                              napi_value *r) {
  (void)e;
  int64_t w = bytes_width(kind);
  TsArray *a = ts_array_new(w, (int64_t)((int64_t)len / w), NULL);
  if (data) *data = a->data;
  *r = bytes_handle(a, kind, 1);
  return napi_ok;
}

napi_status napi_create_buffer(napi_env e, size_t len, void **data,
                               napi_value *r) {
  return make_bytes(e, len, data, TS_BYTES_BUFFER, r);
}

napi_status napi_create_buffer_copy(napi_env e, size_t len, const void *from,
                                    void **data, napi_value *r) {
  void *to = NULL;
  napi_status s = make_bytes(e, len, &to, TS_BYTES_BUFFER, r);
  if (s == napi_ok && to && from) memcpy(to, from, len);
  if (data) *data = to;
  return s;
}

// An addon's own memory, with a finalizer it is owed. Copied, because the
// payload of a `TsArray` is this allocator's and cannot be somebody else's:
// every count, every resize and every `--stats` figure is written against
// memory this runtime owns, which is the same rule `node:ffi` keeps.
napi_status napi_create_external_buffer(napi_env e, size_t len, void *from,
                                        napi_finalize fin, void *hint,
                                        napi_value *r) {
  void *to = NULL;
  napi_status s = make_bytes(e, len, &to, TS_BYTES_BUFFER, r);
  if (s == napi_ok && to && from) memcpy(to, from, len);
  if (fin) fin(NULL, from, hint);
  return s;
}

napi_status napi_create_arraybuffer(napi_env e, size_t len, void **data,
                                    napi_value *r) {
  return make_bytes(e, len, data, TS_BYTES_ARRAYBUFFER, r);
}

napi_status napi_create_external_arraybuffer(napi_env e, void *from, size_t len,
                                             napi_finalize fin, void *hint,
                                             napi_value *r) {
  void *to = NULL;
  napi_status s = make_bytes(e, len, &to, TS_BYTES_ARRAYBUFFER, r);
  if (s == napi_ok && to && from) memcpy(to, from, len);
  if (fin) fin(NULL, from, hint);
  return s;
}

napi_status napi_is_buffer(napi_env e, napi_value v, bool *r) {
  (void)e;
  *r = V(v)->tag == TS_NV_BYTES && V(v)->aux == TS_BYTES_BUFFER;
  return napi_ok;
}

napi_status napi_is_arraybuffer(napi_env e, napi_value v, bool *r) {
  (void)e;
  *r = V(v)->tag == TS_NV_BYTES && V(v)->aux == TS_BYTES_ARRAYBUFFER;
  return napi_ok;
}

napi_status napi_is_typedarray(napi_env e, napi_value v, bool *r) {
  (void)e;
  *r = V(v)->tag == TS_NV_BYTES && V(v)->aux < TS_BYTES_BUFFER;
  return napi_ok;
}

static napi_status bytes_info(napi_value v, void **data, size_t *len) {
  if (V(v)->tag != TS_NV_BYTES) return napi_invalid_arg;
  TsArray *a = V(v)->p;
  if (data) *data = a->data;
  if (len) *len = (size_t)(a->len * a->elem_size);
  return napi_ok;
}

napi_status napi_get_buffer_info(napi_env e, napi_value v, void **data,
                                 size_t *len) {
  (void)e;
  return bytes_info(v, data, len);
}

napi_status napi_get_arraybuffer_info(napi_env e, napi_value v, void **data,
                                      size_t *len) {
  (void)e;
  return bytes_info(v, data, len);
}

napi_status napi_create_typedarray(napi_env e, napi_typedarray_type kind,
                                   size_t len, napi_value buf, size_t off,
                                   napi_value *r) {
  (void)e;
  if (V(buf)->tag != TS_NV_BYTES) return napi_arraybuffer_expected;
  TsArray *a = V(buf)->p;
  int64_t w = bytes_width((int32_t)kind);
  // A view at an offset is a copy here rather than a second array over one
  // payload: a `TsArray` owns its bytes, and two owners of one allocation is
  // not a shape the counting has. Nothing in the corpus makes one.
  if (off == 0 && (int64_t)len * w == a->len * a->elem_size) {
    TsNapiVal *h = fresh();
    h->tag = TS_NV_BYTES;
    h->aux = (int32_t)kind;
    h->owns = 1;
    h->p = a;
    ts_array_dup(a);
    a->elem_size = w;
    a->len = (int64_t)len;
    *r = H(h);
    return napi_ok;
  }
  void *to = NULL;
  napi_status s = make_bytes(e, len * (size_t)w, &to, (int32_t)kind, r);
  if (s == napi_ok && to) memcpy(to, (char *)a->data + off, len * (size_t)w);
  return s;
}

napi_status napi_get_typedarray_info(napi_env e, napi_value v,
                                     napi_typedarray_type *kind, size_t *len,
                                     void **data, napi_value *buf,
                                     size_t *off) {
  (void)e;
  if (V(v)->tag != TS_NV_BYTES) return napi_invalid_arg;
  TsArray *a = V(v)->p;
  if (kind) *kind = (napi_typedarray_type)(V(v)->aux < TS_BYTES_BUFFER ? V(v)->aux
                                                                      : napi_uint8_array);
  if (len) *len = (size_t)a->len;
  if (data) *data = a->data;
  if (buf) *buf = bytes_handle(a, TS_BYTES_ARRAYBUFFER, 1);
  if (off) *off = 0;
  return napi_ok;
}

// ------------------------------------------------- the addon's own array

napi_status napi_create_array(napi_env e, napi_value *r) {
  (void)e;
  *r = ts_napi_array(0);
  return napi_ok;
}

napi_status napi_create_array_with_length(napi_env e, size_t len, napi_value *r) {
  (void)e;
  *r = ts_napi_array((double)len);
  // The length a JavaScript array reports is what it was made with, holes and
  // all, which is what an addon filling one in order relies on.
  ((TsNapiObj *)V(*r)->p)->len = (int64_t)len;
  return napi_ok;
}

napi_status napi_is_array(napi_env e, napi_value v, bool *r) {
  (void)e;
  *r = V(v)->tag == TS_NV_ARRAY;
  return napi_ok;
}

napi_status napi_get_array_length(napi_env e, napi_value v, uint32_t *r) {
  (void)e;
  if (V(v)->tag != TS_NV_ARRAY) return napi_array_expected;
  *r = (uint32_t)((TsNapiObj *)V(v)->p)->len;
  return napi_ok;
}

napi_status napi_set_element(napi_env e, napi_value v, uint32_t at, napi_value x) {
  (void)e;
  if (V(v)->tag != TS_NV_ARRAY) return napi_array_expected;
  ts_napi_set_index(v, (int64_t)at, x);
  return napi_ok;
}

napi_status napi_get_element(napi_env e, napi_value v, uint32_t at, napi_value *r) {
  (void)e;
  if (V(v)->tag != TS_NV_ARRAY) return napi_array_expected;
  TsNapiObj *o = V(v)->p;
  *r = (int64_t)at < o->len ? borrow(&o->elems[at]) : H(&undefined_v);
  return napi_ok;
}

napi_status napi_has_element(napi_env e, napi_value v, uint32_t at, bool *r) {
  (void)e;
  *r = V(v)->tag == TS_NV_ARRAY && (int64_t)at < ((TsNapiObj *)V(v)->p)->len;
  return napi_ok;
}

napi_status napi_delete_element(napi_env e, napi_value v, uint32_t at, bool *r) {
  (void)e;
  if (V(v)->tag == TS_NV_ARRAY) {
    TsNapiObj *o = V(v)->p;
    if ((int64_t)at < o->len) {
      val_release(&o->elems[at]);
      memset(&o->elems[at], 0, sizeof o->elems[at]);
    }
  }
  if (r) *r = true;
  return napi_ok;
}

void *ts_napi_get_of(void *obj, void *name, int64_t mark) {
  char buf[TSI_NAPI_KEY];
  return ts_napi_get(obj, c_str(name, buf, sizeof buf), mark);
}

void *ts_napi_get(void *obj, const char *name, int64_t mark) {
  TsNapiVal *v = V(obj);
  if (!is_obj(v->tag)) {
    char msg[256];
    snprintf(msg, sizeof msg, "`%s` was read off something that is not an object",
             name);
    fail(mark, msg);
  }
  TsNapiProp *p = prop_of(v->p, name);
  if (!p) return H(&undefined_v);
  if (!p->getter) return borrow(&p->value);
  // An accessor, which is a call and not a load. That is the whole
  // performance story on this boundary and it is the addon's choice, not
  // this compiler's: napi-rs declares one for every field of a class.
  CbInfo info = { 0, NULL, H(v), p->data, NULL };
  napi_value out = p->getter(NULL, (napi_callback_info)&info);
  take_pending(mark);
  return out ? out : H(&undefined_v);
}

// ================================================== the Node-API surface
//
// Everything from here down is a symbol a published addon resolves against
// this program, either because the linker resolved it or because napi-rs asked
// for it by name with `dlsym`. What is not here is not silently absent: a
// linked addon fails to link without it, and a `dyn-symbols` addon prints the
// name it could not load and answers `napi_invalid_arg`.

napi_status napi_get_undefined(napi_env e, napi_value *r) {
  (void)e;
  *r = H(&undefined_v);
  return napi_ok;
}

napi_status napi_get_null(napi_env e, napi_value *r) {
  (void)e;
  *r = H(&null_v);
  return napi_ok;
}

// The global object, which this compiler does not have: a program's globals are
// bindings the compiler placed rather than properties of an object. An addon
// reading one off it gets `undefined`, which is what an engine answers for a
// global that is not there, and writing one is the addon's own bookkeeping.
static TsNapiVal global_v;

napi_status napi_get_global(napi_env e, napi_value *r) {
  (void)e;
  if (!global_v.p) {
    global_v.tag = TS_NV_OBJECT;
    global_v.owns = 1;
    global_v.p = obj_new();
    ((TsNapiObj *)global_v.p)->rc = TS_RC_PERSISTENT;
  }
  *r = H(&global_v);
  return napi_ok;
}

napi_status napi_get_boolean(napi_env e, bool b, napi_value *r) {
  (void)e;
  *r = H(b ? &true_v : &false_v);
  return napi_ok;
}

napi_status napi_create_double(napi_env e, double v, napi_value *r) {
  (void)e;
  *r = ts_napi_from_number(v);
  return napi_ok;
}

napi_status napi_create_int32(napi_env e, int32_t v, napi_value *r) {
  return napi_create_double(e, v, r);
}

napi_status napi_create_uint32(napi_env e, uint32_t v, napi_value *r) {
  return napi_create_double(e, v, r);
}

napi_status napi_create_int64(napi_env e, int64_t v, napi_value *r) {
  return napi_create_double(e, (double)v, r);
}

napi_status napi_create_object(napi_env e, napi_value *r) {
  (void)e;
  TsNapiVal *h = fresh();
  h->tag = TS_NV_OBJECT;
  h->owns = 1;
  h->p = obj_new();
  *r = H(h);
  return napi_ok;
}

napi_status napi_create_string_utf8(napi_env e, const char *s, size_t n,
                                    napi_value *r) {
  (void)e;
  if (n == NAPI_AUTO_LENGTH) n = strlen(s);
  char *bytes = NULL;
  TsString *out = tsi_str_grow((int64_t)n, &bytes);
  memcpy(bytes, s, n);
  out->len = (int64_t)n;
  out->u16len = u16_len_of(bytes, (int64_t)n);
  TsNapiVal *h = fresh();
  h->tag = TS_NV_STRING;
  h->owns = 1;
  h->p = out;
  *r = H(h);
  return napi_ok;
}

// A symbol is held as the string it was made from. Nothing on this side reads
// one back: an addon uses them as private keys on its own objects, and two
// handles for the same description compare by address there as they do here.
napi_status node_api_symbol_for(napi_env e, const char *d, size_t n,
                                napi_value *r) {
  napi_status s = napi_create_string_utf8(e, d, n, r);
  if (s == napi_ok) V(*r)->tag = TS_NV_SYMBOL;
  return s;
}

napi_status napi_create_symbol(napi_env e, napi_value desc, napi_value *r) {
  (void)desc;
  return node_api_symbol_for(e, "", 0, r);
}

napi_status napi_create_function(napi_env e, const char *name, size_t len,
                                 napi_callback cb, void *data, napi_value *r) {
  (void)e;
  (void)name;
  (void)len;
  TsNapiVal *h = fresh();
  h->tag = TS_NV_FUNCTION;
  h->owns = 1;
  h->p = obj_new();
  ((TsNapiObj *)h->p)->tag = TS_NV_FUNCTION;
  ((TsNapiObj *)h->p)->cb = cb;
  ((TsNapiObj *)h->p)->cb_data = data;
  *r = H(h);
  return napi_ok;
}

napi_status napi_set_named_property(napi_env e, napi_value o, const char *k,
                                    napi_value v) {
  (void)e;
  if (!is_obj(V(o)->tag)) return napi_object_expected;
  TsNapiProp *p = prop_set(V(o)->p, k);
  if (p->value.owns) val_release(&p->value);
  val_retain_into(&p->value, V(v));
  return napi_ok;
}

napi_status napi_get_named_property(napi_env e, napi_value o, const char *k,
                                    napi_value *r) {
  (void)e;
  if (!is_obj(V(o)->tag)) return napi_object_expected;
  *r = ts_napi_get(o, k, ts_napi_scope_open());
  return napi_ok;
}

napi_status napi_has_named_property(napi_env e, napi_value o, const char *k,
                                    bool *r) {
  (void)e;
  *r = is_obj(V(o)->tag) && prop_of(V(o)->p, k) != NULL;
  return napi_ok;
}

// A key that is a value rather than a name, which is what node-addon-api uses
// throughout: its `Object::Set` takes a `Napi::Value`. A symbol key is the
// string it carries, which keeps an addon's private keys apart from its
// ordinary ones only by what it chose to describe them as.
//
// Into the caller's buffer, for the reason `c_str` gives: a property name that
// arrived as a slice has no terminator of its own.
static const char *key_of(napi_value k, char *buf) {
  TsNapiVal *v = V(k);
  if (v->tag == TS_NV_STRING || v->tag == TS_NV_SYMBOL)
    return c_str(v->p, buf, TSI_NAPI_KEY);
  return "";
}

napi_status napi_set_property(napi_env e, napi_value o, napi_value k,
                              napi_value v) {
  char buf[TSI_NAPI_KEY];
  return napi_set_named_property(e, o, key_of(k, buf), v);
}

napi_status napi_get_property(napi_env e, napi_value o, napi_value k,
                              napi_value *r) {
  char buf[TSI_NAPI_KEY];
  return napi_get_named_property(e, o, key_of(k, buf), r);
}

napi_status napi_has_property(napi_env e, napi_value o, napi_value k, bool *r) {
  char buf[TSI_NAPI_KEY];
  return napi_has_named_property(e, o, key_of(k, buf), r);
}

napi_status napi_typeof(napi_env e, napi_value x, napi_valuetype *r) {
  (void)e;
  // A callback that answers nothing answers a null handle, which napi-rs does
  // for every method returning `()`. Reading that as anything but `undefined`
  // faults inside the addon.
  if (!x) {
    *r = napi_undefined;
    return napi_ok;
  }
  switch (V(x)->tag) {
    case TS_NV_UNDEFINED: *r = napi_undefined; break;
    case TS_NV_NULL: *r = napi_null; break;
    case TS_NV_BOOL: *r = napi_boolean; break;
    case TS_NV_NUMBER: *r = napi_number; break;
    case TS_NV_STRING: *r = napi_string; break;
    case TS_NV_SYMBOL: *r = napi_symbol; break;
    case TS_NV_FUNCTION: *r = napi_function; break;
    case TS_NV_EXTERNAL: *r = napi_external; break;
    case TS_NV_BIGINT: *r = napi_bigint; break;
    case TS_NV_BYTES: *r = napi_object; break;
    // A `Date` is an object to `typeof`, exactly as it is in JavaScript.
    case TS_NV_DATE: *r = napi_object; break;
    default: *r = napi_object; break;
  }
  return napi_ok;
}

napi_status napi_get_value_double(napi_env e, napi_value x, double *r) {
  (void)e;
  if (V(x)->tag != TS_NV_NUMBER) return napi_number_expected;
  *r = V(x)->num;
  return napi_ok;
}

napi_status napi_get_value_int32(napi_env e, napi_value x, int32_t *r) {
  double d = 0;
  napi_status s = napi_get_value_double(e, x, &d);
  *r = (int32_t)d;
  return s;
}

napi_status napi_get_value_uint32(napi_env e, napi_value x, uint32_t *r) {
  double d = 0;
  napi_status s = napi_get_value_double(e, x, &d);
  *r = (uint32_t)d;
  return s;
}

napi_status napi_get_value_int64(napi_env e, napi_value x, int64_t *r) {
  double d = 0;
  napi_status s = napi_get_value_double(e, x, &d);
  *r = (int64_t)d;
  return s;
}

napi_status napi_get_value_bool(napi_env e, napi_value x, bool *r) {
  (void)e;
  if (V(x)->tag != TS_NV_BOOL) return napi_boolean_expected;
  *r = V(x)->num != 0;
  return napi_ok;
}

napi_status napi_get_value_string_utf8(napi_env e, napi_value x, char *buf,
                                       size_t size, size_t *copied) {
  (void)e;
  if (V(x)->tag != TS_NV_STRING && V(x)->tag != TS_NV_SYMBOL)
    return napi_string_expected;
  TsString *s = V(x)->p;
  size_t n = (size_t)s->len;
  if (!buf) {
    if (copied) *copied = n;
    return napi_ok;
  }
  size_t c = size ? (n < size - 1 ? n : size - 1) : 0;
  memcpy(buf, ts_str_flatten(s), c);
  if (size) buf[c] = 0;
  if (copied) *copied = c;
  return napi_ok;
}

napi_status napi_coerce_to_string(napi_env e, napi_value x, napi_value *r) {
  if (V(x)->tag == TS_NV_STRING) {
    *r = x;
    return napi_ok;
  }
  char buf[64];
  if (V(x)->tag == TS_NV_NUMBER) snprintf(buf, sizeof buf, "%g", V(x)->num);
  else snprintf(buf, sizeof buf, "[object]");
  return napi_create_string_utf8(e, buf, NAPI_AUTO_LENGTH, r);
}

napi_status napi_strict_equals(napi_env e, napi_value a, napi_value b,
                               bool *r) {
  (void)e;
  TsNapiVal *x = V(a), *y = V(b);
  if (x->tag != y->tag) {
    *r = false;
    return napi_ok;
  }
  switch (x->tag) {
    case TS_NV_UNDEFINED:
    case TS_NV_NULL: *r = true; break;
    case TS_NV_BOOL:
    case TS_NV_NUMBER: *r = x->num == y->num; break;
    case TS_NV_FUNCTION:
    default: *r = x->p == y->p; break;
  }
  return napi_ok;
}

// ------------------------------------------------- properties and classes

napi_status napi_define_properties(napi_env e, napi_value o, size_t n,
                                   const napi_property_descriptor *d) {
  if (!is_obj(V(o)->tag)) return napi_object_expected;
  for (size_t i = 0; i < n; i++) {
    char kb[TSI_NAPI_KEY];
    const char *name = d[i].utf8name ? d[i].utf8name
                                     : (d[i].name ? key_of(d[i].name, kb) : NULL);
    if (!name) continue;
    TsNapiProp *p = prop_set(V(o)->p, name);
    if (p->value.owns) val_release(&p->value);
    memset(&p->value, 0, sizeof p->value);
    p->getter = d[i].getter;
    p->setter = d[i].setter;
    p->data = d[i].data;
    if (d[i].method) {
      napi_value m;
      napi_create_function(e, name, NAPI_AUTO_LENGTH, d[i].method, d[i].data, &m);
      val_retain_into(&p->value, V(m));
    } else if (d[i].value) {
      val_retain_into(&p->value, V(d[i].value));
    }
    (void)e;
  }
  return napi_ok;
}

napi_status napi_define_class(napi_env e, const char *name, size_t len,
                              napi_callback ctor, void *data, size_t n,
                              const napi_property_descriptor *d,
                              napi_value *r) {
  (void)len;
  napi_value cls;
  napi_create_function(e, name, NAPI_AUTO_LENGTH, ctor, data, &cls);
  // A class value carries its members on itself, and an instance copies them.
  // A real prototype chain would share them instead; nothing an addon does
  // reads the difference, and what it costs is one walk per construction.
  napi_define_properties(e, cls, n, d);
  *r = cls;
  return napi_ok;
}

napi_status napi_new_instance(napi_env e, napi_value cons, size_t argc,
                              const napi_value *argv, napi_value *r) {
  (void)e;
  TsNapiVal *self = fresh();
  self->tag = TS_NV_OBJECT;
  self->owns = 1;
  self->p = obj_new();
  // The class's own members onto the instance, which is what standing in for
  // a prototype chain costs.
  if (V(cons)->p) {
    for (TsNapiProp *p = ((TsNapiObj *)V(cons)->p)->props; p; p = p->next) {
      TsNapiProp *q = prop_set(self->p, p->key);
      q->getter = p->getter;
      q->setter = p->setter;
      q->data = p->data;
      val_retain_into(&q->value, &p->value);
    }
  }
  napi_value out =
      call_through(V(cons), (int64_t)argc, argv, H(self), H(self), ts_napi_scope_open());
  int32_t t = V(out)->tag;
  *r = (t == TS_NV_OBJECT || t == TS_NV_ARRAY) ? out : H(self);
  return napi_ok;
}

napi_status napi_wrap(napi_env e, napi_value o, void *native, napi_finalize fin,
                      void *hint, napi_ref *r) {
  (void)e;
  if (!is_obj(V(o)->tag)) return napi_object_expected;
  TsNapiObj *obj = V(o)->p;
  TsNapiExtra *x = tsi_napi_extra(obj);
  x->wrapped = native;
  x->wrap_finalize = fin;
  x->wrap_hint = hint;
  if (r) {
    // A `Ref` and not the object. It was the object, and
    // `napi_delete_reference` then freed 104 bytes as 40: `--rc-check` printed
    // both sizes, an `oxc-parser` run under it aborted on the mismatch, and a
    // release build would have corrupted the allocator's accounting instead.
    Ref *ref = ts_alloc((int64_t)sizeof *ref);
    memset(ref, 0, sizeof *ref);
    ref->v = *V(o);
    ref->v.owns = 0;
    ref->weak = 1;
    x->weak = ref;
    *r = (napi_ref)ref;
  }
  return napi_ok;
}

napi_status napi_unwrap(napi_env e, napi_value o, void **r) {
  (void)e;
  if (!is_obj(V(o)->tag)) return napi_object_expected;
  TsNapiExtra *x = ((TsNapiObj *)V(o)->p)->extra;
  // A failure where nothing was wrapped, which is node's answer and what an
  // addon reads to tell its own pointer from somebody else's. napi-rs asks
  // `napi_remove_wrap` of every `AbortSignal` it is handed and takes an `ok`
  // as permission to `Box::from_raw` what came back; answering `ok` with null
  // faulted inside the addon.
  if (!x || !x->wrapped) return napi_invalid_arg;
  *r = x->wrapped;
  return napi_ok;
}

napi_status napi_remove_wrap(napi_env e, napi_value o, void **r) {
  napi_status s = napi_unwrap(e, o, r);
  if (s == napi_ok) {
    TsNapiObj *obj = V(o)->p;
    if (obj->extra) {
      obj->extra->wrapped = NULL;
      obj->extra->wrap_finalize = NULL;
    }
  }
  return s;
}

napi_status napi_get_cb_info(napi_env e, napi_callback_info info, size_t *argc,
                             napi_value *argv, napi_value *self, void **data) {
  (void)e;
  CbInfo *ci = (CbInfo *)info;
  if (argv) {
    size_t want = argc ? *argc : 0;
    for (size_t i = 0; i < want; i++)
      argv[i] = (int64_t)i < ci->argc ? ci->argv[i] : H(&undefined_v);
  }
  if (argc) *argc = (size_t)ci->argc;
  if (self) *self = ci->self;
  if (data) *data = ci->data;
  return napi_ok;
}

napi_status napi_get_new_target(napi_env e, napi_callback_info info,
                                napi_value *r) {
  (void)e;
  *r = ((CbInfo *)info)->new_target;
  return napi_ok;
}

napi_status napi_call_function(napi_env e, napi_value self, napi_value fn,
                               size_t argc, const napi_value *argv,
                               napi_value *r) {
  (void)e;
  napi_value out =
      call_through(V(fn), (int64_t)argc, argv, self, NULL, ts_napi_scope_open());
  if (r) *r = out;
  return napi_ok;
}

// ---------------------------------------------------- references and hooks

// A reference is a count on what it names. There is no collector here, so what
// it buys an addon is that the value outlives the scope it was made in, which
// is the count and nothing else.
//
// Except the one `napi_wrap` answers, which is node's weak reference and has to
// stay weak: the addon is told to delete it from the finalizer, and a count
// holding the object up is a finalizer that never runs. `struct Ref` is in the
// header beside `TsNapiObj`, which points at one.

napi_status napi_create_reference(napi_env e, napi_value v, uint32_t init,
                                  napi_ref *r) {
  (void)e;
  Ref *ref = ts_alloc((int64_t)sizeof *ref);
  memset(ref, 0, sizeof *ref);
  val_retain_into(&ref->v, V(v));
  ref->count = init;
  *r = (napi_ref)ref;
  return napi_ok;
}

napi_status napi_get_reference_value(napi_env e, napi_ref r, napi_value *out) {
  (void)e;
  *out = borrow(&((Ref *)r)->v);
  return napi_ok;
}

napi_status napi_delete_reference(napi_env e, napi_ref r) {
  (void)e;
  Ref *ref = (Ref *)r;
  if (ref->weak) {
    // The object's pointer back, where the object is still here. Deleting the
    // reference first is the order an addon that never lets its object die
    // takes, and leaving it set would make the next `obj_drop` write into
    // freed memory.
    TsNapiExtra *x = is_obj(ref->v.tag) && ref->v.p ? ((TsNapiObj *)ref->v.p)->extra : NULL;
    if (x && x->weak == ref) x->weak = NULL;
  } else {
    val_release(&ref->v);
  }
  ts_free(ref, (int64_t)sizeof *ref);
  return napi_ok;
}

napi_status napi_reference_ref(napi_env e, napi_ref r, uint32_t *out) {
  (void)e;
  uint32_t c = ++((Ref *)r)->count;
  if (out) *out = c;
  return napi_ok;
}

napi_status napi_reference_unref(napi_env e, napi_ref r, uint32_t *out) {
  (void)e;
  Ref *ref = (Ref *)r;
  uint32_t c = ref->count ? --ref->count : 0;
  if (out) *out = c;
  return napi_ok;
}

napi_status napi_add_finalizer(napi_env e, napi_value o, void *data,
                               napi_finalize fin, void *hint, napi_ref *r) {
  return napi_wrap(e, o, data, fin, hint, r);
}

// The hooks an addon installs to be told the program is going. Recorded and
// run at exit, which is when node runs them.
enum { TSI_NAPI_HOOKS = 64 };
static struct {
  napi_cleanup_hook fn;
  void *arg;
} hooks[TSI_NAPI_HOOKS];
static int hook_count;

// Registered with `atexit` the first time an addon asks for a hook, rather
// than called from anything the emitter writes: which addons a program has is
// not something the exit path should have to know, and a program that installs
// none pays nothing.
static void run_hooks(void) {
  for (int i = hook_count; i > 0; i--)
    if (hooks[i - 1].fn) hooks[i - 1].fn(hooks[i - 1].arg);
  hook_count = 0;
}

napi_status napi_add_env_cleanup_hook(node_api_basic_env e, napi_cleanup_hook fn,
                                      void *arg) {
  (void)e;
  if (!hook_count) atexit(run_hooks);
  if (hook_count < TSI_NAPI_HOOKS) {
    hooks[hook_count].fn = fn;
    hooks[hook_count].arg = arg;
    hook_count++;
  }
  return napi_ok;
}

napi_status napi_remove_env_cleanup_hook(node_api_basic_env e,
                                         napi_cleanup_hook fn, void *arg) {
  (void)e;
  for (int i = 0; i < hook_count; i++)
    if (hooks[i].fn == fn && hooks[i].arg == arg) hooks[i].fn = NULL;
  return napi_ok;
}

// ------------------------------------------------------------- throwing

napi_status napi_throw(napi_env e, napi_value err) {
  (void)e;
  set_pending(V(err));
  return napi_ok;
}

static napi_status make_error(napi_env e, const char *code, const char *msg,
                              napi_value *r) {
  napi_value o, m;
  napi_create_object(e, &o);
  napi_create_string_utf8(e, msg ? msg : "", NAPI_AUTO_LENGTH, &m);
  napi_set_named_property(e, o, "message", m);
  if (code) {
    napi_value c;
    napi_create_string_utf8(e, code, NAPI_AUTO_LENGTH, &c);
    napi_set_named_property(e, o, "code", c);
  }
  *r = o;
  return napi_ok;
}

napi_status napi_create_error(napi_env e, napi_value code, napi_value msg,
                              napi_value *r) {
  (void)code;
  char buf[512];
  return make_error(
      e, NULL,
      msg && V(msg)->tag == TS_NV_STRING ? c_str(V(msg)->p, buf, sizeof buf) : "", r);
}

napi_status napi_create_type_error(napi_env e, napi_value code, napi_value msg,
                                   napi_value *r) {
  return napi_create_error(e, code, msg, r);
}

napi_status napi_create_range_error(napi_env e, napi_value code, napi_value msg,
                                    napi_value *r) {
  return napi_create_error(e, code, msg, r);
}

napi_status napi_throw_error(napi_env e, const char *code, const char *msg) {
  napi_value err;
  make_error(e, code, msg, &err);
  return napi_throw(e, err);
}

napi_status napi_throw_type_error(napi_env e, const char *code, const char *m) {
  return napi_throw_error(e, code, m);
}

napi_status napi_throw_range_error(napi_env e, const char *code, const char *m) {
  return napi_throw_error(e, code, m);
}

napi_status napi_is_exception_pending(napi_env e, bool *r) {
  (void)e;
  *r = has_pending != 0;
  return napi_ok;
}

napi_status napi_get_and_clear_last_exception(napi_env e, napi_value *r) {
  (void)e;
  if (!has_pending) {
    *r = H(&undefined_v);
    return napi_ok;
  }
  napi_value out = borrow(&pending);
  has_pending = 0;
  return (*r = out), napi_ok;
}

napi_status napi_is_error(napi_env e, napi_value v, bool *r) {
  bool has = false;
  napi_has_named_property(e, v, "message", &has);
  *r = V(v)->tag == TS_NV_OBJECT && has;
  return napi_ok;
}

static const napi_extended_error_info last_error = {
  "", NULL, 0, napi_ok
};

napi_status napi_get_last_error_info(node_api_basic_env e,
                                     const napi_extended_error_info **r) {
  (void)e;
  *r = &last_error;
  return napi_ok;
}

// --------------------------------------------------------- handle scopes

// An addon's own scopes, which are the same mark this compiler's wrappers take.
// A handle is not a root against a collector here, so nesting one costs a load
// and closing one costs the walk over what it took.
napi_status napi_open_handle_scope(napi_env e, napi_handle_scope *r) {
  (void)e;
  *r = (napi_handle_scope)(intptr_t)ts_napi_scope_open();
  return napi_ok;
}

napi_status napi_close_handle_scope(napi_env e, napi_handle_scope s) {
  (void)e;
  ts_napi_scope_close((int64_t)(intptr_t)s);
  return napi_ok;
}

napi_status napi_open_escapable_handle_scope(napi_env e,
                                             napi_escapable_handle_scope *r) {
  (void)e;
  *r = (napi_escapable_handle_scope)(intptr_t)ts_napi_scope_open();
  return napi_ok;
}

napi_status napi_close_escapable_handle_scope(napi_env e,
                                              napi_escapable_handle_scope s) {
  (void)e;
  (void)s;
  // Deliberately not closed. What escaped is a cell inside the run this would
  // release, and finding it would mean walking the scope; leaving the handles
  // to the enclosing scope costs the cells and loses nothing.
  return napi_ok;
}

napi_status napi_escape_handle(napi_env e, napi_escapable_handle_scope s,
                               napi_value v, napi_value *r) {
  (void)e;
  (void)s;
  *r = v;
  return napi_ok;
}

// The version an addon asks for, which decides which of its own paths it takes.
napi_status napi_get_version(napi_env e, uint32_t *r) {
  (void)e;
  *r = 9;
  return napi_ok;
}

// An object's own keys, as the array node answers.
//
// The property list is built by prepending, so the walk is the reverse of
// insertion order and this puts it back: node answers an object's own string
// keys in the order they were added, and an addon that reads a record back
// this way would otherwise see it inside out.
napi_status napi_get_property_names(napi_env e, napi_value o, napi_value *r) {
  (void)e;
  if (!r) return napi_invalid_arg;
  if (!is_obj(V(o)->tag)) return napi_object_expected;
  TsNapiObj *obj = V(o)->p;
  int64_t n = 0;
  for (TsNapiProp *p = obj->props; p; p = p->next) n++;
  napi_value out = ts_napi_array((double)n);
  int64_t at = n;
  for (TsNapiProp *p = obj->props; p; p = p->next) {
    TsNapiVal *k = fresh();
    k->tag = TS_NV_STRING;
    k->owns = 1;
    k->p = ts_str_new_lit(p->key);
    ts_napi_set_index(out, --at, H(k));
  }
  // An array's own elements are its slots, and the addon reads them back with
  // `napi_get_element`; the length is what `napi_create_array` was given.
  *r = out;
  return napi_ok;
}

// --------------------------------------- dates, bigints and externals

napi_status napi_create_date(napi_env e, double time, napi_value *r) {
  (void)e;
  if (!r) return napi_invalid_arg;
  TsNapiVal *v = fresh();
  v->tag = TS_NV_DATE;
  v->num = time;
  *r = H(v);
  return napi_ok;
}

napi_status napi_get_date_value(napi_env e, napi_value x, double *r) {
  (void)e;
  if (V(x)->tag != TS_NV_DATE) return napi_date_expected;
  *r = V(x)->num;
  return napi_ok;
}

napi_status napi_is_date(napi_env e, napi_value x, bool *r) {
  (void)e;
  *r = V(x)->tag == TS_NV_DATE;
  return napi_ok;
}

static napi_value bigint_handle(TsBigInt *b) {
  TsNapiVal *v = fresh();
  v->tag = TS_NV_BIGINT;
  v->owns = 1;
  v->p = b;
  return H(v);
}

napi_status napi_create_bigint_int64(napi_env e, int64_t v, napi_value *r) {
  (void)e;
  if (!r) return napi_invalid_arg;
  *r = bigint_handle(ts_bigint_from_i64(v));
  return napi_ok;
}

napi_status napi_create_bigint_uint64(napi_env e, uint64_t v, napi_value *r) {
  (void)e;
  if (!r) return napi_invalid_arg;
  *r = bigint_handle(ts_bigint_from_u64((int64_t)v));
  return napi_ok;
}

napi_status napi_create_bigint_words(napi_env e, int sign_bit, size_t count,
                                     const uint64_t *words, napi_value *r) {
  (void)e;
  if (!r) return napi_invalid_arg;
  *r = bigint_handle(tsi_bigint_from_words(sign_bit, (int64_t)count, words));
  return napi_ok;
}

napi_status napi_get_value_bigint_int64(napi_env e, napi_value x, int64_t *r,
                                        bool *lossless) {
  (void)e;
  if (V(x)->tag != TS_NV_BIGINT) return napi_bigint_expected;
  TsBigInt *b = V(x)->p;
  int64_t got = ts_bigint_to_i64_wrap(b);
  if (r) *r = got;
  // Lossless where the value fits, which is what the caller uses to decide
  // whether to ask for the words instead.
  if (lossless) {
    int32_t neg = 0;
    int64_t n = 0;
    tsi_bigint_words(b, &neg, &n, NULL);
    *lossless = n <= 1 && (got < 0) == (neg != 0);
  }
  return napi_ok;
}

napi_status napi_get_value_bigint_uint64(napi_env e, napi_value x, uint64_t *r,
                                         bool *lossless) {
  (void)e;
  if (V(x)->tag != TS_NV_BIGINT) return napi_bigint_expected;
  TsBigInt *b = V(x)->p;
  if (r) *r = (uint64_t)ts_bigint_to_i64_wrap(b);
  if (lossless) {
    int32_t neg = 0;
    int64_t n = 0;
    tsi_bigint_words(b, &neg, &n, NULL);
    *lossless = n <= 1 && !neg;
  }
  return napi_ok;
}

napi_status napi_get_value_bigint_words(napi_env e, napi_value x, int *sign_bit,
                                        size_t *count, uint64_t *words) {
  (void)e;
  if (V(x)->tag != TS_NV_BIGINT) return napi_bigint_expected;
  int32_t neg = 0;
  int64_t n = 0;
  // node's protocol: the count alone where `words` is null, and the words
  // where it is not.
  tsi_bigint_words(V(x)->p, &neg, &n, words);
  if (sign_bit) *sign_bit = neg;
  if (count) *count = (size_t)n;
  return napi_ok;
}

// A pointer the addon owns, with the finalizer owed for it. The object header
// already carries both, which is what `napi_wrap` writes into; what makes this
// an external rather than an object is the tag, and `napi_typeof` reads it.
napi_status napi_create_external(napi_env e, void *data, napi_finalize fin,
                                 void *hint, napi_value *r) {
  (void)e;
  if (!r) return napi_invalid_arg;
  TsNapiVal *v = fresh();
  v->tag = TS_NV_EXTERNAL;
  v->owns = 1;
  TsNapiObj *o = obj_new();
  o->tag = TS_NV_EXTERNAL;
  TsNapiExtra *x = tsi_napi_extra(o);
  x->wrapped = data;
  x->wrap_finalize = fin;
  x->wrap_hint = hint;
  v->p = o;
  *r = H(v);
  return napi_ok;
}

napi_status napi_get_value_external(napi_env e, napi_value x, void **r) {
  (void)e;
  if (V(x)->tag != TS_NV_EXTERNAL) return napi_invalid_arg;
  TsNapiExtra *held = ((TsNapiObj *)V(x)->p)->extra;
  *r = held ? held->wrapped : NULL;
  return napi_ok;
}

// ------------------------------------------ what the other unit reads

// `runtime/napi_async.c` is the asynchronous half and a unit of its own,
// because it needs the loop and this file must not: a program that links an
// addon for its synchronous exports would otherwise link the scheduler with
// it. These are the pieces of the value model it reaches across for, and
// nothing else here is shared.

TsNapiVal *tsi_napi_fresh(void) { return fresh(); }
TsNapiObj *tsi_napi_obj_new(void) { return obj_new(); }
void tsi_napi_retain_into(TsNapiVal *dst, const TsNapiVal *src) {
  val_retain_into(dst, src);
}
void tsi_napi_release(TsNapiVal *v) { val_release(v); }

[[noreturn]] void tsi_napi_fail(int64_t mark, const char *msg) {
  fail(mark, msg);
}

// A handle's value on the heap, counted.
//
// A handle is a cell in a scope and a scope closes at the end of the call that
// opened it, while an addon settles a promise whenever it likes. So what the
// promise carries between the two is this: the value, with its payload's own
// count taken, released when the promise is.
void tsi_napi_member(void *obj, const char *name, napi_callback getter,
                     napi_callback method, void *data) {
  TsNapiProp *p = prop_set(V(obj)->p, name);
  if (p->value.owns) val_release(&p->value);
  memset(&p->value, 0, sizeof p->value);
  p->getter = getter;
  p->data = data;
  if (method) {
    napi_value m;
    napi_create_function(NULL, name, NAPI_AUTO_LENGTH, method, data, &m);
    val_retain_into(&p->value, V(m));
  }
}

TsNapiHeld *tsi_napi_hold(const TsNapiVal *src) {
  TsNapiHeld *h = ts_alloc((int64_t)sizeof *h);
  h->rc = 1;
  h->kind = TS_OBJ_NAPI_HELD;
  val_retain_into(&h->v, src);
  return h;
}

void tsi_napi_held_dup(TsNapiHeld *h) {
  if (h && h->rc != TS_RC_PERSISTENT) h->rc++;
}

void tsi_napi_held_drop(TsNapiHeld *h) {
  if (!h || h->rc == TS_RC_PERSISTENT) return;
  if (--h->rc > 0) return;
  val_release(&h->v);
  ts_free(h, (int64_t)sizeof *h);
}
