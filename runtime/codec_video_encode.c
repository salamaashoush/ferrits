// WebCodecs' `VideoEncoder` over libvpx for VP8 and VP9, configured the way
// Chrome's `VpxVideoEncoder` configures it: one pass, no lag, real time at a
// fixed speed, the bitrate and the thread count from the frame's area, VP9's
// tile columns from its width, and temporal layers where a scalability mode
// asks for them. AV1 is libaom under `Av1VideoEncoder`'s configuration, which
// is the same shape with its own numbers and tiles from the thread count, and
// H.264 is OpenH264 under `OpenH264VideoEncoder`'s, with slices for threads
// and the stream written as length-prefixed units unless Annex B was asked.
// What a program hands `encode` has already been converted to the planes the
// codec takes, at the configured size, by `video_convert.c`.

#include "media.h"

#include "except.h"

#include "h264_avc.h"

#include "aom/aom_encoder.h"
#include "aom/aomcx.h"
#include "vpx/vp8cx.h"
#include "vpx/vpx_encoder.h"
#include "wels/codec_api.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

enum { CODEC_VP8 = 1, CODEC_VP9 = 2, CODEC_AV1 = 3, CODEC_H264 = 4 };
enum { MODE_VARIABLE = 0, MODE_CONSTANT = 1, MODE_QUANTIZER = 2 };
enum { HINT_NONE = 0, HINT_SCREEN = 1 };

// What `video_encoder.ts` hands `open` and `change`, in this order.
enum {
  O_CODEC, O_PROFILE, O_WIDTH, O_HEIGHT, O_BITRATE, O_MODE, O_FRAMERATE, O_REALTIME, O_HINT, O_LAYERS,
  O_ANNEXB, O_STATUS, O_COUNT,
};

// What `encode` is handed with the planes.
enum {
  E_FORMAT, E_OFFSET, E_STRIDE = E_OFFSET + 3, E_KEY = E_STRIDE + 3, E_QUANTIZER, E_DURATION, E_TIMESTAMP,
  E_PRIMARIES, E_TRANSFER, E_MATRIX, E_RANGE, E_WIDTH, E_HEIGHT, E_COUNT,
};

// What `next` answers for a packet, the last being the size of the decoder
// description that came with it, which `take` writes after the chunk.
enum { P_KEY, P_TEMPORAL, P_TIMESTAMP, P_PRIMARIES, P_TRANSFER, P_MATRIX, P_RANGE, P_DESCRIPTION, P_COUNT };

// `VideoPixelFormat` as `lib/@ferrits/webcodecs/video_frame.ts` numbers the
// four libvpx is handed.
enum { F_I420 = 0, F_I420P10 = 1, F_I444 = 12, F_I444P10 = 13, F_NV12 = 18 };

// A status `open` and `change` write back, which `video_encoder.ts` words
// as Chrome's `done_callback` does.
enum { S_OK = 0, S_UNSUPPORTED_PROFILE = 1, S_UNSUPPORTED_CONFIG = 2, S_INITIALIZATION = 3 };

typedef struct Packet {
  struct Packet *next;
  double meta[P_COUNT];
  size_t size, description;
  uint8_t bytes[];
} Packet;

