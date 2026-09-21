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
#include <memory>
#include <vector>

#include <webgpu/webgpu_cpp.h>

#include "include/core/SkCanvas.h"
#include "include/core/SkColorSpace.h"
#include "include/core/SkFont.h"
#include "include/core/SkFontMgr.h"
#include "include/core/SkPaint.h"
#include "include/core/SkPathBuilder.h"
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

struct TsSkiaContext {
  std::unique_ptr<skgpu::graphite::Context> context;
  std::unique_ptr<skgpu::graphite::Recorder> recorder;
  sk_sp<SkFontMgr> fonts;
  wgpu::Instance instance;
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
  int width = 0;
  int height = 0;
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

/// A surface over the texture the swapchain handed out. Nothing is copied:
/// what Skia draws into is what the window presents.
TsSkiaSurface *ts_skia_surface_for_texture(TsSkiaContext *context, WGPUTexture texture,
    int32_t width, int32_t height) {
  if (!context || !texture) {
    return nullptr;
  }
  // The texture carries its own size and format, so the wrap reads them
  // rather than being told them twice and disagreeing.
  skgpu::graphite::BackendTexture backend = skgpu::graphite::BackendTextures::MakeDawn(texture);
  sk_sp<SkSurface> surface = SkSurfaces::WrapBackendTexture(
      context->recorder.get(), backend, SkColorSpace::MakeSRGB(), nullptr);
  if (!surface) {
    return nullptr;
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

void ts_skia_fill_text(TsSkiaSurface *surface, const char *text, size_t length,
    double x, double y) {
  if (surface && surface->canvas) {
    surface->canvas->drawSimpleText(text, length, SkTextEncoding::kUTF8,
        static_cast<SkScalar>(x), static_cast<SkScalar>(y), surface->font, surface->fill);
  }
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
