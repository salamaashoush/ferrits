/* tsllvm.h — Public C/C++ Native Package SDK for tsllvm
 *
 * Compatible with C11, C23, and C++17+. Exposes zero internal runtime layouts.
 * Managed runtime objects cross the ABI as opaque handles; buffers and strings
 * cross as borrowed slices or zero-copy views.
 */
#ifndef TSLLVM_H
#define TSLLVM_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#define TSLLVM_ABI_VERSION 1u

#if defined(__cplusplus)
  #define TSLLVM_EXTERN_C_BEGIN extern "C" {
  #define TSLLVM_EXTERN_C_END   }
  #define TSLLVM_NORETURN       [[noreturn]]
#elif defined(__STDC_VERSION__) && __STDC_VERSION__ >= 202311L
  #define TSLLVM_EXTERN_C_BEGIN
  #define TSLLVM_EXTERN_C_END
  #define TSLLVM_NORETURN       [[noreturn]]
#else
  #define TSLLVM_EXTERN_C_BEGIN
  #define TSLLVM_EXTERN_C_END
  #define TSLLVM_NORETURN       _Noreturn
#endif

#if defined(__GNUC__) || defined(__clang__)
  #define TSLLVM_LIKELY(x)    __builtin_expect(!!(x), 1)
  #define TSLLVM_UNLIKELY(x)  __builtin_expect(!!(x), 0)
  #define TSLLVM_PRINTF(f, a) __attribute__((format(printf, f, a)))
#else
  #define TSLLVM_LIKELY(x)    (x)
  #define TSLLVM_UNLIKELY(x)  (x)
  #define TSLLVM_PRINTF(f, a)
#endif

TSLLVM_EXTERN_C_BEGIN

/* ------------------------------------------------------------------ Version */

uint32_t tsllvm_abi_version(void);

/* ------------------------------------------------------------- Opaque Types */

typedef struct tsllvm_str_s        *tsllvm_str;
typedef struct tsllvm_array_s      *tsllvm_u8_array;
typedef struct tsllvm_array_s      *tsllvm_i8_array;
typedef struct tsllvm_array_s      *tsllvm_u16_array;
typedef struct tsllvm_array_s      *tsllvm_i16_array;
typedef struct tsllvm_array_s      *tsllvm_u32_array;
typedef struct tsllvm_array_s      *tsllvm_i32_array;
typedef struct tsllvm_array_s      *tsllvm_u64_array;
typedef struct tsllvm_array_s      *tsllvm_i64_array;
typedef struct tsllvm_array_s      *tsllvm_f32_array;
typedef struct tsllvm_array_s      *tsllvm_f64_array;
typedef struct tsllvm_array_s      *tsllvm_str_array;
typedef struct tsllvm_array_s      *tsllvm_num_array;
typedef struct tsllvm_buffer_s     *tsllvm_arraybuffer;
typedef struct tsllvm_ext_s        *tsllvm_ext;
typedef struct tsllvm_promise_s    *tsllvm_promise;
typedef struct tsllvm_deferred_s    tsllvm_deferred;
typedef struct tsllvm_loop_s        tsllvm_loop;
typedef struct tsllvm_async_s       tsllvm_async;
typedef struct tsllvm_loop_source_s tsllvm_loop_source;

/* --------------------------------------------------------- Borrowed Slices */

/* When len == 0, ptr is NULL (except tsllvm_str_view where ptr is ""). */
typedef struct { const char *ptr; size_t len; } tsllvm_str_view;
typedef struct { uint8_t    *ptr; size_t len; } tsllvm_u8_slice;
typedef struct { int8_t     *ptr; size_t len; } tsllvm_i8_slice;
typedef struct { uint16_t   *ptr; size_t len; } tsllvm_u16_slice;
typedef struct { int16_t    *ptr; size_t len; } tsllvm_i16_slice;
typedef struct { uint32_t   *ptr; size_t len; } tsllvm_u32_slice;
typedef struct { int32_t    *ptr; size_t len; } tsllvm_i32_slice;
typedef struct { uint64_t   *ptr; size_t len; } tsllvm_u64_slice;
typedef struct { int64_t    *ptr; size_t len; } tsllvm_i64_slice;
typedef struct { float      *ptr; size_t len; } tsllvm_f32_slice;
typedef struct { double     *ptr; size_t len; } tsllvm_f64_slice;

/* UBSan-safe memcpy (C forbids memcpy(dst, NULL, 0)). */
static inline void tsllvm_memcpy(void *dst, const void *src, size_t n) {
  if (n > 0) memcpy(dst, src, n);
}

/* ------------------------------------------------------------------ Strings */

/* Borrowed string inspection (valid for duration of the native call). */
tsllvm_str_view tsllvm_str_as_view(tsllvm_str s);
tsllvm_str_view tsllvm_str_as_utf8(tsllvm_str s);
const char     *tsllvm_str_cstr(tsllvm_str s);

