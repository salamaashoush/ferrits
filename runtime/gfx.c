// `tsllvm:gfx`: the hand-written half, over raylib.
//
// The other six units beside this one are generated from `raylib.h` by
// `runtime/vendor/raylib/genshim.py`, one per capability, and are 570 wrappers
// nobody should read. What is here is the part a generator cannot write: the
// colour packing both sides agree on, the box a struct with pointers in it
// lives in, the window a struct too big to flatten travels through, and the
// twenty-one entry points whose C shape has no TypeScript shape.
//
// **The frame loop is not here.** raylib's own is `while (!WindowShouldClose())`,
// which blocks, and this runtime already has an event loop with promises and
// timers on it. `lib/gfx/loop.ts` is the answer: a frame is a `setTimeout`
// callback, so a draw at 60fps and a pending `fetch` interleave the way two
// timers do, and nothing here has to be `LOOP`. See that file for the
// measurement and for what vsync costs.

#include "collections.h"
#include "except.h"
#include "gfx.h"
#include "rt.h"
#include "text.h"

#include <stdlib.h>
#include <string.h>

// --------------------------------------------------------------- the colour

// 0xRRGGBBAA, picked once. `lib/gfx/math.ts` writes the same order and
// `Color.rgba` is what that pair means; getting it backwards is a bug you
// chase through rendered output rather than a build failure, which is why
// there is exactly one of each direction and both are here.
Color tsi_gfx_color(int64_t rgba) {
  uint64_t v = (uint64_t)rgba;
  Color c;
  c.r = (unsigned char)((v >> 24) & 0xffu);
  c.g = (unsigned char)((v >> 16) & 0xffu);
  c.b = (unsigned char)((v >> 8) & 0xffu);
  c.a = (unsigned char)(v & 0xffu);
  return c;
}

int64_t tsi_gfx_color_out(Color c) {
  return (int64_t)(((uint64_t)c.r << 24) | ((uint64_t)c.g << 16) |
                   ((uint64_t)c.b << 8) | (uint64_t)c.a);
}

// ------------------------------------------------------------------ the box

// Every handle a program holds is a pointer this file allocated, or a pointer
// into something it allocated. Both look the same from TypeScript, and only
// the first may be freed: `model.meshes[0]` is a `Mesh` the model owns, and an
// `unloadMesh` on it must give raylib back the mesh without giving the
// allocator back a pointer it never issued.
//
// So the boxes are remembered. An open-addressed set of pointers, which is
// three loads on an unload and nothing at all on a draw call; the alternative
// was a header word before each box, and reading the word before a borrowed
// interior pointer is a read outside the allocation.
static void **box_slot;
static size_t box_cap;
static size_t box_len;

static size_t box_hash(const void *p) {
  uint64_t x = (uint64_t)(uintptr_t)p;
  x ^= x >> 33;
  x *= 0xff51afd7ed558ccdULL;
  x ^= x >> 33;
  return (size_t)x;
}

static void box_grow(void);

static void box_add(void *p) {
  if ((box_len + 1) * 4 >= box_cap * 3) box_grow();
  size_t mask = box_cap - 1;
  size_t i = box_hash(p) & mask;
  while (box_slot[i] != NULL) {
    if (box_slot[i] == p) return;
    i = (i + 1) & mask;
  }
  box_slot[i] = p;
  box_len++;
}

static void box_grow(void) {
  size_t was = box_cap;
  void **old = box_slot;
  box_cap = was ? was * 2 : 64;
  box_slot = calloc(box_cap, sizeof(void *));
  if (box_slot == NULL) tsi_throw_named("Error", "out of memory");
  box_len = 0;
  for (size_t i = 0; i < was; i++) {
    if (old[i] != NULL) box_add(old[i]);
  }
  free(old);
}

