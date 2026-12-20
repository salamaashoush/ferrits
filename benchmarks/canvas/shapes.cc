// The same frame as `shapes.ts`, written against Skia Graphite and Dawn in
// C++: the baseline the TypeScript is measured against.
//
// A canvas of 1024 by 768 with no window, so nothing paces a frame but the
// work in it. Each frame clears, fills `FERRITS_SHAPES` circles through a path
// the way `arc` and `fill` build one, one rectangle for every eight, and
// forty strings shaped the way `fillText` shapes them, then hands the
// recording to the device. The same colours, positions and strings as the
// TypeScript, so both programs issue the same draws. `README.md` has the
// command that builds it.
#include <webgpu/webgpu_cpp.h>

#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <ctime>
#include <memory>

#include "include/core/SkCanvas.h"
#include "include/core/SkColorSpace.h"
#include "include/core/SkFont.h"
#include "include/core/SkFontMgr.h"
#include "include/core/SkPaint.h"
#include "include/core/SkPathBuilder.h"
#include "include/core/SkSurface.h"
#include "include/core/SkTextBlob.h"
#include "include/gpu/graphite/Context.h"
#include "include/gpu/graphite/ContextOptions.h"
#include "include/gpu/graphite/Recorder.h"
#include "include/gpu/graphite/Recording.h"
#include "include/gpu/graphite/Surface.h"
#include "include/gpu/graphite/dawn/DawnBackendContext.h"
#include "include/ports/SkFontMgr_fontconfig.h"
#include "include/ports/SkFontScanner_FreeType.h"
#include "modules/skshaper/include/SkShaper.h"
#include "modules/skshaper/include/SkShaper_harfbuzz.h"
#include "modules/skshaper/include/SkShaper_skunicode.h"
#include "modules/skunicode/include/SkUnicode_icu.h"

static const uint32_t COLOURS[8] = {
  0xffe6194b, 0xff3cb44b, 0xffffe119, 0xff4363d8,
  0xfff58231, 0xff911eb4, 0xff46f0f0, 0xfff032e6,
};

static int number(const char *name, int fallback) {
  const char *text = std::getenv(name);
  return text && *text ? std::atoi(text) : fallback;
}

static double seconds() {
  timespec t;
  clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &t);
  return t.tv_sec + t.tv_nsec / 1e9;
}

/// One string shaped the way the 2D context's `fillText` shapes it: font
/// fallback, bidi, script and language runs, HarfBuzz over each.
static sk_sp<SkTextBlob> shape(SkShaper *shaper, sk_sp<SkUnicode> unicode,
    sk_sp<SkFontMgr> fonts, const SkFont &font, const char *text) {
  const size_t length = std::strlen(text);
  auto fontRuns = SkShaper::MakeFontMgrRunIterator(text, length, font, fonts);
  auto bidi = SkShapers::unicode::BidiRunIterator(unicode, text, length, 0);
  auto script = SkShapers::HB::ScriptRunIterator(text, length);
  auto language = SkShaper::MakeStdLanguageRunIterator(text, length);
  SkTextBlobBuilderRunHandler handler(text, {0, 0});
  shaper->shape(text, length, *fontRuns, *bidi, *script, *language, nullptr, 0,
      std::numeric_limits<float>::max(), &handler);
  return handler.makeBlob();
}

