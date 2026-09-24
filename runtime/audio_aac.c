// AAC from ISO/IEC 14496-3: the general audio coder, and the spectral band
// replication and parametric stereo that make HE-AAC of it.
//
// A page decodes AAC with FFmpeg's floating-point decoder, so where the
// standard leaves a decoder a choice this makes the one FFmpeg makes, and a
// stream decodes to a page's numbers within a rounding. The noise PNS
// substitutes is FFmpeg's generator, drawn in the order FFmpeg draws it; M/S
// skips a band either channel fills with noise, so two noisy channels are
// never correlated; a window sequence the standard does not allow is
// overlapped the way FFmpeg overlaps it; and a mono stream with SBR in it
// is decoded as parametric stereo, two channels, whether or not the stream
// carries any.

#include "audio_aac.h"

#include <math.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>

#pragma STDC FP_CONTRACT OFF

enum { AOT_MAIN = 1, AOT_LC = 2, AOT_SSR = 3, AOT_LTP = 4, AOT_SBR = 5, AOT_PS = 29 };
enum { EL_SCE, EL_CPE, EL_CCE, EL_LFE, EL_DSE, EL_PCE, EL_FIL, EL_END };
enum { ONLY_LONG, LONG_START, EIGHT_SHORT, LONG_STOP };
enum { BAND_ZERO = 0, BAND_ESCAPE = 11, BAND_RESERVED = 12, BAND_NOISE = 13, BAND_INTENSITY2 = 14, BAND_INTENSITY = 15 };
enum { MAX_TAGS = 16, MAX_CHANNELS = 32, MAX_BANDS = 128 };

// ---- bits -------------------------------------------------------------------------------------------

typedef struct {
  const uint8_t *p;
  int64_t bytes;
  int64_t size;
  int64_t at;
} Bits;

static void bits_init(Bits *b, const uint8_t *p, size_t len) {
  b->p = p;
  b->bytes = (int64_t)len;
  b->size = (int64_t)len * 8;
  b->at = 0;
}

// The next 57 bits or more, first at the top; zeros past the end.
static inline uint64_t bits_window(const Bits *b) {
  const int64_t byte = b->at >> 3;
  uint64_t w = 0;
  if (byte >= 0 && byte + 8 <= b->bytes) {
    const uint8_t *q = b->p + byte;
    w = (uint64_t)q[0] << 56 | (uint64_t)q[1] << 48 | (uint64_t)q[2] << 40 | (uint64_t)q[3] << 32 |
        (uint64_t)q[4] << 24 | (uint64_t)q[5] << 16 | (uint64_t)q[6] << 8 | q[7];
  } else {
    for (int64_t i = byte; i < byte + 8; i++) w = w << 8 | (i >= 0 && i < b->bytes ? b->p[i] : 0);
  }
  return w << (b->at & 7);
}

static inline uint32_t bits_get(Bits *b, int32_t n) {
  if (!n) return 0;
  const uint32_t v = (uint32_t)(bits_window(b) >> (64 - n));
  b->at += n;
  return v;
}

static inline bool bits_bit(Bits *b) { return bits_get(b, 1); }
static inline int64_t bits_left(const Bits *b) { return b->size - b->at; }
static void bits_align(Bits *b) { b->at = (b->at + 7) & ~(int64_t)7; }

// ---- the codebooks ------------------------------------------------------------------------------------

#include "audio_aac_books.h"

enum { ROOT_BITS = 9, SLOT_POOL = 8192 };

// A root slot holds a codeword of up to `ROOT_BITS` or, with `len` zero, the
// subtable its longer codewords continue in, indexed by the next `sub` bits.
typedef struct {
  uint16_t value;
  uint8_t len;
  uint8_t sub;
} Slot;

static Slot SLOTS[SLOT_POOL];
static const Slot *BOOKS[12];

static int32_t book_build(int32_t used, const uint32_t *codes, int32_t count) {
  Slot *root = SLOTS + used;
  used += 1 << ROOT_BITS;
  uint8_t deepest[1 << ROOT_BITS] = {0};
  for (int32_t i = 0; i < count; i++) {
    const int32_t len = (int32_t)(codes[i] & 31), code = (int32_t)(codes[i] >> 5);
    if (len > ROOT_BITS) {
      const int32_t prefix = code >> (len - ROOT_BITS), extra = len - ROOT_BITS;
      if (extra > deepest[prefix]) deepest[prefix] = (uint8_t)extra;
    }
  }
  for (int32_t prefix = 0; prefix < 1 << ROOT_BITS; prefix++) {
    if (!deepest[prefix]) continue;
    root[prefix] = (Slot){(uint16_t)used, 0, deepest[prefix]};
    used += 1 << deepest[prefix];
  }
  for (int32_t i = 0; i < count; i++) {
    const int32_t len = (int32_t)(codes[i] & 31), code = (int32_t)(codes[i] >> 5);
    if (len <= ROOT_BITS) {
      const int32_t from = code << (ROOT_BITS - len), n = 1 << (ROOT_BITS - len);
      for (int32_t j = 0; j < n; j++) root[from + j] = (Slot){(uint16_t)i, (uint8_t)len, 0};
    } else {
      const Slot r = root[code >> (len - ROOT_BITS)];
      const int32_t rest = len - ROOT_BITS, low = code & ((1 << rest) - 1);
      const int32_t from = low << (r.sub - rest), n = 1 << (r.sub - rest);
      for (int32_t j = 0; j < n; j++) SLOTS[r.value + from + j] = (Slot){(uint16_t)i, (uint8_t)len, 0};
    }
  }
  return used;
}

static inline int32_t book_read(Bits *b, const Slot *book) {
  const uint64_t w = bits_window(b);
  Slot s = book[w >> (64 - ROOT_BITS)];
  if (!s.len) s = SLOTS[s.value + ((w << ROOT_BITS) >> (64 - s.sub))];
  b->at += s.len;
  return s.value;
}

// ---- the standard's tables ----------------------------------------------------------------------------

static const int32_t RATES[16] = {96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050,
                                  16000, 12000, 11025, 8000,  7350,  0,     0,     0};

static const uint16_t SWB_LONG_96[] = {0,   4,   8,   12,  16,  20,  24,  28,  32,  36,  40,  44,  48,  52,
                                       56,  64,  72,  80,  88,  96,  108, 120, 132, 144, 156, 172, 188, 212,
                                       240, 276, 320, 384, 448, 512, 576, 640, 704, 768, 832, 896, 960, 1024};
static const uint16_t SWB_LONG_64[] = {0,   4,   8,   12,  16,  20,  24,  28,  32,  36,  40,  44,  48,  52,  56,  64,
                                       72,  80,  88,  100, 112, 124, 140, 156, 172, 192, 216, 240, 268, 304, 344, 384,
                                       424, 464, 504, 544, 584, 624, 664, 704, 744, 784, 824, 864, 904, 944, 984, 1024};
static const uint16_t SWB_LONG_48[] = {0,   4,   8,   12,  16,  20,  24,  28,  32,  36,  40,  48,  56,
                                       64,  72,  80,  88,  96,  108, 120, 132, 144, 160, 176, 196, 216,
                                       240, 264, 292, 320, 352, 384, 416, 448, 480, 512, 544, 576, 608,
                                       640, 672, 704, 736, 768, 800, 832, 864, 896, 928, 1024};
static const uint16_t SWB_LONG_32[] = {0,   4,   8,   12,  16,  20,  24,  28,  32,  36,  40,  48,  56,
                                       64,  72,  80,  88,  96,  108, 120, 132, 144, 160, 176, 196, 216,
                                       240, 264, 292, 320, 352, 384, 416, 448, 480, 512, 544, 576, 608,
                                       640, 672, 704, 736, 768, 800, 832, 864, 896, 928, 960, 992, 1024};
static const uint16_t SWB_LONG_24[] = {0,   4,   8,   12,  16,  20,  24,  28,  32,  36,  40,  44,  52,  60,  68,  76,
                                       84,  92,  100, 108, 116, 124, 136, 148, 160, 172, 188, 204, 220, 240, 260, 284,
                                       308, 336, 364, 396, 432, 468, 508, 552, 600, 652, 704, 768, 832, 896, 960, 1024};
static const uint16_t SWB_LONG_16[] = {0,   8,   16,  24,  32,  40,  48,  56,  64,  72,  80,  88,  100, 112, 124,
                                       136, 148, 160, 172, 184, 196, 212, 228, 244, 260, 280, 300, 320, 344, 368,
                                       396, 424, 456, 492, 532, 572, 616, 664, 716, 772, 832, 896, 960, 1024};
static const uint16_t SWB_LONG_8[] = {0,   12,  24,  36,  48,  60,  72,  84,  96,  108, 120, 132, 144, 156,
                                      172, 188, 204, 220, 236, 252, 268, 288, 308, 328, 348, 372, 396, 420,
                                      448, 476, 508, 544, 580, 620, 664, 712, 764, 820, 880, 944, 1024};
static const uint16_t SWB_SHORT_96[] = {0, 4, 8, 12, 16, 20, 24, 32, 40, 48, 64, 92, 128};
static const uint16_t SWB_SHORT_48[] = {0, 4, 8, 12, 16, 20, 28, 36, 44, 56, 68, 80, 96, 112, 128};
static const uint16_t SWB_SHORT_24[] = {0, 4, 8, 12, 16, 20, 24, 28, 36, 44, 52, 64, 76, 92, 108, 128};
static const uint16_t SWB_SHORT_16[] = {0, 4, 8, 12, 16, 20, 24, 28, 32, 40, 48, 60, 72, 88, 108, 128};
static const uint16_t SWB_SHORT_8[] = {0, 4, 8, 12, 16, 20, 24, 28, 36, 44, 52, 60, 72, 88, 108, 128};

static const uint16_t *const SWB_LONG[13] = {SWB_LONG_96, SWB_LONG_96, SWB_LONG_64, SWB_LONG_48, SWB_LONG_48,
                                             SWB_LONG_32, SWB_LONG_24, SWB_LONG_24, SWB_LONG_16, SWB_LONG_16,
                                             SWB_LONG_16, SWB_LONG_8,  SWB_LONG_8};
static const uint8_t SWB_LONG_COUNT[13] = {41, 41, 47, 49, 49, 51, 47, 47, 43, 43, 43, 40, 40};
static const uint16_t *const SWB_SHORT[13] = {SWB_SHORT_96, SWB_SHORT_96, SWB_SHORT_96, SWB_SHORT_48, SWB_SHORT_48,
                                              SWB_SHORT_48, SWB_SHORT_24, SWB_SHORT_24, SWB_SHORT_16, SWB_SHORT_16,
                                              SWB_SHORT_16, SWB_SHORT_8,  SWB_SHORT_8};
static const uint8_t SWB_SHORT_COUNT[13] = {12, 12, 12, 14, 14, 14, 15, 15, 15, 15, 15, 15, 15};
static const uint8_t TNS_BANDS_LONG[13] = {31, 31, 34, 40, 42, 51, 46, 46, 42, 42, 42, 39, 39};
static const uint8_t TNS_BANDS_SHORT[13] = {9, 9, 10, 14, 14, 14, 14, 14, 14, 14, 14, 14, 14};
// Main's predicted bands.
static const uint8_t PREDICTED_BANDS[13] = {33, 33, 38, 40, 40, 40, 41, 41, 37, 37, 37, 34, 34};
enum { LTP_BANDS = 40 };
static const float LTP_COEFS[8] = {0.570829f, 0.696616f, 0.813004f, 0.911304f, 0.984900f, 1.067894f, 1.194601f, 1.369533f};

// ---- tables computed once ---------------------------------------------------------------------------

enum { POW43 = 8192 };

typedef struct {
  float re, im;
} Cpx;

typedef struct {
  int32_t n;
  int32_t factors[16];
  Cpx *twiddles;
} Fft;

// The middle half of an inverse MDCT, as a DCT-IV of `m` coefficients
// through an FFT of half as many points.
typedef struct {
  int32_t m;
  Fft fft;
  Cpx *pre;
  Cpx *post;
} Imdct;

