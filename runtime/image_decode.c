// WebCodecs' `ImageDecoder` below the TypeScript: Blink's `ImageDecoderCore`
// and the part of `ImageDecoder` every format's decoder shares, ported, with
// each format's own decoder in its own unit behind `ImageFormat`. What
// `image_decoder.ts` does above this is the promise and track bookkeeping of
// `ImageDecoderExternal`; everything that decides what a frame's bytes and
// description are is here, in Blink's order, because that order is what
// decides when a page's decode fails and what it gets when it does not.
//
// A page decodes on a thread pool and resolves on the page's thread. Here the
// decode runs when `image_decoder.ts` asks for it, on the program's thread;
// the answers are the same, and what a program could observe of the
// difference is only when the promise settles relative to its own work.

#include "image_decode.h"

#include "media.h"

#include "except.h"

#include <stdlib.h>
#include <string.h>

// What `image_decoder.ts` reads back from `imageMetadata`, in this order.
enum { MD_FAILED, MD_HAS_SIZE, MD_FRAME_COUNT, MD_REPETITION, MD_BOTH, MD_COMPLETE, MD_COUNT };

// And from `imageDecode`, for the frame it made.
enum {
  FD_FORMAT, FD_CODED_W, FD_CODED_H, FD_OFFSET, FD_STRIDE = FD_OFFSET + 3, FD_TIMESTAMP = FD_STRIDE + 3,
  FD_DURATION, FD_ROTATION, FD_FLIP, FD_PRIMARIES, FD_TRANSFER, FD_MATRIX, FD_RANGE, FD_COMPLETE, FD_COUNT,
};

// `ImageDecoderCore::Status`.
enum { STATUS_OK, STATUS_NO_IMAGE, STATUS_INDEX_ERROR, STATUS_DECODE_ERROR };

// ---- pixels and frames --------------------------------------------------------

ImagePixels *tsi_image_pixels(size_t size) {
  ImagePixels *p = malloc(sizeof *p + size);
  if (!p) return NULL;
  p->rc = 1;
  p->size = size;
  return p;
}

void tsi_image_pixels_drop(ImagePixels *p) {
  if (p && --p->rc == 0) free(p);
}

bool tsi_image_frame_allocate(ImageFrame *frame, uint32_t width, uint32_t height) {
  const size_t size = (size_t)width * height * 4;
  ImagePixels *p = tsi_image_pixels(size);
  if (!p) return false;
  memset(p->bytes, 0, size);
  tsi_image_pixels_drop(frame->pixels);
  frame->pixels = p;
  frame->width = width;
  frame->height = height;
  return true;
}

// ---- ImageDecoder -------------------------------------------------------------

bool tsi_image_fail(Image *img) {
  img->failed = true;
  return false;
}

bool tsi_image_set_size(Image *img, uint32_t width, uint32_t height) {
  // `SizeCalculationMayOverflow` at four bytes a pixel.
  if ((uint64_t)width * height * 4 > INT32_MAX) return tsi_image_fail(img);
  img->width = width;
  img->height = height;
  img->size_available = true;
  return true;
}

bool tsi_image_size_available(Image *img) {
  if (img->failed || !img->format) return false;
  if (!img->size_available && img->format->decode_size) img->format->decode_size(img);
  return !img->failed && img->size_available;
}

static uint32_t frame_count(Image *img) {
  const uint32_t n = img->format->frame_count ? img->format->frame_count(img) : 1;
  if (n != img->frame_count) {
    ImageFrame *frames = realloc(img->frames, (n ? n : 1) * sizeof *frames);
    if (!frames) tsi_throw_named("RangeError", "out of memory growing an ImageDecoder's frames");
    for (uint32_t i = img->frame_count; i < n; i++) memset(&frames[i], 0, sizeof frames[i]);
    for (uint32_t i = n; i < img->frame_count; i++) tsi_image_pixels_drop(frames[i].pixels);
    img->frames = frames;
    img->frame_count = n;
  }
  return n;
}

static int repetition_count(Image *img) {
  return img->format->repetition_count ? img->format->repetition_count(img) : ANIMATION_NONE;
}

