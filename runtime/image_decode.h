// What `image_decode.c`, Blink's `ImageDecoderCore` and the half of
// `ImageDecoder` every format shares, and each format's decoder say to each
// other. A format is a table of the virtuals Blink's decoders override, and
// the frames they make are the `ImageFrame`s Blink's cache holds.
#ifndef TS_IMAGE_DECODE_H
#define TS_IMAGE_DECODE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "video_frame.h"

// The MIME type's decoder, as `image_decoder.ts` numbers them.
enum { IMAGE_JPEG = 1, IMAGE_PNG, IMAGE_GIF, IMAGE_WEBP, IMAGE_BMP, IMAGE_ICO, IMAGE_AVIF };

// Blink's `kAnimation*`, which `RepetitionCount` answers in.
enum { ANIMATION_LOOP_INFINITE = -1, ANIMATION_LOOP_ONCE = 0, ANIMATION_NONE = -2 };

// `ImageDecoder::AnimationOption`.
enum { ANIMATION_UNSPECIFIED, ANIMATION_PREFER_ANIMATION, ANIMATION_PREFER_STILL };

// `VideoPixelFormat` as `lib/@ferrits/webcodecs/video_frame.ts` numbers it.
enum { IMAGE_I420 = 0, IMAGE_I422 = 6, IMAGE_I444 = 12, IMAGE_BGRA = 21, IMAGE_BGRX = 22 };

// `cc::YUVSubsampling`, the ones a decoder can answer.
enum { SUBSAMPLING_UNKNOWN, SUBSAMPLING_444, SUBSAMPLING_422, SUBSAMPLING_420 };

// A frame's colour space, in `video_frame.h`'s numbering: what a
// `VideoColorSpace` reads, a member nought where it is null.
typedef TsiColorSpace ImageColor;

// `skia::ColorProfile`: an image's embedded profile, and the `SkColorSpace`
// Blink tags the image with for it.
typedef struct ImageProfile {
  skcms_ICCProfile icc;
  skcms_TransferFunction tf;
  skcms_Matrix3x3 to_xyz;
  // `is_sk_color_space_exact_`: false where the pixels have to be converted
  // into the space as they are decoded.
  bool exact;
} ImageProfile;

// `ComputeSkColorSpace` over `p->icc`.
void tsi_image_profile_compute(ImageProfile *p);
// `gfx::ColorSpace(const SkColorSpace&)` of the profile's space, as a
// `VideoColorSpace` reads it.
ImageColor tsi_image_profile_color(const ImageProfile *p);
// The profile `SkCodecs::ColorProfile::Make` makes from a transfer function
// and a gamut.
void tsi_image_profile_parametric(skcms_ICCProfile *out, const skcms_TransferFunction *tf, const skcms_Matrix3x3 *to_xyz);

// A picture's bytes, counted, so the decoder's cache and every frame a
// program holds share one copy the way a page's `VideoFrame` wraps the
// decoder's bitmap.
typedef struct ImagePixels {
  int rc;
  size_t size;
  uint8_t bytes[];
} ImagePixels;

ImagePixels *tsi_image_pixels(size_t size);
void tsi_image_pixels_drop(ImagePixels *p);

// `ImageFrame::Status`.
enum { FRAME_EMPTY, FRAME_PARTIAL, FRAME_COMPLETE };

// One entry of Blink's `frame_buffer_cache_`: a `kN32` bitmap, BGRA in
// memory, of the image's size.
typedef struct ImageFrame {
  int status;
  bool has_alpha;
  // Set by a decoder writing pixels, and turned by the core into a new
  // generation, which is `SkBitmap::getGenerationID` after
  // `NotifyBitmapIfPixelsChanged`.
  bool pixels_changed;
  uint32_t generation;
  uint32_t width, height;
  ImagePixels *pixels;
  int64_t duration_us;
} ImageFrame;

typedef struct Image Image;

// The virtuals a format's decoder overrides. A null entry takes the base
// class's answer.
typedef struct ImageFormat {
  // `OnSetData`, after the data or its completeness changed.
  void (*set_data)(Image *img);
  // `DecodeSize`: read as far as the size, or fail.
  void (*decode_size)(Image *img);
  // `DecodeFrameCount`.
  uint32_t (*frame_count)(Image *img);
  int (*repetition_count)(Image *img);
  // `Decode(index)`, into `img->frames[index]`.
  void (*decode)(Image *img, uint32_t index);
  // The YUV path, where a format has one: whether it may be taken, the
  // plane geometry, and the decode into planes the core allocated.
  bool (*can_decode_to_yuv)(Image *img);
  int (*yuv_subsampling)(Image *img);
  void (*yuv_plane)(Image *img, int plane, uint32_t *width, uint32_t *height, size_t *stride);
  bool (*decode_to_yuv)(Image *img, uint8_t *planes[3], const size_t stride[3]);
  ImageColor (*yuv_color)(Image *img);
  void (*release)(Image *img);
} ImageFormat;

struct Image {
  int kind;
  const ImageFormat *format;
  void *codec;

  // The encoded bytes, all of them so far, and whether that is all.
  uint8_t *data;
  size_t len, cap;
  bool complete;

  // `ColorBehavior::kIgnore`, which `colorSpaceConversion: "none"` asks for.
  bool ignore_color;
  int animation;
  // `max_decoded_bytes_`, from the desired size where both halves were
  // given.
  size_t max_decoded_bytes;

  // `ImageDecoder`'s own state.
  bool failed, size_available;
  uint32_t width, height;
  // The EXIF origin, 1 to 8.
  int origin;
  // `ColorSpaceForSkImages`: whether the frames are tagged with a colour
  // space, which with none is left to the frame's default, and which.
  bool has_color;
  ImageColor color;

  ImageFrame *frames;
  uint32_t frame_count;

  // `ImageDecoderCore`'s.
  bool have_completed_rgb, have_completed_yuv;
  ImagePixels *yuv;
  uint32_t yuv_width, yuv_height;
  size_t yuv_offset[3], yuv_stride[3];
  int yuv_format;
  ImageColor yuv_color;
  uint32_t last_decoded_frame;
  bool decoding_in_order;
  // The generation of each frame handed over incomplete, so a partial
  // frame is only handed over again once it changed.
  uint32_t *incomplete;
  int64_t *timestamps;
  uint32_t timestamp_count;

  // The frame the last decode made, until it is taken.
  ImagePixels *out;
};

// `ImageDecoder::SetFailed`: always false, for `return tsi_image_fail(img)`.
bool tsi_image_fail(Image *img);
// `ImageDecoder::SetSize`.
bool tsi_image_set_size(Image *img, uint32_t width, uint32_t height);
// `ImageDecoder::IsSizeAvailable`.
bool tsi_image_size_available(Image *img);
// `ImageFrame::AllocatePixelData` and `ZeroFillPixelData`, BGRA rows of
// `width` pixels with nothing between them.
bool tsi_image_frame_allocate(ImageFrame *frame, uint32_t width, uint32_t height);
// The EXIF origin Skia's Rust EXIF reader finds in a TIFF block, or 0 for none.
int tsi_image_exif_origin(const uint8_t *data, size_t len);

extern const ImageFormat tsi_image_jpeg;
extern const ImageFormat tsi_image_png;

#endif
