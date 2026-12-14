// A symbol, which is a value whose whole content is that it is not any other
// value.
//
// The identity is the pointer. Nothing else can serve: `Symbol("a")` twice is
// two symbols and the standard says so, so a representation that hashed the
// description would make them one. That is also what makes the object worth
// allocating for a value with no data in it; the description is a label for
// `toString` and never a key.
//
// `Symbol.for` is the one place symbols are shared, and the registry it reads
// is a flat list because a program that fills it has written a line per entry.
// The registry holds its symbols persistently: a value the registry can hand
// out again must outlive every reference a program drops.
#include "symbol.h"

#include "text.h"

#include <string.h>

struct TsSymbol {
  int32_t rc;
  int32_t kind;
  // The description, or null where the program wrote `Symbol()`. `undefined`
  // and `Symbol(undefined)` are the same symbol to the standard, which is why
  // this is a null rather than an empty string.
  TsString *desc;
  // The `Symbol.for` key, when this came from the registry. `keyFor` answers
  // it and answers `undefined` for every other symbol.
  TsString *key;
};

void ts_symbol_dup(void *p) {
  TsSymbol *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("dup of a symbol whose count is already negative", s);
  if (s->kind != TS_OBJ_SYMBOL)
    rc_fail("dup of a symbol with a corrupt kind, probably already freed", s);
#endif
  s->rc++;
}

void ts_symbol_drop(void *p) {
  TsSymbol *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("drop of a symbol whose count is already negative", s);
  if (s->kind != TS_OBJ_SYMBOL)
    rc_fail("drop of a symbol with a corrupt kind, probably already freed", s);
#endif
  if (--s->rc > 0) return;
  if (s->desc) ts_str_drop(s->desc);
  if (s->key) ts_str_drop(s->key);
  ts_free(s, (int64_t)sizeof(TsSymbol));
}

TS_ELEM_OPS(ts_elem_symbol, void, ts_symbol_dup, ts_symbol_drop);

static TsSymbol *symbol_alloc(TsString *desc, TsString *key) {
  TsSymbol *s = ts_alloc((int64_t)sizeof(TsSymbol));
  s->rc = 1;
  s->kind = TS_OBJ_SYMBOL;
  s->desc = desc;
  s->key = key;
  return s;
}

TsSymbol *ts_symbol_new(TsString *desc, int32_t has_desc) {
  if (has_desc && desc) ts_str_dup(desc);
  return symbol_alloc(has_desc ? desc : NULL, NULL);
}

static const char *const well_known_names[] = {
    "Symbol.asyncIterator", "Symbol.hasInstance", "Symbol.isConcatSpreadable",
    "Symbol.iterator", "Symbol.match", "Symbol.matchAll", "Symbol.replace",
    "Symbol.search", "Symbol.species", "Symbol.split", "Symbol.toPrimitive",
    "Symbol.toStringTag", "Symbol.unscopables", "Symbol.dispose",
    "Symbol.asyncDispose"};
static const char *const well_known_prop_keys[] = {
    "@@asyncIterator", "@@hasInstance", "@@isConcatSpreadable",
    "@@iterator", "@@match", "@@matchAll", "@@replace",
    "@@search", "@@species", "@@split", "@@toPrimitive",
    "@@toStringTag", "@@unscopables", "@@dispose",
    "@@asyncDispose"};
static TsSymbol well_known_symbols[sizeof(well_known_names) / sizeof(well_known_names[0])];

TsSymbol *ts_symbol_well_known(int64_t index) {
  TsSymbol *s = &well_known_symbols[index];
  if (!s->desc) {
    s->rc = TS_RC_PERSISTENT;
    s->kind = TS_OBJ_SYMBOL;
    s->desc = ts_str_new_lit(well_known_names[index]);
  }
  return s;
}

// The registry `Symbol.for` shares. It grows and never shrinks, every entry
// being reachable by the key that made it.
static TsSymbol **registry = NULL;
static int64_t registry_len = 0;
static int64_t registry_cap = 0;

TsSymbol *ts_symbol_for(TsString *key) {
  const char *k = tsi_cstr(key);
  int64_t kn = ts_str_bytes(key);
  for (int64_t i = 0; i < registry_len; i++) {
    TsSymbol *s = registry[i];
    if (ts_str_bytes(s->key) == kn && memcmp(tsi_cstr(s->key), k, (size_t)kn) == 0) {
      ts_symbol_dup(s);
      return s;
    }
  }
  if (registry_len == registry_cap) {
    int64_t cap = registry_cap ? registry_cap * 2 : 8;
    TsSymbol **grown = ts_alloc(cap * (int64_t)sizeof(TsSymbol *));
    if (registry) {
      memcpy(grown, registry, (size_t)registry_len * sizeof(TsSymbol *));
      ts_free(registry, registry_cap * (int64_t)sizeof(TsSymbol *));
    }
    registry = grown;
    registry_cap = cap;
  }
  ts_str_dup(key);
  ts_str_dup(key);
  TsSymbol *s = symbol_alloc(key, key);
  // The registry's own reference, which no program drop may take away.
  s->rc = TS_RC_PERSISTENT;
  registry[registry_len++] = s;
  return s;
}

TsString *ts_symbol_key_for(TsSymbol *s) {
  if (!s || !s->key) return NULL;
  ts_str_dup(s->key);
  return s->key;
}

TsString *ts_symbol_description(TsSymbol *s) {
  if (!s || !s->desc) return NULL;
  ts_str_dup(s->desc);
  return s->desc;
}

TsString *ts_symbol_prop_key(TsSymbol *s) {
  if (!s) return NULL;
  size_t count = sizeof(well_known_symbols) / sizeof(well_known_symbols[0]);
  if (s >= &well_known_symbols[0] && s < &well_known_symbols[count]) {
    size_t idx = (size_t)(s - &well_known_symbols[0]);
    return ts_str_new_lit(well_known_prop_keys[idx]);
  }
  if (s->key) {
    TsString *prefix = ts_str_new_lit("@@sym:");
    TsString *out = ts_str_concat(prefix, s->key);
    ts_str_drop(prefix);
    return out;
  }
  return NULL;
}

int32_t ts_symbol_has_description(TsSymbol *s) {
  return s && s->desc ? 1 : 0;
}

// `Symbol()` prints as `Symbol()` and `Symbol("a")` as `Symbol(a)`, the
// description going in unquoted. That is `toString`'s own answer and what
// `console.log` shows.
TsString *ts_symbol_to_string(TsSymbol *s) {
  TsString *open = ts_str_new_lit("Symbol(");
  TsString *close = ts_str_new_lit(")");
  TsString *mid = (s && s->desc) ? s->desc : ts_str_new_lit("");
  if (s && s->desc) ts_str_dup(mid);
  TsString *a = ts_str_concat(open, mid);
  TsString *out = ts_str_concat(a, close);
  ts_str_drop(open);
  ts_str_drop(close);
  ts_str_drop(mid);
  ts_str_drop(a);
  return out;
}
