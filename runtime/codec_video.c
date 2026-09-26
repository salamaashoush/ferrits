// WebCodecs' `VideoDecoder` over the decoders a page has for the royalty-free
// codecs: libvpx for VP8 and VP9 and dav1d for AV1, each opened with the
// settings Chrome's `VpxVideoDecoder` and `Dav1dVideoDecoder` open it with.
//
// A decoded picture is copied out as the frame Chrome makes of it. VP9's is
// wrapped where libvpx put it, so its coded width is the row stride, borders
// and all; VP8's is copied into a frame of its visible size rounded up to
// the sampling; AV1's coded size is its visible size. What the program sees
// of those rows is the decoder's, so the copy keeps them.

#include "media.h"

#include "except.h"

#include "dav1d/dav1d.h"
#include "vpx/vp8dx.h"
#include "vpx/vpx_decoder.h"

#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

enum { CODEC_VP8 = 1, CODEC_VP9 = 2, CODEC_AV1 = 3 };

// `VideoPixelFormat` as `lib/@tsllvm/webcodecs/video_frame.ts` numbers it.
enum { F_I420 = 0, F_I420P10 = 1, F_I420P12 = 2, F_I422 = 6, F_I422P10 = 7, F_I422P12 = 8, F_I444 = 12,
       F_I444P10 = 13, F_I444P12 = 14 };

// What `video_decoder.ts` reads for a frame, in this order.
enum {
  M_FORMAT, M_CODED_W, M_CODED_H, M_VISIBLE_W, M_VISIBLE_H, M_OFFSET, M_STRIDE = M_OFFSET + 3,
  M_PRIMARIES = M_STRIDE + 3, M_TRANSFER, M_MATRIX, M_RANGE, M_TIMESTAMP, M_COUNT,
};

typedef struct Picture {
  struct Picture *next;
  double meta[M_COUNT];
  size_t size;
  uint8_t bytes[];
} Picture;

typedef struct VideoDecoder {
  int codec;
  bool vpx_open;
  vpx_codec_ctx_t vpx;
  Dav1dContext *dav1d;
  Picture *head, *tail;
} VideoDecoder;

static void queue(VideoDecoder *d, Picture *p) {
  if (d->tail) d->tail->next = p;
  else d->head = p;
  d->tail = p;
}

static void clear(VideoDecoder *d) {
  while (d->head) {
    Picture *next = d->head->next;
    free(d->head);
    d->head = next;
  }
  d->tail = NULL;
}

static void close_codec(VideoDecoder *d) {
  if (d->vpx_open) vpx_codec_destroy(&d->vpx);
  d->vpx_open = false;
  if (d->dav1d) dav1d_close(&d->dav1d);
  d->dav1d = NULL;
}

static void release(void *state) {
  VideoDecoder *d = state;
  close_codec(d);
  clear(d);
  free(d);
}

static VideoDecoder *decoder_of(TsMediaValue *value) {
  if (!value || !value->state || value->release != release) tsi_throw_named("TypeError", "not a VideoDecoder");
  return value->state;
}

// `VideoDecoder::GetRecommendedThreadCount`: what was asked for, no more
// than the machine's processors, at least two and at most sixteen.
static int recommended_threads(int desired) {
  const long cpus = sysconf(_SC_NPROCESSORS_ONLN);
  if (cpus > 0 && desired > cpus) desired = (int)cpus;
  if (desired < 2) desired = 2;
  return desired > 16 ? 16 : desired;
}

// `InitializeVpxContext`, and for AV1 the settings `Dav1dVideoDecoder`
// opens dav1d with, both from the configuration's coded size.
static bool open_codec(VideoDecoder *d, int width, int height, bool low_delay) {
  if (d->codec == CODEC_VP8 || d->codec == CODEC_VP9) {
    int threads = 2;
    if (d->codec == CODEC_VP9) threads = width >= 3840 ? 16 : width >= 2560 ? 8 : width >= 1280 ? 4 : 2;
    vpx_codec_dec_cfg_t cfg = {.threads = (unsigned)recommended_threads(threads), .w = (unsigned)width,
                               .h = (unsigned)height};
    if (vpx_codec_dec_init(&d->vpx, d->codec == CODEC_VP9 ? vpx_codec_vp9_dx() : vpx_codec_vp8_dx(), &cfg, 0))
      return false;
    d->vpx_open = true;
    if (d->codec == CODEC_VP9 && vpx_codec_control(&d->vpx, VP9D_SET_LOOP_FILTER_OPT, 1)) return false;
    return true;
  }
  Dav1dSettings s;
  dav1d_default_settings(&s);
  const int tile = height >= 700 ? 4 : height >= 300 ? 3 : 2;
  const int frame = height >= 700 ? 3 : 2;
  s.n_threads = recommended_threads(frame * (tile + 1));
  if (low_delay) s.max_frame_delay = 1;
  s.all_layers = 0;
  s.frame_size_limit = 536870911;
  return dav1d_open(&d->dav1d, &s) == 0;
}

