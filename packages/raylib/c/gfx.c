// `@ferrits/raylib`: hand-written C shim layer over raylib + `<ferrits.h>`.
//
// The other eight units (`gfx_*.c`) are generated from `raylib.h`, `rlgl.h`,
// and `raygui.h` by `vendor/raylib/genshim.py`.

#include "gfx.h"
#include "gfx_abi.h"
#include "raygui.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

extern const int tsi_raygui_icon_max;
extern const int tsi_raygui_icon_words;

// --------------------------------------------------------------- the colour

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
  box_slot = (void **)calloc(box_cap, sizeof(void *));
  if (box_slot == NULL) ferrits_throw_error("out of memory");
  box_len = 0;
  for (size_t i = 0; i < was; i++) {
    if (old[i] != NULL) box_add(old[i]);
  }
  free(old);
}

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

static int box_has(const void *p) {
  if (box_cap == 0) return 0;
  size_t mask = box_cap - 1;
  for (size_t i = box_hash(p) & mask; box_slot[i] != NULL; i = (i + 1) & mask) {
    if (box_slot[i] == p) return 1;
  }
  return 0;
}

int64_t tsi_gfx_box(const void *v, size_t n) {
  void *p = malloc(n);
  if (p == NULL) ferrits_throw_error("out of memory");
  memcpy(p, v, n);
  box_add(p);
  return (int64_t)(intptr_t)p;
}

void tsi_gfx_unbox(int64_t h) {
  void *p = (void *)(intptr_t)h;
  if (p != NULL && box_take(p)) free(p);
}

// --------------------------------------------------------- the default font

static int64_t default_font_box;
static unsigned int default_font_texture;

int64_t ts_gfx_get_font_default(void) {
  Font r = GetFontDefault();
  if (default_font_box != 0 && default_font_texture == r.texture.id
      && box_has((const void *)(intptr_t)default_font_box)) {
    return default_font_box;
  }
  default_font_box = tsi_gfx_box(&r, sizeof r);
  default_font_texture = r.texture.id;
  return default_font_box;
}

void ts_gfx_draw_text_default(const char *text, double x, double y, double size,
                              double spacing, int64_t tint) {
  Vector2 at = {(float)x, (float)y};
  DrawTextEx(GetFontDefault(), text, at, (float)size, (float)spacing,
             tsi_gfx_color(tint));
}

void ts_gfx_measure_text_default(const char *text, double size, double spacing,
                                 double *out, size_t out_len) {
  tsi_gfx_write_vector2(
      out, out_len,
      MeasureTextEx(GetFontDefault(), text, (float)size, (float)spacing));
}

// --------------------------------------------------------------- the window

const double *tsi_gfx_window(const double *w, size_t len, size_t n) {
  if (w == NULL || len < n) {
    ferrits_throw_range_error("the window is too short for this struct");
  }
  return w;
}

double *tsi_gfx_window_mut(double *w, size_t len, size_t n) {
  if (w == NULL || len < n) {
    ferrits_throw_range_error("the window is too short for this struct");
  }
  return w;
}

// --------------------------------------------------------------- the string

ferrits_str tsi_gfx_str(const char *s) {
  return ferrits_str_from_cstr(s == NULL ? "" : s);
}

ferrits_str tsi_gfx_str_owned(char *s) {
  if (s == NULL) return ferrits_str_from_cstr("");
  ferrits_str out = ferrits_str_from_cstr(s);
  MemFree(s);
  return out;
}

// ---------------------------------------------------------------- the throw

FERRITS_NORETURN void tsi_gfx_fail(const char *what) {
  char msg[160];
  snprintf(msg, sizeof msg, "%s failed", what);
  ferrits_throw_error(msg);
}

// ------------------------------------------------------- window and device

static int gfx_window_open;
static int gfx_audio_open;

static void tsi_gfx_close_window_at_exit(void) {
  if (gfx_window_open) {
    gfx_window_open = 0;
    CloseWindow();
  }
}

static void tsi_gfx_close_audio_at_exit(void) {
  if (gfx_audio_open) {
    gfx_audio_open = 0;
    CloseAudioDevice();
  }
}

