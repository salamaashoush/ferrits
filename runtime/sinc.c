// `media::SincResampler`, Chrome's, with each output the two kernels either
// side of its sub-sample offset convolved and blended in the order Chrome's
// AVX2, SSE or NEON path takes, chosen as Chrome chooses.

#include "sinc.h"

#include <math.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>

#if defined(__x86_64__) || defined(__i386__)
#include <immintrin.h>
#endif

#pragma STDC FP_CONTRACT OFF

enum { OFFSETS = 32, MIN_KERNEL = 32, MAX_KERNEL = 64 };

typedef float (*Convolve)(int32_t kernel, const float *input, const float *k1, const float *k2, double factor);

// Four lanes: each lane's products added in, the two sums blended lane by
// lane, then the lanes summed as `movehl` and one shuffle pair them.
static float convolve_sse(int32_t kernel, const float *input, const float *k1, const float *k2, double factor) {
  float s1[4] = {0}, s2[4] = {0};
  for (int32_t i = 0; i < kernel; i += 4)
    for (int j = 0; j < 4; j++) {
      s1[j] = s1[j] + input[i + j] * k1[i + j];
      s2[j] = s2[j] + input[i + j] * k2[i + j];
    }
  const float a = (float)(1.0 - factor), b = (float)factor;
  float m[4];
  for (int j = 0; j < 4; j++) m[j] = s1[j] * a + s2[j] * b;
  const float h0 = m[2] + m[0], h1 = m[3] + m[1];
  return h0 + h1;
}

#if defined(__x86_64__) || defined(__i386__)
// Chrome's AVX2 path accumulates with fused multiply-adds, which is a
// different last bit from a multiply and an add, so this one is written in
// the same instructions.
__attribute__((target("avx2,fma"))) static float convolve_avx2(int32_t kernel, const float *input, const float *k1,
                                                              const float *k2, double factor) {
  __m256 s1 = _mm256_setzero_ps(), s2 = _mm256_setzero_ps();
  for (int32_t i = 0; i < kernel; i += 8) {
    const __m256 x = _mm256_loadu_ps(input + i);
    s1 = _mm256_fmadd_ps(x, _mm256_loadu_ps(k1 + i), s1);
    s2 = _mm256_fmadd_ps(x, _mm256_loadu_ps(k2 + i), s2);
  }
  __m128 a = _mm_add_ps(_mm256_extractf128_ps(s1, 0), _mm256_extractf128_ps(s1, 1));
  __m128 b = _mm_add_ps(_mm256_extractf128_ps(s2, 0), _mm256_extractf128_ps(s2, 1));
  a = _mm_mul_ps(a, _mm_set_ps1((float)(1.0 - factor)));
  b = _mm_mul_ps(b, _mm_set_ps1((float)factor));
  a = _mm_add_ps(a, b);
  b = _mm_add_ps(_mm_movehl_ps(a, a), a);
  float result;
  _mm_store_ss(&result, _mm_add_ss(b, _mm_shuffle_ps(b, b, 1)));
  return result;
}
#endif

static Convolve pick_convolve(void) {
#if defined(__x86_64__) || defined(__i386__)
  if (__builtin_cpu_supports("avx2") && __builtin_cpu_supports("fma")) return convolve_avx2;
  return convolve_sse;
#else
  // NEON's four lanes take the same order as SSE's, and a machine with
  // neither is one Chrome runs its scalar loop on, which is not a target
  // this runtime builds for.
  return convolve_sse;
#endif
}

struct TsiSinc {
  int32_t kernel;
  int32_t request;
  double ratio;
  double virtual_index;
  int32_t r0, r3, r4, block, chunk;
  bool primed;
  TsiSincRead read;
  void *ctx;
  Convolve convolve;
  float *kernels;
  float *buffer;
};

static void regions(TsiSinc *r, bool second) {
  r->r0 = second ? r->kernel : r->kernel / 2;
  r->r3 = r->r0 + r->request - r->kernel;
  r->r4 = r->r0 + r->request - r->kernel / 2;
  r->block = r->r4 - r->kernel / 2;
  r->chunk = (int32_t)((double)r->block / r->ratio);
}

