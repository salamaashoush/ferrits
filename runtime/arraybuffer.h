// `ArrayBuffer`, and the views that read it.
//
// The buffer owns the bytes and every view of it holds a counted reference,
// which is the string half of this runtime's design read across: a slice of a
// string keeps the string alive and reads into it rather than copying, and
// `runtime/tests/rc_test.c` has held that pair since before typed arrays did.
//
// What is different here is that the bytes move. `resize` reallocates and
// `transfer` takes them away, and a view has already cached where they were,
// because caching is what keeps `a[i]` one load and a GEP rather than a chase
// through the buffer on every element.
//
// So the buffer patches the views rather than the views polling the buffer. It
// keeps a list of the live ones and rewrites their `data` and `len` itself,
// which puts the whole cost on `resize`, and `resize` is rare where element
// access is not. The list holds raw pointers: a view holds a counted reference
// to the buffer and the buffer holds none back, so there is no cycle and a
// view unregisters as it dies.
#ifndef TS_ARRAYBUFFER_H
#define TS_ARRAYBUFFER_H

#include "rt.h"

typedef struct TsBuffer {
  int32_t rc;
  int32_t kind;
  // What `byteLength` answers, which is zero once detached.
  int64_t len;
  // `maxByteLength`, and the size `data` was allocated at. A fixed-length
  // buffer has this equal to `len` and answers 0 for the property, which is
  // what node answers rather than `undefined`.
  int64_t max_len;
  char *data;
  // The live views, raw and uncounted. A view registers when it is made and
  // removes itself when it is released.
  struct TsArray **views;
  int64_t nviews;
  int64_t vcap;
  int32_t detached;
  int32_t resizable;
  // A `SharedArrayBuffer`: bytes two threads may read and write at once.
  //
  // Three things follow from it and none of them is a variation on the
  // ordinary buffer. The count is atomic, because both threads hold a
  // reference; the views are not registered, because the bytes can never move
  // and the list would be two threads appending to one array; and `resize`,
  // `transfer` and `grow` refuse, because each of them is a byte that moves.
  //
  // Fixed by construction and never written after, so reading it is not a
  // race and no lock stands behind it.
  int32_t shared;
  // External storage may be borrowed without a finalizer or detach key.
  int32_t external;
  const void *detach_key;
  void (*external_drop)(void *);
  void *external_context;
} TsBuffer;

struct TsView {
  // Counted: a view keeps its buffer alive, which is what lets
  // `new Uint8Array(new ArrayBuffer(8))` outlive the expression that made it.
  TsBuffer *buf;
  int64_t byte_offset;
  // Whether the length follows the buffer. `new Uint8Array(b)` tracks and
  // `new Uint8Array(b, 0, 4)` does not, and on a resize the two answer
  // differently: the first grows and the second goes out of bounds.
  int32_t tracking;
};

// The element operations for a buffer, which is what a promise carrying one
// is given: `crypto.subtle` answers an `ArrayBuffer` from a completion.
extern const TsElemOps ts_elem_buffer;

TsBuffer *ts_buffer_new(double len, double max_len, int32_t resizable);
// A `SharedArrayBuffer`, which is the same bytes with the three differences
// the `shared` field above lists.
TsBuffer *ts_buffer_new_shared(double len, double max_len, int32_t growable);
TsBuffer *ts_buffer_slice_shared(TsBuffer *b, double from, double to);
int32_t ts_buffer_growable(TsBuffer *b);
void ts_buffer_grow(TsBuffer *b, double len);
// A fixed-length buffer holding a copy of these bytes, which is what every
// helper answering an `ArrayBuffer` needs: `crypto.subtle`'s operations and
// `res.arrayBuffer()` both. It was written twice before it was written here.
TsBuffer *tsi_buffer_of(const void *p, int64_t n);
// The finalizer owns external storage; it may reenter but must not throw.
TsBuffer *tsi_buffer_external(void *data, int64_t size, void (*drop)(void *),
                              void *context, const void *detach_key);
void tsi_buffer_detach(TsBuffer *b, const void *key);
void tsi_view_validate(TsArray *view);
void ts_buffer_dup(TsBuffer *b);
void ts_buffer_drop(TsBuffer *b);

int64_t ts_buffer_byte_length(TsBuffer *b);
int64_t ts_buffer_max_byte_length(TsBuffer *b);
int32_t ts_buffer_resizable(TsBuffer *b);
int32_t ts_buffer_detached(TsBuffer *b);
TsBuffer *ts_buffer_slice(TsBuffer *b, double from, double to);
void ts_buffer_resize(TsBuffer *b, double len);
TsBuffer *ts_buffer_transfer(TsBuffer *b, double len, int32_t fixed, int32_t given);
// The same detach with the bytes handed over rather than copied, which is what
// a `postMessage` transfer list asks for.
TsBuffer *tsi_buffer_hand_over(TsBuffer *b);

// The array a view is, made over `buf`. `len` below zero means the view tracks
// the buffer's length rather than fixing its own.
TsArray *ts_buffer_view(TsBuffer *b, int64_t elem_size, double offset, double len,
                        int32_t given);

// The same with nothing left to check, for a caller copying a view that was
// already validated where it was made. `runtime/clone.c` is the one: a clone
// walk is `nounwind`, and the three refusals above are throws.
TsArray *tsi_buffer_view_at(TsBuffer *b, int64_t elem_size, int64_t off, int64_t n,
                            int32_t tracking);

// The buffer behind an array, made on demand.
//
// A typed array that was never given one owns its payload outright, and most
// never are asked. Building the buffer only when `.buffer` is read is what
// keeps every `Uint8Array` on the socket and stream paths a single allocation.
TsBuffer *ts_bytes_buffer(TsArray *a);
int64_t ts_bytes_byte_offset(TsArray *a);
int64_t ts_bytes_byte_length(TsArray *a);
int64_t ts_bytes_per_element(TsArray *a);
TsArray *ts_bytes_subarray(TsArray *a, double from, double to);

// `DataView`'s accessors, which are the same object's bytes read at a width the
// caller names, in a byte order the caller names, at an offset that need not
// be aligned and is refused rather than clamped when it is outside.
double ts_view_get(TsArray *a, double offset, int64_t width, int32_t little);
// The eight integer widths, answering an `i64` so that an integer caller needs
// no conversion. Every value they hold fits one exactly.
int64_t ts_view_get_int(TsArray *a, double offset, int64_t width, int32_t little);
void ts_view_set(TsArray *a, double offset, double value, int64_t width, int32_t little);

// The four whose value is a `bigint`. Eight bytes do not fit a double exactly,
// so these are not the same call at a wider width.
struct TsBigInt *ts_view_get_big(TsArray *a, double offset, int64_t width, int32_t little);
void ts_view_set_big(TsArray *a, double offset, struct TsBigInt *v, int64_t width,
                     int32_t little);

// What `ts_array_drop` calls when the array it is releasing is a view. Frees
// nothing of the payload: the bytes belong to the buffer.
void tsi_view_release(TsView *v, TsArray *a);

#endif
