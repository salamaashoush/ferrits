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

#include "async.h"
#include "except.h"
#include "rt.h"
#include "text.h"
#include "arraybuffer.h"
#include "collections.h"
#include "webgpu.h"

#include <dlfcn.h>
#include <stdbool.h>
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
  X(settle, void, (TsSkiaSurface *surface)) \
  X(surface_retarget, int32_t, (TsSkiaContext *c, TsSkiaSurface *s, void *texture, int32_t w, int32_t h)) \
  X(surface_resize, int32_t, (TsSkiaSurface *s, int32_t w, int32_t h)) \
  X(set_fill, void, (TsSkiaSurface *s, uint32_t colour)) \
  X(set_stroke, void, (TsSkiaSurface *s, uint32_t colour, double width)) \
  X(set_font, void, (TsSkiaSurface *s, const char *family, size_t length, double size, int32_t stretch, int32_t weight, int32_t slant)) \
  X(set_text_style, void, (TsSkiaSurface *s, double letter, double word, int32_t dir, int32_t kern, int32_t caps, int32_t render)) \
  X(set_lang, void, (TsSkiaSurface *s, const char *tag, size_t length)) \
  X(clear, void, (TsSkiaSurface *s, uint32_t colour)) \
  X(fill_rect, void, (TsSkiaSurface *s, double x, double y, double w, double h)) \
  X(stroke_rect, void, (TsSkiaSurface *s, double x, double y, double w, double h)) \
  X(fill_circle, void, (TsSkiaSurface *s, double x, double y, double radius)) \
  X(fill_round_rect, void, (TsSkiaSurface *s, double x, double y, double w, double h, double r)) \
  X(fill_text, void, (TsSkiaSurface *s, const char *t, size_t n, double x, double y, double maxWidth)) \
  X(measure_text, double, (TsSkiaSurface *s, const char *t, size_t n)) \
  X(save, void, (TsSkiaSurface *s)) \
  X(restore, void, (TsSkiaSurface *s)) \
  X(translate, void, (TsSkiaSurface *s, double x, double y)) \
  X(rotate, void, (TsSkiaSurface *s, double radians)) \
  X(scale, void, (TsSkiaSurface *s, double x, double y)) \
  X(flush, int32_t, (TsSkiaContext *context)) \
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
  X(path_round_rect, void, (TsSkiaSurface *s, TsSkiaPath *p, double x, double y, double w, double h, const double *radii)) \
  X(close_path, void, (TsSkiaSurface *s, TsSkiaPath *p)) \
  X(add_path, void, (TsSkiaSurface *s, TsSkiaPath *p, TsSkiaPath *other, const double *matrix)) \
  X(path_from_svg, TsSkiaPath *, (const char *text, size_t length)) \
  X(path_copy, TsSkiaPath *, (TsSkiaPath *other)) \
  X(fill_path, void, (TsSkiaSurface *s, TsSkiaPath *p, int32_t evenOdd)) \
  X(stroke_path, void, (TsSkiaSurface *s, TsSkiaPath *p)) \
  X(clip_path, void, (TsSkiaSurface *s, TsSkiaPath *p, int32_t evenOdd)) \
  X(point_in_path, int32_t, (TsSkiaSurface *s, TsSkiaPath *p, double x, double y, int32_t evenOdd)) \
  X(point_in_stroke, int32_t, (TsSkiaSurface *s, TsSkiaPath *p, double x, double y)) \
  X(set_line_style, void, (TsSkiaSurface *s, int32_t cap, int32_t join, double miter)) \
  X(set_alpha, void, (TsSkiaSurface *s, double alpha)) \
  X(set_text_align, void, (TsSkiaSurface *s, double align, double baseline)) \
  X(stroke_text, void, (TsSkiaSurface *s, const char *t, size_t n, double x, double y, double maxWidth)) \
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
  X(paint_transform, void, (TsSkiaPaint *paint, const double *matrix)) \
  X(paint_stop, void, (TsSkiaPaint *paint, double offset, uint32_t colour)) \
  X(set_fill_paint, void, (TsSkiaSurface *s, TsSkiaPaint *paint)) \
  X(set_stroke_paint, void, (TsSkiaSurface *s, TsSkiaPaint *paint)) \
  X(image_decode, TsSkiaImage *, (const uint8_t *bytes, size_t n)) \
  X(image_pixels, TsSkiaImage *, (const uint8_t *bytes, size_t n, int32_t w, int32_t h)) \
  X(image_pixels_ex, TsSkiaImage *, (const uint8_t *bytes, size_t n, int32_t w, int32_t h, int32_t flags)) \
  X(image_free, void, (TsSkiaImage *image)) \
  X(image_width, int32_t, (TsSkiaImage *image)) \
  X(image_height, int32_t, (TsSkiaImage *image)) \
  X(draw_image, void, (TsSkiaSurface *s, TsSkiaImage *i, double sx, double sy, double sw, double sh, double dx, double dy, double dw, double dh)) \
  X(put_pixels, void, (TsSkiaSurface *s, TsSkiaImage *i, double dx, double dy, double sx, double sy, double sw, double sh)) \
  X(read_pixels, int32_t, (TsSkiaSurface *s, int32_t x, int32_t y, int32_t w, int32_t h, uint8_t *out)) \
  X(read_pixels_f16, int32_t, (TsSkiaSurface *s, int32_t x, int32_t y, int32_t w, int32_t h, void *out)) \
  X(read_pixels_cs, int32_t, (TsSkiaSurface *s, int32_t x, int32_t y, int32_t w, int32_t h, int32_t flags, void *out)) \
  X(surface_offscreen, TsSkiaSurface *, (TsSkiaContext *c, int32_t w, int32_t h, int32_t raster, int32_t flags)) \
  X(surface_snapshot, TsSkiaImage *, (TsSkiaSurface *s)) \
  X(surface_transfer, TsSkiaImage *, (TsSkiaSurface *s)) \
  X(surface_show, void, (TsSkiaSurface *s, TsSkiaImage *image)) \
  X(draw_surface, void, (TsSkiaSurface *s, TsSkiaSurface *from, double sx, double sy, double sw, double sh, double dx, double dy, double dw, double dh)) \
  X(surface_encode, void *, (TsSkiaSurface *s, int32_t type, double quality)) \
  X(image_encode, void *, (TsSkiaImage *image, int32_t type, double quality)) \
  X(data_size, size_t, (void *data)) \
  X(data_bytes, const uint8_t *, (void *data)) \
  X(data_free, void, (void *data)) \
  X(image_derive, TsSkiaImage *, (TsSkiaContext *c, TsSkiaImage *image, double sx, double sy, double sw, double sh, int32_t w, int32_t h, int32_t flip, int32_t quality, int32_t premultiply)) \
  X(image_from_texture, TsSkiaImage *, (TsSkiaContext *c, void *texture, int32_t opaque)) \
  X(copy_to_texture, int32_t, (TsSkiaContext *c, TsSkiaImage *image, void *texture, double sx, double sy, int32_t w, int32_t h, double dx, double dy, int32_t flip, int32_t premultiply, int32_t p3)) \
  X(image_read, int32_t, (TsSkiaImage *image, double sx, double sy, int32_t w, int32_t h, int32_t type, int32_t premultiply, int32_t flip, int32_t p3, void *out, size_t row_bytes))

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
  const char *dawn = tsi_gpu_load();
  if (dawn) {
    skia_load_error = dawn;
    return;
  }
  const char *path = getenv("FERRITS_SKIA_LIBRARY");
  void *library = dlopen(path && *path ? path : "libferrits_skia.so", RTLD_NOW | RTLD_LOCAL);
  if (!library) {
    // What the loader said, rather than a guess at it: the shim names the
    // ICU symbols this program publishes, so an unresolved one is the
    // interesting half of the message and used to be thrown away.
    const char *why = dlerror();
    snprintf(skia_dlerror, sizeof skia_dlerror,
        "Cannot load Skia: %s; set FERRITS_SKIA_LIBRARY to the built libferrits_skia.so",
        why ? why : "no such file");
    skia_load_error = skia_dlerror;
    return;
  }