// A frame's transforms and windows: 1024 samples, or the 960 a stream
// whose configuration sets `frameLengthFlag` has.
typedef struct {
  int32_t n;
  Imdct long_t, short_t;
  float sine_long[1024], kbd_long[1024], sine_short[128], kbd_short[128];
  // Table 4.130's bands for each sampling frequency index, which for 960
  // are the 1024's cut off at 960 and 120.
  uint16_t swb_long[13][52], swb_short[13][16];
  uint8_t long_count[13], short_count[13];
} Framing;

static float POW43_TABLE[POW43];
// 2^(i/4) for i from -200.
static float POW2_QUARTER[512];
// TNS's coefficients, the sines of section 4.6.9.3 to the eight decimals
// FFmpeg's tables carry, which for four of them is a last bit away from the
// sine itself and a filter can amplify that: [four-bit][compressed][index].
static const float TNS_COEF[2][2][16] = {
    {
        {0.00000000f, 0.43388373f, 0.78183150f, 0.97492790f, -0.98480773f, -0.86602539f, -0.64278758f, -0.34202015f},
        {0.00000000f, 0.43388373f, -0.64278758f, -0.34202015f},
    },
    {
        {0.00000000f, 0.20791170f, 0.40673664f, 0.58778524f, 0.74314481f, 0.86602539f, 0.95105654f, 0.99452192f, -0.99573416f, -0.96182561f, -0.89516330f, -0.79801720f, -0.67369562f, -0.52643216f, -0.36124167f, -0.18374951f},
        {0.00000000f, 0.20791170f, 0.40673664f, 0.58778524f, -0.67369562f, -0.52643216f, -0.36124167f, -0.18374951f},
    },
};
static Framing FRAMINGS[2];
// LTP's forward MDCT, as a DCT-IV at the standard's scale for samples the
// sixteen-bit range would hold.
static Imdct LTP_MDCT;
static Cpx TWIDDLE_POOL[512 + 64 + 480 + 60];
static Cpx IMDCT_POOL[2 * (512 + 64 + 480 + 60) + 1024];
static bool TABLES_OK;
static pthread_once_t TABLES_ONCE = PTHREAD_ONCE_INIT;

static void fft_plan(Fft *f, int32_t n, Cpx *twiddles) {
  f->n = n;
  f->twiddles = twiddles;
  int32_t i = 0, rest = n;
  while (rest % 4 == 0) f->factors[i++] = 4, rest /= 4;
  while (rest % 2 == 0) f->factors[i++] = 2, rest /= 2;
  while (rest % 3 == 0) f->factors[i++] = 3, rest /= 3;
  while (rest % 5 == 0) f->factors[i++] = 5, rest /= 5;
  f->factors[i] = 0;
  for (int32_t k = 0; k < n; k++) {
    const double a = -2.0 * M_PI * k / n;
    twiddles[k] = (Cpx){(float)cos(a), (float)sin(a)};
  }
}

static void dct4_plan(Imdct *t, int32_t m, double scale, Cpx *twiddles, Cpx *pool) {
  t->m = m;
  fft_plan(&t->fft, m / 2, twiddles);
  t->pre = pool;
  t->post = pool + m / 2;
  for (int32_t p = 0; p < m / 2; p++) {
    const double a = -M_PI * (p + 0.25) / m, b = -M_PI * p / m;
    t->pre[p] = (Cpx){(float)(scale * cos(a)), (float)(scale * sin(a))};
    t->post[p] = (Cpx){(float)cos(b), (float)sin(b)};
  }
}

// Folded into the rotation: the standard's 2/N, and 1/32768 because the
// standard's output is sixteen-bit and a page's is -1 to 1.
static void imdct_plan(Imdct *t, int32_t m, Cpx *twiddles, Cpx *pool) { dct4_plan(t, m, 1.0 / m / 32768.0, twiddles, pool); }

static double bessel_i0(double x) {
  double sum = 1.0, term = 1.0;
  for (int32_t k = 1; k < 64; k++) {
    term *= (x / (2.0 * k)) * (x / (2.0 * k));
    sum += term;
    if (term < sum * 1e-17) break;
  }
  return sum;
}

// The rising half of a Kaiser-Bessel-derived window `2 * half` long.
static void kbd_window(float *w, int32_t half, double alpha) {
  double kernel[1025], total = 0.0;
  for (int32_t j = 0; j <= half; j++) {
    const double x = (double)(j - half / 2) / (half / 2);
    kernel[j] = bessel_i0(M_PI * alpha * sqrt(fmax(0.0, 1.0 - x * x)));
    total += kernel[j];
  }
  double sum = 0.0;
  for (int32_t n = 0; n < half; n++) {
    sum += kernel[n];
    w[n] = (float)sqrt(sum / total);
  }
}

static void framing_build(Framing *f, int32_t n, Cpx **twiddles, Cpx **pool) {
  const int32_t s = n / 8;
  f->n = n;
  imdct_plan(&f->long_t, n, *twiddles, *pool);
  *twiddles += n / 2, *pool += n;
  imdct_plan(&f->short_t, s, *twiddles, *pool);
  *twiddles += s / 2, *pool += s;
  for (int32_t i = 0; i < n; i++) f->sine_long[i] = (float)sin(M_PI / (2.0 * n) * (i + 0.5));
  for (int32_t i = 0; i < s; i++) f->sine_short[i] = (float)sin(M_PI / (2.0 * s) * (i + 0.5));
  kbd_window(f->kbd_long, n, 4.0);
  kbd_window(f->kbd_short, s, 6.0);
  for (int32_t r = 0; r < 13; r++) {
    int32_t k = 0;
    while (k < SWB_LONG_COUNT[r] && SWB_LONG[r][k] < n) f->swb_long[r][k] = SWB_LONG[r][k], k++;
    f->swb_long[r][k] = (uint16_t)n;
    f->long_count[r] = (uint8_t)k;
    k = 0;
    while (k < SWB_SHORT_COUNT[r] && SWB_SHORT[r][k] < s) f->swb_short[r][k] = SWB_SHORT[r][k], k++;
    f->swb_short[r][k] = (uint16_t)s;
    f->short_count[r] = (uint8_t)k;
  }
}

static void tables_build(void) {
  for (int32_t i = 0; i < POW43; i++) POW43_TABLE[i] = (float)(i * cbrt((double)i));
  for (int32_t i = 0; i < 512; i++) POW2_QUARTER[i] = (float)exp2((i - 200) / 4.0);
  Cpx *twiddles = TWIDDLE_POOL, *pool = IMDCT_POOL;
  framing_build(&FRAMINGS[0], 1024, &twiddles, &pool);
  framing_build(&FRAMINGS[1], 960, &twiddles, &pool);
  dct4_plan(&LTP_MDCT, 1024, 2.0 * 32768.0, TWIDDLE_POOL, pool);
  static const uint32_t *const SPECTRUM[11] = {SPECTRUM_1, SPECTRUM_2, SPECTRUM_3, SPECTRUM_4,  SPECTRUM_5, SPECTRUM_6,
                                               SPECTRUM_7, SPECTRUM_8, SPECTRUM_9, SPECTRUM_10, SPECTRUM_11};
  static const int32_t COUNTS[11] = {81, 81, 81, 81, 81, 81, 64, 64, 169, 169, 289};
  int32_t used = 0;
  for (int32_t i = 0; i < 11; i++) {
    BOOKS[i] = SLOTS + used;
    used = book_build(used, SPECTRUM[i], COUNTS[i]);
  }
  BOOKS[11] = SLOTS + used;
  used = book_build(used, SCALEFACTOR, 121);
  TABLES_OK = used <= SLOT_POOL;
}

// ---- the transforms ---------------------------------------------------------------------------------

static inline Cpx cmul(Cpx a, Cpx b) { return (Cpx){a.re * b.re - a.im * b.im, a.re * b.im + a.im * b.re}; }
static inline Cpx cadd(Cpx a, Cpx b) { return (Cpx){a.re + b.re, a.im + b.im}; }
static inline Cpx csub(Cpx a, Cpx b) { return (Cpx){a.re - b.re, a.im - b.im}; }
// -i times.
static inline Cpx cnegi(Cpx a) { return (Cpx){a.im, -a.re}; }

// A decimation in time over `n` points `stride` apart, into `out`, the
// twiddles of an `f->n` point transform read `f->n / n` apart.
static void fft_step(const Fft *f, Cpx *out, const Cpx *in, int32_t n, int32_t stride, const int32_t *factor) {
  const int32_t p = *factor, m = n / p;
  if (m == 1)
    for (int32_t i = 0; i < p; i++) out[i] = in[(size_t)i * (size_t)stride];
  else
    for (int32_t i = 0; i < p; i++) fft_step(f, out + i * m, in + (size_t)i * (size_t)stride, m, stride * p, factor + 1);
  const Cpx *w = f->twiddles;
  const int32_t s = stride;
  switch (p) {
    case 2:
      for (int32_t k = 0; k < m; k++) {
        const Cpx a = out[k], b = cmul(out[k + m], w[k * s]);
        out[k] = cadd(a, b);
        out[k + m] = csub(a, b);
      }
      break;
    case 4:
      for (int32_t k = 0; k < m; k++) {
        const Cpx a0 = out[k], a1 = cmul(out[k + m], w[k * s]), a2 = cmul(out[k + 2 * m], w[2 * k * s]),
                  a3 = cmul(out[k + 3 * m], w[3 * k * s]);
        const Cpx t0 = cadd(a0, a2), t1 = csub(a0, a2), t2 = cadd(a1, a3), t3 = cnegi(csub(a1, a3));
        out[k] = cadd(t0, t2);
        out[k + m] = cadd(t1, t3);
        out[k + 2 * m] = csub(t0, t2);
        out[k + 3 * m] = csub(t1, t3);
      }
      break;
    case 3: {
      const float h = 0.866025403784438647f;
      for (int32_t k = 0; k < m; k++) {
        const Cpx a0 = out[k], a1 = cmul(out[k + m], w[k * s]), a2 = cmul(out[k + 2 * m], w[2 * k * s]);
        const Cpx sum = cadd(a1, a2), diff = csub(a1, a2);
        const Cpx mid = {a0.re - 0.5f * sum.re, a0.im - 0.5f * sum.im};
        const Cpx rot = {h * diff.im, -h * diff.re};
        out[k] = cadd(a0, sum);
        out[k + m] = cadd(mid, rot);
        out[k + 2 * m] = csub(mid, rot);
      }
      break;
    }
    case 5: {
      const float c1 = 0.309016994374947424f, c2 = -0.809016994374947424f;
      const float s1 = 0.951056516295153572f, s2 = 0.587785252292473129f;
      for (int32_t k = 0; k < m; k++) {
        const Cpx a0 = out[k], a1 = cmul(out[k + m], w[k * s]), a2 = cmul(out[k + 2 * m], w[2 * k * s]),
                  a3 = cmul(out[k + 3 * m], w[3 * k * s]), a4 = cmul(out[k + 4 * m], w[4 * k * s]);
        const Cpx p14 = cadd(a1, a4), m14 = csub(a1, a4), p23 = cadd(a2, a3), m23 = csub(a2, a3);
        const Cpx r1 = {a0.re + c1 * p14.re + c2 * p23.re, a0.im + c1 * p14.im + c2 * p23.im};
        const Cpx r2 = {a0.re + c2 * p14.re + c1 * p23.re, a0.im + c2 * p14.im + c1 * p23.im};
        // -i times the odd parts.
        const Cpx q1 = {s1 * m14.im + s2 * m23.im, -(s1 * m14.re + s2 * m23.re)};
        const Cpx q2 = {s2 * m14.im - s1 * m23.im, -(s2 * m14.re - s1 * m23.re)};
        out[k] = cadd(a0, cadd(p14, p23));
        out[k + m] = cadd(r1, q1);
        out[k + 4 * m] = csub(r1, q1);
        out[k + 2 * m] = cadd(r2, q2);
        out[k + 3 * m] = csub(r2, q2);
      }
      break;
    }
  }
}

