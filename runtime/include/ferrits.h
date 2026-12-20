/* ferrits.h — Public C/C++ Native Package SDK for ferrits
 *
 * Compatible with C11, C23, and C++17+. Exposes zero internal runtime layouts.
 * Managed runtime objects cross the ABI as opaque handles; buffers and strings
 * cross as borrowed slices or zero-copy views.
 */
#ifndef FERRITS_H
#define FERRITS_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#define FERRITS_ABI_VERSION 1u

#if defined(__cplusplus)
  #define FERRITS_EXTERN_C_BEGIN extern "C" {
  #define FERRITS_EXTERN_C_END   }
  #define FERRITS_NORETURN       [[noreturn]]
#elif defined(__STDC_VERSION__) && __STDC_VERSION__ >= 202311L
  #define FERRITS_EXTERN_C_BEGIN
  #define FERRITS_EXTERN_C_END
  #define FERRITS_NORETURN       [[noreturn]]
#else
  #define FERRITS_EXTERN_C_BEGIN
  #define FERRITS_EXTERN_C_END
  #define FERRITS_NORETURN       _Noreturn
#endif

#if defined(__GNUC__) || defined(__clang__)
  #define FERRITS_LIKELY(x)    __builtin_expect(!!(x), 1)
  #define FERRITS_UNLIKELY(x)  __builtin_expect(!!(x), 0)
  #define FERRITS_PRINTF(f, a) __attribute__((format(printf, f, a)))
#else
  #define FERRITS_LIKELY(x)    (x)
  #define FERRITS_UNLIKELY(x)  (x)
  #define FERRITS_PRINTF(f, a)
#endif

FERRITS_EXTERN_C_BEGIN

/* ------------------------------------------------------------------ Version */

uint32_t ferrits_abi_version(void);

/* ------------------------------------------------------------- Opaque Types */

typedef struct ferrits_str_s        *ferrits_str;
typedef struct ferrits_array_s      *ferrits_u8_array;
typedef struct ferrits_array_s      *ferrits_i8_array;
typedef struct ferrits_array_s      *ferrits_u16_array;
typedef struct ferrits_array_s      *ferrits_i16_array;
typedef struct ferrits_array_s      *ferrits_u32_array;
typedef struct ferrits_array_s      *ferrits_i32_array;
typedef struct ferrits_array_s      *ferrits_u64_array;
typedef struct ferrits_array_s      *ferrits_i64_array;
typedef struct ferrits_array_s      *ferrits_f32_array;
typedef struct ferrits_array_s      *ferrits_f64_array;
typedef struct ferrits_array_s      *ferrits_str_array;
typedef struct ferrits_array_s      *ferrits_num_array;
typedef struct ferrits_buffer_s     *ferrits_arraybuffer;
typedef struct ferrits_ext_s        *ferrits_ext;
typedef struct ferrits_promise_s    *ferrits_promise;
typedef struct ferrits_deferred_s    ferrits_deferred;
typedef struct ferrits_loop_s        ferrits_loop;
typedef struct ferrits_async_s       ferrits_async;
typedef struct ferrits_loop_source_s ferrits_loop_source;

/* --------------------------------------------------------- Borrowed Slices */

/* When len == 0, ptr is NULL (except ferrits_str_view where ptr is ""). */
typedef struct { const char *ptr; size_t len; } ferrits_str_view;
typedef struct { uint8_t    *ptr; size_t len; } ferrits_u8_slice;
typedef struct { int8_t     *ptr; size_t len; } ferrits_i8_slice;
typedef struct { uint16_t   *ptr; size_t len; } ferrits_u16_slice;
typedef struct { int16_t    *ptr; size_t len; } ferrits_i16_slice;
typedef struct { uint32_t   *ptr; size_t len; } ferrits_u32_slice;
typedef struct { int32_t    *ptr; size_t len; } ferrits_i32_slice;
typedef struct { uint64_t   *ptr; size_t len; } ferrits_u64_slice;
typedef struct { int64_t    *ptr; size_t len; } ferrits_i64_slice;
typedef struct { float      *ptr; size_t len; } ferrits_f32_slice;
typedef struct { double     *ptr; size_t len; } ferrits_f64_slice;

/* UBSan-safe memcpy (C forbids memcpy(dst, NULL, 0)). */
static inline void ferrits_memcpy(void *dst, const void *src, size_t n) {
  if (n > 0) memcpy(dst, src, n);
}

/* ------------------------------------------------------------------ Strings */

/* Borrowed string inspection (valid for duration of the native call). */
ferrits_str_view ferrits_str_as_view(ferrits_str s);
ferrits_str_view ferrits_str_as_utf8(ferrits_str s);
const char     *ferrits_str_cstr(ferrits_str s);

