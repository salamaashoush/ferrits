// What the rest of the runtime needs from arrays, maps and iterators.
#ifndef TS_COLLECTIONS_H
#define TS_COLLECTIONS_H

#include "rt.h"

typedef struct TsIter TsIter;
typedef struct TsMap TsMap;

TsArray *ts_array_new(int64_t elem_size, int64_t len, const TsElemOps *eops);
TsArray *ts_array_view_new(TsArray *backing,
                           void *(*read_ptr)(TsArray *, int64_t),
                           void (*write_ptr)(TsArray *, int64_t, void *),
                           const TsElemOps *eops);
int64_t ts_array_view_len(TsArray *a);
void *ts_array_view_get(TsArray *a, int64_t index);
void ts_array_view_set(TsArray *a, int64_t index, void *val);
void ts_array_view_push(TsArray *a, void *val);
void ts_array_view_unshift(TsArray *a, void *val);
void ts_array_view_insert(TsArray *a, double at, void *val);
void *ts_array_view_pop(TsArray *a);
void *ts_array_view_shift(TsArray *a);
void ts_array_dup(TsArray *a);
void ts_array_drop(TsArray *a);
void *ts_array_push_slot(TsArray *a);
void tsi_array_free_blocks(TsArray *a);
void tsi_match_free_blocks(TsArray *a);
void tsi_array_payload_free(TsArray *a);
#define TS_PAYLOAD_SMALL 64
char *tsi_payload_alloc(size_t n, int zeroed);
extern char tsi_no_payload[8];
// The deep half of `ts_share_array`: the element's own walk comes in as a
// function, because only the emitter knows what a record holds.
void ts_share_elems(void *p, void (*f)(void *));
void ts_share_array(void *p);

// An array whose payload arrives as it lies, for a caller that writes every
// slot of it before anything reads one. `runtime/clone.c` is the one.
TsArray *tsi_array_uninit(int64_t elem_size, int64_t len, const TsElemOps *eops);

// Room for `want` elements, grown the way the allocator counts.
//
// A payload grown with a bare `realloc` is freed with a size the statistics
// never saw, so `--stats` reports a live count that has underflowed and
// `tests/leaks/` reads it as a leak of eighteen quintillion bytes. Anything
// outside this file that fills an array by hand goes through here.
void tsi_array_reserve(TsArray *a, int64_t want);

TsMap *ts_map_new(int32_t key_kind, const TsElemOps *kops, const TsElemOps *vops);
void ts_map_set_query(TsMap *m, void *(*query)(void *, void *, void *, int64_t));
void *ts_map_query(TsMap *m, void *key, void *val, int64_t operation,
                   void *(*fallback)(void *, void *, void *, int64_t));
int32_t ts_map_matches(TsMap *m, int32_t key_kind,
                       const TsElemOps *kops, const TsElemOps *vops);
int32_t ts_map_values_are(TsMap *m, const TsElemOps *vops);
void tsi_map_persist(TsMap *m);
// Whether this table stands for an object made without a prototype, which
// `console.log` prints in front of it. Set by `querystring.parse` and read by
// `runtime/inspect.c`; the bit lives on the table because the type does not
// say it and a program can see the difference.
void tsi_map_null_proto(TsMap *m);
int32_t ts_map_is_null_proto(const TsMap *m);
void ts_map_set_null_proto(TsMap *m);
void ts_map_set_proto(TsMap *m, void *proto, void *get_cb, void *has_cb);
void *ts_map_get_proto(TsMap *m);
int32_t ts_map_proto_has(TsMap *m, TsString *name);
int32_t tsi_map_proto_has_sym(TsMap *m, void *sym);
void ts_map_adopt_values(TsMap *m, const TsElemOps *vops);
void ts_map_adopt_kind(TsMap *m, int32_t key_kind,
                       const TsElemOps *kops, const TsElemOps *vops);
