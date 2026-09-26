// H.264 decoded by the machine's own decoder through VA-API: Chrome's
// `H264VaapiVideoDecoderDelegate`, which fills VA-API's picture, matrix and
// slice buffers from what `h264_decode.c` worked out, and the few calls of
// `VaapiWrapper` it needs to make surfaces, run a picture and read one back.
//
// libva is opened at run time rather than linked, so a program runs on a
// machine without it and answers there that H.264 has no decoder, which is
// what a page on a machine with no hardware decoder and no software one
// answers too. Its messages are switched off, as a page's are out of sight.

#include "vaapi.h"

#include "except.h"

#include "va/va.h"
#include "va/va_drm.h"

#include <dlfcn.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

typedef struct {
  VADisplay (*get_display_drm)(int);
  VAStatus (*initialize)(VADisplay, int *, int *);
  VAStatus (*terminate)(VADisplay);
  VAMessageCallback (*set_info_callback)(VADisplay, VAMessageCallback, void *);
  VAMessageCallback (*set_error_callback)(VADisplay, VAMessageCallback, void *);
  int (*max_num_entrypoints)(VADisplay);
  VAStatus (*query_config_entrypoints)(VADisplay, VAProfile, VAEntrypoint *, int *);
  VAStatus (*create_config)(VADisplay, VAProfile, VAEntrypoint, VAConfigAttrib *, int, VAConfigID *);
  VAStatus (*destroy_config)(VADisplay, VAConfigID);
  VAStatus (*create_surfaces)(VADisplay, unsigned, unsigned, unsigned, VASurfaceID *, unsigned, VASurfaceAttrib *,
                              unsigned);
  VAStatus (*destroy_surfaces)(VADisplay, VASurfaceID *, int);
  VAStatus (*create_context)(VADisplay, VAConfigID, int, int, int, VASurfaceID *, int, VAContextID *);
  VAStatus (*destroy_context)(VADisplay, VAContextID);
  VAStatus (*create_buffer)(VADisplay, VAContextID, VABufferType, unsigned, unsigned, void *, VABufferID *);
  VAStatus (*destroy_buffer)(VADisplay, VABufferID);
  VAStatus (*begin_picture)(VADisplay, VAContextID, VASurfaceID);
  VAStatus (*render_picture)(VADisplay, VAContextID, VABufferID *, int);
  VAStatus (*end_picture)(VADisplay, VAContextID);
  VAStatus (*sync_surface)(VADisplay, VASurfaceID);
  VAStatus (*derive_image)(VADisplay, VASurfaceID, VAImage *);
  int (*max_num_image_formats)(VADisplay);
  VAStatus (*query_image_formats)(VADisplay, VAImageFormat *, int *);
  VAStatus (*create_image)(VADisplay, VAImageFormat *, int, int, VAImage *);
  VAStatus (*get_image)(VADisplay, VASurfaceID, int, int, unsigned, unsigned, VAImageID);
  VAStatus (*destroy_image)(VADisplay, VAImageID);
  VAStatus (*map_buffer)(VADisplay, VABufferID, void **);
  VAStatus (*unmap_buffer)(VADisplay, VABufferID);
} Lib;

static Lib lib;
static bool lib_ok;
static pthread_once_t lib_once = PTHREAD_ONCE_INIT;

