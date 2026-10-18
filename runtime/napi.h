// Node-API's ABI, written out rather than included.
//
// `js_native_api_types.h` belongs to whichever node happens to be installed,
// and this runtime is built with the compiler rather than against a node. The
// declarations below are the ABI a published addon was compiled against, so
// they are a contract this file states and not a dependency it takes: an
// enumerator out of order here is a wrong answer at run time and nothing would
// say so, which is why every one of them is copied in the order the standard
// fixes and why `napi_status` carries its full list rather than the three this
// runtime returns.
#ifndef TS_NAPI_H
#define TS_NAPI_H

#include <stddef.h>
#include <stdint.h>
#if __has_include(<uchar.h>)
#include <uchar.h>
#else
// Darwin's libc has no `<uchar.h>`; C11 defines the type as this.
typedef uint_least16_t char16_t;
#endif

typedef struct napi_env__ *napi_env;
typedef struct napi_env__ *node_api_basic_env;
typedef struct napi_value__ *napi_value;
typedef struct napi_ref__ *napi_ref;
typedef struct napi_handle_scope__ *napi_handle_scope;
typedef struct napi_escapable_handle_scope__ *napi_escapable_handle_scope;
typedef struct napi_callback_info__ *napi_callback_info;
typedef struct napi_deferred__ *napi_deferred;
typedef struct napi_threadsafe_function__ *napi_threadsafe_function;
typedef struct napi_async_work__ *napi_async_work;
typedef struct napi_async_context__ *napi_async_context;
typedef struct napi_callback_scope__ *napi_callback_scope;
typedef struct napi_async_cleanup_hook_handle__ *napi_async_cleanup_hook_handle;

typedef enum {
  napi_default = 0,
  napi_writable = 1 << 0,
  napi_enumerable = 1 << 1,
  napi_configurable = 1 << 2,
  napi_static = 1 << 10,
  napi_default_method = napi_writable | napi_configurable,
  napi_default_jsproperty = napi_writable | napi_enumerable | napi_configurable,
} napi_property_attributes;

typedef enum {
  napi_undefined,
  napi_null,
  napi_boolean,
  napi_number,
  napi_string,
  napi_symbol,
  napi_object,
  napi_function,
  napi_external,
  napi_bigint,
} napi_valuetype;

typedef enum {
  napi_ok,
  napi_invalid_arg,
  napi_object_expected,
  napi_string_expected,
  napi_name_expected,
  napi_function_expected,
  napi_number_expected,
  napi_boolean_expected,
  napi_array_expected,
  napi_generic_failure,
  napi_pending_exception,
  napi_cancelled,
  napi_escape_called_twice,
  napi_handle_scope_mismatch,
  napi_callback_scope_mismatch,
  napi_queue_full,
  napi_closing,
  napi_bigint_expected,
  napi_date_expected,
  napi_arraybuffer_expected,
  napi_detachable_arraybuffer_expected,
  napi_would_deadlock,
  napi_no_external_buffers_allowed,
  napi_cannot_run_js,
} napi_status;

typedef enum {
  napi_tsfn_release,
  napi_tsfn_abort,
} napi_threadsafe_function_release_mode;

typedef enum {
  napi_tsfn_nonblocking,
  napi_tsfn_blocking,
} napi_threadsafe_function_call_mode;

typedef napi_value (*napi_callback)(napi_env, napi_callback_info);
typedef void (*napi_finalize)(napi_env, void *data, void *hint);
typedef napi_value (*napi_addon_register_func)(napi_env, napi_value);
typedef void (*napi_cleanup_hook)(void *arg);
typedef napi_finalize node_api_basic_finalize;
typedef void (*node_api_noenv_finalize)(void *data, void *hint);
typedef void (*napi_async_execute_callback)(napi_env, void *data);
typedef void (*napi_async_complete_callback)(napi_env, napi_status, void *data);
typedef void (*napi_async_cleanup_hook)(napi_async_cleanup_hook_handle, void *);
// What the loop runs for one call through a threadsafe function, on the loop's
// own thread. `js_callback` is the function the addon registered and `data` is
// what the calling thread handed over.
typedef void (*napi_threadsafe_function_call_js)(napi_env env,
                                                 napi_value js_callback,
                                                 void *context, void *data);

typedef struct {
  const char *utf8name;
  napi_value name;
  napi_callback method;
  napi_callback getter;
  napi_callback setter;
  napi_value value;
  napi_property_attributes attributes;
  void *data;
} napi_property_descriptor;

