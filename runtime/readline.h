// What the loop needs from the readline interface: the poller routes by the
// `kind` in the first eight bytes of a tag, so it has to be able to name these
// three without knowing anything else about one.
#ifndef TS_READLINE_H
#define TS_READLINE_H

#include "rt.h"

void ts_readline_dup(void *p);
void ts_readline_drop(void *p);
void tsi_readline_ready(void *tag, int32_t mask);

#endif