static void load(void) {
  void *va = dlopen("libva.so.2", RTLD_NOW | RTLD_LOCAL);
  void *drm = dlopen("libva-drm.so.2", RTLD_NOW | RTLD_LOCAL);
  if (!va || !drm) return;
  bool ok = true;
#define SYM(handle, field, name)                    \
  do {                                              \
    *(void **)&lib.field = dlsym(handle, name);     \
    ok = ok && lib.field != NULL;                   \
  } while (0)
  SYM(drm, get_display_drm, "vaGetDisplayDRM");
  SYM(va, initialize, "vaInitialize");
  SYM(va, terminate, "vaTerminate");
  SYM(va, set_info_callback, "vaSetInfoCallback");
  SYM(va, set_error_callback, "vaSetErrorCallback");
  SYM(va, max_num_entrypoints, "vaMaxNumEntrypoints");
  SYM(va, query_config_entrypoints, "vaQueryConfigEntrypoints");
  SYM(va, create_config, "vaCreateConfig");
  SYM(va, destroy_config, "vaDestroyConfig");
  SYM(va, create_surfaces, "vaCreateSurfaces");
  SYM(va, destroy_surfaces, "vaDestroySurfaces");
  SYM(va, create_context, "vaCreateContext");
  SYM(va, destroy_context, "vaDestroyContext");
  SYM(va, create_buffer, "vaCreateBuffer");
  SYM(va, destroy_buffer, "vaDestroyBuffer");
  SYM(va, begin_picture, "vaBeginPicture");
  SYM(va, render_picture, "vaRenderPicture");
  SYM(va, end_picture, "vaEndPicture");
  SYM(va, sync_surface, "vaSyncSurface");
  SYM(va, derive_image, "vaDeriveImage");
  SYM(va, max_num_image_formats, "vaMaxNumImageFormats");
  SYM(va, query_image_formats, "vaQueryImageFormats");
  SYM(va, create_image, "vaCreateImage");
  SYM(va, get_image, "vaGetImage");
  SYM(va, destroy_image, "vaDestroyImage");
  SYM(va, map_buffer, "vaMapBuffer");
  SYM(va, unmap_buffer, "vaUnmapBuffer");
#undef SYM
  lib_ok = ok;
}

static bool loaded(void) {
  pthread_once(&lib_once, load);
  return lib_ok;
}

// `GetProfileCodecMap`: the three H.264 profiles Chrome decodes on VA-API,
// baseline taken as constrained baseline since libva 2 has no other.
static bool va_profile(int profile_idc, VAProfile *out) {
  switch (profile_idc) {
    case 66: *out = VAProfileH264ConstrainedBaseline; return true;
    case 77: *out = VAProfileH264Main; return true;
    case 100: *out = VAProfileH264High; return true;
    default: return false;
  }
}

typedef struct {
  int fd;
  VADisplay dpy;
} Device;

static bool decodes(const Device *d, VAProfile profile) {
  const int max = lib.max_num_entrypoints(d->dpy);
  if (max <= 0) return false;
  VAEntrypoint *list = calloc((size_t)max, sizeof *list);
  if (!list) return false;
  int n = 0;
  bool found = false;
  if (lib.query_config_entrypoints(d->dpy, profile, list, &n) == VA_STATUS_SUCCESS) {
    for (int i = 0; i < n; i++) found = found || list[i] == VAEntrypointVLD;
  }
  free(list);
  return found;
}

static void close_device(Device *d) {
  if (d->dpy) lib.terminate(d->dpy);
  if (d->fd >= 0) close(d->fd);
  d->dpy = NULL;
  d->fd = -1;
}

// The first render node whose driver decodes `profile`.
static bool open_device(VAProfile profile, Device *out) {
  if (!loaded()) return false;
  for (int node = 128; node < 192; node++) {
    char path[32];
    snprintf(path, sizeof path, "/dev/dri/renderD%d", node);
    Device d = {.fd = open(path, O_RDWR | O_CLOEXEC), .dpy = NULL};
    if (d.fd < 0) continue;
    d.dpy = lib.get_display_drm(d.fd);
    if (!d.dpy) {
      close_device(&d);
      continue;
    }
    lib.set_info_callback(d.dpy, NULL, NULL);
    lib.set_error_callback(d.dpy, NULL, NULL);
    int major = 0, minor = 0;
    if (lib.initialize(d.dpy, &major, &minor) != VA_STATUS_SUCCESS) {
      lib.terminate(d.dpy);
      d.dpy = NULL;
      close_device(&d);
      continue;
    }
    if (decodes(&d, profile)) {
      *out = d;
      return true;
    }
    close_device(&d);
  }
  return false;
}

