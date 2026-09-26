// WebCodecs' `VideoEncoder` over libvpx for VP8 and VP9, configured the way
// Chrome's `VpxVideoEncoder` configures it: one pass, no lag, real time at a
// fixed speed, the bitrate and the thread count from the frame's area, VP9's
// tile columns from its width, and temporal layers where a scalability mode
// asks for them. What a program hands `encode` has already been converted to
// the planes libvpx takes, at the configured size, by `video_convert.c`.

#include "media.h"

#include "except.h"

#include "vpx/vp8cx.h"
#include "vpx/vpx_encoder.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

enum { CODEC_VP8 = 1, CODEC_VP9 = 2 };
enum { MODE_VARIABLE = 0, MODE_CONSTANT = 1, MODE_QUANTIZER = 2 };
enum { HINT_NONE = 0, HINT_SCREEN = 1 };

// What `video_encoder.ts` hands `open` and `change`, in this order.
enum {
  O_CODEC, O_PROFILE, O_WIDTH, O_HEIGHT, O_BITRATE, O_MODE, O_FRAMERATE, O_REALTIME, O_HINT, O_LAYERS,
  O_STATUS, O_COUNT,
};

// What `encode` is handed with the planes.
enum {
  E_FORMAT, E_OFFSET, E_STRIDE = E_OFFSET + 3, E_KEY = E_STRIDE + 3, E_QUANTIZER, E_DURATION, E_TIMESTAMP,
  E_PRIMARIES, E_TRANSFER, E_MATRIX, E_RANGE, E_COUNT,
};

// What `next` answers for a packet.
enum { P_KEY, P_TEMPORAL, P_TIMESTAMP, P_PRIMARIES, P_TRANSFER, P_MATRIX, P_RANGE, P_COUNT };

// `VideoPixelFormat` as `lib/@tsllvm/webcodecs/video_frame.ts` numbers the
// four libvpx is handed.
enum { F_I420 = 0, F_I420P10 = 1, F_I444 = 12, F_I444P10 = 13, F_NV12 = 18 };

// A status `open` and `change` write back, which `video_encoder.ts` words
// as Chrome's `done_callback` does.
enum { S_OK = 0, S_UNSUPPORTED_PROFILE = 1, S_UNSUPPORTED_CONFIG = 2, S_INITIALIZATION = 3 };

typedef struct Packet {
  struct Packet *next;
  double meta[P_COUNT];
  size_t size;
  uint8_t bytes[];
} Packet;

typedef struct VideoEncoder {
  vpx_codec_ctx_t ctx;
  vpx_codec_enc_cfg_t cfg;
  bool open;
  int codec, profile;
  int original_w, original_h;
  double framerate;
  int svc_index;
  // The last frame's colour space as the four H.273 numbers, with an invalid
  // member nought and an invalid matrix -1, which is how it starts.
  double color[4];
  // Chrome's `vpx_image_`, which outlives a frame: the colour space it was
  // told stays on it until a change of format or size remakes it, and a
  // remade image has neither.
  vpx_image_t img;
  Packet *head, *tail;
} VideoEncoder;

static const vpx_enc_frame_flags_t VP8_UPDATE_NOTHING = VP8_EFLAG_NO_UPD_ARF | VP8_EFLAG_NO_UPD_GF | VP8_EFLAG_NO_UPD_LAST;

static const vpx_enc_frame_flags_t VP8_TWO_LAYERS[] = {
  VP8_EFLAG_NO_REF_GF | VP8_EFLAG_NO_REF_ARF | VP8_EFLAG_NO_UPD_GF | VP8_EFLAG_NO_UPD_ARF,
  VP8_UPDATE_NOTHING | VP8_EFLAG_NO_REF_ARF | VP8_EFLAG_NO_REF_GF,
};

static const vpx_enc_frame_flags_t VP8_THREE_LAYERS[] = {
  VP8_EFLAG_NO_REF_GF | VP8_EFLAG_NO_REF_ARF | VP8_EFLAG_NO_UPD_GF | VP8_EFLAG_NO_UPD_ARF,
  VP8_UPDATE_NOTHING | VP8_EFLAG_NO_REF_ARF | VP8_EFLAG_NO_REF_GF,
  VP8_EFLAG_NO_REF_GF | VP8_EFLAG_NO_REF_ARF | VP8_EFLAG_NO_UPD_ARF | VP8_EFLAG_NO_UPD_LAST,
  VP8_UPDATE_NOTHING | VP8_EFLAG_NO_REF_ARF,
};

