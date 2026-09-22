// Canvas 2D's runtime: the handles a program holds, and the shim they reach.
//
// `runtime/skia.cc` is C++ linked against Skia and against the same Dawn the
// WebGPU runtime loads, and it is a shared library of its own for the reason
// Dawn is one: a program that never draws in two dimensions should carry
// neither. So this file loads it the way `webgpu.c` loads Dawn, through a
// table of procedures resolved once, and every `ts_canvas_*` a program calls
// forwards to one of them.
//
// What crosses into TypeScript is a `TsSkiaValue`, counted like everything
// else and carrying its kind, which is the shape `TsGpuValue` already has
// for the same reason: a canvas, a path and a gradient are one type to the
// compiler and three here.

#include "canvas.h"

#include "except.h"
#include "rt.h"
#include "text.h"
#include "arraybuffer.h"
#include "webgpu.h"

#include <dlfcn.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct TsSkiaContext TsSkiaContext;
typedef struct TsSkiaSurface TsSkiaSurface;
typedef struct TsSkiaPath TsSkiaPath;
typedef struct TsSkiaPaint TsSkiaPaint;
typedef struct TsSkiaImage TsSkiaImage;

#define SKIA_PROCS(X) \
  X(context_new, TsSkiaContext *, (void *instance, void *device, void *queue)) \
  X(context_families, int32_t, (TsSkiaContext *context)) \
  X(context_free, void, (TsSkiaContext *context)) \
  X(surface_for_texture, TsSkiaSurface *, (TsSkiaContext *c, void *texture, int32_t w, int32_t h)) \
  X(surface_free, void, (TsSkiaSurface *surface)) \
  X(set_fill, void, (TsSkiaSurface *s, uint32_t colour)) \
  X(set_stroke, void, (TsSkiaSurface *s, uint32_t colour, double width)) \
  X(set_font, void, (TsSkiaSurface *s, const char *family, size_t length, double size, int32_t stretch)) \
  X(set_text_style, void, (TsSkiaSurface *s, double letter, double word, int32_t dir, int32_t kern, int32_t caps, int32_t render)) \
  X(set_lang, void, (TsSkiaSurface *s, const char *tag, size_t length)) \
  X(clear, void, (TsSkiaSurface *s, uint32_t colour)) \
  X(fill_rect, void, (TsSkiaSurface *s, double x, double y, double w, double h)) \
  X(stroke_rect, void, (TsSkiaSurface *s, double x, double y, double w, double h)) \
  X(fill_circle, void, (TsSkiaSurface *s, double x, double y, double radius)) \
  X(fill_round_rect, void, (TsSkiaSurface *s, double x, double y, double w, double h, double r)) \
  X(fill_text, void, (TsSkiaSurface *s, const char *t, size_t n, double x, double y)) \
  X(measure_text, double, (TsSkiaSurface *s, const char *t, size_t n)) \
  X(save, void, (TsSkiaSurface *s)) \
  X(restore, void, (TsSkiaSurface *s)) \
  X(translate, void, (TsSkiaSurface *s, double x, double y)) \
  X(rotate, void, (TsSkiaSurface *s, double radians)) \
  X(scale, void, (TsSkiaSurface *s, double x, double y)) \
  X(flush, int32_t, (TsSkiaContext *context)) \
  X(forget_textures, void, (TsSkiaContext *context)) \
  X(path_new, TsSkiaPath *, (void)) \
  X(path_free, void, (TsSkiaPath *path)) \
  X(begin_path, void, (TsSkiaSurface *s)) \
  X(move_to, void, (TsSkiaSurface *s, TsSkiaPath *p, double x, double y)) \
  X(line_to, void, (TsSkiaSurface *s, TsSkiaPath *p, double x, double y)) \
  X(quad_to, void, (TsSkiaSurface *s, TsSkiaPath *p, double cx, double cy, double x, double y)) \
  X(cubic_to, void, (TsSkiaSurface *s, TsSkiaPath *p, double c1x, double c1y, double c2x, double c2y, double x, double y)) \
  X(arc_to, void, (TsSkiaSurface *s, TsSkiaPath *p, double x1, double y1, double x2, double y2, double r)) \
  X(arc, void, (TsSkiaSurface *s, TsSkiaPath *p, double x, double y, double r, double a, double b, int32_t ccw)) \
  X(ellipse, void, (TsSkiaSurface *s, TsSkiaPath *p, double x, double y, double rx, double ry, double rot, double a, double b, int32_t ccw)) \
  X(path_rect, void, (TsSkiaSurface *s, TsSkiaPath *p, double x, double y, double w, double h)) \
  X(path_round_rect, void, (TsSkiaSurface *s, TsSkiaPath *p, double x, double y, double w, double h, double r)) \
  X(close_path, void, (TsSkiaSurface *s, TsSkiaPath *p)) \
  X(add_path, void, (TsSkiaSurface *s, TsSkiaPath *p, TsSkiaPath *other)) \
  X(fill_path, void, (TsSkiaSurface *s, TsSkiaPath *p, int32_t evenOdd)) \
  X(stroke_path, void, (TsSkiaSurface *s, TsSkiaPath *p)) \
  X(clip_path, void, (TsSkiaSurface *s, TsSkiaPath *p, int32_t evenOdd)) \
  X(point_in_path, int32_t, (TsSkiaSurface *s, TsSkiaPath *p, double x, double y, int32_t evenOdd)) \
  X(point_in_stroke, int32_t, (TsSkiaSurface *s, TsSkiaPath *p, double x, double y)) \
  X(set_line_style, void, (TsSkiaSurface *s, int32_t cap, int32_t join, double miter)) \
  X(set_alpha, void, (TsSkiaSurface *s, double alpha)) \
  X(set_text_align, void, (TsSkiaSurface *s, double align, double baseline)) \
  X(stroke_text, void, (TsSkiaSurface *s, const char *t, size_t n, double x, double y)) \
  X(text_metrics, void, (TsSkiaSurface *s, const char *t, size_t n, double *out)) \
  X(transform, void, (TsSkiaSurface *s, double a, double b, double c, double d, double e, double f)) \
  X(set_transform, void, (TsSkiaSurface *s, double a, double b, double c, double d, double e, double f)) \
  X(reset_transform, void, (TsSkiaSurface *s)) \
  X(get_transform, void, (TsSkiaSurface *s, double *out)) \
  X(set_line_dash, void, (TsSkiaSurface *s, const double *segments, size_t n, double offset)) \
  X(set_composite, void, (TsSkiaSurface *s, int32_t mode)) \
  X(set_shadow, void, (TsSkiaSurface *s, uint32_t colour, double blur, double x, double y)) \
  X(reset, void, (TsSkiaSurface *s)) \
  X(set_filter, void, (TsSkiaSurface *s, const double *functions, size_t n)) \
  X(clear_rect, void, (TsSkiaSurface *s, double x, double y, double w, double h)) \
  X(set_smoothing, void, (TsSkiaSurface *s, int32_t enabled, int32_t quality)) \
  X(paint_gradient, TsSkiaPaint *, (int32_t kind, const double *geometry, size_t n)) \
  X(paint_pattern, TsSkiaPaint *, (TsSkiaImage *image, int32_t repeat)) \
  X(paint_free, void, (TsSkiaPaint *paint)) \
  X(paint_stop, void, (TsSkiaPaint *paint, double offset, uint32_t colour)) \
  X(set_fill_paint, void, (TsSkiaSurface *s, TsSkiaPaint *paint)) \
  X(set_stroke_paint, void, (TsSkiaSurface *s, TsSkiaPaint *paint)) \
  X(image_decode, TsSkiaImage *, (const uint8_t *bytes, size_t n)) \
  X(image_pixels, TsSkiaImage *, (const uint8_t *bytes, size_t n, int32_t w, int32_t h)) \
  X(image_free, void, (TsSkiaImage *image)) \
  X(image_width, int32_t, (TsSkiaImage *image)) \
  X(image_height, int32_t, (TsSkiaImage *image)) \
  X(draw_image, void, (TsSkiaSurface *s, TsSkiaImage *i, double sx, double sy, double sw, double sh, double dx, double dy, double dw, double dh)) \
  X(put_pixels, void, (TsSkiaSurface *s, TsSkiaImage *i, double dx, double dy, double sx, double sy, double sw, double sh)) \
  X(read_pixels, int32_t, (TsSkiaSurface *s, int32_t x, int32_t y, int32_t w, int32_t h, uint8_t *out))