typedef enum {
  napi_int8_array,
  napi_uint8_array,
  napi_uint8_clamped_array,
  napi_int16_array,
  napi_uint16_array,
  napi_int32_array,
  napi_uint32_array,
  napi_float32_array,
  napi_float64_array,
  napi_bigint64_array,
  napi_biguint64_array,
  napi_float16_array,
} napi_typedarray_type;

typedef enum {
  napi_key_include_prototypes,
  napi_key_own_only,
} napi_key_collection_mode;

typedef enum {
  napi_key_all_properties = 0,
  napi_key_writable = 1,
  napi_key_enumerable = 1 << 1,
  napi_key_configurable = 1 << 2,
  napi_key_skip_strings = 1 << 3,
  napi_key_skip_symbols = 1 << 4,
} napi_key_filter;

typedef enum {
  napi_key_keep_numbers,
  napi_key_numbers_to_strings,
} napi_key_conversion;

typedef struct {
  uint64_t lower;
  uint64_t upper;
} napi_type_tag;

typedef struct {
  uint32_t major;
  uint32_t minor;
  uint32_t patch;
  const char *release;
} napi_node_version;

typedef struct {
  const char *error_message;
  void *engine_reserved;
  uint32_t engine_error_code;
  napi_status error_code;
} napi_extended_error_info;

typedef struct napi_module {
  int nm_version;
  unsigned int nm_flags;
  const char *nm_filename;
  napi_addon_register_func nm_register_func;
  const char *nm_modname;
  void *nm_priv;
  void *reserved[4];
} napi_module;

// The two shapes of bytes that are not a typed array. Past the end of
// `napi_typedarray_type`, so one field answers for all three.
enum { TS_BYTES_BUFFER = 64, TS_BYTES_ARRAYBUFFER = 65 };

#define NAPI_AUTO_LENGTH SIZE_MAX

// `napi_fatal_error` never comes back, which is part of its ABI rather than a
// hint: node aborts the process there.
#define NAPI_NO_RETURN [[noreturn]]

// The loop handle `napi_get_uv_event_loop` answers. Named here so the
// declaration is complete: this compiler has no libuv, so nothing behind the
// name exists and no addon in the corpus asks for one.
struct uv_loop_s;

// ------------------------------------------------------- this side of it

// What a handle points at. One tag and one payload, in a cell a scope owns.
//
// A `napi_value` is a pointer to one of these and nothing else, so a handle is
// eight bytes and comparing two is comparing addresses, which is what
// `napi_strict_equals` needs for an object.
enum {
  TS_NV_UNDEFINED,
  TS_NV_NULL,
  TS_NV_BOOL,
  TS_NV_NUMBER,
  TS_NV_STRING,
  TS_NV_OBJECT,
  TS_NV_ARRAY,
  TS_NV_FUNCTION,
  TS_NV_EXTERNAL,
  TS_NV_SYMBOL,
  // A `Buffer`, a typed array or an `ArrayBuffer`, all of which are a
  // `TsArray` here: the payload is this runtime's from the moment it exists,
  // so bytes cross this boundary without being copied in either direction.
  // Which of the three, and at what width, is `aux`.
  TS_NV_BYTES,
  // A `Date`, which is the milliseconds in `num` and nothing counted: what a
  // program holds is a `TsDate` and what crosses is the one number inside it.
  TS_NV_DATE,
  // A `bigint`, whose payload is a counted `TsBigInt`. Node-API states a
  // magnitude as 64-bit words and this holds 32-bit limbs, so the conversion
  // is in `bigint.c` where the limbs are.
  TS_NV_BIGINT,
};

typedef struct TsNapiProp TsNapiProp;

typedef struct Ref Ref;

typedef struct TsNapiVal {
  // Narrow, and that is the whole of what makes this sixteen bytes rather than
  // twenty-four: three `int32_t` and a union aligned to eight is twelve bytes,
  // four of padding and eight of payload. A tag is one of thirteen and `owns`
  // is a bit, so neither needs a word.
  //
  // Measured both ways, and it is a trade rather than a win: a getter is 7 per
  // cent faster at sixteen bytes and an array 4.6, while a layout crossing
  // field by field is 7.5 per cent slower, which is the property record either
  // side of a size class. Two of three and the arena is smaller, so sixteen.
  int16_t tag;
  // Whether the payload is this scope's to release. A singleton and a value
  // read back out of an object are not.
  int16_t owns;
  // Which shape of bytes, for `TS_NV_BYTES`: one of `napi_typedarray_type`,
  // or one of the two below. Nothing else reads it.
  int32_t aux;
  union {
    double num;
    // A `TsString` for a string, a `TsArray` for bytes, and a `TsNapiObj` for
    // an object, an array and a function alike, all counted; a bare pointer
    // for an external.
    void *p;
  };
} TsNapiVal;

