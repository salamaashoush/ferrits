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
#include <optional>
#include <string>
#include <vector>

#include <webgpu/webgpu_cpp.h>

#include "include/codec/SkCodec.h"
#include "include/core/SkBitmap.h"
#include "include/core/SkBlendMode.h"
#include "include/core/SkCanvas.h"
#include "include/core/SkColorFilter.h"
#include "include/core/SkColorSpace.h"
#include "include/core/SkData.h"
#include "include/core/SkFont.h"
#include "include/core/SkFontMetrics.h"
#include "include/core/SkFontMgr.h"
#include "include/core/SkImage.h"
#include "include/core/SkMatrix.h"
#include "include/core/SkPaint.h"
#include "include/core/SkPathBuilder.h"
#include "include/core/SkPathUtils.h"
#include "include/core/SkPixmap.h"
#include "include/core/SkRSXform.h"
#include "include/core/SkVertices.h"
#include "include/core/SkRRect.h"
#include "include/core/SkSamplingOptions.h"
#include "include/core/SkTileMode.h"
#include "include/core/SkTextBlob.h"
#include "include/core/SkSurface.h"
#include "include/core/SkTypeface.h"
#include "include/encode/SkJpegEncoder.h"
#include "include/encode/SkPngEncoder.h"
#include "include/encode/SkWebpEncoder.h"
#include "include/utils/SkParsePath.h"
#include "include/effects/SkDashPathEffect.h"
#include "include/effects/SkGradient.h"
#include "include/effects/SkColorMatrix.h"
#include "include/effects/SkImageFilters.h"
#include "include/effects/SkRuntimeEffect.h"
#include "modules/skshaper/include/SkShaper.h"
#include "modules/skshaper/include/SkShaper_factory.h"
#include "modules/skshaper/include/SkShaper_harfbuzz.h"
#include "modules/skshaper/include/SkShaper_skunicode.h"
#include "modules/skunicode/include/SkUnicode.h"
#include "modules/skunicode/include/SkUnicode_icu.h"
#include "include/gpu/graphite/BackendTexture.h"
#include "include/gpu/graphite/Context.h"
#include "include/gpu/graphite/ContextOptions.h"
#include "include/gpu/graphite/Recorder.h"
#include "include/gpu/graphite/Recording.h"
#include "include/gpu/graphite/Surface.h"
#include "include/gpu/graphite/dawn/DawnBackendContext.h"
#include "include/gpu/graphite/Image.h"
#include "include/gpu/graphite/dawn/DawnGraphiteTypes.h"
#include "include/ports/SkFontMgr_fontconfig.h"
#include "include/ports/SkFontScanner_FreeType.h"