#define SKIA_MEMBER(name, ret, args) ret (*name) args;
static struct {
  SKIA_PROCS(SKIA_MEMBER)
} skia;
#undef SKIA_MEMBER

static pthread_once_t skia_once = PTHREAD_ONCE_INIT;
static const char *skia_load_error;
/// `dlerror`'s answer, copied: it is valid only until the next call, and the
/// message is read when a program reaches a canvas rather than here.
static char skia_dlerror[512];

static void load_skia(void) {
  const char *path = getenv("TSLLVM_SKIA_LIBRARY");
  void *library = dlopen(path && *path ? path : "libtsllvm_skia.so", RTLD_NOW | RTLD_LOCAL);
  if (!library) {
    // What the loader said, rather than a guess at it: the shim names the
    // ICU symbols this program publishes, so an unresolved one is the
    // interesting half of the message and used to be thrown away.
    const char *why = dlerror();
    snprintf(skia_dlerror, sizeof skia_dlerror,
        "Cannot load Skia: %s; set TSLLVM_SKIA_LIBRARY to the built libtsllvm_skia.so",
        why ? why : "no such file");
    skia_load_error = skia_dlerror;
    return;
  }
#define SKIA_LOAD(name, ret, args) do { \
    void *address = dlsym(library, "ts_skia_" #name); \
    if (!address) { \
      skia_load_error = "libtsllvm_skia.so does not export ts_skia_" #name; \
      return; \
    } \
    memcpy(&skia.name, &address, sizeof address); \
  } while (0);
  SKIA_PROCS(SKIA_LOAD)
#undef SKIA_LOAD
}

