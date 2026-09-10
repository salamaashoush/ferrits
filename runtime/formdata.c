// Ordered duplicate-preserving entries for the FormData interface.
#include "formdata.h"
#include "blob.h"
#include "except.h"
#include "text.h"

#include <string.h>

typedef struct FormEntry {
  TsString *name;
  void *value;
} FormEntry;

struct TsFormData {
  int32_t rc;
  int32_t kind;
  TsArray *entries;
  const TsElemOps *values;
  uintptr_t string_tag;
  uintptr_t file_tag;
};

// TsArray exposes byte storage. Copying the record keeps these accesses
// valid without requiring callers to promise an alignment or aliasing type.
static FormEntry entry_at(TsFormData *form, int64_t index) {
  FormEntry entry;
  memcpy(&entry, form->entries->data + index * (int64_t)sizeof(entry), sizeof(entry));
  return entry;
}

static void entry_set(TsFormData *form, int64_t index, FormEntry entry) {
  memcpy(form->entries->data + index * (int64_t)sizeof(entry), &entry, sizeof(entry));
}

static TsFormData *receiver(TsFormData *form) {
  if (!form || (void *)form == tsi_null)
    tsi_throw_named("TypeError", "FormData method called on null or undefined");
  return form;
}

TsFormData *ts_formdata_new(const TsElemOps *values, int32_t string_tag, int32_t file_tag) {
  TsFormData *form = ts_alloc(sizeof(*form));
  form->rc = 1;
  form->kind = TS_OBJ_FORMDATA;
  // The array manages capacity; entry ownership is the two operations below.
  form->entries = ts_array_new(sizeof(FormEntry), 0, NULL);
  form->values = values;
  form->string_tag = (uintptr_t)string_tag;
  form->file_tag = (uintptr_t)file_tag;
  return form;
}

void ts_formdata_dup(void *value) {
  TsFormData *form = value;
  if (form && form->rc != TS_RC_PERSISTENT) form->rc++;
}

static void drop_entry(TsFormData *form, FormEntry entry) {
  ts_str_drop(entry.name);
  if (form->values->drop) form->values->drop(entry.value);
}

void ts_formdata_drop(void *value) {
  TsFormData *form = value;
  if (!form || form->rc == TS_RC_PERSISTENT || --form->rc > 0) return;
  for (int64_t i = 0; i < form->entries->len; i++) drop_entry(form, entry_at(form, i));
  ts_array_drop(form->entries);
  ts_free(form, sizeof(*form));
}

TS_ELEM_OPS(ts_elem_formdata, void, ts_formdata_dup, ts_formdata_drop);

static int matches(FormEntry entry, TsString *name) {
  return ts_str_cmp(entry.name, name) == 0;
}

// Remove matches in one stable compaction. Replacement keeps the first
// match's position, so entries with other names retain their relative order.
static void remove_entries(TsFormData *form, TsString *name, int64_t keep) {
  int64_t out = 0;
  for (int64_t i = 0; i < form->entries->len; i++) {
    FormEntry entry = entry_at(form, i);
    if (i != keep && matches(entry, name)) drop_entry(form, entry);
    else entry_set(form, out++, entry);
  }
  form->entries->len = out;
}

void ts_formdata_check_value(int32_t blob, int32_t filename_given) {
  if (!blob && filename_given)
    tsi_throw_named("TypeError", "FormData filename requires a Blob value");
}

void ts_formdata_put(TsFormData *form, TsString *name, void *value,
                     int32_t blob, TsString *filename, int32_t replace) {
  form = receiver(form);
  FormEntry entry;
  entry.name = ts_str_to_well_formed(name);
  if (blob) {
    TsString *normalized = filename ? ts_str_to_well_formed(filename) : NULL;
    TsBlob *file = tsi_blob_as_file(value, normalized);
    ts_str_drop(normalized);
    entry.value = (void *)((uintptr_t)file | form->file_tag);
  } else {
    TsString *string = ts_str_to_well_formed(value);
    entry.value = (void *)((uintptr_t)string | form->string_tag);
  }
  if (replace) {
    for (int64_t i = 0; i < form->entries->len; i++) {
      if (!matches(entry_at(form, i), entry.name)) continue;
      drop_entry(form, entry_at(form, i));
      entry_set(form, i, entry);
      remove_entries(form, entry.name, i);
      return;
    }
  }
  memcpy(ts_array_push_slot(form->entries), &entry, sizeof(entry));
}

void ts_formdata_delete(TsFormData *form, TsString *name) {
  form = receiver(form);
  TsString *normalized = ts_str_to_well_formed(name);
  remove_entries(form, normalized, -1);
  ts_str_drop(normalized);
}

static int64_t find_entry(TsFormData *form, TsString *name) {
  for (int64_t i = 0; i < form->entries->len; i++) {
    if (matches(entry_at(form, i), name)) return i;
  }
  return -1;
}

int32_t ts_formdata_has(TsFormData *form, TsString *name) {
  form = receiver(form);
  TsString *normalized = ts_str_to_well_formed(name);
  int32_t found = find_entry(form, normalized) >= 0;
  ts_str_drop(normalized);
  return found;
}

void *ts_formdata_get(TsFormData *form, TsString *name) {
  form = receiver(form);
  TsString *normalized = ts_str_to_well_formed(name);
  int64_t index = find_entry(form, normalized);
  ts_str_drop(normalized);
  if (index < 0) return tsi_null;
  void *value = entry_at(form, index).value;
  if (form->values->dup) form->values->dup(value);
  return value;
}

TsArray *ts_formdata_get_all(TsFormData *form, TsString *name) {
  form = receiver(form);
  TsString *normalized = ts_str_to_well_formed(name);
  TsArray *out = ts_array_new(sizeof(void *), 0, form->values);
  for (int64_t i = 0; i < form->entries->len; i++) {
    if (!matches(entry_at(form, i), normalized)) continue;
    void *value = entry_at(form, i).value;
    if (form->values->dup) form->values->dup(value);
    memcpy(ts_array_push_slot(out), &value, sizeof(value));
  }
  ts_str_drop(normalized);
  return out;
}

// The cursor state lives inside the shared iterator allocation.
typedef struct FormCursor {
  TsFormData *form;
  int32_t mode;
  void *(*pair)(TsString *, void *);
} FormCursor;

static int32_t form_step(void *state, int64_t index, uint64_t *out) {
  FormCursor *cursor = state;
  TsFormData *form = cursor->form;
  if (index >= form->entries->len) return 0;
  FormEntry entry = entry_at(form, index);
  void *value;
  if (cursor->mode == 0) {
    value = entry.name;
    ts_str_dup(value);
  } else if (cursor->mode == 1) {
    value = entry.value;
    if (form->values->dup) form->values->dup(value);
  } else {
    value = cursor->pair(entry.name, entry.value);
  }
  memcpy(out, &value, sizeof(value));
  return 1;
}

static void form_cursor_drop(void *state) {
  FormCursor *cursor = state;
  ts_formdata_drop(cursor->form);
}

static const TsIterSource form_source = {
  sizeof(FormCursor), 0, form_step, form_cursor_drop, NULL
};

TsIter *ts_formdata_iter(TsFormData *form, int32_t mode,
                         void *(*pair)(TsString *, void *), const TsElemOps *elements) {
  form = receiver(form);
  TsIter *iterator = tsi_iter_source_new(&form_source, elements);
  FormCursor *cursor = tsi_iter_source_state(iterator);
  cursor->form = form;
  cursor->mode = mode;
  cursor->pair = pair;
  ts_formdata_dup(form);
  return iterator;
}