/* Thread-safe / read-only NUL-terminated view with a 256-byte stack fast path. */
typedef struct {
  const char *ptr;
  size_t      len;
  char       *owned_;
  char        inline_[256];
} tsllvm_cstr_buf;

const char *tsllvm_cstr_acquire(tsllvm_str s, tsllvm_cstr_buf *buf);
void        tsllvm_cstr_release(tsllvm_cstr_buf *buf);

/* Owned string creation (returned to TS or held via retain/release). */
tsllvm_str tsllvm_str_new(const char *utf8, size_t len);
tsllvm_str tsllvm_str_from_cstr(const char *cstr);
tsllvm_str tsllvm_str_from_owned_cstr(char *cstr, void (*free_fn)(void *));
void       tsllvm_str_retain(tsllvm_str s);
void       tsllvm_str_release(tsllvm_str s);

/* ---------------------------------------------------- TypedArrays & Buffers */

tsllvm_u8_slice  tsllvm_u8_array_slice(tsllvm_u8_array a);
tsllvm_i8_slice  tsllvm_i8_array_slice(tsllvm_i8_array a);
tsllvm_u16_slice tsllvm_u16_array_slice(tsllvm_u16_array a);
tsllvm_i16_slice tsllvm_i16_array_slice(tsllvm_i16_array a);
tsllvm_u32_slice tsllvm_u32_array_slice(tsllvm_u32_array a);
tsllvm_i32_slice tsllvm_i32_array_slice(tsllvm_i32_array a);
tsllvm_u64_slice tsllvm_u64_array_slice(tsllvm_u64_array a);
tsllvm_i64_slice tsllvm_i64_array_slice(tsllvm_i64_array a);
tsllvm_f32_slice tsllvm_f32_array_slice(tsllvm_f32_array a);
tsllvm_f64_slice tsllvm_f64_array_slice(tsllvm_f64_array a);

#define TSLLVM_DECL_TYPED_ARRAY(PREFIX, T)                                     \
  tsllvm_##PREFIX##_array tsllvm_##PREFIX##_array_alloc(size_t len, T **out);  \
  tsllvm_##PREFIX##_array tsllvm_##PREFIX##_array_alloc_uninit(size_t len,     \
                                                               T **out);       \
  tsllvm_##PREFIX##_array tsllvm_##PREFIX##_array_copy(const T *src,           \
                                                       size_t len);

TSLLVM_DECL_TYPED_ARRAY(u8,  uint8_t)
TSLLVM_DECL_TYPED_ARRAY(i8,  int8_t)
TSLLVM_DECL_TYPED_ARRAY(u16, uint16_t)
TSLLVM_DECL_TYPED_ARRAY(i16, int16_t)
TSLLVM_DECL_TYPED_ARRAY(u32, uint32_t)
TSLLVM_DECL_TYPED_ARRAY(i32, int32_t)
TSLLVM_DECL_TYPED_ARRAY(u64, uint64_t)
TSLLVM_DECL_TYPED_ARRAY(i64, int64_t)
TSLLVM_DECL_TYPED_ARRAY(f32, float)
TSLLVM_DECL_TYPED_ARRAY(f64, double)
#undef TSLLVM_DECL_TYPED_ARRAY

tsllvm_u8_slice    tsllvm_arraybuffer_slice(tsllvm_arraybuffer buf);
tsllvm_arraybuffer tsllvm_arraybuffer_alloc(size_t byte_len, uint8_t **out);
tsllvm_arraybuffer tsllvm_arraybuffer_copy(const void *src, size_t byte_len);
tsllvm_arraybuffer tsllvm_arraybuffer_external(void *data, size_t byte_len,
                                               void (*finalize)(void *ctx),
                                               void *ctx);
tsllvm_u8_array    tsllvm_u8_array_from_buffer(tsllvm_arraybuffer buf,
                                               size_t byte_offset, size_t len);
void               tsllvm_array_retain(struct tsllvm_array_s *a);
void               tsllvm_array_release(struct tsllvm_array_s *a);
void               tsllvm_arraybuffer_retain(tsllvm_arraybuffer b);
void               tsllvm_arraybuffer_release(tsllvm_arraybuffer b);

/* ----------------------------------------------------- JS Arrays (In / Out) */

size_t           tsllvm_str_array_len(tsllvm_str_array a);
tsllvm_str       tsllvm_str_array_get(tsllvm_str_array a, size_t index);
tsllvm_str_array tsllvm_str_array_new(size_t reserve_cap);
void             tsllvm_str_array_push_utf8(tsllvm_str_array a, const char *s, size_t len);
void             tsllvm_str_array_push_cstr(tsllvm_str_array a, const char *cstr);
void             tsllvm_str_array_push_owned(tsllvm_str_array a, tsllvm_str s);

size_t           tsllvm_num_array_len(tsllvm_num_array a);
double           tsllvm_num_array_get(tsllvm_num_array a, size_t index);
tsllvm_num_array tsllvm_num_array_new(size_t reserve_cap);
tsllvm_num_array tsllvm_num_array_alloc(size_t len, double **out);
void             tsllvm_num_array_push(tsllvm_num_array a, double value);