TsMediaValue *ts_codec_video_decoder(double codec, double width, double height, double low_delay) {
  VideoDecoder *d = calloc(1, sizeof *d);
  if (!d) tsi_throw_named("RangeError", "out of memory making a VideoDecoder");
  d->codec = (int)codec;
  if ((d->codec != CODEC_VP8 && d->codec != CODEC_VP9 && d->codec != CODEC_AV1) ||
      !open_codec(d, (int)width, (int)height, low_delay != 0)) {
    release(d);
    return (TsMediaValue *)tsi_null;
  }
  return tsi_media_value(d, release);
}

// A picture of `planes` planes, each `rows[i]` rows of `row_bytes[i]` bytes
// copied tight from `src[i]` at `stride[i]`.
static Picture *picture(int planes, const uint8_t *const *src, const ptrdiff_t *stride, const size_t *row_bytes,
                        const int *rows, const double *meta) {
  size_t size = 0;
  for (int i = 0; i < planes; i++) size += row_bytes[i] * (size_t)rows[i];
  Picture *p = calloc(1, sizeof *p + size);
  if (!p) return NULL;
  memcpy(p->meta, meta, sizeof p->meta);
  p->size = size;
  size_t at = 0;
  for (int i = 0; i < planes; i++) {
    p->meta[M_OFFSET + i] = (double)at;
    p->meta[M_STRIDE + i] = (double)row_bytes[i];
    for (int y = 0; y < rows[i]; y++, at += row_bytes[i]) {
      if (src[i]) memcpy(p->bytes + at, src[i] + (ptrdiff_t)y * stride[i], row_bytes[i]);
    }
  }
  return p;
}

// `VpxVideoDecoder::VpxDecode`'s colour space, as the H.273 numbers the
// bitstream's colour space stands for.
static void vpx_color(const vpx_image_t *img, double *meta) {
  int pri = 2, trc = 2, mtx = 2;
  switch (img->cs) {
    case VPX_CS_BT_601:
    case VPX_CS_SMPTE_170: pri = trc = mtx = 6; break;
    case VPX_CS_SMPTE_240: pri = trc = mtx = 7; break;
    case VPX_CS_BT_709: pri = trc = mtx = 1; break;
    case VPX_CS_BT_2020:
      pri = 9;
      trc = img->bit_depth >= 12 ? 15 : img->bit_depth >= 10 ? 14 : 1;
      mtx = 9;
      break;
    case VPX_CS_SRGB: pri = 1; trc = 13; mtx = 0; break;
    default: break;
  }
  meta[M_PRIMARIES] = pri;
  meta[M_TRANSFER] = trc;
  meta[M_MATRIX] = mtx;
  meta[M_RANGE] = img->range == VPX_CR_FULL_RANGE ? 2 : 1;
}