// The DCT-IV of `in`, scaled as its plan says.
static void dct4(const Imdct *t, float *out, const float *in) {
  const int32_t m = t->m, h = m / 2;
  Cpx z[512], spectrum[512];
  for (int32_t p = 0; p < h; p++) z[p] = cmul((Cpx){in[2 * p], in[m - 1 - 2 * p]}, t->pre[p]);
  fft_step(&t->fft, spectrum, z, h, 1, t->fft.factors);
  for (int32_t q = 0; q < h; q++) {
    const Cpx r = cmul(spectrum[q], t->post[q]);
    out[2 * q] = r.re;
    out[m - 1 - 2 * q] = -r.im;
  }
}

// A forward MDCT of the 2048 samples at `in`, folded into a DCT-IV.
static void mdct_forward(float *out, const float *in) {
  float folded[1024];
  for (int32_t i = 0; i < 512; i++) {
    folded[i] = -in[1535 - i] - in[1536 + i];
    folded[512 + i] = in[i] - in[1023 - i];
  }
  dct4(&LTP_MDCT, out, folded);
}

// `out` is `-u[m - 1 - j]` for the DCT-IV `u` of `in`, which is the middle
// half of the standard's inverse MDCT: its first and last quarters follow by
// symmetry, and the windowing reads them that way.
static void imdct_half(const Imdct *t, float *out, const float *in) {
  const int32_t m = t->m, h = m / 2;
  Cpx z[512], spectrum[512];
  for (int32_t p = 0; p < h; p++) z[p] = cmul((Cpx){in[2 * p], in[m - 1 - 2 * p]}, t->pre[p]);
  fft_step(&t->fft, spectrum, z, h, 1, t->fft.factors);
  for (int32_t q = 0; q < h; q++) {
    const Cpx r = cmul(spectrum[q], t->post[q]);
    out[m - 1 - 2 * q] = -r.re;
    out[2 * q] = r.im;
  }
}

// ---- the decoder's state ----------------------------------------------------------------------------

typedef struct {
  uint8_t window_sequence[2];
  bool kbd[2];
  uint8_t max_sfb, num_windows, groups;
  uint8_t group_len[8];
  const uint16_t *swb;
  uint8_t num_swb, tns_bands;
  bool predictor;
  // Main's: the group whose predictors reset, and each band's flag, a flag
  // past `max_sfb` staying what an earlier frame said as FFmpeg keeps it.
  uint8_t reset_group;
  bool predicted[64];
  // Whether the predictors have been reset once, which a common window
  // copies from the first channel along with the rest.
  bool predictors_ready;
  // LTP's: whether it is on, from how far back and how strongly, and in
  // which bands. None of it is cleared where a frame does not say, so a
  // channel with no predictor data keeps what it last had, as in FFmpeg.
  bool ltp;
  int32_t ltp_lag;
  float ltp_coef;
  bool ltp_used[LTP_BANDS];
} Ics;

enum { PREDICTORS = 672 };

typedef struct {
  float r0, r1, cor0, cor1, var0, var1;
} Predictor;

typedef struct {
  uint8_t filters[8];
  uint8_t length[8][4];
  uint8_t order[8][4];
  bool down[8][4];
  float coef[8][4][20];
} Tns;

typedef struct {
  Ics ics;
  Tns tns;
  bool tns_present;
  uint8_t band_type[MAX_BANDS];
  float sf[MAX_BANDS];
  float coef[1024];
  // The unwindowed second half of the last transform, or of its first
  // short window's where it had eight.
  float saved[1024];
  float out[2048];
  Predictor predictors[PREDICTORS];
  // The last two frames' output and the windowed half the next frame will
  // overlap, which LTP predicts from.
  float ltp_state[3072];
} Channel;

// Where a coupling channel is added in: to the spectrum before TNS or
// after it, or to the output.
enum { COUPLE_BEFORE_TNS = 0, COUPLE_AFTER_TNS = 1, COUPLE_AFTER_IMDCT = 3 };

// A coupling channel element's targets and the gain it is added with to
// each, per band, or once where it is added to the output.
typedef struct {
  int32_t point;
  int32_t targets;
  uint8_t type[8], tag[8], select[8];
  float gain[16][MAX_BANDS];
} Coupling;

typedef struct {
  Channel ch[2];
  uint8_t ms_mask[MAX_BANDS];
  bool present;
  Coupling coupling;
} Element;

// Where output channel `i` comes from: an element's first or second channel.
typedef struct {
  uint8_t type, index, which;
} Source;

// Where a layout puts an element, table 4.2's positions.
enum { POS_OFF, POS_FRONT, POS_SIDE, POS_BACK, POS_LFE, POS_CC };

typedef struct {
  uint8_t type, tag, position;
} Placed;

enum { MAX_LAYOUT = 64 };

struct AacDecoder {
  int32_t object_type;
  int32_t rate_index, rate;
  // The indexed channel configuration, or zero where a PCE gave the layout.
  int32_t channel_config;
  bool configured;
  // -1 where the stream may still turn out to carry it, as FFmpeg keeps it.
  int32_t sbr, ps;
  // Whether a frame has decoded under this configuration, after which SBR
  // first met in a frame is too late to change the output's rate.
  bool locked;
  // Samples of output still to drop, and how many this frame's output
  // starts past for it.
  int32_t skip, out_offset;
  uint32_t random;
  // An element is kept at the how-manieth of its type the layout places it,
  // which is FFmpeg's index for it and not its tag.
  Element *elements[4][MAX_TAGS];
  // A tag's element, which is how a PCE's layout maps a frame's elements.
  Element *by_tag[4][MAX_TAGS];
  // How many of this frame's elements an indexed configuration has mapped.
  int32_t mapped;
  Placed layout[MAX_LAYOUT];
  int32_t layout_count;
  Source outputs[MAX_CHANNELS];
  int32_t output_count;
  const Framing *framing;
  // The last transform's middle half.
  float mdct[1024];
  int32_t frame_samples;
  const char *unbuilt;
};

// ---- configuration ----------------------------------------------------------------------------------
//
// The channels come out in the order FFmpeg gives them: each element's
// position in its layer given a speaker, and the elements then sorted by
// the bit that speaker has in FFmpeg's channel mask, which is the order a
// page's buffer has them in.

enum {
  CH_FL = 0, CH_FR, CH_FC, CH_LFE, CH_BL, CH_BR, CH_FLC, CH_FRC, CH_BC, CH_SL, CH_SR, CH_TC, CH_TFL, CH_TFC, CH_TFR,
  CH_TBL, CH_TBC, CH_TBR, CH_LFE2 = 35, CH_TSL, CH_TSR, CH_BFC, CH_BFL, CH_BFR,
  CH_NONE = -1, CH_UNUSED = -2,
};

// The speakers a layer's front, side, back and LFE elements take, as FFmpeg
// lays them out: a centre, an inner pair, an outer pair, then a sixth.
static const int8_t SPEAKERS[3][4][6] = {
    {
        {CH_FC, CH_FLC, CH_FRC, CH_FL, CH_FR, CH_NONE},
        {CH_UNUSED, CH_SL, CH_SR, CH_NONE, CH_NONE, CH_NONE},
        {CH_UNUSED, CH_SL, CH_SR, CH_BL, CH_BR, CH_BC},
        {CH_LFE, CH_LFE2, CH_NONE, CH_NONE, CH_NONE, CH_NONE},
    },
    {
        {CH_TFC, CH_NONE, CH_NONE, CH_TFL, CH_TFR, CH_NONE},
        {CH_UNUSED, CH_TSL, CH_TSR, CH_NONE, CH_NONE, CH_TC},
        {CH_UNUSED, CH_NONE, CH_NONE, CH_TBL, CH_TBR, CH_TBC},
        {CH_NONE, CH_NONE, CH_NONE, CH_NONE, CH_NONE, CH_NONE},
    },
    {
        {CH_BFC, CH_NONE, CH_NONE, CH_BFL, CH_BFR, CH_NONE},
        {CH_NONE, CH_NONE, CH_NONE, CH_NONE, CH_NONE, CH_NONE},
        {CH_NONE, CH_NONE, CH_NONE, CH_NONE, CH_NONE, CH_NONE},
        {CH_NONE, CH_NONE, CH_NONE, CH_NONE, CH_NONE, CH_NONE},
    },
};

typedef struct {
  uint64_t mask;
  Placed at;
} Assigned;

// The channels the run of `position` elements from `from` makes, or -1
// where its singles and pairs do not fall as FFmpeg can seat them.
static int32_t run_channels(const Placed *layout, int32_t count, int32_t position, int32_t from) {
  int32_t channels = 0;
  bool first_pair = false, odd = false;
  for (int32_t i = from; i < count && layout[i].position == position; i++) {
    if (layout[i].type == EL_CPE) {
      if (odd) {
        if (position != POS_FRONT || first_pair) return -1;
        odd = false;
      }
      channels += 2;
      first_pair = true;
    } else {
      channels++;
      odd ^= position != POS_LFE;
    }
  }
  if (odd && position == POS_FRONT && first_pair) return -1;
  return channels;
}

static int32_t seat_pair(Assigned *out, const Placed *layout, int32_t i, uint64_t left, uint64_t right, int32_t position,
                         uint64_t *mask) {
  if (layout[i].type == EL_CPE) {
    out[i] = (Assigned){left | right, {EL_CPE, layout[i].tag, (uint8_t)position}};
    *mask |= left | right;
    return 1;
  }
  out[i] = (Assigned){left, {EL_SCE, layout[i].tag, (uint8_t)position}};
  out[i + 1] = (Assigned){right, {EL_SCE, layout[i + 1].tag, (uint8_t)position}};
  *mask |= left | right;
  return 2;
}

static bool seat(Assigned *out, const Placed *layout, int32_t count, uint64_t *mask, int32_t layer, int32_t position,
                 int32_t *at) {
  int32_t i = *at, n = run_channels(layout, count, position, i);
  if (n < 0 || n > 5) return true;
  const int8_t *map = SPEAKERS[layer][position - 1];
  if (position == POS_LFE) {
    for (int32_t j = 0; n; j++, i++, n--) {
      if (map[j] == CH_NONE) return false;
      out[i] = (Assigned){1ull << map[j], layout[i]};
      *mask |= out[i].mask;
    }
    *at = i;
    return true;
  }
  while (n & 1) {
    if (map[0] == CH_NONE) return false;
    if (map[0] == CH_UNUSED) break;
    out[i] = (Assigned){1ull << map[0], {layout[i].type, layout[i].tag, (uint8_t)position}};
    *mask |= out[i].mask;
    i++;
    n--;
  }
  for (int32_t j = position != POS_SIDE && n <= 3 ? 3 : 1; n >= 2; j += 2, n -= 2) {
    if (map[j] == CH_NONE || map[j + 1] == CH_NONE) return false;
    i += seat_pair(out, layout, i, 1ull << map[j], 1ull << map[j + 1], position, mask);
  }
  while (n & 1) {
    if (map[5] == CH_NONE) return false;
    out[i] = (Assigned){1ull << map[5], {layout[i].type, layout[i].tag, (uint8_t)position}};
    *mask |= out[i].mask;
    i++;
    n--;
  }
  if (n) return false;
  *at = i;
  return true;
}

// The layout in the order its channels come out.
static void layout_sort(Placed *layout, int32_t count) {
  Assigned seated[MAX_LAYOUT] = {0};
  uint64_t mask = 0;
  int32_t i = 0;
  for (int32_t layer = 0; layer < 3 && i < count; layer++)
    for (int32_t position = POS_FRONT; position <= POS_LFE; position++)
      if (!seat(seated, layout, count, &mask, layer, position, &i)) return;
  const int32_t total = i;
  uint64_t twenty_two = 0;
  static const int8_t ALL_22[] = {CH_FL,  CH_FR,  CH_FC,  CH_LFE, CH_BL,  CH_BR,   CH_FLC, CH_FRC,
                                  CH_BC,  CH_SL,  CH_SR,  CH_TC,  CH_TFL, CH_TFC,  CH_TFR, CH_TBL,
                                  CH_TBC, CH_TBR, CH_LFE2, CH_TSL, CH_TSR, CH_BFC, CH_BFL, CH_BFR};
  for (size_t k = 0; k < sizeof ALL_22; k++) twenty_two |= 1ull << ALL_22[k];
  if (mask == twenty_two) {
    static const uint8_t SWAPS[9][2] = {{2, 0}, {2, 1}, {6, 2}, {4, 3}, {6, 4}, {7, 6}, {9, 8}, {11, 10}, {12, 11}};
    for (int32_t k = 0; k < 9; k++) {
      const Assigned t = seated[SWAPS[k][0]];
      seated[SWAPS[k][0]] = seated[SWAPS[k][1]];
      seated[SWAPS[k][1]] = t;
    }
  } else {
    for (int32_t n = total; n > 0;) {
      int32_t last = 0;
      for (int32_t k = 1; k < n; k++)
        if (seated[k - 1].mask > seated[k].mask) {
          const Assigned t = seated[k - 1];
          seated[k - 1] = seated[k];
          seated[k] = t;
          last = k;
        }
      n = last;
    }
  }
  for (int32_t k = 0; k < total; k++) layout[k] = seated[k].at;
}

