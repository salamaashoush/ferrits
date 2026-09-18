// Ordered duplicate-preserving entries for the FormData interface.
#include "formdata.h"
#include "blob.h"
#include "except.h"
#include "text.h"
#include "http.h"
#include "message.h"
#include "url.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>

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

// ------------------------------------------------------------- the wire
//
// `multipart/form-data` as undici writes it, which is what `fetch` sends for
// a `FormData` body and what `formData()` reads back off a request: one part
// per entry, the disposition carrying the name and, for a file, its name and
// media type, and a boundary of undici's own shape.

// `memmem`, which is not on every libc this compiles against.
static const char *find_bytes(const char *hay, size_t n, const char *needle, size_t m) {
  if (m == 0) return hay;
  if (n < m) return NULL;
  for (size_t i = 0; i + m <= n; i++) {
    if (hay[i] == needle[0] && memcmp(hay + i, needle, m) == 0) return hay + i;
  }
  return NULL;
}

static TsString *str_of(const char *p, size_t n) {
  char *b = tsi_bump_k(n + 1, TS_K_STR_DATA);
  memcpy(b, p, n);
  b[n] = '\0';
  return tsi_str_alloc(b, (int64_t)n);
}

static void put(TsArray *a, const void *p, size_t n) {
  tsi_array_reserve(a, a->len + (int64_t)n);
  memcpy(a->data + a->len, p, n);
  a->len += (int64_t)n;
}

static void puts_(TsArray *a, const char *s) { put(a, s, strlen(s)); }

// A name or a file name in a disposition, escaped the way the standard says
// and undici does: a newline, a carriage return and a quote are the three
// bytes that would end the field early.
static void put_escaped(TsArray *a, TsString *s) {
  const char *p = tsi_bytes(s);
  for (int64_t i = 0; i < s->len; i++) {
    char ch = p[i];
    if (ch == '\n') puts_(a, "%0A");
    else if (ch == '\r') puts_(a, "%0D");
    else if (ch == '"') puts_(a, "%22");
    else put(a, &ch, 1);
  }
}

// `----formdata-undici-0` and eleven digits, which is the boundary undici
// makes and the one a server that reads them by shape has seen.
TsString *ts_formdata_boundary(void) {
  unsigned char rnd[11];
  tsi_random_bytes(rnd, sizeof rnd);
  char text[40];
  memcpy(text, "----formdata-undici-0", 21);
  for (int i = 0; i < 11; i++) text[21 + i] = (char)('0' + rnd[i] % 10);
  text[32] = '\0';
  return ts_str_new_lit(text);
}

TsArray *ts_formdata_encode(TsFormData *form, TsString *boundary) {
  form = receiver(form);
  TsArray *out = ts_array_new(1, 0, NULL);
  const char *b = tsi_bytes(boundary);
  for (int64_t i = 0; i < form->entries->len; i++) {
    FormEntry e = entry_at(form, i);
    puts_(out, "--");
    puts_(out, b);
    puts_(out, "\r\nContent-Disposition: form-data; name=\"");
    put_escaped(out, e.name);
    uintptr_t tag = (uintptr_t)e.value & 7;
    void *bare = (void *)((uintptr_t)e.value & ~(uintptr_t)7);
    if (tag == form->file_tag) {
      TsBlob *file = bare;
      puts_(out, "\"; filename=\"");
      TsString *name = ts_file_name(file);
      put_escaped(out, name);
      ts_str_drop(name);
      puts_(out, "\"\r\nContent-Type: ");
      TsString *type = tsi_blob_type(file);
      if (type && type->len) puts_(out, tsi_bytes(type));
      else puts_(out, "application/octet-stream");
      puts_(out, "\r\n\r\n");
      int64_t parts = tsi_blob_parts(file);
      for (int64_t k = 0; k < parts; k++) {
        int64_t n = 0;
        const char *p = tsi_blob_part(file, k, &n);
        if (n) put(out, p, (size_t)n);
      }
    } else {
      // A string's line endings go over as CRLF whichever way they were
      // written, which is what undici does to them.
      TsString *value = bare;
      puts_(out, "\"\r\n\r\n");
      const char *p = tsi_bytes(value);
      for (int64_t k = 0; k < value->len; k++) {
        if (p[k] == '\r') {
          puts_(out, "\r\n");
          if (k + 1 < value->len && p[k + 1] == '\n') k++;
        } else if (p[k] == '\n') {
          puts_(out, "\r\n");
        } else {
          put(out, p + k, 1);
        }
      }
    }
    puts_(out, "\r\n");
  }
  puts_(out, "--");
  puts_(out, b);
  puts_(out, "--\r\n");
  return out;
}

