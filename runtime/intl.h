// `Intl`: what the rest of the runtime needs of it, which is the counting.
#ifndef TS_INTL_H
#define TS_INTL_H

#include "rt.h"

typedef struct TsNumberFormat TsNumberFormat;
typedef struct TsListFormat TsListFormat;
typedef struct TsPluralRules TsPluralRules;
typedef struct TsCollator TsCollator;
typedef struct TsRelativeFormat TsRelativeFormat;
typedef struct TsDisplayNames TsDisplayNames;
typedef struct TsDateTimeFormat TsDateTimeFormat;
typedef struct TsSegmenter TsSegmenter;
typedef struct TsSegments TsSegments;
typedef struct TsDurationFormat TsDurationFormat;
typedef struct TsLocale TsLocale;

void ts_intl_number_dup(void *f);
void ts_intl_number_drop(void *f);
extern const TsElemOps ts_elem_number_format;
void ts_intl_plural_dup(void *f);
void ts_intl_plural_drop(void *f);
extern const TsElemOps ts_elem_plural_rules;
void ts_intl_list_dup(void *f);
void ts_intl_list_drop(void *f);
extern const TsElemOps ts_elem_list_format;
void ts_intl_collator_dup(void *f);
void ts_intl_collator_drop(void *f);
extern const TsElemOps ts_elem_collator;
void ts_intl_reltime_dup(void *f);
void ts_intl_reltime_drop(void *f);
extern const TsElemOps ts_elem_relative_format;
void ts_intl_display_dup(void *f);
void ts_intl_display_drop(void *f);
extern const TsElemOps ts_elem_display_names;
void ts_intl_datetime_dup(void *f);
void ts_intl_datetime_drop(void *f);
extern const TsElemOps ts_elem_date_time_format;
void ts_intl_segmenter_dup(void *f);
void ts_intl_segmenter_drop(void *f);
extern const TsElemOps ts_elem_segmenter;
void ts_intl_segments_dup(void *f);
void ts_intl_segments_drop(void *f);
extern const TsElemOps ts_elem_segments;
void ts_intl_duration_dup(void *f);
void ts_intl_duration_drop(void *f);
extern const TsElemOps ts_elem_duration_format;
void ts_intl_locale_dup(void *f);
void ts_intl_locale_drop(void *f);
extern const TsElemOps ts_elem_locale;

#endif
