// What each node does with a render quantum.
//
// A processor reads its inputs from `in_bus`, already gathered and mixed to
// the channel count the node's configuration computes, and its parameters
// from their `values` or `last`, already evaluated; it writes `out_bus`,
// either into storage it borrows from the pool or by passing an input's
// storage through untouched. Each is Chrome's algorithm for the same node,
// named after the handler it follows, because the page is the reference a
// program's output is held to.

#include "audio.h"

#include "except.h"
#include "vendor/pffft/pffft.h"

#include <limits.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>

// The float arithmetic here follows Chrome's SSE kernels operation by
// operation, which a fused multiply-add would not.
#pragma STDC FP_CONTRACT OFF

enum { LINE = 64 };

static void *line_alloc(size_t bytes) {
  size_t rounded = (bytes + LINE - 1) & ~(size_t)(LINE - 1);
  void *p = aligned_alloc(LINE, rounded ? rounded : LINE);
  if (!p) tsi_audio_throw("NotSupportedError", "not enough memory for the audio node");
  return p;
}

static void *zalloc(size_t bytes) {
  void *p = calloc(1, bytes ? bytes : 1);
  if (!p) tsi_audio_throw("NotSupportedError", "not enough memory for the audio node");
  return p;
}

static void output_silence(AudioEngine *e, AudioBus *bus, int32_t channels) {
  bus->channels = channels;
  bus->silent = true;
  for (int32_t c = 0; c < channels; c++) bus->ch[c] = e->zeros;
}

// The input as the output, sharing its storage: what a unity gain and the
// destination do, and what costs nothing.
static void pass_through(AudioBus *out, const AudioBus *in) {
  *out = *in;
  if (in->silent) return;
  for (int32_t c = 0; c < in->channels; c++) tsi_audio_retain_buffer(out->ch[c]);
}

// ---- the destination and the listener --------------------------------------------------

static void destination_process(AudioNode *node, AudioEngine *e) {
  (void)e;
  pass_through(&node->out_bus[0], &node->in_bus[0]);
}

static void nothing(AudioNode *node, AudioEngine *e) {
  (void)node;
  (void)e;
}

// ---- GainNode ---------------------------------------------------------------------------------

static void gain_process(AudioNode *node, AudioEngine *e) {
  const AudioBus *in = &node->in_bus[0];
  AudioBus *out = &node->out_bus[0];
  const AudioParam *gain = node->params[0];
  const int32_t n = e->quantum;
  const int32_t channels = in->channels;
  if (!node->in_heads[0] || in->silent) {
    output_silence(e, out, channels);
    return;
  }
  if (gain->constant) {
    const float g = gain->last;
    if (g == 0) {
      output_silence(e, out, channels);
      return;
    }
    if (g == 1) {
      pass_through(out, in);
      return;
    }
    if (!tsi_audio_bus_alloc(e, out, channels)) return;
    for (int32_t c = 0; c < channels; c++) {
      const float *restrict x = in->ch[c];
      float *restrict y = out->ch[c];
      for (int32_t i = 0; i < n; i++) y[i] = x[i] * g;
    }
    return;
  }
  if (!tsi_audio_bus_alloc(e, out, channels)) return;
  const float *restrict g = gain->values;
  for (int32_t c = 0; c < channels; c++) {
    const float *restrict x = in->ch[c];
    float *restrict y = out->ch[c];
    for (int32_t i = 0; i < n; i++) y[i] = x[i] * g[i];
  }
}

static double no_tail(AudioNode *node, AudioEngine *e) {
  (void)node;
  (void)e;
  return 0;
}

// ---- ConstantSourceNode ------------------------------------------------------------------------

static void constant_process(AudioNode *node, AudioEngine *e) {
  AudioBus *out = &node->out_bus[0];
  out->channels = 1;
  AudioSpan span = tsi_audio_schedule(node, e);
  if (!span.frames) {
    output_silence(e, out, 1);
    return;
  }
  const AudioParam *offset = node->params[0];
  if (offset->constant && offset->last == 0) {
    output_silence(e, out, 1);
    return;
  }
  if (!tsi_audio_bus_alloc(e, out, 1)) return;
  float *y = out->ch[0];
  memset(y, 0, (size_t)e->quantum * sizeof(float));
  if (offset->constant) {
    for (int32_t i = span.offset; i < span.offset + span.frames; i++) y[i] = offset->last;
  } else {
    memcpy(y + span.offset, offset->values + span.offset, (size_t)span.frames * sizeof(float));
  }
}

// ---- OscillatorNode ------------------------------------------------------------------------------

enum {
  SHAPE_SINE = 0,
  SHAPE_SQUARE,
  SHAPE_SAWTOOTH,
  SHAPE_TRIANGLE,
  SHAPE_CUSTOM,
};

enum {
  SET_WAVE = 1,
  SET_BUFFER,
  SET_LOOP,
  SET_LOOP_START,
  SET_LOOP_END,
};

typedef struct {
  AudioWave *wave;
  double index;
  float *increments;
  float *detune;
} Oscillator;

static const float kInterpolate2Point = 0.3f;
static const float kInterpolate3Point = 0.16f;

static float clamp_frequency(float f, float nyquist) {
  if (isnan(f)) return nyquist;
  return f < -nyquist ? -nyquist : f > nyquist ? nyquist : f;
}

// A read position as the table index Chrome's `static_cast<unsigned>` makes of
// it on x86: truncated through 64 bits and wrapped, which a position a
// negative frequency has walked below zero needs to be defined at all.
static unsigned to_index(double index) { return (unsigned)(uint64_t)(int64_t)index; }

static float do_interpolation(double index, float incr, unsigned mask, float table_factor,
                              const float *lower, const float *higher) {
  double sample_lower = 0;
  double sample_higher = 0;
  unsigned i0 = to_index(index);
  if (incr >= kInterpolate2Point) {
    unsigned i2 = (i0 + 1) & mask;
    i0 &= mask;
    double f = (double)((float)index - (float)i0);
    sample_higher = (1 - f) * (double)higher[i0] + f * (double)higher[i2];
    sample_lower = (1 - f) * (double)lower[i0] + f * (double)lower[i2];
  } else if (incr >= kInterpolate3Point) {
    unsigned at[3];
    for (int k = -1; k <= 1; k++) at[k + 1] = (i0 + (unsigned)k) & mask;
    double t = index - (double)i0;
    double a[3] = {0.5 * t * (t - 1), 1 - t * t, 0.5 * t * (t + 1)};
    for (int k = 0; k < 3; k++) {
      sample_lower += a[k] * (double)lower[at[k]];
      sample_higher += a[k] * (double)higher[at[k]];
    }
  } else {
    unsigned at[5];
    for (int k = -2; k <= 2; k++) at[k + 2] = (i0 + (unsigned)k) & mask;
    double t = index - (double)i0;
    double t2 = t * t;
    double a[5] = {t * (t2 - 1) * (t - 2) / 24, -t * (t - 1) * (t2 - 4) / 6, (t2 - 1) * (t2 - 4) / 4,
                   -t * (t + 1) * (t2 - 4) / 6, t * (t2 - 1) * (t + 2) / 24};
    for (int k = 0; k < 5; k++) {
      sample_lower += a[k] * (double)lower[at[k]];
      sample_higher += a[k] * (double)higher[at[k]];
    }
  }
  return (float)((1 - (double)table_factor) * sample_higher + (double)table_factor * sample_lower);
}

static double wrap(double index, double inv_size, unsigned size) {
  return index - floor(index * inv_size) * (double)size;
}

// SSE2's floor, which it does not have: truncate, then step down where that
// rounded a negative quotient up.
static float wrap_float(float x, float size, float inv_size) {
  const float r = x * inv_size;
  int32_t f = (int32_t)r;
  if (r < (float)f) f -= 1;
  return x - (float)f * size;
}

static double wrap_double(double x, double size, double inv_size) {
  const double r = x * inv_size;
  int32_t f = (int32_t)r;
  if (r < (double)f) f -= 1;
  return x - (double)f * size;
}

// One frame from a pair of tables with the read position in double, which
// is Chrome's scalar path.
static float table_sample(double index, unsigned mask, float factor, const float *lower,
                          const float *higher) {
  const unsigned i0 = to_index(index) & mask;
  const unsigned i1 = (i0 + 1) & mask;
  const float f = (float)index - (float)i0;
  const float hi = higher[i0] + f * (higher[i1] - higher[i0]);
  const float lo = lower[i0] + f * (lower[i1] - lower[i0]);
  return hi + factor * (lo - hi);
}

// Chrome's k-rate oscillator on x86: `ProcessKRateVector` four frames at a
// time with the read position in float, the remainder in double, and the
// position carried to the next quantum recomputed from where this one began.
static double osc_k_rate(const AudioWave *wave, float frequency, float *dest, int32_t n, double index) {
  const unsigned size = (unsigned)wave->size;
  const double inv_size = 1.0 / size;
  const unsigned mask = size - 1;
  const float *lower, *higher;
  float factor;
  tsi_audio_wave_tables(wave, frequency, &lower, &higher, &factor);
  const float incr = frequency * wave->rate_scale;
  if (incr >= kInterpolate2Point) {
    int32_t k = 0;
    double v = index;
    const int32_t loops = n / 4;
    if (loops > 0) {
      const float size_f = (float)size;
      const float inv_f = 1.0f / (float)size;
      const float step = 4 * incr;
      float lane[4];
      for (int j = 0; j < 4; j++) lane[j] = wrap_float((float)(index + (double)((float)j * incr)), size_f, inv_f);
      for (int32_t loop = 0; loop < loops; loop++, k += 4) {
        for (int j = 0; j < 4; j++) {
          const unsigned r0 = (unsigned)(int32_t)lane[j] & mask;
          const unsigned r1 = (r0 + 1) & mask;
          const float f = lane[j] - (float)(int32_t)r0;
          const float hi = higher[r0] + f * (higher[r1] - higher[r0]);
          const float lo = lower[r0] + f * (lower[r1] - lower[r0]);
          dest[k + j] = hi + factor * (lo - hi);
          lane[j] = wrap_float(lane[j] + step, size_f, inv_f);
        }
      }
      v = index + (double)k * (double)incr;
      v = wrap(v, inv_size, size);
    }
    for (; k < n; k++) {
      dest[k] = table_sample(v, mask, factor, lower, higher);
      v += (double)incr;
      v = wrap(v, inv_size, size);
    }
    index += (double)n * (double)incr;
    return wrap(index, inv_size, size);
  }
  for (int32_t k = 0; k < n; k++) {
    dest[k] = do_interpolation(index, fabsf(incr), mask, factor, lower, higher);
    index += (double)incr;
    index = wrap(index, inv_size, size);
  }
  return index;
}

// Chrome's `ProcessARateVectorKernel` on x86: four frames whose read
// positions are the start plus a running sum of their increments in double,
// interpolated in float.
static double osc_a_kernel(float *dest, double index, const float *incr, unsigned size,
                           const float *const lower[4], const float *const higher[4],
                           const float factor[4]) {
  const double inv_size = 1.0 / size;
  const unsigned mask = size - 1;
  double sum[4];
  sum[0] = (double)incr[0];
  for (int m = 1; m < 4; m++) sum[m] = sum[m - 1] + (double)incr[m];
  double at[4] = {index, index + sum[0], index + sum[1], index + sum[2]};
  for (int m = 0; m < 4; m++) {
    at[m] = wrap_double(at[m], (double)size, inv_size);
    const unsigned r0 = (unsigned)(int32_t)at[m] & mask;
    const unsigned r1 = (r0 + 1) & mask;
    const float f = (float)at[m] - (float)(int32_t)r0;
    const float hi = higher[m][r0] + f * (higher[m][r1] - higher[m][r0]);
    const float lo = lower[m][r0] + f * (lower[m][r1] - lower[m][r0]);
    dest[m] = hi + factor[m] * (lo - hi);
  }
  index += sum[3];
  return index - floor(index * inv_size) * (double)size;
}

// Chrome's `ProcessARate`: groups of four through the kernel where every
// step in the group is big enough for linear interpolation, the general
// interpolator otherwise, and the remainder frame by frame.
static double osc_a_rate(const AudioWave *wave, const float *increments, float *dest, int32_t n,
                         double index) {
  const unsigned size = (unsigned)wave->size;
  const double inv_size = 1.0 / size;
  const unsigned mask = size - 1;
  const float inv_rate_scale = 1 / wave->rate_scale;
  int32_t k = 0;
  for (int32_t loop = 0; loop < n / 4; loop++, k += 4) {
    bool big = true;
    const float *lower[4];
    const float *higher[4];
    float factor[4];
    for (int m = 0; m < 4; m++) {
      const float incr = increments[k + m];
      big = big && fabsf(incr) >= kInterpolate2Point;
      tsi_audio_wave_tables(wave, inv_rate_scale * incr, &lower[m], &higher[m], &factor[m]);
    }
    if (big) {
      index = osc_a_kernel(dest + k, index, increments + k, size, lower, higher, factor);
    } else {
      for (int m = 0; m < 4; m++) {
        dest[k + m] = do_interpolation(index, fabsf(increments[k + m]), mask, factor[m], lower[m], higher[m]);
        index += (double)increments[k + m];
        index = wrap(index, inv_size, size);
      }
    }
  }
  for (int32_t m = k; m < n; m++) {
    const float incr = increments[m];
    const float *lower, *higher;
    float factor;
    tsi_audio_wave_tables(wave, inv_rate_scale * incr, &lower, &higher, &factor);
    dest[m] = do_interpolation(index, fabsf(incr), mask, factor, lower, higher);
    index += (double)incr;
    index = wrap(index, inv_size, size);
  }
  return index;
}

static void oscillator_process(AudioNode *node, AudioEngine *e) {
  Oscillator *osc = node->state;
  AudioBus *out = &node->out_bus[0];
  out->channels = 1;
  if (!osc->wave) {
    output_silence(e, out, 1);
    return;
  }
  AudioSpan span = tsi_audio_schedule(node, e);
  if (!span.frames) {
    output_silence(e, out, 1);
    return;
  }
  const AudioWave *wave = osc->wave;
  const AudioParam *frequency = node->params[0];
  const AudioParam *detune = node->params[1];
  const float nyquist = e->rate / 2;
  const int32_t n = e->quantum;
  float rate_scale = wave->rate_scale;
  // Chrome's `CalculateSampleAccuratePhaseIncrements`.
  bool sample_accurate = false;
  float final_scale = rate_scale;
  float *incr = osc->increments;
  if (!frequency->constant) {
    sample_accurate = true;
    memcpy(incr, frequency->values, (size_t)n * sizeof(float));
  } else {
    final_scale *= frequency->last;
  }
  if (!detune->constant) {
    // Cents to a ratio as Chrome does it: by the float nearest 1/1200, not
    // by dividing, since the rounding of the one and not the other is what
    // an oscillator's phase accumulates.
    const float k = (float)(1.0 / 1200);
    if (!sample_accurate) {
      for (int32_t i = 0; i < n; i++) incr[i] = exp2f(detune->values[i] * k);
    } else {
      for (int32_t i = 0; i < n; i++) incr[i] *= exp2f(detune->values[i] * k);
    }
    sample_accurate = true;
  } else {
    final_scale *= exp2f(detune->last / 1200);
  }
  if (sample_accurate) {
    for (int32_t i = 0; i < n; i++) incr[i] = clamp_frequency(incr[i], nyquist) * final_scale;
  }
  float freq = 0;
  if (!sample_accurate) {
    freq = frequency->last * exp2f(detune->last / 1200);
    freq = clamp_frequency(freq, nyquist);
  }
  if (!tsi_audio_bus_alloc(e, out, 1)) return;
  float *y = out->ch[0];
  memset(y, 0, (size_t)n * sizeof(float));
  int32_t at = span.offset;
  int32_t count = span.frames;
  double index = osc->index;
  if (span.start_offset > 0) {
    at++;
    count--;
    index += (1 - span.start_offset) * (double)freq * (double)rate_scale;
  } else if (span.start_offset < 0) {
    index = -span.start_offset * (double)freq * (double)rate_scale;
  }
  // Chrome reads the per-frame increments from the start of the quantum
  // even when the source starts partway into it, so a mid-quantum start
  // under automation takes the first frames' values; the page is what a
  // program here is held to.
  if (count > 0) {
    if (sample_accurate) index = osc_a_rate(wave, incr, y + at, count, index);
    else index = osc_k_rate(wave, freq, y + at, count, index);
  }
  osc->index = index;
}

static void oscillator_set(AudioNode *node, AudioEngine *e, AudioMsg *m) {
  Oscillator *osc = node->state;
  if (m->op != MSG_SET || m->i0 != SET_WAVE) return;
  AudioGarbage *old = m->p2;
  old->ptr = osc->wave;
  osc->wave = m->p1;
  tsi_audio_notice(e, &old->notice);
}

static void release_wave(void *wave) { tsi_audio_wave_release(wave); }

static void oscillator_free(AudioNode *node) {
  Oscillator *osc = node->state;
  if (!osc) return;
  tsi_audio_wave_release(osc->wave);
  free(osc->increments);
  free(osc->detune);
  free(osc);
}

// The control thread's half of `type` and `setPeriodicWave`: the tables are
// made here and handed over with a record to give the old ones back in.
void tsi_audio_oscillator_wave(AudioNode *node, AudioWave *wave) {
  AudioEngine *e = node->engine;
  AudioGarbage *old = tsi_audio_garbage(release_wave, NULL);
  AudioMsg *m = tsi_audio_msg(e, MSG_SET);
  m->p0 = node;
  m->i0 = SET_WAVE;
  m->p1 = wave;
  m->p2 = old;
  tsi_audio_send(e, m);
}

// ---- AudioBufferSourceNode ---------------------------------------------------------------------

typedef struct {
  AudioData *data;
  bool looping;
  bool did_loop;
  double loop_start;
  double loop_end;
  double virtual_start;
  double virtual_end;
  double read_index;
  double played;
  double min_rate;
} BufferSource;

