// `ferrits:tui`: the terminal, over termbox2.
//
// Fifteen helpers and nothing above them. What a program draws with is the
// widget layer in `lib/@ferrits/tui/`, which is TypeScript this compiler compiles: a
// layout solver and a `Block` written here would be C nobody can inline into
// the program calling it, where the same code compiled with the program is
// monomorphic classes over reference counting with no collector to pause a
// frame. This file is only the part that has to be C, which is the terminal.
//
// The names a program sees are not termbox's. `TB_KEY_ARROW_UP` is 0xffe9 and
// `TB_KEY_CTRL_C` is 3, and a surface that made a program write those numbers
// would be a C header transcribed into TypeScript. An event here carries the
// name node's own `keypress` carries, `"up"` and `"c"` with a modifier bit
// beside it, so the fifty constants stay on this side of the boundary.
#include "collections.h"
#include "except.h"
#include "rt.h"
#include "text.h"

#include "termbox2.h"

#include <errno.h>
#include <limits.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

// The numbers `crates/ferrits/src/api/tui.rs` hands a program as `STYLE_*`, `COLOR_BLACK` and
// `MOD_*`. They are constants there because a call and a relocation per read is
// not what a bit is worth, and that leaves two copies of each; these are what
// stops the copies drifting. A termbox upgrade that moves a bit fails the build
// here rather than the rendering on someone's screen.
static_assert(TB_BOLD == 0x01000000, "STYLE_BOLD in crates/ferrits/src/api/tui.rs");
static_assert(TB_UNDERLINE == 0x02000000, "STYLE_UNDERLINE in crates/ferrits/src/api/tui.rs");
static_assert(TB_REVERSE == 0x04000000, "STYLE_REVERSE in crates/ferrits/src/api/tui.rs");
static_assert(TB_ITALIC == 0x08000000, "STYLE_ITALIC in crates/ferrits/src/api/tui.rs");
static_assert(TB_BLINK == 0x10000000, "STYLE_BLINK in crates/ferrits/src/api/tui.rs");
static_assert(TB_BRIGHT == 0x40000000, "STYLE_BRIGHT in crates/ferrits/src/api/tui.rs");
static_assert(TB_DIM == 0x80000000, "STYLE_DIM in crates/ferrits/src/api/tui.rs");
static_assert(TB_STRIKEOUT == 0x100000000, "STYLE_STRIKEOUT in crates/ferrits/src/api/tui.rs");
static_assert(TB_UNDERLINE_2 == 0x200000000, "STYLE_UNDERLINE_2 in crates/ferrits/src/api/tui.rs");
static_assert(TB_OVERLINE == 0x400000000, "STYLE_OVERLINE in crates/ferrits/src/api/tui.rs");
static_assert(TB_INVISIBLE == 0x800000000, "STYLE_INVISIBLE in crates/ferrits/src/api/tui.rs");
static_assert(TB_HI_BLACK == 0x20000000, "COLOR_BLACK in crates/ferrits/src/api/tui.rs");
static_assert(TB_MOD_ALT == 1, "MOD_ALT in crates/ferrits/src/api/tui.rs");
static_assert(TB_MOD_CTRL == 2, "MOD_CTRL in crates/ferrits/src/api/tui.rs");
static_assert(TB_MOD_SHIFT == 4, "MOD_SHIFT in crates/ferrits/src/api/tui.rs");
static_assert(TB_MOD_MOTION == 8, "MOD_MOTION in crates/ferrits/src/api/tui.rs");

// Whether `tb_init` has run, which is what the exit hook asks. termbox answers
// the same question with `TB_ERR_NOT_INIT`, and reading it out of a failure is
// not the same as knowing.
static int tui_open = 0;

// Whether the program asked for the motion reports a terminal only sends when
// it is told to, which is what hovering needs and what nothing turns off but
// this file.
static int tui_hover = 0;

