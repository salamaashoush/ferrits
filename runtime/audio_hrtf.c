// `PannerNode`'s HRTF model: Chrome's `HRTFDatabase`, `HRTFElevation`,
// `HRTFKernel` and `HRTFPanner`.
//
// The database is IRCAM's composite subject, the 240 measured responses
// Chrome carries as `Composite.flac`, read through the same decoder and
// resampler `decodeAudioData` uses. Each response becomes a kernel with its
// average group delay taken out and kept as a delay, and the azimuths
// between the measured ones are made by blending two kernels' spectra, in
// decibels and in unwrapped phase, eight to each fifteen degrees. Building
// it takes a thread a noticeable while, so it is built once per sample rate
// on a thread of its own, as Chrome builds it: a realtime context passes its
// input through until the database is there, and an offline one waits.
//
// The panner runs the input through two delay lines for the interaural
// delay and then through a convolver per ear, and moving between two
// positions crossfades a second pair of convolvers over about 45 ms. The
// transforms are PFFFT where Chrome's are rustfft.

#include "audio.h"

#include "vendor/pffft/pffft.h"

#include <math.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>

#pragma STDC FP_CONTRACT OFF

static const unsigned char composite[] = {
#embed "vendor/chromium/Composite.flac"
};

enum {
  RAW_AZIMUTHS = 24,
  AZIMUTH_STEPS = 8,
  AZIMUTHS = RAW_AZIMUTHS * AZIMUTH_STEPS,
  ELEVATIONS = 10,
  RESPONSE_FRAMES = 256,
  RESPONSES = 240,
};

static const int32_t elevation_table[ELEVATIONS] = {0, 15, 30, 45, 60, 75, 90, 315, 330, 345};
static const int32_t max_elevations[RAW_AZIMUTHS] = {90, 45, 60, 45, 75, 45, 60, 45, 75, 45, 60, 45,
                                                      75, 45, 60, 45, 75, 45, 60, 45, 75, 45, 60, 45};
static const double kTwoPi = 6.283185307179586476925286766559;
static const double kPi = 3.14159265358979323846;

// ---- one real FFT, in the packed layout Chrome's `FFTFrame` keeps ----------------------------------
//
// `[DC, Nyquist, re1, im1, re2, im2, ...]`, which is PFFFT's ordered output
// and the pairs Chrome's `real_data_` and `imag_data_` hold. Forward is
// unscaled and inverse scales by 1/N, as Chrome's round trip is the
// identity. Below 32 points PFFFT has no real transform, and a direct sum in
// double stands in.

typedef struct {
  int32_t n;
  PFFFT_Setup *setup;
  float *work;
} Fft;

static bool fft_init(Fft *f, int32_t n) {
  f->n = n;
  f->setup = NULL;
  f->work = pffft_aligned_malloc((size_t)n * sizeof(float));
  if (!f->work) return false;
  if (n >= 32 && !(f->setup = pffft_new_setup(n, PFFFT_REAL))) return false;
  return true;
}

static void fft_free(Fft *f) {
  if (f->setup) pffft_destroy_setup(f->setup);
  pffft_aligned_free(f->work);
}

static void dft_small(int32_t n, const float *in, float *out, bool forward) {
  double re[32], im[32];
  if (forward) {
    for (int32_t k = 0; k <= n / 2; k++) {
      re[k] = im[k] = 0;
      for (int32_t t = 0; t < n; t++) {
        const double a = -kTwoPi * (double)k * (double)t / (double)n;
        re[k] += (double)in[t] * cos(a);
        im[k] += (double)in[t] * sin(a);
      }
    }
    out[0] = (float)re[0];
    out[1] = (float)re[n / 2];
    for (int32_t k = 1; k < n / 2; k++) {
      out[2 * k] = (float)re[k];
      out[2 * k + 1] = (float)im[k];
    }
    return;
  }
  for (int32_t t = 0; t < n; t++) {
    double v = (double)in[0] + (double)in[1] * ((t & 1) ? -1.0 : 1.0);
    for (int32_t k = 1; k < n / 2; k++) {
      const double a = kTwoPi * (double)k * (double)t / (double)n;
      v += 2 * ((double)in[2 * k] * cos(a) - (double)in[2 * k + 1] * sin(a));
    }
    re[t] = v;
  }
  for (int32_t t = 0; t < n; t++) out[t] = (float)re[t];
}