// `DecodeFrameBufferAtIndex`.
static ImageFrame *decode_frame(Image *img, uint32_t index) {
  if (index >= frame_count(img)) return NULL;
  ImageFrame *frame = &img->frames[index];
  if (frame->status != FRAME_COMPLETE) img->format->decode(img, index);
  if (frame->pixels_changed) {
    frame->pixels_changed = false;
    frame->generation++;
  }
  return frame;
}

// `ImageDecoder::SetData`, which a cleared core, with no decoder, skips.
static void set_data(Image *img) {
  if (img->failed || !img->format) return;
  if (img->format->set_data) img->format->set_data(img);
}

// ---- EXIF ------------------------------------------------------------------------

// Skia's Rust EXIF reader, which is the one Chrome runs: the origin from the
// first IFD's orientation, or from the EXIF IFD it points to, read the way
// `exif_parse.rs` reads it, which is stricter than `SkExif`'s C++ about the
// header and follows the EXIF IFD once.

static bool exif_u16(const uint8_t *data, size_t len, size_t at, bool little, uint16_t *out) {
  if (at > len || len - at < 2) return false;
  *out = little ? (uint16_t)(data[at] | data[at + 1] << 8) : (uint16_t)(data[at] << 8 | data[at + 1]);
  return true;
}

static bool exif_u32(const uint8_t *data, size_t len, size_t at, bool little, uint32_t *out) {
  if (at > len || len - at < 4) return false;
  const uint8_t *p = data + at;
  *out = little ? (uint32_t)p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24
                : (uint32_t)p[0] << 24 | (uint32_t)p[1] << 16 | (uint32_t)p[2] << 8 | (uint32_t)p[3];
  return true;
}

static void exif_ifd(const uint8_t *data, size_t len, size_t ifd, bool little, bool root, int *origin) {
  uint16_t count;
  if (!exif_u16(data, len, ifd, little, &count)) return;
  bool followed = false;
  for (size_t i = 0; i < count; i++) {
    const size_t e = ifd + 2 + i * 12;
    uint16_t tag, type, value;
    uint32_t n, field;
    if (!exif_u16(data, len, e, little, &tag) || !exif_u16(data, len, e + 2, little, &type) ||
        !exif_u32(data, len, e + 4, little, &n) || !exif_u32(data, len, e + 8, little, &field))
      break;
    if (tag == 0x0112 && !*origin && type == 3 && n == 1) {
      if (exif_u16(data, len, e + 8, little, &value) && value >= 1 && value <= 8) *origin = value;
    } else if (tag == 0x8769 && root && !followed && type == 4 && n == 1) {
      followed = true;
      exif_ifd(data, len, field, little, false, origin);
    }
  }
}

int tsi_image_exif_origin(const uint8_t *data, size_t len) {
  if (len < 8) return 0;
  bool little;
  if (data[0] == 'M' && data[1] == 'M') little = false;
  else if (data[0] == 'I' && data[1] == 'I') little = true;
  else return 0;
  uint16_t magic;
  uint32_t ifd;
  if (!exif_u16(data, len, 2, little, &magic) || magic != 0x2a || !exif_u32(data, len, 4, little, &ifd)) return 0;
  int origin = 0;
  exif_ifd(data, len, ifd, little, true, &origin);
  return origin;
}

// ---- ImageDecoderCore -----------------------------------------------------------

static const ImageFormat *format_of(int kind) {
  switch (kind) {
  case IMAGE_JPEG: return &tsi_image_jpeg;
  case IMAGE_PNG: return &tsi_image_png;
  default: return NULL;
  }
}

static void release(void *state);

static Image *image_of(TsMediaValue *value) {
  if (!value || !value->state || value->release != release) tsi_throw_named("TypeError", "not an ImageDecoder");
  return value->state;
}