// The terminal goes back to how it was found however the program leaves.
//
// A TUI that throws past its own shutdown, or calls `process.exit`, otherwise
// leaves the alternate screen up, the cursor hidden and the tty in raw mode:
// the shell that gets it back is unusable and the user has to type `reset`
// blind. termbox installs no such hook, and this is the whole of the fix.
// Whether `DECSCUSR` has been sent, so the shape can be put back on the way
// out and not otherwise: a program that never asked should not have its
// terminal's cursor reset either.
static int tui_cursor_styled = 0;

static void tsi_tui_restore(void) {
  if (tui_open) {
    tui_open = 0;
    // termbox's own teardown turns off 1000, 1002, 1015 and 1006 and has never
    // heard of 1003, so a program that asked for hover has to take it back
    // itself or leave the shell reporting every mouse move as garbage.
    if (tui_hover) {
      tb_send("\x1b[?1003l", 8);
      tui_hover = 0;
    }
    // A cursor left as a bar is a shell whose cursor is a bar afterwards, and
    // nothing else puts it back: `DECSCUSR` is not one of the modes termbox
    // saved on the way in, because termbox has never heard of it.
    if (tui_cursor_styled) {
      tb_send("\x1b[0 q", 5);
      tui_cursor_styled = 0;
    }
    tb_shutdown();
  }
}

// What a termbox failure says, in a sentence naming the call.
[[noreturn]] static void tsi_tui_fail(const char *what, int rv) {
  char msg[256];
  snprintf(msg, sizeof msg, "%s: %s", what, tb_strerror(rv));
  tsi_throw_message(msg);
}

void ts_tui_init(void) {
  if (tui_open) return;
  // `/dev/tty` first, because that is the terminal whatever the program's own
  // descriptors were redirected to: `prog > out.txt` still draws, which is what
  // every terminal program does.
  //
  // A process with no controlling terminal has no `/dev/tty` to open, and that
  // is not a machine without a terminal: a pty opened by a parent that did not
  // hand it over is one, and so is anything under a supervisor. termbox refuses
  // there, so the standard descriptors are the fallback, and only where one of
  // them is a terminal, since writing escape codes into a pipe is worse than
  // saying so.
  int rv = tb_init();
  if (rv != TB_OK && (isatty(0) || isatty(1))) rv = tb_init_rwfd(0, 1);
  if (rv != TB_OK) tsi_tui_fail("the terminal could not be opened", rv);
  tui_open = 1;
  // Truecolor and the style attributes, which is what `TB_OPT_ATTR_W 64` was
  // compiled in for; the default is the sixteen ANSI colours. A terminal that
  // cannot do it renders the nearest it has, which every one of them does.
  tb_set_output_mode(TB_OUTPUT_TRUECOLOR);
  atexit(tsi_tui_restore);
}

void ts_tui_shutdown(void) { tsi_tui_restore(); }

double ts_tui_width(void) { return tui_open ? (double)tb_width() : 0.0; }
double ts_tui_height(void) { return tui_open ? (double)tb_height() : 0.0; }

void ts_tui_clear(void) { tb_clear(); }

// The codepoints of one grapheme cluster. A cell holds one glyph, and what is
// past this bound is not a glyph any terminal draws.
#define TUI_CLUSTER_MAX 32

void ts_tui_set_cell(double x, double y, TsString *ch, double fg, double bg) {
  uint32_t cluster[TUI_CLUSTER_MAX];
  size_t n = 0;
  // The first cluster and not the first codepoint: `setCell(x, y, "é", ...)`
  // is one cell whether that was written as one codepoint or as two, and a
  // caller that passes a whole word gets its first glyph rather than its first
  // byte's worth.
  tb_cluster_next(tsi_cstr(ch), cluster, TUI_CLUSTER_MAX, &n, NULL);
  if (n == 0) cluster[n++] = ' ';
  // Out of bounds is clipping rather than a failure, which is what a list
  // scrolled past its area is.
  tb_set_cell_ex((int)x, (int)y, cluster, n, (uintattr_t)fg, (uintattr_t)bg);
}