static const double kMaxRate = 1024.0;

static double time_to_floating_frame(double time, double rate) {
  const double frame = time * rate;
  const double round_frame = round(frame);
  const double tolerance = (round_frame > 1 ? round_frame : 1) * (10.0 * 2.220446049250313e-16);
  if (fabs(frame - round_frame) <= tolerance) return round_frame;
  return frame;
}

static void update_loop_points(BufferSource *b) {
  if (!b->data) {
    b->virtual_start = 0;
    b->virtual_end = 0;
    return;
  }
  const double rate = (double)b->data->rate;
  const double length = (double)b->data->length;
  const double duration = length / rate;
  b->virtual_start = 0;
  b->virtual_end = length;
  if (!b->looping) return;
  double start = b->loop_start < 0 ? 0 : b->loop_start > duration ? duration : b->loop_start;
  double end = b->loop_end == 0 ? duration : b->loop_end < 0 ? 0 : b->loop_end > duration ? duration : b->loop_end;
  if (start < end) {
    if (start > 0) b->virtual_start = time_to_floating_frame(start, rate);
    if (end < duration) b->virtual_end = time_to_floating_frame(end, rate);
  }
  if (b->virtual_start >= b->virtual_end) {
    b->virtual_start = 0;
    b->virtual_end = length;
  }
}

// Chrome's `ClampGrainParameters`: the offset inside the buffer, and a read
// position that sits on a frame when nothing will interpolate it anyway.
static void clamp_grain(AudioNode *node, BufferSource *b) {
  AudioSchedule *s = &node->sched;
  const double duration = (double)b->data->length / (double)b->data->rate;
  if (s->offset < 0) s->offset = 0;
  if (s->offset > duration) s->offset = duration;
  if (!s->duration_given) s->duration = (double)INFINITY;
  else if (s->duration < 0) s->duration = 0;
  float rate = atomic_load_explicit(&node->params[0]->intrinsic, memory_order_relaxed);
  float detune = atomic_load_explicit(&node->params[1]->intrinsic, memory_order_relaxed);
  if (rate == 1.0f && detune == 0.0f)
    b->read_index = (double)tsi_audio_time_frame(s->offset, (double)b->data->rate, 0);
  else
    b->read_index = s->offset * (double)b->data->rate;
}

static double compute_rate(AudioNode *node, AudioEngine *e, BufferSource *b) {
  double factor = b->data ? (double)b->data->rate / (double)e->rate : 1.0;
  double rate = factor * (double)tsi_audio_param_final(node->params[0]);
  rate *= tsi_fdlibm_pow(2, (double)tsi_audio_param_final(node->params[1]) / 1200);
  if (rate < -kMaxRate) rate = -kMaxRate;
  if (rate > kMaxRate) rate = kMaxRate;
  if (rate < b->min_rate) b->min_rate = rate;
  return rate;
}

typedef struct {
  float *dest[AUDIO_MAX_CHANNELS];
  const float *src[AUDIO_MAX_CHANNELS];
  int32_t channels;
  uint32_t length;
} Frames;

static void silence_and_finish(AudioNode *node, AudioEngine *e, Frames *f, int32_t at, int32_t count) {
  for (int32_t c = 0; c < f->channels; c++)
    if (count > 0) memset(f->dest[c] + at, 0, (size_t)count * sizeof(float));
  tsi_audio_finish(node, e);
}

static int32_t fast_path(AudioNode *node, AudioEngine *e, BufferSource *b, Frames *f, double delta,
                         double end_frame_d, int32_t frames, int32_t write, double *read) {
  unsigned read_index = (unsigned)*read;
  const unsigned delta_frames = (unsigned)delta;
  const unsigned end_frame = (unsigned)end_frame_d;
  while (frames > 0) {
    int32_t to_end = (int32_t)end_frame - (int32_t)read_index;
    int32_t now = to_end < 0 ? 0 : to_end > frames ? frames : to_end;
    for (int32_t c = 0; c < f->channels; c++) {
      if (f->src[c]) memcpy(f->dest[c] + write, f->src[c] + read_index, (size_t)now * sizeof(float));
      else memset(f->dest[c] + write, 0, (size_t)now * sizeof(float));
    }
    write += now;
    read_index += (unsigned)now;
    frames -= now;
    double temp = read_index;
    if (delta_frames <= 0) {
      tsi_audio_finish(node, e);
      break;
    }
    if (temp >= end_frame) {
      if (!b->looping) {
        silence_and_finish(node, e, f, write, frames);
        read_index = read_index < f->length ? read_index : f->length;
        break;
      }
      const double overflow = temp - end_frame;
      temp = end_frame - delta_frames + fmod(overflow, delta_frames);
    }
    read_index = (unsigned)temp;
  }
  *read = read_index;
  return write;
}

static int32_t interpolated_path(AudioNode *node, AudioEngine *e, BufferSource *b, Frames *f,
                                 double start, double delta, double end, double rate,
                                 int32_t frames, int32_t write, double *read) {
  const unsigned max_index = f->length - 1;
  double v = *read;
  for (int32_t i = 0; i < frames; i++) {
    const int32_t remaining = frames - i - 1;
    unsigned read_index = (unsigned)v;
    const double factor = v - read_index;
    unsigned read_index2 = read_index + 1;
    if (b->looping && read_index < end && read_index2 >= end) {
      double wrapped;
      if (delta >= 1.0) wrapped = v + 1.0 - delta;
      else if (delta > 0) wrapped = start + fmod(v + 1.0 - start, delta);
      else wrapped = start;
      read_index2 = wrapped >= 0 ? (unsigned)wrapped : 0;
    } else if (read_index2 >= f->length) {
      read_index2 = read_index;
    }
    if (read_index > max_index) read_index = max_index;
    if (read_index2 > max_index) read_index2 = max_index;
    for (int32_t c = 0; c < f->channels; c++) {
      const float *src = f->src[c];
      if (!src) {
        f->dest[c][write] = 0;
        continue;
      }
      double sample;
      if (read_index == read_index2 && read_index >= 1) {
        const double s1 = (double)src[read_index - 1];
        const double s2 = (double)src[read_index];
        sample = s2 + (s2 - s1) * factor;
      } else {
        sample = (1.0 - factor) * (double)src[read_index] + factor * (double)src[read_index2];
      }
      f->dest[c][write] = sample > 3.40282347e38 ? 3.40282347e38f
                        : sample < -3.40282347e38 ? -3.40282347e38f
                                                   : (float)sample;
    }
    ++write;
    v += rate;
    if (delta <= 0) {
      tsi_audio_finish(node, e);
      break;
    }
    if (rate >= 0 && v >= end) {
      if (!b->looping) {
        silence_and_finish(node, e, f, write, remaining);
        v = v < (double)f->length ? v : (double)f->length;
        break;
      }
      const double overflow = v - end;
      v = end - delta + fmod(overflow, delta);
    } else if (rate < 0 && v < start) {
      if (!b->looping) {
        silence_and_finish(node, e, f, write, remaining);
        v = v > 0 ? v : 0;
        break;
      }
      const double overflow = start - v;
      v = start + delta - fmod(overflow, delta);
    }
  }
  *read = v;
  return write;
}

// Chrome's `RenderFromBuffer`.
static bool render_from_buffer(AudioNode *node, AudioEngine *e, BufferSource *b, AudioBus *bus,
                               int32_t offset, int32_t frames_wanted, double start_offset) {
  Frames f;
  f.channels = b->data->channels;
  f.length = (uint32_t)b->data->length;
  for (int32_t c = 0; c < f.channels; c++) {
    f.dest[c] = bus->ch[c];
    f.src[c] = b->data->ch[c];
  }
  if (offset)
    for (int32_t c = 0; c < f.channels; c++) memset(f.dest[c], 0, (size_t)offset * sizeof(float));
  int32_t write = offset;
  const double start = b->virtual_start;
  const double end = b->virtual_end;
  const double delta = end - start;
  const double rate = compute_rate(node, e, b);
  if (fabs(rate) > delta) return false;
  double read = b->read_index;
  int32_t frames = frames_wanted;
  if (rate >= 0) {
    if (b->looping && read >= end) {
      read = start;
      if (read > (double)(f.length - 1)) read = (double)(f.length - 1);
      b->read_index = read;
    }
    if (start_offset < 0 && rate != 0) {
      double skipped = fabs(start_offset * rate);
      read += skipped;
      b->played += skipped;
    }
  } else {
    if (b->looping && read < start) {
      read = start;
      b->read_index = read;
    }
    if (start_offset < 0) {
      double skipped = fabs(start_offset * rate);
      read -= skipped;
      b->played += skipped;
    }
    while (frames > 0 && read >= (double)f.length) {
      for (int32_t c = 0; c < f.channels; c++) f.dest[c][write] = 0;
      ++write;
      read += rate;
      frames--;
    }
  }
  bool stopping = false;
  if (node->sched.duration_given) {
    double max_frames = node->sched.duration * (double)b->data->rate;
    double left = max_frames - b->played;
    if (left <= 0.0) {
      frames = 0;
      stopping = true;
    } else if (rate != 0.0) {
      double until = ceil(left / fabs(rate));
      if (until < frames) {
        frames = (int32_t)until;
        stopping = true;
      }
    }
  }
  if (!b->looping && ((rate >= 0 && read >= (double)f.length) || (rate < 0 && read < 0))) {
    read = read < 0 ? 0 : read > (double)f.length ? (double)f.length : read;
    frames = 0;
    stopping = true;
  }
  if (rate == 1 && read == floor(read) && delta == floor(delta) && end == floor(end))
    write = fast_path(node, e, b, &f, delta, end, frames, write, &read);
  else
    write = interpolated_path(node, e, b, &f, start, delta, end, rate, frames, write, &read);
  if (rate != 0) b->played += (double)(write - offset) * fabs(rate);
  if (stopping) {
    int32_t stop_at = offset + frames_wanted;
    for (int32_t c = 0; c < f.channels; c++)
      if (stop_at > write) memset(f.dest[c] + write, 0, (size_t)(stop_at - write) * sizeof(float));
    tsi_audio_finish(node, e);
  }
  b->read_index = read;
  return true;
}

static void buffer_source_process(AudioNode *node, AudioEngine *e) {
  BufferSource *b = node->state;
  AudioBus *out = &node->out_bus[0];
  if (!b->data) {
    out->channels = 1;
    output_silence(e, out, 1);
    if (node->sched.state != SOURCE_UNSCHEDULED) {
      // A source with no buffer still keeps its schedule, so `ended` fires
      // when it should.
      tsi_audio_schedule(node, e);
      tsi_audio_finish(node, e);
    }
    return;
  }
  out->channels = b->data->channels;
  AudioSpan span = tsi_audio_schedule(node, e);
  if (!span.frames) {
    output_silence(e, out, out->channels);
    return;
  }
  if (!tsi_audio_bus_alloc(e, out, out->channels)) return;
  // Frames past the span are silence whatever happens inside it.
  tsi_audio_bus_zero_from(out, span.offset + span.frames, e->quantum - span.offset - span.frames);
  if (!render_from_buffer(node, e, b, out, span.offset, span.frames, span.start_offset)) {
    tsi_audio_bus_release(e, out);
    output_silence(e, out, b->data->channels);
  }
}

static void release_data(void *data) { tsi_audio_data_release(data); }

static void buffer_source_set(AudioNode *node, AudioEngine *e, AudioMsg *m) {
  BufferSource *b = node->state;
  if (m->op == MSG_START) {
    if (b->data) clamp_grain(node, b);
    return;
  }
  if (m->op != MSG_SET) return;
  switch (m->i0) {
    case SET_BUFFER: {
      AudioGarbage *old = m->p2;
      old->ptr = b->data;
      b->data = m->p1;
      tsi_audio_notice(e, &old->notice);
      if (b->data) {
        node->out_bus[0].channels = b->data->channels;
        if (node->sched.grain) clamp_grain(node, b);
      }
      update_loop_points(b);
      b->read_index = 0;
      b->played = 0;
      if (b->data && node->sched.grain) clamp_grain(node, b);
      break;
    }
    case SET_LOOP:
      b->looping = m->d0 != 0;
      if (b->looping) b->did_loop = true;
      update_loop_points(b);
      break;
    case SET_LOOP_START:
      b->loop_start = m->d0;
      update_loop_points(b);
      break;
    case SET_LOOP_END:
      b->loop_end = m->d0;
      update_loop_points(b);
      break;
    default: break;
  }
}

static void buffer_source_free(AudioNode *node) {
  BufferSource *b = node->state;
  if (!b) return;
  tsi_audio_data_release(b->data);
  free(b);
}

void tsi_audio_source_buffer(AudioNode *node, AudioData *data) {
  AudioEngine *e = node->engine;
  AudioGarbage *old = tsi_audio_garbage(release_data, NULL);
  AudioMsg *m = tsi_audio_msg(e, MSG_SET);
  m->p0 = node;
  m->i0 = SET_BUFFER;
  m->p1 = data;
  m->p2 = old;
  tsi_audio_send(e, m);
}

// ---- ChannelSplitterNode and ChannelMergerNode ---------------------------------------------------
//
// Neither copies a sample: a bus is counted per channel, so a splitter's
// outputs are its input's channels and a merger's output is its inputs'.

static void one_channel(AudioBus *out, const AudioBus *in, int32_t channel, AudioEngine *e) {
  out->channels = 1;
  if (in->silent || channel >= in->channels) {
    out->silent = true;
    out->ch[0] = e->zeros;
    return;
  }
  out->silent = false;
  out->ch[0] = in->ch[channel];
  tsi_audio_retain_buffer(out->ch[0]);
}

static void splitter_process(AudioNode *node, AudioEngine *e) {
  const AudioBus *in = &node->in_bus[0];
  for (int32_t o = 0; o < node->outputs; o++) one_channel(&node->out_bus[o], in, o, e);
}

static void merger_process(AudioNode *node, AudioEngine *e) {
  AudioBus *out = &node->out_bus[0];
  out->channels = node->inputs;
  out->silent = true;
  for (int32_t i = 0; i < node->inputs; i++) {
    const AudioBus *in = &node->in_bus[i];
    if (!node->in_heads[i] || in->silent) {
      out->ch[i] = e->zeros;
      continue;
    }
    out->ch[i] = in->ch[0];
    tsi_audio_retain_buffer(out->ch[i]);
    out->silent = false;
  }
  if (out->silent)
    for (int32_t i = 0; i < node->inputs; i++) out->ch[i] = e->zeros;
}

// ---- StereoPannerNode ----------------------------------------------------------------------------------
//
// Chrome's `StereoPanner`: equal-power, with fdlibm's sine and cosine, a
// mono input panned across both channels and a stereo one folded towards
// the side it is panned to.

static const double kPiOverTwoDouble = 1.57079632679489661923;

static void stereo_panner_process(AudioNode *node, AudioEngine *e) {
  const AudioBus *in = &node->in_bus[0];
  AudioBus *out = &node->out_bus[0];
  const int32_t n = e->quantum;
  if (!node->in_heads[0] || in->silent) {
    output_silence(e, out, 2);
    return;
  }
  if (!tsi_audio_bus_alloc(e, out, 2)) return;
  const AudioParam *pan = node->params[0];
  const float *sl = in->ch[0];
  const float *sr = in->channels > 1 ? in->ch[1] : in->ch[0];
  float *dl = out->ch[0];
  float *dr = out->ch[1];
  if (!pan->constant) {
    const float *values = pan->values;
    if (in->channels == 1) {
      for (int32_t i = 0; i < n; i++) {
        double p = values[i] < -1 ? -1 : values[i] > 1 ? 1 : (double)values[i];
        const double radian = (p * 0.5 + 0.5) * kPiOverTwoDouble;
        dl[i] = (float)((double)sl[i] * ts_math_cos(radian));
        dr[i] = (float)((double)sl[i] * ts_math_sin(radian));
      }
    } else {
      for (int32_t i = 0; i < n; i++) {
        double p = values[i] < -1 ? -1 : values[i] > 1 ? 1 : (double)values[i];
        const double radian = (p <= 0 ? p + 1 : p) * kPiOverTwoDouble;
        const double gl = ts_math_cos(radian);
        const double gr = ts_math_sin(radian);
        if (p <= 0) {
          dl[i] = (float)((double)sl[i] + (double)sr[i] * gl);
          dr[i] = (float)((double)sr[i] * gr);
        } else {
          dl[i] = (float)((double)sl[i] * gl);
          dr[i] = (float)((double)sr[i] + (double)sl[i] * gr);
        }
      }
    }
    return;
  }
  float target = pan->last < -1 ? -1 : pan->last > 1 ? 1 : pan->last;
  if (in->channels == 1) {
    const double radian = ((double)target * 0.5 + 0.5) * kPiOverTwoDouble;
    const float gl = (float)ts_math_cos(radian);
    const float gr = (float)ts_math_sin(radian);
    for (int32_t i = 0; i < n; i++) {
      dr[i] = sl[i] * gr;
      dl[i] = sl[i] * gl;
    }
    return;
  }
  const double radian = (double)(target <= 0 ? target + 1 : target) * kPiOverTwoDouble;
  const float gl = (float)ts_math_cos(radian);
  const float gr = (float)ts_math_sin(radian);
  if (target <= 0) {
    for (int32_t i = 0; i < n; i++) {
      dl[i] = sl[i] + sr[i] * gl;
      dr[i] = sr[i] * gr;
    }
  } else {
    for (int32_t i = 0; i < n; i++) {
      dr[i] = sr[i] + sl[i] * gr;
      dl[i] = sl[i] * gl;
    }
  }
}

// ---- DelayNode ---------------------------------------------------------------------------------------------
//
// Chrome's `Delay`: a circular line a quantum longer than the longest delay,
// written a quantum at a time and read with linear interpolation. An a-rate
// delay reads four frames at a time with the read position in float, which
// is Chrome's SSE kernel; a k-rate one reads in double.