// Whether this pointer is one of ours, taking it out of the set if it is.
//
// A tombstone would be the usual answer to deleting from an open-addressed
// table; rehashing the run after the hole is the other, and it is what this
// does. Unloads are rare and the run is short, so the table never fills with
// graves.
static int box_take(void *p) {
  if (box_cap == 0) return 0;
  size_t mask = box_cap - 1;
  size_t i = box_hash(p) & mask;
  while (box_slot[i] != NULL) {
    if (box_slot[i] == p) {
      box_slot[i] = NULL;
      box_len--;
      size_t j = (i + 1) & mask;
      while (box_slot[j] != NULL) {
        void *moved = box_slot[j];
        box_slot[j] = NULL;
        box_len--;
        box_add(moved);
        j = (j + 1) & mask;
      }
      return 1;
    }
    i = (i + 1) & mask;
  }
  return 0;
}

int64_t tsi_gfx_box(const void *v, size_t n) {
  void *p = malloc(n);
  if (p == NULL) tsi_throw_named("Error", "out of memory");
  memcpy(p, v, n);
  box_add(p);
  return (int64_t)(intptr_t)p;
}

void tsi_gfx_unbox(int64_t h) {
  void *p = (void *)(intptr_t)h;
  if (p != NULL && box_take(p)) free(p);
}

// --------------------------------------------------------------- the window

// A value struct travels as a run of doubles in a `Float64Array` the
// TypeScript side owns. The length is checked because the alternative is a
// wrapper writing eleven doubles into a window a program made two long, and
// that is a heap overflow rather than a wrong picture.
const double *tsi_gfx_window(const TsArray *w, int64_t n) {
  if (w == NULL || w->len < n) {
    tsi_throw_named("RangeError", "the window is too short for this struct");
  }
  return (const double *)(const void *)w->data;
}

double *tsi_gfx_window_mut(TsArray *w, int64_t n) {
  if (w == NULL || w->len < n) {
    tsi_throw_named("RangeError", "the window is too short for this struct");
  }
  return (double *)(void *)w->data;
}

void *tsi_gfx_data(TsArray *a) {
  return a == NULL ? NULL : (void *)a->data;
}

// --------------------------------------------------------------- the string

TsString *tsi_gfx_str(const char *s) {
  return ts_str_new_lit(s == NULL ? "" : s);
}

// The same, for the six answers raylib hands over rather than lends:
// `LoadFileText`, `LoadUTF8`, `EncodeDataBase64` and the three `*Alloc` text
// helpers. `OWNED` in the generator is that list, and it is a list rather than
// a rule because `const` does not say which is which -- `char *TextJoin`
// answers a static buffer. Copying and freeing here is what lets
// `unloadFileText` be a member that does not exist rather than one that hands
// `free` a pointer into a `TsString`.
TsString *tsi_gfx_str_owned(char *s) {
  if (s == NULL) return ts_str_new_lit("");
  TsString *out = ts_str_new_lit(s);
  MemFree(s);
  return out;
}

// ---------------------------------------------------------------- the throw

[[noreturn]] void tsi_gfx_fail(const char *what) {
  char msg[160];
  snprintf(msg, sizeof msg, "%s failed", what);
  tsi_throw_message(msg);
}

// ------------------------------------------------------- window and device

// Whether a window is open. raylib answers this with `IsWindowReady`, and the
// exit hook has to ask before `CloseWindow` because closing one that was never
// opened is what leaves the GLFW error callback complaining into a terminal
// nobody is reading.
static int gfx_window_open;
static int gfx_audio_open;

static void tsi_gfx_restore(void) {
  if (gfx_audio_open) {
    gfx_audio_open = 0;
    CloseAudioDevice();
  }
  if (gfx_window_open) {
    gfx_window_open = 0;
    CloseWindow();
  }
}

// The window, and the failure a program can act on.
//
// raylib answers `InitWindow` with nothing and logs to stderr, so a program
// with no display gets a window that is not there and a segfault at the first
// `BeginDrawing`. `IsWindowReady` is the question it does answer.
void ts_gfx_init_window(int64_t width, int64_t height, TsString *title) {
  if (gfx_window_open) return;
  static int hooked;
  if (!hooked) {
    hooked = 1;
    atexit(tsi_gfx_restore);
  }
  InitWindow((int)width, (int)height, tsi_cstr(title));
  if (!IsWindowReady()) {
    tsi_throw_message(
        "the window could not be opened: no display, or no OpenGL 3.3 context");
  }
  gfx_window_open = 1;
}