// What an addon holds a value by across scopes, which is a count and nothing
// else: there is no collector here, so what a reference buys is that the value
// outlives the scope it was made in.
//
// Except the one `napi_wrap` answers, which is node's weak reference. It stays
// weak because the addon is told to delete it from the finalizer, and a count
// holding the object up is a finalizer that never runs; it names its object
// without one and the object names it back, so whichever goes first blanks the
// other.
struct Ref {
  TsNapiVal v;
  uint32_t count;
  int32_t weak;
};

// An object on the addon's side of the boundary, which is a property list and
// not one of this compiler's layouts.
//
// Deliberately not a `Dict`. An addon builds its exports with string keys at
// run time and reads them back the same way, and a program reads a field the
// compiler placed; conflating the two would make every field access a lookup,
// which is the thing the layout exists to avoid. What crosses is converted
// where the crossing is written, and this never reaches a program.
typedef struct TsNapiObj {
  int32_t rc;
  int32_t kind;
  // Which `TS_NV_*` a handle onto this object should carry.
  //
  // On the object rather than only on the handle, because a program holds the
  // object across scopes and hands it back: `ts_napi_handle` used to write
  // `TS_NV_OBJECT` whatever it was, so an addon's array came back with no
  // elements and an external with no pointer.
  int32_t tag;
  TsNapiProp *props;
  // An array's slots, which are a vector rather than more properties. An
  // addon reads an array back a slot at a time and so does the conversion the
  // compiler emits, and a decimal key looked up in a list makes that walk
  // quadratic. `oxc-parser` answers arrays of thousands of nodes.
  struct TsNapiVal *elems;
  int64_t len, cap;
  // What a function is. A function is an object in JavaScript and
  // `napi_define_class` puts the prototype's members on the class value, so
  // the two cannot share storage: they did, and the prototype overwrote the
  // constructor.
  napi_callback cb;
  void *cb_data;
  // What only some objects have, behind one pointer rather than beside the
  // rest: a wrap, an external's finalizer, a promise, a closure to let go of,
  // a weak reference. Seven fields no ordinary object uses, and an ordinary
  // object is what a conversion allocates one of per crossing.
  struct TsNapiExtra *extra;
} TsNapiObj;

// The rare half of an object, allocated where one of these is first written.
typedef struct TsNapiExtra {
  // How to let go of `cb_data`, where it is a closure the program handed the
  // addon rather than a pointer the addon owns. Null for an addon's own
  // function, which is every one it made itself.
  void (*cb_drop)(void *);
  // What `napi_wrap` attached, and the finalizer owed for it.
  void *wrapped;
  napi_finalize wrap_finalize;
  void *wrap_hint;
  // What the asynchronous half attached: the promise behind
  // `napi_create_promise`, and how to let go of it.
  //
  // A pair of pointers rather than a tag of its own, so that releasing one
  // names no symbol of the scheduler's from `napi.c`. `napi_async.c` writes
  // both fields and that file only calls through them.
  void *async;
  void (*async_drop)(void *);
  // The one weak reference an object can have, which is what `napi_wrap`
  // optionally answers. Weak because the addon is told to delete it from the
  // finalizer, and a reference holding the object up is a finalizer that never
  // runs. Cleared from both ends: the object clears it on its way out, and
  // deleting it clears the object's pointer back.
  struct Ref *weak;
} TsNapiExtra;

// The rare half, made where it is not there yet.
TsNapiExtra *tsi_napi_extra(TsNapiObj *o);

struct TsNapiProp {
  char *key;
  TsNapiVal value;
  napi_callback getter, setter;
  void *data;
  TsNapiProp *next;
};

// A handle and the cell it names, which are the same pointer. Both units on
// this side of the boundary spell the cast this way.
#define V(h) ((TsNapiVal *)(h))
#define H(v) ((napi_value)(v))

// The scope a wrapper opens around one call, which is a mark into the handle
// arena. Closing it releases every handle taken since, in one walk.
int64_t ts_napi_scope_open(void);
void ts_napi_scope_close(int64_t mark);

