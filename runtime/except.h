// Throwing, and the pieces of the Error class the compiler hands the runtime
// so a synthesised error is laid out exactly as a declared one.
#ifndef TS_EXCEPT_H
#define TS_EXCEPT_H

#include "rt.h"

extern void *tsi_exc;
extern const TsElemOps *tsi_exc_ops;
extern size_t tsi_error_msg_off;
extern size_t tsi_error_name_off;
extern size_t tsi_error_size;
extern void *tsi_error_vtable;
extern const TsElemOps *tsi_error_ops;

void tsi_print_error(const char *what, void *exc);
[[noreturn]] void ts_throw(void *exc, const TsElemOps *ops);

// Throws the program's own `Error` carrying this message, which is how the
// runtime reports a failure a `try` is meant to catch. The layout comes from
// `ts_set_error_layout`: extending `Error` puts a vtable pointer in front of
// the message, so filling one in by hand rather than asking would make every
// offset wrong. A program that declares no `Error` has nothing to catch, so
// this reports and stops instead.
[[noreturn]] void tsi_throw_message(const char *message);

#endif
