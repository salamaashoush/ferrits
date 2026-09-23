// `ConvolverNode`: Chrome's `Reverb`, `ReverbConvolver` and their stages.
//
// A response is cut into stages, each convolved on its own and summed into
// one accumulation buffer: the first 64 taps by direct convolution, so the
// convolver adds no latency, and the rest by FFTs of doubling size up to
// 8192. A stage's FFT runs once its half of the block has arrived, which is
// its latency, and the delays either side of it cancel that and stagger the
// stages so no two transform on the same quantum. The structure is Chrome's
// stage for stage; the transforms are PFFFT in its own order, which is
// Chrome's convolution with another FFT's rounding in the tail.

#include "audio.h"

#include "except.h"
#include "vendor/pffft/pffft.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>

#pragma STDC FP_CONTRACT OFF

enum { MIN_FFT = 128, MAX_FFT = 8192, FFT_SIZES = 7 };

typedef struct {
  bool direct;
  int32_t fft;
  // The stage's slice of the response, scaled: its taps where it is direct,
  // its spectrum in PFFFT's own order otherwise.
  float *kernel;
  PFFFT_Setup *setup;
  float *input;
  float *output;
  float *overlap;
  float *spectrum;
  int32_t filled;
  float *history;
  float *temp;
  float *pre;
  int64_t pre_size;
  int64_t pre_len;
  int64_t pre_at;
  int64_t post_len;
  int64_t processed;
  uint32_t read;
} Stage;

typedef struct {
  Stage *stages;
  int32_t nstages;
  float *acc;
  uint32_t acc_len;
  uint32_t read;
} Convolver;

struct AudioReverb {
  int32_t channels;
  int64_t length;
  int32_t slice;
  int32_t nconv;
  Convolver conv[4];
  float *temp[2];
  PFFFT_Setup *setups[FFT_SIZES];
  float *work;
};

static float *floats(int64_t n) {
  float *p = pffft_aligned_malloc((size_t)(n > 0 ? n : 1) * sizeof(float));
  if (p) memset(p, 0, (size_t)(n > 0 ? n : 1) * sizeof(float));
  return p;
}

static int32_t size_index(int32_t fft) {
  int32_t i = 0;
  while ((MIN_FFT << i) < fft) i++;
  return i;
}

// ---- one stage ---------------------------------------------------------------------------------------

static bool stage_init(Stage *st, AudioReverb *r, const float *ir, int64_t offset, int32_t length,
                       int32_t fft, int64_t phase, float scale, bool direct) {
  const int32_t slice = r->slice;
  const int32_t half = fft / 2;
  st->direct = direct;
  st->fft = fft;
  if (!direct) {
    const int32_t k = size_index(fft);
    if (!r->setups[k] && !(r->setups[k] = pffft_new_setup(fft, PFFFT_REAL))) return false;
    st->setup = r->setups[k];
    st->kernel = floats(fft);
    st->input = floats(fft);
    st->output = floats(fft);
    st->overlap = floats(half);
    st->spectrum = floats(fft);
    if (!st->kernel || !st->input || !st->output || !st->overlap || !st->spectrum) return false;
    memcpy(st->kernel, ir + offset, (size_t)length * sizeof(float));
    pffft_transform(st->setup, st->kernel, st->kernel, r->work, PFFFT_FORWARD);
    if (scale != 1)
      for (int32_t i = 0; i < fft; i++) st->kernel[i] *= scale;
  } else {
    st->kernel = floats(half);
    st->history = floats(half - 1 + slice);
    if (!st->kernel || !st->history) return false;
    memcpy(st->kernel, ir, (size_t)length * sizeof(float));
    if (scale != 1)
      for (int32_t i = 0; i < length; i++) st->kernel[i] *= scale;
  }
  st->temp = floats(slice);
  if (!st->temp) return false;
  // The stage at `offset` is delayed by it, less the half block its own FFT
  // already waits, and the delay is split so its FFTs fall on the phase it
  // was given.
  int64_t total = offset;
  if (!direct && total >= half) total -= half;
  const int64_t max_pre = half < total ? half : total;
  st->pre_len = total > 0 ? phase % max_pre : 0;
  if (slice > 0) st->pre_len = st->pre_len / slice * slice;
  if (st->pre_len > total) st->pre_len = 0;
  st->post_len = total - st->pre_len;
  int64_t size = st->pre_len < fft ? fft : st->pre_len;
  if (size < slice) size = slice;
  st->pre_size = size;
  st->pre = floats(size);
  return st->pre != NULL;
}