static void clear(VideoEncoder *e) {
  while (e->head) {
    Packet *next = e->head->next;
    free(e->head);
    e->head = next;
  }
  e->tail = NULL;
}

static void release(void *state) {
  VideoEncoder *e = state;
  if (e->open) vpx_codec_destroy(&e->ctx);
  clear(e);
  free(e);
}

static VideoEncoder *encoder_of(TsMediaValue *value) {
  if (!value || !value->state || value->release != release) tsi_throw_named("TypeError", "not a VideoEncoder");
  return value->state;
}

// `GetNumberOfThreadsForSoftwareEncoding`: one below VGA, more with the
// area, no more than the machine has.
static unsigned threads_for(int width, int height) {
  const long long area = (long long)width * height;
  int desired = area >= 3840LL * 2160 ? 16 : area >= 1920LL * 1080 ? 8 : area >= 1280LL * 720 ? 4
    : area >= 640LL * 480 ? 2 : 1;
  const long cpus = sysconf(_SC_NPROCESSORS_ONLN);
  if (cpus > 0 && desired > cpus) desired = (int)cpus;
  return (unsigned)desired;
}

// `GetDefaultVideoEncodeBitrate`: two megabits for 720p at 30 frames, scaled
// by the area and the rate.
static unsigned default_bitrate(int width, int height, double framerate) {
  unsigned rate = framerate < 1 ? 1 : framerate > 300 ? 300 : (unsigned)framerate;
  unsigned long long area = (unsigned long long)width * (unsigned long long)height;
  if (area < 1) area = 1;
  if (area > 8000ULL * 8000) area = 8000ULL * 8000;
  unsigned long long result = 2000000ULL * rate * area / (1280ULL * 720 * 30);
  if (result < 10000) result = 10000;
  if (result > 0xffffffffULL) result = 0xffffffffULL;
  return (unsigned)result;
}

// `SetUpVpxConfig`.
static int set_up(vpx_codec_enc_cfg_t *cfg, const double *o) {
  const int width = (int)o[O_WIDTH], height = (int)o[O_HEIGHT];
  if (width <= 0 || height <= 0) return S_UNSUPPORTED_CONFIG;
  cfg->g_pass = VPX_RC_ONE_PASS;
  cfg->g_lag_in_frames = 0;
  cfg->rc_max_quantizer = 58;
  cfg->rc_min_quantizer = 2;
  if ((int)o[O_CODEC] == CODEC_VP8 && (int)o[O_HINT] == HINT_SCREEN) cfg->rc_min_quantizer = 12;
  cfg->rc_resize_allowed = 0;
  cfg->rc_undershoot_pct = 50;
  cfg->rc_overshoot_pct = 50;
  cfg->rc_buf_initial_sz = 600;
  cfg->rc_buf_optimal_sz = 600;
  cfg->rc_buf_sz = 1000;
  // The drop threshold a real-time encoder would take is Chrome's behind a
  // feature it ships off, so nothing is dropped either way.
  cfg->rc_dropframe_thresh = 0;
  cfg->g_timebase.num = 1;
  cfg->g_timebase.den = 1000000;
  cfg->g_threads = threads_for(width, height);
  cfg->rc_end_usage = VPX_VBR;
  cfg->rc_target_bitrate = default_bitrate(width, height, o[O_FRAMERATE]) / 1000;
  const int mode = (int)o[O_MODE];
  if (mode >= 0) {
    if (mode == MODE_CONSTANT) cfg->rc_end_usage = VPX_CBR;
    if (mode == MODE_QUANTIZER) {
      cfg->rc_end_usage = VPX_CBR;
      cfg->rc_max_quantizer = 63;
      cfg->rc_min_quantizer = 0;
    }
    if (mode != MODE_QUANTIZER && o[O_BITRATE] > 0) cfg->rc_target_bitrate = (unsigned)(o[O_BITRATE] / 1000);
  }
  cfg->g_w = (unsigned)width;
  cfg->g_h = (unsigned)height;
  const int layers = (int)o[O_LAYERS];
  if (layers == 2) {
    cfg->ts_number_layers = 2;
    cfg->ts_periodicity = 2;
    cfg->ts_layer_id[0] = 0;
    cfg->ts_layer_id[1] = 1;
    cfg->ts_rate_decimator[0] = 2;
    cfg->ts_rate_decimator[1] = 1;
    cfg->layer_target_bitrate[0] = cfg->ts_target_bitrate[0] = 60 * cfg->rc_target_bitrate / 100;
    cfg->layer_target_bitrate[1] = cfg->ts_target_bitrate[1] = cfg->rc_target_bitrate;
    cfg->temporal_layering_mode = VP9E_TEMPORAL_LAYERING_MODE_0101;
    cfg->g_error_resilient = VPX_ERROR_RESILIENT_DEFAULT;
  } else if (layers == 3) {
    cfg->ts_number_layers = 3;
    cfg->ts_periodicity = 4;
    cfg->ts_layer_id[0] = 0;
    cfg->ts_layer_id[1] = 2;
    cfg->ts_layer_id[2] = 1;
    cfg->ts_layer_id[3] = 2;
    cfg->ts_rate_decimator[0] = 4;
    cfg->ts_rate_decimator[1] = 2;
    cfg->ts_rate_decimator[2] = 1;
    cfg->layer_target_bitrate[0] = cfg->ts_target_bitrate[0] = 50 * cfg->rc_target_bitrate / 100;
    cfg->layer_target_bitrate[1] = cfg->ts_target_bitrate[1] = 70 * cfg->rc_target_bitrate / 100;
    cfg->layer_target_bitrate[2] = cfg->ts_target_bitrate[2] = cfg->rc_target_bitrate;
    cfg->temporal_layering_mode = VP9E_TEMPORAL_LAYERING_MODE_0212;
    cfg->g_error_resilient = VPX_ERROR_RESILIENT_DEFAULT;
  }
  return S_OK;
}