// One addon's registration, run once before the program's first statement.
// `path` is the `.node` file the linker was handed: the image is already
// mapped, so what this does with it is take a handle and read the entry out of
// that image rather than out of whichever addon the loader saw first.
void *ts_napi_register(void *path, const char *name);
// One export off what that answered, by name, held for the life of the
// program: a wrapper resolves its own once and calls through it after.
void *ts_napi_export(void *exports, const char *name, int64_t mark);

// The conversions a wrapper is written out of. Each takes what this compiler
// holds and answers a handle in the open scope, or the other way about.
//
// The ones that can throw take the scope's mark and close it on the way out.
// A throw here is `_Unwind_RaiseException` and the wrapper's own close is on
// the path it no longer takes, so without this every failed conversion would
// leak the run of handles the call had taken.
void *ts_napi_from_number(double v);
void *ts_napi_from_bool(int32_t v);
void *ts_napi_from_string(void *s);
void *ts_napi_undefined(void);
// `null`, which is the other value that is not there and a member a union can
// name in its own right.
void *ts_napi_null(void);
// A value the addon answered that is none of the types a union names. There
// is no member to build, so this refuses and says what arrived.
[[noreturn]] void ts_napi_no_member(void *h, int64_t mark);
double ts_napi_to_number(void *h, int64_t mark);
int32_t ts_napi_to_bool(void *h, int64_t mark);
void *ts_napi_to_string(void *h, int64_t mark);

// The call itself: a handle for the function, the arguments already converted,
// and the answer. A pending exception becomes this compiler's own throw here,
// which is why the wrappers are seeded into `mir::unwinding_bodies`.
void *ts_napi_call(void *fn, int64_t argc, void **argv, int64_t mark);
// The same with a receiver, which is what a method on an addon's class is.
void *ts_napi_call_on(void *fn, void *self, int64_t argc, void **argv, int64_t mark);
// A property off a handle, which is a call wherever the addon declared an
// accessor and a lookup otherwise.
void *ts_napi_get(void *obj, const char *name, int64_t mark);
// The same, named by one of this compiler's strings rather than by a C one.
// A wrapper names a field with a constant the emitter wrote and a member read
// names it with the program's own string, which is a `TsString`.
void *ts_napi_get_of(void *obj, void *name, int64_t mark);
// An object to build one of the addon's arguments in, and one property on it.
// The compiler writes one `set` per field of the layout it is converting, in
// the layout's own order, because that is what it knows and the addon does
// not care what order they arrive in.
void *ts_napi_object(void);
void ts_napi_set(void *obj, const char *name, void *value);
// The same for an array, whose slots are named by index. The length is a
// `double` because that is what a `number` is here and the compiler has the
// count as one either side of the conversion.
void *ts_napi_array(double len);
void ts_napi_set_index(void *arr, int64_t at, void *value);
double ts_napi_array_len(void *arr, int64_t mark);
void *ts_napi_index(void *arr, int64_t at, int64_t mark);

// An addon's object as a value a program holds, which is the `TsNapiObj`
// itself: a handle is a cell in a scope and the scope closes at the end of the
// call, so what crosses out is the counted object under it.
void *ts_napi_take(void *h, int64_t mark);
// The other way, for a value going back in: a handle onto an object the
// program is holding, which takes a reference the scope gives back.
void *ts_napi_handle(void *obj);
void ts_napi_obj_dup(void *obj);
void ts_napi_obj_drop(void *obj);

// Bytes, which cross without a copy: what an addon is handed is this
// program's own `TsArray`, held by a count for as long as the handle lives,
// and what it answers was allocated here in the first place.
void *ts_napi_from_bytes(void *arr, int32_t kind);
void *ts_napi_to_bytes(void *h, int32_t kind, int64_t mark);
// A function of the program's, as one the addon can call.
//
// `thunk` is a `napi_callback` the emitter wrote for this signature, which is
// where the conversions live, and `closure` is what it calls. Node-API's own
// function carries a `void *` for exactly this, so what `node:ffi` needed a
// pool of thunks for is one function here and the data beside it.
//
// The closure is held by a count for as long as the addon may call it, which
// is as long as the handle's object lives: `ops` is how it is let go of.
void *ts_napi_from_fn(void *thunk, void *closure, const void *ops);
// What such a thunk reads back out of the call: the closure it was made with,
// and one argument, which is `undefined` past the end the way node's is.
void *ts_napi_cb_data(void *info);
void *ts_napi_cb_arg(void *info, int64_t at);
// A `Date` and a `bigint`, each of which has a type on this side already. A
// date crosses as the milliseconds it holds, which is what node's own
// `napi_create_date` takes; a bigint crosses by its count, the value being the
// same object on both sides.
void *ts_napi_from_date(void *d);
void *ts_napi_to_date(void *h, int64_t mark);
void *ts_napi_from_bigint(void *b);
void *ts_napi_to_bigint(void *h, int64_t mark);