// The slot a key already has, or NULL. Unlike `insert` it neither adds an
// entry nor releases the value that is there, which is what a caller that
// wants to combine the two rather than replace one needs.
uint64_t *ts_map_slot(TsMap *m, double kn, TsString *ks);
// The same, for a table the compiler knows the key kind of: a number as an
// integer or a double, or a string. Each is the general probe with the kind's
// hash and comparison written in and no test of `key_kind`, which is what lets
// the link-time pass put the lookup at the call site.
uint64_t *ts_map_slot_int(TsMap *m, int64_t key);
uint64_t *ts_map_slot_f64(TsMap *m, double key);
uint64_t *ts_map_slot_str(TsMap *m, TsString *key);
// The same for a table the compiler knows is keyed by a sum, probed under the
// tag the sum holds that kind of member at.
uint64_t *ts_map_slot_sum_int(TsMap *m, int64_t key, int64_t tag);
uint64_t *ts_map_slot_sum_f64(TsMap *m, double key, int64_t tag);
uint64_t *ts_map_slot_sum_str(TsMap *m, TsString *key, int64_t tag);
// The slot a number or a string has in a table of any key kind, for a lookup
// through a type that does not say which: the kind is read and the probe
// above for it taken.
uint64_t *ts_map_slot_any_int(TsMap *m, int64_t key);
uint64_t *ts_map_slot_any_f64(TsMap *m, double key);
uint64_t *ts_map_slot_any_str(TsMap *m, TsString *key);
uint64_t ts_map_slot_read_number(TsMap *m, const uint64_t *slot);
int32_t ts_map_slot_holds_string(TsMap *m, const uint64_t *slot);
TsString *ts_map_slot_read_string(TsMap *m, const uint64_t *slot);
int32_t ts_map_values_boxable(TsMap *m);
int32_t ts_map_narrow_values(TsMap *m, const TsElemOps *to);
void ts_array_store_num(TsArray *a, int64_t index, double v);
void ts_array_store_unknown(TsArray *a, int64_t index, void *value);
void ts_array_push_unknown(TsArray *a, void *value);
// A walk over the entries in place: the next live position at or after
// `pos`, or -1, and the three fields of the entry there. `open` and `close`
// bracket the loop so a delete inside it leaves the positions alone.
void ts_map_walk_open(TsMap *m);
void ts_map_walk_close(TsMap *m);
TsArray *ts_record_walk_open(TsMap *m);
void ts_record_walk_close(TsMap *m);
int64_t ts_record_walk_bound(TsMap *m, TsArray *order, TsArray *names);
TsString *ts_record_walk_key(TsMap *m, TsArray *order, TsArray *names, int64_t i);
TsArray *ts_record_order_open(TsMap *m);
int64_t ts_record_step_next(TsMap *m, TsArray *order, int64_t pos);
TsString *ts_record_step_key(TsMap *m, TsArray *order, int64_t pos);
void *ts_record_step_val(TsMap *m, TsArray *order, int64_t pos);
int32_t ts_map_is_empty(const TsMap *m);
void ts_map_set_str_hint(TsMap *m, TsString *key, uint64_t bits, int32_t fresh);
int64_t ts_map_walk_next(TsMap *m, int64_t pos);
double *ts_map_walk_kn(TsMap *m, int64_t pos);
TsString **ts_map_walk_ks(TsMap *m, int64_t pos);
uint64_t *ts_map_walk_val(TsMap *m, int64_t pos);
uint64_t ts_map_slot_unknown(TsMap *m, const uint64_t *slot);
TsArray *ts_map_keys_unknown(TsMap *m);
uint64_t ts_map_walk_key_unknown(TsMap *m, int64_t pos);
uint64_t ts_map_walk_val_unknown(TsMap *m, int64_t pos);
uint64_t *ts_map_insert(TsMap *m, double kn, TsString *ks);
// Borrow a value, retaining it before releasing the previous entry.
void ts_map_set_value(TsMap *m, double kn, TsString *ks, uint64_t bits);
void ts_map_set_int(TsMap *m, int64_t key, uint64_t bits);
void ts_map_set_f64(TsMap *m, double key, uint64_t bits);
void ts_map_set_str(TsMap *m, TsString *key, uint64_t bits);
// Removing an entry, which releases the key and the value through the tables
// the map was made with. A `Set` of objects is keyed by the pointer, so this
// is how a socket leaves `wss.clients`.
int32_t ts_map_delete(TsMap *m, double kn, TsString *ks);
// The pairs of a table, borrowed rather than copied: `i` runs over the entry
// slots, tombstones included, and a slot that is not live answers zero.
int64_t tsi_map_slots(const TsMap *m);
int tsi_map_at(const TsMap *m, int64_t i, TsString **key, void **val);
typedef struct {
  uint32_t index;
  int64_t position;
} TsPropertyOrder;
TsArray *tsi_record_order(TsMap *m);
static inline int64_t tsi_record_position(const TsArray *order, int64_t i) {
  if (!order) return i;
  TsPropertyOrder entry;
  memcpy(&entry, order->data + i * (int64_t)sizeof entry, sizeof entry);
  return entry.position;
}
const TsElemOps *tsi_map_vops(const TsMap *m);
// The three halves of one entry, which `tsi_map_at` answers two of: a key is
// a number, a string or an object, and a copy has to put back whichever of
// them was there.
int tsi_map_entry(const TsMap *m, int64_t i, double *kn, void **ks, void **val);
// An empty table with the same key kind and the same two counting pairs.
TsMap *tsi_map_like(const TsMap *m);

// The same table with its entries and its index copied rather than rebuilt,
// for a caller that overwrites every live key and value before anything
// releases it. NULL for a table keyed by an object, whose index is by address
// and so does not survive the keys being copied. `runtime/clone.c` says why.
TsMap *tsi_map_dense_copy(const TsMap *m);