// The media type a multipart body goes out under, set where the program
// wrote none, which is node's rule: one it wrote wins, and the body is then
// its problem.
void ts_formdata_content_type(TsHeaders *headers, TsString *boundary) {
  TsString *name = ts_str_new_lit("content-type");
  if (!ts_headers_has(headers, name)) {
    char text[80];
    snprintf(text, sizeof text, "multipart/form-data; boundary=%s", tsi_bytes(boundary));
    TsString *value = ts_str_new_lit(text);
    ts_headers_append(headers, name, value);
    ts_str_drop(value);
  }
  ts_str_drop(name);
}

// The `boundary` parameter of a `multipart/form-data` media type, quoted or
// bare, as a slice of it.
static const char *boundary_of(const char *ctype, size_t n, size_t *len) {
  const char *end = ctype + n;
  const char *at = ctype;
  while (at + 9 < end) {
    const char *p = memchr(at, 'b', (size_t)(end - at));
    if (!p || p + 9 > end) return NULL;
    if (strncasecmp(p, "boundary=", 9) == 0) {
      p += 9;
      int quoted = p < end && *p == '"';
      if (quoted) p++;
      const char *q = p;
      while (q < end && *q != ';' && *q != ' ' && *q != '\r' && *q != '\n' && !(quoted && *q == '"')) q++;
      *len = (size_t)(q - p);
      return *len ? p : NULL;
    }
    at = p + 1;
  }
  return NULL;
}

// One parameter of a `Content-Disposition`, `name` or `filename`, unquoted.
static int disposition_param(const char *h, size_t n, const char *key, const char **out, size_t *len) {
  size_t kn = strlen(key);
  const char *end = h + n;
  const char *at = h;
  while (at + kn + 1 < end) {
    const char *p = memchr(at, key[0], (size_t)(end - at));
    if (!p || p + kn + 1 > end) return 0;
    int boundary_before = p == h || p[-1] == ';' || p[-1] == ' ';
    if (boundary_before && strncasecmp(p, key, kn) == 0 && p[kn] == '=') {
      p += kn + 1;
      if (p < end && *p == '"') {
        p++;
        const char *q = memchr(p, '"', (size_t)(end - p));
        if (!q) return 0;
        *out = p;
        *len = (size_t)(q - p);
      } else {
        const char *q = p;
        while (q < end && *q != ';') q++;
        *out = p;
        *len = (size_t)(q - p);
      }
      return 1;
    }
    at = p + 1;
  }
  return 0;
}

// `%0A`, `%0D` and `%22` back to the bytes they stood for.
static TsString *disposition_value(const char *p, size_t n) {
  char *buf = malloc(n + 1);
  if (!buf) trap("out of memory reading form data");
  size_t o = 0;
  for (size_t i = 0; i < n; i++) {
    if (p[i] == '%' && i + 2 < n) {
      if (strncasecmp(p + i, "%0A", 3) == 0) { buf[o++] = '\n'; i += 2; continue; }
      if (strncasecmp(p + i, "%0D", 3) == 0) { buf[o++] = '\r'; i += 2; continue; }
      if (strncasecmp(p + i, "%22", 3) == 0) { buf[o++] = '"'; i += 2; continue; }
    }
    buf[o++] = p[i];
  }
  buf[o] = '\0';
  TsString *s = str_of(buf, o);
  free(buf);
  return s;
}