// Takes `layout` as the stream's, allocating what it places and freeing
// what it no longer does, and seats the outputs.
static bool layout_apply(AacDecoder *d, const Placed *given, int32_t count) {
  Placed layout[MAX_LAYOUT];
  uint8_t index[4][MAX_TAGS] = {{0}}, counts[4] = {0};
  if (count > MAX_LAYOUT) return false;
  memcpy(layout, given, (size_t)count * sizeof *layout);
  for (int32_t i = 0; i < count; i++) {
    const Placed p = layout[i];
    if (p.type > EL_LFE || counts[p.type] >= MAX_TAGS) return false;
    index[p.type][p.tag] = counts[p.type]++;
  }
  layout_sort(layout, count);
  memcpy(d->layout, layout, (size_t)count * sizeof *layout);
  d->layout_count = count;
  memset(d->by_tag, 0, sizeof d->by_tag);
  d->output_count = 0;
  for (int32_t i = 0; i < count; i++) {
    const Placed p = layout[i];
    const uint8_t at = index[p.type][p.tag];
    if (p.position == POS_OFF) {
      free(d->elements[p.type][at]);
      d->elements[p.type][at] = NULL;
      continue;
    }
    if (!d->elements[p.type][at] && !(d->elements[p.type][at] = calloc(1, sizeof(Element)))) return false;
    d->by_tag[p.type][p.tag] = d->elements[p.type][at];
    if (p.type == EL_CCE) continue;
    const int32_t channels = p.type == EL_CPE || (p.type == EL_SCE && d->ps == 1) ? 2 : 1;
    if (d->output_count + channels > MAX_CHANNELS) return false;
    for (int32_t c = 0; c < channels; c++) d->outputs[d->output_count++] = (Source){p.type, at, (uint8_t)c};
  }
  return true;
}

static const int8_t TAGS_PER_CONFIG[16] = {0, 1, 1, 2, 3, 3, 4, 5, 0, 0, 0, 5, 5, 16, 5, 0};

// Table 1.19's layouts, with 7 read as the 7.1 encoders write rather than
// the wide front the standard says, as FFmpeg reads it.
static bool layout_for_config(AacDecoder *d, int32_t config) {
  static const Placed LAYOUTS[15][16] = {
      [1] = {{EL_SCE, 0, POS_FRONT}},
      [2] = {{EL_CPE, 0, POS_FRONT}},
      [3] = {{EL_SCE, 0, POS_FRONT}, {EL_CPE, 0, POS_FRONT}},
      [4] = {{EL_SCE, 0, POS_FRONT}, {EL_CPE, 0, POS_FRONT}, {EL_SCE, 1, POS_BACK}},
      [5] = {{EL_SCE, 0, POS_FRONT}, {EL_CPE, 0, POS_FRONT}, {EL_CPE, 1, POS_BACK}},
      [6] = {{EL_SCE, 0, POS_FRONT}, {EL_CPE, 0, POS_FRONT}, {EL_CPE, 1, POS_BACK}, {EL_LFE, 0, POS_LFE}},
      [7] = {{EL_SCE, 0, POS_FRONT}, {EL_CPE, 0, POS_FRONT}, {EL_CPE, 1, POS_BACK}, {EL_CPE, 2, POS_BACK},
             {EL_LFE, 0, POS_LFE}},
      [11] = {{EL_SCE, 0, POS_FRONT}, {EL_CPE, 0, POS_FRONT}, {EL_CPE, 1, POS_BACK}, {EL_SCE, 1, POS_BACK},
              {EL_LFE, 0, POS_LFE}},
      [12] = {{EL_SCE, 0, POS_FRONT}, {EL_CPE, 0, POS_FRONT}, {EL_CPE, 1, POS_BACK}, {EL_CPE, 2, POS_BACK},
              {EL_LFE, 0, POS_LFE}},
      [13] = {{EL_SCE, 0, POS_FRONT}, {EL_CPE, 0, POS_FRONT}, {EL_CPE, 1, POS_FRONT}, {EL_CPE, 2, POS_BACK},
              {EL_CPE, 3, POS_BACK},   {EL_SCE, 1, POS_BACK},  {EL_LFE, 0, POS_LFE},   {EL_LFE, 1, POS_LFE},
              {EL_SCE, 2, POS_FRONT},  {EL_CPE, 4, POS_FRONT}, {EL_CPE, 5, POS_SIDE},  {EL_SCE, 3, POS_SIDE},
              {EL_CPE, 6, POS_BACK},   {EL_SCE, 4, POS_BACK},  {EL_SCE, 5, POS_FRONT}, {EL_CPE, 7, POS_FRONT}},
      [14] = {{EL_SCE, 0, POS_FRONT}, {EL_CPE, 0, POS_FRONT}, {EL_CPE, 1, POS_BACK}, {EL_LFE, 0, POS_LFE},
              {EL_CPE, 2, POS_FRONT}},
  };
  if (config < 1 || config > 14 || !TAGS_PER_CONFIG[config]) return false;
  d->channel_config = config;
  return layout_apply(d, LAYOUTS[config], TAGS_PER_CONFIG[config]);
}

static int32_t layout_channels(const Placed *layout, int32_t count) {
  int32_t n = 0;
  for (int32_t i = 0; i < count; i++)
    if (layout[i].position != POS_OFF && layout[i].position != POS_CC) n += layout[i].type == EL_CPE ? 2 : 1;
  return n;
}

static void channel_map_read(Bits *b, Placed *out, int32_t position, int32_t n) {
  for (int32_t i = 0; i < n; i++) {
    uint8_t type = EL_LFE;
    if (position == POS_CC) {
      bits_bit(b);
      type = EL_CCE;
    } else if (position != POS_LFE) {
      type = bits_bit(b) ? EL_CPE : EL_SCE;
    }
    out[i] = (Placed){type, (uint8_t)bits_get(b, 4), (uint8_t)position};
  }
}

// A program config element's layout, with the height extension a comment
// may carry moving elements to the top and bottom layers. Alignment is
// counted from `align_from`, where the config or the frame began.
static int32_t pce_read(Bits *b, Placed *layout, int64_t align_from) {
  bits_get(b, 2);
  bits_get(b, 4);
  const int32_t front = (int32_t)bits_get(b, 4), side = (int32_t)bits_get(b, 4), back = (int32_t)bits_get(b, 4);
  const int32_t lfe = (int32_t)bits_get(b, 2), assoc = (int32_t)bits_get(b, 3), cc = (int32_t)bits_get(b, 4);
  if (bits_bit(b)) bits_get(b, 4);
  if (bits_bit(b)) bits_get(b, 4);
  if (bits_bit(b)) bits_get(b, 3);
  if (bits_left(b) < 5 * (front + side + back + cc) + 4 * (lfe + assoc + cc)) return -1;
  int32_t tags = 0;
  channel_map_read(b, layout, POS_FRONT, front);
  channel_map_read(b, layout + (tags += front), POS_SIDE, side);
  channel_map_read(b, layout + (tags += side), POS_BACK, back);
  channel_map_read(b, layout + (tags += back), POS_LFE, lfe);
  tags += lfe;
  b->at += 4 * assoc;
  channel_map_read(b, layout + tags, POS_CC, cc);
  tags += cc;
  const int64_t pad = (align_from - b->at) & 7;
  b->at += pad;
  int64_t comment = 8 * (int64_t)bits_get(b, 8);
  if (bits_left(b) < comment) return -1;
  const int32_t placed = front + side + back;
  if (comment >= 16 + 2 * placed && (bits_window(b) >> 56) == 0xac) {
    bits_get(b, 8);
    uint8_t height[MAX_LAYOUT];
    bool invalid = false;
    for (int32_t i = 0; i < placed; i++) {
      height[i] = (uint8_t)bits_get(b, 2);
      invalid |= height[i] > 2;
    }
    if (!invalid) {
      Placed moved[MAX_LAYOUT];
      int32_t n = 0;
      for (int32_t h = 0; h < 3; h++) {
        for (int32_t i = 0; i < placed; i++)
          if (height[i] == h) moved[n++] = layout[i];
        if (h == 0)
          for (int32_t i = placed; i < tags; i++) moved[n++] = layout[i];
      }
      memcpy(layout, moved, (size_t)tags * sizeof *layout);
    }
    comment -= 8 + 2 * placed;
  }
  b->at += comment;
  return tags;
}

// The element a frame's element of `type` and `tag` is. A PCE's layout maps
// by tag; an indexed configuration maps by position, whatever the tag says,
// taking the last single element as the LFE and the other way around, a
// pair in a mono configuration as stereo, and two singles in a stereo one
// as two channels, all as FFmpeg does.
static Element *element_for(AacDecoder *d, int32_t type, int32_t tag) {
  if (!d->channel_config) return d->by_tag[type][tag];
  if (!d->mapped && type == EL_CPE && d->channel_config == 1) {
    if (!layout_for_config(d, 2)) return NULL;
    d->ps = 0;
  }
  if (!d->mapped && type == EL_SCE && d->channel_config == 2) {
    static const Placed DUAL[2] = {{EL_SCE, 0, POS_FRONT}, {EL_SCE, 1, POS_FRONT}};
    if (!layout_apply(d, DUAL, 2)) return NULL;
    if (d->sbr) d->ps = -1;
  }
  const int32_t config = d->channel_config, m = d->mapped, last = TAGS_PER_CONFIG[config] - 1;
  int32_t at_type = -1, at = 0;
  switch (config) {
    case 14:
      if (m > 2 && ((type == EL_CPE && tag < 3) || (type == EL_LFE && tag < 1))) {
        at_type = type, at = tag;
        break;
      }
      [[fallthrough]];
    case 13:
      if (m > 3 && ((type == EL_CPE && tag < 8) || (type == EL_SCE && tag < 6) || (type == EL_LFE && tag < 2))) {
        at_type = type, at = tag;
        break;
      }
      [[fallthrough]];
    case 12:
    case 7:
      if (m == 3 && type == EL_CPE) {
        at_type = EL_CPE, at = 2;
        break;
      }
      [[fallthrough]];
    case 11:
      if (m == 3 && type == EL_SCE) {
        at_type = EL_SCE, at = 1;
        break;
      }
      [[fallthrough]];
    case 6:
      if (m == last && (type == EL_LFE || type == EL_SCE)) {
        at_type = EL_LFE, at = 0;
        break;
      }
      [[fallthrough]];
    case 5:
      if (m == 2 && type == EL_CPE) {
        at_type = EL_CPE, at = 1;
        break;
      }
      [[fallthrough]];
    case 4:
      if (m == last && (type == EL_LFE || type == EL_SCE)) {
        at_type = EL_SCE, at = 1;
        break;
      }
      if (m == 2 && config == 4 && type == EL_SCE) {
        at_type = EL_SCE, at = 1;
        break;
      }
      [[fallthrough]];
    case 3:
    case 2:
      if (m == (config != 2) && type == EL_CPE) {
        at_type = EL_CPE, at = 0;
        break;
      }
      if (m == 1 && config == 2 && type == EL_SCE) {
        at_type = EL_SCE, at = 1;
        break;
      }
      [[fallthrough]];
    case 1:
      if (!m && type == EL_SCE) at_type = EL_SCE, at = 0;
      break;
    default: break;
  }
  if (at_type < 0) return NULL;
  d->mapped++;
  return d->by_tag[type][tag] = d->elements[at_type][at];
}