static void fft_forward(Fft *f, const float *in, float *out) {
  if (f->setup) pffft_transform_ordered(f->setup, in, out, f->work, PFFFT_FORWARD);
  else dft_small(f->n, in, out, true);
}

static void fft_inverse(Fft *f, const float *in, float *out) {
  if (f->setup) pffft_transform_ordered(f->setup, in, out, f->work, PFFFT_BACKWARD);
  else dft_small(f->n, in, out, false);
  const float scale = 1.0f / (float)f->n;
  for (int32_t i = 0; i < f->n; i++) out[i] *= scale;
}

// ---- FFTFrame's analysis --------------------------------------------------------------------------

static double bin_mag(float re, float im) { return hypot((double)re, (double)im); }
static double bin_arg(float re, float im) { return atan2((double)im, (double)re); }

// `FFTFrame::AddConstantGroupDelay`, every bin but the packed first.
static void add_group_delay(float *p, int32_t n, double frames) {
  const double sample_phase_delay = kTwoPi / (double)n;
  const double phase_adj = -frames * sample_phase_delay;
  for (int32_t i = 1; i < n / 2; i++) {
    const double mag = bin_mag(p[2 * i], p[2 * i + 1]);
    double phase = bin_arg(p[2 * i], p[2 * i + 1]);
    phase += (double)i * phase_adj;
    p[2 * i] = (float)(mag * cos(phase));
    p[2 * i + 1] = (float)(mag * sin(phase));
  }
}

// `FFTFrame::ExtractAverageGroupDelay`: the magnitude-weighted mean phase
// step, less twenty frames of headroom, taken out of the frame and answered.
// The packed first entry is walked as a bin of its own, as Chrome walks it.
static double extract_group_delay(float *p, int32_t n) {
  double ave_sum = 0, weight_sum = 0, last_phase = 0;
  const double sample_phase_delay = kTwoPi / (double)n;
  for (int32_t i = 0; i < n / 2; i++) {
    const float re = p[2 * i], im = p[2 * i + 1];
    const double mag = bin_mag(re, im);
    const double phase = bin_arg(re, im);
    double delta = phase - last_phase;
    last_phase = phase;
    if (delta < -kPi) delta += kTwoPi;
    if (delta > kPi) delta -= kTwoPi;
    ave_sum += mag * delta;
    weight_sum += mag;
  }
  const double ave = ave_sum / weight_sum;
  double delay = -ave / sample_phase_delay;
  if (delay > 20.0) delay -= 20.0;
  add_group_delay(p, n, -delay);
  p[0] = 0.0f;
  return delay;
}

// `FFTFrame::InterpolateFrequencyComponents`: magnitudes blended in
// decibels, leaning toward the louder of two where one is a deep notch, and
// phase blended as unwrapped steps from bin to bin.
static void interpolate_frame(const float *a, const float *b, float *out, int32_t n, double x) {
  const double s1base = 1.0 - x, s2base = x;
  double phase_accum = 0, last_phase1 = 0, last_phase2 = 0;
  out[0] = (float)(s1base * (double)a[0] + s2base * (double)b[0]);
  out[1] = (float)(s1base * (double)a[1] + s2base * (double)b[1]);
  for (int32_t i = 1; i < n / 2; i++) {
    const double mag1 = bin_mag(a[2 * i], a[2 * i + 1]);
    const double mag2 = bin_mag(b[2 * i], b[2 * i + 1]);
    const double db1 = 20.0 * ts_math_log10(mag1);
    const double db2 = 20.0 * ts_math_log10(mag2);
    double s1 = s1base, s2 = s2base;
    const double diff = db1 - db2;
    const double threshold = i > 16 ? 5.0 : 2.0;
    if (diff < -threshold && db1 < 0.0) {
      s1 = tsi_fdlibm_pow(s1, 0.75);
      s2 = 1.0 - s1;
    } else if (diff > threshold && db2 < 0.0) {
      s2 = tsi_fdlibm_pow(s2, 0.75);
      s1 = 1.0 - s2;
    }
    const double db = s1 * db1 + s2 * db2;
    const double mag = tsi_fdlibm_pow(10.0, 0.05 * db);
    const double phase1 = bin_arg(a[2 * i], a[2 * i + 1]);
    const double phase2 = bin_arg(b[2 * i], b[2 * i + 1]);
    double d1 = phase1 - last_phase1;
    double d2 = phase2 - last_phase2;
    last_phase1 = phase1;
    last_phase2 = phase2;
    if (d1 > kPi) d1 -= kTwoPi;
    if (d1 < -kPi) d1 += kTwoPi;
    if (d2 > kPi) d2 -= kTwoPi;
    if (d2 < -kPi) d2 += kTwoPi;
    double blend;
    if (d1 - d2 > kPi) blend = s1 * d1 + s2 * (kTwoPi + d2);
    else if (d2 - d1 > kPi) blend = s1 * (kTwoPi + d1) + s2 * d2;
    else blend = s1 * d1 + s2 * d2;
    phase_accum += blend;
    if (phase_accum > kPi) phase_accum -= kTwoPi;
    if (phase_accum < -kPi) phase_accum += kTwoPi;
    out[2 * i] = (float)(mag * cos(phase_accum));
    out[2 * i + 1] = (float)(mag * sin(phase_accum));
  }
}