#define SKIA_LOAD(name, ret, args) do { \
    void *address = dlsym(library, "ts_skia_" #name); \
    if (!address) { \
      skia_load_error = "libferrits_skia.so does not export ts_skia_" #name; \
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
  // The device a context draws on, which the context holds for as long as
  // it lives; and for an image over a WebGPU texture, that texture.
  TsGpuValue *device;
  TsGpuValue *texture;
  // Whether anything was recorded since the recorder was last handed to the
  // device, and the end-of-turn source that hands it over.
  bool dirty;
  TsiLoopSource *flush;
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
  value->device = NULL;
  value->texture = NULL;
  value->dirty = false;
  value->flush = NULL;
  if (parent) ts_skia_dup(parent);
  return value;
}

void ts_skia_dup(TsSkiaValue *value) {
  if (!value || (void *)value == tsi_null) return;
#ifdef TS_RC_CHECK
  if (value->rc <= 0 || value->kind != TS_OBJ_SKIA) rc_fail("invalid canvas dup", value);
#endif
  value->rc++;
}

// Split so the count that does not reach zero inlines into the caller, as
// `ts_gpu_drop` is.
__attribute__((noinline)) static void skia_free(TsSkiaValue *value);

void ts_skia_drop(TsSkiaValue *value) {
  if (!value || (void *)value == tsi_null) return;
#ifdef TS_RC_CHECK
  if (value->rc <= 0 || value->kind != TS_OBJ_SKIA) rc_fail("invalid canvas drop", value);
#endif
  if (--value->rc > 0) return;
  skia_free(value);
}

__attribute__((noinline)) static void skia_free(TsSkiaValue *value) {
  switch (value->type) {
    case TSI_SKIA_CONTEXT:
      if (value->flush) tsi_loop_source_remove(value->flush);
      if (value->handle.context) skia.context_free(value->handle.context);
      if (value->device) ts_gpu_drop(value->device);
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
      if (value->texture) ts_gpu_drop(value->texture);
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

/// The surface a draw goes to, with its context marked as having work to
/// hand to the device.
///
/// A window's frame is handed over when it is presented. A canvas with no
/// window has no present, so what it records is handed over at the end of
/// the turn that recorded it, which is when a page's `OffscreenCanvas`
/// commits too: without it a program drawing offscreen and never reading
/// back grew the recorder without bound. The first draw after a flush pays
/// for scheduling it and every draw after that one pays a load and a branch.
static TsSkiaSurface *batching(TsSkiaValue *value) {
  TsSkiaValue *surface = require_skia(value, TSI_SKIA_SURFACE);
  TsSkiaValue *context = surface->parent;
  if (context && !context->dirty && context->flush) {
    context->dirty = true;
    tsi_loop_source_schedule(context->flush, 0);
  }
  return surface->handle.surface;
}

/// The same, with any sprites the surface is holding drawn first: every
/// operation but `drawImage` comes through here, which is what keeps a batch
/// of sprites in the order the program drew it among everything else.
static TsSkiaSurface *drawing(TsSkiaValue *value) {
  TsSkiaSurface *surface = batching(value);
  skia.settle(surface);
  return surface;
}

#define SURFACE(v) drawing(v)

/// The context's surface pointed at the next frame's texture. The handle
/// the program holds stays the one it has always held.
void ts_canvas_retarget(TsSkiaValue *context, TsSkiaValue *surface, TsGpuValue *texture,
    double width, double height) {
  require_skia(context, TSI_SKIA_CONTEXT);
  TsSkiaSurface *s = require_skia(surface, TSI_SKIA_SURFACE)->handle.surface;
  if (!skia.surface_retarget(context->handle.context, s, tsi_gpu_texture_handle(texture),
          (int32_t)width, (int32_t)height)) {
    tsi_throw_dom("OperationError", "Skia could not draw into this texture");
  }
}

void ts_canvas_resize(TsSkiaValue *surface, double width, double height) {
  TsSkiaSurface *s = require_skia(surface, TSI_SKIA_SURFACE)->handle.surface;
  if (!skia.surface_resize(s, (int32_t)width, (int32_t)height)) {
    tsi_throw_dom("OperationError", "Skia could not make a canvas of that size");
  }
}

void ts_canvas_set_fill(TsSkiaValue *s, double colour) {
  skia.set_fill(batching(s), (uint32_t)colour);
}

void ts_canvas_set_stroke(TsSkiaValue *s, double colour, double width) {
  skia.set_stroke(SURFACE(s), (uint32_t)colour, width);
}

void ts_canvas_set_font(TsSkiaValue *s, TsString *family, double size, double stretch,
    double weight, double slant) {
  const char *text = family ? tsi_bytes(family) : "";
  size_t length = family ? (size_t)family->len : 0;
  skia.set_font(SURFACE(s), text, length, size, (int32_t)stretch, (int32_t)weight,
      (int32_t)slant);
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
  skia.fill_rect(batching(s), x, y, w, h);
}

void ts_canvas_stroke_rect(TsSkiaValue *s, double x, double y, double w, double h) {
  skia.stroke_rect(SURFACE(s), x, y, w, h);
}

void ts_canvas_fill_circle(TsSkiaValue *s, double x, double y, double radius) {
  skia.fill_circle(batching(s), x, y, radius);
}

void ts_canvas_fill_round_rect(TsSkiaValue *s, double x, double y, double w, double h, double r) {
  skia.fill_round_rect(SURFACE(s), x, y, w, h, r);
}

void ts_canvas_fill_text(TsSkiaValue *s, TsString *text, double x, double y, double maxWidth) {
  if (!text) return;
  skia.fill_text(batching(s), tsi_bytes(text), (size_t)text->len, x, y, maxWidth);
}

double ts_canvas_measure_text(TsSkiaValue *s, TsString *text) {
  if (!text) return 0;
  return skia.measure_text(SURFACE(s), tsi_bytes(text), (size_t)text->len);
}

void ts_canvas_save(TsSkiaValue *s) { skia.save(batching(s)); }
void ts_canvas_restore(TsSkiaValue *s) { skia.restore(batching(s)); }
void ts_canvas_translate(TsSkiaValue *s, double x, double y) { skia.translate(batching(s), x, y); }
void ts_canvas_rotate(TsSkiaValue *s, double radians) { skia.rotate(batching(s), radians); }
void ts_canvas_scale(TsSkiaValue *s, double x, double y) { skia.scale(batching(s), x, y); }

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

/// The same for a member that draws or clips, which has to come after the
/// sprites the surface is holding the way every other draw does.
static TsSkiaSurface *drawing_or_null(TsSkiaValue *value) {
  if (!value || (void *)value == tsi_null) return NULL;
  return drawing(value);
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

void ts_canvas_begin_path(TsSkiaValue *s) { skia.begin_path(batching(s)); }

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

/// Six or eight numbers out of a `Float64Array`, copied because a view's
/// bytes carry no alignment of their own.
static void numbers_of(TsArray *from, double *out, int64_t count, const char *what) {
  if (!from || from->elem_size != (int64_t)sizeof(double) || from->len < count) {
    tsi_throw_named("TypeError", what);
  }
  tsi_view_validate(from);
  memcpy(out, from->data, (size_t)count * sizeof(double));
}

void ts_canvas_path_round_rect(TsSkiaValue *s, TsSkiaValue *p, double x, double y,
    double w, double h, TsArray *radii) {
  double corners[8];
  numbers_of(radii, corners, 8, "A rounded rectangle wants a Float64Array of eight radii");
  skia.path_round_rect(surface_or_null(s), path_of(p), x, y, w, h, corners);
}

void ts_canvas_close_path(TsSkiaValue *s, TsSkiaValue *p) {
  skia.close_path(surface_or_null(s), path_of(p));
}

void ts_canvas_add_path(TsSkiaValue *s, TsSkiaValue *p, TsSkiaValue *other, TsArray *matrix) {
  double m[6];
  const bool given = matrix && (void *)matrix != tsi_null;
  if (given) numbers_of(matrix, m, 6, "A transform wants a Float64Array of six");
  skia.add_path(surface_or_null(s), path_of(p), path_of(other), given ? m : NULL);
}

/// `new Path2D(d)` and `new Path2D(path)`: from SVG path data, or a copy.
TsSkiaValue *ts_canvas_path_from(TsString *svg, TsSkiaValue *other) {
  pthread_once(&skia_once, load_skia);
  if (skia_load_error) tsi_throw_dom("NotSupportedError", skia_load_error);
  TsSkiaPath *path = svg && (void *)svg != tsi_null
      ? skia.path_from_svg(tsi_bytes(svg), (size_t)svg->len)
      : skia.path_copy(path_of(other));
  if (!path) tsi_throw_dom("OperationError", "Skia could not make a path");
  TsSkiaValue *value = new_skia(TSI_SKIA_PATH, NULL);
  value->handle.path = path;
  return value;
}

static TsSkiaSurface *batching_or_null(TsSkiaValue *value) {
  if (!value || (void *)value == tsi_null) return NULL;
  return batching(value);
}

void ts_canvas_fill_path(TsSkiaValue *s, TsSkiaValue *p, int32_t evenOdd) {
  skia.fill_path(batching_or_null(s), path_of(p), evenOdd);
}

void ts_canvas_stroke_path(TsSkiaValue *s, TsSkiaValue *p) {
  skia.stroke_path(drawing_or_null(s), path_of(p));
}

void ts_canvas_clip_path(TsSkiaValue *s, TsSkiaValue *p, int32_t evenOdd) {
  skia.clip_path(drawing_or_null(s), path_of(p), evenOdd);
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

void ts_canvas_set_alpha(TsSkiaValue *s, double alpha) { skia.set_alpha(batching(s), alpha); }

void ts_canvas_set_text_align(TsSkiaValue *s, double align, double baseline) {
  skia.set_text_align(SURFACE(s), align, baseline);
}

void ts_canvas_stroke_text(TsSkiaValue *s, TsString *text, double x, double y,
    double maxWidth) {
  if (!text) return;
  skia.stroke_text(SURFACE(s), tsi_bytes(text), (size_t)text->len, x, y, maxWidth);
}

/// The seven numbers `TextMetrics` carries, written into an array the caller
/// owns: one crossing rather than nine.
void ts_canvas_text_metrics(TsSkiaValue *s, TsString *text, TsArray *out) {
  if (!text || !out || out->elem_size != (int64_t)sizeof(double) || out->len < 12) {
    tsi_throw_named("TypeError", "Text metrics want a Float64Array of twelve");
  }
  tsi_view_validate(out);
  // Through `memcpy` rather than a cast: a view's bytes carry no alignment
  // of their own, and the twelve numbers are copied into the caller's array
  // the same way every other view is written.
  double metrics[12] = {0};
  skia.text_metrics(SURFACE(s), tsi_bytes(text), (size_t)text->len, metrics);
  memcpy(out->data, metrics, sizeof metrics);
}

/// Everything drawn since the last one, handed to the device. The frame is
/// presented by whatever owns the window, which is the WebGPU surface.
void ts_canvas_flush(TsSkiaValue *context) {
  require_skia(context, TSI_SKIA_CONTEXT);
  context->dirty = false;
  skia.flush(context->handle.context);
}

// ---- the transform, the effects, and the state behind them -------------

void ts_canvas_transform(TsSkiaValue *s, double a, double b, double c, double d,
    double e, double f) {
  skia.transform(batching(s), a, b, c, d, e, f);
}

void ts_canvas_set_transform(TsSkiaValue *s, double a, double b, double c, double d,
    double e, double f) {
  skia.set_transform(batching(s), a, b, c, d, e, f);
}

void ts_canvas_reset_transform(TsSkiaValue *s) { skia.reset_transform(batching(s)); }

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

void ts_canvas_pattern_transform(TsSkiaValue *paint, TsArray *matrix) {
  require_skia(paint, TSI_SKIA_PAINT);
  double m[6];
  numbers_of(matrix, m, 6, "A transform wants a Float64Array of six");
  skia.paint_transform(paint->handle.paint, m);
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

TsSkiaValue *ts_canvas_image_pixels_cs(TsArray *bytes, double width, double height, double displayP3) {
  pthread_once(&skia_once, load_skia);
  if (skia_load_error) tsi_throw_dom("NotSupportedError", skia_load_error);
  if (!bytes || bytes->elem_size != 1) {
    tsi_throw_named("TypeError", "Pixels want a Uint8ClampedArray");
  }
  tsi_view_validate(bytes);
  const int32_t flags = displayP3 != 0 ? 2 : 0;
  TsSkiaImage *image = skia.image_pixels_ex((const uint8_t *)bytes->data, (size_t)bytes->len,
      (int32_t)width, (int32_t)height, flags);
  if (!image) tsi_throw_named("TypeError", "These pixels do not fill that rectangle");
  TsSkiaValue *value = new_skia(TSI_SKIA_IMAGE, NULL);
  value->handle.image = image;
  return value;
}

TsSkiaValue *ts_canvas_image_pixels_f16(TsArray *pixels, double width, double height, double displayP3) {
  pthread_once(&skia_once, load_skia);
  if (skia_load_error) tsi_throw_dom("NotSupportedError", skia_load_error);
  if (!pixels || pixels->elem_size != 2) {
    tsi_throw_named("TypeError", "Half-float pixels want a Float16Array");
  }
  tsi_view_validate(pixels);
  const int32_t flags = 1 | (displayP3 != 0 ? 2 : 0);
  TsSkiaImage *image = skia.image_pixels_ex((const uint8_t *)pixels->data,
      (size_t)pixels->len * 2, (int32_t)width, (int32_t)height, flags);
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
  skia.draw_image(batching(s), image->handle.image, sx, sy, sw, sh, dx, dy, dw, dh);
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
    TsArray *out, double displayP3) {
  if (!out || out->elem_size != 1) {
    tsi_throw_named("TypeError", "Reading pixels wants a Uint8ClampedArray");
  }
  tsi_view_validate(out);
  const int32_t w = (int32_t)width, h = (int32_t)height;
  if (w <= 0 || h <= 0 || out->len < (int64_t)w * h * 4) {
    tsi_throw_named("TypeError", "That array does not hold this rectangle's pixels");
  }
  const int32_t flags = displayP3 != 0 ? 2 : 0;
  return skia.read_pixels_cs(SURFACE(s), (int32_t)x, (int32_t)y, w, h, flags, (void *)out->data);
}

// ---- the shared context, and canvases off the screen ---------------------

/// The one Skia context this thread draws with, on a device this runtime
/// made. `new OffscreenCanvas(w, h).getContext("2d")` answers on the spot,
/// so the device is made the first time one is asked for, and every canvas
/// after it, a window's included, is on the same one: an image one canvas
/// made can only be drawn by another on the device that made it.
///
/// One a thread, because a Graphite recorder is not shared between threads
/// and a worker drawing into its own `OffscreenCanvas` is the ordinary case.
static _Thread_local TsSkiaValue *shared_context;

static double flush_at_turn_end(void *data) {
  TsSkiaValue *context = data;
  if (context->dirty) {
    context->dirty = false;
    skia.flush(context->handle.context);
  }
  return -1;
}

/// The context drawing on a device, made the first time the device is
/// drawn on and kept for the life of the thread.
///
/// One a device because a Graphite image belongs to the recorder that made
/// it: a WebGPU texture drawn by a 2D context, or a 2D image copied into a
/// texture, costs nothing where the two are on the same device's context and
/// a read back where they are not. The table holds the device, so a device a
/// program has let go of stays alive while a canvas could still name it.
typedef struct {
  void *native;
  TsSkiaValue *context;
} DeviceContext;

static _Thread_local DeviceContext *device_contexts;
static _Thread_local size_t device_context_count;

static TsSkiaValue *device_context(TsGpuValue *device) {
  void *instance = NULL, *handle = NULL, *queue = NULL;
  tsi_gpu_device_parts(device, &instance, &handle, &queue);
  for (size_t i = 0; i < device_context_count; i++) {
    if (device_contexts[i].native == handle) return device_contexts[i].context;
  }
  pthread_once(&skia_once, load_skia);
  if (skia_load_error) tsi_throw_dom("NotSupportedError", skia_load_error);
  TsSkiaContext *context = skia.context_new(instance, handle, queue);
  if (!context) tsi_throw_dom("OperationError", "Skia could not use this WebGPU device");
  TsSkiaValue *value = new_skia(TSI_SKIA_CONTEXT, NULL);
  value->handle.context = context;
  ts_gpu_dup(device);
  value->device = device;
  // Unreferenced, as a window's pending present is: work waiting to be
  // handed over is not a reason to keep the loop alive.
  value->flush = tsi_loop_source_new(flush_at_turn_end, NULL, value);
  if (value->flush) tsi_loop_source_ref(value->flush, 0);
  const size_t bytes = (device_context_count + 1) * sizeof *device_contexts;
  DeviceContext *grown = realloc(device_contexts, bytes);
  if (!grown) tsi_throw_dom("OperationError", "Out of memory for a canvas context");
  device_contexts = grown;
  device_contexts[device_context_count++] = (DeviceContext){handle, value};
  return value;
}

TsSkiaValue *ts_canvas_shared_context(void) {
  if (shared_context) {
    ts_skia_dup(shared_context);
    return shared_context;
  }
  pthread_once(&skia_once, load_skia);
  if (skia_load_error) tsi_throw_dom("NotSupportedError", skia_load_error);
  TsGpuValue *device = tsi_gpu_device_blocking("canvas");
  TsSkiaValue *value = device_context(device);
  ts_gpu_drop(device);
  // The thread's reference, which is never given back: the context lives as
  // long as the thread that draws with it.
  shared_context = value;
  ts_skia_dup(value);
  return value;
}

/// The device under a context this runtime made, which a window's surface
/// is configured with so that it and every offscreen canvas share it.
TsGpuValue *ts_canvas_context_device(TsSkiaValue *context) {
  require_skia(context, TSI_SKIA_CONTEXT);
  if (!context->device) tsi_throw_dom("InvalidStateError", "This canvas context has no device of its own");
  ts_gpu_dup(context->device);
  return context->device;
}

TsGpuValue *ts_canvas_context_adapter(TsSkiaValue *context) {
  require_skia(context, TSI_SKIA_CONTEXT);
  if (!context->device) tsi_throw_dom("InvalidStateError", "This canvas context has no device of its own");
  return tsi_gpu_parent(context->device);
}

TsSkiaValue *ts_canvas_offscreen(TsSkiaValue *context, double width, double height,
    int32_t raster, double flags) {
  require_skia(context, TSI_SKIA_CONTEXT);
  TsSkiaSurface *surface = skia.surface_offscreen(context->handle.context, (int32_t)width,
      (int32_t)height, raster, (int32_t)flags);
  if (!surface) tsi_throw_dom("OperationError", "Skia could not make a canvas of that size");
  TsSkiaValue *value = new_skia(TSI_SKIA_SURFACE, context);
  value->handle.surface = surface;
  return value;
}

static TsSkiaValue *image_value(TsSkiaImage *image, const char *why) {
  if (!image) tsi_throw_dom("InvalidStateError", why);
  TsSkiaValue *value = new_skia(TSI_SKIA_IMAGE, NULL);
  value->handle.image = image;
  return value;
}

TsSkiaValue *ts_canvas_snapshot(TsSkiaValue *s) {
  return image_value(skia.surface_snapshot(SURFACE(s)), "This canvas has no pixels to take");
}

TsSkiaValue *ts_canvas_transfer(TsSkiaValue *s) {
  return image_value(skia.surface_transfer(SURFACE(s)), "This canvas has no pixels to transfer");
}

void ts_canvas_show(TsSkiaValue *s, TsSkiaValue *image) {
  TsSkiaImage *shown = NULL;
  if (image && (void *)image != tsi_null) shown = require_skia(image, TSI_SKIA_IMAGE)->handle.image;
  skia.surface_show(SURFACE(s), shown);
}

void ts_canvas_draw_canvas(TsSkiaValue *s, TsSkiaValue *from, double sx, double sy,
    double sw, double sh, double dx, double dy, double dw, double dh) {
  skia.draw_surface(SURFACE(s), SURFACE(from), sx, sy, sw, sh, dx, dy, dw, dh);
}

static TsArray *encoded(void *data) {
  if (!data) tsi_throw_dom("EncodingError", "The canvas could not be encoded");
  const size_t size = skia.data_size(data);
  TsArray *out = ts_array_new(1, (int64_t)size, NULL);
  memcpy(out->data, skia.data_bytes(data), size);
  skia.data_free(data);
  return out;
}

/// The canvas as a PNG, JPEG or WebP file's bytes.
TsArray *ts_canvas_encode(TsSkiaValue *s, double type, double quality) {
  return encoded(skia.surface_encode(SURFACE(s), (int32_t)type, quality));
}

/// An image as a file's bytes, which is a WebGPU canvas's `convertToBlob`.
TsArray *ts_canvas_encode_image(TsSkiaValue *image, double type, double quality) {
  require_skia(image, TSI_SKIA_IMAGE);
  return encoded(skia.image_encode(image->handle.image, (int32_t)type, quality));
}

double ts_canvas_read_pixels_f16(TsSkiaValue *s, double x, double y, double width,
    double height, TsArray *out, double displayP3) {
  if (!out || out->elem_size != 2) {
    tsi_throw_named("TypeError", "Reading half floats wants a Float16Array");
  }
  tsi_view_validate(out);
  const int32_t w = (int32_t)width, h = (int32_t)height;
  if (w <= 0 || h <= 0 || out->len < (int64_t)w * h * 4) {
    tsi_throw_named("TypeError", "That array does not hold this rectangle's pixels");
  }
  const int32_t flags = 1 | (displayP3 != 0 ? 2 : 0);
  return skia.read_pixels_cs(SURFACE(s), (int32_t)x, (int32_t)y, w, h, flags, (void *)out->data);
}

/// `createImageBitmap`'s options applied: the source rectangle, the size it
/// is drawn at, the flip and the resampling.
TsSkiaValue *ts_canvas_image_derive(TsSkiaValue *context, TsSkiaValue *image, TsArray *crop,
    double width, double height, double flip, double quality, double premultiply) {
  require_skia(context, TSI_SKIA_CONTEXT);
  require_skia(image, TSI_SKIA_IMAGE);
  double rect[4];
  numbers_of(crop, rect, 4, "A crop wants a Float64Array of four");
  return image_value(skia.image_derive(context->handle.context, image->handle.image, rect[0],
      rect[1], rect[2], rect[3], (int32_t)width, (int32_t)height, (int32_t)flip,
      (int32_t)quality, (int32_t)premultiply), "That image could not be cropped or resized");
}

// ---- WebGPU and the 2D context ---------------------------------------------

/// A WebGPU texture as an image the 2D context draws, on the context of the
/// texture's own device. The image holds the texture.
TsSkiaValue *ts_canvas_texture_image(TsGpuValue *texture, double flags) {
  TsGpuValue *device = tsi_gpu_texture_device(texture);
  TsSkiaValue *context = device_context(device);
  ts_gpu_drop(device);
  TsSkiaImage *image = skia.image_from_texture(context->handle.context,
      tsi_gpu_texture_handle(texture), (int32_t)flags);
  if (!image) {
    tsi_throw_dom("InvalidStateError", "That texture cannot be read as an image");
  }
  TsSkiaValue *value = new_skia(TSI_SKIA_IMAGE, context);
  value->handle.image = image;
  ts_gpu_dup(texture);
  value->texture = texture;
  return value;
}

/// `copyExternalImageToTexture` on the destination's own device, where the
/// format lets Skia render into it: 1 where it did, 0 where the caller has to
/// take the copy through memory instead.
double ts_canvas_copy_to_texture(TsSkiaValue *image, TsGpuValue *texture, double sx, double sy,
    double width, double height, double dx, double dy, double flip, double premultiply,
    double displayP3) {
  require_skia(image, TSI_SKIA_IMAGE);
  TsGpuValue *device = tsi_gpu_texture_device(texture);
  TsSkiaValue *context = device_context(device);
  ts_gpu_drop(device);
  return skia.copy_to_texture(context->handle.context, image->handle.image,
      tsi_gpu_texture_handle(texture), sx, sy, (int32_t)width, (int32_t)height, dx, dy,
      flip != 0, premultiply != 0, displayP3 != 0);
}

/// Part of an image as bytes in one of the texel layouts a copy writes, for
/// the copy through memory.
TsArray *ts_canvas_image_read(TsSkiaValue *image, double sx, double sy, double width,
    double height, double type, double premultiply, double flip, double displayP3) {
  require_skia(image, TSI_SKIA_IMAGE);
  static const int32_t BYTES[] = {4, 4, 8, 16, 1, 2, 4};
  const int32_t kind = (int32_t)type;
  if (kind < 0 || kind > 6 || !(width > 0) || !(height > 0)) {
    tsi_throw_named("RangeError", "No such texel layout or an empty rectangle");
  }
  const size_t row = (size_t)width * (size_t)BYTES[kind];
  TsArray *out = ts_array_new(1, (int64_t)(row * (size_t)height), NULL);
  if (!skia.image_read(image->handle.image, sx, sy, (int32_t)width, (int32_t)height, kind,
          premultiply != 0, flip != 0, displayP3 != 0, out->data, row)) {
    ts_array_drop(out);
    tsi_throw_dom("OperationError", "Those pixels could not be read");
  }
  return out;
}