static int32_t object_type_read(Bits *b) {
  const int32_t t = (int32_t)bits_get(b, 5);
  return t == 31 ? 32 + (int32_t)bits_get(b, 6) : t;
}

static int32_t rate_read(Bits *b, int32_t *index) {
  *index = (int32_t)bits_get(b, 4);
  return *index == 15 ? (int32_t)bits_get(b, 24) : RATES[*index];
}

// Section 1.6.2.1's AudioSpecificConfig. A backward-compatible stream may
// carry the SBR and PS signalling in a sync extension after the general
// audio config; FFmpeg looks for it bit by bit from the frame length flag
// on, before it reads the config itself.
static bool config_read(AacDecoder *d, const uint8_t *p, size_t len) {
  Bits b;
  bits_init(&b, p, len);
  d->object_type = object_type_read(&b);
  d->rate = rate_read(&b, &d->rate_index);
  const int32_t config = (int32_t)bits_get(&b, 4);
  d->sbr = d->ps = -1;
  if (d->object_type == AOT_SBR || d->object_type == AOT_PS) {
    d->unbuilt = d->object_type == AOT_PS ? "HE-AAC v2" : "HE-AAC";
    return false;
  }
  if (d->object_type == 17 || d->object_type == 19 || d->object_type == 23 || d->object_type == 39) {
    d->unbuilt = "ER AAC";
    return false;
  }
  if (d->object_type < AOT_MAIN || d->object_type > AOT_LTP) return false;
  if (d->rate_index > 12) return false;
  const int64_t general = b.at;
  bits_bit(&b);
  while (bits_left(&b) > 15) {
    if ((bits_window(&b) >> 53) != 0x2b7) {
      b.at++;
      continue;
    }
    bits_get(&b, 11);
    if (object_type_read(&b) == AOT_SBR && (d->sbr = bits_bit(&b)) == 1) {
      int32_t index;
      if (rate_read(&b, &index) == d->rate) d->sbr = -1;
    }
    if (bits_left(&b) > 11 && bits_get(&b, 11) == 0x548) d->ps = bits_bit(&b);
    break;
  }
  static const uint8_t CONFIG_CHANNELS[16] = {0, 1, 2, 3, 4, 5, 6, 8, 0, 0, 0, 7, 8, 0, 8, 0};
  if (!d->sbr) d->ps = 0;
  if ((d->ps == -1 && d->object_type != AOT_LC) || CONFIG_CHANNELS[config] > 1) d->ps = 0;
  b.at = general;
  d->framing = &FRAMINGS[bits_bit(&b)];
  if (bits_bit(&b)) bits_get(&b, 14);
  bits_bit(&b);
  Placed layout[MAX_LAYOUT];
  int32_t tags;
  if (config == 0) {
    bits_get(&b, 4);
    if ((tags = pce_read(&b, layout, 0)) < 0) return false;
  } else {
    if (config > 14 || !TAGS_PER_CONFIG[config]) return false;
    tags = 0;
  }
  const int32_t channels = config ? (config == 1 ? 1 : 2) : layout_channels(layout, tags);
  if (channels > 1) d->ps = 0;
  else if (d->sbr == 1 && d->ps == -1) d->ps = 1;
  if (config == 0) {
    d->channel_config = 0;
    if (!layout_apply(d, layout, tags)) return false;
  } else if (!layout_for_config(d, config)) {
    return false;
  }
  d->configured = true;
  return bits_left(&b) >= 0;
}

// ---- an individual channel stream -------------------------------------------------------------------

static void ltp_read(Bits *b, Ics *ics) {
  ics->ltp_lag = (int32_t)bits_get(b, 11);
  ics->ltp_coef = LTP_COEFS[bits_get(b, 3)];
  const int32_t bands = ics->max_sfb < LTP_BANDS ? ics->max_sfb : LTP_BANDS;
  for (int32_t sfb = 0; sfb < bands; sfb++) ics->ltp_used[sfb] = bits_bit(b);
}

static bool ics_info_read(AacDecoder *d, Bits *b, Ics *ics) {
  bits_bit(b);
  ics->window_sequence[1] = ics->window_sequence[0];
  ics->window_sequence[0] = (uint8_t)bits_get(b, 2);
  ics->kbd[1] = ics->kbd[0];
  ics->kbd[0] = bits_bit(b);
  ics->groups = 1;
  ics->group_len[0] = 1;
  if (ics->window_sequence[0] == EIGHT_SHORT) {
    ics->max_sfb = (uint8_t)bits_get(b, 4);
    for (int32_t i = 0; i < 7; i++) {
      if (bits_bit(b)) {
        ics->group_len[ics->groups - 1]++;
      } else {
        ics->groups++;
        ics->group_len[ics->groups - 1] = 1;
      }
    }
    ics->num_windows = 8;
    ics->swb = d->framing->swb_short[d->rate_index];
    ics->num_swb = d->framing->short_count[d->rate_index];
    ics->tns_bands = TNS_BANDS_SHORT[d->rate_index];
    ics->predictor = false;
  } else {
    ics->max_sfb = (uint8_t)bits_get(b, 6);
    ics->num_windows = 1;
    ics->swb = d->framing->swb_long[d->rate_index];
    ics->num_swb = d->framing->long_count[d->rate_index];
    ics->tns_bands = TNS_BANDS_LONG[d->rate_index];
    ics->predictor = bits_bit(b);
    ics->reset_group = 0;
    if (ics->predictor) {
      // Prediction is Main's and LTP's, and an LC stream carrying it fails.
      if (d->object_type == AOT_LC) return false;
      if (d->object_type == AOT_MAIN) {
        if (bits_bit(b)) {
          ics->reset_group = (uint8_t)bits_get(b, 5);
          if (ics->reset_group == 0 || ics->reset_group > 30) return false;
        }
        const int32_t bands = ics->max_sfb < PREDICTED_BANDS[d->rate_index] ? ics->max_sfb : PREDICTED_BANDS[d->rate_index];
        for (int32_t sfb = 0; sfb < bands; sfb++) ics->predicted[sfb] = bits_bit(b);
      } else if ((ics->ltp = bits_bit(b))) {
        ltp_read(b, ics);
      }
    }
  }
  if (ics->max_sfb > ics->num_swb) {
    ics->max_sfb = 0;
    return false;
  }
  return true;
}

static bool band_types_read(Bits *b, Channel *c) {
  const Ics *ics = &c->ics;
  const int32_t bits = ics->window_sequence[0] == EIGHT_SHORT ? 3 : 5, escape = (1 << bits) - 1;
  for (int32_t g = 0; g < ics->groups; g++) {
    int32_t k = 0;
    while (k < ics->max_sfb) {
      int32_t end = k, step;
      const int32_t type = (int32_t)bits_get(b, 4);
      if (type == BAND_RESERVED) return false;
      do {
        step = (int32_t)bits_get(b, bits);
        end += step;
        if (bits_left(b) < 0 || end > ics->max_sfb) return false;
      } while (step == escape);
      for (; k < end; k++) c->band_type[g * ics->max_sfb + k] = (uint8_t)type;
    }
  }
  return true;
}

// Each band's multiplier: the scalefactor's gain, the intensity position's
// scale, or the PNS energy's gain.
static bool scalefactors_read(Bits *b, Channel *c, int32_t global_gain) {
  const Ics *ics = &c->ics;
  int32_t gain = global_gain, noise = global_gain - 90, position = 0;
  bool first_noise = true;
  for (int32_t g = 0; g < ics->groups; g++) {
    for (int32_t sfb = 0; sfb < ics->max_sfb; sfb++) {
      const int32_t i = g * ics->max_sfb + sfb;
      switch (c->band_type[i]) {
        case BAND_ZERO: c->sf[i] = 0.0f; break;
        case BAND_INTENSITY:
        case BAND_INTENSITY2: {
          position += book_read(b, BOOKS[11]) - 60;
          const int32_t p = position < -155 ? -155 : position > 100 ? 100 : position;
          c->sf[i] = POW2_QUARTER[200 - p];
          break;
        }
        case BAND_NOISE: {
          if (first_noise) {
            noise += (int32_t)bits_get(b, 9) - 256;
            first_noise = false;
          } else {
            noise += book_read(b, BOOKS[11]) - 60;
          }
          const int32_t e = noise < -100 ? -100 : noise > 155 ? 155 : noise;
          c->sf[i] = POW2_QUARTER[200 + e];
          break;
        }
        default:
          gain += book_read(b, BOOKS[11]) - 60;
          if ((uint32_t)gain > 255) return false;
          c->sf[i] = POW2_QUARTER[200 + gain - 100];
          break;
      }
    }
  }
  return true;
}

typedef struct {
  int32_t count;
  int32_t pos[4];
  int32_t amp[4];
} Pulses;

static bool pulses_read(Bits *b, const Ics *ics, Pulses *p) {
  p->count = (int32_t)bits_get(b, 2) + 1;
  const int32_t band = (int32_t)bits_get(b, 6);
  if (band >= ics->num_swb) return false;
  const int32_t top = ics->swb[ics->num_swb];
  int32_t at = ics->swb[band];
  for (int32_t i = 0; i < p->count; i++) {
    at += (int32_t)bits_get(b, 5);
    if (at >= top) return false;
    p->pos[i] = at;
    p->amp[i] = (int32_t)bits_get(b, 4);
  }
  return true;
}

static bool tns_read(AacDecoder *d, Bits *b, Channel *c) {
  const Ics *ics = &c->ics;
  Tns *t = &c->tns;
  const bool shorts = ics->window_sequence[0] == EIGHT_SHORT;
  const int32_t most = shorts ? 7 : d->object_type == AOT_MAIN ? 20 : 12;
  for (int32_t w = 0; w < ics->num_windows; w++) {
    t->filters[w] = (uint8_t)bits_get(b, shorts ? 1 : 2);
    if (!t->filters[w]) continue;
    const int32_t res = (int32_t)bits_bit(b);
    for (int32_t f = 0; f < t->filters[w]; f++) {
      t->length[w][f] = (uint8_t)bits_get(b, shorts ? 4 : 6);
      t->order[w][f] = (uint8_t)bits_get(b, shorts ? 3 : 5);
      if (t->order[w][f] > most) {
        t->order[w][f] = 0;
        return false;
      }
      if (!t->order[w][f]) continue;
      t->down[w][f] = bits_bit(b);
      const int32_t compress = (int32_t)bits_bit(b), bits = res + 3 - compress;
      for (int32_t i = 0; i < t->order[w][f]; i++) t->coef[w][f][i] = TNS_COEF[res][compress][bits_get(b, bits)];
    }
  }
  return true;
}

// SSR's gain control, which FFmpeg reads past and does nothing with.
static void gain_control_skip(Bits *b, const Ics *ics) {
  static const uint8_t MODES[4][3] = {{1, 0, 5}, {2, 1, 2}, {8, 0, 2}, {2, 1, 5}};
  const uint8_t *mode = MODES[ics->window_sequence[0]];
  const int32_t bands = (int32_t)bits_get(b, 2);
  for (int32_t band = 0; band < bands; band++)
    for (int32_t w = 0; w < mode[0]; w++) {
      const int32_t adjusts = (int32_t)bits_get(b, 3);
      for (int32_t a = 0; a < adjusts; a++) bits_get(b, 4 + (w == 0 && mode[1] ? 4 : mode[2]));
    }
}

static inline uint32_t lcg(uint32_t x) { return x * 1664525u + 1013904223u; }