// ---- the database -----------------------------------------------------------------------------------

typedef struct {
  float *spectrum;
  float delay;
} Kernel;

typedef struct HrtfDatabase {
  float rate;
  int32_t fft;
  float *storage;
  Kernel kernels[ELEVATIONS][AZIMUTHS][2];
  _Atomic int32_t state;
  pthread_mutex_t lock;
  pthread_cond_t cond;
  struct HrtfDatabase *next;
} HrtfDatabase;

enum { DB_BUILDING = 0, DB_READY = 1, DB_FAILED = -1 };

static pthread_mutex_t databases_lock = PTHREAD_MUTEX_INITIALIZER;
static HrtfDatabase *databases;

// `HRTFPanner::FftSizeForSampleRate`.
static int32_t fft_size_for(float rate) {
  const double ratio = (double)(rate / 44100);
  const double resampled = RESPONSE_FRAMES * ratio;
  const int32_t analysis = 1 << (unsigned)log2(resampled);
  return 2 * (analysis < 2 ? 2 : analysis);
}

typedef struct {
  HrtfDatabase *db;
  Fft analysis;
  Fft full;
  float *buffer;
  float *channel;
  const AudioData *responses;
} Build;

// `HRTFKernel`'s constructor over one ear of one measured response.
static bool make_kernel(Build *b, const float *response, Kernel *k) {
  HrtfDatabase *db = b->db;
  const int32_t fft = db->fft;
  const int32_t half = fft / 2;
  int64_t length = RESPONSE_FRAMES;
  float *channel = b->channel;
  if (db->rate == 44100.0f) {
    memcpy(channel, response, RESPONSE_FRAMES * sizeof(float));
  } else {
    const double ratio = 44100.0 / (double)db->rate;
    length = (int64_t)(int32_t)((double)RESPONSE_FRAMES / ratio);
    tsi_audio_resample(response, RESPONSE_FRAMES, ratio, channel, length);
  }
  if (2 * length < fft) {
    memset(channel + length, 0, (size_t)(half - length) * sizeof(float));
    length = half;
  }
  float *frame = b->buffer;
  fft_forward(&b->analysis, channel, frame);
  const double delay = extract_group_delay(frame, half);
  fft_inverse(&b->analysis, frame, channel);
  k->delay = (float)delay;
  const int32_t truncated = length < half ? (int32_t)length : half;
  const uint32_t fade = (uint32_t)(db->rate / 4410);
  for (int32_t i = truncated - (int32_t)fade; i < truncated; i++) {
    const float x = 1.0f - (float)(uint32_t)(i - (truncated - (int32_t)fade)) / (float)fade;
    channel[i] *= x;
  }
  memset(frame, 0, (size_t)fft * sizeof(float));
  memcpy(frame, channel, (size_t)truncated * sizeof(float));
  fft_forward(&b->full, frame, k->spectrum);
  return true;
}