// The one display every decoder in the process shares, opened the first
// time one is asked for and kept, as Chrome's `VADisplayStateSingleton` is:
// initialising a driver is the expensive part of VA-API, a CUDA context on
// NVIDIA's, and paying it once for the support question and again for the
// decoder more than doubled what a short stream cost. Every call on it holds
// `va_lock`, since not every driver may be called from two threads at once.
static Device shared = {.fd = -1, .dpy = NULL};
static pthread_mutex_t va_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_once_t shared_once = PTHREAD_ONCE_INIT;

static void open_shared(void) {
  if (!open_device(VAProfileH264ConstrainedBaseline, &shared)) shared = (Device){.fd = -1, .dpy = NULL};
}

static bool have_shared(void) {
  pthread_once(&shared_once, open_shared);
  return shared.dpy != NULL;
}

bool tsi_va_h264_supported(int profile_idc) {
  static int answers[3] = {-1, -1, -1};
  VAProfile profile;
  if (!va_profile(profile_idc, &profile) || !have_shared()) return false;
  const int slot = profile_idc == 66 ? 0 : profile_idc == 77 ? 1 : 2;
  pthread_mutex_lock(&va_lock);
  if (answers[slot] < 0) answers[slot] = decodes(&shared, profile) ? 1 : 0;
  const bool yes = answers[slot] == 1;
  pthread_mutex_unlock(&va_lock);
  return yes;
}

enum { MAX_PENDING = 256 };

struct TsiVa {
  const Device *device;
  VAConfigID config;
  VAContextID context;
  bool has_config, has_context;
  VASurfaceID *surfaces;
  bool *used;
  int count, width, height;
  VABufferID pending[MAX_PENDING];
  int n_pending;
  TsiVaOutput output;
  void *out_ctx;
  VAImageFormat nv12;
  bool has_nv12;
};

static void drop_pending(TsiVa *va) {
  for (int i = 0; i < va->n_pending; i++) lib.destroy_buffer(va->device->dpy, va->pending[i]);
  va->n_pending = 0;
}

static void drop_stream(TsiVa *va) {
  drop_pending(va);
  if (va->has_context) lib.destroy_context(va->device->dpy, va->context);
  if (va->count) lib.destroy_surfaces(va->device->dpy, va->surfaces, va->count);
  if (va->has_config) lib.destroy_config(va->device->dpy, va->config);
  free(va->surfaces);
  free(va->used);
  va->surfaces = NULL;
  va->used = NULL;
  va->count = 0;
  va->has_context = va->has_config = false;
}

void tsi_va_close(TsiVa *va) {
  if (!va) return;
  pthread_mutex_lock(&va_lock);
  drop_stream(va);
  pthread_mutex_unlock(&va_lock);
  free(va);
}

static bool submit(TsiVa *va, VABufferType type, size_t size, void *data) {
  if (va->n_pending == MAX_PENDING) return false;
  VABufferID id;
  if (lib.create_buffer(va->device->dpy, va->context, type, (unsigned)size, 1, data, &id) != VA_STATUS_SUCCESS)
    return false;
  va->pending[va->n_pending++] = id;
  return true;
}

static bool configure(void *ctx, int profile_idc, int width, int height, int surfaces) {
  TsiVa *va = ctx;
  VAProfile profile;
  if (!va_profile(profile_idc, &profile)) return false;
  drop_stream(va);
  VAConfigAttrib attrib = {.type = VAConfigAttribRTFormat, .value = VA_RT_FORMAT_YUV420};
  if (lib.create_config(va->device->dpy, profile, VAEntrypointVLD, &attrib, 1, &va->config) != VA_STATUS_SUCCESS)
    return false;
  va->has_config = true;
  va->surfaces = calloc((size_t)surfaces, sizeof *va->surfaces);
  va->used = calloc((size_t)surfaces, sizeof *va->used);
  if (!va->surfaces || !va->used) return false;
  if (lib.create_surfaces(va->device->dpy, VA_RT_FORMAT_YUV420, (unsigned)width, (unsigned)height, va->surfaces,
                          (unsigned)surfaces, NULL, 0) != VA_STATUS_SUCCESS)
    return false;
  va->count = surfaces;
  va->width = width;
  va->height = height;
  if (lib.create_context(va->device->dpy, va->config, width, height, VA_PROGRESSIVE, va->surfaces, surfaces,
                         &va->context) != VA_STATUS_SUCCESS)
    return false;
  va->has_context = true;
  return true;
}