static bool vpx_output(VideoDecoder *d, const vpx_image_t *img, double timestamp) {
  const bool deep = (img->fmt & VPX_IMG_FMT_HIGHBITDEPTH) != 0;
  int format;
  switch (img->fmt) {
    case VPX_IMG_FMT_I420: format = F_I420; break;
    case VPX_IMG_FMT_I422: format = F_I422; break;
    case VPX_IMG_FMT_I444: format = F_I444; break;
    case VPX_IMG_FMT_I42016: format = img->bit_depth == 10 ? F_I420P10 : img->bit_depth == 12 ? F_I420P12 : -1; break;
    case VPX_IMG_FMT_I42216: format = img->bit_depth == 10 ? F_I422P10 : img->bit_depth == 12 ? F_I422P12 : -1; break;
    case VPX_IMG_FMT_I44416: format = img->bit_depth == 10 ? F_I444P10 : img->bit_depth == 12 ? F_I444P12 : -1; break;
    default: format = -1; break;
  }
  if (format < 0) return false;
  const int bpe = deep ? 2 : 1;
  const bool half_w = format < F_I444, half_h = format <= F_I420P12;
  // VP9 is wrapped at libvpx's stride; VP8 is copied into a frame of the
  // visible size rounded up to the sampling.
  const int coded_w = d->codec == CODEC_VP9 ? img->stride[VPX_PLANE_Y] / bpe : (int)(img->d_w + (half_w ? img->d_w & 1 : 0));
  const int coded_h = d->codec == CODEC_VP9 ? (int)img->d_h : (int)(img->d_h + (half_h ? img->d_h & 1 : 0));
  double meta[M_COUNT] = {0};
  meta[M_FORMAT] = format;
  meta[M_CODED_W] = coded_w;
  meta[M_CODED_H] = coded_h;
  meta[M_VISIBLE_W] = img->d_w;
  meta[M_VISIBLE_H] = img->d_h;
  meta[M_TIMESTAMP] = timestamp;
  vpx_color(img, meta);
  const int cw = half_w ? (coded_w + 1) / 2 : coded_w, ch = half_h ? (coded_h + 1) / 2 : coded_h;
  const uint8_t *src[3] = {img->planes[0], img->planes[1], img->planes[2]};
  const ptrdiff_t stride[3] = {img->stride[0], img->stride[1], img->stride[2]};
  const size_t row_bytes[3] = {(size_t)coded_w * (size_t)bpe, (size_t)cw * (size_t)bpe, (size_t)cw * (size_t)bpe};
  int rows[3] = {coded_h, ch, ch};
  if (d->codec == CODEC_VP8) {
    // Only the visible rows and columns come from the decoder; the rounding
    // past them is the pool frame's own memory, which starts zeroed.
    Picture *p = picture(3, (const uint8_t *const[]){NULL, NULL, NULL}, stride, row_bytes, rows, meta);
    if (!p) return false;
    const int vw[3] = {(int)img->d_w, half_w ? ((int)img->d_w + 1) / 2 : (int)img->d_w,
                       half_w ? ((int)img->d_w + 1) / 2 : (int)img->d_w};
    const int vh[3] = {(int)img->d_h, half_h ? ((int)img->d_h + 1) / 2 : (int)img->d_h,
                       half_h ? ((int)img->d_h + 1) / 2 : (int)img->d_h};
    for (int i = 0; i < 3; i++) {
      uint8_t *out = p->bytes + (size_t)p->meta[M_OFFSET + i];
      for (int y = 0; y < vh[i]; y++) memcpy(out + (size_t)y * row_bytes[i], src[i] + (ptrdiff_t)y * stride[i], (size_t)vw[i] * (size_t)bpe);
    }
    queue(d, p);
    return true;
  }
  Picture *p = picture(3, src, stride, row_bytes, rows, meta);
  if (!p) return false;
  queue(d, p);
  return true;
}

static bool vpx_decode(VideoDecoder *d, const uint8_t *data, size_t size, double timestamp) {
  if (vpx_codec_decode(&d->vpx, data, (unsigned)size, NULL, 0) != VPX_CODEC_OK) return false;
  vpx_codec_iter_t iter = NULL;
  const vpx_image_t *img = vpx_codec_get_frame(&d->vpx, &iter);
  return !img || vpx_output(d, img, timestamp);
}