static vpx_svc_extra_cfg_t svc_extra(const vpx_codec_enc_cfg_t *cfg) {
  vpx_svc_extra_cfg_t out;
  memset(&out, 0, sizeof out);
  out.temporal_layering_mode = cfg->temporal_layering_mode;
  for (unsigned i = 0; i < cfg->ts_number_layers; i++) {
    out.scaling_factor_num[i] = 1;
    out.scaling_factor_den[i] = 1;
    out.max_quantizers[i] = (int)cfg->rc_max_quantizer;
    out.min_quantizers[i] = (int)cfg->rc_min_quantizer;
  }
  return out;
}

// `VpxVideoEncoder::Initialize`, with the status its done callback would
// have been run with written into the options.
TsMediaValue *ts_codec_venc_open(TsArray *options) {
  tsi_view_validate(options);
  if (options->len < O_COUNT) tsi_throw_named("TypeError", "encoder options are too short");
  double *o = (double *)(void *)options->data;
  const int codec = (int)o[O_CODEC], profile = (int)o[O_PROFILE];
  vpx_codec_iface_t *iface = NULL;
  bool vp9 = false;
  if (codec == CODEC_VP8) iface = vpx_codec_vp8_cx();
  else if (codec == CODEC_VP9 && (profile <= 1 || (vpx_codec_get_caps(vpx_codec_vp9_cx()) & VPX_CODEC_CAP_HIGHBITDEPTH))) {
    vp9 = true;
    iface = vpx_codec_vp9_cx();
  }
  if (!iface) {
    o[O_STATUS] = S_UNSUPPORTED_PROFILE;
    return NULL;
  }
  VideoEncoder *e = calloc(1, sizeof *e);
  if (!e) tsi_throw_named("RangeError", "out of memory making a VideoEncoder");
  e->codec = codec;
  e->profile = profile;
  e->color[2] = -1;
  if (vpx_codec_enc_config_default(iface, &e->cfg, 0) != VPX_CODEC_OK) {
    release(e);
    o[O_STATUS] = S_INITIALIZATION;
    return NULL;
  }
  e->cfg.g_profile = (unsigned)(vp9 ? profile : 0);
  e->cfg.g_bit_depth = vp9 && profile >= 2 ? VPX_BITS_10 : VPX_BITS_8;
  e->cfg.g_input_bit_depth = vp9 && profile >= 2 ? 10 : 8;
  const int status = set_up(&e->cfg, o);
  if (status != S_OK) {
    release(e);
    o[O_STATUS] = status;
    return NULL;
  }
  if (vpx_codec_enc_init(&e->ctx, iface, &e->cfg, e->cfg.g_bit_depth == VPX_BITS_8 ? 0 : VPX_CODEC_USE_HIGHBITDEPTH)
      != VPX_CODEC_OK) {
    release(e);
    o[O_STATUS] = S_INITIALIZATION;
    return NULL;
  }
  e->open = true;
  if (vpx_codec_control(&e->ctx, VP8E_SET_CPUUSED, vp9 ? 7 : -6) != VPX_CODEC_OK) {
    release(e);
    o[O_STATUS] = S_INITIALIZATION;
    return NULL;
  }
  if (vp9) {
    const unsigned tiles = (e->cfg.g_w + 255) / 256;
    int log2_tiles = (int)log2((double)tiles);
    if (log2_tiles > 6) log2_tiles = 6;
    if (vpx_codec_control(&e->ctx, VP9E_SET_TILE_COLUMNS, log2_tiles) != VPX_CODEC_OK) {
      release(e);
      o[O_STATUS] = S_INITIALIZATION;
      return NULL;
    }
    vpx_codec_control(&e->ctx, VP9E_SET_ROW_MT, 1);
    if (e->cfg.ts_number_layers > 1) {
      vpx_svc_extra_cfg_t svc = svc_extra(&e->cfg);
      vpx_codec_control(&e->ctx, VP9E_SET_SVC_PARAMETERS, &svc);
      if (vpx_codec_control(&e->ctx, VP9E_SET_SVC, 1) != VPX_CODEC_OK) {
        release(e);
        o[O_STATUS] = S_INITIALIZATION;
        return NULL;
      }
    }
    if (e->cfg.rc_end_usage == VPX_CBR) vpx_codec_control(&e->ctx, VP9E_SET_AQ_MODE, 3);
  }
  unsigned static_thresh = 1;
  if ((int)o[O_HINT] == HINT_SCREEN) {
    if (vp9) {
      vpx_codec_control(&e->ctx, VP9E_SET_TUNE_CONTENT, VP9E_CONTENT_SCREEN);
    } else {
      static_thresh = 100;
      vpx_codec_control(&e->ctx, VP8E_SET_SCREEN_CONTENT_MODE, 1);
    }
  }
  vpx_codec_control(&e->ctx, VP8E_SET_STATIC_THRESHOLD, static_thresh);
  vpx_codec_control(&e->ctx, VP8E_SET_MAX_INTRA_BITRATE_PCT, 600);
  e->original_w = (int)e->cfg.g_w;
  e->original_h = (int)e->cfg.g_h;
  e->framerate = o[O_FRAMERATE];
  o[O_STATUS] = S_OK;
  return tsi_media_value(e, release);
}