void ts_gfx_init_window(int64_t width, int64_t height, const char *title) {
  if (gfx_window_open) return;
  static int hooked;
  if (!hooked) {
    hooked = 1;
    atexit(tsi_gfx_close_window_at_exit);
  }
  InitWindow((int)width, (int)height, title);
  if (!IsWindowReady()) {
    ferrits_throw_error(
        "the window could not be opened: no display, or no OpenGL 3.3 context");
  }
  gfx_window_open = 1;
}

bool ts_gfx_is_window_open(void) {
  return gfx_window_open && IsWindowReady();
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
    atexit(tsi_gfx_close_audio_at_exit);
  }
  InitAudioDevice();
  if (!IsAudioDeviceReady()) {
    ferrits_throw_error("the audio device could not be opened");
  }
  gfx_audio_open = 1;
}

void ts_gfx_close_audio_device(void) {
  gfx_audio_open = 0;
  CloseAudioDevice();
}

// ------------------------------------------------------------- the buffers

static ferrits_u8_array bytes_owned(unsigned char *data, int64_t n) {
  size_t len = n > 0 ? (size_t)n : 0;
  uint8_t *dst = NULL;
  ferrits_u8_array out = ferrits_u8_array_alloc(len, &dst);
  if (len > 0 && data != NULL) ferrits_memcpy(dst, data, len);
  if (data != NULL) MemFree(data);
  return out;
}

ferrits_u8_array ts_gfx_load_file_data(const char *fileName) {
  int size = 0;
  unsigned char *d = LoadFileData(fileName, &size);
  if (d == NULL) tsi_gfx_fail("LoadFileData");
  return bytes_owned(d, size);
}

ferrits_u8_array ts_gfx_compress_data(const uint8_t *data, size_t data_len) {
  int size = 0;
  unsigned char *d = CompressData(data, (int)data_len, &size);
  if (d == NULL) tsi_gfx_fail("CompressData");
  return bytes_owned(d, size);
}

ferrits_u8_array ts_gfx_decompress_data(const uint8_t *data, size_t data_len) {
  int size = 0;
  unsigned char *d = DecompressData(data, (int)data_len, &size);
  if (d == NULL) tsi_gfx_fail("DecompressData");
  return bytes_owned(d, size);
}

ferrits_u8_array ts_gfx_decode_data_base64(const char *text) {
  int size = 0;
  unsigned char *d = DecodeDataBase64(text, &size);
  if (d == NULL) tsi_gfx_fail("DecodeDataBase64");
  return bytes_owned(d, size);
}

static ferrits_u32_array words(const unsigned int *w, size_t n) {
  uint32_t *dst = NULL;
  ferrits_u32_array out = ferrits_u32_array_alloc(n, &dst);
  ferrits_memcpy(dst, w, n * sizeof(uint32_t));
  return out;
}

ferrits_u32_array ts_gfx_compute_md5(const uint8_t *data, size_t data_len) {
  return words(ComputeMD5((unsigned char *)(uintptr_t)data, (int)data_len), 4);
}

ferrits_u32_array ts_gfx_compute_sha1(const uint8_t *data, size_t data_len) {
  return words(ComputeSHA1((unsigned char *)(uintptr_t)data, (int)data_len), 5);
}

ferrits_u32_array ts_gfx_compute_sha256(const uint8_t *data, size_t data_len) {
  return words(ComputeSHA256((unsigned char *)(uintptr_t)data, (int)data_len), 8);
}

ferrits_i32_array ts_gfx_load_random_sequence(int64_t count, int64_t min, int64_t max) {
  int *seq = LoadRandomSequence((unsigned int)count, (int)min, (int)max);
  if (seq == NULL) tsi_gfx_fail("LoadRandomSequence");
  size_t n = count > 0 ? (size_t)count : 0;
  int32_t *dst = NULL;
  ferrits_i32_array out = ferrits_i32_array_alloc(n, &dst);
  ferrits_memcpy(dst, seq, n * sizeof(int32_t));
  UnloadRandomSequence(seq);
  return out;
}

ferrits_u8_array ts_gfx_export_image_to_memory(int64_t image, const char *fileType) {
  int size = 0;
  unsigned char *d =
      ExportImageToMemory(*(Image *)(intptr_t)image, fileType, &size);
  if (d == NULL) tsi_gfx_fail("ExportImageToMemory");
  return bytes_owned(d, size);
}