// `Dav1dVideoDecoder::BindImageToVideoFrame`: the visible size is the coded
// size, and a monochrome picture gets chroma planes at the middle value.
static bool dav1d_output(VideoDecoder *d, const Dav1dPicture *pic) {
  const int bpc = pic->p.bpc, bpe = bpc > 8 ? 2 : 1;
  int format;
  switch (pic->p.layout) {
    case DAV1D_PIXEL_LAYOUT_I400:
    case DAV1D_PIXEL_LAYOUT_I420: format = bpc == 8 ? F_I420 : bpc == 10 ? F_I420P10 : F_I420P12; break;
    case DAV1D_PIXEL_LAYOUT_I422: format = bpc == 8 ? F_I422 : bpc == 10 ? F_I422P10 : F_I422P12; break;
    case DAV1D_PIXEL_LAYOUT_I444: format = bpc == 8 ? F_I444 : bpc == 10 ? F_I444P10 : F_I444P12; break;
    default: return false;
  }
  const int w = pic->p.w, h = pic->p.h;
  const bool half_w = format < F_I444, half_h = format <= F_I420P12;
  const int cw = half_w ? (w + 1) / 2 : w, ch = half_h ? (h + 1) / 2 : h;
  double meta[M_COUNT] = {0};
  meta[M_FORMAT] = format;
  meta[M_CODED_W] = w;
  meta[M_CODED_H] = h;
  meta[M_VISIBLE_W] = w;
  meta[M_VISIBLE_H] = h;
  meta[M_TIMESTAMP] = (double)pic->m.timestamp;
  meta[M_PRIMARIES] = pic->seq_hdr->pri;
  meta[M_TRANSFER] = pic->seq_hdr->trc;
  meta[M_MATRIX] = pic->seq_hdr->mtrx;
  meta[M_RANGE] = pic->seq_hdr->color_range ? 2 : 1;
  const bool mono = pic->p.layout == DAV1D_PIXEL_LAYOUT_I400;
  const uint8_t *src[3] = {pic->data[0], mono ? NULL : pic->data[1], mono ? NULL : pic->data[2]};
  const ptrdiff_t stride[3] = {pic->stride[0], pic->stride[1], pic->stride[1]};
  const size_t row_bytes[3] = {(size_t)w * (size_t)bpe, (size_t)cw * (size_t)bpe, (size_t)cw * (size_t)bpe};
  const int rows[3] = {h, ch, ch};
  Picture *p = picture(3, src, stride, row_bytes, rows, meta);
  if (!p) return false;
  if (mono) {
    uint8_t *chroma = p->bytes + (size_t)p->meta[M_OFFSET + 1];
    const size_t samples = 2 * row_bytes[1] * (size_t)ch / (size_t)bpe;
    if (bpe == 1) {
      memset(chroma, 128, samples);
    } else {
      const uint16_t mid = (uint16_t)(1 << (bpc - 1));
      for (size_t i = 0; i < samples; i++) memcpy(chroma + i * 2, &mid, 2);
    }
  }
  queue(d, p);
  return true;
}

// `Dav1dVideoDecoder::DecodeBuffer`: the data sent until dav1d has all of
// it, a picture asked for after each send, and at the end of the stream
// every picture dav1d still holds. The chunk is copied into dav1d's own
// buffer, its frame threads reading it after this returns and the chunk's
// bytes being the program's to free.
static bool dav1d_decode(VideoDecoder *d, const uint8_t *bytes, size_t size, double timestamp, bool eos) {
  Dav1dData data = {0};
  if (!eos) {
    uint8_t *copy = dav1d_data_create(&data, size);
    if (!copy) return false;
    memcpy(copy, bytes, size);
    data.m.timestamp = (int64_t)timestamp;
  }
  while (eos || data.sz) {
    if (!eos) {
      const int res = dav1d_send_data(d->dav1d, &data);
      if (res < 0 && res != DAV1D_ERR(EAGAIN)) {
        dav1d_data_unref(&data);
        return false;
      }
    }
    Dav1dPicture pic = {0};
    const int res = dav1d_get_picture(d->dav1d, &pic);
    if (res < 0) {
      if (res != DAV1D_ERR(EAGAIN)) {
        dav1d_data_unref(&data);
        return false;
      }
      if (eos) return true;
      continue;
    }
    const bool ok = dav1d_output(d, &pic);
    dav1d_picture_unref(&pic);
    if (!ok) {
      dav1d_data_unref(&data);
      return false;
    }
  }
  return true;
}

double ts_codec_video_decode(TsMediaValue *value, TsArray *bytes, double timestamp) {
  VideoDecoder *d = decoder_of(value);
  size_t len = 0;
  const uint8_t *p = tsi_media_bytes(bytes, &len);
  if (d->codec == CODEC_AV1) return dav1d_decode(d, p, len, timestamp, false) ? 1 : 0;
  return vpx_decode(d, p, len, timestamp) ? 1 : 0;
}