typedef struct {
  double max_time;
  int32_t length;
  int32_t channels;
  float *lines[AUDIO_MAX_CHANNELS];
  int32_t write[AUDIO_MAX_CHANNELS];
  float *times;
  float *temp;
} Delay;

static void delay_reset(Delay *d, int32_t channels) {
  for (int32_t c = 0; c < d->channels; c++) {
    if (d->lines[c]) memset(d->lines[c], 0, (size_t)d->length * sizeof(float));
    d->write[c] = 0;
  }
  for (int32_t c = d->channels; c < channels; c++) {
    if (!d->lines[c]) d->lines[c] = calloc((size_t)d->length, sizeof(float));
    d->write[c] = 0;
  }
  d->channels = channels;
}

static void to_circular(float *line, int32_t length, int32_t at, const float *source, int32_t n) {
  const int32_t remainder = length - at;
  const int32_t first = n < remainder ? n : remainder;
  memcpy(line + at, source, (size_t)first * sizeof(float));
  if (n > remainder) memcpy(line, source + remainder, (size_t)(n - remainder) * sizeof(float));
}

static int32_t wrap_index(int32_t i, int32_t length) { return i >= length ? i - length : i; }

static void delay_a_rate(Delay *d, int32_t c, const float *source, float *dest, int32_t n, float rate) {
  float *line = d->lines[c];
  const int32_t length = d->length;
  to_circular(line, length, d->write[c], source, n);
  int32_t w = d->write[c];
  const float length_f = (float)length;
  int32_t k = 0;
  int32_t lane[4];
  for (int j = 0; j < 4; j++) lane[j] = wrap_index(w + j, length);
  for (int32_t loop = 0; loop < n / 4; loop++, k += 4) {
    for (int j = 0; j < 4; j++) {
      const float time = d->times[k + j] > 0 ? d->times[k + j] : 0;
      const float frames = time * rate;
      float position = (float)lane[j] + (length_f - frames);
      if (position >= length_f) position -= length_f;
      const int32_t r1 = wrap_index((int32_t)position, length);
      const int32_t r2 = wrap_index(r1 + 1, length);
      const float f = position - (float)r1;
      const float s1 = line[r1];
      const float s2 = line[r2];
      dest[k + j] = s1 + f * (s2 - s1);
      lane[j] = wrap_index(lane[j] + 4, length);
    }
  }
  w = wrap_index(d->write[c] + k, length);
  for (; k < n; k++) {
    const double time = fmax((double)d->times[k], 0);
    double position = (double)w + (double)length - time * (double)rate;
    if (position >= length) position -= length;
    const int32_t r1 = (int32_t)position;
    const int32_t r2 = wrap_index(r1 + 1, length);
    const float f = (float)(position - r1);
    const float s1 = line[r1];
    const float s2 = line[r2];
    w = wrap_index(w + 1, length);
    dest[k] = s1 + f * (s2 - s1);
  }
  d->write[c] = w;
}

static void delay_k_rate(Delay *d, int32_t c, const float *source, float *dest, int32_t n, double time,
                         float rate) {
  float *line = d->lines[c];
  const int32_t length = d->length;
  time = time < 0 ? 0 : time > d->max_time ? d->max_time : time;
  const double frames = time * (double)rate;
  int32_t w = d->write[c];
  double position = (double)w + (double)length - frames;
  if (position >= length) position -= length;
  const int32_t r1 = (int32_t)position;
  const float f = (float)(position - r1);
  to_circular(line, length, w, source, n);
  w += n;
  if (w >= length) w -= length;
  d->write[c] = w;
  int32_t remainder = length - r1;
  int32_t first = n < remainder ? n : remainder;
  memcpy(dest, line + r1, (size_t)first * sizeof(float));
  if (n > remainder) memcpy(dest + remainder, line, (size_t)(n - remainder) * sizeof(float));
  if (f != 0) {
    const int32_t r2 = (r1 + 1) % length;
    remainder = length - r2;
    first = n < remainder ? n : remainder;
    memcpy(d->temp, line + r2, (size_t)first * sizeof(float));
    if (n > remainder) memcpy(d->temp + remainder, line, (size_t)(n - remainder) * sizeof(float));
    for (int32_t i = 0; i < n; i++) d->temp[i] -= dest[i];
    for (int32_t i = 0; i < n; i++) dest[i] += d->temp[i] * f;
  }
}

static void delay_process(AudioNode *node, AudioEngine *e) {
  Delay *d = node->state;
  const AudioBus *in = &node->in_bus[0];
  AudioBus *out = &node->out_bus[0];
  const int32_t channels = in->channels;
  const int32_t n = e->quantum;
  // A change in the input's channel count starts the lines again, as
  // Chrome's kernels are made again.
  if (channels != d->channels) delay_reset(d, channels);
  if (!tsi_audio_bus_alloc(e, out, channels)) return;
  const AudioParam *time = node->params[0];
  for (int32_t c = 0; c < channels; c++) {
    if (!d->lines[c]) {
      memset(out->ch[c], 0, (size_t)n * sizeof(float));
      continue;
    }
    if (time->a_rate) {
      if (time->constant) for (int32_t i = 0; i < n; i++) d->times[i] = time->last;
      else memcpy(d->times, time->values, (size_t)n * sizeof(float));
      delay_a_rate(d, c, in->ch[c], out->ch[c], n, e->rate);
    } else {
      delay_k_rate(d, c, in->ch[c], out->ch[c], n, (double)time->last, e->rate);
    }
  }
}

static double delay_tail(AudioNode *node, AudioEngine *e) {
  (void)e;
  const Delay *d = node->state;
  return d->max_time;
}

static void delay_free(AudioNode *node) {
  Delay *d = node->state;
  if (!d) return;
  for (int32_t c = 0; c < AUDIO_MAX_CHANNELS; c++) free(d->lines[c]);
  free(d->times);
  free(d->temp);
  free(d);
}

// ---- BiquadFilterNode ------------------------------------------------------------------------------------
//
// Chrome's `Biquad` and `BiquadFilterHandler`: the Audio EQ Cookbook's
// coefficients with Chrome's own limits at a cutoff of 0 and 1 and a Q of 0,
// a coefficient set per frame when any parameter is automated at a-rate and
// one per quantum otherwise, and the tail time found from the poles.

enum {
  BIQUAD_LOWPASS = 0,
  BIQUAD_HIGHPASS,
  BIQUAD_BANDPASS,
  BIQUAD_LOWSHELF,
  BIQUAD_HIGHSHELF,
  BIQUAD_PEAKING,
  BIQUAD_NOTCH,
  BIQUAD_ALLPASS,
};

enum { SET_BIQUAD_TYPE = 20 };

static const double kPi = 3.14159265358979323846;
static const double kMaxTailTime = 30.0;

typedef struct {
  double *b0, *b1, *b2, *a1, *a2;
} Coefficients;

typedef struct {
  double x1, x2, y1, y2;
} BiquadState;

typedef struct {
  int32_t type;
  int32_t channels;
  bool sample_accurate;
  bool just_reset;
  float previous[4];
  Coefficients c;
  BiquadState state[AUDIO_MAX_CHANNELS];
  float *values[4];
  double tail_time;
} Biquad;

// Chrome's `pow10`, which goes through fdlibm's `expf`: the argument is
// narrowed to float before the double exponential, and so is the answer.
static double pow10_float(double x) {
  return (double)(float)ts_math_exp((double)(float)(x * 2.30258509299404568402));
}

static double clamp01(double x) { return x < 0 ? 0 : x > 1 ? 1 : x; }

static void set_normalized(Coefficients *c, int32_t i, double b0, double b1, double b2, double a0,
                           double a1, double a2) {
  const double inverse = 1 / a0;
  c->b0[i] = b0 * inverse;
  c->b1[i] = b1 * inverse;
  c->b2[i] = b2 * inverse;
  c->a1[i] = a1 * inverse;
  c->a2[i] = a2 * inverse;
}

static void biquad_params(Coefficients *c, int32_t type, int32_t i, double frequency, double q,
                          double gain) {
  switch (type) {
    case BIQUAD_LOWPASS: {
      const double cutoff = clamp01(frequency);
      if (cutoff == 1) {
        set_normalized(c, i, 1, 0, 0, 1, 0, 0);
      } else if (cutoff > 0) {
        const double resonance = pow10_float(q / 20);
        const double theta = kPi * cutoff;
        const double alpha = ts_math_sin(theta) / (2 * resonance);
        const double cosw = ts_math_cos(theta);
        const double beta = (1 - cosw) / 2;
        set_normalized(c, i, beta, 2 * beta, beta, 1 + alpha, -2 * cosw, 1 - alpha);
      } else {
        set_normalized(c, i, 0, 0, 0, 1, 0, 0);
      }
      return;
    }
    case BIQUAD_HIGHPASS: {
      const double cutoff = clamp01(frequency);
      if (cutoff == 1) {
        set_normalized(c, i, 0, 0, 0, 1, 0, 0);
      } else if (cutoff > 0) {
        const double resonance = pow10_float(q / 20);
        const double theta = kPi * cutoff;
        const double alpha = ts_math_sin(theta) / (2 * resonance);
        const double cosw = ts_math_cos(theta);
        const double beta = (1 + cosw) / 2;
        set_normalized(c, i, beta, -2 * beta, beta, 1 + alpha, -2 * cosw, 1 - alpha);
      } else {
        set_normalized(c, i, 1, 0, 0, 1, 0, 0);
      }
      return;
    }
    case BIQUAD_LOWSHELF: {
      const double f = clamp01(frequency);
      const double a = pow10_float(gain / 40);
      if (f == 1) {
        set_normalized(c, i, a * a, 0, 0, 1, 0, 0);
      } else if (f > 0) {
        const double w0 = kPi * f;
        const double s = 1;
        const double alpha = 0.5 * ts_math_sin(w0) * sqrt((a + 1 / a) * (1 / s - 1) + 2);
        const double k = ts_math_cos(w0);
        const double k2 = 2 * sqrt(a) * alpha;
        const double ap = a + 1;
        const double am = a - 1;
        set_normalized(c, i, a * (ap - am * k + k2), 2 * a * (am - ap * k), a * (ap - am * k - k2),
                       ap + am * k + k2, -2 * (am + ap * k), ap + am * k - k2);
      } else {
        set_normalized(c, i, 1, 0, 0, 1, 0, 0);
      }
      return;
    }
    case BIQUAD_HIGHSHELF: {
      const double f = clamp01(frequency);
      const double a = pow10_float(gain / 40);
      if (f == 1) {
        set_normalized(c, i, 1, 0, 0, 1, 0, 0);
      } else if (f > 0) {
        const double w0 = kPi * f;
        const double s = 1;
        const double alpha = 0.5 * ts_math_sin(w0) * sqrt((a + 1 / a) * (1 / s - 1) + 2);
        const double k = ts_math_cos(w0);
        const double k2 = 2 * sqrt(a) * alpha;
        const double ap = a + 1;
        const double am = a - 1;
        set_normalized(c, i, a * (ap + am * k + k2), -2 * a * (am + ap * k), a * (ap + am * k - k2),
                       ap - am * k + k2, 2 * (am - ap * k), ap - am * k - k2);
      } else {
        set_normalized(c, i, a * a, 0, 0, 1, 0, 0);
      }
      return;
    }
    case BIQUAD_PEAKING: {
      const double f = clamp01(frequency);
      const double qq = q > 0 ? q : 0;
      const double a = pow10_float(gain / 40);
      if (f > 0 && f < 1) {
        if (qq > 0) {
          const double w0 = kPi * f;
          const double alpha = ts_math_sin(w0) / (2 * qq);
          const double k = ts_math_cos(w0);
          set_normalized(c, i, 1 + alpha * a, -2 * k, 1 - alpha * a, 1 + alpha / a, -2 * k, 1 - alpha / a);
        } else {
          set_normalized(c, i, a * a, 0, 0, 1, 0, 0);
        }
      } else {
        set_normalized(c, i, 1, 0, 0, 1, 0, 0);
      }
      return;
    }
    case BIQUAD_ALLPASS: {
      const double f = clamp01(frequency);
      const double qq = q > 0 ? q : 0;
      if (f > 0 && f < 1) {
        if (qq > 0) {
          const double w0 = kPi * f;
          const double alpha = ts_math_sin(w0) / (2 * qq);
          const double k = ts_math_cos(w0);
          set_normalized(c, i, 1 - alpha, -2 * k, 1 + alpha, 1 + alpha, -2 * k, 1 - alpha);
        } else {
          set_normalized(c, i, -1, 0, 0, 1, 0, 0);
        }
      } else {
        set_normalized(c, i, 1, 0, 0, 1, 0, 0);
      }
      return;
    }
    case BIQUAD_NOTCH: {
      const double f = clamp01(frequency);
      const double qq = q > 0 ? q : 0;
      if (f > 0 && f < 1) {
        if (qq > 0) {
          const double w0 = kPi * f;
          const double alpha = ts_math_sin(w0) / (2 * qq);
          const double k = ts_math_cos(w0);
          set_normalized(c, i, 1, -2 * k, 1, 1 + alpha, -2 * k, 1 - alpha);
        } else {
          set_normalized(c, i, 0, 0, 0, 1, 0, 0);
        }
      } else {
        set_normalized(c, i, 1, 0, 0, 1, 0, 0);
      }
      return;
    }
    case BIQUAD_BANDPASS: {
      const double f = frequency > 0 ? frequency : 0;
      const double qq = q > 0 ? q : 0;
      if (f > 0 && f < 1) {
        const double w0 = kPi * f;
        if (qq > 0) {
          const double alpha = ts_math_sin(w0) / (2 * qq);
          const double k = ts_math_cos(w0);
          set_normalized(c, i, alpha, 0, -alpha, 1 + alpha, -2 * k, 1 - alpha);
        } else {
          set_normalized(c, i, 1, 0, 0, 1, 0, 0);
        }
      } else {
        set_normalized(c, i, 0, 0, 0, 1, 0, 0);
      }
      return;
    }
    default: return;
  }
}

// Hertz to the fraction of Nyquist, with the detune in cents; `exp2` of a
// float is the float `exp2f`, as it is in Chrome's C++.
static double normalize_frequency(float frequency, double nyquist, float detune) {
  const double normalized = (double)frequency / nyquist;
  return detune != 0 ? normalized * (double)exp2f(detune / 1200) : normalized;
}

static double repeated_root_response(double n, double c1, double c2, double r, double log_eps) {
  return (n - 2) * ts_math_log(fabs(r)) + ts_math_log(fabs(c1 * (n + 1) * r * r + c2)) - log_eps;
}

static double root_finder(double low, double high, double f_low, double f_high, double log_eps,
                          double c1, double c2, double r) {
  int side = 0;
  double root = 0;
  for (int iteration = 0; iteration < 10; ++iteration) {
    root = (f_low * high - f_high * low) / (f_low - f_high);
    if (fabs(high - low) < 0.5 * fabs(high + low)) break;
    double fr = repeated_root_response(root, c1, c2, r, log_eps);
    if (fr * f_high > 0) {
      high = root;
      f_high = fr;
      side = -1;
    } else if (f_low * fr > 0) {
      low = root;
      f_low = fr;
      if (side == 1) f_high /= 2;
      side = 1;
    } else {
      break;
    }
  }
  return root;
}

// Chrome's `Biquad::TailFrame`: how long the impulse response takes to fall
// below one bit of 16-bit PCM, from the partial fractions of H(z).
static double tail_frame(const Coefficients *c, int32_t i, double max_frame) {
  const double max_amplitude = 1 / 32768.0;
  const double a1 = c->a1[i], a2 = c->a2[i], b0 = c->b0[i], b1 = c->b1[i], b2 = c->b2[i];
  if (!isfinite(a1) || !isfinite(a2) || !isfinite(b0) || !isfinite(b1) || !isfinite(b2)) return 0;
  double tail = 0;
  const double discrim = a1 * a1 - 4 * a2;
  if (discrim > 0) {
    const double rplus = (-a1 + sqrt(discrim)) / 2;
    const double rminus = (-a1 - sqrt(discrim)) / 2;
    const double r1 = fabs(rplus) >= fabs(rminus) ? rplus : rminus;
    const double r2 = a2 / r1;
    const double c1 = (b0 * r1 * r1 + b1 * r1 + b2) / (r2 - r1);
    const double c2 = (b0 * r2 * r2 + b1 * r2 + b2) / (r2 - r1);
    tail = 1 + ts_math_log(max_amplitude / (fabs(c1) + fabs(c2))) / ts_math_log(fabs(r1));
    if (tail < 0) tail = 0;
  } else if (discrim < 0) {
    const double x = -a1 / 2;
    const double y = sqrt(-discrim) / 2;
    const double r = hypot(x, y);
    if (r == 1) {
      tail = max_frame;
    } else {
      // |(b0 r^2 + b1 r + b2) / (r2 - r1)| for r1 = x + iy, r2 = x - iy,
      // whose difference is -2iy.
      const double re1 = b0 * (x * x - y * y) + b1 * x + b2, im1 = b0 * 2 * x * y + b1 * y;
      const double re2 = b0 * (x * x - y * y) + b1 * x + b2, im2 = -(b0 * 2 * x * y + b1 * y);
      const double c1 = hypot(re1, im1) / (2 * y);
      const double c2 = hypot(re2, im2) / (2 * y);
      tail = 1 + ts_math_log(max_amplitude / (c1 + c2)) / ts_math_log(r);
      if (c1 == 0 && c2 == 0) tail = 0;
    }
  } else {
    const double r = -a1 / 2;
    if (r == 0) {
      tail = 2;
    } else if (fabs(r) >= 1) {
      tail = (double)INFINITY;
    } else {
      const double c1 = (b0 * r * r + b1 * r + b2) / (r * r);
      const double c2 = b1 * r + 2 * b2;
      if (c1 == 0 && c2 == 0) {
        tail = 0;
      } else {
        const double log_r = ts_math_log(fabs(r));
        double low = -(1 + log_r) / log_r;
        low = low < 1 ? 1 : low > max_frame - 1 ? max_frame - 1 : low;
        const double high = max_frame;
        const double log_eps = ts_math_log(max_amplitude);
        const double f_low = repeated_root_response(low, c1, c2, r, log_eps);
        const double f_high = repeated_root_response(high, c1, c2, r, log_eps);
        if (f_low <= 0) tail = 0;
        else if (f_high >= 0) tail = high;
        else tail = root_finder(low, high, f_low, f_high, log_eps, c1, c2, r);
      }
    }
  }
  return tail;
}

