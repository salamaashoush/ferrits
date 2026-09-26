// Chrome's `H264Decoder` and `H264DPB`, which a hardware H.264 decoder is
// driven by: which slices make a picture, its picture order count, the
// reference lists each slice is decoded against and how the stream reorders
// them, the marking that retires references, frame number gaps, and the
// bumping that outputs pictures in presentation order. The accelerator in
// front of the hardware sees nothing but parameter sets, slices and
// pictures, which is all VA-API is handed.
//
// Interlaced streams are refused, as Chrome refuses them.

#include "h264_decode.h"

#include "except.h"

#include <limits.h>
#include <stdlib.h>
#include <string.h>

typedef enum { NEED_METADATA, AFTER_RESET, DECODING, FAILED } State;

typedef struct {
  H264Pic *pics[H264_DPB_MAX + 1];
  int count, max;
} Dpb;

struct H264Decoder {
  H264Accel accel;
  H264Parser *parser;
  State state;
  int max_frame_num, max_pic_num, max_long_term_frame_idx;
  int max_num_reorder_frames;
  int profile, bit_depth, pic_w, pic_h;
  int visible_x, visible_y, visible_w, visible_h;
  bool configured;
  Dpb dpb;
  H264Pic *p0[H264_DPB_MAX + 1], *b0[H264_DPB_MAX + 1], *b1[H264_DPB_MAX + 1];
  int n_p0, n_b0, n_b1;
  H264Pic *curr;
  int curr_sps_id, curr_pps_id;
  int prev_frame_num, prev_ref_frame_num, prev_frame_num_offset;
  bool prev_has_memmgmnt5, prev_ref_has_memmgmnt5;
  int prev_ref_top_field_order_cnt, prev_ref_pic_order_cnt_msb, prev_ref_pic_order_cnt_lsb;
  int last_output_poc;
  int recovery_frame_cnt, recovery_frame_num;
  bool has_recovery_frame_cnt, has_recovery_frame_num;
  int stream_id;
};

static void pic_free(H264Decoder *d, H264Pic *pic) {
  if (!pic) return;
  if (pic->has_surface) d->accel.release(d->accel.ctx, pic);
  free(pic);
}

// `H264DPB`, each picture in it owned by it.
static void dpb_clear(H264Decoder *d) {
  for (int i = 0; i < d->dpb.count; i++) pic_free(d, d->dpb.pics[i]);
  d->dpb.count = 0;
}

static void dpb_remove_at(H264Decoder *d, int i) {
  pic_free(d, d->dpb.pics[i]);
  memmove(&d->dpb.pics[i], &d->dpb.pics[i + 1], (size_t)(d->dpb.count - i - 1) * sizeof d->dpb.pics[0]);
  d->dpb.count--;
}

static void dpb_delete(H264Decoder *d, const H264Pic *pic) {
  for (int i = 0; i < d->dpb.count; i++) {
    if (d->dpb.pics[i] == pic) {
      dpb_remove_at(d, i);
      return;
    }
  }
}

static void dpb_delete_unused(H264Decoder *d) {
  for (int i = 0; i < d->dpb.count;) {
    if (d->dpb.pics[i]->outputted && !d->dpb.pics[i]->ref) dpb_remove_at(d, i);
    else i++;
  }
}

static void dpb_set_max(H264Decoder *d, int max) {
  d->dpb.max = max;
  while (d->dpb.count > max) dpb_remove_at(d, d->dpb.count - 1);
}

static bool dpb_full(const H264Decoder *d) {
  return d->dpb.count >= d->dpb.max;
}

static int dpb_count_refs(const H264Decoder *d) {
  int n = 0;
  for (int i = 0; i < d->dpb.count; i++) n += d->dpb.pics[i]->ref;
  return n;
}

static void dpb_unmark_all(H264Decoder *d) {
  for (int i = 0; i < d->dpb.count; i++) d->dpb.pics[i]->ref = false;
}

static H264Pic *short_ref_by_pic_num(const H264Decoder *d, int pic_num) {
  for (int i = 0; i < d->dpb.count; i++) {
    H264Pic *p = d->dpb.pics[i];
    if (p->ref && !p->long_term && p->pic_num == pic_num) return p;
  }
  return NULL;
}

static H264Pic *long_ref_by_long_term_pic_num(const H264Decoder *d, int pic_num) {
  for (int i = 0; i < d->dpb.count; i++) {
    H264Pic *p = d->dpb.pics[i];
    if (p->ref && p->long_term && p->long_term_pic_num == pic_num) return p;
  }
  return NULL;
}

static H264Pic *long_ref_by_idx(const H264Decoder *d, int idx) {
  for (int i = 0; i < d->dpb.count; i++) {
    H264Pic *p = d->dpb.pics[i];
    if (p->ref && p->long_term && p->long_term_frame_idx == idx) return p;
  }
  return NULL;
}

static H264Pic *lowest_frame_num_wrap_short_ref(const H264Decoder *d) {
  H264Pic *best = NULL;
  for (int i = 0; i < d->dpb.count; i++) {
    H264Pic *p = d->dpb.pics[i];
    if (p->ref && !p->long_term && (!best || p->frame_num_wrap < best->frame_num_wrap)) best = p;
  }
  return best;
}