// `ChangeOptions`: the same encoder with a new configuration, where libvpx
// takes it; VP9 refuses a size larger than the one it was opened at.
double ts_codec_venc_change(TsMediaValue *value, TsArray *options) {
  VideoEncoder *e = encoder_of(value);
  tsi_view_validate(options);
  if (options->len < O_COUNT) tsi_throw_named("TypeError", "encoder options are too short");
  double *o = (double *)(void *)options->data;
  if (e->codec == CODEC_VP9 && ((int)o[O_WIDTH] > e->original_w || (int)o[O_HEIGHT] > e->original_h)) {
    o[O_STATUS] = S_UNSUPPORTED_CONFIG;
    return 0;
  }
  vpx_codec_enc_cfg_t cfg = e->cfg;
  const int status = set_up(&cfg, o);
  if (status != S_OK) {
    o[O_STATUS] = status;
    return 0;
  }
  vpx_codec_err_t error = vpx_codec_enc_config_set(&e->ctx, &cfg);
  if (e->codec == CODEC_VP9 && error == VPX_CODEC_OK && cfg.ts_number_layers > 1) {
    vpx_svc_extra_cfg_t svc = svc_extra(&cfg);
    vpx_codec_control(&e->ctx, VP9E_SET_SVC_PARAMETERS, &svc);
    error = vpx_codec_control(&e->ctx, VP9E_SET_SVC, 1);
  }
  if (error != VPX_CODEC_OK) {
    o[O_STATUS] = S_UNSUPPORTED_CONFIG;
    return 0;
  }
  e->cfg = cfg;
  e->framerate = o[O_FRAMERATE];
  o[O_STATUS] = S_OK;
  return 1;
}