static float flush_denormal(double x) {
  const float f = (float)x;
  return fabsf(f) < 1.17549435e-38f ? 0.0f : f;
}

static void biquad_run(const Coefficients *c, BiquadState *st, bool accurate, const float *src,
                       float *dst, int32_t n) {
  double x1 = st->x1, x2 = st->x2, y1 = st->y1, y2 = st->y2;
  if (accurate) {
    for (int32_t k = 0; k < n; k++) {
      const float x = src[k];
      const float y = (float)(c->b0[k] * (double)x + c->b1[k] * x1 + c->b2[k] * x2 - c->a1[k] * y1 - c->a2[k] * y2);
      dst[k] = y;
      x2 = x1;
      x1 = (double)x;
      y2 = y1;
      y1 = (double)y;
    }
  } else {
    const double b0 = c->b0[0], b1 = c->b1[0], b2 = c->b2[0], a1 = c->a1[0], a2 = c->a2[0];
    for (int32_t k = 0; k < n; k++) {
      const float x = src[k];
      const float y = (float)(b0 * (double)x + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2);
      dst[k] = y;
      x2 = x1;
      x1 = (double)x;
      y2 = y1;
      y1 = (double)y;
    }
  }
  st->x1 = (double)flush_denormal(x1);
  st->x2 = (double)flush_denormal(x2);
  st->y1 = (double)flush_denormal(y1);
  st->y2 = (double)flush_denormal(y2);
}

static void param_array(const AudioParam *p, float *out, int32_t n) {
  if (p->constant) for (int32_t i = 0; i < n; i++) out[i] = p->last;
  else memcpy(out, p->values, (size_t)n * sizeof(float));
}

static bool all_same(const float *v, int32_t n) {
  for (int32_t i = 1; i < n; i++)
    if (v[i] != v[0]) return false;
  return true;
}

static void biquad_process(AudioNode *node, AudioEngine *e) {
  Biquad *b = node->state;
  const AudioBus *in = &node->in_bus[0];
  AudioBus *out = &node->out_bus[0];
  const int32_t channels = in->channels;
  const int32_t n = e->quantum;
  const double nyquist = 0.5 * (double)e->rate;
  if (channels != b->channels) {
    memset(b->state, 0, sizeof b->state);
    b->channels = channels;
    b->just_reset = true;
  }
  AudioParam *const *p = node->params;  // frequency, detune, Q, gain
  bool dirty = false;
  const bool accurate = !p[0]->constant || !p[1]->constant || !p[2]->constant || !p[3]->constant;
  bool a_rate = false;
  if (accurate) {
    dirty = true;
    a_rate = p[0]->a_rate || p[1]->a_rate || p[2]->a_rate || p[3]->a_rate;
  } else if (b->just_reset) {
    dirty = true;
    b->just_reset = false;
    for (int j = 0; j < 4; j++) b->previous[j] = NAN;
  } else {
    const float now[4] = {p[0]->last, p[2]->last, p[3]->last, p[1]->last};
    for (int j = 0; j < 4; j++)
      if (b->previous[j] != now[j]) dirty = true;
    if (dirty)
      for (int j = 0; j < 4; j++) b->previous[j] = now[j];
  }
  if (dirty) {
    if (accurate && a_rate) {
      param_array(p[0], b->values[0], n);
      param_array(p[2], b->values[1], n);
      param_array(p[3], b->values[2], n);
      param_array(p[1], b->values[3], n);
      const bool constant = all_same(b->values[0], n) && all_same(b->values[1], n) &&
                            all_same(b->values[2], n) && all_same(b->values[3], n);
      const int32_t needed = constant ? 1 : n;
      b->sample_accurate = needed > 1;
      for (int32_t k = 0; k < needed; k++)
        biquad_params(&b->c, b->type, k, normalize_frequency(b->values[0][k], nyquist, b->values[3][k]),
                      (double)b->values[1][k], (double)b->values[2][k]);
      const double tail = tail_frame(&b->c, needed - 1, kMaxTailTime * (double)e->rate) / (double)e->rate;
      b->tail_time = tail < 0 ? 0 : tail > kMaxTailTime ? kMaxTailTime : tail;
    } else {
      b->sample_accurate = false;
      biquad_params(&b->c, b->type, 0, normalize_frequency(p[0]->last, nyquist, p[1]->last),
                    (double)p[2]->last, (double)p[3]->last);
      const double tail = tail_frame(&b->c, 0, kMaxTailTime * (double)e->rate) / (double)e->rate;
      b->tail_time = tail < 0 ? 0 : tail > kMaxTailTime ? kMaxTailTime : tail;
    }
  }
  if (!tsi_audio_bus_alloc(e, out, channels)) return;
  for (int32_t c = 0; c < channels; c++)
    biquad_run(&b->c, &b->state[c], b->sample_accurate, in->ch[c], out->ch[c], n);
}

static double biquad_tail(AudioNode *node, AudioEngine *e) {
  (void)e;
  const Biquad *b = node->state;
  return b->tail_time;
}

static void biquad_set(AudioNode *node, AudioEngine *e, AudioMsg *m) {
  (void)e;
  Biquad *b = node->state;
  if (m->op != MSG_SET || m->i0 != SET_BIQUAD_TYPE) return;
  if (b->type == (int32_t)m->d0) return;
  b->type = (int32_t)m->d0;
  memset(b->state, 0, sizeof b->state);
  b->just_reset = true;
}

static void coefficients_free(Coefficients *c) {
  free(c->b0);
  free(c->b1);
  free(c->b2);
  free(c->a1);
  free(c->a2);
}

static void coefficients_alloc(Coefficients *c, int32_t n) {
  c->b0 = zalloc((size_t)n * sizeof(double));
  c->b1 = zalloc((size_t)n * sizeof(double));
  c->b2 = zalloc((size_t)n * sizeof(double));
  c->a1 = zalloc((size_t)n * sizeof(double));
  c->a2 = zalloc((size_t)n * sizeof(double));
  set_normalized(c, 0, 1, 0, 0, 1, 0, 0);
}

static void biquad_free(AudioNode *node) {
  Biquad *b = node->state;
  if (!b) return;
  coefficients_free(&b->c);
  for (int j = 0; j < 4; j++) free(b->values[j]);
  free(b);
}

void ts_audio_biquad_type(TsAudioValue *value, double type) {
  AudioNode *node = tsi_audio_node_of(value);
  AudioMsg *m = tsi_audio_msg(node->engine, MSG_SET);
  m->p0 = node;
  m->i0 = SET_BIQUAD_TYPE;
  m->d0 = type;
  tsi_audio_send(node->engine, m);
  node->control_type = (int32_t)type;
}

static void frequency_response(const Coefficients *c, const float *hz, float *mag, float *phase,
                               int64_t n, double nyquist) {
  const double b0 = c->b0[0], b1 = c->b1[0], b2 = c->b2[0], a1 = c->a1[0], a2 = c->a2[0];
  for (int64_t k = 0; k < n; k++) {
    const float f = (float)((double)hz[k] / nyquist);
    if (f < 0 || f > 1) {
      mag[k] = NAN;
      phase[k] = NAN;
      continue;
    }
    const double omega = -kPi * (double)f;
    const double zr = ts_math_cos(omega), zi = ts_math_sin(omega);
    // numerator = b0 + (b1 + b2 z) z, denominator = 1 + (a1 + a2 z) z
    const double t1r = b1 + b2 * zr, t1i = b2 * zi;
    const double nr = b0 + (t1r * zr - t1i * zi), ni = t1r * zi + t1i * zr;
    const double t2r = a1 + a2 * zr, t2i = a2 * zi;
    const double dr = 1 + (t2r * zr - t2i * zi), di = t2r * zi + t2i * zr;
    const double den = dr * dr + di * di;
    const double rr = (nr * dr + ni * di) / den, ri = (ni * dr - nr * di) / den;
    mag[k] = (float)hypot(rr, ri);
    phase[k] = (float)ts_math_atan2(ri, rr);
  }
}

// `getFrequencyResponse`, on the control thread from the parameters' current
// values, through the same coefficients the render thread uses.
void ts_audio_biquad_response(TsAudioValue *value, TsArray *hz, TsArray *mag, TsArray *phase) {
  AudioNode *node = tsi_audio_node_of(value);
  tsi_view_validate(hz);
  tsi_view_validate(mag);
  tsi_view_validate(phase);
  AudioEngine *e = node->engine;
  const double nyquist = 0.5 * (double)e->rate;
  double b0, b1, b2, a1, a2;
  Coefficients c = {&b0, &b1, &b2, &a1, &a2};
  const float frequency = atomic_load_explicit(&node->params[0]->intrinsic, memory_order_relaxed);
  const float detune = atomic_load_explicit(&node->params[1]->intrinsic, memory_order_relaxed);
  const float q = atomic_load_explicit(&node->params[2]->intrinsic, memory_order_relaxed);
  const float gain = atomic_load_explicit(&node->params[3]->intrinsic, memory_order_relaxed);
  biquad_params(&c, node->control_type, 0, normalize_frequency(frequency, nyquist, detune), (double)q,
                (double)gain);
  int64_t n = hz->len;
  if (mag->len < n) n = mag->len;
  if (phase->len < n) n = phase->len;
  frequency_response(&c, (const float *)(const void *)hz->data, (float *)(void *)mag->data,
                     (float *)(void *)phase->data, n, nyquist);
}

// ---- IIRFilterNode ------------------------------------------------------------------------------------------
//
// Chrome's `IIRFilter`: direct form I in double, the feedback scaled so its
// first coefficient is one, and a tail time found by filtering an impulse
// for up to ten seconds, which Chrome also does when the node is made.

enum { IIR_BUFFER = 32, IIR_MAX_ORDER = 19 };

typedef struct {
  int32_t nff;
  int32_t nfb;
  double ff[IIR_MAX_ORDER + 1];
  double fb[IIR_MAX_ORDER + 1];
  double tail_time;
  int32_t channels;
  struct {
    double x[IIR_BUFFER];
    double y[IIR_BUFFER];
    int32_t index;
  } kernel[AUDIO_MAX_CHANNELS];
} Iir;

static void iir_run(const Iir *f, int32_t c, Iir *state, const float *src, float *dst, int32_t n) {
  double *x = state->kernel[c].x;
  double *y = state->kernel[c].y;
  int32_t index = state->kernel[c].index;
  const int32_t min = f->nfb < f->nff ? f->nfb : f->nff;
  for (int32_t i = 0; i < n; i++) {
    double yn = f->ff[0] * (double)src[i];
    for (int32_t k = 1; k < min; k++) {
      const int32_t m = (index - k) & (IIR_BUFFER - 1);
      yn += f->ff[k] * x[m];
      yn -= f->fb[k] * y[m];
    }
    for (int32_t k = min; k < f->nff; k++) yn += f->ff[k] * x[(index - k) & (IIR_BUFFER - 1)];
    for (int32_t k = min; k < f->nfb; k++) yn -= f->fb[k] * y[(index - k) & (IIR_BUFFER - 1)];
    x[index] = (double)src[i];
    y[index] = yn;
    index = (index + 1) & (IIR_BUFFER - 1);
    dst[i] = (float)yn;
  }
  state->kernel[c].index = index;
}

static bool iir_stable(const double *feedback, int32_t n) {
  double coef[IIR_MAX_ORDER + 1];
  double work[IIR_MAX_ORDER + 1];
  const int32_t order = n - 1;
  for (int32_t m = 0; m < n; m++) coef[m] = feedback[m];
  if (coef[0] != 1) {
    for (int32_t m = 1; m <= order; m++) coef[m] /= coef[0];
    coef[0] = 1;
  }
  for (int32_t k = order; k >= 1; k--) {
    const double r = coef[k];
    if (fabs(r) >= 1) return false;
    const double factor = 1 - r * r;
    for (int32_t m = 0; m <= k; m++) work[m] = (coef[m] - r * coef[k - m]) / factor;
    for (int32_t m = 0; m <= k; m++) coef[m] = work[m];
  }
  return true;
}

static double iir_tail(Iir *f, double rate, int32_t quantum, bool stable) {
  const double max_tail = 10;
  const float max_amplitude = 1 / 32768.0f;
  if (!stable) return max_tail;
  const int32_t blocks = (int32_t)ceil(rate * max_tail / quantum);
  float *input = calloc((size_t)quantum, sizeof(float));
  float *output = calloc((size_t)quantum, sizeof(float));
  float *peaks = calloc((size_t)blocks, sizeof(float));
  if (!input || !output || !peaks) {
    free(input);
    free(output);
    free(peaks);
    return max_tail;
  }
  input[0] = 1;
  for (int32_t k = 0; k < blocks; k++) {
    iir_run(f, 0, f, input, output, quantum);
    input[0] = 0;
    float peak = 0;
    for (int32_t i = 0; i < quantum; i++) peak = fmaxf(peak, fabsf(output[i]));
    peaks[k] = peak;
  }
  memset(&f->kernel[0], 0, sizeof f->kernel[0]);
  int32_t index = blocks - 1;
  for (int32_t k = index; k >= 0; k--) {
    if (peaks[k] > max_amplitude) {
      index = k;
      break;
    }
  }
  free(input);
  free(output);
  free(peaks);
  return (double)(index + 1) * quantum / rate;
}

// The state an IIR node is made with, from coefficients TypeScript checked.
void *tsi_audio_iir_state(const double *ff, int32_t nff, const double *fb, int32_t nfb, float rate,
                          int32_t quantum) {
  Iir *f = zalloc(sizeof *f);
  f->nff = nff;
  f->nfb = nfb;
  for (int32_t k = 0; k < nff; k++) f->ff[k] = ff[k];
  for (int32_t k = 0; k < nfb; k++) f->fb[k] = fb[k];
  if (fb[0] != 1) {
    const double scale = fb[0];
    for (int32_t k = 1; k < nfb; k++) f->fb[k] /= scale;
    for (int32_t k = 0; k < nff; k++) f->ff[k] /= scale;
    f->fb[0] = 1;
  }
  f->tail_time = iir_tail(f, (double)rate, quantum, iir_stable(fb, nfb));
  f->channels = 1;
  return f;
}

static void iir_process(AudioNode *node, AudioEngine *e) {
  Iir *f = node->state;
  const AudioBus *in = &node->in_bus[0];
  AudioBus *out = &node->out_bus[0];
  const int32_t channels = in->channels;
  if (channels != f->channels) {
    memset(f->kernel, 0, sizeof f->kernel);
    f->channels = channels;
  }
  if (!tsi_audio_bus_alloc(e, out, channels)) return;
  for (int32_t c = 0; c < channels; c++) iir_run(f, c, f, in->ch[c], out->ch[c], e->quantum);
}

static double iir_tail_time(AudioNode *node, AudioEngine *e) {
  (void)e;
  const Iir *f = node->state;
  return f->tail_time;
}

static void iir_free(AudioNode *node) { free(node->state); }

// `getFrequencyResponse`: the coefficients never change once made, so the
// control thread reads them where the render thread does.
void ts_audio_iir_response(TsAudioValue *value, TsArray *hz, TsArray *mag, TsArray *phase) {
  AudioNode *node = tsi_audio_node_of(value);
  const Iir *f = node->state;
  tsi_view_validate(hz);
  tsi_view_validate(mag);
  tsi_view_validate(phase);
  const double nyquist = 0.5 * (double)node->engine->rate;
  int64_t n = hz->len;
  if (mag->len < n) n = mag->len;
  if (phase->len < n) n = phase->len;
  const float *freq = (const float *)(const void *)hz->data;
  float *m = (float *)(void *)mag->data;
  float *p = (float *)(void *)phase->data;
  for (int64_t k = 0; k < n; k++) {
    const float fr = (float)((double)freq[k] / nyquist);
    if (fr < 0 || fr > 1) {
      m[k] = NAN;
      p[k] = NAN;
      continue;
    }
    const double omega = -kPi * (double)fr;
    const double zr = ts_math_cos(omega), zi = ts_math_sin(omega);
    double nr = 0, ni = 0, dr = 0, di = 0;
    for (int32_t j = f->nff - 1; j >= 0; j--) {
      const double tr = nr * zr - ni * zi + f->ff[j];
      ni = nr * zi + ni * zr;
      nr = tr;
    }
    for (int32_t j = f->nfb - 1; j >= 0; j--) {
      const double tr = dr * zr - di * zi + f->fb[j];
      di = dr * zi + di * zr;
      dr = tr;
    }
    const double den = dr * dr + di * di;
    const double rr = (nr * dr + ni * di) / den, ri = (ni * dr - nr * di) / den;
    m[k] = (float)hypot(rr, ri);
    p[k] = (float)ts_math_atan2(ri, rr);
  }
}

// ---- WaveShaperNode ---------------------------------------------------------------------------------------
//
// Chrome's `WaveShaperHandler`: the curve read at `(x + 1) / 2 * (length - 1)`
// and interpolated in float, operation by operation as its SSE loop does, and
// the 2x and 4x oversampling of its `UpSampler` and `DownSampler`. Up keeps
// the input, delayed half a kernel, as the even frames and makes the odd ones
// with a 128-tap windowed sinc; down is a 256-tap half-band filter whose even
// taps are zero bar the centre, run as its 128 odd taps plus half the centre.
// Chrome convolves its larger blocks through an FFT. Every block here is
// direct, the same convolution without the transform's rounding, each output
// summed tap by tap in the order Chrome's direct path sums it.

