#ifndef TS_SYMBOL_H
#define TS_SYMBOL_H

#include "rt.h"

typedef struct TsSymbol TsSymbol;

TsSymbol *ts_symbol_new(TsString *desc, int32_t has_desc);
TsSymbol *ts_symbol_for(TsString *key);
TsSymbol *ts_symbol_well_known(int64_t index);
TsString *ts_symbol_key_for(TsSymbol *s);
TsString *ts_symbol_description(TsSymbol *s);
int32_t ts_symbol_has_description(TsSymbol *s);
TsString *ts_symbol_prop_key(TsSymbol *s);
TsString *ts_symbol_to_string(TsSymbol *s);
void ts_symbol_dup(void *p);
void ts_symbol_drop(void *p);

#endif