static int append_short_refs(const H264Decoder *d, H264Pic **out, int n) {
  for (int i = 0; i < d->dpb.count; i++) {
    if (d->dpb.pics[i]->ref && !d->dpb.pics[i]->long_term) out[n++] = d->dpb.pics[i];
  }
  return n;
}

static int append_long_refs(const H264Decoder *d, H264Pic **out, int n) {
  for (int i = 0; i < d->dpb.count; i++) {
    if (d->dpb.pics[i]->ref && d->dpb.pics[i]->long_term) out[n++] = d->dpb.pics[i];
  }
  return n;
}

static int by_pic_num_desc(const void *a, const void *b) {
  const H264Pic *x = *(H264Pic *const *)a, *y = *(H264Pic *const *)b;
  return (y->pic_num > x->pic_num) - (y->pic_num < x->pic_num);
}

static int by_long_term_pic_num_asc(const void *a, const void *b) {
  const H264Pic *x = *(H264Pic *const *)a, *y = *(H264Pic *const *)b;
  return (x->long_term_pic_num > y->long_term_pic_num) - (x->long_term_pic_num < y->long_term_pic_num);
}

static int by_poc_asc(const void *a, const void *b) {
  const H264Pic *x = *(H264Pic *const *)a, *y = *(H264Pic *const *)b;
  return (x->pic_order_cnt > y->pic_order_cnt) - (x->pic_order_cnt < y->pic_order_cnt);
}

static int by_poc_desc(const void *a, const void *b) {
  return by_poc_asc(b, a);
}

static void sort(H264Pic **pics, int n, int (*cmp)(const void *, const void *)) {
  if (n > 1) qsort(pics, (size_t)n, sizeof *pics, cmp);
}

H264Decoder *h264_decoder_new(H264Accel accel) {
  H264Decoder *d = calloc(1, sizeof *d);
  if (!d) tsi_throw_named("RangeError", "out of memory making an H.264 decoder");
  d->accel = accel;
  d->parser = h264_parser_new();
  d->state = NEED_METADATA;
  h264_decoder_reset(d);
  return d;
}

void h264_decoder_free(H264Decoder *d) {
  if (!d) return;
  pic_free(d, d->curr);
  dpb_clear(d);
  h264_parser_free(d->parser);
  free(d);
}

// `Reset`: what the stream has told the decoder is kept, so a stream can
// start again from its next IDR or recovery point without its SPS.
void h264_decoder_reset(H264Decoder *d) {
  pic_free(d, d->curr);
  d->curr = NULL;
  d->curr_sps_id = d->curr_pps_id = -1;
  d->prev_frame_num = d->prev_ref_frame_num = d->prev_frame_num_offset = -1;
  d->prev_has_memmgmnt5 = d->prev_ref_has_memmgmnt5 = false;
  d->prev_ref_top_field_order_cnt = d->prev_ref_pic_order_cnt_msb = d->prev_ref_pic_order_cnt_lsb = -1;
  d->n_p0 = d->n_b0 = d->n_b1 = 0;
  dpb_clear(d);
  d->last_output_poc = INT_MIN;
  d->has_recovery_frame_cnt = d->has_recovery_frame_num = false;
  if (d->state != NEED_METADATA && d->state != FAILED) d->state = AFTER_RESET;
}