// `HRTFKernel::CreateInterpolatedKernel` and `FFTFrame::CreateInterpolatedFrame`:
// the blended spectrum taken back to time, its second half cleared so the
// convolution does not wrap, and transformed again.
static void interpolate_kernel(Build *b, const Kernel *k1, const Kernel *k2, float x, Kernel *out) {
  const int32_t fft = b->db->fft;
  x = x < 0.0f ? 0.0f : x > 1.0f ? 1.0f : x;
  out->delay = (1 - x) * k1->delay + x * k2->delay;
  interpolate_frame(k1->spectrum, k2->spectrum, out->spectrum, fft, (double)x);
  fft_inverse(&b->full, out->spectrum, b->buffer);
  memset(b->buffer + fft / 2, 0, (size_t)(fft / 2) * sizeof(float));
  fft_forward(&b->full, b->buffer, out->spectrum);
}

static bool build_database(HrtfDatabase *db) {
  AudioData *all = tsi_audio_decode_memory(composite, sizeof composite, 44100.0f);
  if (!all || all->channels != 2 || all->length != (int64_t)RESPONSES * RESPONSE_FRAMES) {
    tsi_audio_data_release(all);
    return false;
  }
  Build b = {.db = db, .responses = all};
  const int32_t fft = db->fft;
  const size_t per = (size_t)fft;
  db->storage = pffft_aligned_malloc((size_t)ELEVATIONS * AZIMUTHS * 2 * per * sizeof(float));
  b.buffer = pffft_aligned_malloc(per * 2 * sizeof(float));
  b.channel = pffft_aligned_malloc(((size_t)RESPONSE_FRAMES * 4 + per) * sizeof(float));
  bool ok = db->storage && b.buffer && b.channel && fft_init(&b.analysis, fft / 2) && fft_init(&b.full, fft);
  for (int32_t e = 0; ok && e < ELEVATIONS; e++)
    for (int32_t a = 0; a < AZIMUTHS; a++)
      for (int32_t ear = 0; ear < 2; ear++)
        db->kernels[e][a][ear].spectrum = db->storage + (((size_t)e * AZIMUTHS + (size_t)a) * 2 + (size_t)ear) * per;
  // `HRTFElevation::CreateForSubject` for each elevation from -45 to 90.
  for (int32_t e = 0; ok && e < ELEVATIONS; e++) {
    const int32_t elevation = -45 + 15 * e;
    for (int32_t raw = 0; ok && raw < RAW_AZIMUTHS; raw++) {
      const int32_t actual = elevation < max_elevations[raw] ? elevation : max_elevations[raw];
      const int32_t positive = actual < 0 ? actual + 360 : actual;
      int32_t index = 0;
      while (index < ELEVATIONS && elevation_table[index] != positive) index++;
      const int32_t response = raw * ELEVATIONS + index;
      for (int32_t ear = 0; ear < 2 && ok; ear++)
        ok = make_kernel(&b, all->ch[ear] + (size_t)response * RESPONSE_FRAMES,
                         &db->kernels[e][raw * AZIMUTH_STEPS][ear]);
    }
    for (int32_t i = 0; ok && i < AZIMUTHS; i += AZIMUTH_STEPS) {
      const int32_t j = (i + AZIMUTH_STEPS) % AZIMUTHS;
      for (int32_t step = 1; step < AZIMUTH_STEPS; step++) {
        const float x = (float)step / (float)AZIMUTH_STEPS;
        for (int32_t ear = 0; ear < 2; ear++)
          interpolate_kernel(&b, &db->kernels[e][i][ear], &db->kernels[e][j][ear], x, &db->kernels[e][i + step][ear]);
      }
    }
  }
  fft_free(&b.analysis);
  fft_free(&b.full);
  pffft_aligned_free(b.buffer);
  pffft_aligned_free(b.channel);
  tsi_audio_data_release(all);
  return ok;
}

static void *loader(void *arg) {
  HrtfDatabase *db = arg;
  const bool ok = build_database(db);
  pthread_mutex_lock(&db->lock);
  atomic_store_explicit(&db->state, ok ? DB_READY : DB_FAILED, memory_order_release);
  pthread_cond_broadcast(&db->cond);
  pthread_mutex_unlock(&db->lock);
  return NULL;
}

