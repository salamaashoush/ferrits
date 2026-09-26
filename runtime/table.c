// `console.table`, which is node's `lib/internal/cli_table.js`.
//
// The box-drawing characters and the layout are that file's, including the
// detail that makes a table line up at all: a column is as wide as its widest
// cell measured in *display* columns, not bytes and not code points, so a CJK
// ideograph counts two and a combining mark counts none.
//
// The compiler decides the columns where the rows' type does: an array of
// anything but objects has a single `Values` column, and a map has `Key` and
// `Values`. An array of objects is node's own rule, every property any row has
// in the order the rows first name them, because two values of one layout may
// have different properties and define them in different orders; those cells
// arrive by name and are placed when the table is drawn.
#include "buf.h"
#include "rt.h"
#include "text.h"

#include <stdio.h>
#include <string.h>

typedef struct {
  size_t off, len;
  // The width the cell occupies on a terminal, which is what the columns are
  // sized by and is not its length in either bytes or code points.
  size_t width;
} Cell;

static TsBuf text;
static Cell *cells;
static size_t ncells, ccells;
static size_t ncols;
// How many cells have been pushed into the row being built, so a row that ends
// early is padded rather than shifting the ones after it.
static size_t row_fill;
// The rows begun, and the cells that name their column rather than fill the
// next position: the names in the order first met, and each cell with its row
// and its name's place among them.
static size_t rows_begun;
typedef struct {
  size_t row, key;
  Cell cell;
} Named;
static Cell *names;
static size_t nnames, cnames;
static Named *named;
static size_t nnamed, cnamed;

static void cells_push(size_t off, size_t len, size_t width) {
  if (ncells == ccells) {
    ccells = ccells ? ccells * 2 : 32;
    Cell *grown = realloc(cells, ccells * sizeof(Cell));
    if (!grown) trap("out of memory building a table");
    cells = grown;
  }
  cells[ncells].off = off;
  cells[ncells].len = len;
  cells[ncells].width = width;
  ncells++;
}

// node's `isFullWidthCodePoint`, derived from EastAsianWidth.txt.
static int full_width(uint32_t c) {
  return c >= 0x1100
         && (c <= 0x115f || c == 0x2329 || c == 0x232a
             || (c >= 0x2e80 && c <= 0x3247 && c != 0x303f)
             || (c >= 0x3250 && c <= 0x4dbf) || (c >= 0x4e00 && c <= 0xa4c6)
             || (c >= 0xa960 && c <= 0xa97c) || (c >= 0xac00 && c <= 0xd7a3)
             || (c >= 0xf900 && c <= 0xfaff) || (c >= 0xfe10 && c <= 0xfe19)
             || (c >= 0xfe30 && c <= 0xfe6b) || (c >= 0xff01 && c <= 0xff60)
             || (c >= 0xffe0 && c <= 0xffe6) || (c >= 0x1b000 && c <= 0x1b001)
             || (c >= 0x1f200 && c <= 0x1f251) || (c >= 0x1f300 && c <= 0x1f64f)
             || (c >= 0x20000 && c <= 0x3fffd));
}

// node's `isZeroWidthCodePoint`: control codes, combining marks and the
// variation selectors, none of which advance the cursor.
static int zero_width(uint32_t c) {
  return c <= 0x1f || (c >= 0x7f && c <= 0x9f) || (c >= 0x300 && c <= 0x36f)
         || (c >= 0x200b && c <= 0x200f) || (c >= 0x20d0 && c <= 0x20ff)
         || (c >= 0xfe00 && c <= 0xfe0f) || (c >= 0xfe20 && c <= 0xfe2f)
         || (c >= 0xe0100 && c <= 0xe01ef);
}

static size_t display_width(const char *d, size_t n) {
  size_t w = 0;
  for (size_t i = 0; i < n;) {
    // `adv` is how many bytes the sequence is, not a flag: passing zero here
    // decoded every character as if it were four bytes long and every width
    // came out too big.
    int adv = utf8_adv((unsigned char)d[i]);
    uint32_t cp = tsi_utf8_decode(d + i, adv);
    i += (size_t)adv;
    if (full_width(cp)) w += 2;
    else if (!zero_width(cp)) w += 1;
  }
  return w;
}

void ts_table_begin(void) {
  tsi_buf_reset(&text);
  ncells = 0;
  ncols = 0;
  row_fill = 0;
  rows_begun = 0;
  nnames = 0;
  nnamed = 0;
}

// A column header. Every one is pushed before the first row, so their count is
// the row width.
void ts_table_col(TsString *s) {
  const char *d = ts_str_flatten(s);
  size_t n = (size_t)s->len;
  cells_push(tsi_buf_put(&text, d, n), n, display_width(d, n));
  ncols++;
}

// A row begins; whatever the last one did not fill is padded with the empty
// cells node writes for a property a row does not have.
void ts_table_row(void) {
  while (ncols && row_fill % ncols != 0) {
    cells_push(0, 0, 0);
    row_fill++;
  }
  row_fill = 0;
  rows_begun++;
}