int32_t ts_gfx_is_window_open(void) {
  return gfx_window_open && IsWindowReady() ? 1 : 0;
}

void ts_gfx_close_window(void) {
  gfx_window_open = 0;
  CloseWindow();
}

void ts_gfx_init_audio_device(void) {
  if (gfx_audio_open) return;
  static int hooked;
  if (!hooked) {
    hooked = 1;
    atexit(tsi_gfx_restore);
  }
  InitAudioDevice();
  if (!IsAudioDeviceReady()) {
    tsi_throw_message("the audio device could not be opened");
  }
  gfx_audio_open = 1;
}

void ts_gfx_close_audio_device(void) {
  gfx_audio_open = 0;
  CloseAudioDevice();
}

// ------------------------------------------------------------- the buffers

// A `Uint8Array` over bytes raylib allocated, which is then given back. Every
// `unsigned char *` answer in raylib is this shape: a pointer and a length it
// wrote into an `int` out-parameter.
static TsArray *bytes_owned(unsigned char *data, int64_t n) {
  TsArray *out = ts_array_new(1, n, NULL);
  if (n > 0 && data != NULL) memcpy(out->data, data, (size_t)n);
  if (data != NULL) MemFree(data);
  return out;
}

TsArray *ts_gfx_load_file_data(TsString *fileName) {
  int size = 0;
  unsigned char *d = LoadFileData(tsi_cstr(fileName), &size);
  if (d == NULL) tsi_gfx_fail("LoadFileData");
  return bytes_owned(d, size);
}

TsArray *ts_gfx_compress_data(TsArray *data) {
  int size = 0;
  unsigned char *d = CompressData((const unsigned char *)tsi_gfx_data(data),
                                  (int)data->len, &size);
  if (d == NULL) tsi_gfx_fail("CompressData");
  return bytes_owned(d, size);
}

TsArray *ts_gfx_decompress_data(TsArray *data) {
  int size = 0;
  unsigned char *d = DecompressData((const unsigned char *)tsi_gfx_data(data),
                                    (int)data->len, &size);
  if (d == NULL) tsi_gfx_fail("DecompressData");
  return bytes_owned(d, size);
}

TsArray *ts_gfx_decode_data_base64(TsString *text) {
  int size = 0;
  unsigned char *d = DecodeDataBase64(tsi_cstr(text), &size);
  if (d == NULL) tsi_gfx_fail("DecodeDataBase64");
  return bytes_owned(d, size);
}

// The three digests, whose answer is a fixed number of 32-bit words rather
// than a length raylib reports. They are raylib's own static buffers, so what
// comes back is a copy and nothing is freed.
static TsArray *words(const unsigned int *w, int64_t n) {
  TsArray *out = ts_array_new(4, n, NULL);
  memcpy(out->data, w, (size_t)n * 4);
  return out;
}

TsArray *ts_gfx_compute_md5(TsArray *data) {
  return words(ComputeMD5(tsi_gfx_data(data), (int)data->len), 4);
}

TsArray *ts_gfx_compute_sha1(TsArray *data) {
  return words(ComputeSHA1(tsi_gfx_data(data), (int)data->len), 5);
}

TsArray *ts_gfx_compute_sha256(TsArray *data) {
  return words(ComputeSHA256(tsi_gfx_data(data), (int)data->len), 8);
}

TsArray *ts_gfx_load_random_sequence(int64_t count, int64_t min, int64_t max) {
  int *seq = LoadRandomSequence((unsigned int)count, (int)min, (int)max);
  if (seq == NULL) tsi_gfx_fail("LoadRandomSequence");
  TsArray *out = ts_array_new(4, count, NULL);
  memcpy(out->data, seq, (size_t)count * 4);
  UnloadRandomSequence(seq);
  return out;
}