/* Thread-safe / read-only NUL-terminated view with a 256-byte stack fast path. */
typedef struct {
  const char *ptr;
  size_t      len;
  char       *owned_;
  char        inline_[256];
} ferrits_cstr_buf;

const char *ferrits_cstr_acquire(ferrits_str s, ferrits_cstr_buf *buf);
void        ferrits_cstr_release(ferrits_cstr_buf *buf);

/* Owned string creation (returned to TS or held via retain/release). */
ferrits_str ferrits_str_new(const char *utf8, size_t len);
ferrits_str ferrits_str_from_cstr(const char *cstr);
ferrits_str ferrits_str_from_owned_cstr(char *cstr, void (*free_fn)(void *));
void       ferrits_str_retain(ferrits_str s);
void       ferrits_str_release(ferrits_str s);

/* ---------------------------------------------------- TypedArrays & Buffers */

ferrits_u8_slice  ferrits_u8_array_slice(ferrits_u8_array a);
ferrits_i8_slice  ferrits_i8_array_slice(ferrits_i8_array a);
ferrits_u16_slice ferrits_u16_array_slice(ferrits_u16_array a);
ferrits_i16_slice ferrits_i16_array_slice(ferrits_i16_array a);
ferrits_u32_slice ferrits_u32_array_slice(ferrits_u32_array a);
ferrits_i32_slice ferrits_i32_array_slice(ferrits_i32_array a);
ferrits_u64_slice ferrits_u64_array_slice(ferrits_u64_array a);
ferrits_i64_slice ferrits_i64_array_slice(ferrits_i64_array a);
ferrits_f32_slice ferrits_f32_array_slice(ferrits_f32_array a);
ferrits_f64_slice ferrits_f64_array_slice(ferrits_f64_array a);

#define FERRITS_DECL_TYPED_ARRAY(PREFIX, T)                                     \
  ferrits_##PREFIX##_array ferrits_##PREFIX##_array_alloc(size_t len, T **out);  \
  ferrits_##PREFIX##_array ferrits_##PREFIX##_array_alloc_uninit(size_t len,     \
                                                               T **out);       \
  ferrits_##PREFIX##_array ferrits_##PREFIX##_array_copy(const T *src,           \
                                                       size_t len);

FERRITS_DECL_TYPED_ARRAY(u8,  uint8_t)
FERRITS_DECL_TYPED_ARRAY(i8,  int8_t)
FERRITS_DECL_TYPED_ARRAY(u16, uint16_t)
FERRITS_DECL_TYPED_ARRAY(i16, int16_t)
FERRITS_DECL_TYPED_ARRAY(u32, uint32_t)
FERRITS_DECL_TYPED_ARRAY(i32, int32_t)
FERRITS_DECL_TYPED_ARRAY(u64, uint64_t)
FERRITS_DECL_TYPED_ARRAY(i64, int64_t)
FERRITS_DECL_TYPED_ARRAY(f32, float)
FERRITS_DECL_TYPED_ARRAY(f64, double)
#undef FERRITS_DECL_TYPED_ARRAY

ferrits_u8_slice    ferrits_arraybuffer_slice(ferrits_arraybuffer buf);
ferrits_arraybuffer ferrits_arraybuffer_alloc(size_t byte_len, uint8_t **out);
ferrits_arraybuffer ferrits_arraybuffer_copy(const void *src, size_t byte_len);
ferrits_arraybuffer ferrits_arraybuffer_external(void *data, size_t byte_len,
                                               void (*finalize)(void *ctx),
                                               void *ctx);
ferrits_u8_array    ferrits_u8_array_from_buffer(ferrits_arraybuffer buf,
                                               size_t byte_offset, size_t len);
void               ferrits_array_retain(struct ferrits_array_s *a);
void               ferrits_array_release(struct ferrits_array_s *a);
void               ferrits_arraybuffer_retain(ferrits_arraybuffer b);
void               ferrits_arraybuffer_release(ferrits_arraybuffer b);

/* ----------------------------------------------------- JS Arrays (In / Out) */

size_t           ferrits_str_array_len(ferrits_str_array a);
ferrits_str       ferrits_str_array_get(ferrits_str_array a, size_t index);
ferrits_str_array ferrits_str_array_new(size_t reserve_cap);
void             ferrits_str_array_push_utf8(ferrits_str_array a, const char *s, size_t len);
void             ferrits_str_array_push_cstr(ferrits_str_array a, const char *cstr);
void             ferrits_str_array_push_owned(ferrits_str_array a, ferrits_str s);