static bool create(void *ctx, H264Pic *pic) {
  TsiVa *va = ctx;
  for (int i = 0; i < va->count; i++) {
    if (va->used[i]) continue;
    va->used[i] = true;
    pic->surface = va->surfaces[i];
    pic->has_surface = true;
    return true;
  }
  return false;
}

static void release_pic(void *ctx, H264Pic *pic) {
  TsiVa *va = ctx;
  for (int i = 0; i < va->count; i++) {
    if (va->surfaces[i] == pic->surface) va->used[i] = false;
  }
  pic->has_surface = false;
}

static void init_va_picture(VAPictureH264 *p) {
  memset(p, 0, sizeof *p);
  p->picture_id = VA_INVALID_ID;
  p->flags = VA_PICTURE_H264_INVALID;
}

static void fill_va_picture(VAPictureH264 *p, const H264Pic *pic) {
  p->picture_id = pic->nonexisting ? VA_INVALID_SURFACE : pic->surface;
  p->frame_idx = (unsigned)pic->frame_num;
  p->flags = 0;
  if (pic->ref) p->flags |= pic->long_term ? VA_PICTURE_H264_LONG_TERM_REFERENCE : VA_PICTURE_H264_SHORT_TERM_REFERENCE;
  p->TopFieldOrderCnt = pic->top_field_order_cnt;
  p->BottomFieldOrderCnt = pic->bottom_field_order_cnt;
}

static const int ZIGZAG_4X4[16] = {0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15};
static const int ZIGZAG_8X8[64] = {
  0,  1,  8,  16, 9,  2,  3,  10, 17, 24, 32, 25, 18, 11, 4,  5,  12, 19, 26, 33, 40, 48,
  41, 34, 27, 20, 13, 6,  7,  14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23,
  30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
};