typedef struct VideoEncoder {
  vpx_codec_ctx_t ctx;
  vpx_codec_enc_cfg_t cfg;
  aom_codec_ctx_t actx;
  aom_codec_enc_cfg_t acfg;
  aom_svc_params_t svc;
  // The presentation times libaom is given, a sum of durations in
  // milliseconds, so a program's timestamps do not steer its rate control.
  int64_t artificial;
  // `manual_reference_buffer_control`, which a scalability mode of "manual"
  // asks for and which only libaom acts on.
  bool manual;
  // OpenH264, the options it was last configured with, which a change of
  // colour space configures it with again, and the converter to
  // length-prefixed units where Annex B was not asked for.
  ISVCEncoder *h264;
  bool h264_initialized;
  double options[O_COUNT];
  TsiAvc *avc;
  // The frame's layers gathered into one chunk, kept between frames.
  uint8_t *gather;
  size_t gather_cap;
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
  if (e->h264) {
    if (e->h264_initialized) (*e->h264)->Uninitialize(e->h264);
    WelsDestroySVCEncoder(e->h264);
  }
  tsi_avc_free(e->avc);
  free(e->gather);
  if (e->open && e->codec == CODEC_AV1) aom_codec_destroy(&e->actx);
  else if (e->open) vpx_codec_destroy(&e->ctx);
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

// `SetUpAomConfig`, for the two profiles libaom is built for here; the
// third is refused before it reaches this.
static int av1_set_up(aom_codec_enc_cfg_t *cfg, aom_svc_params_t *svc, int profile, const double *o) {
  const int width = (int)o[O_WIDTH], height = (int)o[O_HEIGHT];
  if (width <= 0 || height <= 0) return S_UNSUPPORTED_CONFIG;
  if (profile != 0 && profile != 1) return S_UNSUPPORTED_PROFILE;
  cfg->g_profile = (unsigned)profile;
  cfg->g_input_bit_depth = 8;
  cfg->g_pass = AOM_RC_ONE_PASS;
  cfg->g_lag_in_frames = 0;
  cfg->rc_max_quantizer = 56;
  cfg->rc_min_quantizer = 10;
  // Real time takes the drop threshold behind a feature Chrome ships off.
  cfg->rc_dropframe_thresh = 0;
  cfg->rc_undershoot_pct = 50;
  cfg->rc_overshoot_pct = 50;
  cfg->rc_buf_initial_sz = 600;
  cfg->rc_buf_optimal_sz = 600;
  cfg->rc_buf_sz = 1000;
  cfg->g_error_resilient = 0;
  cfg->g_timebase.num = 1;
  cfg->g_timebase.den = 1000;
  cfg->g_threads = threads_for(width, height);
  cfg->rc_end_usage = AOM_VBR;
  cfg->rc_target_bitrate = default_bitrate(width, height, o[O_FRAMERATE]) / 1000;
  const int mode = (int)o[O_MODE];
  if (mode >= 0) {
    if (mode == MODE_CONSTANT) cfg->rc_end_usage = AOM_CBR;
    if (mode == MODE_QUANTIZER) {
      cfg->rc_end_usage = AOM_CBR;
      cfg->rc_max_quantizer = 63;
      cfg->rc_min_quantizer = 1;
    }
    if (mode != MODE_QUANTIZER && o[O_BITRATE] > 0) cfg->rc_target_bitrate = (unsigned)(o[O_BITRATE] / 1000);
  }
  cfg->g_w = (unsigned)width;
  cfg->g_h = (unsigned)height;
  memset(svc, 0, sizeof *svc);
  svc->framerate_factor[0] = 1;
  svc->number_spatial_layers = 1;
  svc->number_temporal_layers = 1;
  const int layers = (int)o[O_LAYERS];
  if (layers == 2) {
    svc->framerate_factor[0] = 2;
    svc->framerate_factor[1] = 1;
    svc->number_temporal_layers = 2;
    svc->layer_target_bitrate[0] = (int)(60 * cfg->rc_target_bitrate / 100);
    svc->layer_target_bitrate[1] = (int)cfg->rc_target_bitrate;
  } else if (layers == 3) {
    svc->framerate_factor[0] = 4;
    svc->framerate_factor[1] = 2;
    svc->framerate_factor[2] = 1;
    svc->number_temporal_layers = 3;
    svc->layer_target_bitrate[0] = (int)(50 * cfg->rc_target_bitrate / 100);
    svc->layer_target_bitrate[1] = (int)(70 * cfg->rc_target_bitrate / 100);
    svc->layer_target_bitrate[2] = (int)cfg->rc_target_bitrate;
  }
  for (int i = 0; i < svc->number_temporal_layers; i++) {
    svc->scaling_factor_num[i] = 1;
    svc->scaling_factor_den[i] = 1;
    svc->max_quantizers[i] = (int)cfg->rc_max_quantizer;
    svc->min_quantizers[i] = (int)cfg->rc_min_quantizer;
  }
  return S_OK;
}

// `Av1VideoEncoder::Initialize`. libaom is built real time only, which is
// the one usage it has defaults for.
static TsMediaValue *av1_open(double *o) {
  VideoEncoder *e = calloc(1, sizeof *e);
  if (!e) tsi_throw_named("RangeError", "out of memory making a VideoEncoder");
  e->codec = CODEC_AV1;
  e->profile = (int)o[O_PROFILE];
  e->manual = (int)o[O_LAYERS] < 0;
  e->color[2] = -1;
  if (aom_codec_enc_config_default(aom_codec_av1_cx(), &e->acfg, AOM_USAGE_REALTIME) != AOM_CODEC_OK) {
    release(e);
    o[O_STATUS] = S_INITIALIZATION;
    return NULL;
  }
  const int status = av1_set_up(&e->acfg, &e->svc, e->profile, o);
  if (status != S_OK) {
    release(e);
    o[O_STATUS] = status;
    return NULL;
  }
  if (aom_codec_enc_init(&e->actx, aom_codec_av1_cx(), &e->acfg, 0) != AOM_CODEC_OK) {
    release(e);
    o[O_STATUS] = S_INITIALIZATION;
    return NULL;
  }
  e->open = true;
  aom_codec_ctx_t *c = &e->actx;
  const unsigned threads = e->acfg.g_threads;
  const int log2_threads = (int)log2((double)threads);
  unsigned columns = (unsigned)log2_threads, rows = 0;
  if (log2_threads == 4) columns = rows = 2;
  else if (log2_threads == 3) columns = 2, rows = 1;
  else if (log2_threads == 2) columns = rows = 1;
  const bool screen = (int)o[O_HINT] == HINT_SCREEN;
  const bool ok = aom_codec_control(c, AV1E_SET_ROW_MT, 1u) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_COEFF_COST_UPD_FREQ, 3u) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_MODE_COST_UPD_FREQ, 3u) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_MV_COST_UPD_FREQ, 3u) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_ENABLE_TPL_MODEL, 0u) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_DELTAQ_MODE, 0u) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_ENABLE_ORDER_HINT, 0) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_ENABLE_OBMC, 0u) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_ENABLE_WARPED_MOTION, 0) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_ENABLE_GLOBAL_MOTION, 0) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_ENABLE_REF_FRAME_MVS, 0) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_ENABLE_CFL_INTRA, 0) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_ENABLE_SMOOTH_INTRA, 0) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_ENABLE_ANGLE_DELTA, 0) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_ENABLE_FILTER_INTRA, 0) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_INTRA_DEFAULT_TX_ONLY, 1) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_SVC_PARAMS, &e->svc) == AOM_CODEC_OK
    && (e->acfg.rc_end_usage != AOM_CBR || aom_codec_control(c, AV1E_SET_AQ_MODE, 3u) == AOM_CODEC_OK)
    && (!screen || aom_codec_control(c, AV1E_SET_TUNE_CONTENT, (int)AOM_CONTENT_SCREEN) == AOM_CODEC_OK)
    && aom_codec_control(c, AV1E_SET_ENABLE_PALETTE, screen ? 1 : 0) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_TILE_COLUMNS, columns) == AOM_CODEC_OK
    && aom_codec_control(c, AV1E_SET_TILE_ROWS, rows) == AOM_CODEC_OK
    && aom_codec_control(c, AOME_SET_CPUUSED, (int)o[O_REALTIME] != 0 ? 9 : 7) == AOM_CODEC_OK;
  if (!ok) {
    release(e);
    o[O_STATUS] = S_INITIALIZATION;
    return NULL;
  }
  e->original_w = (int)e->acfg.g_w;
  e->original_h = (int)e->acfg.g_h;
  e->framerate = o[O_FRAMERATE];
  o[O_STATUS] = S_OK;
  return tsi_media_value(e, release);
}

