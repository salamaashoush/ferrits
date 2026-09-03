// `Intl`: what the rest of the runtime needs of it, which is the counting.
#ifndef TS_INTL_H
#define TS_INTL_H

#include "rt.h"

typedef struct TsNumberFormat TsNumberFormat;
typedef struct TsListFormat TsListFormat;
typedef struct TsPluralRules TsPluralRules;

void ts_intl_number_dup(void *f);
void ts_intl_number_drop(void *f);
extern const TsElemOps ts_elem_number_format;
void ts_intl_plural_dup(void *f);
void ts_intl_plural_drop(void *f);
extern const TsElemOps ts_elem_plural_rules;
void ts_intl_list_dup(void *f);
void ts_intl_list_drop(void *f);
extern const TsElemOps ts_elem_list_format;

#endif