extern "C" {

struct TsSkiaSurface;
struct TsSkiaPaint;

struct TsSkiaContext {
  std::unique_ptr<skgpu::graphite::Context> context;
  std::unique_ptr<skgpu::graphite::Recorder> recorder;
  sk_sp<SkFontMgr> fonts;
  wgpu::Instance instance;
  // Shaping, which is HarfBuzz over ICU: the bidi runs, the script runs and
  // the breaks come from `SkUnicode`, and the glyphs and their positions
  // from HarfBuzz. Built once, the shaper being stateless between calls.
  sk_sp<SkUnicode> unicode;
  std::unique_ptr<SkShaper> shaper;
  // Surfaces holding sprites not yet drawn, which a flush draws first.
  std::vector<TsSkiaSurface *> batched;
  // Strings already shaped, keyed on the text and everything about the font
  // and the context that shaping reads. Two generations: a lookup that hits
  // the older one moves the entry forward, and a full newer generation
  // becomes the older, so what a frame draws every frame stays.
  struct Shaped {
    sk_sp<SkTextBlob> blob;
    SkScalar advance = 0;
    // Single-run glyph data for zero-divergence TextBatch merging of consecutive
    // `fillText` calls into one Graphite drawTextBlob call.
    bool singleRun = false;
    SkFont runFont;
    std::vector<SkGlyphID> glyphs;
    std::vector<SkPoint> positions;
  };
  std::unordered_map<std::string, Shaped> shaped;
  std::unordered_map<std::string, Shaped> shapedBefore;
  uint64_t shapedEpoch = 1;
  // Reusable key scratch buffer so shape_text cache hits do zero heap allocations.
  std::string shapeKeyScratch;
  // Lazily-built 256x256 mipmapped anti-aliased white circle mask + shader so
  // hundreds/thousands of filled circles coalesce into a single GPU draw call.
  sk_sp<SkImage> circleMask;
  sk_sp<SkShader> circleShader;
};

/// A decoded image, which is `ImageBitmap` and what `drawImage` draws.
///
/// What is decoded is raster, and what Graphite draws is a texture, so the
/// upload is kept beside it: an image drawn every frame is uploaded once.
struct TsSkiaImage {
  sk_sp<SkImage> image;
  // The context whose device holds `image`, or null for pixels in memory. A
  // Graphite image can only be drawn through the recorder that made it, so
  // one on another device is read back once and uploaded there.
  TsSkiaContext *owner = nullptr;
  sk_sp<SkImage> raster;
  sk_sp<SkImage> uploaded;
  TsSkiaContext *uploadedFor = nullptr;
};

/// The sprites one mesh holds, which is what a sixteen-bit index reaches.
static constexpr size_t kMeshQuads = 65535 / 4;

/// `drawImage` and `fillRect` calls not yet drawn: one image (or solid
/// rectangles where `image` is null), transformed into device space at
/// submission time with per-quad vertex colors carrying `fillStyle` and
/// `globalAlpha`. Drawn as one triangle mesh with the image as its shader,
/// which Graphite makes one draw however many sprites or tiles it holds.
///
/// Transforms (`translate`/`rotate`/`scale`/`transform`/`setTransform`),
/// clip-free `save`/`restore`, solid `fillStyle` changes, and `globalAlpha`
/// changes do not flush the batch, so a 2D game rendering thousands of
/// atlas sprites, UI panels, or colored particles collapses into one draw.
struct SpriteBatch {
  // An image's sprites, the context's circle mask (`isCircle == true`), or
  // solid rectangles where `image` is null.
  sk_sp<SkImage> image;
  bool open = false;
  bool isCircle = false;
  size_t count = 0;
  size_t capacity = 0;
  // Four device-space corners a quad, the texel each samples, and per-vertex
  // unpremultiplied color (alpha modulation for images, fill color for rects).
  std::unique_ptr<SkPoint[]> positions;
  std::unique_ptr<SkPoint[]> texs;
  std::unique_ptr<SkColor[]> colors;

  /// Room for one more quad, and where its corners go.
  size_t add() {
    if (count == capacity) {
      const size_t grown = capacity ? capacity * 2 : 256;
      std::unique_ptr<SkPoint[]> p(new SkPoint[grown * 4]);
      std::unique_ptr<SkPoint[]> t(new SkPoint[grown * 4]);
      std::unique_ptr<SkColor[]> c(new SkColor[grown * 4]);
      if (count) {
        std::memcpy(p.get(), positions.get(), count * 4 * sizeof(SkPoint));
        std::memcpy(t.get(), texs.get(), count * 4 * sizeof(SkPoint));
        std::memcpy(c.get(), colors.get(), count * 4 * sizeof(SkColor));
      }
      positions = std::move(p);
      texs = std::move(t);
      colors = std::move(c);
      capacity = grown;
    }
    return 4 * count++;
  }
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
  // The two colours as the program set them, before `globalAlpha`. Skia
  // has one alpha per paint, so scaling the paint's own would compound:
  // setting the alpha twice would darken twice.
  uint32_t fillColour = 0xff000000;
  uint32_t strokeColour = 0xff000000;
  // What `shadowColor` and its three numbers come to, kept because the
  // filter has to be rebuilt whenever any one of them moves.
  uint32_t shadowColour = 0;
  float shadowBlur = 0;
  float shadowX = 0;
  float shadowY = 0;
  // `filter`, as the chain its functions came to. The shadow wraps this, so
  // both are rebuilt together.
  sk_sp<SkImageFilter> filter;
  // The context's current path, which `beginPath` empties and every
  // `moveTo` and `lineTo` adds to. A `Path2D` is one of these on its own.
  SkPathBuilder path;
  SkPathFillType fillType = SkPathFillType::kWinding;
  // Fast path for the common `beginPath(); arc(x, y, r, 0, 2*PI); fill()/stroke()`
  // idiom: avoids SkPathBuilder/SkPath construction and routes directly to
  // Graphite's analytic `drawCircle`, materialising into `path` on demand if
  // any other path verb or hit-test reads the path.
  enum class FastPath : uint8_t { Empty, Circle, Materialised };
  FastPath fastPath = FastPath::Empty;
  double fastX = 0, fastY = 0, fastR = 0, fastStart = 0, fastEnd = 0;
  bool fastCounter = false;
  // Where `fillText` puts the string relative to the point it is given,
  // which the standard spells as two enumerations rather than as offsets.
  int textAlign = 0;
  int textBaseline = 3;
  float alpha = 1;
  // How an image is sampled when it is not drawn at its own size, which the
  // standard keeps as a flag and a word rather than as a filter.
  SkSamplingOptions sampling{SkFilterMode::kLinear, SkMipmapMode::kNone};
  int width = 0;
  int height = 0;
  // Pixels in memory rather than on the device, which is what
  // `willReadFrequently` asks for: every read is a copy rather than a
  // round trip through the queue.
  bool raster = false;
  // The gradient or pattern each paint was given, held by the program's own
  // context for as long as it is the style: a pattern's shader depends on
  // the smoothing, which can change after the pattern was set.
  TsSkiaPaint *fillPaint = nullptr;
  TsSkiaPaint *strokePaint = nullptr;
  // The last snapshot another canvas drew this one through, and its upload.
  // A surface answers the same image until it is drawn into again, so a
  // sprite sheet drawn every frame is snapshotted and uploaded once.
  TsSkiaImage snapshot;
  uint32_t snapshotGeneration = 0;
  SpriteBatch batch;
  // Consecutive `fillText` calls sharing the same fill paint, font, and CTM
  // merge into one SkTextBlob so 100 HUD labels become 1 Graphite draw call.
  struct TextBatch {
    bool open = false;
    size_t count = 0;
    SkFont font;
    sk_sp<SkTextBlob> firstBlob;
    float firstX = 0, firstY = 0;
    std::vector<SkGlyphID> glyphs;
    std::vector<SkPoint> positions;
  } textBatch;
  int clipDepth = 0;
  // Cached 2D affine CTM [a, b, c, d, e, f] (x' = a*x + c*y + e, y' = b*x + d*y + f)
  // kept in sync with `canvas`'s matrix so hot draw paths (`drawImage`, `fillRect`,
  // batched circles) avoid `getTotalMatrix()`, `getLocalToDevice()`, and
  // `SkMatrix::computeTypeMask()` on every draw call.
  float ctm[6] = {1, 0, 0, 1, 0, 0};
  bool ctmIdentity = true;
  bool ctmAxisAligned = true;
  struct SavedFrame {
    int clipDepth;
    float ctm[6];
    bool ctmIdentity;
    bool ctmAxisAligned;
  };
  std::vector<SavedFrame> savedFrames;
  // Cached hot paint flags updated on state changes instead of per-draw SkPaint queries.
  SkColor spriteColor = SK_ColorWHITE;
  bool batchableBlend = true;
  bool circleBatchBlend = true;
  bool hasImageFilter = false;
  // Cached font metrics + 1-entry inline MRU text cache for hot HUD labels.
  uint64_t textStateGen = 1;
  SkFontMetrics cachedFontMetrics = {};
  bool fontMetricsValid = false;
  uint64_t mruGen = 0;
  size_t mruLen = 0;
  char mruText[64] = {};
  const TsSkiaContext::Shaped *mruShaped = nullptr;
  uint64_t shapedEpoch = 0;
  // The family the program asked for, kept because the shaper's fallback is
  // looked up relative to it rather than to whatever the last run resolved
  // to.
  SkString family;
  // The rest of what the standard keeps on the context about text, all of
  // which reaches the shaper rather than the paint.
  float letterSpacing = 0;
  float wordSpacing = 0;
  int direction = 0;      // 0 left to right, 1 right to left
  bool kerning = true;
  int variantCaps = 0;
  SkString lang;
};

/// A path a program built and kept, which is `Path2D`.
struct TsSkiaPath {
  SkPathBuilder builder;
  SkPathFillType fillType = SkPathFillType::kWinding;
};


/// A `CanvasGradient` or a `CanvasPattern`, which the standard lets a
/// program keep and go on adding stops to after it has been used.
///
/// So what is held is the description rather than the shader: `addColorStop`
/// throws the built shader away and the next draw builds it again. A page
/// that adds every stop before it draws pays for one build.
struct TsSkiaPaint {
  int kind = 0;  // 0 linear, 1 radial, 2 conic, 3 pattern
  double geometry[6] = {0, 0, 0, 0, 0, 0};
  std::vector<SkColor4f> colours;
  std::vector<float> stops;
  // A pattern's image, carried with where it lives so that a pattern made on
  // one device can fill a canvas on another.
  TsSkiaImage source;
  TsSkiaContext *builtFor = nullptr;
  SkTileMode tileX = SkTileMode::kRepeat;
  SkTileMode tileY = SkTileMode::kRepeat;
  // `CanvasPattern.setTransform`, which maps the pattern's own space onto the
  // canvas's before the canvas's transform does.
  SkMatrix local = SkMatrix::I();
  sk_sp<SkShader> built;
  // A pattern samples its image the way the context drawing with it says,
  // `imageSmoothingEnabled` and its quality, so the shader is built for one
  // sampling and built again for another.
  SkSamplingOptions builtSampling;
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
  // HarfBuzz over ICU, and the primitive shaper where ICU is not there. The
  // primitive one still falls back a family, so a build without unicode
  // draws every script and reorders none of them.
  out->unicode = SkUnicodes::ICU::Make();
  if (out->unicode) {
    out->shaper = SkShapers::HB::ShapeThenWrap(out->unicode, out->fonts);
  }
  if (!out->shaper) {
    out->shaper = SkShapers::Primitive::Factory()->makeShaper(out->fonts);
  }
  return out;
}

int32_t ts_skia_context_families(TsSkiaContext *context) {
  return context && context->fonts ? context->fonts->countFamilies() : -1;
}

void ts_skia_context_free(TsSkiaContext *context) {
  delete context;
}

static TsSkiaSurface *new_surface(TsSkiaContext *context, sk_sp<SkSurface> surface,
    int32_t width, int32_t height, bool raster) {
  TsSkiaSurface *out = new TsSkiaSurface();
  out->owner = context;
  out->surface = std::move(surface);
  out->canvas = out->surface->getCanvas();
  out->width = width;
  out->height = height;
  out->raster = raster;
  out->fill.setAntiAlias(true);
  out->stroke.setAntiAlias(true);
  out->stroke.setStyle(SkPaint::kStroke_Style);
  if (context->fonts) {
    out->font = SkFont(context->fonts->matchFamilyStyle(nullptr, SkFontStyle()), 16);
    out->font.setEdging(SkFont::Edging::kAntiAlias);
  }
  return out;
}

/// A surface over a frame's texture, wrapped for that frame and let go at
/// the next. The texture carries its own size and format, so the wrap reads
/// them rather than being told them twice and disagreeing.
///
/// Not kept across frames: Dawn answers a new `WGPUTexture` for every
/// acquisition even where the image under it is one it handed out before, so
/// a cache keyed on the handle grew by a surface a frame. Graphite flushes
/// every surface its recorder tracks, and the frame cost 370,000 instructions
/// at the hundredth frame and 1,140,000 at the thousandth, holding every
/// texture the swapchain had ever handed out.
static sk_sp<SkSurface> wrap_frame(TsSkiaContext *context, WGPUTexture texture) {
  skgpu::graphite::BackendTexture backend = skgpu::graphite::BackendTextures::MakeDawn(texture);
  return SkSurfaces::WrapBackendTexture(
      context->recorder.get(), backend, SkColorSpace::MakeSRGB(), nullptr);
}

/// A surface over the texture the swapchain handed out. Nothing is copied:
/// what Skia draws into is what the window presents.
TsSkiaSurface *ts_skia_surface_for_texture(TsSkiaContext *context, WGPUTexture texture,
    int32_t width, int32_t height) {
  if (!context || !texture) return nullptr;
  sk_sp<SkSurface> surface = wrap_frame(context, texture);
  if (!surface) return nullptr;
  return new_surface(context, std::move(surface), width, height, false);
}

/// The corners of every quad a mesh can hold, two triangles each, which is
/// the same for every batch and so built once.
static const uint16_t *quad_indices() {
  static const std::vector<uint16_t> indices = [] {
    std::vector<uint16_t> out;
    out.reserve(kMeshQuads * 6);
    for (size_t i = 0; i < kMeshQuads; i++) {
      const uint16_t at = static_cast<uint16_t>(i * 4);
      const uint16_t quad[6] = {at, static_cast<uint16_t>(at + 1), static_cast<uint16_t>(at + 2),
          at, static_cast<uint16_t>(at + 2), static_cast<uint16_t>(at + 3)};
      out.insert(out.end(), quad, quad + 6);
    }
    return out;
  }();
  return indices.data();
}

/// The sprites a surface is holding, drawn now, under the surface's state,
/// which is the state they were drawn under. Every operation on a surface
/// but `drawImage` and `fillRect` comes here first, through
/// `runtime/canvas.c`, so what the program drew stays in the order it drew
/// it.
static void unlink_batched(TsSkiaSurface *s) {
  if (!s || !s->owner) return;
  std::vector<TsSkiaSurface *> &list = s->owner->batched;
  for (size_t i = 0; i < list.size(); i++) {
    if (list[i] == s) {
      list[i] = list.back();
      list.pop_back();
      break;
    }
  }
}

static void settle_text_batch(TsSkiaSurface *s) {
  if (!s || !s->textBatch.open) return;
  auto &tb = s->textBatch;
  if (s->canvas) {
    if (tb.count == 1 && tb.firstBlob) {
      s->canvas->drawTextBlob(tb.firstBlob.get(), tb.firstX, tb.firstY, s->fill);
    } else if (!tb.glyphs.empty()) {
      SkTextBlobBuilder builder;
      const auto &run = builder.allocRunPos(tb.font, static_cast<int>(tb.glyphs.size()));
      memcpy(run.glyphs, tb.glyphs.data(), tb.glyphs.size() * sizeof(SkGlyphID));
      memcpy(run.points(), tb.positions.data(), tb.positions.size() * sizeof(SkPoint));
      sk_sp<SkTextBlob> merged = builder.make();
      if (merged) s->canvas->drawTextBlob(merged.get(), 0, 0, s->fill);
    }
  }
  tb.open = false;
  tb.count = 0;
  tb.firstBlob = nullptr;
  tb.glyphs.clear();
  tb.positions.clear();
  if (!s->batch.open) unlink_batched(s);
}

void ts_skia_settle(TsSkiaSurface *s) {
  if (!s) return;
  if (s->textBatch.open) settle_text_batch(s);
  if (!s->batch.open) return;
  SpriteBatch &batch = s->batch;
  SkPaint paint;
  paint.setColor(SK_ColorWHITE);
  if (batch.isCircle && s->owner && s->owner->circleShader) {
    paint.setShader(s->owner->circleShader);
  } else if (batch.image) {
    paint.setShader(batch.image->makeShader(SkTileMode::kClamp, SkTileMode::kClamp, s->sampling));
  }
  paint.setBlendMode(s->fill.getBlendMode_or(SkBlendMode::kSrcOver));
  const uint16_t *indices = quad_indices();
  const bool needReset = !s->ctmIdentity;
  if (needReset) {
    s->canvas->save();
    s->canvas->resetMatrix();
  }
  for (size_t start = 0; start < batch.count; start += kMeshQuads) {
    const size_t quads = std::min(batch.count - start, kMeshQuads);
    sk_sp<SkVertices> mesh = SkVertices::MakeCopy(SkVertices::kTriangles_VertexMode,
        static_cast<int>(quads * 4), batch.positions.get() + start * 4,
        batch.image ? batch.texs.get() + start * 4 : nullptr,
        batch.colors.get() + start * 4,
        static_cast<int>(quads * 6), indices);
    s->canvas->drawVertices(mesh, SkBlendMode::kModulate, paint);
  }
  if (needReset) {
    s->canvas->restore();
  }
  batch.count = 0;
  batch.open = false;
  batch.isCircle = false;
  batch.image = nullptr;
  unlink_batched(s);
}

void ts_skia_surface_free(TsSkiaSurface *surface) {
  if (surface && surface->owner && (surface->batch.open || surface->textBatch.open)) {
    unlink_batched(surface);
  }
  delete surface;
}

/// The same canvas over the next frame's texture.
///
/// A context outlives its frames and keeps its state, which lives here
/// beside the canvas, so a frame is the drawing surface swapped under it and
/// nothing else: no state crosses again. The transform carries over, as a
/// page's does from one frame to the next; the clip and the save stack
/// belong to the canvas that was drawn into and go with it.
int32_t ts_skia_surface_retarget(TsSkiaContext *context, TsSkiaSurface *s, WGPUTexture texture,
    int32_t width, int32_t height) {
  if (!context || !s || !texture) return 0;
  ts_skia_settle(s);
  sk_sp<SkSurface> surface = wrap_frame(context, texture);
  if (!surface) return 0;
  const SkMatrix matrix = s->canvas ? s->canvas->getTotalMatrix() : SkMatrix::I();
  if (s->canvas) s->canvas->restoreToCount(1);
  s->surface = std::move(surface);
  s->canvas = s->surface->getCanvas();
  s->canvas->restoreToCount(1);
  s->canvas->setMatrix(matrix);
  s->width = width;
  s->height = height;
  s->snapshot = TsSkiaImage();
  s->clipDepth = 0;
  s->savedFrames.clear();
  return 1;
}

/// An offscreen canvas's new size, which is a new bitmap, transparent, with
/// the context's state for the caller to put back to its defaults.
int32_t ts_skia_surface_resize(TsSkiaSurface *s, int32_t width, int32_t height) {
  if (!s || !s->owner || width <= 0 || height <= 0) return 0;
  ts_skia_settle(s);
  const bool opaque = s->surface && s->surface->imageInfo().alphaType() == kOpaque_SkAlphaType;
  const SkColorType colorType = s->surface ? s->surface->imageInfo().colorType() : kRGBA_8888_SkColorType;
  sk_sp<SkColorSpace> colorSpace = s->surface && s->surface->imageInfo().colorSpace()
      ? s->surface->imageInfo().refColorSpace()
      : SkColorSpace::MakeSRGB();
  const SkImageInfo info = SkImageInfo::Make(width, height, colorType,
      opaque ? kOpaque_SkAlphaType : kPremul_SkAlphaType, std::move(colorSpace));
  sk_sp<SkSurface> surface = s->raster
      ? SkSurfaces::Raster(info)
      : SkSurfaces::RenderTarget(s->owner->recorder.get(), info);
  if (!surface) return 0;
  surface->getCanvas()->clear(opaque ? SK_ColorBLACK : SK_ColorTRANSPARENT);
  s->surface = std::move(surface);
  s->canvas = s->surface->getCanvas();
  s->width = width;
  s->height = height;
  s->snapshot = TsSkiaImage();
  s->path.reset();
  s->fastPath = TsSkiaSurface::FastPath::Empty;
  s->clipDepth = 0;
  s->savedFrames.clear();
  s->ctm[0] = 1; s->ctm[1] = 0; s->ctm[2] = 0; s->ctm[3] = 1; s->ctm[4] = 0; s->ctm[5] = 0;
  s->ctmIdentity = true;
  s->ctmAxisAligned = true;
  return 1;
}

/// The alpha both paints end up with, which is the colour's own multiplied
/// by `globalAlpha`. Worked out from the stored colours rather than from the
/// paints, so that setting the alpha twice does not darken twice.
static void apply_alpha(TsSkiaSurface *s) {
  s->fill.setAlphaf(SkColorGetA(s->fillColour) / 255.0f * s->alpha);
  s->stroke.setAlphaf(SkColorGetA(s->strokeColour) / 255.0f * s->alpha);
}

void ts_skia_set_fill(TsSkiaSurface *surface, uint32_t colour) {
  if (!surface) return;
  if (surface->textBatch.open) settle_text_batch(surface);
  surface->fillPaint = nullptr;
  surface->fillColour = colour;
  surface->fill.setColor(colour);
  // A colour replaces whatever gradient or pattern was there, which is what
  // assigning a string to `fillStyle` means.
  surface->fill.setShader(nullptr);
  apply_alpha(surface);
}

void ts_skia_set_stroke(TsSkiaSurface *surface, uint32_t colour, double width) {
  if (!surface) return;
  surface->strokePaint = nullptr;
  surface->strokeColour = colour;
  surface->stroke.setColor(colour);
  surface->stroke.setShader(nullptr);
  surface->stroke.setStrokeWidth(static_cast<SkScalar>(width));
  apply_alpha(surface);
}

/// The family and its size, and the width `fontStretch` asks for.
///
/// The stretch is a property of the face rather than of the drawing, so it
/// is part of the match: a family with no condensed face is matched to the
/// nearest it has, which is what the standard says of it too.
///
/// `family` is the shorthand's list, one name a line and in the order the
/// program wrote them, and the first the platform has is the one used: a
/// fontconfig match for a name it does not have answers nothing rather than
/// a substitute, which is what lets the next name in the list be tried.
/// `weight` is CSS's one to a thousand and `slant` is upright, italic or
/// oblique, both part of the match as the width is.
void ts_skia_set_font(TsSkiaSurface *surface, const char *family, size_t length, double size,
    int32_t stretch, int32_t weight, int32_t slant) {
  if (!surface || !surface->owner || !surface->owner->fonts) return;
  const SkFontStyle::Width width = static_cast<SkFontStyle::Width>(
      stretch >= 1 && stretch <= 9 ? stretch : SkFontStyle::kNormal_Width);
  const SkFontStyle style(weight >= 1 && weight <= 1000 ? weight : SkFontStyle::kNormal_Weight,
      width, slant == 1 ? SkFontStyle::kItalic_Slant
          : slant == 2 ? SkFontStyle::kOblique_Slant : SkFontStyle::kUpright_Slant);
  sk_sp<SkTypeface> face;
  SkString chosen;
  size_t at = 0;
  while (at < length && !face) {
    size_t end = at;
    while (end < length && family[end] != '\n') end++;
    SkString name(family + at, end - at);
    if (chosen.isEmpty()) chosen = name;
    if (!name.isEmpty()) face = surface->owner->fonts->matchFamilyStyle(name.c_str(), style);
    if (face) chosen = name;
    at = end + 1;
  }
  if (!face) face = surface->owner->fonts->matchFamilyStyle(nullptr, style);
  if (face) surface->font.setTypeface(face);
  surface->font.setSize(static_cast<SkScalar>(size));
  surface->family = chosen;
  surface->fontMetricsValid = false;
  surface->textStateGen++;
}

void ts_skia_clear(TsSkiaSurface *surface, uint32_t colour) {
  if (surface && surface->canvas) surface->canvas->clear(colour);
}

/// `clearRect` over part of the canvas, which the standard makes the pixels
/// transparent black rather than a draw: the compositing mode and the shadow
/// are ignored, and the transform and the clip are not. Filling with a
/// transparent colour is not the same thing, and under `lighter` it does
/// nothing at all.
/// The canvas's transform where it only scales and moves, read off the 4x4
/// the canvas keeps. `getTotalMatrix` copied that into a 3x3 whose type was
/// then worked out again on every call, and on a frame of rectangles that
/// was two hundred instructions a rectangle.
static bool scales_and_moves(const SkCanvas *canvas, SkScalar *sx, SkScalar *sy, SkScalar *tx,
    SkScalar *ty) {
  const SkM44 m = canvas->getLocalToDevice();
  if (m.rc(0, 1) != 0 || m.rc(1, 0) != 0 || m.rc(3, 0) != 0 || m.rc(3, 1) != 0
      || m.rc(3, 3) != 1) {
    return false;
  }
  *sx = m.rc(0, 0);
  *sy = m.rc(1, 1);
  *tx = m.rc(0, 3);
  *ty = m.rc(1, 3);
  return true;
}

/// Whether a rectangle covers every pixel of the surface. Drawn, it then
/// paints what a flood of the same paint does under any clip and any blend,
/// since both are clipped alike and no pixel is partly covered; and a flood
/// is what Graphite turns into the render pass's clear rather than a draw, or
/// into a discard of everything already recorded under it.
static bool covers_surface(const TsSkiaSurface *surface, double x, double y, double w, double h) {
  SkScalar sx, sy, tx, ty;
  if (!scales_and_moves(surface->canvas, &sx, &sy, &tx, &ty)) return false;
  const SkRect device = SkRect::MakeLTRB(x * sx + tx, y * sy + ty, (x + w) * sx + tx,
      (y + h) * sy + ty).makeSorted();
  return device.contains(SkRect::Make(surface->canvas->getBaseLayerSize()));
}

void ts_skia_clear_rect(TsSkiaSurface *surface, double x, double y, double w, double h) {
  if (!surface || !surface->canvas) return;
  SkPaint paint;
  paint.setBlendMode(SkBlendMode::kClear);
  paint.setAntiAlias(false);
  if (covers_surface(surface, x, y, w, h)) {
    ts_skia_settle(surface);
    surface->canvas->drawPaint(paint);
    return;
  }
  surface->canvas->drawRect(SkRect::MakeXYWH(x, y, w, h), paint);
}

/// What `image_on` answers where that is already on hand, borrowed rather
/// than counted, or null where it would have to read back or upload first.
/// `owner` is set only for an image on a device, so an image whose owner is
/// the context drawing it is on that context's device, and a null context
/// with a null owner is memory drawn into memory.
static SkImage *resident(TsSkiaContext *context, const TsSkiaImage *image) {
  if (image->owner == context) return image->image.get();
  if (context && image->uploadedFor == context) return image->uploaded.get();
  return nullptr;
}

/// `imageSmoothingEnabled` and `imageSmoothingQuality`, as one call: off is
/// nearest, and the three qualities are the sampling the standard's words
/// describe.

static sk_sp<SkShader> shader_of(TsSkiaContext *context, TsSkiaPaint *paint,
    const SkSamplingOptions &sampling);
static TsSkiaContext *context_for(TsSkiaSurface *s);

void ts_skia_set_smoothing(TsSkiaSurface *surface, int32_t enabled, int32_t quality) {
  if (!surface) return;
  if (!enabled) {
    surface->sampling = SkSamplingOptions(SkFilterMode::kNearest, SkMipmapMode::kNone);
  } else if (quality >= 2) {
    surface->sampling = SkSamplingOptions(SkCubicResampler::Mitchell());
  } else if (quality == 1) {
    surface->sampling = SkSamplingOptions(SkFilterMode::kLinear, SkMipmapMode::kLinear);
  } else {
    surface->sampling = SkSamplingOptions(SkFilterMode::kLinear, SkMipmapMode::kNone);
  }
  if (surface->fillPaint && surface->fillPaint->kind == 3) {
    surface->fill.setShader(shader_of(context_for(surface), surface->fillPaint, surface->sampling));
  }
  if (surface->strokePaint && surface->strokePaint->kind == 3) {
    surface->stroke.setShader(
        shader_of(context_for(surface), surface->strokePaint, surface->sampling));
  }
}

static bool ordered_blend(SkBlendMode blend) {
  return blend == SkBlendMode::kSrcOver || blend == SkBlendMode::kSrc
      || blend == SkBlendMode::kPlus || blend == SkBlendMode::kDstOver;
}

static SkImage *circle_mask_for(TsSkiaContext *ctx) {
  if (!ctx || !ctx->recorder) return nullptr;
  if (ctx->circleMask) return ctx->circleMask.get();
  // 256x256 mipmapped white anti-aliased circle (r = 124, 4px gutter to prevent
  // edge bleed) so filled circles coalesce into a single GPU SpriteBatch draw.
  const SkImageInfo info = SkImageInfo::Make(256, 256, kRGBA_8888_SkColorType,
      kPremul_SkAlphaType, SkColorSpace::MakeSRGB());
  sk_sp<SkSurface> raster = SkSurfaces::Raster(info);
  if (!raster) return nullptr;
  SkCanvas *c = raster->getCanvas();
  c->clear(SK_ColorTRANSPARENT);
  SkPaint p;
  p.setAntiAlias(true);
  p.setColor(SK_ColorWHITE);
  c->drawCircle(128.0f, 128.0f, 124.0f, p);
  sk_sp<SkImage> snap = raster->makeImageSnapshot();
  if (!snap) return nullptr;
  sk_sp<SkImage> tex = SkImages::TextureFromImage(ctx->recorder.get(), snap.get(),
      SkImage::RequiredProperties{.fMipmapped = true});
  if (!tex) return nullptr;
  ctx->circleShader = tex->makeShader(SkTileMode::kClamp, SkTileMode::kClamp,
      SkSamplingOptions(SkFilterMode::kLinear, SkMipmapMode::kLinear));
  ctx->circleMask = std::move(tex);
  return ctx->circleMask.get();
}

static bool try_batch_circle(TsSkiaSurface *s, double x, double y, double r) {
  if (!s->owner || s->raster || r <= 0 || !std::isfinite(x) || !std::isfinite(y)
      || !std::isfinite(r)) {
    return false;
  }
  if (s->fillPaint || s->hasImageFilter || !s->circleBatchBlend
      || s->fill.getMaskFilter() || s->fill.getColorFilter()) {
    return false;
  }
  float maxScale;
  if (s->ctmIdentity) {
    maxScale = 1.0f;
  } else if (s->ctmAxisAligned) {
    const float sx = std::fabs(s->ctm[0]);
    const float sy = std::fabs(s->ctm[3]);
    maxScale = sx > sy ? sx : sy;
  } else {
    const float sx = std::hypotf(s->ctm[0], s->ctm[1]);
    const float sy = std::hypotf(s->ctm[2], s->ctm[3]);
    maxScale = sx > sy ? sx : sy;
  }
  if (r * maxScale > 124.0 || maxScale <= 0.0f) return false;
  SkImage *mask = circle_mask_for(s->owner);
  if (!mask) return false;
  if (s->textBatch.open) settle_text_batch(s);
  SpriteBatch &batch = s->batch;
  if (batch.open && (!batch.isCircle || batch.image.get() != mask)) ts_skia_settle(s);
  if (!batch.open) {
    batch.open = true;
    batch.isCircle = true;
    batch.image = sk_ref_sp(mask);
    s->owner->batched.push_back(s);
  }
  const float pad = static_cast<float>(r * (128.0 / 124.0));
  const float cx = static_cast<float>(x), cy = static_cast<float>(y);
  const float left = cx - pad, top = cy - pad, right = cx + pad, bottom = cy + pad;
  const size_t at = batch.add();
  SkPoint *p = batch.positions.get() + at;
  if (s->ctmIdentity) {
    p[0] = {left, top};
    p[1] = {right, top};
    p[2] = {right, bottom};
    p[3] = {left, bottom};
  } else if (s->ctmAxisAligned) {
    const float sx = s->ctm[0], sy = s->ctm[3], tx = s->ctm[4], ty = s->ctm[5];
    const float dl = left * sx + tx, dr = right * sx + tx;
    const float dt = top * sy + ty, db = bottom * sy + ty;
    p[0] = {dl, dt};
    p[1] = {dr, dt};
    p[2] = {dr, db};
    p[3] = {dl, db};
  } else {
    const float a = s->ctm[0], b = s->ctm[1], c = s->ctm[2], d = s->ctm[3], e = s->ctm[4], f = s->ctm[5];
    p[0] = {a * left + c * top + e,     b * left + d * top + f};
    p[1] = {a * right + c * top + e,    b * right + d * top + f};
    p[2] = {a * right + c * bottom + e, b * right + d * bottom + f};
    p[3] = {a * left + c * bottom + e,  b * left + d * bottom + f};
  }
  SkPoint *t = batch.texs.get() + at;
  t[0] = {0.0f, 0.0f};
  t[1] = {256.0f, 0.0f};
  t[2] = {256.0f, 256.0f};
  t[3] = {0.0f, 256.0f};
  const SkColor color = s->fill.getColor();
  SkColor *col = batch.colors.get() + at;
  col[0] = color;
  col[1] = color;
  col[2] = color;
  col[3] = color;
  return true;
}

/// `fillRect`. A rectangle on whole pixels under a transform that only moves
/// by whole pixels covers every pixel it touches entirely, so drawn with or
/// without antialiasing it is the same pixels: those join the context's
/// batch, one draw for a frame of tiles, and every other rectangle is drawn
/// as it comes.
void ts_skia_fill_rect(TsSkiaSurface *surface, double x, double y, double w, double h) {
  if (!surface || !surface->canvas) return;
  const SkPaint &fill = surface->fill;
  const bool axis = surface->ctmAxisAligned;
  const float sx = surface->ctm[0], sy = surface->ctm[3];
  const float tx = surface->ctm[4], ty = surface->ctm[5];
  if (axis && !surface->hasImageFilter && !fill.getMaskFilter()) {
    const float x0 = static_cast<float>(x) * sx + tx;
    const float y0 = static_cast<float>(y) * sy + ty;
    const float x1 = static_cast<float>(x + w) * sx + tx;
    const float y1 = static_cast<float>(y + h) * sy + ty;
    const float dl = x0 < x1 ? x0 : x1, dr = x0 < x1 ? x1 : x0;
    const float dt = y0 < y1 ? y0 : y1, db = y0 < y1 ? y1 : y0;
    if (dl <= 0.0f && dt <= 0.0f && dr >= static_cast<float>(surface->width)
        && db >= static_cast<float>(surface->height) && surface->width > 0 && surface->height > 0) {
      ts_skia_settle(surface);
      surface->canvas->drawPaint(fill);
      return;
    }
  }
  const bool aligned = axis && sx == 1.0f && sy == 1.0f
      && tx == std::floor(tx) && ty == std::floor(ty)
      && x == std::floor(x) && y == std::floor(y) && w == std::floor(w) && h == std::floor(h)
      && std::fabs(x) < 1e6 && std::fabs(y) < 1e6 && std::fabs(w) < 1e6 && std::fabs(h) < 1e6;
  if (!aligned || surface->fillPaint || surface->hasImageFilter || fill.getMaskFilter()
      || fill.getColorFilter() || !surface->batchableBlend || !surface->owner) {
    ts_skia_settle(surface);
    surface->canvas->drawRect(SkRect::MakeXYWH(x, y, w, h), fill);
    return;
  }
  if (w == 0 || h == 0) return;
  if (surface->textBatch.open) settle_text_batch(surface);
  SpriteBatch &batch = surface->batch;
  if (batch.open && (batch.image || batch.isCircle)) ts_skia_settle(surface);
  if (!batch.open) {
    batch.open = true;
    batch.isCircle = false;
    surface->owner->batched.push_back(surface);
  }
  const float x0 = static_cast<float>(x) + tx, x1 = static_cast<float>(x + w) + tx;
  const float y0 = static_cast<float>(y) + ty, y1 = static_cast<float>(y + h) + ty;
  const float l = x0 < x1 ? x0 : x1, r = x0 < x1 ? x1 : x0;
  const float t = y0 < y1 ? y0 : y1, b = y0 < y1 ? y1 : y0;
  const size_t at = batch.add();
  SkPoint *p = batch.positions.get() + at;
  p[0] = {l, t};
  p[1] = {r, t};
  p[2] = {r, b};
  p[3] = {l, b};
  const SkColor color = fill.getColor();
  SkColor *c = batch.colors.get() + at;
  c[0] = color;
  c[1] = color;
  c[2] = color;
  c[3] = color;
}

void ts_skia_stroke_rect(TsSkiaSurface *surface, double x, double y, double w, double h) {
  if (surface && surface->canvas) {
    surface->canvas->drawRect(SkRect::MakeXYWH(x, y, w, h), surface->stroke);
  }
}

void ts_skia_fill_circle(TsSkiaSurface *surface, double x, double y, double radius) {
  if (!surface || !surface->canvas) return;
  if (try_batch_circle(surface, x, y, radius)) return;
  if (surface->batch.open) ts_skia_settle(surface);
  surface->canvas->drawCircle(x, y, radius, surface->fill);
}

void ts_skia_fill_round_rect(TsSkiaSurface *surface, double x, double y, double w, double h,
    double radius) {
  if (surface && surface->canvas) {
    surface->canvas->drawRoundRect(SkRect::MakeXYWH(x, y, w, h), radius, radius, surface->fill);
  }
}

// ---- text ------------------------------------------------------------
//
// Shaped rather than mapped. `SkFont::unicharToGlyph` is a cmap read a code
// point, which has no ligatures, no kerning from the font's own tables, no
// Arabic joining forms, no Indic reordering and no bidirectional reordering,
// so Hebrew drew reversed. What replaces it is `SkShaper` over HarfBuzz with
// `SkUnicode` under it, which is also where font fallback comes from: the
// run iterator asks the font manager for a family that has each character
// rather than this file keeping a cache of its own.
//
// `docs/design/canvas.md` has where the ICU under that comes from, which is
// this program's own rather than a second copy in the shim.

/// The glyphs a shaped string came to, and how far it advanced.
///
/// One line: `fillText` does not wrap, so the width is unbounded and every
/// run lands on the same baseline. The pen carries across runs, which is
/// what makes a bidi-reordered string come out in visual order.
class BlobHandler final : public SkShaper::RunHandler {
public:
    void beginLine() override { fPen = {0, 0}; }
    void runInfo(const RunInfo &) override {}
    void commitRunInfo() override {}

    Buffer runBuffer(const RunInfo &info) override {
        const auto &run = fBuilder.allocRunPos(info.fFont, SkToInt(info.glyphCount));
        fClusters.resize(info.glyphCount);
        fRunStart = fGlyphs;
        fGlyphs += info.glyphCount;
        fPositions = run.points();
        fRunGlyphs = run.glyphs;
        fRunFont = info.fFont;
        fRunCount++;
        return {run.glyphs, run.points(), nullptr, fClusters.data(), fPen};
    }

    /// The pen moves by the run's advance, plus whatever the context asks to
    /// add between glyphs and after spaces.
    ///
    /// `letterSpacing` is the shaper's own `tracking`, which takes part in
    /// the shaping; `wordSpacing` is not something HarfBuzz knows about, so
    /// it is added here to every glyph whose cluster starts at a space.
    void commitRunBuffer(const RunInfo &info) override {
        if (fWordSpacing != 0 && fPositions && fText) {
            SkScalar shift = 0;
            for (size_t i = 0; i < info.glyphCount; i++) {
                fPositions[i].fX += shift;
                const uint32_t at = fClusters[i];
                if (at < fTextLength && fText[at] == ' ') shift += fWordSpacing;
            }
            fPen.fX += shift;
        }
        if (fRunCount == 1 && fRunGlyphs && fPositions && info.glyphCount > 0) {
            fSingleGlyphs.assign(fRunGlyphs, fRunGlyphs + info.glyphCount);
            fSinglePositions.assign(fPositions, fPositions + info.glyphCount);
        }
        fPen += info.fAdvance;
        (void)fRunStart;
    }

    void commitLine() override {}

    void setWordSpacing(SkScalar spacing, const char *text, size_t length) {
        fWordSpacing = spacing;
        fText = text;
        fTextLength = length;
    }

    sk_sp<SkTextBlob> blob() { return fBuilder.make(); }
    SkScalar advance() const { return fPen.fX; }
    bool isSingleRun() const { return fRunCount == 1 && !fSingleGlyphs.empty(); }
    const SkFont &singleFont() const { return fRunFont; }
    std::vector<SkGlyphID> takeSingleGlyphs() { return std::move(fSingleGlyphs); }
    std::vector<SkPoint> takeSinglePositions() { return std::move(fSinglePositions); }

private:
    SkTextBlobBuilder fBuilder;
    std::vector<uint32_t> fClusters;
    SkPoint fPen{0, 0};
    SkPoint *fPositions = nullptr;
    SkGlyphID *fRunGlyphs = nullptr;
    SkFont fRunFont;
    size_t fRunCount = 0;
    std::vector<SkGlyphID> fSingleGlyphs;
    std::vector<SkPoint> fSinglePositions;
    size_t fGlyphs = 0;
    size_t fRunStart = 0;
    SkScalar fWordSpacing = 0;
    const char *fText = nullptr;
    size_t fTextLength = 0;
};

/// The OpenType features the context's text properties come to.
///
/// `fontKerning: "none"` is `kern` off, and the caps values are the
/// features the CSS Fonts specification maps each of them to.
static void text_features(const TsSkiaSurface *s, std::vector<SkShaper::Feature> &out,
    size_t length) {
    const auto add = [&](const char *tag, uint32_t value) {
        out.push_back({SkSetFourByteTag(tag[0], tag[1], tag[2], tag[3]), value, 0, length});
    };
    if (!s->kerning) add("kern", 0);
    switch (s->variantCaps) {
        case 1: add("smcp", 1); break;                     // small-caps
        case 2: add("c2sc", 1); add("smcp", 1); break;     // all-small-caps
        case 3: add("pcap", 1); break;                     // petite-caps
        case 4: add("c2pc", 1); add("pcap", 1); break;     // all-petite-caps
        case 5: add("unic", 1); break;                     // unicase
        case 6: add("titl", 1); break;                     // titling-caps
        default: break;
    }
}

/// The string shaped, as a blob, advance, and single-run glyph vectors.
static TsSkiaContext::Shaped shape_uncached(TsSkiaSurface *s, const char *text, size_t length);

/// What shaping reads, as bytes: written into `out` (reusing its capacity) so
/// hot `fillText` cache hits never heap-allocate.
static void fill_shape_key(const TsSkiaSurface *s, const char *text, size_t length,
    std::string &out) {
  struct Settings {
    uint32_t face;
    SkScalar size, scaleX, skewX, letterSpacing, wordSpacing;
    int32_t direction, variantCaps;
    uint8_t kerning, edging, hinting, subpixel, linear, embolden;
  } settings;
  memset(&settings, 0, sizeof settings);
  const SkFont &font = s->font;
  settings.face = font.getTypeface() ? font.getTypeface()->uniqueID() : 0;
  settings.size = font.getSize();
  settings.scaleX = font.getScaleX();
  settings.skewX = font.getSkewX();
  settings.letterSpacing = s->letterSpacing;
  settings.wordSpacing = s->wordSpacing;
  settings.direction = s->direction;
  settings.variantCaps = s->variantCaps;
  settings.kerning = s->kerning;
  settings.edging = static_cast<uint8_t>(font.getEdging());
  settings.hinting = static_cast<uint8_t>(font.getHinting());
  settings.subpixel = font.isSubpixel();
  settings.linear = font.isLinearMetrics();
  settings.embolden = font.isEmbolden();
  out.clear();
  out.reserve(sizeof settings + s->lang.size() + 1 + length);
  out.append(reinterpret_cast<const char *>(&settings), sizeof settings);
  out.append(s->lang.c_str(), s->lang.size());
  out.push_back('\0');
  out.append(text, length);
}

/// The string shaped, from the surface's inline MRU or context's cache,
/// returning a borrowed entry pointer so cache hits do zero heap allocations
/// and zero atomic refcount traffic.
static const TsSkiaContext::Shaped *shape_text_entry(TsSkiaSurface *s, const char *text,
    size_t length) {
  TsSkiaContext *owner = s->owner;
  if (!owner || length == 0) return nullptr;
  if (s->mruShaped && s->mruGen == s->textStateGen && s->shapedEpoch == owner->shapedEpoch
      && s->mruLen == length && length <= sizeof(s->mruText)
      && memcmp(s->mruText, text, length) == 0) {
    return s->mruShaped;
  }
  std::string &key = owner->shapeKeyScratch;
  fill_shape_key(s, text, length, key);
  auto found = owner->shaped.find(key);
  if (found != owner->shaped.end()) {
    if (length <= sizeof(s->mruText)) {
      s->mruGen = s->textStateGen;
      s->shapedEpoch = owner->shapedEpoch;
      s->mruLen = length;
      memcpy(s->mruText, text, length);
      s->mruShaped = &found->second;
    }
    return &found->second;
  }
  auto before = owner->shapedBefore.find(key);
  TsSkiaContext::Shaped shaped;
  if (before != owner->shapedBefore.end()) {
    shaped = before->second;
  } else {
    shaped = shape_uncached(s, text, length);
  }
  if (owner->shaped.size() >= 2048) {
    owner->shapedBefore = std::move(owner->shaped);
    owner->shaped.clear();
    owner->shapedEpoch++;
  }
  auto [it, _] = owner->shaped.emplace(key, std::move(shaped));
  if (length <= sizeof(s->mruText)) {
    s->mruGen = s->textStateGen;
    s->shapedEpoch = owner->shapedEpoch;
    s->mruLen = length;
    memcpy(s->mruText, text, length);
    s->mruShaped = &it->second;
  }
  return &it->second;
}

static TsSkiaContext::Shaped shape_uncached(TsSkiaSurface *s, const char *text, size_t length) {
    TsSkiaContext::Shaped result;
    TsSkiaContext *owner = s->owner;
    if (!owner || !owner->shaper || length == 0) return result;

    std::unique_ptr<SkShaper::FontRunIterator> fonts =
        SkShaper::MakeFontMgrRunIterator(text, length, s->font, owner->fonts);
    if (!fonts) return result;
    const uint8_t level = s->direction == 1 ? 1 : 0;
    std::unique_ptr<SkShaper::BiDiRunIterator> bidi =
        owner->unicode ? SkShapers::unicode::BidiRunIterator(owner->unicode, text, length, level)
                       : SkShaper::MakeBiDiRunIterator(text, length, level);
    std::unique_ptr<SkShaper::ScriptRunIterator> script =
        SkShapers::HB::ScriptRunIterator(text, length);
    // `lang` is one language for the whole string where the program named
    // one, and the host's otherwise.
    std::unique_ptr<SkShaper::LanguageRunIterator> language;
    if (s->lang.isEmpty()) {
        language = SkShaper::MakeStdLanguageRunIterator(text, length);
    } else {
        language = std::make_unique<SkShaper::TrivialLanguageRunIterator>(s->lang.c_str(), length);
    }
    if (!bidi || !script || !language) return result;

    std::vector<SkShaper::Feature> features;
    text_features(s, features, length);

    SkShaper::Options options;
    options.width = std::numeric_limits<float>::max();
    // `letterSpacing` is a length and the shaper wants a fraction of the em,
    // which is what makes it scale with the font the way the standard says.
    const SkScalar size = s->font.getSize();
    options.tracking = size > 0 ? s->letterSpacing / size : 0;

    BlobHandler handler;
    handler.setWordSpacing(s->wordSpacing, text, length);
    owner->shaper->shape(SkSpan<const char>(text, length), *fonts, *bidi, *script, *language,
        SkSpan<const SkShaper::Feature>(features.data(), features.size()), options, &handler);
    result.advance = handler.advance();
    result.blob = handler.blob();
    if (handler.isSingleRun()) {
        result.singleRun = true;
        result.runFont = handler.singleFont();
        result.glyphs = handler.takeSingleGlyphs();
        result.positions = handler.takeSinglePositions();
    }
    return result;
}


/// Where the string sits relative to the point, which the standard keeps on
/// the context as `textAlign` and `textBaseline` and Skia keeps nowhere.
///
/// `start` and `end` follow `direction`, which is what makes a right to left
/// paragraph align the way the standard says rather than the way a
/// left to right one does.
static const SkFontMetrics &metrics_of(TsSkiaSurface *s) {
    if (!s->fontMetricsValid) {
        s->font.getMetrics(&s->cachedFontMetrics);
        s->fontMetricsValid = true;
    }
    return s->cachedFontMetrics;
}

static void place_text(TsSkiaSurface *s, SkScalar width, double *x, double *y) {
    int align = s->textAlign;
    if (align == 3) align = s->direction == 1 ? 1 : 0;   // start
    if (align == 4) align = s->direction == 1 ? 0 : 1;   // end
    switch (align) {
        case 1: *x -= width; break;      // right
        case 2: *x -= width / 2; break;  // centre
        default: break;                  // left
    }
    if (s->textBaseline == 3) return;    // alphabetic (default): no font metrics needed
    const SkFontMetrics &metrics = metrics_of(s);
    switch (s->textBaseline) {
        case 0: *y -= metrics.fAscent; break;                           // top
        case 1: *y -= (metrics.fAscent + metrics.fDescent) / 2; break;  // middle
        case 2: *y -= metrics.fDescent; break;                          // bottom
        case 4: *y -= 0.8 * metrics.fAscent; break;                     // hanging
        case 5: *y -= metrics.fDescent; break;                          // ideographic
        default: break;                                                 // alphabetic
    }
}

/// `maxWidth` is NaN where the program gave none. A string wider than it is
/// squeezed horizontally about the point it is placed at, which is what the
/// standard asks for where a narrower face is not to hand; a `maxWidth` that
/// is not positive draws nothing at all.
static void draw_text(TsSkiaSurface *s, const char *text, size_t length, double x, double y,
    double maxWidth, const SkPaint &paint, bool canBatch) {
    if (!std::isnan(maxWidth) && !(maxWidth > 0)) return;
    if (s->batch.open) ts_skia_settle(s);
    const TsSkiaContext::Shaped *shaped = shape_text_entry(s, text, length);
    if (!shaped || !shaped->blob) return;
    const SkScalar advance = shaped->advance;
    if (!std::isnan(maxWidth) && advance > maxWidth) {
        if (s->textBatch.open) settle_text_batch(s);
        double left = 0, top = y;
        place_text(s, static_cast<SkScalar>(maxWidth), &left, &top);
        SkAutoCanvasRestore restore(s->canvas, true);
        s->canvas->translate(static_cast<SkScalar>(x + left), static_cast<SkScalar>(top));
        s->canvas->scale(static_cast<SkScalar>(maxWidth / advance), 1);
        s->canvas->drawTextBlob(shaped->blob.get(), 0, 0, paint);
        return;
    }
    place_text(s, advance, &x, &y);
    if (canBatch && shaped->singleRun && s->owner && !s->hasImageFilter && !s->fillPaint
        && s->batchableBlend && !s->fill.getMaskFilter() && !s->fill.getColorFilter()) {
        auto &tb = s->textBatch;
        if (tb.open && tb.font != shaped->runFont) settle_text_batch(s);
        const float fx = static_cast<float>(x), fy = static_cast<float>(y);
        if (!tb.open) {
            tb.open = true;
            tb.count = 1;
            tb.font = shaped->runFont;
            tb.firstBlob = shaped->blob;
            tb.firstX = fx;
            tb.firstY = fy;
            tb.glyphs.clear();
            tb.positions.clear();
            s->owner->batched.push_back(s);
        } else {
            tb.count++;
        }
        const size_t n = shaped->glyphs.size();
        const size_t oldSize = tb.glyphs.size();
        tb.glyphs.resize(oldSize + n);
        tb.positions.resize(oldSize + n);
        memcpy(tb.glyphs.data() + oldSize, shaped->glyphs.data(), n * sizeof(SkGlyphID));
        const SkPoint *srcPos = shaped->positions.data();
        SkPoint *dstPos = tb.positions.data() + oldSize;
        for (size_t i = 0; i < n; i++) {
            dstPos[i] = {srcPos[i].fX + fx, srcPos[i].fY + fy};
        }
        return;
    }
    if (s->textBatch.open) settle_text_batch(s);
    s->canvas->drawTextBlob(shaped->blob.get(), static_cast<SkScalar>(x), static_cast<SkScalar>(y), paint);
}

void ts_skia_fill_text(TsSkiaSurface *surface, const char *text, size_t length,
    double x, double y, double maxWidth) {
  if (!surface || !surface->canvas) return;
  draw_text(surface, text, length, x, y, maxWidth, surface->fill, true);
}

void ts_skia_stroke_text(TsSkiaSurface *surface, const char *text, size_t length,
    double x, double y, double maxWidth) {
  if (!surface || !surface->canvas) return;
  draw_text(surface, text, length, x, y, maxWidth, surface->stroke, false);
}

/// The metrics `TextMetrics` carries, written into the caller's array in the
/// order the standard lists them: one call rather than twelve.
///
/// Every one is a distance from the point `fillText` would be given, so each
/// depends on `textAlign` and `textBaseline` the way the standard says: the
/// placement `fillText` applies is worked out once at the origin and every
/// edge is measured from there. The em box is the ascent and descent scaled
/// to add up to the font's size, and the hanging baseline sits at eighty per
/// cent of the ascent, which are the readings Chromium takes for a face whose
/// tables carry neither.
void ts_skia_text_metrics(TsSkiaSurface *surface, const char *text, size_t length,
    double *out) {
  if (!surface || !out) return;
  const TsSkiaContext::Shaped *shaped = shape_text_entry(surface, text, length);
  const SkScalar advance = shaped ? shaped->advance : 0;
  const SkTextBlob *blob = shaped ? shaped->blob.get() : nullptr;
  const SkRect bounds = blob ? blob->bounds() : SkRect::MakeEmpty();
  const SkFontMetrics &metrics = metrics_of(surface);
  double dx = 0, dy = 0;
  place_text(surface, advance, &dx, &dy);
  // `dy` moved the alphabetic baseline to where the chosen one is, so in the
  // alphabetic frame the chosen baseline sits at `-dy`, y growing down.
  const double base = -dy;
  const double ascent = metrics.fAscent, descent = metrics.fDescent;
  const double em = surface->font.getSize();
  const double span = descent - ascent;
  const double emAscent = span > 0 ? -ascent * em / span : em;
  out[0] = advance;
  out[1] = -(bounds.fLeft + dx);          // actualBoundingBoxLeft
  out[2] = bounds.fRight + dx;            // actualBoundingBoxRight
  out[3] = base - ascent;                 // fontBoundingBoxAscent
  out[4] = descent - base;                // fontBoundingBoxDescent
  out[5] = base - bounds.fTop;            // actualBoundingBoxAscent
  out[6] = bounds.fBottom - base;         // actualBoundingBoxDescent
  out[7] = base + emAscent;               // emHeightAscent
  out[8] = (em - emAscent) - base;        // emHeightDescent
  out[9] = base - 0.8 * ascent;           // hangingBaseline
  out[10] = base;                         // alphabeticBaseline
  out[11] = base - descent;               // ideographicBaseline
}

double ts_skia_measure_text(TsSkiaSurface *surface, const char *text, size_t length) {
  if (!surface) return 0;
  const TsSkiaContext::Shaped *shaped = shape_text_entry(surface, text, length);
  return shaped ? shaped->advance : 0;
}

/// The rest of what the standard keeps about text, as one crossing: a page
/// sets these far more often than it draws, and six calls would be six.
void ts_skia_set_text_style(TsSkiaSurface *s, double letterSpacing, double wordSpacing,
    int32_t direction, int32_t kerning, int32_t variantCaps, int32_t rendering) {
  if (!s) return;
  s->letterSpacing = static_cast<float>(letterSpacing);
  s->wordSpacing = static_cast<float>(wordSpacing);
  s->direction = direction;
  s->kerning = kerning != 0;
  s->variantCaps = variantCaps;
  // `textRendering`, which is the only one of these the font carries rather
  // than the shaper: what the standard asks for is a hint about what to
  // trade, and hinting and linear metrics are what there is to trade.
  switch (rendering) {
    case 1:  // optimizeSpeed
      s->font.setHinting(SkFontHinting::kNone);
      s->font.setEdging(SkFont::Edging::kAlias);
      s->font.setSubpixel(false);
      s->font.setLinearMetrics(false);
      break;
    case 2:  // optimizeLegibility
      s->font.setHinting(SkFontHinting::kFull);
      s->font.setEdging(SkFont::Edging::kAntiAlias);
      s->font.setSubpixel(true);
      s->font.setLinearMetrics(false);
      break;
    case 3:  // geometricPrecision
      s->font.setHinting(SkFontHinting::kNone);
      s->font.setEdging(SkFont::Edging::kAntiAlias);
      s->font.setSubpixel(true);
      s->font.setLinearMetrics(true);
      break;
    default:  // auto
      s->font.setHinting(SkFontHinting::kNormal);
      s->font.setEdging(SkFont::Edging::kAntiAlias);
      s->font.setSubpixel(true);
      s->font.setLinearMetrics(false);
      break;
  }
  s->fontMetricsValid = false;
  s->textStateGen++;
}

/// `lang`, which the shaper reads to pick between a script's variants.
void ts_skia_set_lang(TsSkiaSurface *s, const char *tag, size_t length) {
  if (s) {
    s->lang = SkString(tag, length);
    s->textStateGen++;
  }
}

static inline void update_ctm_flags(TsSkiaSurface *s) {
  s->ctmAxisAligned = (s->ctm[1] == 0.0f && s->ctm[2] == 0.0f);
  s->ctmIdentity = s->ctmAxisAligned && s->ctm[0] == 1.0f && s->ctm[3] == 1.0f
      && s->ctm[4] == 0.0f && s->ctm[5] == 0.0f;
}

static inline void concat_ctm(TsSkiaSurface *s, float a, float b, float c, float d, float e, float f) {
  const float oa = s->ctm[0], ob = s->ctm[1], oc = s->ctm[2], od = s->ctm[3], oe = s->ctm[4], of = s->ctm[5];
  s->ctm[0] = oa * a + oc * b;
  s->ctm[1] = ob * a + od * b;
  s->ctm[2] = oa * c + oc * d;
  s->ctm[3] = ob * c + od * d;
  s->ctm[4] = oa * e + oc * f + oe;
  s->ctm[5] = ob * e + od * f + of;
  update_ctm_flags(s);
}

void ts_skia_save(TsSkiaSurface *surface) {
  if (surface && surface->canvas) {
    if (surface->textBatch.open) settle_text_batch(surface);
    TsSkiaSurface::SavedFrame frame;
    frame.clipDepth = surface->clipDepth;
    memcpy(frame.ctm, surface->ctm, sizeof frame.ctm);
    frame.ctmIdentity = surface->ctmIdentity;
    frame.ctmAxisAligned = surface->ctmAxisAligned;
    surface->savedFrames.push_back(frame);
    surface->canvas->save();
  }
}

void ts_skia_restore(TsSkiaSurface *surface) {
  if (surface && surface->canvas) {
    if (surface->textBatch.open) settle_text_batch(surface);
    if (!surface->savedFrames.empty()) {
      const TsSkiaSurface::SavedFrame prev = surface->savedFrames.back();
      surface->savedFrames.pop_back();
      if (prev.clipDepth != surface->clipDepth) {
        ts_skia_settle(surface);
        surface->clipDepth = prev.clipDepth;
      }
      memcpy(surface->ctm, prev.ctm, sizeof surface->ctm);
      surface->ctmIdentity = prev.ctmIdentity;
      surface->ctmAxisAligned = prev.ctmAxisAligned;
    }
    surface->canvas->restore();
  }
}

void ts_skia_translate(TsSkiaSurface *surface, double x, double y) {
  if (surface && surface->canvas) {
    if (surface->textBatch.open) settle_text_batch(surface);
    const float fx = static_cast<float>(x), fy = static_cast<float>(y);
    surface->ctm[4] += surface->ctm[0] * fx + surface->ctm[2] * fy;
    surface->ctm[5] += surface->ctm[1] * fx + surface->ctm[3] * fy;
    update_ctm_flags(surface);
    surface->canvas->translate(fx, fy);
  }
}

void ts_skia_rotate(TsSkiaSurface *surface, double radians) {
  if (surface && surface->canvas) {
    if (surface->textBatch.open) settle_text_batch(surface);
    const float c = static_cast<float>(std::cos(radians));
    const float si = static_cast<float>(std::sin(radians));
    concat_ctm(surface, c, si, -si, c, 0.0f, 0.0f);
    surface->canvas->rotate(radians * 180.0 / 3.14159265358979323846);
  }
}

void ts_skia_scale(TsSkiaSurface *surface, double x, double y) {
  if (surface && surface->canvas) {
    if (surface->textBatch.open) settle_text_batch(surface);
    const float fx = static_cast<float>(x), fy = static_cast<float>(y);
    surface->ctm[0] *= fx;
    surface->ctm[1] *= fx;
    surface->ctm[2] *= fy;
    surface->ctm[3] *= fy;
    update_ctm_flags(surface);
    surface->canvas->scale(fx, fy);
  }
}

// ---- paths -----------------------------------------------------------
//
// The standard's path is a cursor a program adds to and then fills or
// strokes, which is `SkPathBuilder` exactly. A `Path2D` is one of these on
// its own and every member below takes whichever the caller named: passing
// null means the context's own.

static void arc_into(SkPathBuilder *builder, double x, double y, double rx, double ry,
    double rotation, double start, double end, bool counter);

static void materialize_fast_path(TsSkiaSurface *surface) {
  if (!surface) return;
  if (surface->fastPath == TsSkiaSurface::FastPath::Circle) {
    surface->fastPath = TsSkiaSurface::FastPath::Materialised;
    arc_into(&surface->path, surface->fastX, surface->fastY, surface->fastR, surface->fastR,
        0, surface->fastStart, surface->fastEnd, surface->fastCounter);
  } else {
    surface->fastPath = TsSkiaSurface::FastPath::Materialised;
  }
}

static SkPathBuilder *builder_of(TsSkiaSurface *surface, TsSkiaPath *path) {
  if (path) return &path->builder;
  if (!surface) return nullptr;
  materialize_fast_path(surface);
  return &surface->path;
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
  if (surface) {
    if (surface->fastPath == TsSkiaSurface::FastPath::Materialised) {
      surface->path.reset();
    }
    surface->fastPath = TsSkiaSurface::FastPath::Empty;
  }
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
  if (!p && s && s->fastPath == TsSkiaSurface::FastPath::Empty && radius > 0
      && std::isfinite(x) && std::isfinite(y) && std::isfinite(radius)
      && std::isfinite(start) && std::isfinite(end)) {
    const double sweep = counter ? (start - end) : (end - start);
    if (sweep >= 2 * M_PI - 1e-6) {
      s->fastPath = TsSkiaSurface::FastPath::Circle;
      s->fastX = x;
      s->fastY = y;
      s->fastR = radius;
      s->fastStart = start;
      s->fastEnd = end;
      s->fastCounter = counter != 0;
      return;
    }
  }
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

/// `roundRect`, with the four corners' radii as the standard resolves them:
/// eight numbers, an x and a y a corner, from the upper left clockwise.
///
/// A negative width or height mirrors the rectangle, and the corners go with
/// it: the radius the program gave the upper left belongs to whichever corner
/// is drawn there. Radii that overlap are scaled down together, which is
/// `SkRRect`'s rule and the standard's both. The subpath the rectangle leaves
/// behind starts at `(x, y)`, which is where the next `lineTo` goes from.
void ts_skia_path_round_rect(TsSkiaSurface *s, TsSkiaPath *p, double x, double y,
    double w, double h, const double *radii) {
  SkPathBuilder *b = builder_of(s, p);
  if (!b || !radii) return;
  if (!std::isfinite(x) || !std::isfinite(y) || !std::isfinite(w) || !std::isfinite(h)) return;
  SkVector corners[4];
  for (int i = 0; i < 4; i++) {
    corners[i] = SkVector::Make(static_cast<SkScalar>(radii[i * 2]),
        static_cast<SkScalar>(radii[i * 2 + 1]));
  }
  if (w < 0) {
    std::swap(corners[0], corners[1]);
    std::swap(corners[2], corners[3]);
  }
  if (h < 0) {
    std::swap(corners[0], corners[3]);
    std::swap(corners[1], corners[2]);
  }
  SkRRect rrect;
  rrect.setRectRadii(SkRect::MakeXYWH(x, y, w, h).makeSorted(), corners);
  b->addRRect(rrect);
  b->moveTo(static_cast<SkScalar>(x), static_cast<SkScalar>(y));
}

void ts_skia_close_path(TsSkiaSurface *s, TsSkiaPath *p) {
  SkPathBuilder *b = builder_of(s, p);
  if (b && !b->isEmpty()) b->close();
}

/// `addPath`, under the matrix the program gave with it, which is six
/// numbers in the standard's order and the identity where it gave none.
void ts_skia_add_path(TsSkiaSurface *s, TsSkiaPath *p, TsSkiaPath *other, const double *m) {
  SkPathBuilder *b = builder_of(s, p);
  if (!b || !other) return;
  SkPath path = other->builder.snapshot();
  if (m) {
    for (int i = 0; i < 6; i++) if (!std::isfinite(m[i])) return;
    path = path.makeTransform(SkMatrix::MakeAll(
        static_cast<SkScalar>(m[0]), static_cast<SkScalar>(m[2]), static_cast<SkScalar>(m[4]),
        static_cast<SkScalar>(m[1]), static_cast<SkScalar>(m[3]), static_cast<SkScalar>(m[5]),
        0, 0, 1));
  }
  b->addPath(path);
}

/// `new Path2D(d)`, from SVG path data. What the standard asks of a string
/// with an error in it is the path up to the error; Skia's parser gives the
/// whole path or none, so a string it refuses is an empty path, which is
/// what a string that fails at its first command comes to as well.
TsSkiaPath *ts_skia_path_from_svg(const char *text, size_t length) {
  TsSkiaPath *out = new TsSkiaPath();
  std::string source(text ? text : "", length);
  if (std::optional<SkPath> parsed = SkParsePath::FromSVGString(source.c_str())) {
    out->builder = SkPathBuilder(*parsed);
  }
  return out;
}

/// `new Path2D(other)`, which is a copy: the two go on separately.
TsSkiaPath *ts_skia_path_copy(TsSkiaPath *other) {
  TsSkiaPath *out = new TsSkiaPath();
  if (other) out->builder = SkPathBuilder(other->builder.snapshot());
  return out;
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
  if (!s || !s->canvas) return;
  if (!p && s->fastPath == TsSkiaSurface::FastPath::Circle) {
    if (try_batch_circle(s, s->fastX, s->fastY, s->fastR)) return;
    if (s->batch.open) ts_skia_settle(s);
    s->canvas->drawCircle(static_cast<SkScalar>(s->fastX), static_cast<SkScalar>(s->fastY),
        static_cast<SkScalar>(s->fastR), s->fill);
    return;
  }
  if (s->batch.open) ts_skia_settle(s);
  s->canvas->drawPath(drawable(s, p, evenOdd), s->fill);
}

void ts_skia_stroke_path(TsSkiaSurface *s, TsSkiaPath *p) {
  if (!s || !s->canvas) return;
  if (!p && s->fastPath == TsSkiaSurface::FastPath::Circle && !s->stroke.getPathEffect()) {
    s->canvas->drawCircle(static_cast<SkScalar>(s->fastX), static_cast<SkScalar>(s->fastY),
        static_cast<SkScalar>(s->fastR), s->stroke);
    return;
  }
  s->canvas->drawPath(drawable(s, p, 0), s->stroke);
}

void ts_skia_clip_path(TsSkiaSurface *s, TsSkiaPath *p, int32_t evenOdd) {
  if (s && s->canvas) {
    s->clipDepth++;
    s->canvas->clipPath(drawable(s, p, evenOdd), true);
  }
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

// ---- the transform ---------------------------------------------------
//
// Canvas names the six numbers of a 2D affine in column order, `a` to `f`,
// and Skia's `SkMatrix` is the same six in a different arrangement. The
// translation between the two lives here so that no caller has to know it.

static SkMatrix matrix_of(double a, double b, double c, double d, double e, double f) {
  return SkMatrix::MakeAll(
      static_cast<SkScalar>(a), static_cast<SkScalar>(c), static_cast<SkScalar>(e),
      static_cast<SkScalar>(b), static_cast<SkScalar>(d), static_cast<SkScalar>(f),
      0, 0, 1);
}

void ts_skia_transform(TsSkiaSurface *s, double a, double b, double c, double d,
    double e, double f) {
  if (s && s->canvas) {
    if (s->textBatch.open) settle_text_batch(s);
    concat_ctm(s, static_cast<float>(a), static_cast<float>(b), static_cast<float>(c),
        static_cast<float>(d), static_cast<float>(e), static_cast<float>(f));
    s->canvas->concat(matrix_of(a, b, c, d, e, f));
  }
}

void ts_skia_set_transform(TsSkiaSurface *s, double a, double b, double c, double d,
    double e, double f) {
  if (!s || !s->canvas) return;
  if (s->textBatch.open) settle_text_batch(s);
  s->ctm[0] = static_cast<float>(a); s->ctm[1] = static_cast<float>(b);
  s->ctm[2] = static_cast<float>(c); s->ctm[3] = static_cast<float>(d);
  s->ctm[4] = static_cast<float>(e); s->ctm[5] = static_cast<float>(f);
  update_ctm_flags(s);
  s->canvas->resetMatrix();
  s->canvas->concat(matrix_of(a, b, c, d, e, f));
}

void ts_skia_reset_transform(TsSkiaSurface *s) {
  if (s && s->canvas) {
    if (s->textBatch.open) settle_text_batch(s);
    s->ctm[0] = 1; s->ctm[1] = 0; s->ctm[2] = 0; s->ctm[3] = 1; s->ctm[4] = 0; s->ctm[5] = 0;
    s->ctmIdentity = true;
    s->ctmAxisAligned = true;
    s->canvas->resetMatrix();
  }
}

/// The current transform, in the order `DOMMatrix` reads it.
void ts_skia_get_transform(TsSkiaSurface *s, double *out) {
  if (!s || !s->canvas || !out) return;
  const SkMatrix m = s->canvas->getTotalMatrix();
  out[0] = m.getScaleX();
  out[1] = m.getSkewY();
  out[2] = m.getSkewX();
  out[3] = m.getScaleY();
  out[4] = m.getTranslateX();
  out[5] = m.getTranslateY();
}

// ---- dashes, compositing and shadows ---------------------------------

/// The dash pattern, which the standard keeps on the context and Skia keeps
/// on the paint. An empty list is a solid line, which is a null effect
/// rather than an effect with nothing in it.
///
/// The caller has already made the count even, because `getLineDash` has to
/// answer the doubled list the standard says it answers.
void ts_skia_set_line_dash(TsSkiaSurface *s, const double *segments, size_t count,
    double offset) {
  if (!s) return;
  if (!segments || count < 2) {
    s->stroke.setPathEffect(nullptr);
    return;
  }
  std::vector<SkScalar> intervals(count);
  for (size_t i = 0; i < count; i++) intervals[i] = static_cast<SkScalar>(segments[i]);
  s->stroke.setPathEffect(SkDashPathEffect::Make(
      SkSpan<const SkScalar>(intervals.data(), intervals.size()),
      static_cast<SkScalar>(offset)));
}

/// `globalCompositeOperation`, which is a blend mode with two names.
///
/// The caller passes the index of the standard's own list, so the mapping
/// from a name to a mode is written once, in the enumeration below and in
/// the table beside it in TypeScript.
static const SkBlendMode COMPOSITE[] = {
  SkBlendMode::kSrcOver, SkBlendMode::kSrcIn, SkBlendMode::kSrcOut,
  SkBlendMode::kSrcATop, SkBlendMode::kDstOver, SkBlendMode::kDstIn,
  SkBlendMode::kDstOut, SkBlendMode::kDstATop, SkBlendMode::kPlus,
  SkBlendMode::kSrc, SkBlendMode::kXor, SkBlendMode::kMultiply,
  SkBlendMode::kScreen, SkBlendMode::kOverlay, SkBlendMode::kDarken,
  SkBlendMode::kLighten, SkBlendMode::kColorDodge, SkBlendMode::kColorBurn,
  SkBlendMode::kHardLight, SkBlendMode::kSoftLight, SkBlendMode::kDifference,
  SkBlendMode::kExclusion, SkBlendMode::kHue, SkBlendMode::kSaturation,
  SkBlendMode::kColor, SkBlendMode::kLuminosity,
};

void ts_skia_set_composite(TsSkiaSurface *s, int32_t mode) {
  if (!s) return;
  const size_t count = sizeof COMPOSITE / sizeof COMPOSITE[0];
  const SkBlendMode blend = (mode >= 0 && static_cast<size_t>(mode) < count)
      ? COMPOSITE[mode] : SkBlendMode::kSrcOver;
  s->fill.setBlendMode(blend);
  s->stroke.setBlendMode(blend);
  s->batchableBlend = ordered_blend(blend);
  s->circleBatchBlend = (blend == SkBlendMode::kSrcOver || blend == SkBlendMode::kPlus
      || blend == SkBlendMode::kDstOver);
}

/// The drop shadow both paints carry.
///
/// `shadowBlur` is a diameter in the standard's terms and Skia wants the
/// Gaussian's own deviation, which is half of it. A shadow with no colour
/// and no offset and no blur is no filter at all rather than a filter that
/// draws nothing, because the filter costs an offscreen pass either way.
static void apply_shadow(TsSkiaSurface *s) {
  const bool none = SkColorGetA(s->shadowColour) == 0
      || (s->shadowBlur == 0 && s->shadowX == 0 && s->shadowY == 0);
  // `filter` runs first and the shadow is cast from what it produced, which
  // is the order the standard describes and the order the two compose in.
  sk_sp<SkImageFilter> chain = s->filter;
  if (!none) {
    const SkScalar sigma = s->shadowBlur / 2;
    chain = SkImageFilters::DropShadow(
        s->shadowX, s->shadowY, sigma, sigma, s->shadowColour, std::move(chain));
  }
  s->hasImageFilter = (chain != nullptr);
  s->fill.setImageFilter(chain);
  s->stroke.setImageFilter(chain);
}

// ---- `filter` --------------------------------------------------------
//
// The CSS filter functions, parsed on the TypeScript side into five numbers
// each and built into a chain here: a function is a kind and up to four
// arguments, and a chain of them is one `SkImageFilter` wrapping the next.
// Parsing a string here would put the CSS grammar in C++ for no reason; what
// crosses is numbers, which is what crosses for a colour too.

/// The colour matrices the filter functions come to, each written as the
/// standard writes it: `filter-effects-1` gives the twenty numbers and the
/// interpolation between identity and full effect.
static sk_sp<SkColorFilter> colour_function(int kind, float amount) {
  float m[20] = {
    1, 0, 0, 0, 0,
    0, 1, 0, 0, 0,
    0, 0, 1, 0, 0,
    0, 0, 0, 1, 0,
  };
  const float a = amount;
  switch (kind) {
    case 1: {  // brightness
      m[0] = m[6] = m[12] = a;
      break;
    }
    case 2: {  // contrast
      const float intercept = -(0.5f * a) + 0.5f;
      m[0] = m[6] = m[12] = a;
      m[4] = m[9] = m[14] = intercept;
      break;
    }
    case 4: {  // grayscale, which is the luminance matrix mixed in by `a`
      const float k = 1 - a;
      m[0] = 0.2126f + 0.7874f * k; m[1] = 0.7152f - 0.7152f * k; m[2] = 0.0722f - 0.0722f * k;
      m[5] = 0.2126f - 0.2126f * k; m[6] = 0.7152f + 0.2848f * k; m[7] = 0.0722f - 0.0722f * k;
      m[10] = 0.2126f - 0.2126f * k; m[11] = 0.7152f - 0.7152f * k; m[12] = 0.0722f + 0.9278f * k;
      break;
    }
    case 5: {  // hue-rotate, `a` in radians
      const float c = std::cos(a), s = std::sin(a);
      m[0] = 0.213f + c * 0.787f - s * 0.213f;
      m[1] = 0.715f - c * 0.715f - s * 0.715f;
      m[2] = 0.072f - c * 0.072f + s * 0.928f;
      m[5] = 0.213f - c * 0.213f + s * 0.143f;
      m[6] = 0.715f + c * 0.285f + s * 0.140f;
      m[7] = 0.072f - c * 0.072f - s * 0.283f;
      m[10] = 0.213f - c * 0.213f - s * 0.787f;
      m[11] = 0.715f - c * 0.715f + s * 0.715f;
      m[12] = 0.072f + c * 0.928f + s * 0.072f;
      break;
    }
    case 6: {  // invert
      m[0] = m[6] = m[12] = 1 - 2 * a;
      m[4] = m[9] = m[14] = a;
      break;
    }
    case 7: {  // opacity
      m[18] = a;
      break;
    }
    case 8: {  // saturate
      SkColorMatrix saturation;
      saturation.setSaturation(a);
      return SkColorFilters::Matrix(saturation);
    }
    case 9: {  // sepia
      const float k = 1 - a;
      m[0] = 0.393f + 0.607f * k; m[1] = 0.769f - 0.769f * k; m[2] = 0.189f - 0.189f * k;
      m[5] = 0.349f - 0.349f * k; m[6] = 0.686f + 0.314f * k; m[7] = 0.168f - 0.168f * k;
      m[10] = 0.272f - 0.272f * k; m[11] = 0.534f - 0.534f * k; m[12] = 0.131f + 0.869f * k;
      break;
    }
    default:
      return nullptr;
  }
  return SkColorFilters::Matrix(m);
}

/// The chain `filter` came to, five numbers a function: the kind and up to
/// four arguments. An empty list is no filter, which is `none`.
void ts_skia_set_filter(TsSkiaSurface *s, const double *functions, size_t count) {
  if (!s) return;
  sk_sp<SkImageFilter> chain;
  for (size_t i = 0; i + 4 < count; i += 5) {
    const int kind = static_cast<int>(functions[i]);
    const float a = static_cast<float>(functions[i + 1]);
    if (kind == 0) {
      chain = SkImageFilters::Blur(a, a, std::move(chain));
    } else if (kind == 3) {
      chain = SkImageFilters::DropShadow(a, static_cast<float>(functions[i + 2]),
          static_cast<float>(functions[i + 3]), static_cast<float>(functions[i + 3]),
          static_cast<uint32_t>(functions[i + 4]), std::move(chain));
    } else if (sk_sp<SkColorFilter> colour = colour_function(kind, a)) {
      chain = SkImageFilters::ColorFilter(std::move(colour), std::move(chain));
    }
  }
  s->filter = std::move(chain);
  apply_shadow(s);
}

void ts_skia_set_shadow(TsSkiaSurface *s, uint32_t colour, double blur, double x, double y) {
  if (!s) return;
  s->shadowColour = colour;
  s->shadowBlur = static_cast<float>(blur < 0 ? 0 : blur);
  s->shadowX = static_cast<float>(x);
  s->shadowY = static_cast<float>(y);
  apply_shadow(s);
}

/// `reset()`: the drawing state, the path and the pixels, all as they were.
void ts_skia_reset(TsSkiaSurface *s) {
  if (!s || !s->canvas) return;
  ts_skia_settle(s);
  s->canvas->restoreToCount(1);
  s->canvas->resetMatrix();
  s->canvas->clear(SK_ColorTRANSPARENT);
  s->clipDepth = 0;
  s->savedFrames.clear();
  s->ctm[0] = 1; s->ctm[1] = 0; s->ctm[2] = 0; s->ctm[3] = 1; s->ctm[4] = 0; s->ctm[5] = 0;
  s->ctmIdentity = true;
  s->ctmAxisAligned = true;
  s->spriteColor = SK_ColorWHITE;
  s->batchableBlend = true;
  s->circleBatchBlend = true;
  s->hasImageFilter = false;
  s->fontMetricsValid = false;
  s->textStateGen++;
  s->path.reset();
  s->fastPath = TsSkiaSurface::FastPath::Empty;
  s->fill = SkPaint();
  s->stroke = SkPaint();
  s->fillPaint = nullptr;
  s->strokePaint = nullptr;
  s->sampling = SkSamplingOptions(SkFilterMode::kLinear, SkMipmapMode::kNone);
  s->stroke.setStyle(SkPaint::kStroke_Style);
  s->fill.setAntiAlias(true);
  s->stroke.setAntiAlias(true);
  s->fillColour = 0xff000000;
  s->strokeColour = 0xff000000;
  s->shadowColour = 0;
  s->shadowBlur = s->shadowX = s->shadowY = 0;
  s->filter = nullptr;
  s->alpha = 1;
  s->textAlign = 0;
  s->textBaseline = 3;
  apply_alpha(s);
}

// ---- gradients and patterns ------------------------------------------

TsSkiaPaint *ts_skia_paint_gradient(int32_t kind, const double *geometry, size_t count) {
  TsSkiaPaint *paint = new TsSkiaPaint();
  paint->kind = kind;
  for (size_t i = 0; i < count && i < 6; i++) paint->geometry[i] = geometry[i];
  return paint;
}

TsSkiaPaint *ts_skia_paint_pattern(TsSkiaImage *image, int32_t repeat) {
  if (!image || !image->image) return nullptr;
  TsSkiaPaint *paint = new TsSkiaPaint();
  paint->kind = 3;
  paint->source.image = image->image;
  paint->source.owner = image->owner;
  // The standard's four repetitions, as two tile modes: `repeat-x` tiles
  // across and clamps down, and `no-repeat` clamps both ways.
  paint->tileX = (repeat == 2 || repeat == 3) ? SkTileMode::kDecal : SkTileMode::kRepeat;
  paint->tileY = (repeat == 1 || repeat == 3) ? SkTileMode::kDecal : SkTileMode::kRepeat;
  return paint;
}

void ts_skia_paint_free(TsSkiaPaint *paint) {
  delete paint;
}

void ts_skia_paint_transform(TsSkiaPaint *paint, const double *m) {
  if (!paint || !m) return;
  for (int i = 0; i < 6; i++) if (!std::isfinite(m[i])) return;
  paint->local = SkMatrix::MakeAll(
      static_cast<SkScalar>(m[0]), static_cast<SkScalar>(m[2]), static_cast<SkScalar>(m[4]),
      static_cast<SkScalar>(m[1]), static_cast<SkScalar>(m[3]), static_cast<SkScalar>(m[5]),
      0, 0, 1);
  paint->built = nullptr;
}

void ts_skia_paint_stop(TsSkiaPaint *paint, double offset, uint32_t colour) {
  if (!paint) return;
  const float at = static_cast<float>(offset < 0 ? 0 : (offset > 1 ? 1 : offset));
  // The standard keeps the stops sorted by offset, and ties keep the order
  // they were added in, which is what the upper bound below gives.
  size_t at_index = paint->stops.size();
  while (at_index > 0 && paint->stops[at_index - 1] > at) at_index--;
  paint->stops.insert(paint->stops.begin() + at_index, at);
  paint->colours.insert(paint->colours.begin() + at_index, SkColor4f::FromColor(colour));
  paint->built = nullptr;
}

/// The shader a paint comes to, built on first use and kept until a stop
/// moves. A gradient with no stops paints nothing, which is the standard's
/// answer too.
static bool read_back(TsSkiaContext *context, const SkImage *image, const SkSurface *surface,
    const SkImageInfo &info, const SkIRect &rect, void *out, size_t rowBytes);

/// The image's pixels in memory: the image itself where it is raster, and
/// otherwise read back from its device once and kept.
static sk_sp<SkImage> raster_of(TsSkiaImage *image) {
  if (!image || !image->image) return nullptr;
  if (!image->image->isTextureBacked()) return image->image;
  if (image->raster) return image->raster;
  if (!image->owner) return nullptr;
  const SkImageInfo info = SkImageInfo::Make(image->image->width(), image->image->height(),
      kRGBA_8888_SkColorType, kPremul_SkAlphaType, SkColorSpace::MakeSRGB());
  SkBitmap bitmap;
  if (!bitmap.tryAllocPixels(info)) return nullptr;
  if (!read_back(image->owner, image->image.get(), nullptr, info, info.bounds(), bitmap.getPixels(),
          bitmap.rowBytes())) {
    return nullptr;
  }
  bitmap.setImmutable();
  image->raster = bitmap.asImage();
  return image->raster;
}

/// The image as a canvas drawing through `context` can use it, or in memory
/// where `context` is null.
///
/// On the device that made it, the image is used as it is. Anywhere else it
/// goes through memory once, and is uploaded to the device drawing it once:
/// a raster image handed to a Graphite canvas is dropped with `Couldn't
/// convert SkImage to a Graphite-backed representation`, and a Graphite image
/// handed to another device's recorder is not a texture that device has.
static sk_sp<SkImage> image_on(TsSkiaContext *context, TsSkiaImage *image) {
  if (!image || !image->image) return nullptr;
  if (!context) return raster_of(image);
  if (image->owner == context) return image->image;
  if (image->uploaded && image->uploadedFor == context) return image->uploaded;
  sk_sp<SkImage> base = raster_of(image);
  if (!base) return nullptr;
  sk_sp<SkImage> texture = SkImages::TextureFromImage(context->recorder.get(), base.get(), {});
  image->uploaded = texture ? std::move(texture) : base;
  image->uploadedFor = context;
  return image->uploaded;
}

static sk_sp<SkShader> shader_of(TsSkiaContext *context, TsSkiaPaint *paint,
    const SkSamplingOptions &sampling) {
  if (!paint) return nullptr;
  if (paint->kind == 3) {
    // A pattern's shader depends on where its image is and on the context's
    // smoothing, so it is built again when either changes.
    if (paint->built && (paint->builtFor != context || !(paint->builtSampling == sampling))) {
      paint->built = nullptr;
    }
    if (paint->built) return paint->built;
    sk_sp<SkImage> image = image_on(context, &paint->source);
    if (!image) return nullptr;
    paint->built = image->makeShader(paint->tileX, paint->tileY, sampling, &paint->local);
    paint->builtSampling = sampling;
    paint->builtFor = context;
    return paint->built;
  }
  if (paint->built) return paint->built;
  if (paint->colours.empty()) return nullptr;
  const SkGradient::Colors colours(
      SkSpan<const SkColor4f>(paint->colours.data(), paint->colours.size()),
      SkSpan<const float>(paint->stops.data(), paint->stops.size()),
      SkTileMode::kClamp);
  const SkGradient gradient(colours, SkGradient::Interpolation());
  const double *g = paint->geometry;
  if (paint->kind == 0) {
    const SkPoint points[2] = {
      SkPoint::Make(static_cast<SkScalar>(g[0]), static_cast<SkScalar>(g[1])),
      SkPoint::Make(static_cast<SkScalar>(g[2]), static_cast<SkScalar>(g[3])),
    };
    paint->built = SkShaders::LinearGradient(points, gradient);
  } else if (paint->kind == 1) {
    // Canvas radial gradients are two circles, which is the conical shader
    // rather than the radial one: the radial takes a single centre.
    paint->built = SkShaders::TwoPointConicalGradient(
        SkPoint::Make(static_cast<SkScalar>(g[0]), static_cast<SkScalar>(g[1])),
        static_cast<SkScalar>(g[2]),
        SkPoint::Make(static_cast<SkScalar>(g[3]), static_cast<SkScalar>(g[4])),
        static_cast<SkScalar>(g[5]), gradient);
  } else {
    // `createConicGradient` gives an angle in radians from the positive x
    // axis, which is where Skia's sweep starts as well.
    const SkScalar degrees = static_cast<SkScalar>(g[0] * 180.0 / M_PI);
    const SkMatrix spin = SkMatrix::RotateDeg(degrees,
        SkPoint::Make(static_cast<SkScalar>(g[1]), static_cast<SkScalar>(g[2])));
    paint->built = SkShaders::SweepGradient(
        SkPoint::Make(static_cast<SkScalar>(g[1]), static_cast<SkScalar>(g[2])),
        gradient, &spin);
  }
  return paint->built;
}

/// The context a surface draws through, which a canvas in memory has none of.
static TsSkiaContext *context_for(TsSkiaSurface *s) {
  return s->raster ? nullptr : s->owner;
}

void ts_skia_set_fill_paint(TsSkiaSurface *s, TsSkiaPaint *paint) {
  if (!s) return;
  if (s->textBatch.open) settle_text_batch(s);
  s->fillPaint = paint;
  s->fill.setShader(shader_of(context_for(s), paint, s->sampling));
  // A shader paints its own colours, so what is left of the paint's colour
  // is the alpha, which is where `globalAlpha` still has to reach.
  s->fillColour = 0xff000000;
  apply_alpha(s);
}

void ts_skia_set_stroke_paint(TsSkiaSurface *s, TsSkiaPaint *paint) {
  if (!s) return;
  s->strokePaint = paint;
  s->stroke.setShader(shader_of(context_for(s), paint, s->sampling));
  s->strokeColour = 0xff000000;
  apply_alpha(s);
}

// ---- images ----------------------------------------------------------

TsSkiaImage *ts_skia_image_decode(const uint8_t *bytes, size_t count) {
  if (!bytes || !count) return nullptr;
  sk_sp<SkData> data = SkData::MakeWithCopy(bytes, count);
  sk_sp<SkImage> image = SkImages::DeferredFromEncodedData(std::move(data));
  if (!image) return nullptr;
  TsSkiaImage *held = new TsSkiaImage();
  held->image = std::move(image);
  return held;
}

static sk_sp<SkColorSpace> canvas_color_space(bool displayP3) {
  return displayP3
      ? SkColorSpace::MakeRGB(SkNamedTransferFn::kSRGB, SkNamedGamut::kDisplayP3)
      : SkColorSpace::MakeSRGB();
}

/// An image over pixels a program already has, which is what `ImageData`
/// is: unpremultiplied RGBA8 or RGBA-F16, in sRGB or Display-P3.
TsSkiaImage *ts_skia_image_pixels_ex(const uint8_t *bytes, size_t count, int32_t width,
    int32_t height, int32_t flags) {
  if (!bytes || width <= 0 || height <= 0) return nullptr;
  const bool f16 = (flags & 1) != 0;
  const bool p3 = (flags & 2) != 0;
  const SkImageInfo info = SkImageInfo::Make(width, height,
      f16 ? kRGBA_F16_SkColorType : kRGBA_8888_SkColorType,
      kUnpremul_SkAlphaType, canvas_color_space(p3));
  if (count < info.computeMinByteSize()) return nullptr;
  sk_sp<SkData> data = SkData::MakeWithCopy(bytes, info.computeMinByteSize());
  sk_sp<SkImage> image = SkImages::RasterFromData(info, std::move(data), info.minRowBytes());
  if (!image) return nullptr;
  TsSkiaImage *held = new TsSkiaImage();
  held->image = std::move(image);
  return held;
}

TsSkiaImage *ts_skia_image_pixels(const uint8_t *bytes, size_t count, int32_t width,
    int32_t height) {
  return ts_skia_image_pixels_ex(bytes, count, width, height, 0);
}

void ts_skia_image_free(TsSkiaImage *image) {
  delete image;
}

int32_t ts_skia_image_width(TsSkiaImage *image) {
  return image && image->image ? image->image->width() : 0;
}

int32_t ts_skia_image_height(TsSkiaImage *image) {
  return image && image->image ? image->image->height() : 0;
}

static void draw_image_rect(TsSkiaSurface *s, const sk_sp<SkImage> &image, double sx,
    double sy, double sw, double sh, double dx, double dy, double dw, double dh);
static sk_sp<SkImage> image_for(TsSkiaSurface *s, TsSkiaImage *image);

void ts_skia_draw_image(TsSkiaSurface *s, TsSkiaImage *image, double sx, double sy,
    double sw, double sh, double dx, double dy, double dw, double dh) {
  if (!s || !s->canvas || !image || !image->image || !s->owner) return;
  TsSkiaContext *context = context_for(s);
  sk_sp<SkImage> held;
  SkImage *drawn = resident(context, image);
  if (!drawn) {
    held = image_on(context, image);
    drawn = held.get();
    if (!drawn) return;
  }
  // What a batch may hold: the whole image, whose edge the mesh's clamp
  // samples as the standard's clamp to the source rectangle does; or a part
  // of it on whole texels under nearest-neighbour sampling, which reads
  // nothing past the part's edge either way and is a sprite sheet drawn
  // with smoothing off. No filter or shadow, which would apply to the batch
  // as one layer rather than to each sprite; and a blend the hardware does
  // in order, so that sprites in one draw overlap as they would have in two.
  const bool whole = sx == 0 && sy == 0 && sw == drawn->width() && sh == drawn->height();
  const SkSamplingOptions &sampling = s->sampling;
  const bool part = !whole && !sampling.useCubic && sampling.filter == SkFilterMode::kNearest
      && sampling.mipmap == SkMipmapMode::kNone && sx == std::floor(sx) && sy == std::floor(sy)
      && sw == std::floor(sw) && sh == std::floor(sh);
  if ((whole || part) && (part || s->ctmAxisAligned) && s->batchableBlend && !s->hasImageFilter) {
    if (s->textBatch.open) settle_text_batch(s);
    SpriteBatch &batch = s->batch;
    if (batch.open && (batch.isCircle || batch.image.get() != drawn)) ts_skia_settle(s);
    if (!batch.open) {
      batch.open = true;
      batch.isCircle = false;
      batch.image = held ? std::move(held) : sk_ref_sp(drawn);
      s->owner->batched.push_back(s);
    }
    const size_t at = batch.add();
    const float left = static_cast<float>(dx), top = static_cast<float>(dy);
    const float right = static_cast<float>(dx + dw), bottom = static_cast<float>(dy + dh);
    SkPoint *p = batch.positions.get() + at;
    if (s->ctmIdentity) {
      p[0] = {left, top};
      p[1] = {right, top};
      p[2] = {right, bottom};
      p[3] = {left, bottom};
    } else if (s->ctmAxisAligned) {
      const float msx = s->ctm[0], msy = s->ctm[3], mtx = s->ctm[4], mty = s->ctm[5];
      const float dl = left * msx + mtx, dr = right * msx + mtx;
      const float dt = top * msy + mty, db = bottom * msy + mty;
      p[0] = {dl, dt};
      p[1] = {dr, dt};
      p[2] = {dr, db};
      p[3] = {dl, db};
    } else {
      const float a = s->ctm[0], b = s->ctm[1], c = s->ctm[2], d = s->ctm[3], e = s->ctm[4], f = s->ctm[5];
      p[0] = {a * left + c * top + e,     b * left + d * top + f};
      p[1] = {a * right + c * top + e,    b * right + d * top + f};
      p[2] = {a * right + c * bottom + e, b * right + d * bottom + f};
      p[3] = {a * left + c * bottom + e,  b * left + d * bottom + f};
    }
    const float u0 = static_cast<float>(sx), v0 = static_cast<float>(sy);
    const float u1 = static_cast<float>(sx + sw), v1 = static_cast<float>(sy + sh);
    SkPoint *t = batch.texs.get() + at;
    t[0] = {u0, v0};
    t[1] = {u1, v0};
    t[2] = {u1, v1};
    t[3] = {u0, v1};
    const SkColor color = s->spriteColor;
    SkColor *c = batch.colors.get() + at;
    c[0] = color;
    c[1] = color;
    c[2] = color;
    c[3] = color;
    return;
  }
  ts_skia_settle(s);
  draw_image_rect(s, held ? held : sk_ref_sp(drawn), sx, sy, sw, sh, dx, dy, dw, dh);
}

/// `drawImage` with the source rectangle and the destination the standard
/// resolved, under the context's alpha, compositing and filter.
static void draw_image_rect(TsSkiaSurface *s, const sk_sp<SkImage> &image, double sx,
    double sy, double sw, double sh, double dx, double dy, double dw, double dh) {
  if (!image) return;
  const SkRect source = SkRect::MakeXYWH(sx, sy, sw, sh);
  const SkRect destination = SkRect::MakeXYWH(dx, dy, dw, dh);
  SkPaint paint;
  paint.setAlphaf(s->alpha);
  paint.setBlendMode(s->fill.getBlendMode_or(SkBlendMode::kSrcOver));
  paint.setImageFilter(s->fill.refImageFilter());
  s->canvas->drawImageRect(image, source, destination, s->sampling, &paint,
      SkCanvas::kStrict_SrcRectConstraint);
}

/// `putImageData`, which the standard takes outside the drawing state: no
/// transform, no clip, no alpha and no compositing, the pixels simply
/// replacing what was there.
void ts_skia_put_pixels(TsSkiaSurface *s, TsSkiaImage *image, double dx, double dy,
    double sx, double sy, double sw, double sh) {
  if (!s || !s->canvas || !image || !image->image || !s->owner) return;
  SkAutoCanvasRestore restore(s->canvas, true);
  s->canvas->resetMatrix();
  s->canvas->clipRect(SkRect::MakeXYWH(dx + sx, dy + sy, sw, sh), false);
  SkPaint paint;
  paint.setBlendMode(SkBlendMode::kSrc);
  s->canvas->drawImage(image_for(s, image),
      static_cast<SkScalar>(dx), static_cast<SkScalar>(dy), SkSamplingOptions(), &paint);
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
  if (s->textBatch.open) settle_text_batch(s);
  s->alpha = static_cast<float>(alpha < 0 ? 0 : (alpha > 1 ? 1 : alpha));
  const uint8_t a8 = static_cast<uint8_t>(std::lround(s->alpha * 255.0f));
  s->spriteColor = SkColorSetARGB(a8, 255, 255, 255);
  apply_alpha(s);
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
  while (!context->batched.empty()) ts_skia_settle(context->batched.back());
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

/// `getImageData`, which the standard makes synchronous and Dawn cannot.
///
/// So the wait is here: the read is queued, the recording is submitted, and
/// the instance is pumped until the callback has fired. That blocks the
/// thread, which is what a page's `getImageData` does too, and it is the
/// reason a frame loop should not call it.
struct ReadState {
  bool done = false;
  std::unique_ptr<const SkImage::AsyncReadResult> result;
};

static void read_done(SkImage::ReadPixelsContext context,
    std::unique_ptr<const SkImage::AsyncReadResult> result) {
  ReadState *state = static_cast<ReadState *>(context);
  state->result = std::move(result);
  state->done = true;
}

/// The pixels of an image or a surface on the device, into memory the caller
/// owns: queued, submitted, and the instance pumped until the callback has
/// fired. `info` names the format the caller wants them in.
/// One of `image` and `surface` is the source and the other is null.
static bool read_back(TsSkiaContext *context, const SkImage *image, const SkSurface *surface,
    const SkImageInfo &info, const SkIRect &rect, void *out, size_t rowBytes) {
  if (!context || (!image && !surface)) return false;
  // Whatever is recorded and not yet run has to run first, or the read sees
  // the frame before this one.
  ts_skia_flush(context);
  ReadState state;
  if (image) {
    context->context->asyncRescaleAndReadPixels(image, info, rect, SkImage::RescaleGamma::kSrc,
        SkImage::RescaleMode::kNearest, read_done, &state);
  } else {
    context->context->asyncRescaleAndReadPixels(surface, info, rect, SkImage::RescaleGamma::kSrc,
        SkImage::RescaleMode::kNearest, read_done, &state);
  }
  context->context->submit(skgpu::graphite::SyncToCpu::kNo);
  while (!state.done) {
    context->context->checkAsyncWorkCompletion();
    if (state.done) break;
    context->instance.ProcessEvents();
  }
  if (!state.result || state.result->count() != 1) return false;
  const size_t row = info.minRowBytes();
  const uint8_t *from = static_cast<const uint8_t *>(state.result->data(0));
  const size_t stride = state.result->rowBytes(0);
  uint8_t *to = static_cast<uint8_t *>(out);
  for (int line = 0; line < info.height(); line++) {
    memcpy(to + static_cast<size_t>(line) * rowBytes, from + static_cast<size_t>(line) * stride, row);
  }
  return true;
}

/// `getImageData`'s pixels, as eight bits a channel or as half floats. A
/// canvas in memory is read where it is; one on the device waits for it.
static bool read_surface(TsSkiaSurface *s, int32_t x, int32_t y, int32_t width, int32_t height,
    SkColorType type, bool displayP3, void *out) {
  if (!s || !s->surface || !out || width <= 0 || height <= 0) return false;
  const SkImageInfo info = SkImageInfo::Make(width, height, type, kUnpremul_SkAlphaType,
      canvas_color_space(displayP3));
  if (s->raster) {
    // Outside the canvas is transparent black, which is what a read that
    // starts off the edge answers and `readPixels` leaves untouched.
    memset(out, 0, info.computeMinByteSize());
    s->surface->readPixels(info, out, info.minRowBytes(), x, y);
    return true;
  }
  return read_back(s->owner, nullptr, s->surface.get(), info, SkIRect::MakeXYWH(x, y, width, height), out,
      info.minRowBytes());
}

int32_t ts_skia_read_pixels_cs(TsSkiaSurface *s, int32_t x, int32_t y, int32_t width,
    int32_t height, int32_t flags, void *out) {
  const bool f16 = (flags & 1) != 0;
  const bool p3 = (flags & 2) != 0;
  return read_surface(s, x, y, width, height,
      f16 ? kRGBA_F16_SkColorType : kRGBA_8888_SkColorType, p3, out);
}

int32_t ts_skia_read_pixels(TsSkiaSurface *s, int32_t x, int32_t y, int32_t width,
    int32_t height, uint8_t *out) {
  return read_surface(s, x, y, width, height, kRGBA_8888_SkColorType, false, out);
}

int32_t ts_skia_read_pixels_f16(TsSkiaSurface *s, int32_t x, int32_t y, int32_t width,
    int32_t height, void *out) {
  return read_surface(s, x, y, width, height, kRGBA_F16_SkColorType, false, out);
}

/// An image as the canvas drawing it can use it.
static sk_sp<SkImage> image_for(TsSkiaSurface *s, TsSkiaImage *image) {
  return image_on(context_for(s), image);
}

// ---- canvases off the screen ----------------------------------------
//
// `OffscreenCanvas`: a surface of its own rather than a swapchain's texture,
// drawn through the same recorder as every other canvas on this device so
// that one can be drawn into another in the order the program asked.

/// A canvas the program made, on the device or, where `willReadFrequently`
/// asked for it, in memory. `flags`: bit 0 = opaque (`alpha: false`),
/// bit 1 = `display-p3`, bit 2 = `float16`.
TsSkiaSurface *ts_skia_surface_offscreen(TsSkiaContext *context, int32_t width, int32_t height,
    int32_t raster, int32_t flags) {
  if (!context || width <= 0 || height <= 0) return nullptr;
  const bool opaque = (flags & 1) != 0;
  const bool p3 = (flags & 2) != 0;
  const bool f16 = (flags & 4) != 0;
  const SkImageInfo info = SkImageInfo::Make(width, height,
      f16 ? kRGBA_F16_SkColorType : kRGBA_8888_SkColorType,
      opaque ? kOpaque_SkAlphaType : kPremul_SkAlphaType,
      canvas_color_space(p3));
  sk_sp<SkSurface> surface = raster
      ? SkSurfaces::Raster(info)
      : SkSurfaces::RenderTarget(context->recorder.get(), info);
  if (!surface) return nullptr;
  surface->getCanvas()->clear(opaque ? SK_ColorBLACK : SK_ColorTRANSPARENT);
  return new_surface(context, std::move(surface), width, height, raster != 0);
}

/// A copy of what a surface holds.
///
/// Graphite has no copy on write: its `makeImageSnapshot` always copies, and
/// mixing it with the read-back path, which reads the surface in place, is
/// what Skia warns about. So a surface on the device is copied through the
/// explicit API, and the caller keeps the copy for as long as the surface's
/// generation says nothing has been drawn into it since.
static sk_sp<SkImage> copy_of(TsSkiaSurface *s) {
  if (s->raster) return s->surface->makeImageSnapshot();
  return SkSurfaces::AsImageCopy(s->surface);
}

/// What the canvas holds now, as an image that does not change when the
/// canvas is drawn into again. `transferToImageBitmap` and `createImageBitmap`
/// both answer one of these.
TsSkiaImage *ts_skia_surface_snapshot(TsSkiaSurface *s) {
  if (!s || !s->surface) return nullptr;
  sk_sp<SkImage> image = copy_of(s);
  if (!image) return nullptr;
  TsSkiaImage *out = new TsSkiaImage();
  out->image = std::move(image);
  out->owner = context_for(s);
  return out;
}

/// One canvas drawn into another. The source's snapshot is kept beside it,
/// and a surface answers the same snapshot until it is drawn into again, so
/// a canvas used as a sprite sheet is snapshotted and uploaded once however
/// many frames draw it.
void ts_skia_draw_surface(TsSkiaSurface *s, TsSkiaSurface *from, double sx, double sy,
    double sw, double sh, double dx, double dy, double dw, double dh) {
  if (!s || !s->canvas || !from || !from->surface) return;
  const uint32_t generation = from->surface->generationID();
  if (!from->snapshot.image || generation != from->snapshotGeneration) {
    sk_sp<SkImage> now = copy_of(from);
    if (!now) return;
    from->snapshot = TsSkiaImage();
    from->snapshot.image = std::move(now);
    from->snapshot.owner = context_for(from);
    from->snapshotGeneration = from->surface->generationID();
  }
  draw_image_rect(s, image_for(s, &from->snapshot), sx, sy, sw, sh, dx, dy, dw, dh);
}

/// `transferToImageBitmap`: the pixels leave as an image and the canvas is
/// left transparent black, the way the standard empties it.
TsSkiaImage *ts_skia_surface_transfer(TsSkiaSurface *s) {
  TsSkiaImage *out = ts_skia_surface_snapshot(s);
  if (out) {
    SkAutoCanvasRestore restore(s->canvas, true);
    s->canvas->resetMatrix();
    s->canvas->clear(s->surface->imageInfo().alphaType() == kOpaque_SkAlphaType
        ? SK_ColorBLACK : SK_ColorTRANSPARENT);
  }
  return out;
}

/// `ImageBitmapRenderingContext.transferFromImageBitmap`: the canvas shows
/// the image and nothing else, or transparent black for a null one.
void ts_skia_surface_show(TsSkiaSurface *s, TsSkiaImage *image) {
  if (!s || !s->canvas) return;
  SkAutoCanvasRestore restore(s->canvas, true);
  s->canvas->resetMatrix();
  s->canvas->clear(SK_ColorTRANSPARENT);
  sk_sp<SkImage> shown = image ? image_for(s, image) : nullptr;
  if (!shown) return;
  SkPaint paint;
  paint.setBlendMode(SkBlendMode::kSrc);
  s->canvas->drawImageRect(shown, SkRect::MakeIWH(s->width, s->height),
      SkSamplingOptions(SkFilterMode::kLinear), &paint);
}

/// A PNG, JPEG or WebP file's bytes for pixels in memory. `type` is 0 for
/// PNG, 1 for JPEG and 2 for WebP, and `quality` is the standard's nought to
/// one, or NaN for the encoder's own default.
static void *encode_pixels(const SkPixmap &pixels, int32_t type, double quality) {
  const bool given = !std::isnan(quality) && quality >= 0 && quality <= 1;
  sk_sp<SkData> data;
  if (type == 1) {
    SkJpegEncoder::Options options;
    // JPEG has no alpha: the standard composites onto black, and so does
    // the encoder where it is told to ignore the channel.
    options.fAlphaOption = SkJpegEncoder::AlphaOption::kBlendOnBlack;
    options.fQuality = given ? static_cast<int>(std::lround(quality * 100)) : 92;
    data = SkJpegEncoder::Encode(pixels, options);
  } else if (type == 2) {
    SkWebpEncoder::Options options;
    options.fCompression = given ? SkWebpEncoder::Compression::kLossy
                                 : SkWebpEncoder::Compression::kLossless;
    options.fQuality = given ? static_cast<float>(quality * 100) : 75.0f;
    data = SkWebpEncoder::Encode(pixels, options);
  } else {
    data = SkPngEncoder::Encode(pixels, {});
  }
  return data ? data.release() : nullptr;
}

/// A file's bytes for what the canvas holds: `convertToBlob` and `toDataURL`.
void *ts_skia_surface_encode(TsSkiaSurface *s, int32_t type, double quality) {
  if (!s || !s->surface) return nullptr;
  const SkImageInfo info = SkImageInfo::Make(s->width, s->height, kRGBA_8888_SkColorType,
      kUnpremul_SkAlphaType, SkColorSpace::MakeSRGB());
  SkBitmap bitmap;
  if (!bitmap.tryAllocPixels(info)) return nullptr;
  if (!read_surface(s, 0, 0, s->width, s->height, kRGBA_8888_SkColorType, false, bitmap.getPixels())) {
    return nullptr;
  }
  SkPixmap pixels;
  if (!bitmap.peekPixels(&pixels)) return nullptr;
  return encode_pixels(pixels, type, quality);
}

/// The same for an image: a WebGPU canvas's texture, which has no surface.
void *ts_skia_image_encode(TsSkiaImage *image, int32_t type, double quality) {
  sk_sp<SkImage> source = raster_of(image);
  if (!source) return nullptr;
  const SkImageInfo info = SkImageInfo::Make(source->width(), source->height(),
      kRGBA_8888_SkColorType, kUnpremul_SkAlphaType, SkColorSpace::MakeSRGB());
  SkBitmap bitmap;
  if (!bitmap.tryAllocPixels(info)) return nullptr;
  if (!source->readPixels(nullptr, bitmap.pixmap(), 0, 0)) return nullptr;
  return encode_pixels(bitmap.pixmap(), type, quality);
}

size_t ts_skia_data_size(void *data) {
  return data ? static_cast<SkData *>(data)->size() : 0;
}

const uint8_t *ts_skia_data_bytes(void *data) {
  return data ? static_cast<const uint8_t *>(static_cast<SkData *>(data)->data()) : nullptr;
}

void ts_skia_data_free(void *data) {
  if (data) static_cast<SkData *>(data)->unref();
}

/// `createImageBitmap`'s crop, resize and flip, as a new image in memory:
/// the source rectangle `(sx, sy, sw, sh)` drawn at `(width, height)`,
/// upside down where `flip` says so, sampled as `quality` asks. Drawn rather
/// than copied, because a resize is a draw either way and one routine covers
/// every option.
TsSkiaImage *ts_skia_image_derive(TsSkiaContext *context, TsSkiaImage *image, double sx,
    double sy, double sw, double sh, int32_t width, int32_t height, int32_t flip,
    int32_t quality, int32_t premultiply) {
  if (!image || !image->image || width <= 0 || height <= 0) return nullptr;
  (void)context;
  sk_sp<SkImage> source = raster_of(image);
  if (!source) return nullptr;
  const SkImageInfo info = SkImageInfo::Make(width, height, kRGBA_8888_SkColorType,
      premultiply == 0 ? kUnpremul_SkAlphaType : kPremul_SkAlphaType, SkColorSpace::MakeSRGB());
  sk_sp<SkSurface> surface = SkSurfaces::Raster(info.makeAlphaType(kPremul_SkAlphaType));
  if (!surface) return nullptr;
  SkCanvas *canvas = surface->getCanvas();
  canvas->clear(SK_ColorTRANSPARENT);
  if (flip) {
    canvas->translate(0, static_cast<SkScalar>(height));
    canvas->scale(1, -1);
  }
  const SkSamplingOptions sampling = quality == 0 ? SkSamplingOptions(SkFilterMode::kNearest)
      : quality == 3 ? SkSamplingOptions(SkCubicResampler::Mitchell())
      : quality == 2 ? SkSamplingOptions(SkFilterMode::kLinear, SkMipmapMode::kLinear)
      : SkSamplingOptions(SkFilterMode::kLinear);
  SkPaint paint;
  paint.setBlendMode(SkBlendMode::kSrc);
  canvas->drawImageRect(source, SkRect::MakeXYWH(sx, sy, sw, sh),
      SkRect::MakeIWH(width, height), sampling, &paint, SkCanvas::kFast_SrcRectConstraint);
  TsSkiaImage *out = new TsSkiaImage();
  out->image = surface->makeImageSnapshot();
  return out->image ? out : (delete out, nullptr);
}

// ---- WebGPU and the 2D context, on one device --------------------------
//
// A WebGPU texture is an image the 2D context can draw, and a 2D image is
// what `copyExternalImageToTexture` puts into a WebGPU texture. Where the two
// are on one device neither goes through memory: a texture is wrapped as an
// image on that device's recorder, and a copy is Skia drawing into the
// destination texture. Where they are not, the image is read back once.

/// A WebGPU texture as an image the context can draw. `opaque` is a canvas
/// configured with `alphaMode: "opaque"`, whose alpha the standard ignores.
TsSkiaImage *ts_skia_image_from_texture(TsSkiaContext *context, WGPUTexture texture,
    int32_t flags) {
  if (!context || !texture) return nullptr;
  skgpu::graphite::BackendTexture backend = skgpu::graphite::BackendTextures::MakeDawn(texture);
  int32_t opaque = flags & 1;
  int32_t displayP3 = (flags & 2) != 0;
  sk_sp<SkColorSpace> cs = displayP3
      ? SkColorSpace::MakeRGB(SkNamedTransferFn::kSRGB, SkNamedGamut::kDisplayP3)
      : SkColorSpace::MakeSRGB();
  sk_sp<SkImage> image = SkImages::WrapTexture(context->recorder.get(), backend,
      opaque ? kOpaque_SkAlphaType : kPremul_SkAlphaType, std::move(cs),
      skgpu::Origin::kTopLeft, SkImages::GenerateMipmapsFromBase::kNo);
  if (!image) return nullptr;
  TsSkiaImage *out = new TsSkiaImage();
  out->image = std::move(image);
  out->owner = context;
  return out;
}

/// What a premultiplied colour's channels are unpremultiplied, written as
/// though it were premultiplied: the destination of a copy the standard asks
/// for unpremultiplied is a texture, and Skia renders premultiplied.
static sk_sp<SkColorFilter> unpremultiply() {
  static sk_sp<SkRuntimeEffect> effect = SkRuntimeEffect::MakeForColorFilter(SkString(
      "half4 main(half4 c) { return c.a > 0 ? half4(c.rgb / c.a, c.a) : half4(0); }")).effect;
  return effect ? effect->makeColorFilter(SkData::MakeEmpty()) : nullptr;
}

static sk_sp<SkColorSpace> space_of(int32_t displayP3) {
  return displayP3 ? SkColorSpace::MakeRGB(SkNamedTransferFn::kSRGB, SkNamedGamut::kDisplayP3)
                   : SkColorSpace::MakeSRGB();
}

/// `copyExternalImageToTexture` on the device: `(sx, sy, width, height)` of
/// the image drawn at `(dx, dy)` of mip level 0 of `destination`, flipped and
/// unpremultiplied as asked, replacing what was there.
///
/// Answers 0 where this path cannot do it, which is a texture format Skia
/// does not render to: the caller then takes the copy through memory.
int32_t ts_skia_copy_to_texture(TsSkiaContext *context, TsSkiaImage *image, WGPUTexture destination,
    double sx, double sy, int32_t width, int32_t height, double dx, double dy, int32_t flip,
    int32_t premultiply, int32_t displayP3) {
  if (!context || !image || !destination || width <= 0 || height <= 0) return 0;
  skgpu::graphite::BackendTexture backend = skgpu::graphite::BackendTextures::MakeDawn(destination);
  sk_sp<SkSurface> surface = SkSurfaces::WrapBackendTexture(context->recorder.get(), backend,
      space_of(displayP3), nullptr);
  if (!surface) return 0;
  sk_sp<SkImage> source = image_on(context, image);
  if (!source) return 0;
  SkCanvas *canvas = surface->getCanvas();
  const SkRect target = SkRect::MakeXYWH(dx, dy, width, height);
  canvas->clipRect(target);
  if (flip) {
    canvas->translate(0, static_cast<SkScalar>(2 * dy + height));
    canvas->scale(1, -1);
  }
  SkPaint paint;
  paint.setBlendMode(SkBlendMode::kSrc);
  if (!premultiply && source->alphaType() != kOpaque_SkAlphaType) {
    paint.setColorFilter(unpremultiply());
  }
  canvas->drawImageRect(source, SkRect::MakeXYWH(sx, sy, width, height), target,
      SkSamplingOptions(SkFilterMode::kNearest), &paint, SkCanvas::kStrict_SrcRectConstraint);
  surface.reset();
  return ts_skia_flush(context);
}

/// Part of an image as pixels in memory, in the layout a texture of one of
/// the formats `copyExternalImageToTexture` takes wants them: `type` is 0 for
/// RGBA8, 1 BGRA8, 2 RGBA16F, 3 RGBA32F, 4 R8, 5 RG8 and 6 RGB10A2. The copy
/// through memory, where the destination is on another device or in a format
/// the device path does not render to.
int32_t ts_skia_image_read(TsSkiaImage *image, double sx, double sy, int32_t width,
    int32_t height, int32_t type, int32_t premultiply, int32_t flip, int32_t displayP3,
    void *out, size_t rowBytes) {
  static const SkColorType TYPES[] = {
    kRGBA_8888_SkColorType, kBGRA_8888_SkColorType, kRGBA_F16_SkColorType,
    kRGBA_F32_SkColorType, kR8_unorm_SkColorType, kR8G8_unorm_SkColorType,
    kRGBA_1010102_SkColorType,
  };
  if (!image || !out || width <= 0 || height <= 0 || type < 0 || type > 6) return 0;
  sk_sp<SkImage> source = raster_of(image);
  if (!source) return 0;
  const SkImageInfo info = SkImageInfo::Make(width, height, TYPES[type],
      premultiply ? kPremul_SkAlphaType : kUnpremul_SkAlphaType, space_of(displayP3));
  if (!source->readPixels(nullptr, info, out, rowBytes, static_cast<int>(sx), static_cast<int>(sy))) {
    return 0;
  }
  if (flip) {
    std::vector<uint8_t> row(rowBytes);
    uint8_t *bytes = static_cast<uint8_t *>(out);
    for (int32_t top = 0, bottom = height - 1; top < bottom; top++, bottom--) {
      memcpy(row.data(), bytes + top * rowBytes, rowBytes);
      memcpy(bytes + top * rowBytes, bytes + bottom * rowBytes, rowBytes);
      memcpy(bytes + bottom * rowBytes, row.data(), rowBytes);
    }
  }
  return 1;
}

}  // extern "C"