// Every cell of a rectangle, in one call.
//
// A widget's background, a highlighted row and a gauge's bar are all this, and
// through `setCell` they were a call across the boundary per cell: an 80x24
// background cost 1920 of them and one decode of the same string each time.
// Here the cluster is decoded once and the loop is C.
void ts_tui_fill_rect(double x, double y, double w, double h, TsString *ch,
                      double fg, double bg) {
  uint32_t cluster[TUI_CLUSTER_MAX];
  size_t n = 0;
  tb_cluster_next(tsi_cstr(ch), cluster, TUI_CLUSTER_MAX, &n, NULL);
  if (n == 0) cluster[n++] = ' ';
  int x0 = (int)x, y0 = (int)y;
  int x1 = x0 + (int)w, y1 = y0 + (int)h;
  // Clipped here rather than a bounds check per cell inside termbox: the rows
  // and columns outside the screen are not visited at all.
  if (x0 < 0) x0 = 0;
  if (y0 < 0) y0 = 0;
  if (x1 > tb_width()) x1 = tb_width();
  if (y1 > tb_height()) y1 = tb_height();
  for (int cy = y0; cy < y1; cy++) {
    for (int cx = x0; cx < x1; cx++) {
      tb_set_cell_ex(cx, cy, cluster, n, (uintattr_t)fg, (uintattr_t)bg);
    }
  }
}

// The style of a rectangle of cells, changed without touching what is in them.
//
// This is what layering amounts to in a terminal. There is no transparency and
// no compositor: a popup is drawn after what it covers, on the same frame. What
// a modal wants beyond that is for the screen behind it to recede, and that
// means restyling cells whose characters it does not know and must not lose.
//
// `add_fg` is or-ed into each cell's foreground, which is how an attribute such
// as dim is added without replacing the colour; `set_bg` replaces the
// background where `has_bg` says to. Reaching into the back buffer is the only
// way to do either: every other entry point wants the character as well, and
// the character is precisely what is being preserved.
void ts_tui_restyle(double x, double y, double w, double h, double add_fg,
                    double set_bg, int32_t has_bg) {
  struct tb_cell *buf = tb_cell_buffer();
  if (!buf) return;
  int cols = tb_width(), rows = tb_height();
  if (cols <= 0 || rows <= 0) return;
  int x0 = (int)x, y0 = (int)y;
  int x1 = x0 + (int)w, y1 = y0 + (int)h;
  if (x0 < 0) x0 = 0;
  if (y0 < 0) y0 = 0;
  if (x1 > cols) x1 = cols;
  if (y1 > rows) y1 = rows;
  for (int cy = y0; cy < y1; cy++) {
    for (int cx = x0; cx < x1; cx++) {
      struct tb_cell *c = &buf[cy * cols + cx];
      c->fg |= (uintattr_t)add_fg;
      if (has_bg) c->bg = (uintattr_t)set_bg;
    }
  }
}

// One cell from a codepoint rather than a string.
//
// What a braille canvas draws with: `String.fromCodePoint(0x2800 + bits)`
// allocates a string per cell and then has it decoded straight back, which for
// a chart is one allocation per plotted cell per frame.
void ts_tui_set_cell_code(double x, double y, double code, double fg,
                          double bg) {
  uint32_t cp = (uint32_t)code;
  tb_set_cell((int)x, (int)y, cp, (uintattr_t)fg, (uintattr_t)bg);
}

double ts_tui_print(double x, double y, double fg, double bg, TsString *s,
                    double max_cols) {
  size_t w = 0;
  int max = max_cols >= (double)INT_MAX ? INT_MAX : (int)max_cols;
  if (max < 0) max = 0;
  tb_print_bounded((int)x, (int)y, (uintattr_t)fg, (uintattr_t)bg, &w,
                   tsi_cstr(s), max);
  return (double)w;
}

