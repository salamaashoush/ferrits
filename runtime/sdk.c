// Public C/C++ Native Package SDK (`<ferrits.h>`): synchronous core.
//
// Deliberately kept free of event-loop / poller / threadpool references so a
// program linking a synchronous native package never pulls in `async.c`.
// Asynchronous SDK primitives live in `runtime/sdk_async.c`.

#include "include/ferrits.h"

#include "arraybuffer.h"
#include "collections.h"
#include "except.h"
#include "rt.h"
#include "text.h"

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// ------------------------------------------------------------------ Version

uint32_t ferrits_abi_version(void) { return FERRITS_ABI_VERSION; }

// ------------------------------------------------------------------ Strings

static TsString sdk_empty_str = {
    .rc = TS_RC_PERSISTENT,
    .kind = TS_STR_FLAT,
    .len = 0,
    .u16len = 0,
    .data = "",
};

static inline TsString *as_str(ferrits_str s) {
  return (TsString *)(void *)s;
}

static inline ferrits_str from_str(TsString *s) {
  return (ferrits_str)(void *)s;
}

ferrits_str_view ferrits_str_as_view(ferrits_str s) {
  TsString *ts = as_str(s);
  if (!ts || ts->len == 0) {
    return (ferrits_str_view){.ptr = "", .len = 0};
  }
  const char *d = tsi_bytes(ts);
  return (ferrits_str_view){.ptr = d, .len = (size_t)ts->len};
}

ferrits_str_view ferrits_str_as_utf8(ferrits_str s) {
  TsString *ts = as_str(s);
  if (!ts || ts->len == 0) {
    return (ferrits_str_view){.ptr = "", .len = 0};
  }
  const char *d = tsi_utf8(ts);
  return (ferrits_str_view){.ptr = d, .len = (size_t)ts->len};
}

const char *ferrits_str_cstr(ferrits_str s) {
  TsString *ts = as_str(s);
  if (!ts || ts->len == 0) return "";
  return tsi_cstr(ts);
}

// Non-mutating rope copy so `ferrits_cstr_acquire` never writes to a shared
// (`rc < 0`) `TsString` under `--tsan`.
__attribute__((noinline, cold))
static void sdk_copy_rope(const TsString *root, char *dst) {
  const TsString *stack[64];
  const TsString **sp = stack;
  size_t cap = 64;
  size_t top = 0;
  const TsString *cur = root;
  size_t off = 0;
  for (;;) {
    while (cur && !cur->data && cur->kind == TS_STR_ROPE) {
      if (top == cap) {
        size_t next_cap = cap * 2;
        const TsString **grown =
            (sp == stack) ? malloc(next_cap * sizeof(*grown))
                          : realloc(sp, next_cap * sizeof(*grown));
        if (!grown) {
          if (sp != stack) free(sp);
          tsi_throw_named("Error", "out of memory");
        }
        if (sp == stack) memcpy(grown, stack, top * sizeof(*grown));
        sp = grown;
        cap = next_cap;
      }
      sp[top++] = cur->right;
      cur = cur->left;
    }
    if (cur && cur->len > 0 && cur->data) {
      memcpy(dst + off, cur->data, (size_t)cur->len);
      off += (size_t)cur->len;
    }
    if (top == 0) break;
    cur = sp[--top];
  }
  if (sp != stack) free(sp);
}

__attribute__((noinline, cold))
static const char *sdk_cstr_acquire_slow(const TsString *ts, ferrits_cstr_buf *buf) {
  size_t len = (size_t)ts->len;
  char *dst;
  if (len < sizeof(buf->inline_)) {
    dst = buf->inline_;
    buf->owned_ = NULL;
  } else {
    dst = malloc(len + 1);
    if (!dst) tsi_throw_named("Error", "out of memory");
    buf->owned_ = dst;
  }
  if (ts->data) {
    memcpy(dst, ts->data, len);
  } else {
    sdk_copy_rope(ts, dst);
  }
  dst[len] = '\0';
  buf->ptr = dst;
  buf->len = len;
  return dst;
}

const char *ferrits_cstr_acquire(ferrits_str s, ferrits_cstr_buf *buf) {
  TsString *ts = as_str(s);
  if (!ts || ts->len == 0) {
    buf->ptr = "";
    buf->len = 0;
    buf->owned_ = NULL;
    return "";
  }
  const char *d = ts->data;
  if (FERRITS_LIKELY(d != NULL && d[ts->len] == '\0')) {
    buf->ptr = d;
    buf->len = (size_t)ts->len;
    buf->owned_ = NULL;
    return d;
  }
  return sdk_cstr_acquire_slow(ts, buf);
}