static void stage_free(Stage *st) {
  pffft_aligned_free(st->kernel);
  pffft_aligned_free(st->input);
  pffft_aligned_free(st->output);
  pffft_aligned_free(st->overlap);
  pffft_aligned_free(st->spectrum);
  pffft_aligned_free(st->history);
  pffft_aligned_free(st->temp);
  pffft_aligned_free(st->pre);
}

// `FFTConvolver::Process`: the input gathered half a block at a time, and
// each full half transformed, multiplied and overlap-added, so what comes
// out is what went in half a block before, convolved.
static void fft_stage(Stage *st, float *work, const float *src, float *dst, int32_t n) {
  const int32_t half = st->fft / 2;
  while (n > 0) {
    const int32_t k = n < half - st->filled ? n : half - st->filled;
    memcpy(st->input + st->filled, src, (size_t)k * sizeof(float));
    memcpy(dst, st->output + st->filled, (size_t)k * sizeof(float));
    src += k;
    dst += k;
    n -= k;
    st->filled += k;
    if (st->filled == half) {
      pffft_transform(st->setup, st->input, st->spectrum, work, PFFFT_FORWARD);
      memset(st->output, 0, (size_t)st->fft * sizeof(float));
      pffft_zconvolve_accumulate(st->setup, st->spectrum, st->kernel, st->output, 1.0f / (float)st->fft);
      pffft_transform(st->setup, st->output, st->output, work, PFFFT_BACKWARD);
      for (int32_t i = 0; i < half; i++) st->output[i] += st->overlap[i];
      memcpy(st->overlap, st->output + half, (size_t)half * sizeof(float));
      st->filled = 0;
    }
  }
}

// `ReverbAccumulationBuffer::Accumulate`: added in `delay` frames ahead of
// the stage's read position, which then moves on by what was added.
static void accumulate(Convolver *cv, const float *src, int32_t n, uint32_t *read, int64_t delay) {
  const uint32_t len = cv->acc_len;
  const uint32_t at = (uint32_t)(((int64_t)*read + delay) % len);
  *read = (uint32_t)(((uint64_t)*read + (uint64_t)n) % len);
  const int32_t first = (int64_t)n < (int64_t)(len - at) ? n : (int32_t)(len - at);
  for (int32_t i = 0; i < first; i++) cv->acc[at + (uint32_t)i] = src[i] + cv->acc[at + (uint32_t)i];
  for (int32_t i = first; i < n; i++) cv->acc[i - first] = src[i] + cv->acc[i - first];
}

static void stage_process(Stage *st, Convolver *cv, AudioReverb *r, const float *src, int32_t n) {
  const float *delayed = src;
  float *slot = NULL;
  float *temp;
  if (st->pre_len > 0) {
    if (st->pre_at + n > st->pre_size) return;
    slot = st->pre + st->pre_at;
    delayed = slot;
    temp = st->temp;
  } else {
    temp = st->pre;
  }
  if (st->processed < st->pre_len) {
    st->read = (uint32_t)(((uint64_t)st->read + (uint64_t)n) % cv->acc_len);
  } else {
    if (st->direct) {
      const int32_t taps = st->fft / 2;
      memcpy(st->history + taps - 1, delayed, (size_t)n * sizeof(float));
      tsi_audio_convolve(st->history, st->kernel, taps, n, temp, 1);
    } else {
      fft_stage(st, r->work, delayed, temp, n);
    }
    accumulate(cv, temp, n, &st->read, st->post_len);
  }
  if (st->pre_len > 0) {
    memcpy(slot, src, (size_t)n * sizeof(float));
    st->pre_at += n;
    if (st->pre_at >= st->pre_len) st->pre_at = 0;
  }
  st->processed += n;
}

// ---- one channel's convolver -------------------------------------------------------------------------