// `Av1VideoEncoder::ChangeOptions`: no larger than the size it was opened
// at, and the layers told again.
static double av1_change(VideoEncoder *e, double *o) {
  if ((int)o[O_WIDTH] > e->original_w || (int)o[O_HEIGHT] > e->original_h) {
    o[O_STATUS] = S_UNSUPPORTED_CONFIG;
    return 0;
  }
  aom_codec_enc_cfg_t cfg = e->acfg;
  aom_svc_params_t svc;
  const int status = av1_set_up(&cfg, &svc, e->profile, o);
  if (status != S_OK) {
    o[O_STATUS] = status;
    return 0;
  }
  if (aom_codec_enc_config_set(&e->actx, &cfg) != AOM_CODEC_OK) {
    o[O_STATUS] = S_UNSUPPORTED_CONFIG;
    return 0;
  }
  if (aom_codec_control(&e->actx, AV1E_SET_SVC_PARAMS, &svc) != AOM_CODEC_OK) {
    o[O_STATUS] = S_INITIALIZATION;
    return 0;
  }
  e->acfg = cfg;
  e->svc = svc;
  e->manual = (int)o[O_LAYERS] < 0;
  e->framerate = o[O_FRAMERATE];
  o[O_STATUS] = S_OK;
  return 1;
}

