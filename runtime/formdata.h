#ifndef TS_FORMDATA_H
#define TS_FORMDATA_H

#include "collections.h"
#include "http.h"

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

// The wire form, as undici writes it, and back. The boundary is made per
// body, as undici's is.
TsString *ts_formdata_boundary(void);
TsArray *ts_formdata_encode(TsFormData *form, TsString *boundary);
void ts_formdata_content_type(TsHeaders *headers, TsString *boundary);
TsFormData *tsi_formdata_parse(const char *body, size_t n, const char *ctype, size_t ctype_len,
                               const TsElemOps *values, int32_t string_tag, int32_t file_tag,
                               const char **why);
#endif