ferrits_u8_array ts_gfx_load_image_colors(int64_t image) {
  Image *img = (Image *)(intptr_t)image;
  Color *c = LoadImageColors(*img);
  if (c == NULL) tsi_gfx_fail("LoadImageColors");
  size_t n = (size_t)((int64_t)img->width * img->height) * 4;
  uint8_t *dst = NULL;
  ferrits_u8_array out = ferrits_u8_array_alloc(n, &dst);
  ferrits_memcpy(dst, c, n);
  UnloadImageColors(c);
  return out;
}

ferrits_u8_array ts_gfx_load_image_palette(int64_t image, int64_t maxPaletteSize) {
  int count = 0;
  Color *c = LoadImagePalette(*(Image *)(intptr_t)image, (int)maxPaletteSize,
                              &count);
  if (c == NULL) tsi_gfx_fail("LoadImagePalette");
  size_t n = count > 0 ? (size_t)count * 4 : 0;
  uint8_t *dst = NULL;
  ferrits_u8_array out = ferrits_u8_array_alloc(n, &dst);
  ferrits_memcpy(dst, c, n);
  UnloadImagePalette(c);
  return out;
}

ferrits_f32_array ts_gfx_load_wave_samples(int64_t wave) {
  Wave *w = (Wave *)(intptr_t)wave;
  float *s = LoadWaveSamples(*w);
  if (s == NULL) tsi_gfx_fail("LoadWaveSamples");
  size_t n = (size_t)((int64_t)w->frameCount * w->channels);
  float *dst = NULL;
  ferrits_f32_array out = ferrits_f32_array_alloc(n, &dst);
  ferrits_memcpy(dst, s, n * sizeof(float));
  UnloadWaveSamples(s);
  return out;
}

ferrits_i32_array ts_gfx_load_codepoints(const char *text) {
  int count = 0;
  int *cp = LoadCodepoints(text, &count);
  if (cp == NULL) tsi_gfx_fail("LoadCodepoints");
  size_t n = count > 0 ? (size_t)count : 0;
  int32_t *dst = NULL;
  ferrits_i32_array out = ferrits_i32_array_alloc(n, &dst);
  ferrits_memcpy(dst, cp, n * sizeof(int32_t));
  UnloadCodepoints(cp);
  return out;
}

// --------------------------------------------------------------- the arrays

static ferrits_str_array strings(char **from, int count) {
  size_t n = count > 0 ? (size_t)count : 0;
  ferrits_str_array out = ferrits_str_array_new(n);
  for (size_t i = 0; i < n; i++) {
    ferrits_str_array_push_cstr(out, from[i] == NULL ? "" : from[i]);
  }
  return out;
}

ferrits_str_array ts_gfx_load_text_lines(const char *text) {
  int count = 0;
  char **lines = LoadTextLines(text, &count);
  ferrits_str_array out = strings(lines, count);
  if (lines != NULL) UnloadTextLines(lines, count);
  return out;
}

ferrits_str_array ts_gfx_text_split(const char *text, int64_t delimiter) {
  int count = 0;
  char **parts = TextSplit(text, (char)delimiter, &count);
  return strings(parts, count);
}

ferrits_str ts_gfx_text_join(ferrits_str_array textList, const char *delimiter) {
  size_t n = ferrits_str_array_len(textList);
  char **raw = (char **)malloc((n > 0 ? n : 1) * sizeof(char *));
  if (raw == NULL) ferrits_throw_error("out of memory");
  for (size_t i = 0; i < n; i++) {
    ferrits_str s = ferrits_str_array_get(textList, i);
    raw[i] = (char *)(uintptr_t)(s == NULL ? "" : ferrits_str_cstr(s));
  }
  const char *joined = TextJoin(raw, (int)n, delimiter);
  free(raw);
  return tsi_gfx_str(joined);
}

static ferrits_num_array boxes(const void *base, size_t stride, int count) {
  size_t n = count > 0 ? (size_t)count : 0;
  double *d = NULL;
  ferrits_num_array out = ferrits_num_array_alloc(n, &d);
  for (size_t i = 0; i < n; i++) {
    d[i] = (double)tsi_gfx_box((const char *)base + i * stride, stride);
  }
  return out;
}

ferrits_num_array ts_gfx_load_materials(const char *fileName) {
  int count = 0;
  Material *m = LoadMaterials(fileName, &count);
  if (m == NULL) tsi_gfx_fail("LoadMaterials");
  ferrits_num_array out = boxes(m, sizeof(Material), count);
  MemFree(m);
  return out;
}