int main() {
  const int shapes = number("FERRITS_SHAPES", 4000);
  const int frames = number("FERRITS_FRAMES", 120);

  wgpu::InstanceFeatureName timed = wgpu::InstanceFeatureName::TimedWaitAny;
  wgpu::InstanceDescriptor instanceDescriptor;
  instanceDescriptor.requiredFeatureCount = 1;
  instanceDescriptor.requiredFeatures = &timed;
  wgpu::Instance instance = wgpu::CreateInstance(&instanceDescriptor);
  wgpu::Adapter adapter;
  instance.WaitAny(instance.RequestAdapter(nullptr, wgpu::CallbackMode::WaitAnyOnly,
      [&](wgpu::RequestAdapterStatus, wgpu::Adapter a, wgpu::StringView) { adapter = a; }),
      UINT64_MAX);
  if (!adapter) { std::fprintf(stderr, "no adapter\n"); return 1; }
  wgpu::Device device;
  wgpu::DeviceDescriptor deviceDescriptor;
  instance.WaitAny(adapter.RequestDevice(&deviceDescriptor, wgpu::CallbackMode::WaitAnyOnly,
      [&](wgpu::RequestDeviceStatus, wgpu::Device d, wgpu::StringView) { device = d; }),
      UINT64_MAX);
  if (!device) { std::fprintf(stderr, "no device\n"); return 1; }

  skgpu::graphite::DawnBackendContext backend;
  backend.fInstance = instance;
  backend.fDevice = device;
  backend.fQueue = device.GetQueue();
  auto context = skgpu::graphite::ContextFactory::MakeDawn(backend, {});
  auto recorder = context->makeRecorder();
  const SkImageInfo info = SkImageInfo::Make(1024, 768, kRGBA_8888_SkColorType,
      kPremul_SkAlphaType, SkColorSpace::MakeSRGB());
  sk_sp<SkSurface> surface = SkSurfaces::RenderTarget(recorder.get(), info);
  SkCanvas *canvas = surface->getCanvas();

  sk_sp<SkFontMgr> fonts = SkFontMgr_New_FontConfig(nullptr, SkFontScanner_Make_FreeType());
  sk_sp<SkUnicode> unicode = SkUnicodes::ICU::Make();
  std::unique_ptr<SkShaper> shaper = SkShapers::HB::ShapeThenWrap(unicode, fonts);
  SkFont font(fonts->matchFamilyStyle("sans-serif", SkFontStyle()), 14);
  font.setEdging(SkFont::Edging::kAntiAlias);
  font.setSubpixel(true);

  SkPaint fill;
  fill.setAntiAlias(true);
  SkPaint clear;
  clear.setBlendMode(SkBlendMode::kClear);
  char label[64];

  double start = 0;
  for (int frame = 0; frame < frames; frame++) {
    if (frame == 1) start = seconds();
    canvas->drawRect(SkRect::MakeWH(1024, 768), clear);
    for (int i = 0; i < shapes; i++) {
      const double t = frame * 0.02 + i * 0.37;
      const double x = 512 + std::cos(t) * (100 + (i % 400));
      const double y = 384 + std::sin(t * 1.3) * (80 + (i % 300));
      fill.setColor(COLOURS[i & 7]);
      SkPathBuilder path;
      const SkRect oval = SkRect::MakeLTRB(x - 6, y - 6, x + 6, y + 6);
      path.arcTo(oval, 0, 180, false);
      path.arcTo(oval, 180, 180, false);
      canvas->drawPath(path.detach(), fill);
      if ((i & 7) == 0) canvas->drawRect(SkRect::MakeXYWH(x, y, 10, 4), fill);
    }
    fill.setColor(0xffffffff);
    for (int i = 0; i < 40; i++) {
      std::snprintf(label, sizeof label, "shape %d, frame %d", i, frame);
      sk_sp<SkTextBlob> blob = shape(shaper.get(), unicode, fonts, font, label);
      if (blob) canvas->drawTextBlob(blob, 10, 20 + i * 18, fill);
    }
    std::unique_ptr<skgpu::graphite::Recording> recording = recorder->snap();
    skgpu::graphite::InsertRecordingInfo insert;
    insert.fRecording = recording.get();
    context->insertRecording(insert);
    context->submit(skgpu::graphite::SyncToCpu::kNo);
    instance.ProcessEvents();
  }
  const double elapsed = seconds() - start;
  std::printf("frames %d\nshapes %d\nms a frame %.3f\n", frames, shapes,
      elapsed * 1000 / (frames > 1 ? frames - 1 : 1));
  return 0;
}