// `Object.fromEntries(map)`: the same table under the other type, with a
// reference taken on every key and value. A `Dict` and a `Map<string, V>` are
// one runtime object.
TsMap *ts_dict_from_map(TsMap *m);
void tsi_map_put_entry(TsMap *m, int64_t i, void *ks, void *val);
void tsi_map_put_key(TsMap *m, int64_t i, void *ks);
uint64_t tsi_map_word(const TsMap *m, int64_t i);
// One release of a key, through whichever pair the key kind names. What
// `runtime/clone.c` needs it for is that `ts_map_insert` takes a reference of
// its own, so the copy the walk made is one reference too many.
void tsi_map_key_drop(TsMap *m, void *k);
void ts_map_dup(TsMap *m);
void ts_map_drop(TsMap *m);
void tsi_map_trace(TsMap *m, TsTrace *t);
void tsi_map_release(TsMap *m);
void tsi_map_free_blocks(TsMap *m);

// Source-backed cursors share the same driver and ownership as array cursors.
// State lives inline after the iterator and is released by its source.
// A successful next writes an owned value; the shared driver releases it
// after the consumer advances. A done result leaves the position unchanged
// unless the source declares completion terminal.
typedef struct TsIterSource {
  size_t state_size;
  // Web IDL cursors may resume after a done result; ECMAScript cursors do not.
  int32_t terminal;
  int32_t (*next)(void *state, int64_t position, uint64_t *value);
  void (*drop)(void *state);
  void (*close)(void *state);
} TsIterSource;
TsIter *tsi_iter_source_new(const TsIterSource *source, const TsElemOps *elements);
void *tsi_iter_source_state(TsIter *iterator);

TsIter *ts_iter_new(TsArray *a);
// A cursor over a table's entries in place, with the element built by the
// callback out of the entry's fields. `ts_map_iter` and `ts_map_iter_values`
// hand the callback a reference to the value it owns; `ts_map_iter_keys`
// takes none, its callback reading the key alone. The first builds an
// `unknown`, the other two the typed element.
TsIter *ts_map_iter(TsMap *map, uint64_t (*box)(double, void *, uint64_t), const TsElemOps *elements);
TsIter *ts_map_iter_values(TsMap *map, uint64_t (*box)(double, void *, uint64_t), const TsElemOps *elements);
TsIter *ts_map_iter_keys(TsMap *map, uint64_t (*box)(double, void *, uint64_t), const TsElemOps *elements);
// The same where the callback reads a half as an `unknown`: `boxed` says
// which, bit zero the key and bit one the value, and the cursor boxes those
// by what the table holds, which a `Map<any, any>` narrowed out of an
// `unknown` needs.
TsIter *ts_map_iter_boxed(TsMap *map, uint64_t (*box)(double, void *, uint64_t), const TsElemOps *elements,
                          int32_t values, int32_t boxed);
void ts_iter_dup(TsIter *it);
void ts_iter_drop(TsIter *it);
void *ts_iter_next_slot(TsIter *it);
int64_t tsi_iter_slot_width(const TsIter *it);

// The hash a table looks a string up by, for a caller that has the bytes in
// cache already and would rather fill `TsString::hash` there than have the
// table walk them a second time. `crates/ferrits/src/emit.rs::str_hash` computes the same
// answer for a literal and `runtime/tests/hash.c` holds the two together.
uint32_t tsi_hash_bytes(const char *p, int64_t n);

extern const TsElemOps ts_elem_str;
extern const TsElemOps ts_elem_map;
extern const TsElemOps ts_elem_rec;
extern const TsElemOps ts_elem_f64;
extern const TsElemOps ts_elem_int;
extern const TsElemOps ts_elem_bool;
extern const TsElemOps ts_elem_opt_num;
extern const TsElemOps ts_elem_nothing;
extern const TsElemOps ts_elem_array;
extern const TsElemOps ts_elem_iter;

#endif
void ts_map_extend(TsMap *into, TsMap *from);
// A record read out of a document keeps a property whose value its type does
// not hold as poisoned: see `MAP_POISONED` in `collections.c`.
void ts_map_poison_str(TsMap *m, TsString *key, void *cell);
void ts_map_missed_str(TsMap *m, TsString *key);
void ts_map_whole(TsMap *m);
int32_t ts_map_has_str(TsMap *m, TsString *key);

// The set operations the 2025 standard adds. Each answers a new set and
// changes neither argument; `collections.c` carries which of the two decides
// the order, which is not always the receiver.
TsMap *ts_set_union(TsMap *a, TsMap *b);
TsMap *ts_set_intersection(TsMap *a, TsMap *b);
TsMap *ts_set_difference(TsMap *a, TsMap *b);
TsMap *ts_set_symmetric_difference(TsMap *a, TsMap *b);
int32_t ts_set_is_subset_of(TsMap *a, TsMap *b);
int32_t ts_set_is_superset_of(TsMap *a, TsMap *b);
int32_t ts_set_is_disjoint_from(TsMap *a, TsMap *b);

void tsi_map_set_enumerable(TsMap *m, TsString *key, int enumerable);
TsArray *ts_map_own_names(TsMap *m);
TsArray *ts_record_keys(TsMap *m);
TsArray *ts_record_values(TsMap *m);