// A body read back into a `FormData`: multipart by its boundary, or the
// urlencoded form, which is what a `<form>` without files posts. Answers
// NULL with `why` for a body that is neither, which `formData()` rejects
// with as node does.
TsFormData *tsi_formdata_parse(const char *body, size_t n, const char *ctype, size_t ctype_len,
                               const TsElemOps *values, int32_t string_tag, int32_t file_tag,
                               const char **why) {
  *why = NULL;
  if (ctype_len >= 33 && strncasecmp(ctype, "application/x-www-form-urlencoded", 33) == 0) {
    TsFormData *form = ts_formdata_new(values, string_tag, file_tag);
    TsString *text = str_of(body, n);
    TsParams *params = ts_params_new(text);
    ts_str_drop(text);
    TsArray *keys = ts_params_keys(params);
    TsArray *vals = ts_params_values(params);
    for (int64_t i = 0; i < keys->len; i++) {
      TsString *k = ts_load_ptr(keys->data + i * keys->elem_size);
      TsString *v = ts_load_ptr(vals->data + i * vals->elem_size);
      ts_formdata_put(form, k, v, 0, NULL, 0);
    }
    ts_array_drop(keys);
    ts_array_drop(vals);
    ts_params_drop(params);
    return form;
  }
  if (ctype_len < 19 || strncasecmp(ctype, "multipart/form-data", 19) != 0) {
    *why = "Content-Type was not one of \"multipart/form-data\" or "
           "\"application/x-www-form-urlencoded\".";
    return NULL;
  }
  size_t blen = 0;
  const char *bnd = boundary_of(ctype, ctype_len, &blen);
  if (!bnd) {
    *why = "Could not parse content as FormData.";
    return NULL;
  }
  // The delimiter is `--boundary`, at the start and after each part's CRLF.
  size_t dlen = blen + 2;
  char *delim = malloc(dlen + 1);
  if (!delim) trap("out of memory reading form data");
  memcpy(delim, "--", 2);
  memcpy(delim + 2, bnd, blen);
  delim[dlen] = '\0';
  TsFormData *form = ts_formdata_new(values, string_tag, file_tag);
  const char *end = body + n;
  const char *at = body;
  // The preamble, up to the first delimiter.
  const char *d = find_bytes(at, (size_t)(end - at), delim, dlen);
  if (!d) goto malformed;
  at = d + dlen;
  for (;;) {
    if (at + 2 <= end && at[0] == '-' && at[1] == '-') break;
    if (at + 2 <= end && at[0] == '\r' && at[1] == '\n') at += 2;
    else goto malformed;
    // The part's head, up to the blank line.
    const char *hend = find_bytes(at, (size_t)(end - at), "\r\n\r\n", 4);
    if (!hend) goto malformed;
    const char *name = NULL;
    size_t name_len = 0;
    const char *filename = NULL;
    size_t filename_len = 0;
    int has_filename = 0;
    const char *ptype = NULL;
    size_t ptype_len = 0;
    const char *line = at;
    while (line < hend) {
      const char *lend = find_bytes(line, (size_t)(hend - line), "\r\n", 2);
      if (!lend) lend = hend;
      size_t ll = (size_t)(lend - line);
      if (ll > 20 && strncasecmp(line, "content-disposition:", 20) == 0) {
        disposition_param(line + 20, ll - 20, "name", &name, &name_len);
        has_filename = disposition_param(line + 20, ll - 20, "filename", &filename, &filename_len);
      } else if (ll > 13 && strncasecmp(line, "content-type:", 13) == 0) {
        ptype = line + 13;
        ptype_len = ll - 13;
        while (ptype_len && *ptype == ' ') { ptype++; ptype_len--; }
      }
      line = lend + 2;
    }
    if (!name) goto malformed;
    const char *pbody = hend + 4;
    // The part's bytes run to the CRLF before the next delimiter.
    const char *next = NULL;
    for (const char *scan = pbody; scan + dlen + 2 <= end; scan++) {
      const char *cand = find_bytes(scan, (size_t)(end - scan), delim, dlen);
      if (!cand) break;
      if (cand >= pbody + 2 && cand[-2] == '\r' && cand[-1] == '\n') {
        next = cand;
        break;
      }
      scan = cand;
    }
    if (!next) goto malformed;
    size_t plen = (size_t)(next - 2 - pbody);
    TsString *key = disposition_value(name, name_len);
    if (has_filename) {
      TsString *type = ptype_len ? str_of(ptype, ptype_len) : ts_str_new_lit("");
      TsBlob *blob = tsi_blob_of(pbody, (int64_t)plen, type);
      TsString *fname = disposition_value(filename, filename_len);
      ts_formdata_put(form, key, blob, 1, fname, 0);
      ts_str_drop(fname);
      ts_blob_drop(blob);
      ts_str_drop(type);
    } else {
      TsString *value = str_of(pbody, plen);
      ts_formdata_put(form, key, value, 0, NULL, 0);
      ts_str_drop(value);
    }
    ts_str_drop(key);
    at = next + dlen;
  }
  free(delim);
  return form;
malformed:
  free(delim);
  ts_formdata_drop(form);
  *why = "Could not parse content as FormData.";
  return NULL;
}