struct TsSkiaValue {
  int32_t rc;
  int32_t kind;
  TsiSkiaKind type;
  TsSkiaValue *parent;
  union {
    TsSkiaContext *context;
    TsSkiaSurface *surface;
    TsSkiaPath *path;
    TsSkiaPaint *paint;
    TsSkiaImage *image;
  } handle;
};

static TsSkiaValue *new_skia(TsiSkiaKind type, TsSkiaValue *parent) {
  TsSkiaValue *value = tsi_xalloc_k(sizeof *value, TS_K_MISC);
  value->rc = 1;
  value->kind = TS_OBJ_SKIA;
  value->type = type;
  value->parent = parent;
  if (parent) ts_skia_dup(parent);
  return value;
}

void ts_skia_dup(TsSkiaValue *value) {
  if (value && (void *)value != tsi_null) value->rc++;
}

void ts_skia_drop(TsSkiaValue *value) {
  if (!value || (void *)value == tsi_null || --value->rc > 0) return;
  switch (value->type) {
    case TSI_SKIA_CONTEXT:
      if (value->handle.context) skia.context_free(value->handle.context);
      break;
    case TSI_SKIA_SURFACE:
      if (value->handle.surface) skia.surface_free(value->handle.surface);
      break;
    case TSI_SKIA_PATH:
      if (value->handle.path) skia.path_free(value->handle.path);
      break;
    case TSI_SKIA_PAINT:
      if (value->handle.paint) skia.paint_free(value->handle.paint);
      break;
    case TSI_SKIA_IMAGE:
      if (value->handle.image) skia.image_free(value->handle.image);
      break;
  }
  if (value->parent) ts_skia_drop(value->parent);
  tsi_stat_release(sizeof *value);
  free(value);
}

TS_ELEM_OPS(ts_elem_skia, TsSkiaValue, ts_skia_dup, ts_skia_drop);

static TsSkiaValue *require_skia(TsSkiaValue *value, TsiSkiaKind type) {
  if (!value || (void *)value == tsi_null || value->kind != TS_OBJ_SKIA || value->type != type) {
    tsi_throw_named("TypeError", "Expected a canvas of this kind");
  }
  return value;
}

/// Skia's context, on the device the WebGPU surface already made. What is
/// passed is a `GPUDevice` rather than anything of this file's, because
/// there is one device and the program already has it.
TsSkiaValue *ts_canvas_context(TsGpuValue *device) {
  pthread_once(&skia_once, load_skia);
  if (skia_load_error) tsi_throw_dom("NotSupportedError", skia_load_error);
  void *instance = NULL, *handle = NULL, *queue = NULL;
  tsi_gpu_device_parts(device, &instance, &handle, &queue);
  TsSkiaContext *context = skia.context_new(instance, handle, queue);
  if (!context) tsi_throw_dom("OperationError", "Skia could not use this WebGPU device");
  TsSkiaValue *value = new_skia(TSI_SKIA_CONTEXT, NULL);
  value->handle.context = context;
  return value;
}