// The spectrum, dequantised and scaled, with PNS's noise drawn in as its
// bands are met, and the pulses added back in.
static bool spectrum_read(AacDecoder *d, Bits *b, Channel *c, const Pulses *pulses) {
  const Ics *ics = &c->ics;
  const uint16_t *swb = ics->swb;
  const int32_t per_window = 1024 / ics->num_windows;
  float *coef = c->coef;
  for (int32_t w = 0; w < ics->num_windows; w++)
    memset(coef + w * 128 + swb[ics->max_sfb], 0, sizeof(float) * (size_t)(per_window - swb[ics->max_sfb]));
  int32_t i = 0;
  float *group = coef;
  for (int32_t g = 0; g < ics->groups; g++) {
    for (int32_t sfb = 0; sfb < ics->max_sfb; sfb++, i++) {
      const int32_t type = c->band_type[i], width = swb[sfb + 1] - swb[sfb];
      float *band = group + swb[sfb];
      for (int32_t w = 0; w < ics->group_len[g]; w++, band += 128) {
        if (type == BAND_ZERO || type >= BAND_INTENSITY2) {
          memset(band, 0, sizeof(float) * (size_t)width);
        } else if (type == BAND_NOISE) {
          float energy = 0.0f;
          for (int32_t k = 0; k < width; k++) {
            d->random = lcg(d->random);
            band[k] = (float)(int32_t)d->random;
            energy += band[k] * band[k];
          }
          const float scale = c->sf[i] / sqrtf(energy);
          for (int32_t k = 0; k < width; k++) band[k] *= scale;
        } else {
          const Slot *book = BOOKS[type - 1];
          const float gain = c->sf[i];
          for (int32_t k = 0; k < width;) {
            const int32_t index = book_read(b, book);
            int32_t q[4], n;
            switch (type) {
              case 1:
              case 2:
                q[0] = index / 27 - 1, q[1] = index / 9 % 3 - 1, q[2] = index / 3 % 3 - 1, q[3] = index % 3 - 1, n = 4;
                break;
              case 3:
              case 4:
                q[0] = index / 27, q[1] = index / 9 % 3, q[2] = index / 3 % 3, q[3] = index % 3, n = 4;
                break;
              case 5:
              case 6: q[0] = index / 9 - 4, q[1] = index % 9 - 4, n = 2; break;
              case 7:
              case 8: q[0] = index / 8, q[1] = index % 8, n = 2; break;
              case 9:
              case 10: q[0] = index / 13, q[1] = index % 13, n = 2; break;
              default: q[0] = index / 17, q[1] = index % 17, n = 2; break;
            }
            if (type >= 3 && type != 5 && type != 6)
              for (int32_t j = 0; j < n; j++)
                if (q[j] && bits_bit(b)) q[j] = -q[j];
            if (type == BAND_ESCAPE)
              for (int32_t j = 0; j < 2; j++) {
                if (q[j] != 16 && q[j] != -16) continue;
                int32_t ones = 0;
                while (bits_bit(b)) ones++;
                if (ones > 8) return false;
                const int32_t v = (1 << (ones + 4)) + (int32_t)bits_get(b, ones + 4);
                q[j] = q[j] < 0 ? -v : v;
              }
            for (int32_t j = 0; j < n; j++) {
              const float m = POW43_TABLE[q[j] < 0 ? -q[j] : q[j]] * gain;
              band[k + j] = q[j] < 0 ? -m : m;
            }
            k += n;
          }
        }
      }
    }
    group += ics->group_len[g] * 128;
  }
  if (bits_left(b) < 0) return false;
  if (pulses) {
    int32_t band = 0;
    for (int32_t p = 0; p < pulses->count; p++) {
      const int32_t at = pulses->pos[p];
      while (swb[band + 1] <= at) band++;
      if (c->band_type[band] == BAND_NOISE || c->sf[band] == 0.0f) continue;
      const float gain = c->sf[band];
      float co = coef[at], q = (float)-pulses->amp[p];
      if (co != 0.0f) {
        co /= gain;
        q = co / sqrtf(sqrtf(fabsf(co))) + (co > 0 ? (float)pulses->amp[p] : (float)-pulses->amp[p]);
      }
      coef[at] = cbrtf(fabsf(q)) * q * gain;
    }
  }
  return true;
}

// ---- Main's prediction ------------------------------------------------------------------------------
//
// Section 4.6.7's backward-adaptive predictors, each state variable rounded
// to a sixteen-bit mantissa the way the standard says and FFmpeg does it,
// on the float's bits.

static inline float bits_to_float(uint32_t v) {
  float f;
  memcpy(&f, &v, sizeof f);
  return f;
}

static inline uint32_t float_to_bits(float f) {
  uint32_t v;
  memcpy(&v, &f, sizeof v);
  return v;
}

static inline float round16(float f) { return bits_to_float((float_to_bits(f) + 0x8000u) & 0xffff0000u); }

static inline float round16_even(float f) {
  const uint32_t v = float_to_bits(f);
  return bits_to_float((v + 0x7fffu + (v & 0x10000u >> 16)) & 0xffff0000u);
}

static inline float trunc16(float f) { return bits_to_float(float_to_bits(f) & 0xffff0000u); }

static void predictor_reset(Predictor *p) { *p = (Predictor){0.0f, 0.0f, 0.0f, 0.0f, 1.0f, 1.0f}; }

static void predict(Predictor *p, float *coef, bool output) {
  const float a = 0.953125f, alpha = 0.90625f;
  const float r0 = p->r0, r1 = p->r1, cor0 = p->cor0, cor1 = p->cor1, var0 = p->var0, var1 = p->var1;
  const float k1 = var0 > 1 ? cor0 * round16_even(a / var0) : 0;
  const float k2 = var1 > 1 ? cor1 * round16_even(a / var1) : 0;
  const float guess = round16(k1 * r0 + k2 * r1);
  if (output) *coef += guess;
  const float e0 = *coef, e1 = e0 - k1 * r0;
  p->cor1 = trunc16(alpha * cor1 + r1 * e1);
  p->var1 = trunc16(alpha * var1 + 0.5f * (r1 * r1 + e1 * e1));
  p->cor0 = trunc16(alpha * cor0 + r0 * e0);
  p->var0 = trunc16(alpha * var0 + 0.5f * (r0 * r0 + e0 * e0));
  p->r1 = trunc16(a * (r0 - k1 * e0));
  p->r0 = trunc16(a * e0);
}

static void prediction_apply(const AacDecoder *d, Channel *c) {
  Ics *ics = &c->ics;
  if (!ics->predictors_ready) {
    for (int32_t i = 0; i < PREDICTORS; i++) predictor_reset(&c->predictors[i]);
    ics->predictors_ready = true;
  }
  if (ics->window_sequence[0] == EIGHT_SHORT) {
    for (int32_t i = 0; i < PREDICTORS; i++) predictor_reset(&c->predictors[i]);
    return;
  }
  for (int32_t sfb = 0; sfb < PREDICTED_BANDS[d->rate_index]; sfb++)
    for (int32_t k = ics->swb[sfb]; k < ics->swb[sfb + 1]; k++)
      predict(&c->predictors[k], &c->coef[k], ics->predictor && ics->predicted[sfb]);
  if (ics->reset_group)
    for (int32_t i = ics->reset_group - 1; i < PREDICTORS; i += 30) predictor_reset(&c->predictors[i]);
}

static bool ics_read(AacDecoder *d, Bits *b, Channel *c, bool common_window) {
  const int32_t global_gain = (int32_t)bits_get(b, 8);
  if (!common_window && !ics_info_read(d, b, &c->ics)) return false;
  if (!band_types_read(b, c) || !scalefactors_read(b, c, global_gain)) return false;
  Pulses pulses;
  bool pulse = bits_bit(b);
  if (pulse) {
    if (c->ics.window_sequence[0] == EIGHT_SHORT || !pulses_read(b, &c->ics, &pulses)) return false;
  }
  c->tns_present = bits_bit(b);
  if (c->tns_present && !tns_read(d, b, c)) {
    c->tns_present = false;
    return false;
  }
  if (bits_bit(b)) gain_control_skip(b, &c->ics);
  if (!spectrum_read(d, b, c, pulse ? &pulses : NULL)) return false;
  if (d->object_type == AOT_MAIN && !common_window) prediction_apply(d, c);
  return true;
}

// ---- the stereo tools -------------------------------------------------------------------------------

static void mid_side(Element *e) {
  const Ics *ics = &e->ch[0].ics;
  float *l = e->ch[0].coef, *r = e->ch[1].coef;
  for (int32_t g = 0; g < ics->groups; g++) {
    for (int32_t sfb = 0; sfb < ics->max_sfb; sfb++) {
      const int32_t i = g * ics->max_sfb + sfb;
      if (!e->ms_mask[i] || e->ch[0].band_type[i] >= BAND_NOISE || e->ch[1].band_type[i] >= BAND_NOISE) continue;
      for (int32_t w = 0; w < ics->group_len[g]; w++)
        for (int32_t k = ics->swb[sfb]; k < ics->swb[sfb + 1]; k++) {
          const float m = l[w * 128 + k], s = r[w * 128 + k];
          l[w * 128 + k] = m + s;
          r[w * 128 + k] = m - s;
        }
    }
    l += ics->group_len[g] * 128;
    r += ics->group_len[g] * 128;
  }
}

static void intensity(Element *e, bool ms_present) {
  const Channel *right = &e->ch[1];
  const Ics *ics = &right->ics;
  const float *l = e->ch[0].coef;
  float *r = e->ch[1].coef;
  for (int32_t g = 0; g < ics->groups; g++) {
    for (int32_t sfb = 0; sfb < ics->max_sfb; sfb++) {
      const int32_t i = g * ics->max_sfb + sfb, type = right->band_type[i];
      if (type != BAND_INTENSITY && type != BAND_INTENSITY2) continue;
      int32_t sign = type == BAND_INTENSITY ? 1 : -1;
      if (ms_present && e->ms_mask[i]) sign = -sign;
      const float scale = (float)sign * right->sf[i];
      for (int32_t w = 0; w < ics->group_len[g]; w++)
        for (int32_t k = ics->swb[sfb]; k < ics->swb[sfb + 1]; k++) r[w * 128 + k] = l[w * 128 + k] * scale;
    }
    l += ics->group_len[g] * 128;
    r += ics->group_len[g] * 128;
  }
}

static bool cpe_read(AacDecoder *d, Bits *b, Element *e) {
  const bool common = bits_bit(b);
  int32_t ms_present = 0;
  if (common) {
    if (!ics_info_read(d, b, &e->ch[0].ics)) return false;
    const bool kbd = e->ch[1].ics.kbd[0];
    e->ch[1].ics = e->ch[0].ics;
    e->ch[1].ics.kbd[1] = kbd;
    if (e->ch[1].ics.predictor && d->object_type != AOT_MAIN && (e->ch[1].ics.ltp = bits_bit(b))) ltp_read(b, &e->ch[1].ics);
    ms_present = (int32_t)bits_get(b, 2);
    if (ms_present == 3) return false;
    const int32_t count = e->ch[0].ics.groups * e->ch[0].ics.max_sfb;
    if (ms_present == 1)
      for (int32_t i = 0; i < count; i++) e->ms_mask[i] = bits_bit(b);
    else if (ms_present == 2)
      memset(e->ms_mask, 1, (size_t)count);
  }
  if (!ics_read(d, b, &e->ch[0], common) || !ics_read(d, b, &e->ch[1], common)) return false;
  if (common) {
    if (ms_present) mid_side(e);
    if (d->object_type == AOT_MAIN) {
      prediction_apply(d, &e->ch[0]);
      prediction_apply(d, &e->ch[1]);
    }
  }
  intensity(e, ms_present != 0);
  return true;
}