static bool pic_order_counts(H264Decoder *d, H264Pic *pic) {
  const H264Sps *sps = h264_sps(d->parser, d->curr_sps_id);
  if (!sps) return false;
  long long top = 0, bottom = 0;
  if (pic->pic_order_cnt_type == 0) {
    int prev_msb = 0, prev_lsb = 0;
    if (!pic->idr) {
      if (d->prev_ref_has_memmgmnt5) {
        prev_lsb = d->prev_ref_top_field_order_cnt;
      } else {
        prev_msb = d->prev_ref_pic_order_cnt_msb;
        prev_lsb = d->prev_ref_pic_order_cnt_lsb;
      }
    }
    const int max_lsb = 1 << (sps->log2_max_pic_order_cnt_lsb_minus4 + 4);
    long long msb = prev_msb;
    if (pic->pic_order_cnt_lsb < prev_lsb && prev_lsb - pic->pic_order_cnt_lsb >= max_lsb / 2) msb += max_lsb;
    else if (pic->pic_order_cnt_lsb > prev_lsb && pic->pic_order_cnt_lsb - prev_lsb > max_lsb / 2) msb -= max_lsb;
    top = msb + pic->pic_order_cnt_lsb;
    bottom = top + pic->delta_pic_order_cnt_bottom;
    if (msb < INT_MIN || msb > INT_MAX || top < INT_MIN || top > INT_MAX || bottom < INT_MIN || bottom > INT_MAX)
      return false;
    pic->pic_order_cnt_msb = (int)msb;
  } else if (pic->pic_order_cnt_type == 1) {
    if (d->prev_has_memmgmnt5) d->prev_frame_num_offset = 0;
    long long offset = d->prev_frame_num_offset;
    if (pic->idr) offset = 0;
    else if (d->prev_frame_num > pic->frame_num) offset += d->max_frame_num;
    if (offset < INT_MIN || offset > INT_MAX) return false;
    pic->frame_num_offset = (int)offset;
    long long abs_frame_num = 0;
    if (sps->num_ref_frames_in_pic_order_cnt_cycle != 0) abs_frame_num = offset + pic->frame_num;
    if (abs_frame_num > INT_MAX) return false;
    if (pic->nal_ref_idc == 0 && abs_frame_num > 0) abs_frame_num--;
    long long expected = 0;
    if (abs_frame_num > 0) {
      if (sps->num_ref_frames_in_pic_order_cnt_cycle == 0) return false;
      const long long cycle = (abs_frame_num - 1) / sps->num_ref_frames_in_pic_order_cnt_cycle;
      const long long in_cycle = (abs_frame_num - 1) % sps->num_ref_frames_in_pic_order_cnt_cycle;
      expected = cycle * sps->expected_delta_per_pic_order_cnt_cycle;
      for (long long i = 0; i <= in_cycle; i++) expected += sps->offset_for_ref_frame[i];
    }
    if (!pic->nal_ref_idc) expected += sps->offset_for_non_ref_pic;
    top = expected + pic->delta_pic_order_cnt0;
    bottom = top + sps->offset_for_top_to_bottom_field + pic->delta_pic_order_cnt1;
    if (top < INT_MIN || top > INT_MAX || bottom < INT_MIN || bottom > INT_MAX) return false;
  } else if (pic->pic_order_cnt_type == 2) {
    if (d->prev_has_memmgmnt5) d->prev_frame_num_offset = 0;
    long long offset = d->prev_frame_num_offset;
    if (pic->idr) offset = 0;
    else if (d->prev_frame_num > pic->frame_num) offset += d->max_frame_num;
    if (offset < INT_MIN || offset > INT_MAX) return false;
    pic->frame_num_offset = (int)offset;
    long long temp = 0;
    if (pic->idr) temp = 0;
    else if (!pic->nal_ref_idc) temp = 2 * (offset + pic->frame_num) - 1;
    else temp = 2 * (offset + pic->frame_num);
    if (temp < INT_MIN || temp > INT_MAX) return false;
    top = bottom = temp;
  } else {
    return false;
  }
  pic->top_field_order_cnt = (int)top;
  pic->bottom_field_order_cnt = (int)bottom;
  pic->pic_order_cnt = pic->top_field_order_cnt < pic->bottom_field_order_cnt ? pic->top_field_order_cnt
                                                                              : pic->bottom_field_order_cnt;
  return true;
}

static void update_pic_nums(H264Decoder *d, int frame_num) {
  for (int i = 0; i < d->dpb.count; i++) {
    H264Pic *p = d->dpb.pics[i];
    if (!p->ref) continue;
    if (p->long_term) {
      p->long_term_pic_num = p->long_term_frame_idx;
    } else {
      p->frame_num_wrap = p->frame_num > frame_num ? p->frame_num - d->max_frame_num : p->frame_num;
      p->pic_num = p->frame_num_wrap;
    }
  }
}

// 8.2.4.2.1: short-term references by descending picture number, then
// long-term ones by ascending long-term picture number.
static void lists_p(H264Decoder *d) {
  int shorts = append_short_refs(d, d->p0, 0);
  sort(d->p0, shorts, by_pic_num_desc);
  d->n_p0 = append_long_refs(d, d->p0, shorts);
  sort(d->p0 + shorts, d->n_p0 - shorts, by_long_term_pic_num_asc);
}

// The first of `pics` ordered after `poc` by `cmp`, `upper_bound`.
static int upper_bound(H264Pic **pics, int n, int poc, bool ascending) {
  int i = 0;
  while (i < n && (ascending ? pics[i]->pic_order_cnt <= poc : pics[i]->pic_order_cnt >= poc)) i++;
  return i;
}

// 8.2.4.2.3 and 8.2.4.2.4.
static void lists_b(H264Decoder *d) {
  const int poc = d->curr->pic_order_cnt;
  int shorts = append_short_refs(d, d->b0, 0);
  sort(d->b0, shorts, by_poc_asc);
  int split = upper_bound(d->b0, shorts, poc, true);
  sort(d->b0, split, by_poc_desc);
  d->n_b0 = append_long_refs(d, d->b0, shorts);
  sort(d->b0 + shorts, d->n_b0 - shorts, by_long_term_pic_num_asc);
  shorts = append_short_refs(d, d->b1, 0);
  sort(d->b1, shorts, by_poc_desc);
  split = upper_bound(d->b1, shorts, poc, false);
  sort(d->b1, split, by_poc_asc);
  d->n_b1 = append_long_refs(d, d->b1, shorts);
  sort(d->b1 + shorts, d->n_b1 - shorts, by_long_term_pic_num_asc);
  if (d->n_b1 > 1 && d->n_b0 == d->n_b1 && memcmp(d->b0, d->b1, (size_t)d->n_b0 * sizeof d->b0[0]) == 0) {
    H264Pic *t = d->b1[0];
    d->b1[0] = d->b1[1];
    d->b1[1] = t;
  }
}