// The libvpx colour space and range for the H.273 numbers `video_frame.ts`
// keeps, read as the `gfx::ColorSpace` IDs `UpdateEncoderColorSpace`
// switches on: primaries 1 BT.709, 5 BT.470BG, 6 SMPTE 170M, 7 SMPTE 240M, 9
// BT.2020, matrix 0 RGB, range 2 full and 1 limited.
static vpx_color_space_t space_of(const double *color) {
  const int primaries = (int)color[0], matrix = (int)color[2];
  if (primaries == 1) return matrix == 0 ? VPX_CS_SRGB : VPX_CS_BT_709;
  if (primaries == 9) return VPX_CS_BT_2020;
  if (primaries == 6) return VPX_CS_SMPTE_170;
  if (primaries == 7) return VPX_CS_SMPTE_240;
  if (primaries == 5) return VPX_CS_BT_601;
  return VPX_CS_UNKNOWN;
}

// `UpdateEncoderColorSpace`, which Chrome runs only when the frame's colour
// space changed: the image carries it, and VP9 is told.
static void update_color(VideoEncoder *e) {
  const vpx_color_space_t cs = space_of(e->color);
  if (cs != VPX_CS_UNKNOWN) {
    e->img.cs = cs;
    if (e->codec == CODEC_VP9) vpx_codec_control(&e->ctx, VP9E_SET_COLOR_SPACE, (int)cs);
  }
  const int range = (int)e->color[3];
  if (range == 1 || range == 2) {
    e->img.range = range == 2 ? VPX_CR_FULL_RANGE : VPX_CR_STUDIO_RANGE;
    if (e->codec == CODEC_VP9) vpx_codec_control(&e->ctx, VP9E_SET_COLOR_RANGE, (int)e->img.range);
  }
}

// `RecreateVpxImageIfNeeded`.
static bool image_for(VideoEncoder *e, vpx_img_fmt_t fmt) {
  if (e->img.fmt == fmt && e->img.d_w == e->cfg.g_w && e->img.d_h == e->cfg.g_h) return true;
  // Planes are set for each frame, so the image is wrapped around a byte
  // nothing reads, as Chrome wraps it, to make no allocation.
  static uint8_t unused;
  if (!vpx_img_wrap(&e->img, fmt, e->cfg.g_w, e->cfg.g_h, 1, &unused)) return false;
  e->img.bit_depth = (fmt & VPX_IMG_FMT_HIGHBITDEPTH) ? 16 : 8;
  return true;
}

// `QIndexToQuantizer` for VP9, whose quantizer is a 0 to 63 range over the
// 0 to 255 index a program gives, taken as the byte Chrome's signature is.
static int quantizer_of(uint8_t q) {
  if (q <= 244) return (q + 3) / 4;
  if (q <= 249) return 62;
  return 63;
}

