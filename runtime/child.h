// What the loop needs from `child.c`: the reaper is a tag like any other, and
// `deliver` routes to it by kind.
#ifndef TS_CHILD_H
#define TS_CHILD_H

#include <stdint.h>

void tsi_child_reap(void *tag, int32_t what);

#endif
