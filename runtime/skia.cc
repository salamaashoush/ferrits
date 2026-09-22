// Skia Graphite, on the device the WebGPU surface already made.
//
// This is the only C++ in the runtime that is not a vendored unit, and it
// exists because Skia has no stable C ABI of its own: Dawn ships
// `webgpu.h` and is loaded through a table of its own procedures, and Skia
// ships headers that change with the milestone. So the boundary is ours,
// `ts_skia_*`, and it is shaped like a canvas rather than like Skia: the 2D
// context's state lives here beside `SkCanvas`, because a fill style that
// crossed the boundary on every call would cross it twenty thousand times a
// frame.
//
// `docs/design/canvas.md` carries the design and the two things Dawn has to
// be asked for, both of which are the caller's business rather than this
// file's: the instance needs `TimedWaitAny`, and reading pixels back is
// asynchronous because Dawn cannot map a buffer synchronously.

#include <cstdint>
#include <cstring>
#include <cmath>
#include <memory>
#include <unordered_map>
#include <vector>

#include <webgpu/webgpu_cpp.h>

#include "include/core/SkCanvas.h"
#include "include/core/SkColorSpace.h"
#include "include/core/SkFont.h"
#include "include/core/SkFontMetrics.h"
#include "include/core/SkFontMgr.h"
#include "include/core/SkPaint.h"
#include "include/core/SkPathBuilder.h"
#include "include/core/SkPathUtils.h"
#include "include/core/SkRRect.h"
#include "include/core/SkTextBlob.h"
#include "include/core/SkSurface.h"
#include "include/core/SkTypeface.h"
#include "include/gpu/graphite/BackendTexture.h"
#include "include/gpu/graphite/Context.h"
#include "include/gpu/graphite/ContextOptions.h"
#include "include/gpu/graphite/Recorder.h"
#include "include/gpu/graphite/Recording.h"
#include "include/gpu/graphite/Surface.h"
#include "include/gpu/graphite/dawn/DawnBackendContext.h"
#include "include/gpu/graphite/dawn/DawnGraphiteTypes.h"
#include "include/ports/SkFontMgr_fontconfig.h"
#include "include/ports/SkFontScanner_FreeType.h"