/* ------------------------------------------------------------------- Errors */

TSLLVM_NORETURN void tsllvm_throw_error(const char *msg);
TSLLVM_NORETURN void tsllvm_throw_type_error(const char *msg);
TSLLVM_NORETURN void tsllvm_throw_range_error(const char *msg);
TSLLVM_NORETURN void tsllvm_throw_named(const char *name, const char *msg);
TSLLVM_NORETURN void tsllvm_throw_errorf(const char *fmt, ...) TSLLVM_PRINTF(1, 2);

/* Native- and Wasm-safe unwind guard (uses tsllvm's own personality). */
void tsllvm_protect(void (*body)(void *ctx), void (*cleanup)(void *ctx), void *ctx);

/* ------------------------------------------------ Opaque Native Handles/RC */

typedef struct { const char *name; } tsllvm_type_tag;
typedef void (*tsllvm_finalizer)(void *ptr, void *hint);

tsllvm_ext tsllvm_ext_new(void *ptr, const tsllvm_type_tag *tag,
                          tsllvm_finalizer finalize, void *hint);
tsllvm_ext tsllvm_ext_alloc(size_t bytes, const tsllvm_type_tag *tag,
                            tsllvm_finalizer finalize, void *hint, void **out_ptr);
void      *tsllvm_ext_get(tsllvm_ext h, const tsllvm_type_tag *expected_tag);
void      *tsllvm_ext_detach(tsllvm_ext h, const tsllvm_type_tag *expected_tag);
void       tsllvm_ext_retain(tsllvm_ext h);
void       tsllvm_ext_release(tsllvm_ext h);

/* ---------------------------------------------------- Event Loop & Threads */

tsllvm_loop *tsllvm_loop_current(void);
void         tsllvm_loop_ref(tsllvm_loop *loop);
void         tsllvm_loop_unref(tsllvm_loop *loop);
int          tsllvm_loop_post(tsllvm_loop *loop, void (*on_loop)(void *ctx), void *ctx);

/* Zero-alloc coalescing cross-thread notifier (safe on real-time threads). */
tsllvm_async *tsllvm_async_new(tsllvm_loop *loop, void (*on_loop)(void *ctx), void *ctx);
void          tsllvm_async_send(tsllvm_async *a);
void          tsllvm_async_ref(tsllvm_async *a);
void          tsllvm_async_unref(tsllvm_async *a);
void          tsllvm_async_close(tsllvm_async *a, void (*on_closed)(void *ctx));

/* Built-in threadpool offload (gracefully degrades on single-threaded WASI). */
int tsllvm_work_submit(void (*work)(void *ctx), void (*done)(void *ctx), void *ctx);

/* Promises settled from C (loop thread only). */
typedef enum {
  TSLLVM_PROMISE_VOID   = 0,
  TSLLVM_PROMISE_F64    = 1,
  TSLLVM_PROMISE_I64    = 2,
  TSLLVM_PROMISE_STR    = 3,
  TSLLVM_PROMISE_ARRAY  = 4,
  TSLLVM_PROMISE_BUFFER = 5,
  TSLLVM_PROMISE_EXT    = 6
} tsllvm_promise_kind;

tsllvm_deferred *tsllvm_promise_new(tsllvm_promise *out_promise, tsllvm_promise_kind kind);
void tsllvm_deferred_resolve_void(tsllvm_deferred *d);
void tsllvm_deferred_resolve_f64(tsllvm_deferred *d, double v);
void tsllvm_deferred_resolve_i64(tsllvm_deferred *d, int64_t v);
void tsllvm_deferred_resolve_str(tsllvm_deferred *d, tsllvm_str owned_s);
void tsllvm_deferred_resolve_array(tsllvm_deferred *d, struct tsllvm_array_s *owned_a);
void tsllvm_deferred_resolve_buffer(tsllvm_deferred *d, tsllvm_arraybuffer owned_b);
void tsllvm_deferred_resolve_ext(tsllvm_deferred *d, tsllvm_ext owned_e);
void tsllvm_deferred_reject(tsllvm_deferred *d, const char *name, const char *msg);

/* Frame pacing & custom loop sources. */
void                tsllvm_loop_pump(double max_ms);
tsllvm_promise      tsllvm_loop_frame_gap(double ms);
tsllvm_loop_source *tsllvm_loop_source_new(double (*poll)(void *ctx),
                                           void (*drop)(void *ctx), void *ctx);
void                tsllvm_loop_source_remove(tsllvm_loop_source *s);
void                tsllvm_loop_source_ref(tsllvm_loop_source *s, bool on);
void                tsllvm_loop_source_schedule(tsllvm_loop_source *s, double delay_ms);
double              tsllvm_now_ms(void);

TSLLVM_EXTERN_C_END

#endif /* TSLLVM_H */