static int32_t stage_count(int64_t length) {
  int64_t offset = 0;
  int32_t fft = MIN_FFT;
  int32_t count = 0;
  while (offset < length) {
    const int64_t size = fft / 2 + offset > length ? length - offset : fft / 2;
    const bool direct = offset == 0;
    offset += size;
    count++;
    if (!direct) fft *= 2;
    if (fft > MAX_FFT) fft = MAX_FFT;
  }
  return count;
}

static bool convolver_init(Convolver *cv, AudioReverb *r, const float *ir, int64_t phase, float scale) {
  const int64_t length = r->length;
  cv->acc_len = (uint32_t)(length + r->slice);
  cv->acc = floats(cv->acc_len);
  cv->nstages = stage_count(length);
  cv->stages = calloc((size_t)(cv->nstages ? cv->nstages : 1), sizeof(Stage));
  if (!cv->acc || !cv->stages) return false;
  int64_t offset = 0;
  int32_t fft = MIN_FFT;
  for (int32_t i = 0; offset < length; i++) {
    int64_t size = fft / 2;
    if (size + offset > length) size = length - offset;
    const bool direct = offset == 0;
    if (!stage_init(&cv->stages[i], r, ir, offset, (int32_t)size, fft, phase + (int64_t)i * r->slice, scale,
                    direct))
      return false;
    offset += size;
    if (!direct) fft *= 2;
    if (fft > MAX_FFT) fft = MAX_FFT;
  }
  return true;
}

static void convolver_process(Convolver *cv, AudioReverb *r, const float *src, float *dst, int32_t n) {
  for (int32_t s = 0; s < cv->nstages; s++) stage_process(&cv->stages[s], cv, r, src, n);
  const uint32_t len = cv->acc_len;
  const int32_t first = (int64_t)n < (int64_t)(len - cv->read) ? n : (int32_t)(len - cv->read);
  memcpy(dst, cv->acc + cv->read, (size_t)first * sizeof(float));
  memset(cv->acc + cv->read, 0, (size_t)first * sizeof(float));
  if (first < n) {
    memcpy(dst + first, cv->acc, (size_t)(n - first) * sizeof(float));
    memset(cv->acc, 0, (size_t)(n - first) * sizeof(float));
  }
  cv->read = (uint32_t)(((uint64_t)cv->read + (uint64_t)n) % len);
}

static void convolver_free(Convolver *cv) {
  for (int32_t s = 0; s < cv->nstages && cv->stages; s++) stage_free(&cv->stages[s]);
  free(cv->stages);
  pffft_aligned_free(cv->acc);
}

// ---- the reverb --------------------------------------------------------------------------------------

// `vector_math::Vsvesq` as Chrome's x86 build runs it over an aligned
// channel: eight running sums of squares, added up in lane order, then four
// for what is left past a multiple of eight, then one at a time. A float sum
// of thousands of squares taken in another order is another last few bits,
// and the scale they make multiplies every sample the convolver writes.
static float sum_of_squares(const float *x, int64_t n) {
  float sum = 0;
  int64_t i = 0;
  if (n >= 8) {
    float lanes[8] = {0};
    const int64_t end = n & ~(int64_t)7;
    for (; i < end; i += 8)
      for (int j = 0; j < 8; j++) lanes[j] = lanes[j] + x[i + j] * x[i + j];
    for (int j = 0; j < 8; j++) sum += lanes[j];
  }
  if (n >= 4 && n - i >= 4) {
    float lanes[4] = {0};
    const int64_t end = i + ((n - i) & ~(int64_t)3);
    for (; i < end; i += 4)
      for (int j = 0; j < 4; j++) lanes[j] = lanes[j] + x[i + j] * x[i + j];
    for (int j = 0; j < 4; j++) sum += lanes[j];
  }
  for (; i < n; i++) sum += x[i] * x[i];
  return sum;
}

// Chrome's `CalculateNormalizationScale`: the response's RMS power brought to
// a level calibrated by ear at 44.1 kHz, halved for a true-stereo response.
static float normalization(const float *const *channels, int32_t n, int64_t length, float rate) {
  float power = 0;
  for (int32_t c = 0; c < n; c++) power += sum_of_squares(channels[c], length);
  power = sqrtf(power / (float)((uint32_t)n * (uint32_t)length));
  const float min_power = 0.000125f;
  if (!isfinite(power) || power < min_power) power = min_power;
  float scale = 1 / power;
  scale *= (float)tsi_fdlibm_pow(10, (double)(-58.0f * 0.05f));
  if (rate != 0) scale *= 44100.0f / rate;
  if (n == 4) scale *= 0.5f;
  return scale;
}