// Table 4.8. Its gains are `scale` to the minus the coded value, the sign
// taken from the value's low bit where the element says so.
static bool cce_read(AacDecoder *d, Bits *b, Element *e) {
  static const float SCALES[4] = {1.09050773266525765921f, 1.18920711500272106672f, 1.41421356237309504880f, 2.0f};
  Coupling *k = &e->coupling;
  const bool independent = bits_bit(b);
  k->point = independent ? 2 : 0;
  k->targets = (int32_t)bits_get(b, 3) + 1;
  int32_t gains = 0;
  for (int32_t c = 0; c < k->targets; c++) {
    gains++;
    k->type[c] = bits_bit(b) ? EL_CPE : EL_SCE;
    k->tag[c] = (uint8_t)bits_get(b, 4);
    if (k->type[c] == EL_CPE) {
      k->select[c] = (uint8_t)bits_get(b, 2);
      if (k->select[c] == 3) gains++;
    } else {
      k->select[c] = 2;
    }
  }
  const bool domain = bits_bit(b);
  k->point += domain || independent;
  const bool sign = bits_bit(b);
  const float scale = SCALES[bits_get(b, 2)];
  Channel *c0 = &e->ch[0];
  if (!ics_read(d, b, c0, false)) return false;
  const Ics *ics = &c0->ics;
  for (int32_t c = 0; c < gains; c++) {
    bool common = true;
    int32_t gain = 0;
    float cached = 1.0f;
    if (c) {
      common = k->point == COUPLE_AFTER_IMDCT || bits_bit(b);
      gain = common ? book_read(b, BOOKS[11]) - 60 : 0;
      cached = powf(scale, (float)-gain);
    }
    if (k->point == COUPLE_AFTER_IMDCT) {
      k->gain[c][0] = cached;
      continue;
    }
    for (int32_t i = 0; i < ics->groups * ics->max_sfb; i++) {
      if (c0->band_type[i] == BAND_ZERO) continue;
      if (!common) {
        int32_t t = book_read(b, BOOKS[11]) - 60;
        if (t) {
          int32_t s = 1;
          t = gain += t;
          if (sign) {
            s -= 2 * (t & 1);
            t >>= 1;
          }
          cached = powf(scale, (float)-t) * (float)s;
        }
      }
      k->gain[c][i] = cached;
    }
  }
  return true;
}

// One coupling channel added into `dest` with its `g`th gains: band by
// band into the spectrum, over the coupling channel's own bands, or once
// over the output.
static void couple_one(const AacDecoder *d, Channel *dest, const Element *cce, int32_t g, int32_t point) {
  const Channel *src = &cce->ch[0];
  if (point == COUPLE_AFTER_IMDCT) {
    const float gain = cce->coupling.gain[g][0];
    for (int32_t i = 0; i < d->frame_samples; i++) dest->out[i] += src->out[i] * gain;
    return;
  }
  // FFmpeg declines dependent coupling in an LTP stream.
  if (d->object_type == AOT_LTP) return;
  const Ics *ics = &src->ics;
  float *to = dest->coef;
  const float *from = src->coef;
  int32_t i = 0;
  for (int32_t group = 0; group < ics->groups; group++) {
    for (int32_t sfb = 0; sfb < ics->max_sfb; sfb++, i++) {
      if (src->band_type[i] == BAND_ZERO) continue;
      const float gain = cce->coupling.gain[g][i];
      for (int32_t w = 0; w < ics->group_len[group]; w++)
        for (int32_t k = ics->swb[sfb]; k < ics->swb[sfb + 1]; k++) to[w * 128 + k] += gain * from[w * 128 + k];
    }
    to += ics->group_len[group] * 128;
    from += ics->group_len[group] * 128;
  }
}

// Each coupling channel coupled at `point` into the element FFmpeg keeps at
// `index` of `type`, the gains taken in the order the coupling channel lists
// its targets. A coupling channel not in this frame is coupled as it last
// was.
static void couple(AacDecoder *d, Element *target, int32_t type, int32_t index, int32_t point) {
  for (int32_t i = 0; i < MAX_TAGS; i++) {
    const Element *cce = d->elements[EL_CCE][i];
    if (!cce || cce->coupling.point != point) continue;
    const Coupling *k = &cce->coupling;
    int32_t g = 0;
    for (int32_t c = 0; c < k->targets; c++) {
      if (k->type[c] != type || k->tag[c] != index) {
        g += 1 + (k->select[c] == 3);
        continue;
      }
      if (k->select[c] != 1) {
        couple_one(d, &target->ch[0], cce, g, point);
        if (k->select[c] != 0) g++;
      }
      if (k->select[c] != 2) couple_one(d, &target->ch[1], cce, g++, point);
    }
  }
}

// ---- TNS and the filter bank ------------------------------------------------------------------------

// The TNS filters over `coef`: all-pole as a decoder undoes them, or the
// moving-average an encoder applies, which is what LTP's prediction needs.
static void tns_filter(float *coef, const Ics *ics, const Tns *t, bool decode) {
  const int32_t top_band = ics->tns_bands < ics->max_sfb ? ics->tns_bands : ics->max_sfb;
  if (!top_band) return;
  for (int32_t w = 0; w < ics->num_windows; w++) {
    int32_t bottom = ics->num_swb;
    for (int32_t f = 0; f < t->filters[w]; f++) {
      const int32_t top = bottom;
      bottom = top - t->length[w][f] > 0 ? top - t->length[w][f] : 0;
      const int32_t order = t->order[w][f];
      if (!order) continue;
      // The reflection coefficients stepped up into a direct form.
      float lpc[20];
      for (int32_t i = 0; i < order; i++) {
        const float r = t->coef[w][f][i];
        lpc[i] = r;
        for (int32_t j = 0; j < (i + 1) >> 1; j++) {
          const float front = lpc[j], back = lpc[i - 1 - j];
          lpc[j] = front + r * back;
          lpc[i - 1 - j] = back + r * front;
        }
      }
      int32_t start = ics->swb[bottom < top_band ? bottom : top_band];
      const int32_t end = ics->swb[top < top_band ? top : top_band], size = end - start;
      if (size <= 0) continue;
      int32_t step = 1;
      if (t->down[w][f]) {
        step = -1;
        start = end - 1;
      }
      float *x = coef + w * 128;
      if (decode) {
        for (int32_t m = 0; m < size; m++, start += step)
          for (int32_t i = 1; i <= (m < order ? m : order); i++) x[start] -= x[start - i * step] * lpc[i - 1];
      } else {
        float past[21];
        for (int32_t m = 0; m < size; m++, start += step) {
          past[0] = x[start];
          for (int32_t i = 1; i <= (m < order ? m : order); i++) x[start] += past[i] * lpc[i - 1];
          for (int32_t i = order; i > 0; i--) past[i] = past[i - 1];
        }
      }
    }
  }
}

// `out[n]` is `a[n] * fall[n] + b[n] * rise[n]` over a window's overlap,
// `a` the last transform's saved half and `b` this one's first, each read
// through the transform's symmetry.
static void overlap(float *out, const float *saved, const float *buf, const float *window, int32_t half) {
  for (int32_t i = 0; i < half; i++) {
    const float s = saved[i], x = buf[half - 1 - i], rise = window[i], fall = window[2 * half - 1 - i];
    out[i] = s * fall - x * rise;
    out[2 * half - 1 - i] = s * rise + x * fall;
  }
}

// `buf` is left holding the transform's middle half, which LTP reads.
static void filter_bank(const Framing *f, Channel *c, float *buf) {
  const Ics *ics = &c->ics;
  const int32_t n2 = f->n / 2, sh = f->n / 8, sh2 = sh / 2, flat = (f->n - sh) / 2;
  const float *shorts = ics->kbd[0] ? f->kbd_short : f->sine_short;
  const float *long_last = ics->kbd[1] ? f->kbd_long : f->sine_long;
  const float *short_last = ics->kbd[1] ? f->kbd_short : f->sine_short;
  float temp[128];
  float *out = c->out, *saved = c->saved;
  const uint8_t now = ics->window_sequence[0], last = ics->window_sequence[1];
  if (now == EIGHT_SHORT)
    for (int32_t w = 0; w < 8; w++) imdct_half(&f->short_t, buf + w * sh, c->coef + w * 128);
  else
    imdct_half(&f->long_t, buf, c->coef);
  // A long window after a long one overlaps over its whole half; anything
  // else is treated as a short window's overlap, which is what the start and
  // stop windows are and what FFmpeg makes of a sequence that skips them.
  if ((last == ONLY_LONG || last == LONG_STOP) && (now == ONLY_LONG || now == LONG_START)) {
    overlap(out, saved, buf, long_last, n2);
  } else {
    memcpy(out, saved, (size_t)flat * sizeof(float));
    if (now == EIGHT_SHORT) {
      overlap(out + flat, saved + flat, buf, short_last, sh2);
      for (int32_t w = 1; w < 4; w++) overlap(out + flat + w * sh, buf + (w - 1) * sh + sh2, buf + w * sh, shorts, sh2);
      overlap(temp, buf + 3 * sh + sh2, buf + 4 * sh, shorts, sh2);
      memcpy(out + flat + 4 * sh, temp, (size_t)sh2 * sizeof(float));
    } else {
      overlap(out + flat, saved + flat, buf, short_last, sh2);
      memcpy(out + flat + sh, buf + sh2, (size_t)flat * sizeof(float));
    }
  }
  if (now == EIGHT_SHORT) {
    memcpy(saved, temp + sh2, (size_t)sh2 * sizeof(float));
    for (int32_t w = 5; w < 8; w++) overlap(saved + sh2 + (w - 5) * sh, buf + (w - 1) * sh + sh2, buf + w * sh, shorts, sh2);
    memcpy(saved + flat, buf + 7 * sh + sh2, (size_t)sh2 * sizeof(float));
  } else if (now == LONG_START) {
    memcpy(saved, buf + n2, (size_t)flat * sizeof(float));
    memcpy(saved + flat, buf + 7 * sh + sh2, (size_t)sh2 * sizeof(float));
  } else {
    memcpy(saved, buf + n2, (size_t)n2 * sizeof(float));
  }
}

// ---- LTP --------------------------------------------------------------------------------------------
//
// Section 4.6.6: the last two frames' output, delayed by the lag and scaled,
// windowed as this frame's windows are, taken through a forward MDCT and
// TNS's forward filter, and added into the bands the frame asks for. Its
// windows are the 1024-sample ones whatever the frame's length, as FFmpeg's
// are.

static void ltp_apply(Channel *c) {
  const Ics *ics = &c->ics;
  const uint8_t now = ics->window_sequence[0];
  if (now == EIGHT_SHORT) return;
  const Framing *f = &FRAMINGS[0];
  const float *lw = ics->kbd[0] ? f->kbd_long : f->sine_long, *sw = ics->kbd[0] ? f->kbd_short : f->sine_short;
  const float *lw_last = ics->kbd[1] ? f->kbd_long : f->sine_long, *sw_last = ics->kbd[1] ? f->kbd_short : f->sine_short;
  float time[2048], spectrum[1024];
  const int32_t count = ics->ltp_lag < 1024 ? ics->ltp_lag + 1024 : 2048;
  for (int32_t i = 0; i < count; i++) time[i] = c->ltp_state[i + 2048 - ics->ltp_lag] * ics->ltp_coef;
  memset(time + count, 0, (size_t)(2048 - count) * sizeof(float));
  if (now != LONG_STOP) {
    for (int32_t i = 0; i < 1024; i++) time[i] *= lw_last[i];
  } else {
    memset(time, 0, 448 * sizeof(float));
    for (int32_t i = 0; i < 128; i++) time[448 + i] *= sw_last[i];
  }
  if (now != LONG_START) {
    for (int32_t i = 0; i < 1024; i++) time[1024 + i] *= lw[1023 - i];
  } else {
    for (int32_t i = 0; i < 128; i++) time[1472 + i] *= sw[127 - i];
    memset(time + 1600, 0, 448 * sizeof(float));
  }
  mdct_forward(spectrum, time);
  if (c->tns_present) tns_filter(spectrum, ics, &c->tns, false);
  const int32_t bands = ics->max_sfb < LTP_BANDS ? ics->max_sfb : LTP_BANDS;
  for (int32_t sfb = 0; sfb < bands; sfb++)
    if (ics->ltp_used[sfb])
      for (int32_t k = ics->swb[sfb]; k < ics->swb[sfb + 1]; k++) c->coef[k] += spectrum[k];
}