// `SubmitFrameMetadata`.
static bool metadata(void *ctx, const H264Sps *sps, const H264Pps *pps, H264Pic *const *refs, int count,
                     const H264Pic *pic) {
  TsiVa *va = ctx;
  VAPictureParameterBufferH264 pp;
  memset(&pp, 0, sizeof pp);
  pp.picture_width_in_mbs_minus1 = (unsigned short)sps->pic_width_in_mbs_minus1;
  pp.picture_height_in_mbs_minus1 = (unsigned short)sps->pic_height_in_map_units_minus1;
  pp.bit_depth_luma_minus8 = (unsigned char)sps->bit_depth_luma_minus8;
  pp.bit_depth_chroma_minus8 = (unsigned char)sps->bit_depth_chroma_minus8;
  pp.seq_fields.bits.chroma_format_idc = (unsigned)sps->chroma_format_idc;
  pp.seq_fields.bits.residual_colour_transform_flag = sps->separate_colour_plane;
  pp.seq_fields.bits.gaps_in_frame_num_value_allowed_flag = sps->gaps_in_frame_num_value_allowed;
  pp.seq_fields.bits.frame_mbs_only_flag = sps->frame_mbs_only;
  pp.seq_fields.bits.mb_adaptive_frame_field_flag = sps->mb_adaptive_frame_field;
  pp.seq_fields.bits.direct_8x8_inference_flag = sps->direct_8x8_inference;
  pp.seq_fields.bits.MinLumaBiPredSize8x8 = sps->level_idc >= 31;
  pp.seq_fields.bits.log2_max_frame_num_minus4 = (unsigned)sps->log2_max_frame_num_minus4;
  pp.seq_fields.bits.pic_order_cnt_type = (unsigned)sps->pic_order_cnt_type;
  pp.seq_fields.bits.log2_max_pic_order_cnt_lsb_minus4 = (unsigned)sps->log2_max_pic_order_cnt_lsb_minus4;
  pp.seq_fields.bits.delta_pic_order_always_zero_flag = sps->delta_pic_order_always_zero;
  pp.pic_init_qp_minus26 = (signed char)pps->pic_init_qp_minus26;
  pp.pic_init_qs_minus26 = (signed char)pps->pic_init_qs_minus26;
  pp.chroma_qp_index_offset = (signed char)pps->chroma_qp_index_offset;
  pp.second_chroma_qp_index_offset = (signed char)pps->second_chroma_qp_index_offset;
  pp.pic_fields.bits.entropy_coding_mode_flag = pps->entropy_coding_mode;
  pp.pic_fields.bits.weighted_pred_flag = pps->weighted_pred;
  pp.pic_fields.bits.weighted_bipred_idc = (unsigned)pps->weighted_bipred_idc;
  pp.pic_fields.bits.transform_8x8_mode_flag = pps->transform_8x8_mode;
  pp.pic_fields.bits.field_pic_flag = 0;
  pp.pic_fields.bits.constrained_intra_pred_flag = pps->constrained_intra_pred;
  pp.pic_fields.bits.pic_order_present_flag = pps->bottom_field_pic_order_in_frame_present;
  pp.pic_fields.bits.deblocking_filter_control_present_flag = pps->deblocking_filter_control_present;
  pp.pic_fields.bits.redundant_pic_cnt_present_flag = pps->redundant_pic_cnt_present;
  pp.pic_fields.bits.reference_pic_flag = pic->ref;
  pp.frame_num = (unsigned short)pic->frame_num;
  init_va_picture(&pp.CurrPic);
  fill_va_picture(&pp.CurrPic, pic);
  for (int i = 0; i < 16; i++) init_va_picture(&pp.ReferenceFrames[i]);
  for (int i = 0; i < count && i < 16; i++) fill_va_picture(&pp.ReferenceFrames[i], refs[i]);
  pp.num_ref_frames = (unsigned char)sps->max_num_ref_frames;
  VAIQMatrixBufferH264 iq;
  memset(&iq, 0, sizeof iq);
  const uint8_t (*list4)[16] = pps->pic_scaling_matrix_present ? pps->scaling_list4x4 : sps->scaling_list4x4;
  const uint8_t (*list8)[64] = pps->pic_scaling_matrix_present ? pps->scaling_list8x8 : sps->scaling_list8x8;
  for (int i = 0; i < 6; i++) {
    for (int j = 0; j < 16; j++) iq.ScalingList4x4[i][ZIGZAG_4X4[j]] = list4[i][j];
  }
  for (int i = 0; i < 2; i++) {
    for (int j = 0; j < 64; j++) iq.ScalingList8x8[i][ZIGZAG_8X8[j]] = list8[i][j];
  }
  return submit(va, VAPictureParameterBufferType, sizeof pp, &pp) &&
    submit(va, VAIQMatrixBufferType, sizeof iq, &iq);
}