void tsi_audio_reverb_free(AudioReverb *r) {
  if (!r) return;
  for (int32_t i = 0; i < r->nconv; i++) convolver_free(&r->conv[i]);
  pffft_aligned_free(r->temp[0]);
  pffft_aligned_free(r->temp[1]);
  for (int32_t k = 0; k < FFT_SIZES; k++)
    if (r->setups[k]) pffft_destroy_setup(r->setups[k]);
  pffft_aligned_free(r->work);
  free(r);
}

// Made on the control thread, where Chrome makes it: the stages' spectra
// are the expensive part and the render thread only runs them.
AudioReverb *tsi_audio_reverb_new(const float *const *channels, int32_t n, int64_t length, float rate,
                                  int32_t slice, bool normalize) {
  AudioReverb *r = calloc(1, sizeof *r);
  if (!r) return NULL;
  r->channels = n;
  r->length = length;
  r->slice = slice;
  r->work = floats(MAX_FFT);
  if (!r->work) {
    tsi_audio_reverb_free(r);
    return NULL;
  }
  const float scale = normalize ? normalization(channels, n, length, rate) : 1;
  r->nconv = n > 2 ? n : 2;
  int64_t phase = 0;
  for (int32_t i = 0; i < r->nconv; i++) {
    if (!convolver_init(&r->conv[i], r, channels[i < n - 1 ? i : n - 1], phase, scale)) {
      r->nconv = i + 1;
      tsi_audio_reverb_free(r);
      return NULL;
    }
    phase += slice;
  }
  if (n == 4 && (!(r->temp[0] = floats(slice)) || !(r->temp[1] = floats(slice)))) {
    tsi_audio_reverb_free(r);
    return NULL;
  }
  return r;
}

int32_t tsi_audio_reverb_channels(const AudioReverb *r) { return r->channels; }
int64_t tsi_audio_reverb_length(const AudioReverb *r) { return r->length; }

// `Reverb::Process`, over the six ways one or two input channels meet a
// response of one, two or four and leave as one channel or two.
void tsi_audio_reverb_process(AudioReverb *r, const AudioBus *in, AudioBus *out, int32_t n) {
  const int32_t ins = in->channels;
  const int32_t outs = out->channels;
  const int32_t resp = r->channels;
  if (outs > 2) {
    for (int32_t c = 0; c < outs; c++) memset(out->ch[c], 0, (size_t)n * sizeof(float));
    return;
  }
  const float *l = in->ch[0];
  if (ins == 2 && (resp == 1 || resp == 2) && outs == 2) {
    convolver_process(&r->conv[0], r, l, out->ch[0], n);
    convolver_process(&r->conv[1], r, in->ch[1], out->ch[1], n);
  } else if (ins == 1 && outs == 2 && resp == 2) {
    convolver_process(&r->conv[0], r, l, out->ch[0], n);
    convolver_process(&r->conv[1], r, l, out->ch[1], n);
  } else if (ins == 1 && resp == 1) {
    convolver_process(&r->conv[0], r, l, out->ch[0], n);
  } else if (resp == 4 && outs == 2 && (ins == 1 || ins == 2)) {
    const float *right = ins == 2 ? in->ch[1] : l;
    convolver_process(&r->conv[0], r, l, out->ch[0], n);
    convolver_process(&r->conv[1], r, l, out->ch[1], n);
    convolver_process(&r->conv[2], r, right, r->temp[0], n);
    convolver_process(&r->conv[3], r, right, r->temp[1], n);
    for (int32_t c = 0; c < 2; c++)
      for (int32_t i = 0; i < n; i++) out->ch[c][i] = r->temp[c][i] + out->ch[c][i];
  } else {
    for (int32_t c = 0; c < outs; c++) memset(out->ch[c], 0, (size_t)n * sizeof(float));
  }
}