// `Clear`: every frame and what was decoded of them gone, the format's
// decoder with them.
static void clear(Image *img) {
  if (img->format && img->format->release) img->format->release(img);
  for (uint32_t i = 0; i < img->frame_count; i++) tsi_image_pixels_drop(img->frames[i].pixels);
  free(img->frames);
  img->frames = NULL;
  img->frame_count = 0;
  tsi_image_pixels_drop(img->yuv);
  img->yuv = NULL;
  free(img->incomplete);
  img->incomplete = NULL;
  free(img->timestamps);
  img->timestamps = NULL;
  img->timestamp_count = 0;
  img->have_completed_rgb = img->have_completed_yuv = false;
  img->last_decoded_frame = 0;
  img->decoding_in_order = true;
  img->failed = img->size_available = false;
  img->width = img->height = 0;
  img->origin = 0;
  img->has_color = false;
  tsi_image_pixels_drop(img->out);
  img->out = NULL;
}

// `Reinitialize`: a new decoder of the same type over the same data.
static void reinitialize(Image *img, int animation) {
  clear(img);
  img->animation = animation;
  img->format = format_of(img->kind);
  set_data(img);
}

static void release(void *state) {
  Image *img = state;
  clear(img);
  free(img->data);
  free(img);
}

// The decoder for a MIME type's number, with Blink's options: whether the
// colour space is ignored, the animation option, and the desired size, 0 by
// 0 where the program gave none.
TsMediaValue *ts_image_decoder(double kind, double ignore_color, double animation, double width, double height) {
  const ImageFormat *format = format_of((int)kind);
  if (!format) return (TsMediaValue *)tsi_null;
  Image *img = calloc(1, sizeof *img);
  if (!img) tsi_throw_named("RangeError", "out of memory making an ImageDecoder");
  img->kind = (int)kind;
  img->format = format;
  img->ignore_color = ignore_color != 0;
  img->animation = (int)animation;
  img->decoding_in_order = true;
  // `CalculateMaxDecodedBytes`: four bytes a pixel of the desired size and
  // the platform's limit otherwise, which on the desktop is none, both in
  // Blink's 32-bit sizes and wrapping where Blink's arithmetic wraps.
  img->max_decoded_bytes = UINT32_MAX;
  if (width > 0 && height > 0) img->max_decoded_bytes = (uint32_t)(4u * ((uint32_t)width * (uint32_t)height));
  return tsi_media_value(img, release);
}

// `AppendData`, and `SetData` after it.
void ts_image_append(TsMediaValue *value, TsArray *bytes, double complete) {
  Image *img = image_of(value);
  size_t n = 0;
  const uint8_t *p = tsi_media_bytes(bytes, &n);
  if (n) {
    if (img->len + n > img->cap) {
      size_t cap = img->cap ? img->cap : 4096;
      while (cap < img->len + n) cap *= 2;
      uint8_t *data = realloc(img->data, cap);
      if (!data) tsi_throw_named("RangeError", "out of memory holding an image's data");
      img->data = data;
      img->cap = cap;
    }
    memcpy(img->data + img->len, p, n);
    img->len += n;
  }
  img->complete = complete != 0;
  set_data(img);
}

double ts_image_metadata(TsMediaValue *value, TsArray *meta) {
  Image *img = image_of(value);
  tsi_view_validate(meta);
  double out[MD_COUNT] = {0};
  out[MD_COMPLETE] = img->complete;
  if (!tsi_image_size_available(img)) {
    out[MD_FAILED] = img->failed || img->complete;
  } else {
    out[MD_HAS_SIZE] = 1;
    out[MD_FRAME_COUNT] = frame_count(img);
    out[MD_REPETITION] = repetition_count(img);
    out[MD_FAILED] = img->failed;
  }
  if (meta->len >= MD_COUNT) memcpy(meta->data, out, sizeof out);
  return out[MD_HAS_SIZE];
}