size_t           ferrits_num_array_len(ferrits_num_array a);
double           ferrits_num_array_get(ferrits_num_array a, size_t index);
ferrits_num_array ferrits_num_array_new(size_t reserve_cap);
ferrits_num_array ferrits_num_array_alloc(size_t len, double **out);
void             ferrits_num_array_push(ferrits_num_array a, double value);

/* ------------------------------------------------------------------- Errors */

FERRITS_NORETURN void ferrits_throw_error(const char *msg);
FERRITS_NORETURN void ferrits_throw_type_error(const char *msg);
FERRITS_NORETURN void ferrits_throw_range_error(const char *msg);
FERRITS_NORETURN void ferrits_throw_named(const char *name, const char *msg);
FERRITS_NORETURN void ferrits_throw_errorf(const char *fmt, ...) FERRITS_PRINTF(1, 2);

/* Native- and Wasm-safe unwind guard (uses ferrits's own personality). */
void ferrits_protect(void (*body)(void *ctx), void (*cleanup)(void *ctx), void *ctx);

/* ------------------------------------------------ Opaque Native Handles/RC */

typedef struct { const char *name; } ferrits_type_tag;
typedef void (*ferrits_finalizer)(void *ptr, void *hint);

ferrits_ext ferrits_ext_new(void *ptr, const ferrits_type_tag *tag,
                          ferrits_finalizer finalize, void *hint);
ferrits_ext ferrits_ext_alloc(size_t bytes, const ferrits_type_tag *tag,
                            ferrits_finalizer finalize, void *hint, void **out_ptr);
void      *ferrits_ext_get(ferrits_ext h, const ferrits_type_tag *expected_tag);
void      *ferrits_ext_detach(ferrits_ext h, const ferrits_type_tag *expected_tag);
void       ferrits_ext_retain(ferrits_ext h);
void       ferrits_ext_release(ferrits_ext h);

/* ---------------------------------------------------- Event Loop & Threads */

ferrits_loop *ferrits_loop_current(void);
void         ferrits_loop_ref(ferrits_loop *loop);
void         ferrits_loop_unref(ferrits_loop *loop);
int          ferrits_loop_post(ferrits_loop *loop, void (*on_loop)(void *ctx), void *ctx);

/* Zero-alloc coalescing cross-thread notifier (safe on real-time threads). */
ferrits_async *ferrits_async_new(ferrits_loop *loop, void (*on_loop)(void *ctx), void *ctx);
void          ferrits_async_send(ferrits_async *a);
void          ferrits_async_ref(ferrits_async *a);
void          ferrits_async_unref(ferrits_async *a);
void          ferrits_async_close(ferrits_async *a, void (*on_closed)(void *ctx));

/* Built-in threadpool offload (gracefully degrades on single-threaded WASI). */
int ferrits_work_submit(void (*work)(void *ctx), void (*done)(void *ctx), void *ctx);

/* Promises settled from C (loop thread only). */
typedef enum {
  FERRITS_PROMISE_VOID   = 0,
  FERRITS_PROMISE_F64    = 1,
  FERRITS_PROMISE_I64    = 2,
  FERRITS_PROMISE_STR    = 3,
  FERRITS_PROMISE_ARRAY  = 4,
  FERRITS_PROMISE_BUFFER = 5,
  FERRITS_PROMISE_EXT    = 6
} ferrits_promise_kind;

ferrits_deferred *ferrits_promise_new(ferrits_promise *out_promise, ferrits_promise_kind kind);
void ferrits_deferred_resolve_void(ferrits_deferred *d);
void ferrits_deferred_resolve_f64(ferrits_deferred *d, double v);
void ferrits_deferred_resolve_i64(ferrits_deferred *d, int64_t v);
void ferrits_deferred_resolve_str(ferrits_deferred *d, ferrits_str owned_s);
void ferrits_deferred_resolve_array(ferrits_deferred *d, struct ferrits_array_s *owned_a);
void ferrits_deferred_resolve_buffer(ferrits_deferred *d, ferrits_arraybuffer owned_b);
void ferrits_deferred_resolve_ext(ferrits_deferred *d, ferrits_ext owned_e);
void ferrits_deferred_reject(ferrits_deferred *d, const char *name, const char *msg);

/* Frame pacing & custom loop sources. */
void                ferrits_loop_pump(double max_ms);
ferrits_promise      ferrits_loop_frame_gap(double ms);
ferrits_loop_source *ferrits_loop_source_new(double (*poll)(void *ctx),
                                           void (*drop)(void *ctx), void *ctx);
void                ferrits_loop_source_remove(ferrits_loop_source *s);
void                ferrits_loop_source_ref(ferrits_loop_source *s, bool on);
void                ferrits_loop_source_schedule(ferrits_loop_source *s, double delay_ms);
double              ferrits_now_ms(void);

FERRITS_EXTERN_C_END

#endif /* FERRITS_H */
