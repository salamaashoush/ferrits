// `Intl`: what the rest of the runtime needs of it, which is the counting.
#ifndef TS_INTL_H
#define TS_INTL_H

#include "rt.h"

typedef struct TsNumberFormat TsNumberFormat;

void ts_intl_number_dup(void *f);
void ts_intl_number_drop(void *f);
extern const TsElemOps ts_elem_number_format;

#endif