ferrits_num_array ts_gfx_load_model_animations(const char *fileName) {
  int count = 0;
  ModelAnimation *a = LoadModelAnimations(fileName, &count);
  if (a == NULL) tsi_gfx_fail("LoadModelAnimations");
  ferrits_num_array out = boxes(a, sizeof(ModelAnimation), count);
  MemFree(a);
  return out;
}

static ferrits_str_array paths_owned(FilePathList list) {
  ferrits_str_array out = ferrits_str_array_new(list.count);
  for (unsigned int i = 0; i < list.count; i++) {
    ferrits_str_array_push_cstr(out, list.paths[i] == NULL ? "" : list.paths[i]);
  }
  return out;
}

ferrits_str_array ts_gfx_load_dropped_files(void) {
  FilePathList list = LoadDroppedFiles();
  ferrits_str_array out = paths_owned(list);
  UnloadDroppedFiles(list);
  return out;
}

ferrits_str_array ts_gfx_load_directory_files(const char *dirPath) {
  FilePathList list = LoadDirectoryFiles(dirPath);
  ferrits_str_array out = paths_owned(list);
  UnloadDirectoryFiles(list);
  return out;
}

ferrits_str_array ts_gfx_load_directory_files_ex(const char *basePath,
                                                const char *filter,
                                                bool scanSubdirs) {
  FilePathList list =
      LoadDirectoryFilesEx(basePath, filter, scanSubdirs);
  ferrits_str_array out = paths_owned(list);
  UnloadDirectoryFiles(list);
  return out;
}

// ------------------------------------------------------------------- raygui

static char **borrow_strings(ferrits_str_array from, size_t *out_len) {
  size_t n = ferrits_str_array_len(from);
  char **raw = (char **)malloc((n > 0 ? n : 1) * sizeof(char *));
  if (raw == NULL) ferrits_throw_error("out of memory");
  for (size_t i = 0; i < n; i++) {
    ferrits_str s = ferrits_str_array_get(from, i);
    raw[i] = (char *)(uintptr_t)(s == NULL ? "" : ferrits_str_cstr(s));
  }
  *out_len = n;
  return raw;
}

static int32_t *three(int32_t *state, size_t len) {
  if (state == NULL || len < 3) {
    ferrits_throw_range_error("the state array needs three elements");
  }
  return state;
}

int32_t ts_gfx_gui_list_view_ex(double bx, double by, double bw, double bh,
                                ferrits_str_array text,
                                int32_t *state, size_t state_len) {
  size_t n = 0;
  char **raw = borrow_strings(text, &n);
  int32_t *st = three(state, state_len);
  Rectangle bounds = {(float)bx, (float)by, (float)bw, (float)bh};
  int r = GuiListViewEx(bounds, raw, (int)n, &st[0], &st[1], &st[2]);
  free(raw);
  return (int32_t)r;
}

int32_t ts_gfx_gui_tab_bar_ex(double bx, double by, double bw, double bh,
                              ferrits_str_array text,
                              int32_t *state, size_t state_len) {
  size_t n = 0;
  char **raw = borrow_strings(text, &n);
  int32_t *st = three(state, state_len);
  Rectangle bounds = {(float)bx, (float)by, (float)bw, (float)bh};
  int r = GuiTabBarEx(bounds, raw, (int)n, &st[0], &st[1], &st[2]);
  free(raw);
  return (int32_t)r;
}

ferrits_u32_array ts_gfx_gui_get_icons(void) {
  unsigned int *icons = GuiGetIcons();
  size_t n = (size_t)tsi_raygui_icon_max * (size_t)tsi_raygui_icon_words;
  uint32_t *dst = NULL;
  ferrits_u32_array out = ferrits_u32_array_alloc(n, &dst);
  if (icons != NULL) ferrits_memcpy(dst, icons, n * sizeof(uint32_t));
  return out;
}

static ferrits_str_array icon_names(char **names) {
  ferrits_str_array out = ferrits_str_array_new(names ? (size_t)tsi_raygui_icon_max : 0);
  if (names == NULL) return out;
  for (int i = 0; i < tsi_raygui_icon_max; i++) {
    ferrits_str_array_push_cstr(out, names[i] == NULL ? "" : names[i]);
    RL_FREE(names[i]);
  }
  RL_FREE(names);
  return out;
}