extern "C" {

struct TsSkiaSurface;

struct TsSkiaContext {
  std::unique_ptr<skgpu::graphite::Context> context;
  std::unique_ptr<skgpu::graphite::Recorder> recorder;
  sk_sp<SkFontMgr> fonts;
  wgpu::Instance instance;
  // A swapchain hands out the same two or three textures for the life of a
  // configuration, so wrapping one is done once and looked up after: the
  // wrap allocates and the lookup does not.
  std::unordered_map<WGPUTexture, sk_sp<SkSurface>> wrapped;
};

// One canvas's drawing state, which is the 2D context's own. Skia keeps the
// matrix and the clip on the canvas; everything a paint carries is here,
// because the standard's context holds it between calls and a page sets it
// far more often than it draws.
struct TsSkiaSurface {
  TsSkiaContext *owner = nullptr;
  sk_sp<SkSurface> surface;
  SkCanvas *canvas = nullptr;
  SkPaint fill;
  SkPaint stroke;
  SkFont font;
  // The context's current path, which `beginPath` empties and every
  // `moveTo` and `lineTo` adds to. A `Path2D` is one of these on its own.
  SkPathBuilder path;
  SkPathFillType fillType = SkPathFillType::kWinding;
  // Where `fillText` puts the string relative to the point it is given,
  // which the standard spells as two enumerations rather than as offsets.
  int textAlign = 0;
  int textBaseline = 3;
  float alpha = 1;
  int width = 0;
  int height = 0;
};

/// A path a program built and kept, which is `Path2D`.
struct TsSkiaPath {
  SkPathBuilder builder;
  SkPathFillType fillType = SkPathFillType::kWinding;
};

/// The one device this process has, handed to Skia rather than made again.
TsSkiaContext *ts_skia_context_new(WGPUInstance instance, WGPUDevice device, WGPUQueue queue) {
  skgpu::graphite::DawnBackendContext backend;
  backend.fInstance = wgpu::Instance(instance);
  backend.fDevice = wgpu::Device(device);
  backend.fQueue = wgpu::Queue(queue);

  skgpu::graphite::ContextOptions options;
  std::unique_ptr<skgpu::graphite::Context> context =
      skgpu::graphite::ContextFactory::MakeDawn(backend, options);
  if (!context) {
    return nullptr;
  }
  std::unique_ptr<skgpu::graphite::Recorder> recorder = context->makeRecorder();
  if (!recorder) {
    return nullptr;
  }
  TsSkiaContext *out = new TsSkiaContext();
  out->context = std::move(context);
  out->recorder = std::move(recorder);
  out->instance = wgpu::Instance(instance);
  // The platform's fonts, which is fontconfig here and is what makes a
  // family name mean the same thing it means to every other program.
  out->fonts = SkFontMgr_New_FontConfig(nullptr, SkFontScanner_Make_FreeType());
  return out;
}

int32_t ts_skia_context_families(TsSkiaContext *context) {
  return context && context->fonts ? context->fonts->countFamilies() : -1;
}

void ts_skia_context_free(TsSkiaContext *context) {
  delete context;
}

/// Every wrapped texture let go, which is what a resize means: the swapchain
/// made new ones and the old handles name nothing.
void ts_skia_forget_textures(TsSkiaContext *context) {
  if (context) context->wrapped.clear();
}

/// A surface over the texture the swapchain handed out. Nothing is copied:
/// what Skia draws into is what the window presents.
TsSkiaSurface *ts_skia_surface_for_texture(TsSkiaContext *context, WGPUTexture texture,
    int32_t width, int32_t height) {
  if (!context || !texture) {
    return nullptr;
  }
  // Wrapped once a texture rather than once a frame. A swapchain rotates
  // through the same handles, so this is a lookup after the first frame and
  // an allocation only when the surface is reconfigured.
  sk_sp<SkSurface> surface;
  auto found = context->wrapped.find(texture);
  if (found != context->wrapped.end()) {
    surface = found->second;
  } else {
    // The texture carries its own size and format, so the wrap reads them
    // rather than being told them twice and disagreeing.
    skgpu::graphite::BackendTexture backend = skgpu::graphite::BackendTextures::MakeDawn(texture);
    surface = SkSurfaces::WrapBackendTexture(
        context->recorder.get(), backend, SkColorSpace::MakeSRGB(), nullptr);
    if (!surface) {
      return nullptr;
    }
    context->wrapped.emplace(texture, surface);
  }
  TsSkiaSurface *out = new TsSkiaSurface();
  out->owner = context;
  out->surface = std::move(surface);
  out->canvas = out->surface->getCanvas();
  out->width = width;
  out->height = height;
  out->fill.setAntiAlias(true);
  out->stroke.setAntiAlias(true);
  out->stroke.setStyle(SkPaint::kStroke_Style);
  if (context->fonts) {
    out->font = SkFont(context->fonts->matchFamilyStyle(nullptr, SkFontStyle()), 16);
    out->font.setEdging(SkFont::Edging::kAntiAlias);
  }
  return out;
}

void ts_skia_surface_free(TsSkiaSurface *surface) {
  delete surface;
}

void ts_skia_set_fill(TsSkiaSurface *surface, uint32_t colour) {
  if (surface) surface->fill.setColor(colour);
}

void ts_skia_set_stroke(TsSkiaSurface *surface, uint32_t colour, double width) {
  if (!surface) return;
  surface->stroke.setColor(colour);
  surface->stroke.setStrokeWidth(static_cast<SkScalar>(width));
}

void ts_skia_set_font(TsSkiaSurface *surface, const char *family, size_t length, double size) {
  if (!surface || !surface->owner || !surface->owner->fonts) return;
  SkString name(family, length);
  sk_sp<SkTypeface> face = surface->owner->fonts->matchFamilyStyle(
      length ? name.c_str() : nullptr, SkFontStyle());
  if (face) surface->font.setTypeface(face);
  surface->font.setSize(static_cast<SkScalar>(size));
}

void ts_skia_clear(TsSkiaSurface *surface, uint32_t colour) {
  if (surface && surface->canvas) surface->canvas->clear(colour);
}

void ts_skia_fill_rect(TsSkiaSurface *surface, double x, double y, double w, double h) {
  if (surface && surface->canvas) {
    surface->canvas->drawRect(SkRect::MakeXYWH(x, y, w, h), surface->fill);
  }
}

void ts_skia_stroke_rect(TsSkiaSurface *surface, double x, double y, double w, double h) {
  if (surface && surface->canvas) {
    surface->canvas->drawRect(SkRect::MakeXYWH(x, y, w, h), surface->stroke);
  }
}

void ts_skia_fill_circle(TsSkiaSurface *surface, double x, double y, double radius) {
  if (surface && surface->canvas) {
    surface->canvas->drawCircle(x, y, radius, surface->fill);
  }
}

void ts_skia_fill_round_rect(TsSkiaSurface *surface, double x, double y, double w, double h,
    double radius) {
  if (surface && surface->canvas) {
    surface->canvas->drawRoundRect(SkRect::MakeXYWH(x, y, w, h), radius, radius, surface->fill);
  }
}

/// Where the string sits relative to the point, which the standard keeps on
/// the context as `textAlign` and `textBaseline` and Skia does not keep at
/// all: the offsets are worked out here from the same metrics `measureText`
/// answers with.
static void place_text(TsSkiaSurface *s, const char *text, size_t length,
    double *x, double *y) {
  const SkScalar width = s->font.measureText(text, length, SkTextEncoding::kUTF8);
  switch (s->textAlign) {
    case 1: *x -= width; break;          // right, and `end` in a left-to-right run
    case 2: *x -= width / 2; break;      // centre
    default: break;                      // left, and `start`
  }
  SkFontMetrics metrics;
  s->font.getMetrics(&metrics);
  switch (s->textBaseline) {
    case 0: *y -= metrics.fAscent; break;                        // top
    case 1: *y -= (metrics.fAscent + metrics.fDescent) / 2; break;  // middle
    case 2: *y -= metrics.fDescent; break;                       // bottom
    default: break;                                              // alphabetic
  }
}

void ts_skia_fill_text(TsSkiaSurface *surface, const char *text, size_t length,
    double x, double y) {
  if (!surface || !surface->canvas) return;
  place_text(surface, text, length, &x, &y);
  surface->canvas->drawSimpleText(text, length, SkTextEncoding::kUTF8,
      static_cast<SkScalar>(x), static_cast<SkScalar>(y), surface->font, surface->fill);
}

void ts_skia_stroke_text(TsSkiaSurface *surface, const char *text, size_t length,
    double x, double y) {
  if (!surface || !surface->canvas) return;
  place_text(surface, text, length, &x, &y);
  surface->canvas->drawSimpleText(text, length, SkTextEncoding::kUTF8,
      static_cast<SkScalar>(x), static_cast<SkScalar>(y), surface->font, surface->stroke);
}

/// The metrics `TextMetrics` carries, written into the caller's array in the
/// order the standard lists them: one call rather than nine.
void ts_skia_text_metrics(TsSkiaSurface *surface, const char *text, size_t length,
    double *out) {
  if (!surface || !out) return;
  SkRect bounds;
  out[0] = surface->font.measureText(text, length, SkTextEncoding::kUTF8,
      &bounds, &surface->fill);
  SkFontMetrics metrics;
  surface->font.getMetrics(&metrics);
  out[1] = -bounds.fLeft;                 // actualBoundingBoxLeft
  out[2] = bounds.fRight;                 // actualBoundingBoxRight
  out[3] = -metrics.fAscent;              // fontBoundingBoxAscent
  out[4] = metrics.fDescent;              // fontBoundingBoxDescent
  out[5] = -bounds.fTop;                  // actualBoundingBoxAscent
  out[6] = bounds.fBottom;                // actualBoundingBoxDescent
}

double ts_skia_measure_text(TsSkiaSurface *surface, const char *text, size_t length) {
  if (!surface) return 0;
  return surface->font.measureText(text, length, SkTextEncoding::kUTF8);
}

void ts_skia_save(TsSkiaSurface *surface) {
  if (surface && surface->canvas) surface->canvas->save();
}

void ts_skia_restore(TsSkiaSurface *surface) {
  if (surface && surface->canvas) surface->canvas->restore();
}

void ts_skia_translate(TsSkiaSurface *surface, double x, double y) {
  if (surface && surface->canvas) surface->canvas->translate(x, y);
}

void ts_skia_rotate(TsSkiaSurface *surface, double radians) {
  if (surface && surface->canvas) surface->canvas->rotate(radians * 180.0 / 3.14159265358979323846);
}

void ts_skia_scale(TsSkiaSurface *surface, double x, double y) {
  if (surface && surface->canvas) surface->canvas->scale(x, y);
}

// ---- paths -----------------------------------------------------------
//
// The standard's path is a cursor a program adds to and then fills or
// strokes, which is `SkPathBuilder` exactly. A `Path2D` is one of these on
// its own and every member below takes whichever the caller named: passing
// null means the context's own.

static SkPathBuilder *builder_of(TsSkiaSurface *surface, TsSkiaPath *path) {
  if (path) return &path->builder;
  return surface ? &surface->path : nullptr;
}

/// The arc the standard describes, in the terms Skia takes it.
///
/// Canvas gives a centre, two radii, a rotation and two angles, and says
/// which way round to go; Skia takes an oval and a sweep in degrees. The
/// wrapping rule is the standard's: a sweep that passes all the way round is
/// clamped to one turn rather than wound twice.
static void arc_into(SkPathBuilder *builder, double x, double y, double rx, double ry,
    double rotation, double start, double end, bool counter) {
  if (!builder || !(rx >= 0) || !(ry >= 0)) return;
  const double turn = 2 * M_PI;
  double sweep = end - start;
  if (!counter && sweep >= turn) {
    sweep = turn;
  } else if (counter && -sweep >= turn) {
    sweep = -turn;
  } else if (!counter && sweep < 0) {
    sweep = std::fmod(sweep, turn) + turn;
  } else if (counter && sweep > 0) {
    sweep = std::fmod(sweep, turn) - turn;
  }
  SkRect oval = SkRect::MakeLTRB(-rx, -ry, rx, ry);
  const SkScalar degrees = static_cast<SkScalar>(start * 180.0 / M_PI);
  const SkScalar span = static_cast<SkScalar>(sweep * 180.0 / M_PI);
  // A whole turn in one call draws nothing: Skia's arc takes a sweep under
  // three hundred and sixty degrees. Two halves are the same circle and
  // still begin with the line from the current point that the standard
  // asks for, which `addOval` would not.
  const bool whole = span >= 360 || span <= -360;
  if (rotation == 0) {
    oval.offset(static_cast<SkScalar>(x), static_cast<SkScalar>(y));
    if (whole) {
      builder->arcTo(oval, degrees, span / 2, false);
      builder->arcTo(oval, degrees + span / 2, span / 2, false);
    } else {
      builder->arcTo(oval, degrees, span, false);
    }
    return;
  }
  // A rotated ellipse is the same arc under a matrix, which is one place
  // rather than a second arc routine.
  SkPathBuilder local;
  if (whole) {
    local.arcTo(oval, degrees, span / 2, true);
    local.arcTo(oval, degrees + span / 2, span / 2, false);
  } else {
    local.arcTo(oval, degrees, span, true);
  }
  SkMatrix matrix = SkMatrix::RotateRad(static_cast<SkScalar>(rotation));
  matrix.postTranslate(static_cast<SkScalar>(x), static_cast<SkScalar>(y));
  builder->addPath(local.detach().makeTransform(matrix));
}

TsSkiaPath *ts_skia_path_new(void) { return new TsSkiaPath(); }
void ts_skia_path_free(TsSkiaPath *path) { delete path; }

void ts_skia_begin_path(TsSkiaSurface *surface) {
  if (surface) surface->path.reset();
}

void ts_skia_move_to(TsSkiaSurface *s, TsSkiaPath *p, double x, double y) {
  SkPathBuilder *b = builder_of(s, p);
  if (b) b->moveTo(static_cast<SkScalar>(x), static_cast<SkScalar>(y));
}

void ts_skia_line_to(TsSkiaSurface *s, TsSkiaPath *p, double x, double y) {
  SkPathBuilder *b = builder_of(s, p);
  if (!b) return;
  // A `lineTo` with nothing before it is a `moveTo`, which is what the
  // standard says of an empty path.
  if (b->isEmpty()) b->moveTo(static_cast<SkScalar>(x), static_cast<SkScalar>(y));
  else b->lineTo(static_cast<SkScalar>(x), static_cast<SkScalar>(y));
}

void ts_skia_quad_to(TsSkiaSurface *s, TsSkiaPath *p, double cx, double cy, double x, double y) {
  SkPathBuilder *b = builder_of(s, p);
  if (!b) return;
  if (b->isEmpty()) b->moveTo(static_cast<SkScalar>(cx), static_cast<SkScalar>(cy));
  b->quadTo(static_cast<SkScalar>(cx), static_cast<SkScalar>(cy),
            static_cast<SkScalar>(x), static_cast<SkScalar>(y));
}

void ts_skia_cubic_to(TsSkiaSurface *s, TsSkiaPath *p, double c1x, double c1y,
    double c2x, double c2y, double x, double y) {
  SkPathBuilder *b = builder_of(s, p);
  if (!b) return;
  if (b->isEmpty()) b->moveTo(static_cast<SkScalar>(c1x), static_cast<SkScalar>(c1y));
  b->cubicTo(static_cast<SkScalar>(c1x), static_cast<SkScalar>(c1y),
             static_cast<SkScalar>(c2x), static_cast<SkScalar>(c2y),
             static_cast<SkScalar>(x), static_cast<SkScalar>(y));
}

void ts_skia_arc_to(TsSkiaSurface *s, TsSkiaPath *p, double x1, double y1,
    double x2, double y2, double radius) {
  SkPathBuilder *b = builder_of(s, p);
  if (!b) return;
  if (b->isEmpty()) b->moveTo(static_cast<SkScalar>(x1), static_cast<SkScalar>(y1));
  b->arcTo(SkPoint::Make(static_cast<SkScalar>(x1), static_cast<SkScalar>(y1)),
           SkPoint::Make(static_cast<SkScalar>(x2), static_cast<SkScalar>(y2)),
           static_cast<SkScalar>(radius));
}

void ts_skia_arc(TsSkiaSurface *s, TsSkiaPath *p, double x, double y, double radius,
    double start, double end, int32_t counter) {
  arc_into(builder_of(s, p), x, y, radius, radius, 0, start, end, counter != 0);
}

void ts_skia_ellipse(TsSkiaSurface *s, TsSkiaPath *p, double x, double y,
    double rx, double ry, double rotation, double start, double end, int32_t counter) {
  arc_into(builder_of(s, p), x, y, rx, ry, rotation, start, end, counter != 0);
}

void ts_skia_path_rect(TsSkiaSurface *s, TsSkiaPath *p, double x, double y, double w, double h) {
  SkPathBuilder *b = builder_of(s, p);
  if (b) b->addRect(SkRect::MakeXYWH(x, y, w, h));
}

void ts_skia_path_round_rect(TsSkiaSurface *s, TsSkiaPath *p, double x, double y,
    double w, double h, double radius) {
  SkPathBuilder *b = builder_of(s, p);
  if (b) {
    b->addRRect(SkRRect::MakeRectXY(SkRect::MakeXYWH(x, y, w, h),
        static_cast<SkScalar>(radius), static_cast<SkScalar>(radius)));
  }
}

void ts_skia_close_path(TsSkiaSurface *s, TsSkiaPath *p) {
  SkPathBuilder *b = builder_of(s, p);
  if (b && !b->isEmpty()) b->close();
}

void ts_skia_add_path(TsSkiaSurface *s, TsSkiaPath *p, TsSkiaPath *other) {
  SkPathBuilder *b = builder_of(s, p);
  if (b && other) b->addPath(other->builder.snapshot());
}

/// A fill rule is a property of the path rather than of the paint, which is
/// why it travels with the call rather than being set beforehand.
static SkPath drawable(TsSkiaSurface *s, TsSkiaPath *p, int32_t evenOdd) {
  SkPathBuilder *b = builder_of(s, p);
  if (!b) return SkPath();
  SkPath path = b->snapshot();
  path.setFillType(evenOdd ? SkPathFillType::kEvenOdd : SkPathFillType::kWinding);
  return path;
}

void ts_skia_fill_path(TsSkiaSurface *s, TsSkiaPath *p, int32_t evenOdd) {
  if (s && s->canvas) s->canvas->drawPath(drawable(s, p, evenOdd), s->fill);
}

void ts_skia_stroke_path(TsSkiaSurface *s, TsSkiaPath *p) {
  if (s && s->canvas) s->canvas->drawPath(drawable(s, p, 0), s->stroke);
}

void ts_skia_clip_path(TsSkiaSurface *s, TsSkiaPath *p, int32_t evenOdd) {
  if (s && s->canvas) s->canvas->clipPath(drawable(s, p, evenOdd), true);
}

int32_t ts_skia_point_in_path(TsSkiaSurface *s, TsSkiaPath *p, double x, double y,
    int32_t evenOdd) {
  return drawable(s, p, evenOdd).contains(static_cast<SkScalar>(x), static_cast<SkScalar>(y));
}

int32_t ts_skia_point_in_stroke(TsSkiaSurface *s, TsSkiaPath *p, double x, double y) {
  if (!s) return 0;
  // The stroke as an area, which is the only way to ask whether a point is
  // inside it.
  SkPath outline = skpathutils::FillPathWithPaint(drawable(s, p, 0), s->stroke);
  return outline.contains(static_cast<SkScalar>(x), static_cast<SkScalar>(y));
}

// ---- the rest of the paint's state -----------------------------------

void ts_skia_set_line_style(TsSkiaSurface *s, int32_t cap, int32_t join, double miter) {
  if (!s) return;
  s->stroke.setStrokeCap(static_cast<SkPaint::Cap>(cap));
  s->stroke.setStrokeJoin(static_cast<SkPaint::Join>(join));
  if (miter > 0) s->stroke.setStrokeMiter(static_cast<SkScalar>(miter));
}

/// The alpha every later draw is multiplied by, which the standard keeps on
/// the context rather than in each colour.
void ts_skia_set_alpha(TsSkiaSurface *s, double alpha) {
  if (!s) return;
  s->alpha = static_cast<float>(alpha < 0 ? 0 : (alpha > 1 ? 1 : alpha));
  s->fill.setAlphaf(SkColorGetA(s->fill.getColor()) / 255.0f * s->alpha);
  s->stroke.setAlphaf(SkColorGetA(s->stroke.getColor()) / 255.0f * s->alpha);
}

void ts_skia_set_text_align(TsSkiaSurface *s, double align, double baseline) {
  if (!s) return;
  s->textAlign = static_cast<int>(align);
  s->textBaseline = static_cast<int>(baseline);
}

/// Everything recorded since the last one, handed to the device. The caller
/// presents: this draws into the swapchain's own texture and has no opinion
/// about when the frame goes up.
int32_t ts_skia_flush(TsSkiaContext *context) {
  if (!context) return 0;
  std::unique_ptr<skgpu::graphite::Recording> recording = context->recorder->snap();
  if (!recording) return 0;
  skgpu::graphite::InsertRecordingInfo insert;
  insert.fRecording = recording.get();
  if (!context->context->insertRecording(insert)) return 0;
  // Never `SyncToCpu::kYes`: Dawn cannot map a buffer synchronously, and the
  // loop that owns the frame is the one that pumps the instance.
  context->context->submit(skgpu::graphite::SyncToCpu::kNo);
  return 1;
}

}  // extern "C"