double ts_canvas_families(TsSkiaValue *context) {
  require_skia(context, TSI_SKIA_CONTEXT);
  return skia.context_families(context->handle.context);
}

/// A canvas over the texture the swapchain handed out. It holds the context
/// so that the context outlives it, which is what `parent` is for here and
/// in `webgpu.c` both.
TsSkiaValue *ts_canvas_surface(TsSkiaValue *context, TsGpuValue *texture,
    double width, double height) {
  require_skia(context, TSI_SKIA_CONTEXT);
  void *native = tsi_gpu_texture_handle(texture);
  TsSkiaSurface *surface = skia.surface_for_texture(context->handle.context, native,
      (int32_t)width, (int32_t)height);
  if (!surface) tsi_throw_dom("OperationError", "Skia could not draw into this texture");
  TsSkiaValue *value = new_skia(TSI_SKIA_SURFACE, context);
  value->handle.surface = surface;
  return value;
}

#define SURFACE(v) (require_skia((v), TSI_SKIA_SURFACE)->handle.surface)

void ts_canvas_set_fill(TsSkiaValue *s, double colour) {
  skia.set_fill(SURFACE(s), (uint32_t)colour);
}

void ts_canvas_set_stroke(TsSkiaValue *s, double colour, double width) {
  skia.set_stroke(SURFACE(s), (uint32_t)colour, width);
}

void ts_canvas_set_font(TsSkiaValue *s, TsString *family, double size, double stretch) {
  const char *text = family ? tsi_bytes(family) : "";
  size_t length = family ? (size_t)family->len : 0;
  skia.set_font(SURFACE(s), text, length, size, (int32_t)stretch);
}

void ts_canvas_set_text_style(TsSkiaValue *s, double letterSpacing, double wordSpacing,
    double direction, double kerning, double variantCaps, double rendering) {
  skia.set_text_style(SURFACE(s), letterSpacing, wordSpacing, (int32_t)direction,
      (int32_t)kerning, (int32_t)variantCaps, (int32_t)rendering);
}

void ts_canvas_set_lang(TsSkiaValue *s, TsString *tag) {
  const char *text = tag ? tsi_bytes(tag) : "";
  size_t length = tag ? (size_t)tag->len : 0;
  skia.set_lang(SURFACE(s), text, length);
}

void ts_canvas_clear(TsSkiaValue *s, double colour) {
  skia.clear(SURFACE(s), (uint32_t)colour);
}

void ts_canvas_fill_rect(TsSkiaValue *s, double x, double y, double w, double h) {
  skia.fill_rect(SURFACE(s), x, y, w, h);
}

void ts_canvas_stroke_rect(TsSkiaValue *s, double x, double y, double w, double h) {
  skia.stroke_rect(SURFACE(s), x, y, w, h);
}

void ts_canvas_fill_circle(TsSkiaValue *s, double x, double y, double radius) {
  skia.fill_circle(SURFACE(s), x, y, radius);
}

void ts_canvas_fill_round_rect(TsSkiaValue *s, double x, double y, double w, double h, double r) {
  skia.fill_round_rect(SURFACE(s), x, y, w, h, r);
}

void ts_canvas_fill_text(TsSkiaValue *s, TsString *text, double x, double y) {
  if (!text) return;
  skia.fill_text(SURFACE(s), tsi_bytes(text), (size_t)text->len, x, y);
}

double ts_canvas_measure_text(TsSkiaValue *s, TsString *text) {
  if (!text) return 0;
  return skia.measure_text(SURFACE(s), tsi_bytes(text), (size_t)text->len);
}

void ts_canvas_save(TsSkiaValue *s) { skia.save(SURFACE(s)); }
void ts_canvas_restore(TsSkiaValue *s) { skia.restore(SURFACE(s)); }
void ts_canvas_translate(TsSkiaValue *s, double x, double y) { skia.translate(SURFACE(s), x, y); }
void ts_canvas_rotate(TsSkiaValue *s, double radians) { skia.rotate(SURFACE(s), radians); }
void ts_canvas_scale(TsSkiaValue *s, double x, double y) { skia.scale(SURFACE(s), x, y); }