ferrits_str_array ts_gfx_gui_load_icons(const char *fileName, bool loadIconsName) {
  char **names = GuiLoadIcons(fileName, loadIconsName);
  return loadIconsName ? icon_names(names) : ferrits_str_array_new(0);
}

ferrits_str_array ts_gfx_gui_load_icons_from_memory(const uint8_t *fileData,
                                                   size_t fileData_len,
                                                   bool loadIconsName) {
  char **names = GuiLoadIconsFromMemory(fileData, (int)fileData_len, loadIconsName);
  return loadIconsName ? icon_names(names) : ferrits_str_array_new(0);
}

// ---------------------------------------------------------------- readbacks

ferrits_u8_array ts_gfx_rl_read_screen_pixels(int64_t width, int64_t height) {
  unsigned char *d = rlReadScreenPixels((int)width, (int)height);
  if (d == NULL) tsi_gfx_fail("rlReadScreenPixels");
  return bytes_owned(d, width * height * 4);
}

ferrits_u8_array ts_gfx_rl_read_texture_pixels(int64_t id, int64_t width,
                                              int64_t height, int64_t format) {
  void *d = rlReadTexturePixels((unsigned int)id, (int)width, (int)height,
                                (int)format);
  if (d == NULL) tsi_gfx_fail("rlReadTexturePixels");
  int n = GetPixelDataSize((int)width, (int)height, (int)format);
  return bytes_owned((unsigned char *)d, n);
}

ferrits_i32_array ts_gfx_rl_get_shader_locs_default(void) {
  int *locs = rlGetShaderLocsDefault();
  int32_t *dst = NULL;
  ferrits_i32_array out = ferrits_i32_array_alloc(RL_MAX_SHADER_LOCATIONS, &dst);
  if (locs != NULL) ferrits_memcpy(dst, locs, RL_MAX_SHADER_LOCATIONS * sizeof(int32_t));
  return out;
}

// -------------------------------------------------------------- font atlas

int64_t ts_gfx_load_font_data(const uint8_t *fileData, size_t fileData_len,
                              int64_t fontSize,
                              int32_t *codepoints, size_t codepoints_len,
                              int64_t type,
                              int32_t *outCount, size_t outCount_len) {
  int count = 0;
  int *cps = codepoints_len == 0 ? NULL : codepoints;
  GlyphInfo *g = LoadFontData(fileData, (int)fileData_len, (int)fontSize,
                              cps, (int)codepoints_len, (int)type, &count);
  if (g == NULL) tsi_gfx_fail("LoadFontData");
  if (outCount != NULL && outCount_len > 0) {
    outCount[0] = (int32_t)count;
  }
  return (int64_t)(intptr_t)g;
}

int64_t ts_gfx_gen_image_font_atlas(int64_t glyphs, int64_t glyphCount,
                                    int64_t fontSize, int64_t padding,
                                    int64_t packMethod,
                                    int32_t *outRecs, size_t outRecs_len) {
  Rectangle *recs = NULL;
  Image img = GenImageFontAtlas((const GlyphInfo *)(intptr_t)glyphs, &recs,
                                (int)glyphCount, (int)fontSize, (int)padding,
                                (int)packMethod);
  if (img.data == NULL) tsi_gfx_fail("GenImageFontAtlas");
  if (outRecs != NULL && outRecs_len >= 2) {
    uint64_t p = (uint64_t)(uintptr_t)recs;
    outRecs[0] = (int32_t)(uint32_t)(p & 0xffffffffu);
    outRecs[1] = (int32_t)(uint32_t)(p >> 32);
  }
  return tsi_gfx_box(&img, sizeof img);
}

void ts_gfx_unload_font_data(int64_t glyphs, int64_t glyphCount) {
  UnloadFontData((GlyphInfo *)(intptr_t)glyphs, (int)glyphCount);
}