// A string as its grapheme clusters, which is what editing a line of text has
// to move over.
//
// Not codepoints: backspace over a family emoji would take one person off it,
// and over `é` written as `e` plus a combining acute it would leave a bare
// accent. Not characters either, for the same reason. The walk is the one that
// draws, so what a text field deletes is exactly what it drew.
TsArray *ts_tui_graphemes(TsString *str, const TsElemOps *ops) {
  uint32_t cluster[TUI_CLUSTER_MAX];
  const char *s = tsi_cstr(str);
  TsArray *out = ts_array_new((int64_t)sizeof(void *), 0, ops);
  size_t n = 0;
  int used;
  while ((used = tb_cluster_next(s, cluster, TUI_CLUSTER_MAX, &n, NULL)) > 0) {
    char buf[TUI_CLUSTER_MAX * 4 + 1];
    int at = 0;
    for (size_t i = 0; i < n; i++) at += tsi_utf8_encode(cluster[i], buf + at);
    buf[at] = 0;
    TsString *piece = ts_str_new_lit(buf);
    memcpy(ts_array_push_slot(out), &piece, sizeof piece);
    s += used;
  }
  return out;
}

// The columns a string would take, from the same walk that draws it.
//
// A widget centres a title, wraps a paragraph and decides what fits by asking
// this. Measuring it in TypeScript instead would mean a second width table,
// and a second table is one that can disagree with the renderer about where a
// glyph ends: every wide character in the layout would then be off by one.
double ts_tui_width_of(TsString *s) {
  uint32_t cluster[TUI_CLUSTER_MAX];
  const char *str = tsi_cstr(s);
  int total = 0, w = 0, used;
  size_t n = 0;
  while ((used = tb_cluster_next(str, cluster, TUI_CLUSTER_MAX, &n, &w)) > 0) {
    str += used;
    total += w;
  }
  return (double)total;
}

void ts_tui_present(void) {
  int rv = tb_present();
  if (rv != TB_OK) tsi_tui_fail("the frame could not be written", rv);
}

void ts_tui_invalidate(void) { tb_invalidate(); }

void ts_tui_set_output_mode(TsString *mode) {
  const char *m = tsi_cstr(mode);
  int want = TB_OUTPUT_TRUECOLOR;
  if (strcmp(m, "normal") == 0) want = TB_OUTPUT_NORMAL;
  else if (strcmp(m, "256") == 0) want = TB_OUTPUT_256;
  else if (strcmp(m, "216") == 0) want = TB_OUTPUT_216;
  else if (strcmp(m, "grayscale") == 0) want = TB_OUTPUT_GRAYSCALE;
  int rv = tb_set_output_mode(want);
  if (rv < TB_OK) tsi_tui_fail("the output mode was refused", rv);
}

void ts_tui_set_input_mode(TsString *mode, TsString *mouse) {
  const char *m = tsi_cstr(mode);
  const char *mm = tsi_cstr(mouse);
  int want = strcmp(m, "alt") == 0 ? TB_INPUT_ALT : TB_INPUT_ESC;
  int hover = strcmp(mm, "hover") == 0;
  if (hover || strcmp(mm, "click") == 0) want |= TB_INPUT_MOUSE;
  int rv = tb_set_input_mode(want);
  if (rv < TB_OK) tsi_tui_fail("the input mode was refused", rv);

  // termbox asks for 1000, 1002, 1015 and 1006: a button going down, a button
  // going up, motion *while a button is held*, and the coordinates in a form
  // that survives a terminal wider than 223 columns. What it does not ask for
  // is 1003, motion with no button at all, which is what hovering is.
  //
  // Its parser already understands the reports: 1003 sends the same SGR form,
  // and motion with no button arrives as button 3 with the motion bit, which
  // reads back as a release that moved. Nothing here had to be taught anything;
  // the terminal had to be asked.
  // Appended to termbox's own output buffer, so it reaches the terminal with
  // the first frame rather than immediately. That is what every program does
  // anyway -- open, then draw -- and there is no public flush that would not
  // also emit a frame.
  if (hover && !tui_hover) {
    tb_send("\x1b[?1003h", 8);
    tui_hover = 1;
  } else if (!hover && tui_hover) {
    tb_send("\x1b[?1003l", 8);
    tui_hover = 0;
  }
}

void ts_tui_set_cursor(double x, double y) { tb_set_cursor((int)x, (int)y); }

void ts_tui_hide_cursor(void) { tb_hide_cursor(); }