// ---- paths -------------------------------------------------------------
//
// Every one of these takes the canvas and a path, and the path may be
// absent: the standard's members come in pairs, one on the context using its
// own path and one taking a `Path2D`, and both are this call with the second
// handle null or not.

static TsSkiaPath *path_of(TsSkiaValue *path) {
  if (!path || (void *)path == tsi_null) return NULL;
  return require_skia(path, TSI_SKIA_PATH)->handle.path;
}

/// The canvas a path member was called on, where there is one. A `Path2D`
/// builds without a canvas, so the two handles are each optional and one of
/// them has to be there: the shim answers nothing if neither is.
static TsSkiaSurface *surface_or_null(TsSkiaValue *value) {
  if (!value || (void *)value == tsi_null) return NULL;
  return require_skia(value, TSI_SKIA_SURFACE)->handle.surface;
}

TsSkiaValue *ts_canvas_path(void) {
  pthread_once(&skia_once, load_skia);
  if (skia_load_error) tsi_throw_dom("NotSupportedError", skia_load_error);
  TsSkiaPath *path = skia.path_new();
  if (!path) tsi_throw_dom("OperationError", "Skia could not make a path");
  TsSkiaValue *value = new_skia(TSI_SKIA_PATH, NULL);
  value->handle.path = path;
  return value;
}

void ts_canvas_begin_path(TsSkiaValue *s) { skia.begin_path(SURFACE(s)); }

void ts_canvas_move_to(TsSkiaValue *s, TsSkiaValue *p, double x, double y) {
  skia.move_to(surface_or_null(s), path_of(p), x, y);
}

void ts_canvas_line_to(TsSkiaValue *s, TsSkiaValue *p, double x, double y) {
  skia.line_to(surface_or_null(s), path_of(p), x, y);
}

void ts_canvas_quad_to(TsSkiaValue *s, TsSkiaValue *p, double cx, double cy, double x, double y) {
  skia.quad_to(surface_or_null(s), path_of(p), cx, cy, x, y);
}

void ts_canvas_cubic_to(TsSkiaValue *s, TsSkiaValue *p, double c1x, double c1y,
    double c2x, double c2y, double x, double y) {
  skia.cubic_to(surface_or_null(s), path_of(p), c1x, c1y, c2x, c2y, x, y);
}

void ts_canvas_arc_to(TsSkiaValue *s, TsSkiaValue *p, double x1, double y1,
    double x2, double y2, double radius) {
  skia.arc_to(surface_or_null(s), path_of(p), x1, y1, x2, y2, radius);
}

void ts_canvas_arc(TsSkiaValue *s, TsSkiaValue *p, double x, double y, double radius,
    double start, double end, int32_t counter) {
  skia.arc(surface_or_null(s), path_of(p), x, y, radius, start, end, counter);
}

void ts_canvas_ellipse(TsSkiaValue *s, TsSkiaValue *p, double x, double y,
    double rx, double ry, double rotation, double start, double end, int32_t counter) {
  skia.ellipse(surface_or_null(s), path_of(p), x, y, rx, ry, rotation, start, end, counter);
}

void ts_canvas_path_rect(TsSkiaValue *s, TsSkiaValue *p, double x, double y, double w, double h) {
  skia.path_rect(surface_or_null(s), path_of(p), x, y, w, h);
}

void ts_canvas_path_round_rect(TsSkiaValue *s, TsSkiaValue *p, double x, double y,
    double w, double h, double radius) {
  skia.path_round_rect(surface_or_null(s), path_of(p), x, y, w, h, radius);
}

void ts_canvas_close_path(TsSkiaValue *s, TsSkiaValue *p) {
  skia.close_path(surface_or_null(s), path_of(p));
}

void ts_canvas_add_path(TsSkiaValue *s, TsSkiaValue *p, TsSkiaValue *other) {
  skia.add_path(surface_or_null(s), path_of(p), path_of(other));
}

void ts_canvas_fill_path(TsSkiaValue *s, TsSkiaValue *p, int32_t evenOdd) {
  skia.fill_path(surface_or_null(s), path_of(p), evenOdd);
}

void ts_canvas_stroke_path(TsSkiaValue *s, TsSkiaValue *p) {
  skia.stroke_path(surface_or_null(s), path_of(p));
}