static int pic_num_f(const H264Decoder *d, const H264Pic *p) {
  return p->long_term ? d->max_pic_num : p->pic_num;
}

static int long_term_pic_num_f(const H264Decoder *d, const H264Pic *p) {
  return p->ref && p->long_term ? p->long_term_pic_num : 2 * (d->max_long_term_frame_idx + 1);
}

static void shift_insert(H264Pic **list, int from, int to, H264Pic *pic) {
  for (int i = to + 1; i > from; i--) list[i] = list[i - 1];
  list[from] = pic;
}

// 8.2.4.3: the list reordered as the slice says, one longer while it is.
static bool modify_list(H264Decoder *d, const H264Slice *s, int which, H264Pic **list, int *count) {
  const bool modify = which == 0 ? s->ref_pic_list_modification_l0 : s->ref_pic_list_modification_l1;
  const int active = which == 0 ? s->num_ref_idx_l0_active_minus1 : s->num_ref_idx_l1_active_minus1;
  const H264PicNumMod *mods = which == 0 ? s->mods_l0 : s->mods_l1;
  for (int i = *count; i < active + 2; i++) list[i] = NULL;
  *count = active + 1;
  if (!modify) return true;
  int pred = d->curr->pic_num, ref_idx = 0;
  for (int i = 0; i < 32; i++) {
    const H264PicNumMod *mod = &mods[i];
    if (mod->idc == 0 || mod->idc == 1) {
      int no_wrap;
      if (mod->idc == 0) {
        no_wrap = pred - (mod->value + 1);
        if (no_wrap < 0) no_wrap += d->max_pic_num;
      } else {
        no_wrap = pred + (mod->value + 1);
        if (no_wrap >= d->max_pic_num) no_wrap -= d->max_pic_num;
      }
      pred = no_wrap;
      const int pic_num = no_wrap > d->curr->pic_num ? no_wrap - d->max_pic_num : no_wrap;
      H264Pic *pic = short_ref_by_pic_num(d, pic_num);
      if (!pic || ref_idx > active) return false;
      shift_insert(list, ref_idx, active, pic);
      ref_idx++;
      for (int src = ref_idx, dst = ref_idx; src <= active + 1; src++) {
        const int num = list[src] ? pic_num_f(d, list[src]) : -1;
        if (num != pic_num) list[dst++] = list[src];
      }
    } else if (mod->idc == 2) {
      H264Pic *pic = long_ref_by_long_term_pic_num(d, mod->value);
      if (!pic || ref_idx > active) return false;
      shift_insert(list, ref_idx, active, pic);
      ref_idx++;
      for (int src = ref_idx, dst = ref_idx; src <= active + 1; src++) {
        if (!list[src] || long_term_pic_num_f(d, list[src]) != mod->value) list[dst++] = list[src];
      }
    } else {
      break;
    }
  }
  return true;
}

static bool output_pic(H264Decoder *d, H264Pic *pic) {
  pic->outputted = true;
  if (pic->nonexisting) return true;
  d->last_output_poc = pic->pic_order_cnt;
  return d->accel.output(d->accel.ctx, pic);
}

static bool finish_picture(H264Decoder *d, H264Pic *pic);

static bool finish_prev_frame(H264Decoder *d) {
  if (!d->curr) return true;
  if (!d->accel.decode(d->accel.ctx, d->curr)) return false;
  H264Pic *pic = d->curr;
  d->curr = NULL;
  return finish_picture(d, pic);
}

static bool output_all(H264Decoder *d) {
  if (!finish_prev_frame(d)) return false;
  H264Pic *waiting[H264_DPB_MAX + 1];
  int n = 0;
  for (int i = 0; i < d->dpb.count; i++) {
    if (!d->dpb.pics[i]->outputted) waiting[n++] = d->dpb.pics[i];
  }
  sort(waiting, n, by_poc_asc);
  for (int i = 0; i < n; i++) {
    if (!output_pic(d, waiting[i])) return false;
  }
  return true;
}

static bool flush(H264Decoder *d) {
  if (!output_all(d)) return false;
  dpb_clear(d);
  d->last_output_poc = INT_MIN;
  return true;
}

bool h264_decoder_flush(H264Decoder *d) {
  if (d->state == FAILED) return false;
  return flush(d);
}