// The end of the stream a flush sends, then the decoder opened afresh with
// the configuration it had, which is what Chrome's `DecoderTemplate` does
// after every flush.
double ts_codec_video_flush(TsMediaValue *value, double width, double height, double low_delay) {
  VideoDecoder *d = decoder_of(value);
  if (d->codec == CODEC_AV1 && !dav1d_decode(d, NULL, 0, 0, true)) return 0;
  close_codec(d);
  return open_codec(d, (int)width, (int)height, low_delay != 0) ? 1 : 0;
}

// `Reset`: dav1d drops what it holds; libvpx keeps its state, the next chunk
// being a key frame.
void ts_codec_video_reset(TsMediaValue *value) {
  VideoDecoder *d = decoder_of(value);
  if (d->dav1d) dav1d_flush(d->dav1d);
  clear(d);
}

double ts_codec_video_next(TsMediaValue *value, TsArray *meta) {
  VideoDecoder *d = decoder_of(value);
  tsi_view_validate(meta);
  if (!d->head) return 0;
  if (meta->len >= M_COUNT) memcpy(meta->data, d->head->meta, sizeof d->head->meta);
  return (double)d->head->size;
}

void ts_codec_video_take(TsMediaValue *value, TsArray *dest) {
  VideoDecoder *d = decoder_of(value);
  tsi_view_validate(dest);
  Picture *p = d->head;
  if (!p) return;
  const size_t n = (size_t)dest->len < p->size ? (size_t)dest->len : p->size;
  if (n) memcpy(dest->data, p->bytes, n);
  d->head = p->next;
  if (!d->head) d->tail = NULL;
  free(p);
}

// ---- key frames ----------------------------------------------------------

typedef struct Bits {
  const uint8_t *p;
  size_t len, at;
} Bits;

static int bit(Bits *b) {
  if (b->at >= b->len * 8) return -1;
  const int v = (b->p[b->at / 8] >> (7 - b->at % 8)) & 1;
  b->at++;
  return v;
}

static bool leb128(const uint8_t *p, size_t len, size_t *at, uint64_t *out) {
  uint64_t v = 0;
  for (int i = 0; i < 8; i++) {
    if (*at >= len) return false;
    const uint8_t byte = p[(*at)++];
    v |= (uint64_t)(byte & 0x7f) << (i * 7);
    if (!(byte & 0x80)) {
      *out = v;
      return true;
    }
  }
  return false;
}

// Whether a temporal unit starts with a key frame, which Chrome asks
// libgav1's parser with no state of its own: so the unit has to carry its
// sequence header, and a frame shown from before it is no key frame.
static bool av1_key_frame(const uint8_t *p, size_t len) {
  size_t at = 0;
  bool have_seq = false, reduced = false;
  while (at < len) {
    const uint8_t header = p[at++];
    if (header & 0x80) return false;
    const int type = (header >> 3) & 15;
    const bool extension = (header & 4) != 0, sized = (header & 2) != 0;
    if (extension) at++;
    uint64_t size = len - at;
    if (sized && !leb128(p, len, &at, &size)) return false;
    if (at > len || size > len - at) return false;
    const uint8_t *obu = p + at;
    if (type == 1) {
      Bits b = {obu, (size_t)size, 0};
      for (int i = 0; i < 4; i++) bit(&b);
      const int r = bit(&b);
      if (r < 0) return false;
      reduced = r == 1;
      have_seq = true;
    } else if (type == 3 || type == 6) {
      if (!have_seq) return false;
      if (reduced) return true;
      Bits b = {obu, (size_t)size, 0};
      const int show_existing = bit(&b);
      if (show_existing != 0) return false;
      const int t1 = bit(&b), t0 = bit(&b);
      return t1 == 0 && t0 == 0;
    }
    at += (size_t)size;
  }
  return false;
}

double ts_codec_video_key_frame(double codec, TsArray *bytes) {
  size_t len = 0;
  const uint8_t *p = tsi_media_bytes(bytes, &len);
  const int c = (int)codec;
  if (c == CODEC_VP8 || c == CODEC_VP9) {
    vpx_codec_stream_info_t si = {.sz = sizeof si};
    const vpx_codec_err_t status =
        vpx_codec_peek_stream_info(c == CODEC_VP8 ? vpx_codec_vp8_dx() : vpx_codec_vp9_dx(), p, (unsigned)len, &si);
    return status == VPX_CODEC_OK && si.is_kf ? 1 : 0;
  }
  if (c == CODEC_AV1) return p && av1_key_frame(p, len) ? 1 : 0;
  return 1;
}