// The database for `rate`, started building on a thread of its own the first
// time any context at that rate asks, and shared by every one after.
HrtfDatabase *tsi_audio_hrtf_database(float rate) {
  pthread_mutex_lock(&databases_lock);
  HrtfDatabase *db = databases;
  while (db && db->rate != rate) db = db->next;
  if (!db && (db = calloc(1, sizeof *db))) {
    db->rate = rate;
    db->fft = fft_size_for(rate);
    atomic_init(&db->state, DB_BUILDING);
    pthread_mutex_init(&db->lock, NULL);
    pthread_cond_init(&db->cond, NULL);
    pthread_t thread;
    tsi_threads_will_start();
    if (pthread_create(&thread, NULL, loader, db) == 0) {
      pthread_detach(thread);
      db->next = databases;
      databases = db;
    } else {
      free(db);
      db = NULL;
    }
  }
  pthread_mutex_unlock(&databases_lock);
  return db;
}

// Ready, or NULL where it is still being built and `wait` is false.
static const HrtfDatabase *database_ready(HrtfDatabase *db, bool wait) {
  if (!db) return NULL;
  int32_t state = atomic_load_explicit(&db->state, memory_order_acquire);
  if (state == DB_BUILDING && wait) {
    pthread_mutex_lock(&db->lock);
    while ((state = atomic_load_explicit(&db->state, memory_order_acquire)) == DB_BUILDING)
      pthread_cond_wait(&db->cond, &db->lock);
    pthread_mutex_unlock(&db->lock);
  }
  return state == DB_READY ? db : NULL;
}

// ---- the panner -------------------------------------------------------------------------------------

typedef struct {
  float *input;
  float *output;
  float *overlap;
  float *product;
  int32_t filled;
} Convolver;

typedef struct {
  float *line;
  int32_t length;
  int32_t write;
  float *temp;
} DelayLine;

struct AudioHrtf {
  HrtfDatabase *db;
  int32_t fft;
  int32_t quantum;
  Fft transform;
  Convolver conv[4];
  DelayLine delay[2];
  float *temp[4];
  int32_t azimuth1, azimuth2;
  double elevation1, elevation2;
  float crossfade_x;
  float crossfade_incr;
  bool second;
};

enum { UNSET_AZIMUTH = -1 };

void tsi_audio_hrtf_free(AudioHrtf *h) {
  if (!h) return;
  fft_free(&h->transform);
  for (int32_t i = 0; i < 4; i++) {
    pffft_aligned_free(h->conv[i].input);
    pffft_aligned_free(h->conv[i].output);
    pffft_aligned_free(h->conv[i].overlap);
    pffft_aligned_free(h->conv[i].product);
    pffft_aligned_free(h->temp[i]);
  }
  for (int32_t i = 0; i < 2; i++) {
    free(h->delay[i].line);
    free(h->delay[i].temp);
  }
  free(h);
}

static float *zeros(size_t n) {
  float *p = pffft_aligned_malloc((n ? n : 1) * sizeof(float));
  if (p) memset(p, 0, (n ? n : 1) * sizeof(float));
  return p;
}

// A panner for a context at `rate`, made on the control thread, with the
// database building if it is not already.
AudioHrtf *tsi_audio_hrtf_new(float rate, int32_t quantum) {
  AudioHrtf *h = calloc(1, sizeof *h);
  if (!h) return NULL;
  h->db = tsi_audio_hrtf_database(rate);
  h->fft = fft_size_for(rate);
  h->quantum = quantum;
  h->azimuth1 = h->azimuth2 = UNSET_AZIMUTH;
  bool ok = h->db && fft_init(&h->transform, h->fft);
  const size_t fft = (size_t)h->fft;
  for (int32_t i = 0; ok && i < 4; i++) {
    Convolver *c = &h->conv[i];
    ok = (c->input = zeros(fft)) && (c->output = zeros(fft)) && (c->overlap = zeros(fft / 2)) &&
         (c->product = zeros(fft)) && (h->temp[i] = zeros((size_t)quantum));
  }
  // A 2 ms line and a quantum past it, `Delay::BufferLengthForDelay`.
  const int32_t length = quantum + (int32_t)tsi_audio_time_frame(0.002, (double)rate, 1);
  for (int32_t i = 0; ok && i < 2; i++) {
    h->delay[i].length = length;
    ok = (h->delay[i].line = calloc((size_t)length, sizeof(float))) &&
         (h->delay[i].temp = calloc((size_t)quantum, sizeof(float)));
  }
  if (!ok) {
    tsi_audio_hrtf_free(h);
    return NULL;
  }
  return h;
}