int64_t ts_gfx_make_font(int64_t baseSize, int64_t glyphCount, int64_t padding,
                         int64_t texId, int64_t texWidth, int64_t texHeight,
                         int64_t texMipmaps, int64_t texFormat, int64_t recs,
                         int64_t glyphs) {
  Font f;
  f.baseSize = (int)baseSize;
  f.glyphCount = (int)glyphCount;
  f.glyphPadding = (int)padding;
  f.texture.id = (unsigned int)texId;
  f.texture.width = (int)texWidth;
  f.texture.height = (int)texHeight;
  f.texture.mipmaps = (int)texMipmaps;
  f.texture.format = (int)texFormat;
  f.recs = (Rectangle *)(intptr_t)recs;
  f.glyphs = (GlyphInfo *)(intptr_t)glyphs;
  return tsi_gfx_box(&f, sizeof f);
}

// ------------------------------------------------- meshes and materials

#define TS_MATERIAL_MAPS 12

static void *mesh_dup(const void *data, size_t len, size_t elem_size) {
  if (data == NULL || len == 0) return NULL;
  size_t n = len * elem_size;
  void *p = RL_MALLOC(n);
  if (p == NULL) ferrits_throw_error("out of memory building a mesh");
  memcpy(p, data, n);
  return p;
}

int64_t ts_gfx_make_mesh(const float *vertices, size_t vertices_len,
                         const float *texcoords, size_t texcoords_len,
                         const float *normals, size_t normals_len,
                         const uint8_t *colors, size_t colors_len,
                         const uint16_t *indices, size_t indices_len) {
  if (vertices_len == 0 || vertices_len % 3 != 0) {
    ferrits_throw_error("a mesh needs three floats per vertex position");
  }
  size_t count = vertices_len / 3;
  if (texcoords_len != 0 && texcoords_len != count * 2) {
    ferrits_throw_error("a mesh needs two texture coordinates per vertex");
  }
  if (normals_len != 0 && normals_len != count * 3) {
    ferrits_throw_error("a mesh needs three floats per vertex normal");
  }
  if (colors_len != 0 && colors_len != count * 4) {
    ferrits_throw_error("a mesh needs four bytes per vertex colour");
  }
  if (indices_len % 3 != 0) {
    ferrits_throw_error("a mesh needs three indices per triangle");
  }
  if (indices_len == 0 && count % 3 != 0) {
    ferrits_throw_error("a mesh with no indices needs three vertices per triangle");
  }
  if (count > 65536 && indices_len != 0) {
    ferrits_throw_error("an indexed mesh cannot have more than 65536 vertices");
  }
  Mesh m = {0};
  m.vertexCount = (int)count;
  m.triangleCount = indices_len != 0 ? (int)(indices_len / 3) : (int)(count / 3);
  m.vertices = (float *)mesh_dup(vertices, vertices_len, sizeof(float));
  m.texcoords = (float *)mesh_dup(texcoords, texcoords_len, sizeof(float));
  m.normals = (float *)mesh_dup(normals, normals_len, sizeof(float));
  m.colors = (unsigned char *)mesh_dup(colors, colors_len, sizeof(uint8_t));
  m.indices = (unsigned short *)mesh_dup(indices, indices_len, sizeof(uint16_t));
  return tsi_gfx_box(&m, sizeof m);
}

void ts_gfx_unload_model_animation(int64_t h) {
  ModelAnimation *a = (ModelAnimation *)(intptr_t)h;
  if (a == NULL) return;
  if (a->keyframePoses != NULL) {
    for (int i = 0; i < a->keyframeCount; i++) RL_FREE(a->keyframePoses[i]);
    RL_FREE(a->keyframePoses);
  }
  a->keyframePoses = NULL;
  a->keyframeCount = 0;
  tsi_gfx_unbox(h);
}

void ts_gfx_set_material_shader(int64_t material, int64_t shader) {
  Material *m = (Material *)(intptr_t)material;
  Shader *s = (Shader *)(intptr_t)shader;
  if (m == NULL || s == NULL) return;
  m->shader = *s;
}

void ts_gfx_set_material_map(int64_t material, int64_t mapType, int64_t color,
                             double value) {
  Material *m = (Material *)(intptr_t)material;
  if (m == NULL || m->maps == NULL) return;
  if (mapType < 0 || mapType >= TS_MATERIAL_MAPS) {
    ferrits_throw_error("that material map is out of range");
  }
  m->maps[mapType].color = tsi_gfx_color(color);
  m->maps[mapType].value = (float)value;
}

// ------------------------------------------------------------------ logging

void ts_gfx_trace_log(int64_t logLevel, const char *text) {
  TraceLog((int)logLevel, "%s", text);
}