// `SubmitSlice`. The weight flags are left unset, as Chrome's parser never
// sets them; the tables hold the defaults wherever the stream has none.
static bool slice(void *ctx, const H264Pps *pps, const H264Slice *s, H264Pic *const *l0, int n0, H264Pic *const *l1,
                  int n1, const uint8_t *data, size_t size) {
  TsiVa *va = ctx;
  VASliceParameterBufferH264 sp;
  memset(&sp, 0, sizeof sp);
  sp.slice_data_size = (unsigned)s->nalu_size;
  sp.slice_data_offset = 0;
  sp.slice_data_flag = VA_SLICE_DATA_FLAG_ALL;
  sp.slice_data_bit_offset = (unsigned short)s->header_bit_size;
  sp.first_mb_in_slice = (unsigned short)s->first_mb_in_slice;
  sp.slice_type = (unsigned char)(s->slice_type % 5);
  sp.direct_spatial_mv_pred_flag = s->direct_spatial_mv_pred;
  sp.num_ref_idx_l0_active_minus1 = (unsigned char)s->num_ref_idx_l0_active_minus1;
  sp.num_ref_idx_l1_active_minus1 = (unsigned char)s->num_ref_idx_l1_active_minus1;
  sp.cabac_init_idc = (unsigned char)s->cabac_init_idc;
  sp.slice_qp_delta = (signed char)s->slice_qp_delta;
  sp.disable_deblocking_filter_idc = (unsigned char)s->disable_deblocking_filter_idc;
  sp.slice_alpha_c0_offset_div2 = (signed char)s->slice_alpha_c0_offset_div2;
  sp.slice_beta_offset_div2 = (signed char)s->slice_beta_offset_div2;
  if (((h264_slice_is_p(s) || h264_slice_is_sp(s)) && pps->weighted_pred) ||
      (h264_slice_is_b(s) && pps->weighted_bipred_idc == 1)) {
    sp.luma_log2_weight_denom = (unsigned char)s->luma_log2_weight_denom;
    sp.chroma_log2_weight_denom = (unsigned char)s->chroma_log2_weight_denom;
    for (int i = 0; i <= sp.num_ref_idx_l0_active_minus1; i++) {
      sp.luma_weight_l0[i] = (short)s->weights_l0.luma_weight[i];
      sp.luma_offset_l0[i] = (short)s->weights_l0.luma_offset[i];
      for (int j = 0; j < 2; j++) {
        sp.chroma_weight_l0[i][j] = (short)s->weights_l0.chroma_weight[i][j];
        sp.chroma_offset_l0[i][j] = (short)s->weights_l0.chroma_offset[i][j];
      }
    }
    if (h264_slice_is_b(s)) {
      for (int i = 0; i <= sp.num_ref_idx_l1_active_minus1; i++) {
        sp.luma_weight_l1[i] = (short)s->weights_l1.luma_weight[i];
        sp.luma_offset_l1[i] = (short)s->weights_l1.luma_offset[i];
        for (int j = 0; j < 2; j++) {
          sp.chroma_weight_l1[i][j] = (short)s->weights_l1.chroma_weight[i][j];
          sp.chroma_offset_l1[i][j] = (short)s->weights_l1.chroma_offset[i][j];
        }
      }
    }
  }
  for (int i = 0; i < 32; i++) {
    init_va_picture(&sp.RefPicList0[i]);
    init_va_picture(&sp.RefPicList1[i]);
  }
  for (int i = 0; i < n0 && i < 32; i++) {
    if (l0[i]) fill_va_picture(&sp.RefPicList0[i], l0[i]);
  }
  for (int i = 0; i < n1 && i < 32; i++) {
    if (l1[i]) fill_va_picture(&sp.RefPicList1[i], l1[i]);
  }
  return submit(va, VASliceParameterBufferType, sizeof sp, &sp) &&
    submit(va, VASliceDataBufferType, size, (void *)(uintptr_t)data);
}

// `ExecuteAndDestroyPendingBuffers`.
static bool decode(void *ctx, const H264Pic *pic) {
  TsiVa *va = ctx;
  const bool ok = lib.begin_picture(va->device->dpy, va->context, pic->surface) == VA_STATUS_SUCCESS &&
    lib.render_picture(va->device->dpy, va->context, va->pending, va->n_pending) == VA_STATUS_SUCCESS &&
    lib.end_picture(va->device->dpy, va->context) == VA_STATUS_SUCCESS;
  drop_pending(va);
  return ok;
}

static bool find_nv12(TsiVa *va) {
  if (va->has_nv12) return true;
  const int max = lib.max_num_image_formats(va->device->dpy);
  if (max <= 0) return false;
  VAImageFormat *formats = calloc((size_t)max, sizeof *formats);
  if (!formats) return false;
  int n = 0;
  if (lib.query_image_formats(va->device->dpy, formats, &n) == VA_STATUS_SUCCESS) {
    for (int i = 0; i < n && !va->has_nv12; i++) {
      if (formats[i].fourcc == VA_FOURCC_NV12) {
        va->nv12 = formats[i];
        va->has_nv12 = true;
      }
    }
  }
  free(formats);
  return va->has_nv12;
}