// `GetTimestampForFrame`: the sum of the durations before it.
static int64_t timestamp_of(Image *img, uint32_t index) {
  if (!img->timestamps) {
    img->timestamps = calloc(1, sizeof *img->timestamps);
    if (!img->timestamps) tsi_throw_named("RangeError", "out of memory");
    img->timestamp_count = 1;
  }
  if (index < img->timestamp_count) return img->timestamps[index];
  const uint32_t n = frame_count(img);
  int64_t *t = realloc(img->timestamps, n * sizeof *t);
  if (!t) tsi_throw_named("RangeError", "out of memory");
  for (uint32_t i = img->timestamp_count; i < n; i++) t[i] = t[i - 1] + img->frames[i - 1].duration_us;
  img->timestamps = t;
  img->timestamp_count = n;
  return t[index];
}

// `ImageOrientationToVideoTransformation`: EXIF's eight origins as a
// rotation clockwise and a mirror.
static void orientation(int origin, double *rotation, double *flip) {
  static const int16_t turns[9] = {0, 0, 0, 180, 180, 90, 90, 270, 270};
  static const int8_t mirrored[9] = {0, 0, 1, 0, 1, 1, 0, 1, 0};
  const int o = origin >= 1 && origin <= 8 ? origin : 1;
  *rotation = turns[o];
  *flip = mirrored[o];
}

static void describe_color(double *out, ImageColor c) {
  out[FD_PRIMARIES] = c.primaries;
  out[FD_TRANSFER] = c.transfer;
  out[FD_MATRIX] = c.matrix;
  out[FD_RANGE] = c.range;
}

// `MaybeDecodeToYuv`.
static void decode_to_yuv(Image *img) {
  const ImageFormat *f = img->format;
  const int sub = f->yuv_subsampling(img);
  const int format = sub == SUBSAMPLING_420 ? IMAGE_I420 : sub == SUBSAMPLING_422 ? IMAGE_I422
                   : sub == SUBSAMPLING_444 ? IMAGE_I444 : -1;
  if (format < 0) return;
  if (!img->yuv) {
    uint32_t w, h;
    size_t stride[3], size = 0;
    f->yuv_plane(img, 0, &w, &h, &stride[0]);
    img->yuv_width = w;
    img->yuv_height = h;
    for (int i = 1; i < 3; i++) {
      uint32_t pw, ph;
      f->yuv_plane(img, i, &pw, &ph, &stride[i]);
    }
    // `VideoFrame::Rows` of each plane at the coded height.
    const size_t chroma_rows = format == IMAGE_I420 ? (h + 1) / 2 : h;
    for (int i = 0; i < 3; i++) {
      img->yuv_offset[i] = size;
      img->yuv_stride[i] = stride[i];
      size += stride[i] * (i == 0 ? h : chroma_rows);
    }
    img->yuv = tsi_image_pixels(size);
    if (!img->yuv) return;
    img->yuv_format = format;
  }
  uint8_t *planes[3];
  for (int i = 0; i < 3; i++) planes[i] = img->yuv->bytes + img->yuv_offset[i];
  if (!f->decode_to_yuv(img, planes, img->yuv_stride) || img->failed) return;
  img->have_completed_yuv = true;
  img->yuv_color = f->yuv_color(img);
}

static double hand_over(Image *img, ImagePixels *p) {
  p->rc++;
  tsi_image_pixels_drop(img->out);
  img->out = p;
  return STATUS_OK;
}