void ts_canvas_clip_path(TsSkiaValue *s, TsSkiaValue *p, int32_t evenOdd) {
  skia.clip_path(surface_or_null(s), path_of(p), evenOdd);
}

double ts_canvas_point_in_path(TsSkiaValue *s, TsSkiaValue *p, double x, double y,
    int32_t evenOdd) {
  return skia.point_in_path(surface_or_null(s), path_of(p), x, y, evenOdd);
}

double ts_canvas_point_in_stroke(TsSkiaValue *s, TsSkiaValue *p, double x, double y) {
  return skia.point_in_stroke(surface_or_null(s), path_of(p), x, y);
}

void ts_canvas_set_line_style(TsSkiaValue *s, double cap, double join, double miter) {
  skia.set_line_style(SURFACE(s), (int32_t)cap, (int32_t)join, miter);
}

void ts_canvas_set_alpha(TsSkiaValue *s, double alpha) { skia.set_alpha(SURFACE(s), alpha); }

void ts_canvas_set_text_align(TsSkiaValue *s, double align, double baseline) {
  skia.set_text_align(SURFACE(s), align, baseline);
}

void ts_canvas_stroke_text(TsSkiaValue *s, TsString *text, double x, double y) {
  if (!text) return;
  skia.stroke_text(SURFACE(s), tsi_bytes(text), (size_t)text->len, x, y);
}

/// The seven numbers `TextMetrics` carries, written into an array the caller
/// owns: one crossing rather than nine.
void ts_canvas_text_metrics(TsSkiaValue *s, TsString *text, TsArray *out) {
  if (!text || !out || out->elem_size != (int64_t)sizeof(double) || out->len < 7) {
    tsi_throw_named("TypeError", "Text metrics want a Float64Array of seven");
  }
  tsi_view_validate(out);
  // Through `memcpy` rather than a cast: a view's bytes carry no alignment
  // of their own, and the seven numbers are copied into the caller's array
  // the same way every other view is written.
  double metrics[7] = {0};
  skia.text_metrics(SURFACE(s), tsi_bytes(text), (size_t)text->len, metrics);
  memcpy(out->data, metrics, sizeof metrics);
}

void ts_canvas_forget_textures(TsSkiaValue *context) {
  require_skia(context, TSI_SKIA_CONTEXT);
  skia.forget_textures(context->handle.context);
}

/// Everything drawn since the last one, handed to the device. The frame is
/// presented by whatever owns the window, which is the WebGPU surface.
void ts_canvas_flush(TsSkiaValue *context) {
  require_skia(context, TSI_SKIA_CONTEXT);
  skia.flush(context->handle.context);
}

// ---- the transform, the effects, and the state behind them -------------

void ts_canvas_transform(TsSkiaValue *s, double a, double b, double c, double d,
    double e, double f) {
  skia.transform(SURFACE(s), a, b, c, d, e, f);
}

void ts_canvas_set_transform(TsSkiaValue *s, double a, double b, double c, double d,
    double e, double f) {
  skia.set_transform(SURFACE(s), a, b, c, d, e, f);
}

void ts_canvas_reset_transform(TsSkiaValue *s) { skia.reset_transform(SURFACE(s)); }

void ts_canvas_get_transform(TsSkiaValue *s, TsArray *out) {
  if (!out || out->elem_size != (int64_t)sizeof(double) || out->len < 6) {
    tsi_throw_named("TypeError", "A transform wants a Float64Array of six");
  }
  tsi_view_validate(out);
  double matrix[6] = {0};
  skia.get_transform(SURFACE(s), matrix);
  memcpy(out->data, matrix, sizeof matrix);
}

/// The dash pattern, read out of the caller's array.
///
/// The list arrives with an even count, because `getLineDash` answers the
/// doubled list the standard says it answers and the doubling belongs
/// wherever that answer is kept.
void ts_canvas_set_line_dash(TsSkiaValue *s, TsArray *segments, double offset) {
  if (!segments || (void *)segments == tsi_null) {
    skia.set_line_dash(SURFACE(s), NULL, 0, offset);
    return;
  }
  if (segments->elem_size != (int64_t)sizeof(double)) {
    tsi_throw_named("TypeError", "A dash pattern wants a Float64Array");
  }
  tsi_view_validate(segments);
  // Copied rather than cast: a view's bytes carry no alignment of their own,
  // which is why the metrics go out through `memcpy` too. A pattern longer
  // than the eight a dashed line usually has takes the heap.
  const size_t count = (size_t)segments->len;
  double inline_dash[8];
  double *dash = count <= 8 ? inline_dash : tsi_xalloc_k(count * sizeof(double), TS_K_MISC);
  memcpy(dash, segments->data, count * sizeof(double));
  skia.set_line_dash(SURFACE(s), dash, count, offset);
  if (dash != inline_dash) {
    tsi_stat_release(count * sizeof(double));
    free(dash);
  }
}