void ferrits_cstr_release(ferrits_cstr_buf *buf) {
  if (buf && buf->owned_) {
    free(buf->owned_);
    buf->owned_ = NULL;
  }
}

ferrits_str ferrits_str_new(const char *utf8, size_t len) {
  if (!utf8 || len == 0) return from_str(&sdk_empty_str);
  if (len == 1 && (unsigned char)utf8[0] < 128) {
    return from_str(&tsi_ascii_strs[(unsigned char)utf8[0]]);
  }
  int64_t u16 = tsi_utf8_measure(utf8, len);
  if (FERRITS_LIKELY(u16 >= 0)) {
    if (len < TS_NUM_BUF) {
      char *buf = NULL;
      TsString *s = tsi_str_inline(&buf);
      memcpy(buf, utf8, len);
      buf[len] = '\0';
      s->len = (int64_t)len;
      s->u16len = u16;
      return from_str(s);
    }
    char *copy = tsi_bump_k(len + 1, TS_K_STR_DATA);
    memcpy(copy, utf8, len);
    copy[len] = '\0';
    return from_str(tsi_str_known(copy, (int64_t)len, u16));
  }
  size_t out_n = 0;
  int64_t out_u16 = 0;
  char *repaired = tsi_utf8_repair(utf8, len, &out_n, &out_u16);
  return from_str(tsi_str_known(repaired, (int64_t)out_n, out_u16));
}

ferrits_str ferrits_str_from_cstr(const char *cstr) {
  if (!cstr || cstr[0] == '\0') return from_str(&sdk_empty_str);
  return ferrits_str_new(cstr, strlen(cstr));
}

ferrits_str ferrits_str_from_owned_cstr(char *cstr, void (*free_fn)(void *)) {
  if (!cstr) return from_str(&sdk_empty_str);
  ferrits_str out = ferrits_str_from_cstr(cstr);
  if (free_fn) free_fn(cstr);
  return out;
}

void ferrits_str_retain(ferrits_str s) {
  if (s) ts_str_dup(as_str(s));
}

void ferrits_str_release(ferrits_str s) {
  if (s) ts_str_drop(as_str(s));
}

// ---------------------------------------------------- TypedArrays & Buffers

static inline TsArray *as_arr(struct ferrits_array_s *a) {
  return (TsArray *)(void *)a;
}

static inline struct ferrits_array_s *from_arr(TsArray *a) {
  return (struct ferrits_array_s *)(void *)a;
}

#define SDK_IMPL_TYPED_ARRAY(PREFIX, T)                                        \
  ferrits_##PREFIX##_slice ferrits_##PREFIX##_array_slice(                       \
      ferrits_##PREFIX##_array a) {                                             \
    TsArray *ta = as_arr(a);                                                   \
    if (!ta || ta->len <= 0) {                                                 \
      return (ferrits_##PREFIX##_slice){.ptr = NULL, .len = 0};                 \
    }                                                                          \
    return (ferrits_##PREFIX##_slice){                                          \
        .ptr = (T *)(void *)ta->data, .len = (size_t)ta->len};                 \
  }                                                                            \
  ferrits_##PREFIX##_array ferrits_##PREFIX##_array_alloc(size_t len,            \
                                                        T **out) {             \
    TsArray *ta = ts_array_new((int64_t)sizeof(T), (int64_t)len, NULL);        \
    if (out) *out = len > 0 ? (T *)(void *)ta->data : NULL;                    \
    return from_arr(ta);                                                       \
  }                                                                            \
  ferrits_##PREFIX##_array ferrits_##PREFIX##_array_alloc_uninit(size_t len,     \
                                                               T **out) {      \
    TsArray *ta = tsi_array_uninit((int64_t)sizeof(T), (int64_t)len, NULL);    \
    if (out) *out = len > 0 ? (T *)(void *)ta->data : NULL;                    \
    return from_arr(ta);                                                       \
  }                                                                            \
  ferrits_##PREFIX##_array ferrits_##PREFIX##_array_copy(const T *src,           \
                                                       size_t len) {           \
    TsArray *ta = tsi_array_uninit((int64_t)sizeof(T), (int64_t)len, NULL);    \
    if (len > 0 && src) memcpy(ta->data, src, len * sizeof(T));                \
    return from_arr(ta);                                                       \
  }