// 8.2.5.4.
static bool memory_management(H264Decoder *d, H264Pic *pic) {
  for (int i = 0; i < 32; i++) {
    const H264Marking *m = &pic->marking[i];
    H264Pic *to_mark;
    switch (m->operation) {
      case 0:
        return true;
      case 1:
        to_mark = short_ref_by_pic_num(d, pic->pic_num - (m->difference_of_pic_nums_minus1 + 1));
        if (to_mark) to_mark->ref = false;
        break;
      case 2:
        to_mark = long_ref_by_long_term_pic_num(d, m->long_term_pic_num);
        if (!to_mark) return false;
        to_mark->ref = false;
        break;
      case 3: {
        to_mark = short_ref_by_pic_num(d, pic->pic_num - (m->difference_of_pic_nums_minus1 + 1));
        if (!to_mark) return false;
        H264Pic *previous = long_ref_by_idx(d, m->long_term_frame_idx);
        if (previous) previous->ref = false;
        to_mark->long_term = true;
        to_mark->long_term_frame_idx = m->long_term_frame_idx;
        break;
      }
      case 4:
        d->max_long_term_frame_idx = m->max_long_term_frame_idx_plus1 - 1;
        for (int j = 0; j < d->dpb.count; j++) {
          H264Pic *p = d->dpb.pics[j];
          if (p->ref && p->long_term && p->long_term_frame_idx > d->max_long_term_frame_idx) p->ref = false;
        }
        break;
      case 5:
        dpb_unmark_all(d);
        d->max_long_term_frame_idx = -1;
        pic->mem_mgmt_5 = true;
        break;
      case 6:
        for (int j = 0; j < d->dpb.count; j++) {
          H264Pic *p = d->dpb.pics[j];
          if (p->ref && p->long_term && p->long_term_frame_idx == m->long_term_frame_idx) p->ref = false;
        }
        pic->ref = true;
        pic->long_term = true;
        pic->long_term_frame_idx = m->long_term_frame_idx;
        break;
      default:
        return false;
    }
  }
  return true;
}

// 8.2.5.3.
static bool sliding_window(H264Decoder *d) {
  const H264Sps *sps = h264_sps(d->parser, d->curr_sps_id);
  if (!sps) return false;
  const int refs = dpb_count_refs(d), most = sps->max_num_ref_frames > 1 ? sps->max_num_ref_frames : 1;
  if (refs == most) {
    H264Pic *oldest = lowest_frame_num_wrap_short_ref(d);
    if (!oldest) return false;
    oldest->ref = false;
  } else if (refs > most) {
    return false;
  }
  return true;
}

static bool reference_marking(H264Decoder *d, H264Pic *pic) {
  if (pic->idr) {
    dpb_unmark_all(d);
    if (pic->long_term_reference_flag) {
      pic->long_term = true;
      pic->long_term_frame_idx = 0;
      d->max_long_term_frame_idx = 0;
    } else {
      pic->long_term = false;
      d->max_long_term_frame_idx = -1;
    }
    return true;
  }
  return pic->adaptive_ref_pic_marking_mode_flag ? memory_management(d, pic) : sliding_window(d);
}

// `FinishPicture`: marking, then as many pictures out in presentation order
// as the reorder depth allows, then the picture into the DPB if it is still
// needed there.
static bool finish_picture(H264Decoder *d, H264Pic *pic) {
  if (pic->ref) {
    if (!reference_marking(d, pic)) {
      pic_free(d, pic);
      return false;
    }
    d->prev_ref_has_memmgmnt5 = pic->mem_mgmt_5;
    d->prev_ref_top_field_order_cnt = pic->top_field_order_cnt;
    d->prev_ref_pic_order_cnt_msb = pic->pic_order_cnt_msb;
    d->prev_ref_pic_order_cnt_lsb = pic->pic_order_cnt_lsb;
    d->prev_ref_frame_num = pic->frame_num;
  }
  d->prev_frame_num = pic->frame_num;
  d->prev_has_memmgmnt5 = pic->mem_mgmt_5;
  d->prev_frame_num_offset = pic->frame_num_offset;
  dpb_delete_unused(d);
  if (d->has_recovery_frame_cnt) {
    if (d->recovery_frame_cnt >= d->max_frame_num) {
      pic_free(d, pic);
      return false;
    }
    d->recovery_frame_num = (d->recovery_frame_cnt + pic->frame_num) % d->max_frame_num;
    d->has_recovery_frame_num = true;
    d->has_recovery_frame_cnt = false;
  }
  if (pic->idr && d->has_recovery_frame_num) {
    d->has_recovery_frame_num = false;
    dpb_clear(d);
  }
  H264Pic *waiting[H264_DPB_MAX + 2];
  int n = 0;
  for (int i = 0; i < d->dpb.count; i++) {
    if (!d->dpb.pics[i]->outputted) waiting[n++] = d->dpb.pics[i];
  }
  waiting[n++] = pic;
  sort(waiting, n, by_poc_asc);
  int at = 0, remaining = n;
  while (remaining > d->max_num_reorder_frames || ((dpb_full(d) && (!pic->outputted || pic->ref)) && remaining)) {
    H264Pic *candidate = waiting[at];
    if (!d->has_recovery_frame_num || candidate->frame_num == d->recovery_frame_num) {
      d->has_recovery_frame_num = false;
      if (!output_pic(d, candidate)) {
        if (candidate != pic) pic_free(d, pic);
        return false;
      }
    }
    if (!candidate->ref && candidate != pic) dpb_delete(d, candidate);
    at++;
    remaining--;
  }
  if (!pic->outputted || pic->ref) {
    if (dpb_full(d)) {
      pic_free(d, pic);
      return false;
    }
    d->dpb.pics[d->dpb.count++] = pic;
  } else {
    pic_free(d, pic);
  }
  return true;
}