// Whether the last frame's colour space is a whole one, `IsValid`, which is
// the only kind `OpenH264VideoEncoder` writes into the stream.
static bool whole(const double *color) {
  return color[0] != 0 && color[1] != 0 && color[2] != -1 && color[3] != 0;
}

static int saturated_int(double value) {
  return value >= 2147483647.0 ? 2147483647 : (int)value;
}

// `SetUpOpenH264Params`, over OpenH264's own defaults: real time at medium
// complexity, a thread and a slice for each thread the frame's area earns,
// rate control only where a bitrate was given, temporal layers, and a colour
// description where the last frame had a whole colour space.
static void h264_params(const VideoEncoder *e, SEncParamExt *p, const double *o) {
  const int width = (int)o[O_WIDTH], height = (int)o[O_HEIGHT];
  const unsigned threads = threads_for(width, height);
  const bool screen = (int)o[O_HINT] == HINT_SCREEN;
  // Frame skipping is a real-time feature Chrome ships off.
  p->bEnableFrameSkip = false;
  p->iPaddingFlag = 0;
  p->iComplexityMode = MEDIUM_COMPLEXITY;
  p->iUsageType = screen ? SCREEN_CONTENT_REAL_TIME : CAMERA_VIDEO_REAL_TIME;
  p->bEnableDenoise = false;
  p->eSpsPpsIdStrategy = SPS_LISTING;
  p->iMultipleThreadIdc = (unsigned short)threads;
  p->fMaxFrameRate = (float)o[O_FRAMERATE];
  p->iPicHeight = height;
  p->iPicWidth = width;
  if ((int)o[O_MODE] >= 0) {
    p->iRCMode = RC_BITRATE_MODE;
    p->iTargetBitrate = o[O_BITRATE] > 0 ? saturated_int(o[O_BITRATE])
      : saturated_int(default_bitrate(width, height, o[O_FRAMERATE]));
  } else {
    p->iRCMode = RC_OFF_MODE;
  }
  const int layers = (int)o[O_LAYERS] >= 2 ? (int)o[O_LAYERS] : 1;
  // OpenH264 asserts on screen content in more than two layers.
  if (screen && layers > 2) p->iUsageType = CAMERA_VIDEO_REAL_TIME;
  p->iTemporalLayerNum = layers;
  p->iSpatialLayerNum = 1;
  SSpatialLayerConfig *layer = &p->sSpatialLayers[0];
  layer->fFrameRate = p->fMaxFrameRate;
  layer->uiProfileIdc = (EProfileIdc)(int)o[O_PROFILE];
  layer->iMaxSpatialBitrate = p->iTargetBitrate;
  layer->iSpatialBitrate = p->iTargetBitrate;
  layer->iVideoHeight = height;
  layer->iVideoWidth = width;
  if (threads > 1) {
    layer->sSliceArgument.uiSliceMode = SM_FIXEDSLCNUM_SLICE;
    layer->sSliceArgument.uiSliceNum = threads;
  } else {
    layer->sSliceArgument.uiSliceMode = SM_SINGLE_SLICE;
  }
  if (!whole(e->color)) return;
  layer->bVideoSignalTypePresent = true;
  layer->bColorDescriptionPresent = true;
  // H.273's 2 is unspecified, which is left as OpenH264's default.
  if (e->color[0] != 2) layer->uiColorPrimaries = (unsigned char)e->color[0];
  if (e->color[1] != 2) layer->uiTransferCharacteristics = (unsigned char)e->color[1];
  if (e->color[2] != 2) layer->uiColorMatrix = (unsigned char)e->color[2];
  const int range = (int)e->color[3];
  if (range == 1 || range == 2) layer->bFullRange = range == 2;
}

