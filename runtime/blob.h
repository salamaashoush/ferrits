// `Blob`, from the File API. What the rest of the runtime needs of one is the
// bytes and the media type: a blob handed to `fetch` becomes a body, and a
// body read back becomes a blob.
#ifndef TS_BLOB_H
#define TS_BLOB_H

#include "rt.h"

typedef struct TsBlob TsBlob;

void ts_blob_dup(void *p);
void ts_blob_drop(void *p);
extern const TsElemOps ts_elem_blob;

// A second blob over the same bytes and the same type, which is what a
// structured clone of one is. `===` against the source is false, which is
// node's answer too.
TsBlob *tsi_blob_copy(const TsBlob *b);
// Normalize an entry value to File, preserving an existing File when no filename is supplied.
TsBlob *tsi_blob_as_file(TsBlob *blob, TsString *filename);

// One blob over bytes the caller already has, which is what a body read off a
// wire is.
TsBlob *tsi_blob_of(const char *p, int64_t n, TsString *type);

// The parts, borrowed, in the order they were given. A blob keeps them rather
// than one run because `stream()` yields one chunk per part and a program can
// see that.
int64_t tsi_blob_parts(const TsBlob *b);
const char *tsi_blob_part(const TsBlob *b, int64_t i, int64_t *n);
int64_t tsi_blob_size(const TsBlob *b);
// Borrowed, and the caller takes a reference if it keeps it.
TsString *tsi_blob_type(const TsBlob *b);

// `File`, which is a blob with a name and a modification time and nothing
// else. The same object with two fields filled in, and a separate *type* in
// the compiler only so that `blob.name` is not a thing a program can write.
//
// `when` is NaN where the call left `lastModified` out, and the standard says
// that is the moment of construction.
TsBlob *ts_file_from_strings(TsArray *parts, TsString *type, TsString *name, double when);
TsBlob *ts_file_from_bytes(TsArray *parts, TsString *type, TsString *name, double when);
TsBlob *ts_file_from_blobs(TsArray *parts, TsString *type, TsString *name, double when);
TsString *ts_file_name(TsBlob *b);
double ts_file_last_modified(TsBlob *b);

#endif