// The shape of the terminal's own cursor: `DECSCUSR`, which termbox does not
// model because it has one cursor and no opinion about what it looks like.
//
// A modal editor needs it. The shape is how a person tells insert from normal
// without reading a status line, and it is the one piece of feedback that is
// where they are already looking. It goes through termbox's own output buffer
// rather than to the descriptor, or it would land in the middle of a frame.
void ts_tui_set_cursor_style(TsString *style) {
  const char *s = tsi_cstr(style);
  int n = 0;
  if (strcmp(s, "block") == 0) n = 2;
  else if (strcmp(s, "block-blink") == 0) n = 1;
  else if (strcmp(s, "underline") == 0) n = 4;
  else if (strcmp(s, "underline-blink") == 0) n = 3;
  else if (strcmp(s, "bar") == 0) n = 6;
  else if (strcmp(s, "bar-blink") == 0) n = 5;
  char buf[16];
  int len = snprintf(buf, sizeof buf, "\x1b[%d q", n);
  if (len > 0) tb_send(buf, (size_t)len);
  tui_cursor_styled = n != 0;
}

// ------------------------------------------------------------------ events
//
// The fields are in **alphabetical order**, which is the layout the compiler
// gives the shape and is not the order `crates/ferrits/src/api/record.rs` writes them in;
// `abi-check` compares the two.
typedef struct {
  TsString *button;
  TsString *ch;
  double mod;
  TsString *name;
  TsString *type;
  double x;
  double y;
} TsRecTuiEvent;

// The name node's `keypress` gives this key, or NULL where the character
// itself is the name.
static const char *tsi_tui_key_name(uint16_t key) {
  switch (key) {
    case TB_KEY_ARROW_UP: return "up";
    case TB_KEY_ARROW_DOWN: return "down";
    case TB_KEY_ARROW_LEFT: return "left";
    case TB_KEY_ARROW_RIGHT: return "right";
    case TB_KEY_HOME: return "home";
    case TB_KEY_END: return "end";
    case TB_KEY_PGUP: return "pageup";
    case TB_KEY_PGDN: return "pagedown";
    case TB_KEY_INSERT: return "insert";
    case TB_KEY_DELETE: return "delete";
    case TB_KEY_BACK_TAB: return "backtab";
    case TB_KEY_F1: return "f1";
    case TB_KEY_F2: return "f2";
    case TB_KEY_F3: return "f3";
    case TB_KEY_F4: return "f4";
    case TB_KEY_F5: return "f5";
    case TB_KEY_F6: return "f6";
    case TB_KEY_F7: return "f7";
    case TB_KEY_F8: return "f8";
    case TB_KEY_F9: return "f9";
    case TB_KEY_F10: return "f10";
    case TB_KEY_F11: return "f11";
    case TB_KEY_F12: return "f12";
    // The seven the C0 range spells twice. `\r` is enter and not ctrl-m, `\t`
    // is tab and not ctrl-i, and node reports them the same way; the rest of
    // the range is a letter with the control bit set and is answered below.
    case TB_KEY_ENTER: return "enter";
    case TB_KEY_TAB: return "tab";
    case TB_KEY_ESC: return "escape";
    case TB_KEY_SPACE: return "space";
    case TB_KEY_BACKSPACE: return "backspace";
    case TB_KEY_BACKSPACE2: return "backspace";
    default: return NULL;
  }
}

static const char *tsi_tui_button(uint16_t key) {
  switch (key) {
    case TB_KEY_MOUSE_LEFT: return "left";
    case TB_KEY_MOUSE_RIGHT: return "right";
    case TB_KEY_MOUSE_MIDDLE: return "middle";
    case TB_KEY_MOUSE_WHEEL_UP: return "wheelUp";
    case TB_KEY_MOUSE_WHEEL_DOWN: return "wheelDown";
    case TB_KEY_MOUSE_RELEASE: return "release";
    default: return "";
  }
}

static TsString *tsi_tui_char(uint32_t cp) {
  if (cp == 0) return ts_str_new_lit("");
  char buf[8];
  int n = tsi_utf8_encode(cp, buf);
  buf[n] = 0;
  return ts_str_new_lit(buf);
}