SDK_IMPL_TYPED_ARRAY(u8, uint8_t)
SDK_IMPL_TYPED_ARRAY(i8, int8_t)
SDK_IMPL_TYPED_ARRAY(u16, uint16_t)
SDK_IMPL_TYPED_ARRAY(i16, int16_t)
SDK_IMPL_TYPED_ARRAY(u32, uint32_t)
SDK_IMPL_TYPED_ARRAY(i32, int32_t)
SDK_IMPL_TYPED_ARRAY(u64, uint64_t)
SDK_IMPL_TYPED_ARRAY(i64, int64_t)
SDK_IMPL_TYPED_ARRAY(f32, float)
SDK_IMPL_TYPED_ARRAY(f64, double)
#undef SDK_IMPL_TYPED_ARRAY

ferrits_u8_slice ferrits_arraybuffer_slice(ferrits_arraybuffer buf) {
  TsBuffer *b = (TsBuffer *)(void *)buf;
  if (!b || b->detached || b->len <= 0) {
    return (ferrits_u8_slice){.ptr = NULL, .len = 0};
  }
  return (ferrits_u8_slice){.ptr = (uint8_t *)(void *)b->data, .len = (size_t)b->len};
}

ferrits_arraybuffer ferrits_arraybuffer_alloc(size_t byte_len, uint8_t **out) {
  TsBuffer *b = ts_buffer_new((double)byte_len, 0.0, 0);
  if (out) *out = (byte_len > 0 && b->data) ? (uint8_t *)(void *)b->data : NULL;
  return (ferrits_arraybuffer)(void *)b;
}

ferrits_arraybuffer ferrits_arraybuffer_copy(const void *src, size_t byte_len) {
  TsBuffer *b = tsi_buffer_of(src, (int64_t)byte_len);
  return (ferrits_arraybuffer)(void *)b;
}

ferrits_arraybuffer ferrits_arraybuffer_external(void *data, size_t byte_len,
                                               void (*finalize)(void *ctx),
                                               void *ctx) {
  TsBuffer *b = tsi_buffer_external(data, (int64_t)byte_len, finalize, ctx, NULL);
  return (ferrits_arraybuffer)(void *)b;
}

ferrits_u8_array ferrits_u8_array_from_buffer(ferrits_arraybuffer buf,
                                            size_t byte_offset, size_t len) {
  TsBuffer *b = (TsBuffer *)(void *)buf;
  if (!b || b->detached || byte_offset > (size_t)b->len ||
      len > (size_t)b->len - byte_offset) {
    tsi_throw_named("RangeError", "buffer view out of range");
  }
  TsArray *a = tsi_buffer_view_at(b, 1, (int64_t)byte_offset, (int64_t)len, 0);
  return from_arr(a);
}

void ferrits_array_retain(struct ferrits_array_s *a) {
  if (a) ts_array_dup(as_arr(a));
}

void ferrits_array_release(struct ferrits_array_s *a) {
  if (a) ts_array_drop(as_arr(a));
}

void ferrits_arraybuffer_retain(ferrits_arraybuffer b) {
  if (b) ts_buffer_dup((TsBuffer *)(void *)b);
}

void ferrits_arraybuffer_release(ferrits_arraybuffer b) {
  if (b) ts_buffer_drop((TsBuffer *)(void *)b);
}

// ----------------------------------------------------- JS Arrays (In / Out)

size_t ferrits_str_array_len(ferrits_str_array a) {
  TsArray *ta = as_arr(a);
  return (ta && ta->len > 0) ? (size_t)ta->len : 0;
}

ferrits_str ferrits_str_array_get(ferrits_str_array a, size_t index) {
  TsArray *ta = as_arr(a);
  if (!ta || index >= (size_t)ta->len) {
    tsi_throw_named("RangeError", "string array index out of bounds");
  }
  TsString *elem = NULL;
  memcpy(&elem, ta->data + index * sizeof(TsString *), sizeof(elem));
  return from_str(elem);
}

ferrits_str_array ferrits_str_array_new(size_t reserve_cap) {
  TsArray *ta = ts_array_new((int64_t)sizeof(TsString *), 0, &ts_elem_str);
  if (reserve_cap > 0) tsi_array_reserve(ta, (int64_t)reserve_cap);
  return from_arr(ta);
}