// `OpenH264VideoEncoder::Initialize` past the checks `video_encoder.ts`
// makes: OpenH264 made, configured and told its input is I420.
static TsMediaValue *h264_open(double *o) {
  VideoEncoder *e = calloc(1, sizeof *e);
  if (!e) tsi_throw_named("RangeError", "out of memory making a VideoEncoder");
  e->codec = CODEC_H264;
  e->profile = (int)o[O_PROFILE];
  e->color[2] = -1;
  if (WelsCreateSVCEncoder(&e->h264) != 0) {
    e->h264 = NULL;
    release(e);
    o[O_STATUS] = S_INITIALIZATION;
    return NULL;
  }
  // OpenH264 writes its warnings to stderr, where a page's renderer keeps
  // them out of sight and a program would print them.
  int quiet = WELS_LOG_QUIET;
  (*e->h264)->SetOption(e->h264, ENCODER_OPTION_TRACE_LEVEL, &quiet);
  SEncParamExt params;
  memset(&params, 0, sizeof params);
  if ((*e->h264)->GetDefaultParams(e->h264, &params) != 0) {
    release(e);
    o[O_STATUS] = S_INITIALIZATION;
    return NULL;
  }
  h264_params(e, &params, o);
  if ((*e->h264)->InitializeExt(e->h264, &params) != 0) {
    release(e);
    o[O_STATUS] = S_INITIALIZATION;
    return NULL;
  }
  e->h264_initialized = true;
  int format = videoFormatI420;
  if ((*e->h264)->SetOption(e->h264, ENCODER_OPTION_DATAFORMAT, &format) != 0) {
    release(e);
    o[O_STATUS] = S_INITIALIZATION;
    return NULL;
  }
  if ((int)o[O_ANNEXB] == 0) e->avc = tsi_avc_new();
  memcpy(e->options, o, sizeof e->options);
  e->framerate = o[O_FRAMERATE];
  o[O_STATUS] = S_OK;
  return tsi_media_value(e, release);
}

// `OpenH264VideoEncoder::ChangeOptions`: OpenH264's defaults configured
// afresh and handed over, and the converter made or let go of as the
// bitstream format asks, keeping the parameter sets it has seen.
static double h264_change(VideoEncoder *e, double *o) {
  SEncParamExt params;
  memset(&params, 0, sizeof params);
  if ((*e->h264)->GetDefaultParams(e->h264, &params) != 0) {
    o[O_STATUS] = S_INITIALIZATION;
    return 0;
  }
  h264_params(e, &params, o);
  if ((*e->h264)->SetOption(e->h264, ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, &params) != 0) {
    o[O_STATUS] = S_INITIALIZATION;
    return 0;
  }
  if ((int)o[O_ANNEXB] != 0) {
    tsi_avc_free(e->avc);
    e->avc = NULL;
  } else if (!e->avc) {
    e->avc = tsi_avc_new();
  }
  memcpy(e->options, o, sizeof e->options);
  e->framerate = o[O_FRAMERATE];
  o[O_STATUS] = S_OK;
  return 1;
}

