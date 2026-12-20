// Canvas 2D as globals, which is how a page and a worker have it.
//
// The standard puts `OffscreenCanvas`, its context, `ImageBitmap`,
// `ImageData`, `Path2D` and `createImageBitmap` on the global object and
// gives no module to import them from. This file is a dependency of a
// program only where one of these names is unresolved in it, so a program
// that never writes `OffscreenCanvas` links none of it. `ferrits:canvas` is
// the same surface under a specifier, one implementation spelt twice.

export {
  CanvasGradient,
  CanvasPattern,
  CanvasRenderingContext2D,
  ImageBitmap,
  ImageBitmapRenderingContext,
  ImageData,
  OffscreenCanvas,
  OffscreenCanvasRenderingContext2D,
  Path2D,
  TextMetrics,
  createImageBitmap,
} from "ferrits:canvas";

export type {
  CanvasColorType,
  CanvasCompositing,
  CanvasDirection,
  CanvasDrawImage,
  CanvasDrawPath,
  CanvasFillRule,
  CanvasFillStrokeStyles,
  CanvasFilters,
  CanvasFontKerning,
  CanvasFontStretch,
  CanvasFontVariantCaps,
  CanvasImageData,
  CanvasImageSmoothing,
  CanvasImageSource,
  CanvasLineCap,
  CanvasLineJoin,
  CanvasPath,
  CanvasPathDrawingStyles,
  CanvasRect,
  CanvasRenderingContext2DSettings,
  CanvasShadowStyles,
  CanvasState,
  CanvasText,
  CanvasTextAlign,
  CanvasTextBaseline,
  CanvasTextDrawingStyles,
  CanvasTextRendering,
  CanvasTransform,
  ColorSpaceConversion,
  GlobalCompositeOperation,
  ImageBitmapOptions,
  ImageBitmapRenderingContextSettings,
  ImageBitmapSource,
  ImageDataPixelFormat,
  ImageDataSettings,
  ImageEncodeOptions,
  ImageOrientation,
  ImageSmoothingQuality,
  OffscreenRenderingContextId,
  PremultiplyAlpha,
  ResizeQuality,
} from "ferrits:canvas";