static bool update_max_reorder(H264Decoder *d, const H264Sps *sps) {
  if (sps->vui_present && sps->bitstream_restriction) {
    d->max_num_reorder_frames = sps->max_num_reorder_frames;
    if (d->max_num_reorder_frames > d->dpb.max) {
      d->max_num_reorder_frames = 0;
      return false;
    }
    return true;
  }
  const int p = sps->profile_idc;
  if (sps->constraint_set3 && (p == 44 || p == 86 || p == 100 || p == 110 || p == 122 || p == 244))
    d->max_num_reorder_frames = 0;
  else
    d->max_num_reorder_frames = d->dpb.max;
  return true;
}

// `ProcessPPSAndSPS`: a change of size, DPB, profile or depth outputs what
// is waiting and configures the accelerator afresh. A change of colour space
// alone does not, the feature that would make it being off.
static bool process_sps_pps(H264Decoder *d, int pps_id) {
  const H264Pps *pps = h264_pps(d->parser, pps_id);
  if (!pps) return false;
  const H264Sps *sps = h264_sps(d->parser, pps->sps_id);
  if (!sps || !sps->frame_mbs_only) return false;
  int w = 0, h = 0;
  h264_sps_coded_size(sps, &w, &h);
  if (w <= 0 || h <= 0) return false;
  const int width_mb = w / 16, height_mb = h / 16;
  int level = sps->level_idc;
  const int p = sps->profile_idc;
  if ((p == 66 || p == 77) && level == 11 && sps->constraint_set3) level = 9;
  const int max_dpb_mbs = h264_level_max_dpb_mbs(level);
  if (max_dpb_mbs == 0) return false;
  int max_dpb_frames = max_dpb_mbs / (width_mb * height_mb);
  if (max_dpb_frames > H264_DPB_MAX) max_dpb_frames = H264_DPB_MAX;
  int dpb_size = sps->max_num_ref_frames > sps->max_dec_frame_buffering ? sps->max_num_ref_frames
                                                                         : sps->max_dec_frame_buffering;
  if (max_dpb_frames > dpb_size) dpb_size = max_dpb_frames;
  if (dpb_size == 0 || dpb_size > H264_DPB_MAX) return false;
  if (sps->chroma_format_idc != 1) return false;
  if (p != 66 && p != 77 && p != 88 && p != 100 && p != 110 && p != 122 && p != 244 && p != 83 && p != 86 &&
      p != 128 && p != 118)
    return false;
  if (sps->bit_depth_luma_minus8 != sps->bit_depth_chroma_minus8) return false;
  const int depth = sps->bit_depth_luma_minus8 + 8;
  if (depth != 8 && depth != 10 && depth != 12 && depth != 14) return false;
  const bool eight_only = p == 66 || p == 77 || p == 88 || p == 100 || p == 83 || p == 86 || p == 128 || p == 118;
  if ((eight_only && depth != 8) || ((p == 110 || p == 122) && depth > 10)) return false;
  if (!d->configured || d->pic_w != w || d->pic_h != h || d->dpb.max != dpb_size || d->profile != p ||
      d->bit_depth != depth) {
    if (d->configured && !flush(d)) return false;
    d->profile = p;
    d->bit_depth = depth;
    d->pic_w = w;
    d->pic_h = h;
    dpb_set_max(d, dpb_size);
    d->n_p0 = d->n_b0 = d->n_b1 = 0;
    if (!d->accel.configure(d->accel.ctx, p, w, h, dpb_size + 2)) return false;
    d->configured = true;
  }
  int vx = 0, vy = 0, vw = w, vh = h;
  if (!h264_sps_visible_rect(sps, &vx, &vy, &vw, &vh) || vx + vw > w || vy + vh > h) {
    vx = vy = 0;
    vw = w;
    vh = h;
  }
  d->visible_x = vx;
  d->visible_y = vy;
  d->visible_w = vw;
  d->visible_h = vh;
  return update_max_reorder(d, sps);
}

static bool fill_from_slice(const H264Sps *sps, const H264Slice *s, H264Pic *pic) {
  pic->idr = s->idr_pic_flag;
  if (pic->idr) pic->idr_pic_id = s->idr_pic_id;
  if (s->field_pic_flag) return false;
  pic->nal_ref_idc = s->nal_ref_idc;
  pic->ref = s->nal_ref_idc != 0;
  pic->frame_num = pic->pic_num = s->frame_num;
  if (!sps) return false;
  pic->pic_order_cnt_type = sps->pic_order_cnt_type;
  if (pic->pic_order_cnt_type == 0) {
    pic->pic_order_cnt_lsb = s->pic_order_cnt_lsb;
    pic->delta_pic_order_cnt_bottom = s->delta_pic_order_cnt_bottom;
  } else if (pic->pic_order_cnt_type == 1) {
    pic->delta_pic_order_cnt0 = s->delta_pic_order_cnt0;
    pic->delta_pic_order_cnt1 = s->delta_pic_order_cnt1;
  }
  return true;
}