double tsi_audio_hrtf_latency(const AudioHrtf *h, float rate) { return (double)(h->fft / 2) / (double)rate; }

// `Delay::ProcessKRate` at a delay given in frames, which Chrome turns into
// seconds and back.
static void delay_process(DelayLine *d, const float *src, float *dst, int32_t n, double frames, float rate) {
  double time = frames / (double)rate;
  time = time < 0 ? 0 : time > 0.002 ? 0.002 : time;
  const double delay_frames = time * (double)rate;
  const int32_t length = d->length;
  int32_t w = d->write;
  double position = (double)w + (double)length - delay_frames;
  if (position >= length) position -= length;
  const int32_t r1 = (int32_t)position;
  const float f = (float)(position - r1);
  const int32_t room = length - w;
  memcpy(d->line + w, src, (size_t)(n < room ? n : room) * sizeof(float));
  if (n > room) memcpy(d->line, src + room, (size_t)(n - room) * sizeof(float));
  w += n;
  if (w >= length) w -= length;
  d->write = w;
  int32_t remainder = length - r1;
  int32_t first = n < remainder ? n : remainder;
  memcpy(dst, d->line + r1, (size_t)first * sizeof(float));
  if (n > remainder) memcpy(dst + remainder, d->line, (size_t)(n - remainder) * sizeof(float));
  if (f != 0) {
    const int32_t r2 = (r1 + 1) % length;
    remainder = length - r2;
    first = n < remainder ? n : remainder;
    memcpy(d->temp, d->line + r2, (size_t)first * sizeof(float));
    if (n > remainder) memcpy(d->temp + remainder, d->line, (size_t)(n - remainder) * sizeof(float));
    for (int32_t i = 0; i < n; i++) d->temp[i] -= dst[i];
    for (int32_t i = 0; i < n; i++) dst[i] += d->temp[i] * f;
  }
}

// `FFTConvolver::Process` with the kernel the call names.
static void convolve(AudioHrtf *h, Convolver *c, const float *kernel, const float *src, float *dst, int32_t n) {
  const int32_t fft = h->fft, half = fft / 2;
  while (n > 0) {
    const int32_t k = n < half - c->filled ? n : half - c->filled;
    memcpy(c->input + c->filled, src, (size_t)k * sizeof(float));
    memcpy(dst, c->output + c->filled, (size_t)k * sizeof(float));
    src += k;
    dst += k;
    n -= k;
    c->filled += k;
    if (c->filled == half) {
      float *p = c->product;
      fft_forward(&h->transform, c->input, p);
      const float dc = p[0] * kernel[0], nyquist = p[1] * kernel[1];
      for (int32_t i = 2; i < fft; i += 2) {
        const float re = p[i] * kernel[i] - p[i + 1] * kernel[i + 1];
        const float im = p[i] * kernel[i + 1] + p[i + 1] * kernel[i];
        p[i] = re;
        p[i + 1] = im;
      }
      p[0] = dc;
      p[1] = nyquist;
      fft_inverse(&h->transform, p, c->output);
      for (int32_t i = 0; i < half; i++) c->output[i] += c->overlap[i];
      memcpy(c->overlap, c->output + half, (size_t)half * sizeof(float));
      c->filled = 0;
    }
  }
}

static const Kernel *kernels_at(const HrtfDatabase *db, double blend, int32_t azimuth, double elevation,
                                double *delay_l, double *delay_r) {
  elevation = elevation >= 90 ? 90 : elevation <= -45 ? -45 : elevation;
  int32_t e = (int32_t)(1 * (elevation - -45) / 15);
  if (e > ELEVATIONS - 1) e = ELEVATIONS - 1;
  const Kernel *pair = db->kernels[e][azimuth];
  const Kernel *next = db->kernels[e][(azimuth + 1) % AZIMUTHS];
  *delay_l = (1.0 - blend) * (double)pair[0].delay + blend * (double)next[0].delay;
  *delay_r = (1.0 - blend) * (double)pair[1].delay + blend * (double)next[1].delay;
  return pair;
}