void ts_canvas_set_composite(TsSkiaValue *s, double mode) {
  skia.set_composite(SURFACE(s), (int32_t)mode);
}

void ts_canvas_set_shadow(TsSkiaValue *s, double colour, double blur, double x, double y) {
  skia.set_shadow(SURFACE(s), (uint32_t)colour, blur, x, y);
}

void ts_canvas_reset(TsSkiaValue *s) { skia.reset(SURFACE(s)); }

/// `filter`, as five numbers a function rather than as the string a program
/// wrote: the CSS grammar is read in TypeScript, where the rest of the
/// colour and font grammars are read.
void ts_canvas_set_filter(TsSkiaValue *s, TsArray *functions) {
  if (!functions || (void *)functions == tsi_null || functions->len == 0) {
    skia.set_filter(SURFACE(s), NULL, 0);
    return;
  }
  if (functions->elem_size != (int64_t)sizeof(double)) {
    tsi_throw_named("TypeError", "A filter wants a Float64Array");
  }
  tsi_view_validate(functions);
  // Copied rather than cast, a view's bytes carrying no alignment of their
  // own. Eight functions is more than any `filter` string has.
  const size_t count = (size_t)functions->len;
  double inline_chain[40];
  double *chain = count <= 40 ? inline_chain : tsi_xalloc_k(count * sizeof(double), TS_K_MISC);
  memcpy(chain, functions->data, count * sizeof(double));
  skia.set_filter(SURFACE(s), chain, count);
  if (chain != inline_chain) {
    tsi_stat_release(count * sizeof(double));
    free(chain);
  }
}

void ts_canvas_clear_rect(TsSkiaValue *s, double x, double y, double w, double h) {
  skia.clear_rect(SURFACE(s), x, y, w, h);
}

void ts_canvas_set_smoothing(TsSkiaValue *s, double enabled, double quality) {
  skia.set_smoothing(SURFACE(s), (int32_t)enabled, (int32_t)quality);
}

// ---- gradients, patterns and images ------------------------------------

/// A gradient, which is a description rather than a shader: the standard
/// lets a program add a stop after it has drawn with one.
TsSkiaValue *ts_canvas_gradient(double kind, TsArray *geometry) {
  pthread_once(&skia_once, load_skia);
  if (skia_load_error) tsi_throw_dom("NotSupportedError", skia_load_error);
  if (!geometry || geometry->elem_size != (int64_t)sizeof(double)) {
    tsi_throw_named("TypeError", "A gradient wants a Float64Array of its geometry");
  }
  tsi_view_validate(geometry);
  double numbers[6] = {0};
  const size_t count = (size_t)geometry->len < 6 ? (size_t)geometry->len : 6;
  memcpy(numbers, geometry->data, count * sizeof(double));
  TsSkiaPaint *paint = skia.paint_gradient((int32_t)kind, numbers, count);
  if (!paint) tsi_throw_dom("OperationError", "Skia could not make this gradient");
  TsSkiaValue *value = new_skia(TSI_SKIA_PAINT, NULL);
  value->handle.paint = paint;
  return value;
}

void ts_canvas_add_stop(TsSkiaValue *paint, double offset, double colour) {
  require_skia(paint, TSI_SKIA_PAINT);
  skia.paint_stop(paint->handle.paint, offset, (uint32_t)colour);
}

/// A pattern holds the image it repeats, which is what `parent` is for: the
/// image outlives every pattern made from it.
TsSkiaValue *ts_canvas_pattern(TsSkiaValue *image, double repeat) {
  require_skia(image, TSI_SKIA_IMAGE);
  TsSkiaPaint *paint = skia.paint_pattern(image->handle.image, (int32_t)repeat);
  if (!paint) tsi_throw_dom("OperationError", "Skia could not make this pattern");
  TsSkiaValue *value = new_skia(TSI_SKIA_PAINT, image);
  value->handle.paint = paint;
  return value;
}