static void *tsi_tui_event(struct tb_event *ev) {
  TsRecTuiEvent *r = ts_alloc((int64_t)sizeof(TsRecTuiEvent));
  uint32_t mods = ev->mod;
  const char *name = "";
  TsString *ch = NULL;

  switch (ev->type) {
    case TB_EVENT_RESIZE:
      r->type = ts_str_new_lit("resize");
      r->button = ts_str_new_lit("");
      ch = ts_str_new_lit("");
      break;
    case TB_EVENT_MOUSE:
      r->type = ts_str_new_lit("mouse");
      r->button = ts_str_new_lit(tsi_tui_button(ev->key));
      ch = ts_str_new_lit("");
      break;
    default: {
      const char *known = tsi_tui_key_name(ev->key);
      r->type = ts_str_new_lit("key");
      r->button = ts_str_new_lit("");
      if (known) {
        name = known;
        ch = ts_str_new_lit("");
        // termbox marks *every* C0 byte a control key, so tab arrives as
        // ctrl-tab, return as ctrl-enter and backspace as ctrl-backspace. A
        // key with a name of its own is that key: node's `keypress` reports
        // `{ name: "tab", ctrl: false }` for a tab, and a terminal that can
        // tell ctrl-tab apart sends a different sequence for it entirely.
        mods &= ~(uint32_t)TB_MOD_CTRL;
      } else if (ev->key >= 1 && ev->key <= 26) {
        // A control letter, which termbox reports as the code alone with the
        // control bit already set. Node reports `{ name: 'c', ctrl: true }`
        // for ctrl-C and so does this, so a program tests one name rather
        // than a number in the C0 range. The bit is not added again here: it
        // is already in `mods`, and adding it made ctrl-C read as shift.
        char letter[2] = {(char)('a' + (int)ev->key - 1), 0};
        ch = ts_str_new_lit("");
        r->name = ts_str_new_lit(letter);
        name = NULL;
      } else {
        ch = tsi_tui_char(ev->ch);
        // A space is a character and not a control code, so termbox reports it
        // in `ch` with no key at all and it would otherwise be named `" "`.
        // Node's `keypress` calls it `space`, and a program testing for it
        // should not have to know which of the two doors it came through.
        if (ev->ch == 0x20) {
          r->name = ts_str_new_lit("space");
        } else {
          r->name = ch;
          ts_str_dup(ch);
        }
        name = NULL;
      }
      break;
    }
  }
  if (name) r->name = ts_str_new_lit(name);
  r->ch = ch;
  r->mod = (double)mods;
  r->x = (double)ev->x;
  r->y = (double)ev->y;
  return r;
}

// `ops` is the counting pair for the shape this builds, which the compiler
// emits at the call: a shape's id is interning order, so the runtime can never
// name one. Nothing here needs it, and every record helper takes it.
void *ts_tui_poll_event(const TsElemOps *ops) {
  (void)ops;
  struct tb_event ev;
  int rv;
  // A signal is not a failure. `SIGWINCH` arrives while this is waiting and
  // termbox reports the interrupted poll rather than the resize, so a caller
  // that took it for an error would exit its loop on every window drag.
  while ((rv = tb_poll_event(&ev)) == TB_ERR_POLL && errno == EINTR) {
  }
  if (rv != TB_OK) tsi_tui_fail("the terminal could not be read", rv);
  return tsi_tui_event(&ev);
}

void *ts_tui_peek_event(double timeout_ms, const TsElemOps *ops) {
  (void)ops;
  struct tb_event ev;
  int rv = tb_peek_event(&ev, (int)timeout_ms);
  // Nothing arrived in the time asked for, which is what the caller wanted to
  // know. `undefined` is the null pointer, and the pair the compiler emitted
  // for the shape releases one without touching it.
  if (rv == TB_ERR_NO_EVENT) return NULL;
  if (rv == TB_ERR_POLL && errno == EINTR) return NULL;
  if (rv != TB_OK) tsi_tui_fail("the terminal could not be read", rv);
  return tsi_tui_event(&ev);
}