TsArray *ts_gfx_export_image_to_memory(int64_t image, TsString *fileType) {
  int size = 0;
  unsigned char *d =
      ExportImageToMemory(*(Image *)(intptr_t)image, tsi_cstr(fileType), &size);
  if (d == NULL) tsi_gfx_fail("ExportImageToMemory");
  return bytes_owned(d, size);
}

// The two `Color *` answers, as the RGBA bytes they already are: a `Color` is
// four bytes in raylib and four bytes in a `Uint8Array`, so this is a copy and
// not a conversion.
TsArray *ts_gfx_load_image_colors(int64_t image) {
  Image *img = (Image *)(intptr_t)image;
  Color *c = LoadImageColors(*img);
  if (c == NULL) tsi_gfx_fail("LoadImageColors");
  int64_t n = (int64_t)img->width * img->height;
  TsArray *out = ts_array_new(1, n * 4, NULL);
  memcpy(out->data, c, (size_t)n * 4);
  UnloadImageColors(c);
  return out;
}

TsArray *ts_gfx_load_image_palette(int64_t image, int64_t maxPaletteSize) {
  int count = 0;
  Color *c = LoadImagePalette(*(Image *)(intptr_t)image, (int)maxPaletteSize,
                              &count);
  if (c == NULL) tsi_gfx_fail("LoadImagePalette");
  TsArray *out = ts_array_new(1, (int64_t)count * 4, NULL);
  memcpy(out->data, c, (size_t)count * 4);
  UnloadImagePalette(c);
  return out;
}

TsArray *ts_gfx_load_wave_samples(int64_t wave) {
  Wave *w = (Wave *)(intptr_t)wave;
  float *s = LoadWaveSamples(*w);
  if (s == NULL) tsi_gfx_fail("LoadWaveSamples");
  int64_t n = (int64_t)w->frameCount * w->channels;
  TsArray *out = ts_array_new(4, n, NULL);
  memcpy(out->data, s, (size_t)n * 4);
  UnloadWaveSamples(s);
  return out;
}

TsArray *ts_gfx_load_codepoints(TsString *text) {
  int count = 0;
  int *cp = LoadCodepoints(tsi_cstr(text), &count);
  if (cp == NULL) tsi_gfx_fail("LoadCodepoints");
  TsArray *out = ts_array_new(4, count, NULL);
  memcpy(out->data, cp, (size_t)count * 4);
  UnloadCodepoints(cp);
  return out;
}

// --------------------------------------------------------------- the arrays

// A `char **` answer, as the strings it stands for. The runtime is handed the
// element operations for a string rather than naming a shape, which is what
// `Ops` in the member's lowering is; `src/api/record.rs` is the same idea one
// rung up.
static TsArray *strings(char **from, int64_t n, const TsElemOps *ops) {
  TsArray *out = ts_array_new((int64_t)sizeof(void *), 0, ops);
  for (int64_t i = 0; i < n; i++) {
    TsString *s = ts_str_new_lit(from[i] == NULL ? "" : from[i]);
    memcpy(ts_array_push_slot(out), &s, sizeof s);
  }
  return out;
}

TsArray *ts_gfx_load_text_lines(TsString *text, const TsElemOps *ops) {
  int count = 0;
  char **lines = LoadTextLines(tsi_cstr(text), &count);
  TsArray *out = strings(lines, count, ops);
  if (lines != NULL) UnloadTextLines(lines, count);
  return out;
}

// raylib's own `TextSplit` answers pointers into a static buffer it reuses on
// the next call, so this copies before returning and there is nothing to free.
TsArray *ts_gfx_text_split(TsString *text, int64_t delimiter,
                           const TsElemOps *ops) {
  int count = 0;
  char **parts = TextSplit(tsi_cstr(text), (char)delimiter, &count);
  return strings(parts, count, ops);
}

