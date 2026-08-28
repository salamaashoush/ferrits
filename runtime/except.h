// Throwing, and the pieces of the Error class the compiler hands the runtime
// so a synthesised error is laid out exactly as a declared one.
#ifndef TS_EXCEPT_H
#define TS_EXCEPT_H

#include "rt.h"

extern void *tsi_exc;
extern const TsElemOps *tsi_exc_ops;
extern size_t tsi_error_msg_off;
extern size_t tsi_error_size;
extern void *tsi_error_vtable;
extern const TsElemOps *tsi_error_ops;

void tsi_print_error(const char *what, void *exc);
[[noreturn]] void ts_throw(void *exc, const TsElemOps *ops);

#endif