// `VpxVideoEncoder::Encode` over planes already at the configured size.
double ts_codec_venc_encode(TsMediaValue *value, TsArray *planes, TsArray *meta) {
  VideoEncoder *e = encoder_of(value);
  tsi_view_validate(planes);
  uint8_t *bytes = (uint8_t *)planes->data;
  tsi_view_validate(meta);
  if (meta->len < E_COUNT) tsi_throw_named("TypeError", "encode metadata is too short");
  const double *m = (const double *)(const void *)meta->data;
  const int format = (int)m[E_FORMAT];
  vpx_img_fmt_t fmt = format == F_NV12 ? VPX_IMG_FMT_NV12 : format == F_I444 ? VPX_IMG_FMT_I444
    : format == F_I420P10 ? VPX_IMG_FMT_I42016 : format == F_I444P10 ? VPX_IMG_FMT_I44416 : VPX_IMG_FMT_I420;
  if (!image_for(e, fmt)) return 0;
  vpx_image_t img = e->img;
  img.planes[VPX_PLANE_Y] = bytes + (size_t)m[E_OFFSET];
  img.stride[VPX_PLANE_Y] = (int)m[E_STRIDE];
  if (format == F_NV12) {
    img.planes[VPX_PLANE_U] = bytes + (size_t)m[E_OFFSET + 1];
    img.planes[VPX_PLANE_V] = img.planes[VPX_PLANE_U] + 1;
    img.stride[VPX_PLANE_U] = img.stride[VPX_PLANE_V] = (int)m[E_STRIDE + 1];
  } else {
    img.planes[VPX_PLANE_U] = bytes + (size_t)m[E_OFFSET + 1];
    img.planes[VPX_PLANE_V] = bytes + (size_t)m[E_OFFSET + 2];
    img.stride[VPX_PLANE_U] = (int)m[E_STRIDE + 1];
    img.stride[VPX_PLANE_V] = (int)m[E_STRIDE + 2];
  }
  bool key = m[E_KEY] != 0;
  const double color[4] = {m[E_PRIMARIES], m[E_TRANSFER], m[E_MATRIX], m[E_RANGE]};
  if (memcmp(color, e->color, sizeof color) != 0) {
    memcpy(e->color, color, sizeof color);
    key = true;
    update_color(e);
    img.cs = e->img.cs;
    img.range = e->img.range;
  }
  vpx_enc_frame_flags_t flags = key ? VPX_EFLAG_FORCE_KF : 0;
  int temporal = 0;
  const bool layered = e->cfg.ts_number_layers > 1;
  if (layered) {
    if (key) e->svc_index = 0;
    const unsigned at = (unsigned)e->svc_index % e->cfg.ts_periodicity;
    temporal = (int)e->cfg.ts_layer_id[at];
    if (e->codec == CODEC_VP8) {
      flags |= e->cfg.ts_number_layers == 2 ? VP8_TWO_LAYERS[at] : VP8_THREE_LAYERS[at];
      vpx_codec_control(&e->ctx, VP8E_SET_TEMPORAL_LAYER_ID, temporal);
    }
  }
  if (m[E_QUANTIZER] >= 0) {
    int q = quantizer_of((uint8_t)lround(m[E_QUANTIZER]));
    if (q < (int)e->cfg.rc_min_quantizer) q = (int)e->cfg.rc_min_quantizer;
    if (q > (int)e->cfg.rc_max_quantizer) q = (int)e->cfg.rc_max_quantizer;
    vpx_codec_control(&e->ctx, VP9E_SET_QUANTIZER_ONE_PASS, q);
  }
  if (vpx_codec_encode(&e->ctx, &img, 0, (unsigned long)m[E_DURATION], flags, VPX_DL_REALTIME) != VPX_CODEC_OK)
    return 0;
  vpx_codec_iter_t iter = NULL;
  const vpx_codec_cx_pkt_t *pkt;
  bool emitted = false;
  while ((pkt = vpx_codec_get_cx_data(&e->ctx, &iter))) {
    if (pkt->kind != VPX_CODEC_CX_FRAME_PKT) continue;
    Packet *p = malloc(sizeof *p + pkt->data.frame.sz);
    if (!p) tsi_throw_named("RangeError", "out of memory holding an encoded frame");
    p->next = NULL;
    p->size = pkt->data.frame.sz;
    memcpy(p->bytes, pkt->data.frame.buf, p->size);
    const bool is_key = (pkt->data.frame.flags & VPX_FRAME_IS_KEY) != 0;
    p->meta[P_KEY] = is_key ? 1 : 0;
    p->meta[P_TEMPORAL] = is_key ? 0 : temporal;
    p->meta[P_TIMESTAMP] = m[E_TIMESTAMP];
    memcpy(&p->meta[P_PRIMARIES], color, sizeof color);
    if (e->tail) e->tail->next = p;
    else e->head = p;
    e->tail = p;
    if (layered && is_key) e->svc_index = 0;
    emitted = true;
  }
  if (layered && emitted) e->svc_index++;
  return 1;
}

double ts_codec_venc_next(TsMediaValue *value, TsArray *meta) {
  VideoEncoder *e = encoder_of(value);
  tsi_view_validate(meta);
  if (!e->head) return 0;
  if (meta->len >= P_COUNT) memcpy(meta->data, e->head->meta, sizeof e->head->meta);
  return (double)e->head->size;
}

void ts_codec_venc_take(TsMediaValue *value, TsArray *dest) {
  VideoEncoder *e = encoder_of(value);
  tsi_view_validate(dest);
  Packet *p = e->head;
  if (!p) return;
  const size_t n = (size_t)dest->len < p->size ? (size_t)dest->len : p->size;
  if (n) memcpy(dest->data, p->bytes, n);
  e->head = p->next;
  if (!e->head) e->tail = NULL;
  free(p);
}
