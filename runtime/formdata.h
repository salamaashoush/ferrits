#ifndef TS_FORMDATA_H
#define TS_FORMDATA_H

#include "collections.h"

typedef struct TsFormData TsFormData;
void ts_formdata_dup(void *value);
void ts_formdata_drop(void *value);
extern const TsElemOps ts_elem_formdata;

// Value tags and ownership come from the compiler's string | File union.
TsFormData *ts_formdata_new(const TsElemOps *values, int32_t string_tag, int32_t file_tag);
void ts_formdata_check_value(int32_t blob, int32_t filename_given);
void ts_formdata_put(TsFormData *form, TsString *name, void *value,
                     int32_t blob, TsString *filename, int32_t replace);
void ts_formdata_delete(TsFormData *form, TsString *name);
int32_t ts_formdata_has(TsFormData *form, TsString *name);
void *ts_formdata_get(TsFormData *form, TsString *name);
TsArray *ts_formdata_get_all(TsFormData *form, TsString *name);
TsIter *ts_formdata_iter(TsFormData *form, int32_t mode,
                         void *(*pair)(TsString *, void *), const TsElemOps *elements);
#endif