static bool init_nonexisting(H264Decoder *d, H264Pic *pic, int frame_num) {
  pic->nonexisting = true;
  pic->nal_ref_idc = 1;
  pic->frame_num = pic->pic_num = frame_num;
  pic->adaptive_ref_pic_marking_mode_flag = false;
  pic->ref = true;
  pic->long_term_reference_flag = false;
  return pic_order_counts(d, pic);
}

static H264Pic *new_pic(void) {
  H264Pic *pic = calloc(1, sizeof *pic);
  if (!pic) tsi_throw_named("RangeError", "out of memory decoding H.264");
  return pic;
}

// 8.2.5.2, with a gap longer than the DPB fast-forwarded past what it would
// push out anyway.
static bool frame_num_gap(H264Decoder *d, int frame_num) {
  const H264Sps *sps = h264_sps(d->parser, d->curr_sps_id);
  if (!sps) return false;
  // Chrome goes on past a gap the stream does not allow, which a seek in
  // some streams produces.
  if (!sps->gaps_in_frame_num_value_allowed) return true;
  int unused = (d->prev_ref_frame_num + 1) % d->max_frame_num;
  const int gap = (frame_num - unused + d->max_frame_num) % d->max_frame_num;
  if (gap > H264_DPB_MAX) {
    const int skip = gap - H264_DPB_MAX;
    if (d->has_recovery_frame_num) {
      const int offset = (d->recovery_frame_num - unused + d->max_frame_num) % d->max_frame_num;
      if (offset < skip) d->has_recovery_frame_num = false;
    }
    if (d->prev_has_memmgmnt5) {
      d->prev_frame_num_offset = 0;
      d->prev_has_memmgmnt5 = false;
    }
    int wraps = 0;
    if (d->prev_frame_num > unused) wraps++;
    if (unused + skip > d->max_frame_num) wraps++;
    if (wraps > 0) {
      const long long offset = (long long)d->prev_frame_num_offset + (long long)wraps * d->max_frame_num;
      if (offset > INT_MAX) return false;
      d->prev_frame_num_offset = (int)offset;
    }
    const int advanced = (unused + skip) % d->max_frame_num;
    d->prev_ref_frame_num = (advanced - 1 + d->max_frame_num) % d->max_frame_num;
    d->prev_frame_num = d->prev_ref_frame_num;
    d->prev_ref_has_memmgmnt5 = false;
    unused = advanced;
  }
  while (unused != frame_num) {
    H264Pic *pic = new_pic();
    if (!init_nonexisting(d, pic, unused)) {
      free(pic);
      return false;
    }
    update_pic_nums(d, unused);
    if (!finish_picture(d, pic)) return false;
    unused = (unused + 1) % d->max_frame_num;
  }
  return true;
}

static bool start_frame(H264Decoder *d, const H264Slice *s) {
  d->curr_pps_id = s->pps_id;
  const H264Pps *pps = h264_pps(d->parser, d->curr_pps_id);
  if (!pps) return false;
  d->curr_sps_id = pps->sps_id;
  const H264Sps *sps = h264_sps(d->parser, d->curr_sps_id);
  if (!sps) return false;
  d->max_frame_num = 1 << (sps->log2_max_frame_num_minus4 + 4);
  if (s->idr_pic_flag) d->prev_ref_frame_num = 0;
  if (s->frame_num != d->prev_ref_frame_num && s->frame_num != (d->prev_ref_frame_num + 1) % d->max_frame_num) {
    if (!frame_num_gap(d, s->frame_num)) return false;
  }
  H264Pic *pic = d->curr;
  if (!fill_from_slice(sps, s, pic) || !pic_order_counts(d, pic)) return false;
  pic->long_term_reference_flag = s->long_term_reference;
  pic->adaptive_ref_pic_marking_mode_flag = s->adaptive_ref_pic_marking;
  if (s->adaptive_ref_pic_marking) memcpy(pic->marking, s->marking, sizeof pic->marking);
  pic->visible_x = d->visible_x;
  pic->visible_y = d->visible_y;
  pic->visible_w = d->visible_w;
  pic->visible_h = d->visible_h;
  pic->bitstream_id = d->stream_id;
  pic->sar_w = sps->sar_width;
  pic->sar_h = sps->sar_height;
  pic->primaries = pic->transfer = pic->matrix = 2;
  pic->range = 0;
  if (sps->video_signal_type_present) {
    pic->range = sps->video_full_range ? 2 : 1;
    if (sps->colour_description_present) {
      pic->primaries = sps->colour_primaries;
      pic->transfer = sps->transfer_characteristics;
      pic->matrix = sps->matrix_coefficients;
    }
  }
  update_pic_nums(d, s->frame_num);
  lists_p(d);
  lists_b(d);
  return d->accel.metadata(d->accel.ctx, sps, pps, d->p0, d->n_p0, pic);
}