// A record, `{ [k: string]: T }`, which is a `Map<string, T>` here and an
// object with those keys there. The conversion is a loop the compiler emits,
// exactly as an array's is, and these are the two ends it walks.
void ts_napi_set_of(void *obj, void *key, void *value);
double ts_napi_props(void *h, int64_t mark);
void *ts_napi_prop_key(void *h, int64_t at, int64_t mark);
void *ts_napi_prop_at(void *h, int64_t at, int64_t mark);
// The map's own end of the same walk. By index because the table keeps
// tombstones, so a dead slot answers no key and the emitted loop skips it.
int64_t ts_napi_dict_len(void *map);
void *ts_napi_dict_key(void *map, int64_t at);
void *ts_napi_dict_val(void *map, int64_t at);

// A class the addon defined, constructed: `new C(...)`.
void *ts_napi_construct(void *cls, int64_t argc, void **argv, int64_t mark);
// What a handle is, as this compiler's `typeof` would answer it.
int32_t ts_napi_typeof(void *h);

// ------------------------------------------------- the asynchronous half

// `runtime/napi_async.c` is a unit of its own because `LOOP` is a property of
// a unit and not of a helper: every `ts_` name a loop-owning unit defines is
// marked, and a program calling any of them drains the loop at the end of
// `main`, which roots the poller, the pool and every surface over them. A
// program that links an addon and awaits nothing is 105 KB and one that awaits
// its promise is 409, so the split is what lets the first not pay. The value
// model stays here, the promise goes there, and these are the pieces of the
// first the second reaches across for.
TsNapiVal *tsi_napi_fresh(void);
TsNapiObj *tsi_napi_obj_new(void);
void tsi_napi_retain_into(TsNapiVal *dst, const TsNapiVal *src);
void tsi_napi_release(TsNapiVal *v);
// The message an addon's error carries, which is what a rejection out of this
// boundary is built from and what a throw out of it already was.
void tsi_napi_message(const TsNapiVal *v, char *out, size_t room);
// A refusal of this side's own: closes the scope first, because the throw is
// `_Unwind_RaiseException` and the wrapper's own close is on the path it no
// longer takes.
[[noreturn]] void tsi_napi_fail(int64_t mark, const char *msg);
// A `TsNapiVal` on the heap, counted, which is what a promise carries between
// the addon settling it and the conversion reading it. The handle it was made
// from lives in a scope and the settle can be a turn of the loop later.
typedef struct TsNapiHeld {
  int32_t rc;
  int32_t kind;
  TsNapiVal v;
} TsNapiHeld;
// One accessor or one method on an object, which is what a shim built on this
// side needs and `ts_napi_set` cannot say: a value carries no getter and no
// callback. The same two fields `napi_define_properties` writes, without the
// descriptor array a caller on this side has no reason to build.
void tsi_napi_member(void *obj, const char *name, napi_callback getter,
                     napi_callback method, void *data);
TsNapiHeld *tsi_napi_hold(const TsNapiVal *src);
void tsi_napi_held_dup(TsNapiHeld *h);
void tsi_napi_held_drop(TsNapiHeld *h);

// An `AbortSignal` the addon can watch.
//
// Built rather than converted: there is no `napi_value` for one to convert
// from, because what a program holds is a `TsSignal` and what napi-rs reads
// off a signal is `aborted` and `addEventListener`. So this makes an object
// carrying the program's own signal with those on it.
void *ts_napi_from_signal(void *sig);

// The addon's promise, as the one the program holds.
//
// Two promises rather than one. What the addon settles with is a handle and
// what the program awaits is whatever its declaration said, so the conversion
// between them is the walk the compiler emitted and it can only run once the
// addon has settled: the inner promise carries the handle, this answers the
// outer, and the continuation between them is where the conversion goes.
//
// `conv` is that walk, entered in a scope of its own, and `ops` count what it
// answers.
void *ts_napi_promise(void *h, void *conv, const void *ops, int64_t mark);

#endif
