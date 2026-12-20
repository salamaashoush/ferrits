// `PeriodicWave`: an oscillator's waveform as band-limited tables.
//
// Chrome's `PeriodicWaveImpl`: three tables an octave across the whole
// frequency range, each the waveform with every partial that would alias at
// that pitch culled, made by an inverse FFT of the coefficients. An
// oscillator reads the two tables either side of its pitch and interpolates
// between them, so a sweep neither aliases nor clicks where one table hands
// over to the next. The basic shapes are the same tables of their Fourier
// series, made once per sample rate and shared.

#include "audio.h"

#include "except.h"
#include "vendor/pffft/pffft.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>

enum { OCTAVE_BANDS = 3 };

static const float kCentsPerRange = 1200.0f / OCTAVE_BANDS;

static int32_t wave_size(float rate) {
  if (rate <= 24000) return 2048;
  if (rate <= 88200) return 4096;
  return 16384;
}

static int32_t partials_for_range(int32_t range, int32_t max_partials) {
  const float cull = (float)range * kCentsPerRange;
  const double scale = pow(2, (double)(-cull / 1200));
  return (int32_t)(scale * max_partials);
}

AudioWave *tsi_audio_wave_new(float rate, const float *real, const float *imag, int32_t n,
                              bool normalize) {
  AudioWave *wave = calloc(1, sizeof *wave);
  if (!wave) tsi_audio_throw("NotSupportedError", "not enough memory for the periodic wave");
  const int32_t size = wave_size(rate);
  const int32_t half = size / 2;
  atomic_init(&wave->refs, 1);
  wave->size = size;
  wave->rate = rate;
  wave->lowest = (rate / 2) / (float)half;
  wave->rate_scale = (float)size / rate;
  wave->cents_per_range = kCentsPerRange;
  wave->ranges = (int32_t)(0.5f + OCTAVE_BANDS * log2f((float)size));
  wave->tables = pffft_aligned_malloc((size_t)wave->ranges * (size_t)size * sizeof(float));
  float *freq = pffft_aligned_malloc((size_t)size * sizeof(float));
  float *work = pffft_aligned_malloc((size_t)size * sizeof(float));
  PFFFT_Setup *setup = pffft_new_setup(size, PFFFT_REAL);
  if (!wave->tables || !freq || !work || !setup) {
    pffft_aligned_free(wave->tables);
    pffft_aligned_free(freq);
    pffft_aligned_free(work);
    if (setup) pffft_destroy_setup(setup);
    free(wave);
    tsi_audio_throw("NotSupportedError", "not enough memory for the periodic wave");
  }
  const int32_t components = n < half ? n : half;
  float scale = 0.5f;
  for (int32_t range = 0; range < wave->ranges; range++) {
    // PFFFT's ordered layout is [DC, Nyquist, re1, im1, re2, im2, ...] and
    // its inverse is unscaled, so a half spectrum comes back as twice the
    // sum of its partials: the table Chrome's scaled inverse makes, which its
    // default scale of one half brings back to the waveform. The imaginary
    // half is negated because the standard's sine coefficient is the
    // transform's negative imaginary part, which is Chrome's conjugate.
    memset(freq, 0, (size_t)size * sizeof(float));
    const int32_t keep = partials_for_range(range, half);
    const int32_t limit = components < keep + 1 ? components : keep + 1;
    for (int32_t k = 1; k < limit && k < half; k++) {
      freq[2 * k] = real[k];
      freq[2 * k + 1] = -imag[k];
    }
    float *table = wave->tables + (size_t)range * (size_t)size;
    pffft_transform_ordered(setup, freq, table, work, PFFFT_BACKWARD);
    if (normalize && range == 0) {
      float peak = 0;
      for (int32_t i = 0; i < size; i++) {
        float v = fabsf(table[i]);
        if (v > peak) peak = v;
      }
      if (peak != 0) scale = 1.0f / peak;
    }
    for (int32_t i = 0; i < size; i++) table[i] *= scale;
  }
  pffft_destroy_setup(setup);
  pffft_aligned_free(freq);
  pffft_aligned_free(work);
  return wave;
}

// The Fourier series of the four shapes, which all start at zero going up
// and so are pure sines.
AudioWave *tsi_audio_wave_basic(float rate, int32_t shape) {
  const int32_t half = wave_size(rate) / 2;
  float *real = calloc((size_t)half, sizeof(float));
  float *imag = calloc((size_t)half, sizeof(float));
  if (!real || !imag) {
    free(real);
    free(imag);
    tsi_audio_throw("NotSupportedError", "not enough memory for the periodic wave");
  }
  for (int32_t n = 1; n < half; n++) {
    const float pi_factor = 2 / ((float)n * 3.14159265358979323846f);
    float b = 0;
    switch (shape) {
      case 0: b = n == 1 ? 1 : 0; break;
      case 1: b = (n & 1) ? 2 * pi_factor : 0; break;
      case 2: b = pi_factor * ((n & 1) ? 1 : -1); break;
      case 3: b = (n & 1) ? 2 * (pi_factor * pi_factor) * ((((n - 1) >> 1) & 1) ? -1 : 1) : 0; break;
      default: break;
    }
    imag[n] = b;
  }
  AudioWave *wave = tsi_audio_wave_new(rate, real, imag, half, true);
  free(real);
  free(imag);
  return wave;
}

void tsi_audio_wave_retain(AudioWave *wave) {
  if (wave) atomic_fetch_add_explicit(&wave->refs, 1, memory_order_relaxed);
}

void tsi_audio_wave_release(AudioWave *wave) {
  if (!wave) return;
  if (atomic_fetch_sub_explicit(&wave->refs, 1, memory_order_acq_rel) != 1) return;
  pffft_aligned_free(wave->tables);
  free(wave);
}

// The two tables either side of `frequency`'s pitch range and how far between
// them it sits: Chrome's `WaveDataForFundamentalFrequency`.
void tsi_audio_wave_tables(const AudioWave *wave, float frequency, const float **lower,
                           const float **higher, float *factor) {
  frequency = fabsf(frequency);
  const float ratio = frequency > 0 ? frequency / wave->lowest : 0.5f;
  const float cents = log2f(ratio) * 1200;
  float range = 1 + cents / wave->cents_per_range;
  const float top = (float)(wave->ranges - 1);
  range = range < 0 ? 0 : range > top ? top : range;
  const int32_t r1 = (int32_t)range;
  const int32_t r2 = r1 < wave->ranges - 1 ? r1 + 1 : r1;
  *lower = wave->tables + (size_t)r2 * (size_t)wave->size;
  *higher = wave->tables + (size_t)r1 * (size_t)wave->size;
  *factor = range - (float)r1;
}

// ---- what `lib/@ferrits/audio/` calls -------------------------------------------------------

TsAudioValue *ts_audio_wave_new(double rate, TsArray *real, TsArray *imag, int32_t normalize) {
  tsi_view_validate(real);
  tsi_view_validate(imag);
  const int64_t n = real->len;
  if (imag->len != n) tsi_audio_throw("IndexSizeError", "real and imag must be the same length");
  if (n < 2) tsi_audio_throw("IndexSizeError", "real and imag must have at least two elements");
  const float *re = (const float *)(const void *)real->data;
  const float *im = (const float *)(const void *)imag->data;
  AudioWave *wave = tsi_audio_wave_new((float)rate, re, im, (int32_t)(n > INT32_MAX ? INT32_MAX : n),
                                       normalize != 0);
  TsAudioValue *value = tsi_audio_value(AUDIO_WAVE, NULL);
  value->u.wave = wave;
  return value;
}