// A cell of the row being built under the property it came from, which is a
// column of its own the first time any row names it.
void ts_table_named(TsString *key, TsString *s) {
  const char *k = ts_str_flatten(key);
  size_t kn = (size_t)key->len;
  size_t at = 0;
  while (at < nnames && !(names[at].len == kn && memcmp(text.data + names[at].off, k, kn) == 0)) at++;
  if (at == nnames) {
    if (nnames == cnames) {
      cnames = cnames ? cnames * 2 : 8;
      Cell *grown = realloc(names, cnames * sizeof(Cell));
      if (!grown) trap("out of memory building a table");
      names = grown;
    }
    names[nnames].off = tsi_buf_put(&text, k, kn);
    names[nnames].len = kn;
    names[nnames].width = display_width(k, kn);
    nnames++;
  }
  if (nnamed == cnamed) {
    cnamed = cnamed ? cnamed * 2 : 32;
    Named *grown = realloc(named, cnamed * sizeof(Named));
    if (!grown) trap("out of memory building a table");
    named = grown;
  }
  const char *d = ts_str_flatten(s);
  size_t n = (size_t)s->len;
  named[nnamed].row = rows_begun;
  named[nnamed].key = at;
  named[nnamed].cell.off = tsi_buf_put(&text, d, n);
  named[nnamed].cell.len = n;
  named[nnamed].cell.width = display_width(d, n);
  nnamed++;
}

// The named cells placed: each row's positional cells and then one for every
// name, the header's being the names, and an empty cell where a row has not
// got the property.
static void place_named(void) {
  if (nnames == 0 || ncols == 0) return;
  while (row_fill % ncols != 0) {
    cells_push(0, 0, 0);
    row_fill++;
  }
  size_t rows = ncells / ncols;
  size_t wide = ncols + nnames;
  Cell *placed = calloc(rows * wide, sizeof(Cell));
  if (!placed) trap("out of memory building a table");
  for (size_t r = 0; r < rows; r++) {
    memcpy(&placed[r * wide], &cells[r * ncols], ncols * sizeof(Cell));
  }
  memcpy(&placed[ncols], names, nnames * sizeof(Cell));
  for (size_t i = 0; i < nnamed; i++) {
    if (named[i].row < rows) placed[named[i].row * wide + ncols + named[i].key] = named[i].cell;
  }
  free(cells);
  cells = placed;
  ncells = ccells = rows * wide;
  ncols = wide;
  row_fill = 0;
  nnames = 0;
  nnamed = 0;
}

// The row number, which node renders through `inspect` and which for a number
// is its digits.
void ts_table_index(int64_t i) {
  char buf[24];
  size_t n = (size_t)tsi_int_to_buf(i, buf);
  cells_push(tsi_buf_put(&text, buf, n), n, n);
  row_fill++;
}

void ts_table_cell(TsString *s) {
  const char *d = ts_str_flatten(s);
  size_t n = (size_t)s->len;
  cells_push(tsi_buf_put(&text, d, n), n, display_width(d, n));
  row_fill++;
}

// The characters are node's, and the comment in `cli_table.js` explains why
// they are spelled out rather than escaped: they are the only non-ASCII in its
// built-in modules and a test exists to keep them working.
#define T_H "\xe2\x94\x80"
#define T_TL "\xe2\x94\x8c"
#define T_TM "\xe2\x94\xac"
#define T_TR "\xe2\x94\x90"
#define T_LM "\xe2\x94\x9c"
#define T_RM "\xe2\x94\xa4"
#define T_MM "\xe2\x94\xbc"
#define T_BL "\xe2\x94\x94"
#define T_BM "\xe2\x94\xb4"
#define T_BR "\xe2\x94\x98"
#define T_V "\xe2\x94\x82"

static TsBuf out;

static void put(const char *p, size_t n) { tsi_buf_put(&out, p, n); }
static void puts_(const char *p) { put(p, strlen(p)); }

static void rule(const size_t *w, const char *left, const char *mid,
                 const char *right) {
  puts_(left);
  for (size_t i = 0; i < ncols; i++) {
    if (i) puts_(mid);
    for (size_t k = 0; k < w[i] + 2; k++) puts_(T_H);
  }
  puts_(right);
  puts_("\n");
}

static void row(const Cell *c, const size_t *w) {
  puts_(T_V " ");
  for (size_t i = 0; i < ncols; i++) {
    if (i) puts_(" " T_V " ");
    put(text.data + c[i].off, c[i].len);
    for (size_t k = c[i].width; k < w[i]; k++) puts_(" ");
  }
  puts_(" " T_V);
  puts_("\n");
}

TsString *ts_table_end(void) {
  place_named();
  if (ncols == 0) return ts_str_new_lit("");
  // The last row, padded the way `ts_table_row` pads the ones before it.
  while (row_fill % ncols != 0) {
    cells_push(0, 0, 0);
    row_fill++;
  }
  size_t rows = ncells / ncols;
  size_t *w = calloc(ncols, sizeof(size_t));
  if (!w) trap("out of memory building a table");
  for (size_t r = 0; r < rows; r++) {
    for (size_t i = 0; i < ncols; i++) {
      size_t cw = cells[r * ncols + i].width;
      if (cw > w[i]) w[i] = cw;
    }
  }
  tsi_buf_reset(&out);
  rule(w, T_TL, T_TM, T_TR);
  row(cells, w);
  rule(w, T_LM, T_MM, T_RM);
  for (size_t r = 1; r < rows; r++) row(&cells[r * ncols], w);
  // The closing rule carries no newline: `console.log` writes one.
  puts_(T_BL);
  for (size_t i = 0; i < ncols; i++) {
    if (i) puts_(T_BM);
    for (size_t k = 0; k < w[i] + 2; k++) puts_(T_H);
  }
  puts_(T_BR);
  free(w);
  char *bytes = tsi_bump_k(out.len + 1, TS_K_STR_DATA);
  memcpy(bytes, out.data, out.len);
  bytes[out.len] = 0;
  return tsi_str_alloc(bytes, (int64_t)out.len);
}