// The state moved on a frame: this frame's output, and the half of its
// transform the next frame overlaps, windowed down.
static void ltp_update(Channel *c, const float *buf) {
  const Ics *ics = &c->ics;
  const Framing *f = &FRAMINGS[0];
  const float *lw = ics->kbd[0] ? f->kbd_long : f->sine_long, *sw = ics->kbd[0] ? f->kbd_short : f->sine_short;
  float *state = c->ltp_state, *next = state + 2048;
  const uint8_t now = ics->window_sequence[0];
  memmove(state, state + 1024, 1024 * sizeof(float));
  if (now == EIGHT_SHORT || now == LONG_START) {
    if (now == EIGHT_SHORT) memcpy(next, c->saved, 512 * sizeof(float));
    else memcpy(next, buf + 512, 448 * sizeof(float));
    memset(next + 576, 0, 448 * sizeof(float));
    for (int32_t i = 0; i < 64; i++) next[448 + i] = buf[960 + i] * sw[127 - i];
    for (int32_t i = 0; i < 64; i++) next[512 + i] = buf[1023 - i] * sw[63 - i];
  } else {
    for (int32_t i = 0; i < 512; i++) next[i] = buf[512 + i] * lw[1023 - i];
    for (int32_t i = 0; i < 512; i++) next[512 + i] = buf[1023 - i] * lw[511 - i];
  }
  memcpy(state + 1024, c->out, 1024 * sizeof(float));
}

// ---- a frame ----------------------------------------------------------------------------------------

enum { EXT_FILL = 0, EXT_DYNAMIC_RANGE = 11, EXT_SBR_DATA = 13, EXT_SBR_DATA_CRC = 14 };

// Dynamic range control, which FFmpeg reads and applies none of. Answers
// the bytes it took, which is what the fill element's count goes down by.
static int32_t drc_read(Bits *b) {
  int32_t n = 1, bands = 1;
  if (bits_bit(b)) {
    bits_get(b, 8);
    n++;
  }
  if (bits_bit(b)) {
    int32_t excluded = 0;
    do {
      bits_get(b, 7);
      excluded += 7;
    } while (excluded < 64 - 7 && bits_bit(b));
    n += excluded / 7;
  }
  if (bits_bit(b)) {
    bands += (int32_t)bits_get(b, 4);
    bits_get(b, 4);
    n++;
    for (int32_t i = 0; i < bands; i++, n++) bits_get(b, 8);
  }
  if (bits_bit(b)) {
    bits_get(b, 8);
    n++;
  }
  for (int32_t i = 0; i < bands; i++, n++) bits_get(b, 8);
  return n;
}

// An encoder's fill text. FFmpeg drops the first 1024 samples of a stream
// whose fill says it came from libfaac, which wrote its delay into none.
static void fill_read(AacDecoder *d, Bits *b, int64_t len) {
  if (len >= 13 + 7 * 8) {
    bits_get(b, 13);
    len -= 13;
    char text[256];
    int32_t n = 0;
    for (; n + 1 < (int32_t)sizeof text && len >= 8; n++, len -= 8) text[n] = (char)bits_get(b, 8);
    text[n] = 0;
    const char *t = text;
    if (strncmp(t, "libfaac", 7) == 0) {
      t += 7;
      while (*t == ' ' || (*t >= '\t' && *t <= '\r')) t++;
      if (*t == '+' || *t == '-') t++;
      const char *digits = t;
      while (*t >= '0' && *t <= '9') t++;
      if (t > digits && *t == '.') {
        t++;
        while (*t == ' ' || (*t >= '\t' && *t <= '\r')) t++;
        if (*t == '+' || *t == '-') t++;
        if (*t >= '0' && *t <= '9') d->skip = 1024;
      }
    }
  }
  b->at += len;
}

// One payload of a fill element that has `count` bytes left: the bytes it
// took, or -1 where it stops the frame.
static int32_t extension_read(AacDecoder *d, Bits *b, int32_t count, bool after_audio) {
  const int32_t type = (int32_t)bits_get(b, 4);
  switch (type) {
    case EXT_SBR_DATA:
    case EXT_SBR_DATA_CRC:
      // Before any channel element FFmpeg reads nothing past the type; a
      // stream saying it has no SBR, or one whose SBR starts after its first
      // frame, has it passed over.
      if (!after_audio) return count;
      if (d->sbr == 0 || (d->sbr == -1 && d->locked)) {
        b->at += 8 * (int64_t)count - 4;
        return count;
      }
      d->unbuilt = "HE-AAC";
      return -1;
    case EXT_DYNAMIC_RANGE: return drc_read(b);
    case EXT_FILL: fill_read(d, b, 8 * (int64_t)count - 4); return count;
    default: b->at += 8 * (int64_t)count - 4; return count;
  }
}

static bool fill_skip(Bits *b, int32_t count) {
  if (bits_left(b) < 8 * (int64_t)count) return false;
  b->at += 8 * (int64_t)count;
  return true;
}

static bool dse_skip(Bits *b) {
  const bool align = bits_bit(b);
  int32_t count = (int32_t)bits_get(b, 8);
  if (count == 255) count += (int32_t)bits_get(b, 8);
  if (align) bits_align(b);
  return fill_skip(b, count);
}

static bool block_decode(AacDecoder *d, Bits *b) {
  const int64_t frame_start = b->at;
  bool audio = false, pce = false;
  d->mapped = 0;
  for (;;) {
    const int32_t type = (int32_t)bits_get(b, 3);
    if (type == EL_END) break;
    const int32_t tag = (int32_t)bits_get(b, 4);
    if (!d->output_count && type != EL_PCE) return false;
    if (type < EL_DSE) audio = true;
    switch (type) {
      case EL_SCE:
      case EL_LFE:
      case EL_CPE: {
        Element *e = element_for(d, type, tag);
        if (!e) return false;
        const bool ok = type == EL_CPE ? cpe_read(d, b, e) : ics_read(d, b, &e->ch[0], false);
        if (!ok) return false;
        e->present = true;
        break;
      }
      case EL_CCE: {
        Element *e = element_for(d, type, tag);
        if (!e || !cce_read(d, b, e)) return false;
        e->present = true;
        break;
      }
      case EL_DSE:
        if (!dse_skip(b)) return false;
        break;
      case EL_PCE: {
        // A second in one frame is a construct FFmpeg refuses.
        if (pce) return false;
        Placed layout[MAX_LAYOUT];
        const int32_t tags = pce_read(b, layout, frame_start);
        if (tags < 0 || !layout_apply(d, layout, tags)) return false;
        d->channel_config = 0;
        pce = true;
        break;
      }
      case EL_FIL: {
        int32_t count = tag;
        if (count == 15) count += (int32_t)bits_get(b, 8) - 1;
        if (bits_left(b) < 8 * (int64_t)count) return false;
        while (count > 0) {
          const int32_t took = extension_read(d, b, count, audio);
          if (took < 0) return false;
          count -= took;
        }
        break;
      }
    }
    if (bits_left(b) < 3) return false;
  }
  if (!audio) return true;
  d->frame_samples = d->framing->n;
  d->locked = true;
  for (int32_t type = EL_LFE; type >= EL_SCE; type--)
    for (int32_t index = 0; index < MAX_TAGS; index++) {
      Element *e = d->elements[type][index];
      if (!e || !e->present) continue;
      if (type <= EL_CPE) couple(d, e, type, index, COUPLE_BEFORE_TNS);
      if (d->object_type == AOT_LTP && e->ch[0].ics.predictor) {
        if (e->ch[0].ics.ltp) ltp_apply(&e->ch[0]);
        if (type == EL_CPE && e->ch[1].ics.ltp) ltp_apply(&e->ch[1]);
      }
      for (int32_t c = 0; c < 2; c++)
        if (e->ch[c].tns_present) tns_filter(e->ch[c].coef, &e->ch[c].ics, &e->ch[c].tns, true);
      if (type <= EL_CPE) couple(d, e, type, index, COUPLE_AFTER_TNS);
      if (type != EL_CCE || e->coupling.point == COUPLE_AFTER_IMDCT) {
        for (int32_t c = 0; c < (type == EL_CPE ? 2 : 1); c++) {
          filter_bank(d->framing, &e->ch[c], d->mdct);
          if (d->object_type == AOT_LTP) ltp_update(&e->ch[c], d->mdct);
        }
      }
      if (type <= EL_CCE) couple(d, e, type, index, COUPLE_AFTER_IMDCT);
      e->present = false;
    }
  return true;
}

static bool adts_read(AacDecoder *d, Bits *b) {
  bits_get(b, 12);
  bits_get(b, 3);
  const bool crc_absent = bits_bit(b);
  const int32_t object_type = (int32_t)bits_get(b, 2) + 1;
  const int32_t rate_index = (int32_t)bits_get(b, 4);
  if (!RATES[rate_index]) return false;
  bits_bit(b);
  const int32_t config = (int32_t)bits_get(b, 3);
  bits_get(b, 4);
  if (bits_get(b, 13) < 7) return false;
  bits_get(b, 11);
  bits_get(b, 2);
  if (rate_index > 12) return false;
  // A header like the last frame's keeps what that frame found of SBR.
  if (!d->locked || config != d->channel_config || RATES[rate_index] != d->rate) d->sbr = d->ps = -1;
  d->locked = false;
  if (config) {
    if (!layout_for_config(d, config)) return false;
  } else {
    d->channel_config = 0;
  }
  d->object_type = object_type;
  d->framing = &FRAMINGS[0];
  d->rate_index = rate_index;
  d->rate = RATES[rate_index];
  d->configured = true;
  if (!crc_absent) bits_get(b, 16);
  return true;
}

// ---- the interface ----------------------------------------------------------------------------------

static void tables_once(void) { tables_build(); }

// The sampling frequency index whose tables a rate uses, by the ranges of
// ISO/IEC 14496-3 table 4.82.
static int32_t rate_index_nearest(int32_t rate) {
  static const int32_t FLOORS[11] = {92017, 75132, 55426, 46009, 37566, 27713, 23004, 18783, 13856, 11502, 9391};
  for (int32_t i = 0; i < 11; i++)
    if (rate >= FLOORS[i]) return i;
  return 11;
}

AacDecoder *tsi_aac_open(const uint8_t *config, size_t len, int32_t rate, int32_t channels) {
  pthread_once(&TABLES_ONCE, tables_once);
  if (!TABLES_OK) return NULL;
  AacDecoder *d = calloc(1, sizeof *d);
  if (!d) return NULL;
  d->random = 0x1f2e3d4c;
  d->framing = &FRAMINGS[0];
  if (config && len) {
    if (!config_read(d, config, len)) d->configured = false;
  } else if (rate > 0) {
    static const int32_t CONFIGS[9] = {0, 1, 2, 3, 4, 5, 6, 11, 7};
    d->sbr = d->ps = -1;
    d->object_type = AOT_LC;
    d->rate = rate;
    d->rate_index = rate_index_nearest(rate);
    d->configured = channels >= 1 && channels <= 8 && CONFIGS[channels] <= 7 && layout_for_config(d, CONFIGS[channels]);
  }
  return d;
}

void tsi_aac_close(AacDecoder *d) {
  if (!d) return;
  for (int32_t type = 0; type < 4; type++)
    for (int32_t tag = 0; tag < MAX_TAGS; tag++) free(d->elements[type][tag]);
  free(d);
}

int32_t tsi_aac_decode(AacDecoder *d, const uint8_t *packet, size_t len) {
  if (d->unbuilt) return -1;
  Bits b;
  bits_init(&b, packet, len);
  if (len >= 2 && packet[0] == 0xff && (packet[1] & 0xf0) == 0xf0 && !adts_read(d, &b)) return -1;
  if (!d->configured) return -1;
  d->frame_samples = 0;
  d->out_offset = 0;
  if (!block_decode(d, &b)) return -1;
  if (d->skip > 0 && d->frame_samples) {
    const int32_t k = d->skip < d->frame_samples ? d->skip : d->frame_samples;
    d->skip -= k;
    d->out_offset = k;
    return d->frame_samples - k;
  }
  return d->frame_samples;
}

const float *tsi_aac_channel(const AacDecoder *d, int32_t channel) {
  const Source s = d->outputs[channel];
  const Element *e = d->elements[s.type][s.index];
  return e ? e->ch[s.which].out + d->out_offset : NULL;
}

int32_t tsi_aac_channels(const AacDecoder *d) { return d->output_count; }
int32_t tsi_aac_rate(const AacDecoder *d) { return d->rate; }
const char *tsi_aac_unbuilt(const AacDecoder *d) { return d->unbuilt; }