void ferrits_str_array_push_owned(ferrits_str_array a, ferrits_str s) {
  TsArray *ta = as_arr(a);
  if (!ta) tsi_throw_named("TypeError", "null string array");
  TsString *elem = s ? as_str(s) : &sdk_empty_str;
  void *slot = ts_array_push_slot(ta);
  memcpy(slot, &elem, sizeof(elem));
}

void ferrits_str_array_push_utf8(ferrits_str_array a, const char *s, size_t len) {
  ferrits_str_array_push_owned(a, ferrits_str_new(s, len));
}

void ferrits_str_array_push_cstr(ferrits_str_array a, const char *cstr) {
  ferrits_str_array_push_owned(a, ferrits_str_from_cstr(cstr));
}

size_t ferrits_num_array_len(ferrits_num_array a) {
  TsArray *ta = as_arr(a);
  return (ta && ta->len > 0) ? (size_t)ta->len : 0;
}

double ferrits_num_array_get(ferrits_num_array a, size_t index) {
  TsArray *ta = as_arr(a);
  if (!ta || index >= (size_t)ta->len) {
    tsi_throw_named("RangeError", "number array index out of bounds");
  }
  double val = 0.0;
  memcpy(&val, ta->data + index * sizeof(double), sizeof(val));
  return val;
}

ferrits_num_array ferrits_num_array_new(size_t reserve_cap) {
  TsArray *ta = ts_array_new((int64_t)sizeof(double), 0, &ts_elem_f64);
  if (reserve_cap > 0) tsi_array_reserve(ta, (int64_t)reserve_cap);
  return from_arr(ta);
}

ferrits_num_array ferrits_num_array_alloc(size_t len, double **out) {
  TsArray *ta = ts_array_new((int64_t)sizeof(double), (int64_t)len, &ts_elem_f64);
  if (out) *out = len > 0 ? (double *)(void *)ta->data : NULL;
  return from_arr(ta);
}

void ferrits_num_array_push(ferrits_num_array a, double value) {
  TsArray *ta = as_arr(a);
  if (!ta) tsi_throw_named("TypeError", "null number array");
  void *slot = ts_array_push_slot(ta);
  memcpy(slot, &value, sizeof(value));
}

// ------------------------------------------------------------------- Errors

__attribute__((cold))
FERRITS_NORETURN void ferrits_throw_error(const char *msg) {
  tsi_throw_message(msg ? msg : "");
}

__attribute__((cold))
FERRITS_NORETURN void ferrits_throw_type_error(const char *msg) {
  tsi_throw_named("TypeError", msg ? msg : "");
}

__attribute__((cold))
FERRITS_NORETURN void ferrits_throw_range_error(const char *msg) {
  tsi_throw_named("RangeError", msg ? msg : "");
}

__attribute__((cold))
FERRITS_NORETURN void ferrits_throw_named(const char *name, const char *msg) {
  tsi_throw_named(name ? name : "Error", msg ? msg : "");
}

__attribute__((cold))
FERRITS_NORETURN void ferrits_throw_errorf(const char *fmt, ...) {
  if (!fmt) tsi_throw_message("");
  char buf[512];
  va_list ap;
  va_start(ap, fmt);
  vsnprintf(buf, sizeof(buf), fmt, ap);
  va_end(ap);
  tsi_throw_message(buf);
}

void ferrits_protect(void (*body)(void *ctx), void (*cleanup)(void *ctx), void *ctx) {
  tsi_protected(body, cleanup, ctx);
}

// ------------------------------------------------ Opaque Native Handles/RC

typedef struct TsExternal {
  int32_t rc;
  int32_t kind;
  const ferrits_type_tag *tag;
  void *ptr;
  ferrits_finalizer finalize;
  void *hint;
  uint64_t alloc_bytes;
} TsExternal;

static_assert(sizeof(TsExternal) % 8 == 0, "TsExternal inline payload must be 8-byte aligned");

static inline TsExternal *as_ext(ferrits_ext h) {
  return (TsExternal *)(void *)h;
}

static void sdk_ext_dup(TsExternal *e) {
  if (!e) return;
#ifdef TS_RC_CHECK
  if ((e->kind & TS_KIND_MASK) != TS_OBJ_EXTERNAL) rc_fail("dup of invalid external handle", e);
#endif
  tsi_rc_dup(&e->rc);
}