// `HRTFPanner::Pan`. Answers false where the database is not built yet and
// the caller is to pass the input through, which is what Chrome does.
bool tsi_audio_hrtf_pan(AudioHrtf *h, bool offline, float rate, double desired_azimuth, double elevation,
                        const float *src_l, const float *src_r, float *dst_l, float *dst_r, int32_t frames) {
  const HrtfDatabase *db = database_ready(h->db, offline);
  if (!db) return false;
  double azimuth = -desired_azimuth;
  if (azimuth < 0) azimuth += 360.0;
  const double between = 360.0 / AZIMUTHS;
  const double index_float = azimuth / between;
  int32_t desired = (int32_t)index_float;
  const double blend = index_float - (double)desired;
  desired = desired < 0 ? 0 : desired > AZIMUTHS - 1 ? AZIMUTHS - 1 : desired;
  if (h->azimuth1 == UNSET_AZIMUTH) {
    h->azimuth1 = desired;
    h->elevation1 = elevation;
  }
  if (h->azimuth2 == UNSET_AZIMUTH) {
    h->azimuth2 = desired;
    h->elevation2 = elevation;
  }
  const double fade_frames = rate <= 48000 ? 2048 : 4096;
  if (h->crossfade_x == 0 && !h->second && (desired != h->azimuth1 || elevation != h->elevation1)) {
    h->crossfade_incr = (float)(1 / fade_frames);
    h->azimuth2 = desired;
    h->elevation2 = elevation;
  }
  if (h->crossfade_x == 1 && h->second && (desired != h->azimuth2 || elevation != h->elevation2)) {
    h->crossfade_incr = (float)(-1 / fade_frames);
    h->azimuth1 = desired;
    h->elevation1 = elevation;
  }
  const int32_t segment = h->quantum;
  for (int32_t offset = 0; offset < frames; offset += segment) {
    const int32_t n = segment < frames - offset ? segment : frames - offset;
    double dl1, dr1, dl2, dr2;
    const Kernel *k1 = kernels_at(db, blend, h->azimuth1, h->elevation1, &dl1, &dr1);
    const Kernel *k2 = kernels_at(db, blend, h->azimuth2, h->elevation2, &dl2, &dr2);
    const double x0 = (double)h->crossfade_x;
    const double delay_l = (1 - x0) * dl1 + x0 * dl2;
    const double delay_r = (1 - x0) * dr1 + x0 * dr2;
    float *out_l = dst_l + offset, *out_r = dst_r + offset;
    delay_process(&h->delay[0], src_l + offset, out_l, n, delay_l, rate);
    delay_process(&h->delay[1], src_r + offset, out_r, n, delay_r, rate);
    const bool crossfading = h->crossfade_incr != 0;
    float *l1 = crossfading ? h->temp[0] : out_l;
    float *r1 = crossfading ? h->temp[1] : out_r;
    float *l2 = crossfading ? h->temp[2] : out_l;
    float *r2 = crossfading ? h->temp[3] : out_r;
    if (!h->second || crossfading) {
      convolve(h, &h->conv[0], k1[0].spectrum, out_l, l1, n);
      convolve(h, &h->conv[1], k1[1].spectrum, out_r, r1, n);
    }
    if (h->second || crossfading) {
      convolve(h, &h->conv[2], k2[0].spectrum, out_l, l2, n);
      convolve(h, &h->conv[3], k2[1].spectrum, out_r, r2, n);
    }
    if (crossfading) {
      float x = h->crossfade_x;
      const float incr = h->crossfade_incr;
      for (int32_t i = 0; i < n; i++) {
        out_l[i] = (1 - x) * l1[i] + x * l2[i];
        out_r[i] = (1 - x) * r1[i] + x * r2[i];
        x += incr;
      }
      h->crossfade_x = x;
      if (h->crossfade_incr > 0 && fabsf(h->crossfade_x - 1) < h->crossfade_incr) {
        h->second = true;
        h->crossfade_x = 1;
        h->crossfade_incr = 0;
      } else if (h->crossfade_incr < 0 && fabsf(h->crossfade_x) < -h->crossfade_incr) {
        h->second = false;
        h->crossfade_x = 0;
        h->crossfade_incr = 0;
      }
    }
  }
  return true;
}
