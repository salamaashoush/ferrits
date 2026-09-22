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
#include <stdlib.h>
#include <string.h>

typedef struct TsSkiaContext TsSkiaContext;
typedef struct TsSkiaSurface TsSkiaSurface;
typedef struct TsSkiaPath TsSkiaPath;

#define SKIA_PROCS(X) \
  X(context_new, TsSkiaContext *, (void *instance, void *device, void *queue)) \
  X(context_families, int32_t, (TsSkiaContext *context)) \
  X(context_free, void, (TsSkiaContext *context)) \
  X(surface_for_texture, TsSkiaSurface *, (TsSkiaContext *c, void *texture, int32_t w, int32_t h)) \
  X(surface_free, void, (TsSkiaSurface *surface)) \
  X(set_fill, void, (TsSkiaSurface *s, uint32_t colour)) \
  X(set_stroke, void, (TsSkiaSurface *s, uint32_t colour, double width)) \
  X(set_font, void, (TsSkiaSurface *s, const char *family, size_t length, double size)) \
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
  X(text_metrics, void, (TsSkiaSurface *s, const char *t, size_t n, double *out))

#define SKIA_MEMBER(name, ret, args) ret (*name) args;
static struct {
  SKIA_PROCS(SKIA_MEMBER)
} skia;
#undef SKIA_MEMBER

static pthread_once_t skia_once = PTHREAD_ONCE_INIT;
static const char *skia_load_error;

static void load_skia(void) {
  const char *path = getenv("TSLLVM_SKIA_LIBRARY");
  void *library = dlopen(path && *path ? path : "libtsllvm_skia.so", RTLD_NOW | RTLD_LOCAL);
  if (!library) {
    skia_load_error =
        "Cannot load Skia; set TSLLVM_SKIA_LIBRARY to the built libtsllvm_skia.so";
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

void ts_canvas_set_font(TsSkiaValue *s, TsString *family, double size) {
  const char *text = family ? tsi_bytes(family) : "";
  size_t length = family ? (size_t)family->len : 0;
  skia.set_font(SURFACE(s), text, length, size);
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