// The surface read back as NV12: derived where the driver maps its own
// memory, copied into an image where it does not.
static bool output(void *ctx, const H264Pic *pic) {
  TsiVa *va = ctx;
  if (lib.sync_surface(va->device->dpy, pic->surface) != VA_STATUS_SUCCESS) return false;
  VAImage image;
  bool derived = lib.derive_image(va->device->dpy, pic->surface, &image) == VA_STATUS_SUCCESS &&
    image.format.fourcc == VA_FOURCC_NV12;
  if (!derived) {
    if (!find_nv12(va)) return false;
    if (lib.create_image(va->device->dpy, &va->nv12, va->width, va->height, &image) != VA_STATUS_SUCCESS) return false;
    if (lib.get_image(va->device->dpy, pic->surface, 0, 0, (unsigned)va->width, (unsigned)va->height, image.image_id) !=
        VA_STATUS_SUCCESS) {
      lib.destroy_image(va->device->dpy, image.image_id);
      return false;
    }
  }
  void *mapped = NULL;
  bool ok = lib.map_buffer(va->device->dpy, image.buf, &mapped) == VA_STATUS_SUCCESS;
  if (ok) {
    const uint8_t *base = mapped;
    const TsiVaPicture picture = {
      .pic = pic, .width = va->width, .height = va->height, .y = base + image.offsets[0],
      .uv = base + image.offsets[1], .y_stride = image.pitches[0], .uv_stride = image.pitches[1],
    };
    ok = va->output(va->out_ctx, &picture);
    lib.unmap_buffer(va->device->dpy, image.buf);
  }
  lib.destroy_image(va->device->dpy, image.image_id);
  return ok;
}

// Each call the decoder makes, under the display's lock.
static bool locked_configure(void *ctx, int profile_idc, int width, int height, int surfaces) {
  pthread_mutex_lock(&va_lock);
  const bool ok = configure(ctx, profile_idc, width, height, surfaces);
  pthread_mutex_unlock(&va_lock);
  return ok;
}

static bool locked_create(void *ctx, H264Pic *pic) {
  pthread_mutex_lock(&va_lock);
  const bool ok = create(ctx, pic);
  pthread_mutex_unlock(&va_lock);
  return ok;
}

static void locked_release(void *ctx, H264Pic *pic) {
  pthread_mutex_lock(&va_lock);
  release_pic(ctx, pic);
  pthread_mutex_unlock(&va_lock);
}

static bool locked_metadata(void *ctx, const H264Sps *sps, const H264Pps *pps, H264Pic *const *refs, int count,
                            const H264Pic *pic) {
  pthread_mutex_lock(&va_lock);
  const bool ok = metadata(ctx, sps, pps, refs, count, pic);
  pthread_mutex_unlock(&va_lock);
  return ok;
}

static bool locked_slice(void *ctx, const H264Pps *pps, const H264Slice *s, H264Pic *const *l0, int n0,
                         H264Pic *const *l1, int n1, const uint8_t *data, size_t size) {
  pthread_mutex_lock(&va_lock);
  const bool ok = slice(ctx, pps, s, l0, n0, l1, n1, data, size);
  pthread_mutex_unlock(&va_lock);
  return ok;
}

static bool locked_decode(void *ctx, const H264Pic *pic) {
  pthread_mutex_lock(&va_lock);
  const bool ok = decode(ctx, pic);
  pthread_mutex_unlock(&va_lock);
  return ok;
}

static bool locked_output(void *ctx, const H264Pic *pic) {
  pthread_mutex_lock(&va_lock);
  const bool ok = output(ctx, pic);
  pthread_mutex_unlock(&va_lock);
  return ok;
}

TsiVa *tsi_va_h264_open(TsiVaOutput out, void *ctx, H264Accel *accel) {
  if (!have_shared()) return NULL;
  TsiVa *va = calloc(1, sizeof *va);
  if (!va) tsi_throw_named("RangeError", "out of memory making a VA-API decoder");
  va->device = &shared;
  va->output = out;
  va->out_ctx = ctx;
  *accel = (H264Accel){
    .ctx = va, .configure = locked_configure, .create = locked_create, .release = locked_release,
    .metadata = locked_metadata, .slice = locked_slice, .decode = locked_decode, .output = locked_output,
  };
  return va;
}
