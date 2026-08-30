// What the rest of the runtime needs from arrays, maps and iterators.
#ifndef TS_COLLECTIONS_H
#define TS_COLLECTIONS_H

#include "rt.h"

typedef struct TsIter TsIter;
typedef struct TsMap TsMap;

TsArray *ts_array_new(int64_t elem_size, int64_t len, const TsElemOps *eops);
void ts_array_dup(TsArray *a);
void ts_array_drop(TsArray *a);
void *ts_array_push_slot(TsArray *a);

TsMap *ts_map_new(int32_t key_kind, const TsElemOps *kops, const TsElemOps *vops);
void tsi_map_persist(TsMap *m);
uint64_t *ts_map_insert(TsMap *m, double kn, TsString *ks);

TsIter *ts_iter_new(TsArray *a);
void ts_iter_dup(TsIter *it);
void ts_iter_drop(TsIter *it);

extern const TsElemOps ts_elem_str;
extern const TsElemOps ts_elem_array;
extern const TsElemOps ts_elem_iter;

#endif
void ts_map_extend(TsMap *into, TsMap *from);