// `VpxVideoEncoder::Initialize`, with the status its done callback would
// have been run with written into the options.
TsMediaValue *ts_codec_venc_open(TsArray *options) {
  tsi_view_validate(options);
  if (options->len < O_COUNT) tsi_throw_named("TypeError", "encoder options are too short");
  double *o = (double *)(void *)options->data;
  const int codec = (int)o[O_CODEC], profile = (int)o[O_PROFILE];
  if (codec == CODEC_AV1) return av1_open(o);
  if (codec == CODEC_H264) return h264_open(o);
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
  if (e->codec == CODEC_AV1) return av1_change(e, o);
  if (e->codec == CODEC_H264) return h264_change(e, o);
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

// `Av1VideoEncoder::UpdateEncoderColorSpace`: each of the four numbers
// libaom is told where the frame's space has it.
static void av1_update_color(VideoEncoder *e) {
  aom_codec_ctx_t *c = &e->actx;
  if (e->color[0] != 0) aom_codec_control(c, AV1E_SET_COLOR_PRIMARIES, (int)e->color[0]);
  if (e->color[1] != 0) aom_codec_control(c, AV1E_SET_TRANSFER_CHARACTERISTICS, (int)e->color[1]);
  if (e->color[2] != -1) aom_codec_control(c, AV1E_SET_MATRIX_COEFFICIENTS, (int)e->color[2]);
  const int range = (int)e->color[3];
  if (range == 1 || range == 2) {
    aom_codec_control(c, AV1E_SET_COLOR_RANGE, range == 2 ? (int)AOM_CR_FULL_RANGE : (int)AOM_CR_STUDIO_RANGE);
  }
}

// The packet a frame made, queued with what `next` answers for it.
static void queue_packet(VideoEncoder *e, const void *bytes, size_t size, bool key, int temporal, const double *m,
    const double *color, const uint8_t *description, size_t description_size) {
  Packet *p = malloc(sizeof *p + size + description_size);
  if (!p) tsi_throw_named("RangeError", "out of memory holding an encoded frame");
  p->next = NULL;
  p->size = size;
  p->description = description_size;
  memcpy(p->bytes, bytes, size);
  if (description_size) memcpy(p->bytes + size, description, description_size);
  p->meta[P_DESCRIPTION] = (double)description_size;
  p->meta[P_KEY] = key ? 1 : 0;
  p->meta[P_TEMPORAL] = key ? 0 : temporal;
  p->meta[P_TIMESTAMP] = m[E_TIMESTAMP];
  memcpy(&p->meta[P_PRIMARIES], color, 4 * sizeof *color);
  if (e->tail) e->tail->next = p;
  else e->head = p;
  e->tail = p;
}

// `Av1VideoEncoder::Encode` over planes already at the configured size.
static double av1_encode(VideoEncoder *e, uint8_t *bytes, const double *m) {
  const int format = (int)m[E_FORMAT];
  const aom_img_fmt_t fmt = format == F_NV12 ? AOM_IMG_FMT_NV12 : format == F_I444 ? AOM_IMG_FMT_I444
    : AOM_IMG_FMT_I420;
  aom_image_t img;
  uint8_t *y = bytes + (size_t)m[E_OFFSET];
  if (!aom_img_wrap(&img, fmt, e->acfg.g_w, e->acfg.g_h, 1, y)) return 0;
  img.planes[AOM_PLANE_Y] = y;
  img.stride[AOM_PLANE_Y] = (int)m[E_STRIDE];
  img.planes[AOM_PLANE_U] = bytes + (size_t)m[E_OFFSET + 1];
  img.stride[AOM_PLANE_U] = (int)m[E_STRIDE + 1];
  if (format == F_NV12) {
    img.planes[AOM_PLANE_V] = NULL;
    img.stride[AOM_PLANE_V] = 0;
  } else {
    img.planes[AOM_PLANE_V] = bytes + (size_t)m[E_OFFSET + 2];
    img.stride[AOM_PLANE_V] = (int)m[E_STRIDE + 2];
  }
  bool key = m[E_KEY] != 0;
  // Milliseconds, at least one, which keeps libaom's timestamps from
  // overflowing its 32 bits.
  int64_t duration = (int64_t)m[E_DURATION] / 1000;
  if (duration < 1) duration = 1;
  const double color[4] = {m[E_PRIMARIES], m[E_TRANSFER], m[E_MATRIX], m[E_RANGE]};
  if (memcmp(color, e->color, sizeof color) != 0) {
    memcpy(e->color, color, sizeof color);
    key = true;
    av1_update_color(e);
  }
  // `AssignNextTemporalId`.
  int temporal = 0;
  const int layers = e->svc.number_temporal_layers;
  if (layers > 1) {
    if (key) e->svc_index = 0;
    static const int TWO[] = {0, 1}, THREE[] = {0, 2, 1, 2};
    temporal = layers == 2 ? TWO[e->svc_index % 2] : THREE[e->svc_index % 4];
    aom_svc_layer_id_t layer;
    memset(&layer, 0, sizeof layer);
    layer.temporal_layer_id = temporal;
    if (aom_codec_control(&e->actx, AV1E_SET_SVC_LAYER_ID, &layer) != AOM_CODEC_OK) return 0;
    aom_codec_control(&e->actx, AV1E_SET_ERROR_RESILIENT_MODE, temporal > 0 ? 1 : 0);
  }
  if (m[E_QUANTIZER] >= 0) {
    int q = quantizer_of((uint8_t)lround(m[E_QUANTIZER]));
    if (q < (int)e->acfg.rc_min_quantizer) q = (int)e->acfg.rc_min_quantizer;
    if (q > (int)e->acfg.rc_max_quantizer) q = (int)e->acfg.rc_max_quantizer;
    aom_codec_control(&e->actx, AV1E_SET_QUANTIZER_ONE_PASS, q);
  }
  // Each of the three buffers a program may name is one of libaom's, and
  // none is refreshed or referred to, since a page has no way to say which.
  if (e->manual) {
    aom_svc_ref_frame_config_t refs;
    memset(&refs, 0, sizeof refs);
    refs.ref_idx[0] = 0;
    refs.ref_idx[3] = 1;
    refs.ref_idx[6] = 2;
    if (aom_codec_control(&e->actx, AV1E_SET_SVC_REF_FRAME_CONFIG, &refs) != AOM_CODEC_OK) return 0;
  }
  if (aom_codec_encode(&e->actx, &img, e->artificial, (unsigned long)duration, key ? AOM_EFLAG_FORCE_KF : 0)
      != AOM_CODEC_OK)
    return 0;
  if (__builtin_add_overflow(e->artificial, duration, &e->artificial)) return 0;
  aom_codec_iter_t iter = NULL;
  const aom_codec_cx_pkt_t *pkt;
  bool emitted = false, emitted_key = false;
  while ((pkt = aom_codec_get_cx_data(&e->actx, &iter))) {
    if (pkt->kind != AOM_CODEC_CX_FRAME_PKT) continue;
    emitted_key = (pkt->data.frame.flags & AOM_FRAME_IS_KEY) != 0;
    emitted = pkt->data.frame.sz > 0;
    // A dropped frame is an empty packet, which reaches no program.
    if (emitted) queue_packet(e, pkt->data.frame.buf, pkt->data.frame.sz, emitted_key, temporal, m, color, NULL, 0);
  }
  if (layers > 1) {
    if (emitted_key) e->svc_index = 0;
    if (emitted) e->svc_index++;
  }
  return 1;
}

// `OpenH264VideoEncoder::Encode` over I420 planes, at the configured size
// or at a larger one of the same shape, which OpenH264 scales down itself.
static double h264_encode(VideoEncoder *e, uint8_t *bytes, const double *m) {
  ISVCEncoder *c = e->h264;
  bool key = m[E_KEY] != 0;
  const double color[4] = {m[E_PRIMARIES], m[E_TRANSFER], m[E_MATRIX], m[E_RANGE]};
  if (memcmp(color, e->color, sizeof color) != 0) {
    memcpy(e->color, color, sizeof color);
    key = true;
    // `UpdateEncoderColorSpace`: OpenH264 takes a new colour description
    // only by being initialised again, and a failure leaves it as it was.
    if (whole(e->color)) {
      SEncParamExt params;
      memset(&params, 0, sizeof params);
      if ((*c)->GetDefaultParams(c, &params) == 0) {
        h264_params(e, &params, e->options);
        (*c)->InitializeExt(c, &params);
      }
    }
  }
  SSourcePicture picture;
  memset(&picture, 0, sizeof picture);
  picture.iPicWidth = (int)m[E_WIDTH];
  picture.iPicHeight = (int)m[E_HEIGHT];
  picture.iColorFormat = videoFormatI420;
  picture.uiTimeStamp = (long long)m[E_TIMESTAMP] / 1000;
  for (int i = 0; i < 3; i++) {
    picture.pData[i] = bytes + (size_t)m[E_OFFSET + i];
    picture.iStride[i] = (int)m[E_STRIDE + i];
  }
  if (key && (*c)->ForceIntraFrame(c, true) != 0) return 0;
  SFrameBSInfo info;
  memset(&info, 0, sizeof info);
  if ((*c)->EncodeFrame(c, &picture, &info) != 0) return 0;
  // `DrainOutputs`: nothing for a dropped frame, and otherwise every layer's
  // units in order, all of one temporal layer.
  const size_t total = (size_t)info.iFrameSizeInBytes;
  if (total == 0) return 1;
  if (total > e->gather_cap) {
    uint8_t *gather = realloc(e->gather, total);
    if (!gather) tsi_throw_named("RangeError", "out of memory holding an encoded frame");
    e->gather = gather;
    e->gather_cap = total;
  }
  int temporal = -1;
  size_t written = 0;
  for (int i = 0; i < info.iLayerNum; i++) {
    const SLayerBSInfo *layer = &info.sLayerInfo[i];
    if (temporal == -1) temporal = layer->uiTemporalId;
    else if (temporal != layer->uiTemporalId) return 0;
    int length = 0;
    for (int n = 0; n < layer->iNalCount; n++) length += layer->pNalLengthInByte[n];
    if (length < 0 || written + (size_t)length > total) return 0;
    memcpy(e->gather + written, layer->pBsBuf, (size_t)length);
    written += (size_t)length;
  }
  const bool is_key = info.eFrameType == videoFrameTypeIDR;
  if (!e->avc) {
    queue_packet(e, e->gather, written, is_key, temporal, m, color, NULL, 0);
    return 1;
  }
  const uint8_t *units = NULL;
  size_t size = 0, description = 0;
  bool changed = false;
  if (!tsi_avc_convert(e->avc, e->gather, written, &units, &size, &changed)) return 0;
  const uint8_t *record = changed ? tsi_avc_description(e->avc, &description) : NULL;
  queue_packet(e, units, size, is_key, temporal, m, color, record, changed ? description : 0);
  return 1;
}

// `VpxVideoEncoder::Encode` over planes already at the configured size.
double ts_codec_venc_encode(TsMediaValue *value, TsArray *planes, TsArray *meta) {
  VideoEncoder *e = encoder_of(value);
  tsi_view_validate(planes);
  uint8_t *bytes = (uint8_t *)planes->data;
  tsi_view_validate(meta);
  if (meta->len < E_COUNT) tsi_throw_named("TypeError", "encode metadata is too short");
  const double *m = (const double *)(const void *)meta->data;
  if (e->codec == CODEC_AV1) return av1_encode(e, bytes, m);
  if (e->codec == CODEC_H264) return h264_encode(e, bytes, m);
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
    const bool is_key = (pkt->data.frame.flags & VPX_FRAME_IS_KEY) != 0;
    queue_packet(e, pkt->data.frame.buf, pkt->data.frame.sz, is_key, temporal, m, color, NULL, 0);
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

void ts_codec_venc_take(TsMediaValue *value, TsArray *dest, TsArray *description) {
  VideoEncoder *e = encoder_of(value);
  tsi_view_validate(dest);
  tsi_view_validate(description);
  Packet *p = e->head;
  if (!p) return;
  const size_t n = (size_t)dest->len < p->size ? (size_t)dest->len : p->size;
  if (n) memcpy(dest->data, p->bytes, n);
  const size_t d = (size_t)description->len < p->description ? (size_t)description->len : p->description;
  if (d) memcpy(description->data, p->bytes + p->size, d);
  e->head = p->next;
  if (!e->head) e->tail = NULL;
  free(p);
}