static void sdk_ext_drop(TsExternal *e) {
  if (!e) return;
#ifdef TS_RC_CHECK
  if ((e->kind & TS_KIND_MASK) != TS_OBJ_EXTERNAL) rc_fail("drop of invalid external handle", e);
#endif
  if (!tsi_rc_release(&e->rc)) return;
  ferrits_finalizer fin = e->finalize;
  void *ptr = e->ptr;
  void *hint = e->hint;
  size_t sz = e->alloc_bytes;
  e->finalize = NULL;
  e->ptr = NULL;
  if (fin && ptr) fin(ptr, hint);
#ifdef TS_RC_CHECK
  memset(e, TS_POISON, sz);
#endif
  tsi_bump_free(e, sz);
}

// Element ops for promises and compiler-counted `Ty::NativeHandle` values.
void ts_ext_dup(void *e) { sdk_ext_dup((TsExternal *)e); }
void ts_ext_drop(void *e) { sdk_ext_drop((TsExternal *)e); }
TS_ELEM_OPS(ts_elem_ext, TsExternal, sdk_ext_dup, sdk_ext_drop);

ferrits_ext ferrits_ext_new(void *ptr, const ferrits_type_tag *tag,
                          ferrits_finalizer finalize, void *hint) {
  TsExternal *e = tsi_bump_k(sizeof(TsExternal), TS_K_MISC);
  e->rc = 1;
  e->kind = TS_OBJ_EXTERNAL;
  e->tag = tag;
  e->ptr = ptr;
  e->finalize = finalize;
  e->hint = hint;
  e->alloc_bytes = sizeof(TsExternal);
  return (ferrits_ext)(void *)e;
}

ferrits_ext ferrits_ext_alloc(size_t bytes, const ferrits_type_tag *tag,
                            ferrits_finalizer finalize, void *hint, void **out_ptr) {
  size_t total = sizeof(TsExternal) + bytes;
  TsExternal *e = tsi_bump_k(total, TS_K_MISC);
  e->rc = 1;
  e->kind = TS_OBJ_EXTERNAL;
  e->tag = tag;
  e->ptr = bytes > 0 ? (void *)((char *)e + sizeof(TsExternal)) : NULL;
  e->finalize = finalize;
  e->hint = hint;
  e->alloc_bytes = total;
  if (out_ptr) *out_ptr = e->ptr;
  return (ferrits_ext)(void *)e;
}

void *ferrits_ext_get(ferrits_ext h, const ferrits_type_tag *expected_tag) {
  TsExternal *e = as_ext(h);
  if (!e) return NULL;
#ifdef TS_RC_CHECK
  if ((e->kind & TS_KIND_MASK) != TS_OBJ_EXTERNAL) rc_fail("use of invalid external handle", e);
#endif
  if (expected_tag && e->tag != expected_tag) {
    ferrits_throw_errorf("TypeError: expected native handle '%s', got '%s'",
                        expected_tag->name ? expected_tag->name : "unknown",
                        (e->tag && e->tag->name) ? e->tag->name : "unknown");
  }
  return e->ptr;
}

void *ferrits_ext_detach(ferrits_ext h, const ferrits_type_tag *expected_tag) {
  TsExternal *e = as_ext(h);
  if (!e) return NULL;
#ifdef TS_RC_CHECK
  if ((e->kind & TS_KIND_MASK) != TS_OBJ_EXTERNAL) rc_fail("detach of invalid external handle", e);
#endif
  if (expected_tag && e->tag != expected_tag) {
    ferrits_throw_errorf("TypeError: expected native handle '%s', got '%s'",
                        expected_tag->name ? expected_tag->name : "unknown",
                        (e->tag && e->tag->name) ? e->tag->name : "unknown");
  }
  void *ptr = e->ptr;
  e->ptr = NULL;
  e->finalize = NULL;
  return ptr;
}

void ferrits_ext_retain(ferrits_ext h) { sdk_ext_dup(as_ext(h)); }
void ferrits_ext_release(ferrits_ext h) { sdk_ext_drop(as_ext(h)); }

// Compiler-emitted bridges for `raw_ptr` (`bigint | null` <-> `void *`) so
// both 32-bit (`wasm32`) and 64-bit targets handle `tsi_null` without branching
// in MIR.
extern int64_t ts_bigint_to_i64_wrap(void *b);
extern void *ts_bigint_from_u64(uint64_t v);

void *tsi_sdk_ptr_in(void *v) {
  if (!v || v == tsi_null) return NULL;
  return (void *)(uintptr_t)(uint64_t)ts_bigint_to_i64_wrap(v);
}

void *tsi_sdk_ptr_out(void *p) {
  if (!p) return tsi_null;
  return ts_bigint_from_u64((uint64_t)(uintptr_t)p);
}