enum { SET_CURVE = 30, SET_OVERSAMPLE = 31 };
enum { OVERSAMPLE_NONE = 0, OVERSAMPLE_2X, OVERSAMPLE_4X };
enum { SINC_TAPS = 128, HALF_BAND = 256, HALF_BAND_TAPS = HALF_BAND / 2 };

static float sinc_kernel[SINC_TAPS];
static float half_band_kernel[HALF_BAND_TAPS];
static pthread_once_t kernels_once = PTHREAD_ONCE_INIT;

static double blackman(double x) {
  const double alpha = 0.16;
  const double a0 = 0.5 * (1.0 - alpha);
  const double a1 = 0.5;
  const double a2 = 0.5 * alpha;
  return a0 - a1 * ts_math_cos(2 * kPi * x) + a2 * ts_math_cos(2 * kPi * 2.0 * x);
}

static void make_kernels(void) {
  for (int32_t i = 0; i < SINC_TAPS; i++) {
    const double s = kPi * ((double)(i - SINC_TAPS / 2) - -0.5);
    const double sinc = s == 0 ? 1.0 : ts_math_sin(s) / s;
    sinc_kernel[i] = (float)(sinc * blackman(((double)i - -0.5) / SINC_TAPS));
  }
  for (int32_t i = 1; i < HALF_BAND; i += 2) {
    const double s = 0.5 * kPi * (double)(i - HALF_BAND / 2);
    double sinc = s == 0 ? 1.0 : ts_math_sin(s) / s;
    sinc *= 0.5;
    half_band_kernel[(i - 1) / 2] = (float)(sinc * blackman((double)i / HALF_BAND));
  }
}

typedef float Lanes __attribute__((vector_size(32)));

// Eight outputs at a time, each lane summing its taps in order.
void tsi_audio_convolve(float *history, const float *kernel, int32_t taps, int32_t n, float *dst,
                        int32_t stride) {
  const float *last = kernel + taps - 1;
  int32_t k = 0;
  for (; k + 8 <= n; k += 8) {
    Lanes sum = {0};
    for (int32_t m = 0; m < taps; m++) {
      const float t = last[-m];
      const Lanes tap = {t, t, t, t, t, t, t, t};
      Lanes x;
      memcpy(&x, history + k + m, sizeof x);
      sum += x * tap;
    }
    for (int32_t j = 0; j < 8; j++) dst[(k + j) * stride] = sum[j];
  }
  for (; k < n; k++) {
    float sum = 0;
    for (int32_t m = 0; m < taps; m++) sum += history[k + m] * last[-m];
    dst[k * stride] = sum;
  }
  memmove(history, history + n, (size_t)(taps - 1) * sizeof(float));
}

// A resampler's own delay line, then its convolver's history, one after the
// other so starting it again is one `memset`.
typedef struct {
  float *line;
  float *history;
  size_t floats;
} Stage;

// One channel's four resamplers: `sub` frames up to twice as many and back
// down, and the same again a level higher for 4x.
typedef struct {
  Stage up, down, up2, down2;
} Samplers;

static float *stage_at(Stage *st, float *at, int32_t line, int32_t history) {
  st->line = at;
  st->history = at + line;
  st->floats = (size_t)line + (size_t)history;
  return at + st->floats;
}

static Samplers *samplers_new(int32_t sub) {
  const size_t floats = (size_t)(SINC_TAPS / 2 + SINC_TAPS - 1) * 2 + (size_t)(HALF_BAND_TAPS + HALF_BAND_TAPS - 1) * 2 +
                        (size_t)sub * 15;
  Samplers *s = calloc(1, sizeof *s + floats * sizeof(float));
  if (!s) return NULL;
  float *at = (float *)(s + 1);
  at = stage_at(&s->up, at, SINC_TAPS / 2 + sub, SINC_TAPS - 1 + sub);
  at = stage_at(&s->down, at, HALF_BAND_TAPS + 2 * sub, HALF_BAND_TAPS - 1 + sub);
  at = stage_at(&s->up2, at, SINC_TAPS / 2 + 2 * sub, SINC_TAPS - 1 + 2 * sub);
  stage_at(&s->down2, at, HALF_BAND_TAPS + 4 * sub, HALF_BAND_TAPS - 1 + 2 * sub);
  return s;
}

static void stage_zero(Stage *st) { memset(st->line, 0, st->floats * sizeof(float)); }

// `UpSampler::Process`: `n` frames into `2n`.
static void upsample(Stage *st, const float *src, float *dst, int32_t n) {
  const int32_t half = SINC_TAPS / 2;
  memcpy(st->line + half, src, (size_t)n * sizeof(float));
  for (int32_t i = 0; i < n; i++) dst[2 * i] = st->line[i];
  memcpy(st->history + SINC_TAPS - 1, src, (size_t)n * sizeof(float));
  tsi_audio_convolve(st->history, sinc_kernel, SINC_TAPS, n, dst + 1, 2);
  memmove(st->line, st->line + n, (size_t)half * sizeof(float));
}

// `DownSampler::Process`: `n` frames into `n / 2`.
static void downsample(Stage *st, const float *src, float *dst, int32_t n) {
  const int32_t half = HALF_BAND_TAPS;
  const int32_t out = n / 2;
  memcpy(st->line + half, src, (size_t)n * sizeof(float));
  float *odd = st->history + HALF_BAND_TAPS - 1;
  for (int32_t i = 0; i < out; i++) odd[i] = st->line[half - 1 + 2 * i];
  tsi_audio_convolve(st->history, half_band_kernel, HALF_BAND_TAPS, out, dst, 1);
  for (int32_t i = 0; i < out; i++) dst[i] += 0.5f * st->line[2 * i];
  memmove(st->line, st->line + n, (size_t)half * sizeof(float));
}

typedef struct {
  float *curve;
  int32_t length;
  double tail_time;
  int32_t oversample;
  int32_t channels;
  int32_t sub;
  Samplers *samplers[AUDIO_MAX_CHANNELS];
  float *temp;
  float *temp2;
  // The control thread's: whether it has made the first two channels'
  // resamplers, which the first oversampling message carries.
  bool made;
} Shaper;

// Chrome's `GetSubBlockFrames`: a render quantum a multiple of 128 is
// resampled 128 frames at a time, and any other in the largest block of at
// most 64 that divides it.
static int32_t sub_block(int32_t quantum) {
  if (quantum % 128 == 0) return 128;
  for (int32_t size = quantum < 64 ? quantum : 64; size > 1; size--)
    if (quantum % size == 0) return size;
  return 1;
}

static void shape(const float *curve, int32_t length, const float *src, float *dst, int32_t n) {
  const float scale = (float)(0.5 * (double)(length - 1));
  const float top = (float)(length - 1);
  const int32_t max_index = length - 1;
  for (int32_t k = 0; k < n; k++) {
    float v = src[k] + 1.0f;
    v = v * scale;
    v = top < v ? top : v;
    v = 0.0f > v ? 0.0f : v;
    // `cvttps2dq`, which answers the lowest integer for NaN.
    const int32_t i1 = isnan(v) ? INT32_MIN : (int32_t)v;
    const float index = (float)i1;
    const int32_t a = i1 < 0 ? 0 : i1 > max_index ? max_index : i1;
    const int64_t i2 = (int64_t)i1 + 1;
    const int32_t b = i2 < 0 ? 0 : i2 > max_index ? max_index : (int32_t)i2;
    const float v1 = curve[a];
    float v2 = curve[b];
    const float f = v - index;
    v2 = v2 - v1;
    v2 = f * v2;
    dst[k] = v2 + v1;
  }
}

static void shaper_zero(Samplers *s, bool first_level) {
  if (!s) return;
  if (first_level) {
    stage_zero(&s->up);
    stage_zero(&s->down);
  }
  stage_zero(&s->up2);
  stage_zero(&s->down2);
}

static void shaper_process(AudioNode *node, AudioEngine *e) {
  Shaper *w = node->state;
  const AudioBus *in = &node->in_bus[0];
  AudioBus *out = &node->out_bus[0];
  const int32_t channels = in->channels;
  const int32_t n = e->quantum;
  // A change in the input's channel count makes Chrome's kernels again, and
  // with them the resamplers' history.
  if (channels != w->channels) {
    for (int32_t c = 0; c < AUDIO_MAX_CHANNELS; c++) shaper_zero(w->samplers[c], true);
    w->channels = channels;
  }
  if (!w->curve) {
    pass_through(out, in);
    return;
  }
  if (!tsi_audio_bus_alloc(e, out, channels)) return;
  for (int32_t c = 0; c < channels; c++) {
    const float *src = in->ch[c];
    float *dst = out->ch[c];
    if (w->oversample == OVERSAMPLE_NONE) {
      shape(w->curve, w->length, src, dst, n);
      continue;
    }
    if (!w->samplers[c]) w->samplers[c] = samplers_new(w->sub);
    Samplers *s = w->samplers[c];
    if (!s) {
      memset(dst, 0, (size_t)n * sizeof(float));
      continue;
    }
    const int32_t sub = w->sub;
    for (int32_t at = 0; at < n; at += sub) {
      const int32_t len = sub < n - at ? sub : n - at;
      if (w->oversample == OVERSAMPLE_2X) {
        upsample(&s->up, src + at, w->temp, len);
        shape(w->curve, w->length, w->temp, w->temp, 2 * len);
        downsample(&s->down, w->temp, dst + at, 2 * len);
      } else {
        upsample(&s->up, src + at, w->temp, len);
        upsample(&s->up2, w->temp, w->temp2, 2 * len);
        shape(w->curve, w->length, w->temp2, w->temp2, 4 * len);
        downsample(&s->down2, w->temp2, w->temp, 4 * len);
        downsample(&s->down, w->temp, dst + at, 2 * len);
      }
    }
  }
}

// Chrome's latency is the resamplers' delay at the context's rate: half of
// each kernel, the second level's counted at half.
static double shaper_tail(AudioNode *node, AudioEngine *e) {
  const Shaper *w = node->state;
  const double level = (double)(SINC_TAPS / 2 + HALF_BAND_TAPS / 2);
  double latency = 0;
  if (w->oversample == OVERSAMPLE_2X) latency = level / (double)e->rate;
  else if (w->oversample == OVERSAMPLE_4X) latency = (level + level / 2) / (double)e->rate;
  return w->tail_time + latency;
}

static void shaper_set(AudioNode *node, AudioEngine *e, AudioMsg *m) {
  Shaper *w = node->state;
  if (m->op != MSG_SET) return;
  if (m->i0 == SET_CURVE) {
    AudioGarbage *old = m->p2;
    old->ptr = w->curve;
    w->curve = m->p1;
    w->length = m->i1;
    w->tail_time = m->d0;
    tsi_audio_notice(e, &old->notice);
    return;
  }
  if (m->i0 != SET_OVERSAMPLE) return;
  // Chrome's `SetOversample`: "none" starts every resampler again, "2x" the
  // second level it leaves unused, and "4x" none of them.
  const int32_t to = m->i1;
  for (int32_t c = 0; c < 2; c++)
    if (!w->samplers[c]) w->samplers[c] = c == 0 ? m->p1 : m->p2;
  if (to == OVERSAMPLE_NONE)
    for (int32_t c = 0; c < AUDIO_MAX_CHANNELS; c++) shaper_zero(w->samplers[c], true);
  else if (to == OVERSAMPLE_2X)
    for (int32_t c = 0; c < AUDIO_MAX_CHANNELS; c++) shaper_zero(w->samplers[c], false);
  w->oversample = to;
}

static void shaper_free(AudioNode *node) {
  Shaper *w = node->state;
  if (!w) return;
  free(w->curve);
  for (int32_t c = 0; c < AUDIO_MAX_CHANNELS; c++) free(w->samplers[c]);
  free(w->temp);
  free(w->temp2);
  free(w);
}

// ---- DynamicsCompressorNode --------------------------------------------------------------------------------
//
// Chrome's `DynamicsCompressor`, statement for statement: a 6 ms look-ahead,
// a detector over the louder channel, an attack or an adaptive release
// recomputed every 32 frames, and a makeup gain. Where Chrome calls the C
// library (`powf`, `log10f`, `exp`, `sin`) this does too, and where it calls
// fdlibm (`asinf`, `powf`) this calls the same fdlibm, so a page on this
// machine and a program on it agree to the bit.

enum { PRE_DELAY_MAX = 1024, PRE_DELAY_DEFAULT = 256, DIVISION = 32 };

static const float kMeteringReleaseTimeConstant = 0.325f;
static const float kPreDelay = 0.006f;
static const float kReleaseZone1 = 0.09f;
static const float kReleaseZone2 = 0.16f;
static const float kReleaseZone3 = 0.42f;
static const float kReleaseZone4 = 0.98f;
static const float kABase = 0.9999999999999998f * kReleaseZone1 + 1.8432219684323923e-16f * kReleaseZone2 -
                            1.9373394351676423e-16f * kReleaseZone3 + 8.824516011816245e-18f * kReleaseZone4;
static const float kBBase = -1.5788320352845888f * kReleaseZone1 + 2.3305837032074286f * kReleaseZone2 -
                            0.9141194204840429f * kReleaseZone3 + 0.1623677525612032f * kReleaseZone4;
static const float kCBase = 0.5334142869106424f * kReleaseZone1 - 1.272736789213631f * kReleaseZone2 +
                            0.9258856042207512f * kReleaseZone3 - 0.18656310191776226f * kReleaseZone4;
static const float kDBase = 0.08783463138207234f * kReleaseZone1 - 0.1694162967925622f * kReleaseZone2 +
                            0.08588057951595272f * kReleaseZone3 - 0.00429891410546283f * kReleaseZone4;
static const float kEBase = -0.042416883008123074f * kReleaseZone1 + 0.1115693827987602f * kReleaseZone2 -
                            0.09764676325265872f * kReleaseZone3 + 0.028494263462021576f * kReleaseZone4;
static const float kSatReleaseTime = 0.0025f;
static const float kPiOverTwoFloat = 1.57079637f;

typedef struct {
  float detector_average;
  float compressor_gain;
  float metering_release_k;
  float metering_gain;
  float lines[2][PRE_DELAY_MAX];
  int32_t read;
  int32_t write;
  uint32_t pre_delay_frames;
  float db_max_attack_compression_diff;
  float ratio, slope, linear_threshold, db_threshold, db_knee;
  float knee_threshold, db_knee_threshold, db_yknee_threshold, knee;
  // `reduction`, which the control thread reads.
  _Atomic float reduction;
} Compressor;

static float to_decibels(float linear) { return 20 * log10f(linear); }
static float to_linear(float decibels) { return powf(10, 0.05f * decibels); }
static float ensure_finite(float x, float fallback) { return isfinite(x) ? x : fallback; }
static float flush_float(float x) { return fabsf(x) < 1.17549435e-38f ? 0.0f : x; }
// `std::max` and `std::min`, whose answer for a NaN depends on which side
// it is on.
static float max_of(float a, float b) { return a < b ? b : a; }
static float min_of(float a, float b) { return b < a ? b : a; }

static float knee_curve(const Compressor *c, float x, float k) {
  if (x < c->linear_threshold) return x;
  return c->linear_threshold + (1 - (float)exp((double)(-k * (x - c->linear_threshold)))) / k;
}

static float saturate(const Compressor *c, float x, float k) {
  if (x < c->knee_threshold) return knee_curve(c, x, k);
  const float db_x = to_decibels(x);
  const float db_y = c->db_yknee_threshold + c->slope * (db_x - c->db_knee_threshold);
  return to_linear(db_y);
}

static float k_at_slope(const Compressor *c, float desired_slope) {
  const float db_x = c->db_threshold + c->db_knee;
  const float x = to_linear(db_x);
  float x2 = 1;
  float db_x2 = 0;
  if (!(x < c->linear_threshold)) {
    x2 = (float)((double)x * 1.001);
    db_x2 = to_decibels(x2);
  }
  float min_k = (float)0.1;
  float max_k = 10000;
  float k = 5;
  float slope = 1;
  for (int i = 0; i < 15; ++i) {
    if (!(x < c->linear_threshold)) {
      const float db_y = to_decibels(knee_curve(c, x, k));
      const float db_y2 = to_decibels(knee_curve(c, x2, k));
      slope = (db_y2 - db_y) / (db_x2 - db_x);
    }
    if (slope < desired_slope) max_k = k;
    else min_k = k;
    k = sqrtf(min_k * max_k);
  }
  return k;
}

static float static_curve(Compressor *c, float db_threshold, float db_knee, float ratio) {
  if (db_threshold != c->db_threshold || db_knee != c->db_knee || ratio != c->ratio) {
    c->db_threshold = db_threshold;
    c->linear_threshold = to_linear(db_threshold);
    c->db_knee = db_knee;
    c->ratio = ratio;
    c->slope = 1 / c->ratio;
    const float k = k_at_slope(c, 1 / c->ratio);
    c->db_knee_threshold = db_threshold + db_knee;
    c->knee_threshold = to_linear(c->db_knee_threshold);
    c->db_yknee_threshold = to_decibels(knee_curve(c, c->knee_threshold, k));
    c->knee = k;
  }
  return c->knee;
}

static void set_pre_delay(Compressor *c, float time, float rate) {
  uint32_t frames = (uint32_t)(time * rate);
  if (frames > PRE_DELAY_MAX - 1) frames = PRE_DELAY_MAX - 1;
  if (c->pre_delay_frames == frames) return;
  c->pre_delay_frames = frames;
  memset(c->lines, 0, sizeof c->lines);
  c->read = 0;
  c->write = (int32_t)frames;
}