// `ImageDecoderCore::Decode`: a status, and for a frame its description in
// `meta` and its bytes waiting for `imageTake`.
double ts_image_decode(TsMediaValue *value, double frame_index, double complete_only, TsArray *meta) {
  Image *img = image_of(value);
  tsi_view_validate(meta);
  const uint32_t index = (uint32_t)frame_index;
  double out[FD_COUNT] = {0};
  if (img->failed) return STATUS_DECODE_ERROR;
  if (!tsi_image_size_available(img)) return STATUS_NO_IMAGE;
  if (img->complete && index >= frame_count(img)) return STATUS_INDEX_ERROR;
  orientation(img->origin, &out[FD_ROTATION], &out[FD_FLIP]);
  // YUV is only known to be possible for some formats once all the data is
  // there, and an animated image never is.
  const ImageFormat *f = img->format;
  if (f->can_decode_to_yuv && f->can_decode_to_yuv(img) && !img->have_completed_rgb && index == 0) {
    if (!img->have_completed_yuv) {
      decode_to_yuv(img);
      if (img->failed) return STATUS_DECODE_ERROR;
    }
    if (img->have_completed_yuv) {
      out[FD_FORMAT] = img->yuv_format;
      out[FD_CODED_W] = img->yuv_width;
      out[FD_CODED_H] = img->yuv_height;
      for (int i = 0; i < 3; i++) {
        out[FD_OFFSET + i] = (double)img->yuv_offset[i];
        out[FD_STRIDE + i] = (double)img->yuv_stride[i];
      }
      out[FD_TIMESTAMP] = (double)timestamp_of(img, 0);
      out[FD_DURATION] = -1;
      describe_color(out, img->yuv_color);
      out[FD_COMPLETE] = 1;
      if (meta->len >= FD_COUNT) memcpy(meta->data, out, sizeof out);
      return hand_over(img, img->yuv);
    }
  }
  ImageFrame *frame = decode_frame(img, index);
  if (img->failed) return STATUS_DECODE_ERROR;
  if (!frame || frame->status == FRAME_EMPTY || !frame->pixels) return STATUS_NO_IMAGE;
  img->have_completed_rgb = true;
  const bool complete = frame->status == FRAME_COMPLETE;
  if (!complete && complete_only != 0) return STATUS_NO_IMAGE;
  if (!complete) {
    if (!img->incomplete) {
      img->incomplete = calloc(img->frame_count, sizeof *img->incomplete);
      if (!img->incomplete) tsi_throw_named("RangeError", "out of memory");
    }
    // A generation of 0 is never seen here: a frame's first pixels made it 1.
    if (img->incomplete[index] == frame->generation) return STATUS_NO_IMAGE;
    img->incomplete[index] = frame->generation;
  } else if (img->incomplete) {
    img->incomplete[index] = 0;
  }
  out[FD_FORMAT] = frame->has_alpha ? IMAGE_BGRA : IMAGE_BGRX;
  out[FD_CODED_W] = frame->width;
  out[FD_CODED_H] = frame->height;
  out[FD_STRIDE] = (double)frame->width * 4;
  out[FD_TIMESTAMP] = (double)timestamp_of(img, index);
  out[FD_DURATION] = frame_count(img) > 1 || repetition_count(img) != ANIMATION_NONE ? (double)frame->duration_us : -1;
  // The embedded profile's colour space, or none, which a frame of RGB
  // reads as sRGB.
  if (img->has_color) describe_color(out, img->color);
  out[FD_COMPLETE] = complete;
  if (img->decoding_in_order) {
    if (img->last_decoded_frame != index && (img->last_decoded_frame + 1) % img->frame_count != index)
      img->decoding_in_order = false;
    img->last_decoded_frame = index;
  }
  if (meta->len >= FD_COUNT) memcpy(meta->data, out, sizeof out);
  return hand_over(img, frame->pixels);
}

static void release_pixels(void *p) { tsi_image_pixels_drop(p); }

// The frame the last decode made, as a `Uint8Array` over the decoder's own
// bytes: the program's frame and the decoder's cache share them, as a page's
// `VideoFrame` wraps the decoder's bitmap, and neither ever writes to them.
TsArray *ts_image_take(TsMediaValue *value) {
  Image *img = image_of(value);
  ImagePixels *p = img->out;
  if (!p) tsi_throw_named("InvalidStateError", "no decoded image to take");
  img->out = NULL;
  TsBuffer *buffer = tsi_buffer_external(p->bytes, (int64_t)p->size, release_pixels, p, NULL);
  TsArray *view = tsi_buffer_view_at(buffer, 1, 0, (int64_t)p->size, 1);
  ts_buffer_drop(buffer);
  return view;
}

// `Reinitialize` with the selected track's animation option.
void ts_image_reinitialize(TsMediaValue *value, double animation) { reinitialize(image_of(value), (int)animation); }

// `Clear`, where no track is selected.
void ts_image_clear(TsMediaValue *value) {
  Image *img = image_of(value);
  clear(img);
  img->format = NULL;
}