TsiSinc *tsi_sinc_new(double ratio, int32_t request, TsiSincRead read, void *ctx) {
  TsiSinc *r = calloc(1, sizeof *r);
  if (!r) return NULL;
  r->kernel = request <= MAX_KERNEL * 3 / 2 ? MIN_KERNEL : MAX_KERNEL;
  r->request = request;
  r->ratio = ratio;
  r->read = read;
  r->ctx = ctx;
  r->convolve = pick_convolve();
  r->kernels = calloc((size_t)r->kernel * (OFFSETS + 1), sizeof(float));
  r->buffer = calloc((size_t)(request + r->kernel), sizeof(float));
  if (!r->kernels || !r->buffer) {
    tsi_sinc_free(r);
    return NULL;
  }
  const double alpha = 0.16;
  const double a0 = 0.5 * (1.0 - alpha), a1 = 0.5, a2 = 0.5 * alpha;
  const double pi = 3.14159265358979323846;
  double scale = ratio > 1.0 ? 1.0 / ratio : 1.0;
  scale *= r->kernel == MAX_KERNEL ? 0.92 : 0.90;
  const int32_t k = r->kernel;
  for (int32_t o = 0; o <= OFFSETS; o++) {
    const float sub = (float)o / OFFSETS;
    for (int32_t i = 0; i < k; i++) {
      const float pre_sinc = 3.14159274f * ((float)(i - k / 2) - sub);
      const float x = ((float)i - sub) / (float)k;
      const float window = (float)(a0 - a1 * cos(2.0 * pi * (double)x) + a2 * cos(4.0 * pi * (double)x));
      const double sinc = pre_sinc != 0 ? sin(scale * (double)pre_sinc) / (double)pre_sinc : scale;
      r->kernels[i + o * k] = (float)((double)window * sinc);
    }
  }
  tsi_sinc_flush(r);
  return r;
}

void tsi_sinc_free(TsiSinc *r) {
  if (!r) return;
  free(r->kernels);
  free(r->buffer);
  free(r);
}

void tsi_sinc_flush(TsiSinc *r) {
  r->virtual_index = 0;
  r->primed = false;
  memset(r->buffer, 0, (size_t)(r->request + r->kernel) * sizeof(float));
  regions(r, false);
}

// Silence already in the buffer stands for the first half kernel, so the
// output starts with the input's first frame rather than half a kernel late.
void tsi_sinc_prime_with_silence(TsiSinc *r) { regions(r, true); }

int32_t tsi_sinc_chunk_size(const TsiSinc *r) { return r->chunk; }

int32_t tsi_sinc_max_input(const TsiSinc *r, int32_t output_frames) {
  const int32_t chunks = (int32_t)ceilf((float)output_frames / (float)r->chunk);
  return chunks * r->request;
}

void tsi_sinc_resample(TsiSinc *r, float *dst, int32_t frames) {
  if (!frames) return;
  if (!r->primed) {
    r->read(r->ctx, r->buffer + r->r0, r->request);
    r->primed = true;
  }
  const int32_t k = r->kernel;
  for (;;) {
    while (r->virtual_index < r->block) {
      const size_t source = (size_t)r->virtual_index;
      const double virtual_offset = (r->virtual_index - (double)source) * OFFSETS;
      const int32_t offset = (int32_t)virtual_offset;
      const float *k1 = r->kernels + offset * k;
      const float *k2 = k1 + k;
      *dst++ = r->convolve(k, r->buffer + source, k1, k2, virtual_offset - offset);
      r->virtual_index += r->ratio;
      if (!--frames) return;
    }
    r->virtual_index -= r->block;
    memcpy(r->buffer, r->buffer + r->r3, (size_t)k * sizeof(float));
    if (r->r0 == k / 2) regions(r, true);
    r->read(r->ctx, r->buffer + r->r0, r->request);
  }
}