static void compressor_process(AudioNode *node, AudioEngine *e) {
  Compressor *c = node->state;
  const AudioBus *in = &node->in_bus[0];
  AudioBus *out = &node->out_bus[0];
  if (!tsi_audio_bus_alloc(e, out, 2)) return;
  AudioParam *const *p = node->params;
  const float db_threshold = tsi_audio_param_final(p[0]);
  const float db_knee = tsi_audio_param_final(p[1]);
  const float ratio = tsi_audio_param_final(p[2]);
  const float attack_time = tsi_audio_param_final(p[3]);
  const float release_time = tsi_audio_param_final(p[4]);
  const float rate = e->rate;
  const int32_t n = e->quantum;
  const int32_t sources = in->channels;
  const float k = static_curve(c, db_threshold, db_knee, ratio);
  const float linear_post_gain = (float)tsi_fdlibm_pow((double)(1 / saturate(c, 1, k)), (double)0.6f);
  const float attack_frames = max_of(0.001f, attack_time) * rate;
  const float release_frames = rate * release_time;
  const float sat_release_frames = kSatReleaseTime * rate;
  const float a = release_frames * kABase;
  const float b = release_frames * kBBase;
  const float cc = release_frames * kCBase;
  const float d = release_frames * kDBase;
  const float ee = release_frames * kEBase;
  set_pre_delay(c, kPreDelay, rate);
  int32_t frame = 0;
  while (frame < n) {
    c->detector_average = ensure_finite(c->detector_average, 1);
    const float desired_gain = c->detector_average;
    const float scaled_desired_gain = (float)ts_math_asin((double)desired_gain) / kPiOverTwoFloat;
    float envelope_rate;
    const bool is_releasing = scaled_desired_gain > c->compressor_gain;
    float db_compression_diff;
    if (scaled_desired_gain == 0) db_compression_diff = is_releasing ? -1 : 1;
    else db_compression_diff = to_decibels(c->compressor_gain / scaled_desired_gain);
    if (is_releasing) {
      c->db_max_attack_compression_diff = -1;
      db_compression_diff = ensure_finite(db_compression_diff, -1);
      float x = db_compression_diff;
      x = x < -12.0f ? -12.0f : x > 0.0f ? 0.0f : x;
      x = 0.25f * (x + 12);
      const float x2 = x * x;
      const float x3 = x2 * x;
      const float x4 = x2 * x2;
      const float calc_release_frames = a + b * x + cc * x2 + d * x3 + ee * x4;
      const float db_per_frame = 5 / calc_release_frames;
      envelope_rate = to_linear(db_per_frame);
    } else {
      db_compression_diff = ensure_finite(db_compression_diff, 1);
      if (c->db_max_attack_compression_diff == -1 || c->db_max_attack_compression_diff < db_compression_diff)
        c->db_max_attack_compression_diff = db_compression_diff;
      const float db_eff_atten_diff = max_of(0.5f, c->db_max_attack_compression_diff);
      const float x = 0.25f / db_eff_atten_diff;
      envelope_rate = 1 - (float)tsi_fdlibm_pow((double)x, (double)(1 / attack_frames));
    }
    int32_t read = c->read;
    int32_t write = c->write;
    float detector_average = c->detector_average;
    float compressor_gain = c->compressor_gain;
    const int32_t frames = n - frame < DIVISION ? n - frame : DIVISION;
    for (int32_t i = 0; i < frames; i++) {
      float compressor_input = 0;
      for (int32_t j = 0; j < 2; j++) {
        const float undelayed = (sources > j ? in->ch[j] : in->ch[0])[frame];
        c->lines[j][write] = undelayed;
        const float magnitude = undelayed > 0 ? undelayed : -undelayed;
        if (compressor_input < magnitude) compressor_input = magnitude;
      }
      const float scaled_input = compressor_input;
      const float abs_input = scaled_input > 0 ? scaled_input : -scaled_input;
      const float shaped_input = saturate(c, abs_input, k);
      const float attenuation = abs_input <= 0.0001f ? 1 : shaped_input / abs_input;
      const float db_attenuation = max_of(2.0f, -to_decibels(attenuation));
      const float db_per_frame = db_attenuation / sat_release_frames;
      const float sat_release_rate = to_linear(db_per_frame) - 1;
      const bool is_release = attenuation > detector_average;
      const float step = is_release ? sat_release_rate : 1;
      detector_average += (attenuation - detector_average) * step;
      detector_average = min_of(1.0f, detector_average);
      detector_average = ensure_finite(detector_average, 1);
      if (envelope_rate < 1) {
        compressor_gain += (scaled_desired_gain - compressor_gain) * envelope_rate;
      } else {
        compressor_gain *= envelope_rate;
        compressor_gain = min_of(1.0f, compressor_gain);
      }
      const float post_warp_compressor_gain = (float)sin((double)(kPiOverTwoFloat * compressor_gain));
      const float total_gain = linear_post_gain * post_warp_compressor_gain;
      const float db_real_gain = to_decibels(post_warp_compressor_gain);
      if (db_real_gain < c->metering_gain) c->metering_gain = db_real_gain;
      else c->metering_gain += (db_real_gain - c->metering_gain) * c->metering_release_k;
      for (int32_t j = 0; j < 2; j++) out->ch[j][frame] = c->lines[j][read] * total_gain;
      frame++;
      read = (read + 1) & (PRE_DELAY_MAX - 1);
      write = (write + 1) & (PRE_DELAY_MAX - 1);
    }
    c->read = read;
    c->write = write;
    c->detector_average = flush_float(detector_average);
    c->compressor_gain = flush_float(compressor_gain);
  }
  atomic_store_explicit(&c->reduction, c->metering_gain, memory_order_relaxed);
}

// Chrome's `TailTime` is five of the meter's time constants, and its
// latency the look-ahead, 256 frames until the first quantum sets it.
static double compressor_tail(AudioNode *node, AudioEngine *e) {
  const Compressor *c = node->state;
  return (double)(5 * kMeteringReleaseTimeConstant) + (double)c->pre_delay_frames / (double)e->rate;
}

static void compressor_free(AudioNode *node) { free(node->state); }

static Compressor *compressor_new(float rate) {
  Compressor *c = zalloc(sizeof *c);
  c->compressor_gain = 1;
  c->metering_gain = 1;
  c->write = PRE_DELAY_DEFAULT;
  c->pre_delay_frames = PRE_DELAY_DEFAULT;
  c->db_max_attack_compression_diff = -1;
  c->metering_release_k = (float)(1 - ts_math_exp(-1 / ((double)rate * (double)kMeteringReleaseTimeConstant)));
  c->ratio = c->slope = c->linear_threshold = c->db_threshold = c->db_knee = -1;
  c->knee_threshold = c->db_knee_threshold = c->db_yknee_threshold = c->knee = -1;
  atomic_init(&c->reduction, 0);
  return c;
}

// ---- AnalyserNode ----------------------------------------------------------------------------------------------
//
// Chrome's `RealtimeAnalyser`. The render thread writes the input, mixed
// down to one channel, into a ring of twice the largest FFT, and passes the
// input through; every analysis runs on the control thread when a program
// asks for one, over whatever the ring holds then, which is where Chrome
// runs it too. The ring is the one thing both threads touch: each sample a
// relaxed atomic, which on x86 and ARM is the plain load and store it would
// have been, and the write position released after the samples it covers.

enum { ANALYSER_MAX_FFT = 32768, ANALYSER_RING = 2 * ANALYSER_MAX_FFT };

typedef struct {
  _Atomic float ring[ANALYSER_RING];
  _Atomic uint32_t write;
  float *mono;
  // The control thread's.
  uint32_t fft_size;
  float *magnitude;
  float *frame;
  float *spectrum;
  float *work;
  PFFFT_Setup *setup;
  double last_time;
} Analyser;

static void analyser_process(AudioNode *node, AudioEngine *e) {
  Analyser *a = node->state;
  const AudioBus *in = &node->in_bus[0];
  const int32_t n = e->quantum;
  memset(a->mono, 0, (size_t)n * sizeof(float));
  AudioBus mono = {.channels = 1, .silent = false};
  mono.ch[0] = a->mono;
  if (!in->silent) tsi_audio_mix(e, &mono, in, INTERPRET_SPEAKERS);
  const float *src = a->mono;
  int32_t count = n;
  if (count > ANALYSER_RING) {
    src += count - ANALYSER_RING;
    count = ANALYSER_RING;
  }
  uint32_t at = atomic_load_explicit(&a->write, memory_order_relaxed);
  for (int32_t i = 0; i < count; i++) {
    atomic_store_explicit(&a->ring[at], src[i], memory_order_relaxed);
    at = at + 1 == ANALYSER_RING ? 0 : at + 1;
  }
  atomic_store_explicit(&a->write, at, memory_order_release);
  pass_through(&node->out_bus[0], in);
}

static double analyser_tail(AudioNode *node, AudioEngine *e) {
  (void)node;
  return ANALYSER_MAX_FFT / (double)e->rate;
}

static void analyser_buffers_free(Analyser *a) {
  free(a->magnitude);
  pffft_aligned_free(a->frame);
  pffft_aligned_free(a->spectrum);
  pffft_aligned_free(a->work);
  if (a->setup) pffft_destroy_setup(a->setup);
}

static void analyser_destroy(Analyser *a) {
  if (!a) return;
  analyser_buffers_free(a);
  free(a->mono);
  free(a);
}

static void analyser_free(AudioNode *node) { analyser_destroy(node->state); }

// The FFT size, with its buffers made again; the smoothed magnitudes start
// from zero, as Chrome's reallocated ones do. False where memory ran out,
// with the old size kept.
static bool analyser_resize(Analyser *a, uint32_t size) {
  Analyser next = {0};
  next.magnitude = calloc(size / 2, sizeof(float));
  next.frame = pffft_aligned_malloc(size * sizeof(float));
  next.spectrum = pffft_aligned_malloc(size * sizeof(float));
  next.work = pffft_aligned_malloc(size * sizeof(float));
  next.setup = pffft_new_setup((int)size, PFFFT_REAL);
  if (!next.magnitude || !next.frame || !next.spectrum || !next.work || !next.setup) {
    analyser_buffers_free(&next);
    return false;
  }
  analyser_buffers_free(a);
  a->fft_size = size;
  a->magnitude = next.magnitude;
  a->frame = next.frame;
  a->spectrum = next.spectrum;
  a->work = next.work;
  a->setup = next.setup;
  return true;
}

static Analyser *analyser_new(int32_t quantum) {
  Analyser *a = zalloc(sizeof *a);
  a->mono = line_alloc((size_t)quantum * sizeof(float));
  a->last_time = -1;
  if (!analyser_resize(a, 2048)) {
    analyser_destroy(a);
    tsi_audio_throw("NotSupportedError", "Failed to initialize AnalyserNode due to insufficient memory.");
  }
  return a;
}

// The last `size` samples written, oldest first.
static void analyser_latest(Analyser *a, float *out, uint32_t size) {
  const uint32_t write = atomic_load_explicit(&a->write, memory_order_acquire);
  uint32_t at = (write + ANALYSER_RING - size) % ANALYSER_RING;
  for (uint32_t i = 0; i < size; i++) {
    out[i] = atomic_load_explicit(&a->ring[at], memory_order_relaxed);
    at = at + 1 == ANALYSER_RING ? 0 : at + 1;
  }
}

// `DoFFTAnalysis`: the latest samples under a Blackman window, transformed,
// and each bin's magnitude averaged into the last by the smoothing constant.
static void analyse(Analyser *a, double smoothing) {
  const uint32_t n = a->fft_size;
  analyser_latest(a, a->frame, n);
  const double alpha = 0.16;
  const double a0 = 0.5 * (1 - alpha);
  const double a1 = 0.5;
  const double a2 = 0.5 * alpha;
  for (uint32_t i = 0; i < n; i++) {
    const double x = (double)i / (double)n;
    const double window = a0 - a1 * cos(2 * kPi * x) + a2 * cos(2 * kPi * 2.0 * x);
    a->frame[i] *= (float)window;
  }
  pffft_transform_ordered(a->setup, a->frame, a->spectrum, a->work, PFFFT_FORWARD);
  const double scale = 1.0 / n;
  const double k = smoothing < 0 ? 0 : smoothing > 1 ? 1 : smoothing;
  for (uint32_t i = 0; i < n / 2; i++) {
    const double re = (double)a->spectrum[2 * i];
    // PFFFT packs the Nyquist bin where bin zero's imaginary part would be,
    // and Chrome throws it away.
    const double im = i == 0 ? 0 : (double)a->spectrum[2 * i + 1];
    const double magnitude = hypot(re, im) * scale;
    const float v = (float)(k * (double)a->magnitude[i] + (1 - k) * magnitude);
    a->magnitude[i] = isfinite(v) ? v : 0;
  }
}

static Analyser *analyser_of(TsAudioValue *value) { return tsi_audio_node_of(value)->state; }

// Chrome's `ClampTo` into a byte, truncating; a NaN is the zero x86's
// conversion leaves in the low byte.
static uint8_t to_byte(double scaled) {
  if (scaled >= UCHAR_MAX) return UCHAR_MAX;
  if (scaled <= 0 || isnan(scaled)) return 0;
  return (uint8_t)scaled;
}

// Zero where the size is not a power of two in [32, 32768], which
// TypeScript checked; false where memory ran out.
int32_t ts_audio_analyser_fft_size(TsAudioValue *value, double size) {
  Analyser *a = analyser_of(value);
  const uint32_t s = (uint32_t)size;
  if (s == a->fft_size) return 1;
  return analyser_resize(a, s) ? 1 : 0;
}

static void refresh(Analyser *a, double now, double smoothing) {
  if (now > a->last_time) {
    a->last_time = now;
    analyse(a, smoothing);
  }
}

void ts_audio_analyser_float_frequency(TsAudioValue *value, TsArray *out, double now, double smoothing) {
  Analyser *a = analyser_of(value);
  tsi_view_validate(out);
  refresh(a, now, smoothing);
  const int64_t len = out->len < (int64_t)(a->fft_size / 2) ? out->len : (int64_t)(a->fft_size / 2);
  float *dst = (float *)(void *)out->data;
  for (int64_t i = 0; i < len; i++) dst[i] = to_decibels(a->magnitude[i]);
}

void ts_audio_analyser_byte_frequency(TsAudioValue *value, TsArray *out, double now, double smoothing,
                                      double min_db, double max_db) {
  Analyser *a = analyser_of(value);
  tsi_view_validate(out);
  refresh(a, now, smoothing);
  const int64_t len = out->len < (int64_t)(a->fft_size / 2) ? out->len : (int64_t)(a->fft_size / 2);
  const double range = max_db == min_db ? 1.0 : 1.0 / (max_db - min_db);
  uint8_t *dst = (uint8_t *)out->data;
  for (int64_t i = 0; i < len; i++) {
    const double db = (double)to_decibels(a->magnitude[i]);
    dst[i] = to_byte(UCHAR_MAX * (db - min_db) * range);
  }
}

void ts_audio_analyser_float_time(TsAudioValue *value, TsArray *out) {
  Analyser *a = analyser_of(value);
  tsi_view_validate(out);
  const uint32_t n = a->fft_size;
  const uint32_t len = out->len < (int64_t)n ? (uint32_t)out->len : n;
  float *dst = (float *)(void *)out->data;
  const uint32_t write = atomic_load_explicit(&a->write, memory_order_acquire);
  for (uint32_t i = 0; i < len; i++)
    dst[i] = atomic_load_explicit(&a->ring[(i + write - n + ANALYSER_RING) % ANALYSER_RING], memory_order_relaxed);
}

void ts_audio_analyser_byte_time(TsAudioValue *value, TsArray *out) {
  Analyser *a = analyser_of(value);
  tsi_view_validate(out);
  const uint32_t n = a->fft_size;
  const uint32_t len = out->len < (int64_t)n ? (uint32_t)out->len : n;
  uint8_t *dst = (uint8_t *)out->data;
  const uint32_t write = atomic_load_explicit(&a->write, memory_order_acquire);
  for (uint32_t i = 0; i < len; i++) {
    const float v = atomic_load_explicit(&a->ring[(i + write - n + ANALYSER_RING) % ANALYSER_RING], memory_order_relaxed);
    dst[i] = to_byte((double)(128 * (v + 1)));
  }
}

// ---- ConvolverNode -------------------------------------------------------------------------------------------
//
// The stages are `audio_reverb.c`; this is the node around them. A response
// is made into stages on the control thread when a program sets `buffer`,
// and handed over whole, the old one coming back to be freed.

enum { SET_REVERB = 40 };

typedef struct {
  AudioReverb *reverb;
} Convolution;

static void convolver_node_process(AudioNode *node, AudioEngine *e) {
  Convolution *c = node->state;
  const AudioBus *in = &node->in_bus[0];
  AudioBus *out = &node->out_bus[0];
  // Chrome's `ComputeNumberOfOutputChannels`: the wider of the input and
  // the response, as one channel or two.
  const int32_t response = c->reverb ? tsi_audio_reverb_channels(c->reverb) : 1;
  int32_t channels = in->channels > response ? in->channels : response;
  channels = channels < 1 ? 1 : channels > 2 ? 2 : channels;
  if (!c->reverb) {
    output_silence(e, out, channels);
    return;
  }
  if (!tsi_audio_bus_alloc(e, out, channels)) return;
  tsi_audio_reverb_process(c->reverb, in, out, e->quantum);
}

static double convolver_node_tail(AudioNode *node, AudioEngine *e) {
  const Convolution *c = node->state;
  return c->reverb ? (double)tsi_audio_reverb_length(c->reverb) / (double)e->rate : 0;
}

static void convolver_node_set(AudioNode *node, AudioEngine *e, AudioMsg *m) {
  Convolution *c = node->state;
  if (m->op != MSG_SET || m->i0 != SET_REVERB) return;
  AudioGarbage *old = m->p2;
  old->ptr = c->reverb;
  c->reverb = m->p1;
  tsi_audio_notice(e, &old->notice);
}

static void convolver_node_free(AudioNode *node) {
  Convolution *c = node->state;
  if (!c) return;
  tsi_audio_reverb_free(c->reverb);
  free(c);
}

static void release_reverb(void *reverb) { tsi_audio_reverb_free(reverb); }