// 7.4.1.2.4.
static bool new_primary_picture(const H264Decoder *d, const H264Sps *sps, const H264Slice *s) {
  const H264Pic *c = d->curr;
  if (!c) return true;
  if (s->frame_num != c->frame_num || s->pps_id != d->curr_pps_id || s->nal_ref_idc != c->nal_ref_idc ||
      s->idr_pic_flag != c->idr || (s->idr_pic_flag && (s->idr_pic_id != c->idr_pic_id || s->first_mb_in_slice == 0)))
    return true;
  if (!sps) return false;
  if (sps->pic_order_cnt_type == c->pic_order_cnt_type) {
    if (c->pic_order_cnt_type == 0) {
      if (s->pic_order_cnt_lsb != c->pic_order_cnt_lsb || s->delta_pic_order_cnt_bottom != c->delta_pic_order_cnt_bottom)
        return true;
    } else if (c->pic_order_cnt_type == 1) {
      if (s->delta_pic_order_cnt0 != c->delta_pic_order_cnt0 || s->delta_pic_order_cnt1 != c->delta_pic_order_cnt1)
        return true;
    }
  }
  return false;
}

static bool preprocess_slice(H264Decoder *d, const H264Slice *s) {
  if (!new_primary_picture(d, h264_sps(d->parser, d->curr_sps_id), s)) return true;
  if (!finish_prev_frame(d)) return false;
  if (s->first_mb_in_slice != 0) return false;
  if (s->idr_pic_flag) {
    if (!s->no_output_of_prior_pics && !flush(d)) return false;
    dpb_clear(d);
    d->last_output_poc = INT_MIN;
  }
  return true;
}

static bool process_slice(H264Decoder *d, const H264Slice *s) {
  d->max_pic_num = s->field_pic_flag ? 2 * d->max_frame_num : d->max_frame_num;
  H264Pic *l0[34], *l1[34];
  int n0 = 0, n1 = 0;
  if (h264_slice_is_p(s) || h264_slice_is_sp(s)) {
    memcpy(l0, d->p0, (size_t)d->n_p0 * sizeof l0[0]);
    n0 = d->n_p0;
    if (!modify_list(d, s, 0, l0, &n0)) return false;
  } else if (h264_slice_is_b(s)) {
    memcpy(l0, d->b0, (size_t)d->n_b0 * sizeof l0[0]);
    n0 = d->n_b0;
    memcpy(l1, d->b1, (size_t)d->n_b1 * sizeof l1[0]);
    n1 = d->n_b1;
    if (!modify_list(d, s, 0, l0, &n0) || !modify_list(d, s, 1, l1, &n1)) return false;
  }
  const H264Pps *pps = h264_pps(d->parser, d->curr_pps_id);
  if (!pps) return false;
  return d->accel.slice(d->accel.ctx, pps, s, l0, n0, l1, n1, s->nalu_data, s->nalu_size);
}

#define FAIL() do { d->state = FAILED; return H264_DECODE_ERROR; } while (0)

H264DecodeResult h264_decode(H264Decoder *d, int bitstream_id, const uint8_t *data, size_t size) {
  if (d->state == FAILED) return H264_DECODE_ERROR;
  d->stream_id = bitstream_id;
  h264_parser_stream(d->parser, data, size);
  H264Slice slice;
  for (;;) {
    H264Nalu nalu;
    const H264Result r = h264_next_nalu(d->parser, &nalu);
    if (r == H264_END) {
      if (!finish_prev_frame(d)) FAIL();
      return H264_DECODE_OK;
    }
    if (r != H264_OK) FAIL();
    switch (nalu.type) {
      case H264_NAL_SLICE:
      case H264_NAL_IDR: {
        if (nalu.type == H264_NAL_SLICE && (d->state == FAILED || (d->state == AFTER_RESET && !d->has_recovery_frame_cnt)))
          break;
        if (d->state == NEED_METADATA) break;
        if (h264_parse_slice(d->parser, &nalu, &slice) != H264_OK) FAIL();
        if (!preprocess_slice(d, &slice)) FAIL();
        if (!d->curr) {
          if (!process_sps_pps(d, slice.pps_id)) FAIL();
          d->curr = new_pic();
          if (!d->accel.create(d->accel.ctx, d->curr)) FAIL();
          if (!start_frame(d, &slice)) FAIL();
        }
        if (!process_slice(d, &slice)) FAIL();
        d->state = DECODING;
        break;
      }
      case H264_NAL_SPS: {
        int id = -1;
        if (!finish_prev_frame(d)) FAIL();
        if (h264_parse_sps(d->parser, &id) != H264_OK) FAIL();
        if (d->state == NEED_METADATA) d->state = AFTER_RESET;
        break;
      }
      case H264_NAL_PPS: {
        int id = -1;
        if (!finish_prev_frame(d)) FAIL();
        if (h264_parse_pps(d->parser, &id) != H264_OK) FAIL();
        break;
      }
      case H264_NAL_AUD:
      case H264_NAL_END_SEQUENCE:
      case H264_NAL_END_STREAM:
        if (d->state != DECODING) break;
        if (!finish_prev_frame(d)) FAIL();
        break;
      case H264_NAL_SEI: {
        int count = -1;
        if (h264_parse_sei_recovery(d->parser, &count) != H264_OK) break;
        if (count >= 0 && d->state == AFTER_RESET && !d->has_recovery_frame_cnt && !d->has_recovery_frame_num) {
          d->recovery_frame_cnt = count;
          d->has_recovery_frame_cnt = true;
        }
        break;
      }
      default:
        break;
    }
  }
}
