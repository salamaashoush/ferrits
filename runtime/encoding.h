// What the rest of the runtime needs from the Encoding Standard's half.
//
// Everything else in `encoding.c` is reached from compiled code through the
// table in `src/rt.rs` rather than from C, so this is one line rather than a
// mirror of that file.
#ifndef TS_ENCODING_H
#define TS_ENCODING_H

#include "rt.h"

// A string is UTF-8 already, so encoding one is the copy and nothing else.
TsArray *ts_encode_utf8(TsString *s);

#endif