// `buffer`, whose checks TypeScript made: the samples' stages, or none for
// `null`.
void ts_audio_convolver_buffer(TsAudioValue *value, TsAudioValue *data, int32_t normalize) {
  AudioNode *node = tsi_audio_node_of(value);
  AudioEngine *e = node->engine;
  AudioReverb *reverb = NULL;
  if (data && (void *)data != tsi_null) {
    if (data->type != AUDIO_DATA) tsi_throw_named("TypeError", "not an AudioBuffer");
    const AudioData *d = data->u.data;
    reverb = tsi_audio_reverb_new((const float *const *)d->ch, d->channels, d->length, d->rate, e->quantum,
                                  normalize != 0);
    if (!reverb) tsi_audio_throw("NotSupportedError", "Not enough memory to create convolver.");
  }
  AudioGarbage *old = tsi_audio_garbage(release_reverb, NULL);
  AudioMsg *m = tsi_audio_msg(e, MSG_SET);
  m->p0 = node;
  m->i0 = SET_REVERB;
  m->p1 = reverb;
  m->p2 = old;
  tsi_audio_send(e, m);
}

// ---- PannerNode -------------------------------------------------------------------------------------------------
//
// Chrome's `PannerHandler` with its equal-power panner, `DistanceEffect` and
// `ConeEffect`. The geometry is `gfx::Vector3dF`'s, which works in float,
// lengthens in double and narrows back, and the angles are `acosf`'s; each
// step is written the way that class takes it so the azimuth comes out the
// page's. The panner's position and orientation and the listener's are
// read a frame at a time when any of them is automated at a-rate, and once
// a quantum otherwise.

enum { SET_PANNER = 50 };
enum {
  PANNER_MODEL = 0,
  PANNER_DISTANCE_MODEL,
  PANNER_REF,
  PANNER_MAX,
  PANNER_ROLLOFF,
  PANNER_INNER,
  PANNER_OUTER,
  PANNER_OUTER_GAIN,
};
enum { DISTANCE_LINEAR = 0, DISTANCE_INVERSE, DISTANCE_EXPONENTIAL };

typedef struct {
  int32_t model;
  int32_t distance_model;
  double ref, max, rolloff, inner, outer, outer_gain;
  double *azimuth;
  float *gains;
  AudioHrtf *hrtf;
} Panner;

enum { MODEL_EQUAL_POWER = 0, MODEL_HRTF = 1 };

typedef struct {
  float x, y, z;
} V3;

static const float kPiFloat = 3.14159274f;

static V3 v3_sub(V3 a, V3 b) { return (V3){a.x - b.x, a.y - b.y, a.z - b.z}; }
static double v3_length_sq(V3 v) {
  return (double)v.x * (double)v.x + (double)v.y * (double)v.y + (double)v.z * (double)v.z;
}
static float v3_length(V3 v) { return (float)sqrt(v3_length_sq(v)); }
static float v3_dot(V3 a, V3 b) { return a.x * b.x + a.y * b.y + a.z * b.z; }
static V3 v3_scale(V3 v, float s) { return (V3){v.x * s, v.y * s, v.z * s}; }

static V3 v3_cross(V3 a, V3 b) {
  const double dx = (double)a.x, dy = (double)a.y, dz = (double)a.z;
  const double bx = (double)b.x, by = (double)b.y, bz = (double)b.z;
  return (V3){(float)(dy * bz - dz * by), (float)(dz * bx - dx * bz), (float)(dx * by - dy * bx)};
}

static bool v3_normalized(V3 v, V3 *out) {
  const double epsilon = 1.0e-6;
  const double length_sq = v3_length_sq(v);
  *out = v;
  if (length_sq < epsilon * epsilon) return false;
  const float length = (float)sqrt(length_sq);
  out->x /= length;
  out->y /= length;
  out->z /= length;
  return true;
}

static float v3_angle_degrees(V3 a, V3 b) {
  const float c = fmaxf(fminf(v3_dot(a, b) / v3_length(a) / v3_length(b), 1.f), -1.f);
  return acosf(c) * (180 / kPiFloat);
}

static double fix_nan(double x) { return isfinite(x) ? x : 0.0; }

static double azimuth_of(V3 position, V3 listener, V3 forward, V3 up_vector, double *elevation_out) {
  V3 source = v3_sub(position, listener);
  if (!v3_normalized(source, &source)) {
    *elevation_out = 0;
    return 0;
  }
  V3 right = v3_cross(forward, up_vector);
  v3_normalized(right, &right);
  V3 forward_norm = forward;
  v3_normalized(forward_norm, &forward_norm);
  const V3 up = v3_cross(right, forward_norm);
  const float up_projection = v3_dot(source, up);
  V3 projected = v3_sub(source, v3_scale(up, up_projection));
  v3_normalized(projected, &projected);
  float d = v3_dot(projected, right);
  d = d < -1.0f ? -1.0f : d > 1.0f ? 1.0f : d;
  double azimuth = fix_nan((double)(acosf(d) * (180.0f / kPiFloat)));
  const double front_back = (double)v3_dot(projected, forward_norm);
  if (front_back < 0.0) azimuth = 360.0 - azimuth;
  if (azimuth >= 0.0 && azimuth <= 270.0) azimuth = 90.0 - azimuth;
  else azimuth = 450.0 - azimuth;
  double elevation = fix_nan((double)(90 - v3_angle_degrees(source, up)));
  if (elevation > 90.0) elevation = 180.0 - elevation;
  else if (elevation < -90.0) elevation = -180.0 - elevation;
  *elevation_out = elevation;
  return azimuth;
}

static double distance_gain(const Panner *p, double distance) {
  switch (p->distance_model) {
    case DISTANCE_LINEAR: {
      const double dref = p->max < p->ref ? p->max : p->ref;
      const double dmax = p->ref < p->max ? p->max : p->ref;
      distance = distance >= dmax ? dmax : distance <= dref ? dref : distance;
      if (dref == dmax) return 1 - p->rolloff;
      const double rolloff = p->rolloff >= 1.0 ? 1.0 : p->rolloff <= 0.0 ? 0.0 : p->rolloff;
      return 1.0 - rolloff * (distance - dref) / (dmax - dref);
    }
    case DISTANCE_INVERSE: {
      if (p->ref == 0) return 0;
      distance = distance <= p->ref ? p->ref : distance;
      const double rolloff = p->rolloff <= 0.0 ? 0.0 : p->rolloff;
      return p->ref / (p->ref + rolloff * (distance - p->ref));
    }
    default: {
      if (p->ref == 0) return 0;
      distance = distance <= p->ref ? p->ref : distance;
      const double rolloff = p->rolloff <= 0.0 ? 0.0 : p->rolloff;
      return tsi_fdlibm_pow(distance / p->ref, -rolloff);
    }
  }
}

static double cone_gain(const Panner *p, V3 position, V3 orientation, V3 listener) {
  if ((orientation.x == 0 && orientation.y == 0 && orientation.z == 0) || (p->inner == 360.0 && p->outer == 360.0))
    return 1.0;
  const double angle = (double)v3_angle_degrees(v3_sub(listener, position), orientation);
  const double abs_angle = fabs(angle);
  const double inner = fabs(p->inner) / 2.0;
  const double outer = fabs(p->outer) / 2.0;
  if (abs_angle <= inner) return 1.0;
  if (abs_angle >= outer) return p->outer_gain;
  const double x = (abs_angle - inner) / (outer - inner);
  return (1.0 - x) + p->outer_gain * x;
}

static float distance_cone_gain(const Panner *p, V3 position, V3 orientation, V3 listener) {
  const double distance = (double)v3_length(v3_sub(position, listener));
  return (float)(distance_gain(p, distance) * cone_gain(p, position, orientation, listener));
}

// `EqualPowerPanner::CalculateDesiredGain`.
static void equal_power_gains(double azimuth, int32_t inputs, double *gain_l, double *gain_r) {
  azimuth = azimuth >= 180.0 ? 180.0 : azimuth <= -180.0 ? -180.0 : azimuth;
  if (azimuth < -90.0) azimuth = -180.0 - azimuth;
  else if (azimuth > 90.0) azimuth = 180.0 - azimuth;
  double position;
  if (inputs == 1) position = (azimuth + 90.0) / 180.0;
  else if (azimuth <= 0) position = (azimuth + 90.0) / 90.0;
  else position = azimuth / 90.0;
  *gain_l = ts_math_cos(kPiOverTwoDouble * position);
  *gain_r = ts_math_sin(kPiOverTwoDouble * position);
}

static void equal_power_frame(double azimuth, int32_t inputs, float in_l, float in_r, float *out_l, float *out_r) {
  double gain_l, gain_r;
  equal_power_gains(azimuth, inputs, &gain_l, &gain_r);
  if (inputs == 1) {
    *out_l = (float)((double)in_l * gain_l);
    *out_r = (float)((double)in_l * gain_r);
  } else if (azimuth <= 0) {
    *out_l = (float)((double)in_l + (double)in_r * gain_l);
    *out_r = (float)((double)in_r * gain_r);
  } else {
    *out_l = (float)((double)in_l * gain_l);
    *out_r = (float)((double)in_r + (double)in_l * gain_r);
  }
}

static float param_at(const AudioParam *p, int32_t k) { return p->constant ? p->last : p->values[k]; }

// The HRTF panner where it is the model and its database is built; where it
// is not built yet, the input passed through as `AudioBus::CopyFrom` mixes
// it up to two channels, which is what Chrome plays meanwhile.
static bool hrtf_or_through(Panner *p, AudioNode *node, AudioEngine *e, double azimuth, double elevation,
                            const float *src_l, const float *src_r, int32_t inputs, float *dst_l, float *dst_r) {
  if (p->model != MODEL_HRTF || !p->hrtf) return false;
  const int32_t n = e->quantum;
  if (tsi_audio_hrtf_pan(p->hrtf, e->offline, e->rate, azimuth, elevation, src_l, src_r, dst_l, dst_r, n))
    return true;
  memcpy(dst_l, src_l, (size_t)n * sizeof(float));
  if (inputs > 1 || node->r_interpretation != INTERPRET_DISCRETE) memcpy(dst_r, src_r, (size_t)n * sizeof(float));
  else memset(dst_r, 0, (size_t)n * sizeof(float));
  return true;
}

static void panner_process(AudioNode *node, AudioEngine *e) {
  Panner *p = node->state;
  const AudioBus *in = &node->in_bus[0];
  AudioBus *out = &node->out_bus[0];
  if (!tsi_audio_bus_alloc(e, out, 2)) return;
  const int32_t n = e->quantum;
  const int32_t inputs = in->channels > 1 ? 2 : 1;
  const float *src_l = in->ch[0];
  const float *src_r = inputs > 1 ? in->ch[1] : src_l;
  float *dst_l = out->ch[0];
  float *dst_r = out->ch[1];
  AudioParam *const *pp = node->params;
  AudioParam *const *lp = e->listener->params;
  bool accurate = false, a_rate = false;
  for (int32_t i = 0; i < 6; i++) {
    accurate |= !pp[i]->constant;
    a_rate |= pp[i]->a_rate;
  }
  for (int32_t i = 0; i < 9; i++) {
    accurate |= !lp[i]->constant;
    a_rate |= lp[i]->a_rate;
  }
  if (accurate && a_rate) {
    double first_elevation = 0;
    for (int32_t k = 0; k < n; k++) {
      const V3 position = {param_at(pp[0], k), param_at(pp[1], k), param_at(pp[2], k)};
      const V3 orientation = {param_at(pp[3], k), param_at(pp[4], k), param_at(pp[5], k)};
      const V3 listener = {param_at(lp[0], k), param_at(lp[1], k), param_at(lp[2], k)};
      const V3 forward = {param_at(lp[3], k), param_at(lp[4], k), param_at(lp[5], k)};
      const V3 up = {param_at(lp[6], k), param_at(lp[7], k), param_at(lp[8], k)};
      double elevation;
      p->azimuth[k] = azimuth_of(position, listener, forward, up, &elevation);
      if (k == 0) first_elevation = elevation;
      p->gains[k] = distance_cone_gain(p, position, orientation, listener);
    }
    // Chrome's HRTF panner is k-rate whatever the parameters are: the first
    // frame's position is the quantum's.
    if (!hrtf_or_through(p, node, e, p->azimuth[0], first_elevation, src_l, src_r, inputs, dst_l, dst_r))
      for (int32_t k = 0; k < n; k++) equal_power_frame(p->azimuth[k], inputs, src_l[k], src_r[k], &dst_l[k], &dst_r[k]);
    for (int32_t k = 0; k < n; k++) {
      dst_l[k] = dst_l[k] * p->gains[k];
      dst_r[k] = dst_r[k] * p->gains[k];
    }
    return;
  }
  const V3 position = {pp[0]->last, pp[1]->last, pp[2]->last};
  const V3 orientation = {pp[3]->last, pp[4]->last, pp[5]->last};
  const V3 listener = {lp[0]->last, lp[1]->last, lp[2]->last};
  const V3 forward = {lp[3]->last, lp[4]->last, lp[5]->last};
  const V3 up = {lp[6]->last, lp[7]->last, lp[8]->last};
  double elevation;
  const double azimuth = azimuth_of(position, listener, forward, up, &elevation);
  if (!hrtf_or_through(p, node, e, azimuth, elevation, src_l, src_r, inputs, dst_l, dst_r))
    for (int32_t k = 0; k < n; k++) equal_power_frame(azimuth, inputs, src_l[k], src_r[k], &dst_l[k], &dst_r[k]);
  // `CopyWithGainFrom`, which zeroes for a gain of exactly zero whatever the
  // samples were and leaves them alone for exactly one.
  const float gain = distance_cone_gain(p, position, orientation, listener);
  if (gain == 0) {
    memset(dst_l, 0, (size_t)n * sizeof(float));
    memset(dst_r, 0, (size_t)n * sizeof(float));
  } else if (gain != 1) {
    for (int32_t k = 0; k < n; k++) {
      dst_l[k] = dst_l[k] * gain;
      dst_r[k] = dst_r[k] * gain;
    }
  }
}

// Chrome's `HRTFPanner::TailTime` and `LatencyTime`; the equal-power model
// has neither.
static double panner_tail(AudioNode *node, AudioEngine *e) {
  const Panner *p = node->state;
  if (p->model != MODEL_HRTF || !p->hrtf) return 0;
  const double latency = tsi_audio_hrtf_latency(p->hrtf, e->rate);
  return 0.002 + latency + latency;
}

static void panner_set(AudioNode *node, AudioEngine *e, AudioMsg *m) {
  Panner *p = node->state;
  if (m->op != MSG_SET || m->i0 != SET_PANNER) return;
  switch (m->i1) {
    case PANNER_MODEL: {
      // A model changed is a panner made again, so HRTF starts fresh each
      // time it is chosen, as Chrome's does.
      p->model = (int32_t)m->d0;
      if (m->p1) {
        AudioGarbage *old = m->p2;
        old->ptr = p->hrtf;
        p->hrtf = m->p1;
        tsi_audio_notice(e, &old->notice);
      }
      break;
    }
    case PANNER_DISTANCE_MODEL: p->distance_model = (int32_t)m->d0; break;
    case PANNER_REF: p->ref = m->d0; break;
    case PANNER_MAX: p->max = m->d0; break;
    case PANNER_ROLLOFF: p->rolloff = m->d0; break;
    case PANNER_INNER: p->inner = m->d0; break;
    case PANNER_OUTER: p->outer = m->d0; break;
    case PANNER_OUTER_GAIN: p->outer_gain = m->d0; break;
    default: break;
  }
}

static void panner_free(AudioNode *node) {
  Panner *p = node->state;
  if (!p) return;
  tsi_audio_hrtf_free(p->hrtf);
  free(p->azimuth);
  free(p->gains);
  free(p);
}

static void release_hrtf(void *hrtf) { tsi_audio_hrtf_free(hrtf); }

// One of the panner's settings; choosing HRTF brings a fresh panner with it,
// made here, and starts the database for the context's rate building.
void ts_audio_panner_set(TsAudioValue *value, double field, double v) {
  AudioNode *node = tsi_audio_node_of(value);
  AudioEngine *e = node->engine;
  AudioHrtf *hrtf = NULL;
  if ((int32_t)field == PANNER_MODEL && (int32_t)v == MODEL_HRTF) {
    hrtf = tsi_audio_hrtf_new(e->rate, e->quantum);
    if (!hrtf) tsi_audio_throw("NotSupportedError", "Failed to initialize PannerNode due to insufficient memory.");
  }
  AudioMsg *m = tsi_audio_msg(e, MSG_SET);
  m->p0 = node;
  m->i0 = SET_PANNER;
  m->i1 = (int32_t)field;
  m->d0 = v;
  m->p1 = hrtf;
  m->p2 = hrtf ? tsi_audio_garbage(release_hrtf, NULL) : NULL;
  tsi_audio_send(e, m);
}

// ---- ScriptProcessorNode ----------------------------------------------------------------------------------
//
// Chrome's `ScriptProcessorHandler`: the input copied into one of two
// backing buffers a quantum at a time and the output read out of the other
// buffer of the same pair, and when a buffer fills, the program told, the
// pair swapped. The program's side copies the filled input out and its
// answer in under a lock the render thread only tries, so a quantum that
// meets it held plays silence, as Chrome's does. An offline render waits
// for each answer; a realtime one does not. Chrome renders the node only
// when the destination pulls it, so an unconnected one says nothing.

typedef struct {
  int32_t size;
  int32_t inputs;
  int32_t outputs;
  AudioData *in[2];
  AudioData *out[2];
  atomic_flag lock;
  int32_t at;
  int32_t buffer;
  AudioScriptNotice notices[2];
  pthread_mutex_t wait_lock;
  pthread_cond_t wait_cond;
  bool answered;
} Script;

static bool script_try(Script *s) { return !atomic_flag_test_and_set_explicit(&s->lock, memory_order_acquire); }
static void script_unlock(Script *s) { atomic_flag_clear_explicit(&s->lock, memory_order_release); }