TsString *ts_gfx_text_join(TsArray *textList, TsString *delimiter) {
  int64_t n = textList->len;
  char **raw = malloc((size_t)(n > 0 ? n : 1) * sizeof(char *));
  if (raw == NULL) tsi_throw_named("Error", "out of memory");
  for (int64_t i = 0; i < n; i++) {
    TsString *s = NULL;
    memcpy(&s, textList->data + i * (int64_t)sizeof(void *), sizeof s);
    raw[i] = (char *)(uintptr_t)(s == NULL ? "" : tsi_cstr(s));
  }
  // raylib answers its own static buffer here, so this copies and frees
  // nothing of raylib's; only the pointer array assembled above is ours.
  const char *joined = TextJoin(raw, (int)n, tsi_cstr(delimiter));
  free(raw);
  return tsi_gfx_str(joined);
}

// The two loaders that answer an array of structs raylib allocated in one
// block. Each element is boxed on its own and the block given straight back,
// which is what makes every handle a program can hold one of this file's: the
// alternative was handing out interior pointers whose `unload` could not tell
// whether it owned them.
static TsArray *boxes(const void *base, size_t stride, int64_t n) {
  TsArray *out = ts_array_new(8, n, NULL);
  double *d = (double *)(void *)out->data;
  for (int64_t i = 0; i < n; i++) {
    d[i] = (double)tsi_gfx_box((const char *)base + (size_t)i * stride, stride);
  }
  return out;
}

TsArray *ts_gfx_load_materials(TsString *fileName) {
  int count = 0;
  Material *m = LoadMaterials(tsi_cstr(fileName), &count);
  if (m == NULL) tsi_gfx_fail("LoadMaterials");
  TsArray *out = boxes(m, sizeof(Material), count);
  MemFree(m);
  return out;
}

TsArray *ts_gfx_load_model_animations(TsString *fileName) {
  int count = 0;
  ModelAnimation *a = LoadModelAnimations(tsi_cstr(fileName), &count);
  if (a == NULL) tsi_gfx_fail("LoadModelAnimations");
  TsArray *out = boxes(a, sizeof(ModelAnimation), count);
  MemFree(a);
  return out;
}

// A `FilePathList` is a `char **` and a count, and what a program wants from
// one is the strings. Answering them here is what makes `unloadDroppedFiles`
// and `unloadDirectoryFiles` members that do not have to exist: raylib's own
// block is given back before this returns.
static TsArray *paths_owned(FilePathList list, const TsElemOps *ops) {
  TsArray *out = ts_array_new((int64_t)sizeof(void *), 0, ops);
  for (unsigned int i = 0; i < list.count; i++) {
    TsString *s = ts_str_new_lit(list.paths[i] == NULL ? "" : list.paths[i]);
    memcpy(ts_array_push_slot(out), &s, sizeof s);
  }
  return out;
}

TsArray *ts_gfx_load_dropped_files(const TsElemOps *ops) {
  FilePathList list = LoadDroppedFiles();
  TsArray *out = paths_owned(list, ops);
  UnloadDroppedFiles(list);
  return out;
}

TsArray *ts_gfx_load_directory_files(TsString *dirPath, const TsElemOps *ops) {
  FilePathList list = LoadDirectoryFiles(tsi_cstr(dirPath));
  TsArray *out = paths_owned(list, ops);
  UnloadDirectoryFiles(list);
  return out;
}

TsArray *ts_gfx_load_directory_files_ex(TsString *basePath, TsString *filter,
                                        int32_t scanSubdirs,
                                        const TsElemOps *ops) {
  FilePathList list =
      LoadDirectoryFilesEx(tsi_cstr(basePath), tsi_cstr(filter), scanSubdirs != 0);
  TsArray *out = paths_owned(list, ops);
  UnloadDirectoryFiles(list);
  return out;
}

// ------------------------------------------------------------------ logging

// `TraceLog` is variadic and a template literal is what TypeScript formats
// with, so what is bound is the formatted half. `"%s"` rather than the text
// itself, because the text is the program's and raylib runs it through
// `vsnprintf`.
void ts_gfx_trace_log(int64_t logLevel, TsString *text) {
  TraceLog((int)logLevel, "%s", tsi_cstr(text));
}
