// The part of a structured clone no layout decides: the memo.
//
// The walk itself is written by the emitter, one function per layout, and
// `runtime/clone.c` holds the shapes the compiler cannot write. A unit that
// owns a type opaque to `clone.c` writes that type's copy itself and needs
// these two to take part in the memo, which is what makes two fields holding
// one object clone to two fields holding one copy.
#ifndef TS_CLONE_H
#define TS_CLONE_H

#include "rt.h"

// The copy this source pointer already has in this walk, or NULL.
void *ts_clone_find(void *memo, void *key);
// File one, before the copy's own fields are filled in, so a value that
// reaches itself finds the half-built copy rather than making a second.
void ts_clone_add(void *memo, void *key, void *val);
// A copy of `p` by the walk `f`, for another thread; `ops` counts it, and
// lets go of a copy the walk could not finish before `DataCloneError`.
void *ts_clone_value(void *p, void *(*f)(void *, void *), const TsElemOps *ops);
// An `unknown`'s walk, which reads the shape off the value rather than the
// type: see `runtime/clone.c`.
void *ts_clone_unknown(void *v, void *memo);

#endif
