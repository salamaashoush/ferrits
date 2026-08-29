// What the rest of the runtime needs from the file layer.
//
// One thing, and it is not really about files: the table that turns an errno
// into the name and the words node prints for it. Node's text is libuv's
// rather than `strerror`'s and the two disagree, so a message assembled any
// other way is a divergence. `fs.c` owns the table because it was the first
// caller; the socket layer reads the same rows, which is why the socket
// errnos are in it.
#ifndef TS_FS_H
#define TS_FS_H

#include "rt.h"

// `code` becomes the short name, "ECONNREFUSED", and `text` the words after
// it. An errno the table does not have answers "UNKNOWN" and "unknown error",
// which is what node does with one too.
void tsi_uv_error(int err, const char **code, const char **text);

#endif