static TsSkiaPaint *paint_or_null(TsSkiaValue *value) {
  if (!value || (void *)value == tsi_null) return NULL;
  return require_skia(value, TSI_SKIA_PAINT)->handle.paint;
}

void ts_canvas_set_fill_paint(TsSkiaValue *s, TsSkiaValue *paint) {
  skia.set_fill_paint(SURFACE(s), paint_or_null(paint));
}

void ts_canvas_set_stroke_paint(TsSkiaValue *s, TsSkiaValue *paint) {
  skia.set_stroke_paint(SURFACE(s), paint_or_null(paint));
}

/// An image decoded from the bytes of a file, which is PNG, JPEG or WebP
/// here: what Skia was built with decoders for.
TsSkiaValue *ts_canvas_image(TsArray *bytes) {
  pthread_once(&skia_once, load_skia);
  if (skia_load_error) tsi_throw_dom("NotSupportedError", skia_load_error);
  if (!bytes || bytes->elem_size != 1) {
    tsi_throw_named("TypeError", "An image wants the file's bytes as a Uint8Array");
  }
  tsi_view_validate(bytes);
  TsSkiaImage *image = skia.image_decode((const uint8_t *)bytes->data, (size_t)bytes->len);
  if (!image) {
    tsi_throw_dom("InvalidStateError", "These bytes are not an image this build can decode");
  }
  TsSkiaValue *value = new_skia(TSI_SKIA_IMAGE, NULL);
  value->handle.image = image;
  return value;
}

/// An image over pixels a program already holds, which is `ImageData`.
TsSkiaValue *ts_canvas_image_pixels(TsArray *bytes, double width, double height) {
  pthread_once(&skia_once, load_skia);
  if (skia_load_error) tsi_throw_dom("NotSupportedError", skia_load_error);
  if (!bytes || bytes->elem_size != 1) {
    tsi_throw_named("TypeError", "Pixels want a Uint8ClampedArray");
  }
  tsi_view_validate(bytes);
  TsSkiaImage *image = skia.image_pixels((const uint8_t *)bytes->data, (size_t)bytes->len,
      (int32_t)width, (int32_t)height);
  if (!image) tsi_throw_named("TypeError", "These pixels do not fill that rectangle");
  TsSkiaValue *value = new_skia(TSI_SKIA_IMAGE, NULL);
  value->handle.image = image;
  return value;
}

double ts_canvas_image_width(TsSkiaValue *image) {
  require_skia(image, TSI_SKIA_IMAGE);
  return skia.image_width(image->handle.image);
}

double ts_canvas_image_height(TsSkiaValue *image) {
  require_skia(image, TSI_SKIA_IMAGE);
  return skia.image_height(image->handle.image);
}

void ts_canvas_draw_image(TsSkiaValue *s, TsSkiaValue *image,
    double sx, double sy, double sw, double sh,
    double dx, double dy, double dw, double dh) {
  require_skia(image, TSI_SKIA_IMAGE);
  skia.draw_image(SURFACE(s), image->handle.image, sx, sy, sw, sh, dx, dy, dw, dh);
}

void ts_canvas_put_pixels(TsSkiaValue *s, TsSkiaValue *image, double dx, double dy,
    double sx, double sy, double sw, double sh) {
  require_skia(image, TSI_SKIA_IMAGE);
  skia.put_pixels(SURFACE(s), image->handle.image, dx, dy, sx, sy, sw, sh);
}

/// `getImageData`, which waits: the read is queued on the device and the
/// loop is pumped until it lands. A frame that calls this stalls, the same
/// way a page's does.
double ts_canvas_read_pixels(TsSkiaValue *s, double x, double y, double width, double height,
    TsArray *out) {
  if (!out || out->elem_size != 1) {
    tsi_throw_named("TypeError", "Reading pixels wants a Uint8ClampedArray");
  }
  tsi_view_validate(out);
  const int32_t w = (int32_t)width, h = (int32_t)height;
  if (w <= 0 || h <= 0 || out->len < (int64_t)w * h * 4) {
    tsi_throw_named("TypeError", "That array does not hold this rectangle's pixels");
  }
  return skia.read_pixels(SURFACE(s), (int32_t)x, (int32_t)y, w, h, (uint8_t *)out->data);
}