static void script_process(AudioNode *node, AudioEngine *e) {
  Script *s = node->state;
  AudioBus *out = &node->out_bus[0];
  const int32_t n = e->quantum;
  if (!tsi_audio_bus_alloc(e, out, s->outputs)) return;
  if (!node->pulled || !script_try(s)) {
    for (int32_t c = 0; c < s->outputs; c++) memset(out->ch[c], 0, (size_t)n * sizeof(float));
    return;
  }
  const AudioBus *in = &node->in_bus[0];
  const int32_t b = s->buffer;
  for (int32_t c = 0; c < s->inputs && c < in->channels; c++)
    memcpy(s->in[b]->ch[c] + s->at, in->ch[c], (size_t)n * sizeof(float));
  for (int32_t c = 0; c < s->outputs; c++) memcpy(out->ch[c], s->out[b]->ch[c] + s->at, (size_t)n * sizeof(float));
  script_unlock(s);
  s->at = (s->at + n) % s->size;
  if (s->at) return;
  AudioScriptNotice *notice = &s->notices[b];
  if (!atomic_exchange_explicit(&notice->pending, true, memory_order_acq_rel)) {
    if (e->offline) {
      pthread_mutex_lock(&s->wait_lock);
      s->answered = false;
      pthread_mutex_unlock(&s->wait_lock);
    }
    tsi_audio_notice(e, &notice->notice);
    if (e->offline) {
      pthread_mutex_lock(&s->wait_lock);
      while (!s->answered) pthread_cond_wait(&s->wait_cond, &s->wait_lock);
      pthread_mutex_unlock(&s->wait_lock);
    }
  }
  s->buffer = b ^ 1;
}

// Chrome's tail and latency are both infinite: the node runs as long as the
// destination pulls it.
static double script_tail(AudioNode *node, AudioEngine *e) {
  (void)node;
  (void)e;
  return (double)INFINITY;
}

static void script_free(AudioNode *node) {
  Script *s = node->state;
  if (!s) return;
  for (int32_t i = 0; i < 2; i++) {
    tsi_audio_data_release(s->in[i]);
    tsi_audio_data_release(s->out[i]);
  }
  pthread_mutex_destroy(&s->wait_lock);
  pthread_cond_destroy(&s->wait_cond);
  free(s);
}

static Script *script_new(AudioNode *node, AudioEngine *e, int32_t size, int32_t inputs, int32_t outputs) {
  Script *s = zalloc(sizeof *s);
  s->size = size;
  s->inputs = inputs;
  s->outputs = outputs;
  atomic_flag_clear(&s->lock);
  pthread_mutex_init(&s->wait_lock, NULL);
  pthread_cond_init(&s->wait_cond, NULL);
  for (int32_t i = 0; i < 2; i++) {
    s->in[i] = tsi_audio_data_new(inputs > 0 ? inputs : 1, size, e->rate);
    s->out[i] = tsi_audio_data_new(outputs > 0 ? outputs : 1, size, e->rate);
    s->notices[i].notice.kind = NOTICE_SCRIPT;
    s->notices[i].node = node->id;
    s->notices[i].buffer = i;
    atomic_init(&s->notices[i].pending, false);
  }
  return s;
}

static Script *script_of(TsAudioValue *value) { return tsi_audio_node_of(value)->state; }

static void script_lock(Script *s) {
  while (atomic_flag_test_and_set_explicit(&s->lock, memory_order_acquire)) {
  }
}

// Before `audioprocess`: the filled input buffer copied into the one the
// program sees.
void ts_audio_script_begin(TsAudioValue *value, double buffer, TsAudioValue *input) {
  Script *s = script_of(value);
  const int32_t b = (int32_t)buffer & 1;
  script_lock(s);
  if (input && (void *)input != tsi_null && input->type == AUDIO_DATA)
    for (int32_t c = 0; c < s->inputs && c < input->u.data->channels; c++)
      memcpy(input->u.data->ch[c], s->in[b]->ch[c], (size_t)s->size * sizeof(float));
  script_unlock(s);
}

// After it: the program's output copied back to be played, and an offline
// render let go on.
void ts_audio_script_end(TsAudioValue *value, double buffer, TsAudioValue *output) {
  AudioNode *node = tsi_audio_node_of(value);
  Script *s = node->state;
  const int32_t b = (int32_t)buffer & 1;
  script_lock(s);
  if (output && (void *)output != tsi_null && output->type == AUDIO_DATA)
    for (int32_t c = 0; c < s->outputs && c < output->u.data->channels; c++)
      memcpy(s->out[b]->ch[c], output->u.data->ch[c], (size_t)s->size * sizeof(float));
  script_unlock(s);
  if (node->engine->offline) {
    pthread_mutex_lock(&s->wait_lock);
    s->answered = true;
    pthread_cond_signal(&s->wait_cond);
    pthread_mutex_unlock(&s->wait_lock);
  }
}

// ---- the table -------------------------------------------------------------------------------------

static const AudioNodeOps ops_destination = {.process = destination_process};
static const AudioNodeOps ops_listener = {.process = nothing};
static const AudioNodeOps ops_gain = {.process = gain_process, .tail = no_tail};
static const AudioNodeOps ops_constant = {.process = constant_process};
static const AudioNodeOps ops_oscillator = {
    .process = oscillator_process, .set = oscillator_set, .free = oscillator_free};
static const AudioNodeOps ops_buffer_source = {
    .process = buffer_source_process, .set = buffer_source_set, .free = buffer_source_free};
static const AudioNodeOps ops_splitter = {.process = splitter_process, .tail = no_tail};
static const AudioNodeOps ops_merger = {.process = merger_process, .tail = no_tail};
static const AudioNodeOps ops_stereo_panner = {.process = stereo_panner_process, .tail = no_tail};
static const AudioNodeOps ops_delay = {.process = delay_process, .tail = delay_tail, .free = delay_free};
static const AudioNodeOps ops_iir = {.process = iir_process, .tail = iir_tail_time, .free = iir_free};
static const AudioNodeOps ops_biquad = {
    .process = biquad_process, .tail = biquad_tail, .set = biquad_set, .free = biquad_free};
static const AudioNodeOps ops_compressor = {
    .process = compressor_process, .tail = compressor_tail, .free = compressor_free};
static const AudioNodeOps ops_analyser = {
    .process = analyser_process, .tail = analyser_tail, .free = analyser_free};
static const AudioNodeOps ops_convolver = {.process = convolver_node_process,
                                           .tail = convolver_node_tail,
                                           .set = convolver_node_set,
                                           .free = convolver_node_free};
static const AudioNodeOps ops_panner = {
    .process = panner_process, .tail = panner_tail, .set = panner_set, .free = panner_free};
static const AudioNodeOps ops_script = {.process = script_process, .tail = script_tail, .free = script_free};
static const AudioNodeOps ops_shaper = {
    .process = shaper_process, .tail = shaper_tail, .set = shaper_set, .free = shaper_free};

const AudioNodeOps *tsi_audio_worklet_ops;

const AudioNodeOps *tsi_audio_ops(int32_t type) {
  switch (type) {
    case NODE_DESTINATION: return &ops_destination;
    case NODE_LISTENER: return &ops_listener;
    case NODE_GAIN: return &ops_gain;
    case NODE_CONSTANT: return &ops_constant;
    case NODE_OSCILLATOR: return &ops_oscillator;
    case NODE_BUFFER_SOURCE: return &ops_buffer_source;
    case NODE_SPLITTER: return &ops_splitter;
    case NODE_MERGER: return &ops_merger;
    case NODE_STEREO_PANNER: return &ops_stereo_panner;
    case NODE_DELAY: return &ops_delay;
    case NODE_BIQUAD: return &ops_biquad;
    case NODE_IIR: return &ops_iir;
    case NODE_WAVESHAPER: return &ops_shaper;
    case NODE_COMPRESSOR: return &ops_compressor;
    case NODE_ANALYSER: return &ops_analyser;
    case NODE_CONVOLVER: return &ops_convolver;
    case NODE_PANNER: return &ops_panner;
    case NODE_SCRIPT: return &ops_script;
    case NODE_WORKLET: return tsi_audio_worklet_ops;
    default: return NULL;
  }
}

// The state a node of this type starts with, on the control thread, before
// the render thread has seen it.
void tsi_audio_ops_init(AudioNode *node, AudioEngine *e, const double *args) {
  if (!tsi_audio_ops(node->type))
    tsi_audio_throw("NotSupportedError", "this AudioNode is not built yet");
  switch (node->type) {
    case NODE_GAIN:
      node->channel_count = 2;
      node->channel_mode = CHANNEL_MAX;
      break;
    case NODE_WORKLET:
      node->channel_count = 2;
      node->channel_mode = CHANNEL_MAX;
      break;
    case NODE_OSCILLATOR: {
      Oscillator *osc = zalloc(sizeof *osc);
      osc->increments = line_alloc((size_t)e->quantum * sizeof(float));
      osc->detune = line_alloc((size_t)e->quantum * sizeof(float));
      node->state = osc;
      node->out_bus[0].channels = 1;
      break;
    }
    case NODE_CONSTANT:
      node->out_bus[0].channels = 1;
      break;
    case NODE_BUFFER_SOURCE: {
      BufferSource *b = zalloc(sizeof *b);
      b->min_rate = kMaxRate;
      node->state = b;
      node->out_bus[0].channels = 1;
      break;
    }
    case NODE_SPLITTER:
      node->channel_count = node->outputs;
      node->channel_mode = CHANNEL_EXPLICIT;
      node->interpretation = INTERPRET_DISCRETE;
      break;
    case NODE_MERGER:
      node->channel_count = 1;
      node->channel_mode = CHANNEL_EXPLICIT;
      node->out_bus[0].channels = node->inputs;
      break;
    case NODE_STEREO_PANNER:
      node->channel_mode = CHANNEL_CLAMPED_MAX;
      node->out_bus[0].channels = 2;
      break;
    case NODE_DELAY: {
      // The two lines a stereo input needs are made here, on the control
      // thread; a wider input makes the rest where it first arrives.
      Delay *d = zalloc(sizeof *d);
      d->max_time = args[0];
      d->length = e->quantum + (int32_t)tsi_audio_time_frame(args[0], (double)e->rate, 1);
      d->times = line_alloc((size_t)e->quantum * sizeof(float));
      d->temp = line_alloc((size_t)e->quantum * sizeof(float));
      for (int32_t c = 0; c < 2; c++) d->lines[c] = zalloc((size_t)d->length * sizeof(float));
      d->channels = 2;
      node->state = d;
      break;
    }
    case NODE_BIQUAD: {
      Biquad *b = zalloc(sizeof *b);
      coefficients_alloc(&b->c, e->quantum);
      for (int j = 0; j < 4; j++) b->values[j] = line_alloc((size_t)e->quantum * sizeof(float));
      b->channels = 1;
      b->just_reset = true;
      node->state = b;
      break;
    }
    case NODE_ANALYSER:
      node->state = analyser_new(e->quantum);
      break;
    case NODE_SCRIPT:
      node->state = script_new(node, e, (int32_t)args[0], (int32_t)args[1], (int32_t)args[2]);
      // A node with no inputs still has its one input port, read as a
      // channel nobody copies.
      node->channel_count = args[1] > 0 ? (int32_t)args[1] : 1;
      node->channel_mode = CHANNEL_EXPLICIT;
      node->out_bus[0].channels = (int32_t)args[2];
      break;
    case NODE_PANNER: {
      Panner *p = zalloc(sizeof *p);
      p->distance_model = DISTANCE_INVERSE;
      p->ref = 1;
      p->max = 10000;
      p->rolloff = 1;
      p->inner = 360;
      p->outer = 360;
      p->azimuth = zalloc((size_t)e->quantum * sizeof(double));
      p->gains = zalloc((size_t)e->quantum * sizeof(float));
      node->state = p;
      node->channel_mode = CHANNEL_CLAMPED_MAX;
      node->out_bus[0].channels = 2;
      break;
    }
    case NODE_CONVOLVER:
      node->state = zalloc(sizeof(Convolution));
      node->channel_mode = CHANNEL_CLAMPED_MAX;
      node->out_bus[0].channels = 1;
      break;
    case NODE_COMPRESSOR:
      node->state = compressor_new(e->rate);
      node->channel_mode = CHANNEL_CLAMPED_MAX;
      node->out_bus[0].channels = 2;
      break;
    case NODE_WAVESHAPER: {
      pthread_once(&kernels_once, make_kernels);
      Shaper *w = zalloc(sizeof *w);
      w->sub = sub_block(e->quantum);
      w->temp = line_alloc((size_t)(2 * w->sub) * sizeof(float));
      w->temp2 = line_alloc((size_t)(4 * w->sub) * sizeof(float));
      w->channels = 1;
      node->state = w;
      break;
    }
    default: break;
  }
}

// ---- what `lib/@ferrits/audio/` calls ----------------------------------------------------------

// `type`: one of the four shapes, whose tables the context makes once and
// every oscillator on it shares.
void ts_audio_oscillator_type(TsAudioValue *value, double shape) {
  AudioNode *node = tsi_audio_node_of(value);
  AudioEngine *e = node->engine;
  const int32_t s = (int32_t)shape;
  if (s < SHAPE_SINE || s > SHAPE_TRIANGLE) tsi_audio_throw("InvalidStateError", "no such oscillator type");
  if (!e->basic[s]) e->basic[s] = tsi_audio_wave_basic(e->rate, s);
  tsi_audio_wave_retain(e->basic[s]);
  tsi_audio_oscillator_wave(node, e->basic[s]);
}

void ts_audio_oscillator_wave(TsAudioValue *value, TsAudioValue *wave) {
  AudioNode *node = tsi_audio_node_of(value);
  if (!wave || wave->type != AUDIO_WAVE) tsi_throw_named("TypeError", "not a PeriodicWave");
  tsi_audio_wave_retain(wave->u.wave);
  tsi_audio_oscillator_wave(node, wave->u.wave);
}

// The samples an acquired `AudioBuffer` handed over, or none; the node takes
// its own reference.
void ts_audio_source_buffer(TsAudioValue *value, TsAudioValue *data) {
  AudioNode *node = tsi_audio_node_of(value);
  AudioData *d = NULL;
  if (data && (void *)data != tsi_null) {
    if (data->type != AUDIO_DATA) tsi_throw_named("TypeError", "not an AudioBuffer");
    d = data->u.data;
    tsi_audio_data_retain(d);
  }
  tsi_audio_source_buffer(node, d);
}

static void source_field(TsAudioValue *value, int32_t field, double v) {
  AudioNode *node = tsi_audio_node_of(value);
  AudioMsg *m = tsi_audio_msg(node->engine, MSG_SET);
  m->p0 = node;
  m->i0 = field;
  m->d0 = v;
  tsi_audio_send(node->engine, m);
}

void ts_audio_source_loop(TsAudioValue *value, int32_t loop) { source_field(value, SET_LOOP, loop); }
void ts_audio_source_loop_start(TsAudioValue *value, double v) { source_field(value, SET_LOOP_START, v); }
void ts_audio_source_loop_end(TsAudioValue *value, double v) { source_field(value, SET_LOOP_END, v); }

// `curve`: a copy of the samples, which is what Chrome keeps, and whether
// the curve sounds at zero, which is its tail: forever where silence in is
// not silence out. An empty array clears the curve as `null` does.
void ts_audio_shaper_curve(TsAudioValue *value, TsArray *curve) {
  AudioNode *node = tsi_audio_node_of(value);
  AudioEngine *e = node->engine;
  tsi_view_validate(curve);
  const int64_t n = curve->len;
  if (n > INT32_MAX) tsi_audio_throw("NotSupportedError", "The curve length exceeds the maximum supported length");
  float *copy = NULL;
  double tail = 0;
  if (n > 0) {
    copy = malloc((size_t)n * sizeof(float));
    if (!copy) tsi_audio_throw("NotSupportedError", "not enough memory for the curve");
    memcpy(copy, curve->data, (size_t)n * sizeof(float));
    const double at = 0.5 * (double)(n - 1);
    double zero;
    if (at >= (double)(n - 1)) {
      zero = (double)copy[n - 1];
    } else {
      const int64_t i = (int64_t)at;
      const double f = at - (double)i;
      zero = (1.0 - f) * (double)copy[i] + f * (double)copy[i + 1];
    }
    tail = zero == 0 ? 0 : (double)INFINITY;
  }
  AudioGarbage *old = tsi_audio_garbage(free, NULL);
  AudioMsg *m = tsi_audio_msg(e, MSG_SET);
  m->p0 = node;
  m->i0 = SET_CURVE;
  m->p1 = copy;
  m->i1 = (int32_t)n;
  m->d0 = tail;
  m->p2 = old;
  tsi_audio_send(e, m);
}

// `oversample`, as 0, 1 and 2 for "none", "2x" and "4x". The first that
// oversamples brings the resamplers for two channels with it, made here; a
// wider input makes the rest where it first arrives.
void ts_audio_shaper_oversample(TsAudioValue *value, double type) {
  AudioNode *node = tsi_audio_node_of(value);
  AudioEngine *e = node->engine;
  Shaper *w = node->state;
  const int32_t to = (int32_t)type;
  Samplers *first = NULL, *second = NULL;
  if (to != OVERSAMPLE_NONE && !w->made) {
    first = samplers_new(w->sub);
    second = samplers_new(w->sub);
    if (!first || !second) {
      free(first);
      free(second);
      tsi_audio_throw("NotSupportedError", "not enough memory for the oversampling filters");
    }
    w->made = true;
  }
  AudioMsg *m = tsi_audio_msg(e, MSG_SET);
  m->p0 = node;
  m->i0 = SET_OVERSAMPLE;
  m->i1 = to;
  m->p1 = first;
  m->p2 = second;
  tsi_audio_send(e, m);
}

double ts_audio_compressor_reduction(TsAudioValue *value) {
  Compressor *c = tsi_audio_node_of(value)->state;
  return (double)atomic_load_explicit(&c->reduction, memory_order_relaxed);
}
