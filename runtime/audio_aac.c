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

#include <float.h>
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

enum { ROOT_BITS = 9, SLOT_POOL = 29696 };

// A root slot holds a codeword of up to `ROOT_BITS` or, with `len` zero, the
// subtable its longer codewords continue in, indexed by the next `sub` bits.
typedef struct {
  uint16_t value;
  uint8_t len;
  uint8_t sub;
} Slot;

static Slot SLOTS[SLOT_POOL];
static const Slot *BOOKS[32];

// Answers the pool's next free slot, or past its end where the book did not
// fit, which `TABLES_OK` refuses every stream for.
static int32_t book_build(int32_t used, const uint32_t *codes, int32_t count) {
  if (used + (1 << ROOT_BITS) > SLOT_POOL) return SLOT_POOL + 1;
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
    if (used + (1 << deepest[prefix]) > SLOT_POOL) return SLOT_POOL + 1;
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
// The QMF banks' prototype, all 640 of it.
static float SBR_WINDOW[640];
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
// The QMF banks' DCT-IVs: the analysis at the sixteen-bit scale the
// standard's arithmetic assumes, times two and negated as FFmpeg folds it,
// and the synthesis back down by 64 and that scale.
static Imdct QMF_ANALYSIS, QMF_SYNTHESIS;
static Cpx TWIDDLE_POOL[512 + 64 + 480 + 60 + 32];
static Cpx IMDCT_POOL[2 * (512 + 64 + 480 + 60) + 1024 + 2 * 64];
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
  pool += 1024;
  dct4_plan(&QMF_ANALYSIS, 64, -2.0 * 32768.0, twiddles, pool);
  dct4_plan(&QMF_SYNTHESIS, 64, 1.0 / (64.0 * 32768.0), twiddles, pool + 64);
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
  static const uint32_t *const DELTAS[20] = {
      SBR_ENV_15_TIME,     SBR_ENV_15_FREQ, SBR_BALANCE_15_TIME, SBR_BALANCE_15_FREQ, SBR_ENV_30_TIME, SBR_ENV_30_FREQ,
      SBR_BALANCE_30_TIME, SBR_BALANCE_30_FREQ, SBR_NOISE_TIME,  SBR_NOISE_BALANCE_TIME, PS_IID_TIME,   PS_IID_FREQ,
      PS_ICC_TIME,         PS_ICC_FREQ,     PS_IID_FINE_TIME,    PS_IID_FINE_FREQ,       PS_IPD_TIME,   PS_IPD_FREQ,
      PS_OPD_TIME,         PS_OPD_FREQ,
  };
  static const int32_t DELTA_COUNTS[20] = {121, 121, 49, 49, 63, 63, 25, 25, 63, 25, 29, 29, 15, 15, 61, 61, 8, 8, 8, 8};
  for (int32_t i = 0; i < 20; i++) {
    BOOKS[12 + i] = SLOTS + used;
    used = book_build(used, DELTAS[i], DELTA_COUNTS[i]);
  }
  for (int32_t i = 0; i <= 320; i++) SBR_WINDOW[i] = SBR_WINDOW_HALF[i];
  for (int32_t i = 321; i < 640; i++) SBR_WINDOW[i] = SBR_WINDOW_HALF[640 - i];
  // The two coefficients the mirror negates.
  SBR_WINDOW[384] = -SBR_WINDOW[384];
  SBR_WINDOW[512] = -SBR_WINDOW[512];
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
  // Made the first time SBR reaches the element.
  struct Sbr *sbr;
} Element;

static void sbr_free(struct Sbr *s);

static void element_free(Element *e) {
  if (!e) return;
  sbr_free(e->sbr);
  free(e);
}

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
  // The rate SBR doubles the core's to, and the rate the last frame came
  // out at.
  int32_t ext_rate, out_rate;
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
      element_free(d->elements[p.type][at]);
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
  d->ext_rate = 0;
  bool explicit = false;
  // An MP3 in an MP4 under object type 29 looks like this, and FFmpeg
  // reads that as not parametric stereo.
  const uint64_t w = bits_window(&b);
  if (d->object_type == AOT_SBR || (d->object_type == AOT_PS && !((w >> 61) & 3 && !((w >> 55) & 0x3f)))) {
    if (d->object_type == AOT_PS) d->ps = 1;
    d->sbr = 1;
    explicit = true;
    int32_t index;
    d->ext_rate = rate_read(&b, &index);
    d->object_type = object_type_read(&b);
  }
  if (d->object_type == 17 || d->object_type == 19 || d->object_type == 23 || d->object_type == 39) {
    d->unbuilt = "ER AAC";
    return false;
  }
  if (d->object_type < AOT_MAIN || d->object_type > AOT_LTP) return false;
  if (d->rate_index > 12) return false;
  const int64_t general = b.at;
  bits_bit(&b);
  while (!explicit && bits_left(&b) > 15) {
    if ((bits_window(&b) >> 53) != 0x2b7) {
      b.at++;
      continue;
    }
    bits_get(&b, 11);
    if (object_type_read(&b) == AOT_SBR && (d->sbr = bits_bit(&b)) == 1) {
      int32_t index;
      if ((d->ext_rate = rate_read(&b, &index)) == d->rate) d->sbr = -1;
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

// ---- SBR: the bitstream -----------------------------------------------------------------------------
//
// Section 4.6.18's spectral band replication, which FFmpeg decodes in its
// own float arithmetic and whose numbers a page has: every constant below
// that is not the standard's is FFmpeg's, and says so where it is.

enum { SBR_FIXFIX, SBR_FIXVAR, SBR_VARFIX, SBR_VARVAR };
enum { SBR_SYNTHESIS_SIZE = (1280 - 128) * 2, SBR_ANALYSIS_SIZE = 1312 };

typedef struct {
  uint8_t start_freq, stop_freq, xover_band, freq_scale, alter_scale, noise_bands;
} SbrSpectrum;

typedef struct {
  int32_t frame_class, num_env, num_noise;
  bool add_harmonic_flag, amp_res;
  uint8_t freq_res[9], df_env[9], df_noise[2], invf[2][5], add_harmonic[48];
  // The last frame's l_A and this frame's.
  int32_t e_a[2];
  float bw[5];
  float analysis[SBR_ANALYSIS_SIZE];
  float synthesis[SBR_SYNTHESIS_SIZE];
  int32_t synthesis_offset;
  float W[2][32][32][2];
  int32_t y_pos;
  float Y[2][38][64][2];
  float g_temp[42][48], q_temp[42][48];
  uint8_t s_indexmapped[9][48];
  uint8_t env_q[9][48];
  float env[9][48];
  uint8_t noise_q[3][5];
  float noise[3][5];
  uint8_t t_env[9], t_env_old, t_q[3];
  uint32_t index_noise, index_sine;
} SbrChannel;

typedef struct Sbr {
  int32_t sample_rate;
  bool start, ready, reset, kx_m_pushed;
  int32_t id_aac, coupling;
  bool amp_res_header;
  SbrSpectrum spectrum;
  uint32_t limiter_bands, limiter_gains, interpol_freq, smoothing_mode;
  int32_t k[3], kx[2], m[2], n_master, n[2], n_q, n_lim;
  uint16_t f_master[49], f_low[25], f_high[49], f_noise[6], f_lim[30];
  int32_t patches;
  uint8_t patch_width[6], patch_start[6];
  SbrChannel ch[2];
  float X_low[32][40][2], X_high[64][40][2], X[2][2][38][64];
  float alpha0[64][2], alpha1[64][2];
  float e_origmapped[8][48], q_mapped[8][48], e_curr[8][48], q_m[8][48], s_m[8][48], gain[8][48];
  uint8_t s_mapped[8][48];
  // Made the first time a stream that may carry parametric stereo does.
  struct Ps *ps;
} Sbr;

static void sbr_free(Sbr *s) {
  if (!s) return;
  free(s->ps);
  free(s);
}

// Pure upsampling until the next header: the QMF banks and nothing between.
static void sbr_off(Sbr *s) {
  s->start = false;
  s->ready = false;
  s->kx[1] = 32;
  s->m[1] = 0;
  s->ch[0].e_a[1] = s->ch[1].e_a[1] = -1;
  memset(&s->spectrum, 0xff, sizeof s->spectrum);
}

static Sbr *sbr_new(void) {
  Sbr *s = calloc(1, sizeof *s);
  if (!s) return NULL;
  s->kx[0] = s->kx[1];
  sbr_off(s);
  s->ch[0].synthesis_offset = s->ch[1].synthesis_offset = SBR_SYNTHESIS_SIZE - (1280 - 128);
  return s;
}

static int cmp_u16(const void *a, const void *b) {
  return (int32_t)*(const uint16_t *)a - (int32_t)*(const uint16_t *)b;
}

static int cmp_i16(const void *a, const void *b) { return *(const int16_t *)a - *(const int16_t *)b; }

// Section 4.6.18.3.2's limiter bands, in FFmpeg's float comparison.
static void sbr_limiter_table(Sbr *s) {
  if (!s->limiter_bands) {
    s->f_lim[0] = s->f_low[0];
    s->f_lim[1] = s->f_low[s->n[0]];
    s->n_lim = 1;
    return;
  }
  static const float WARPED[3] = {1.32715174233856803909f, 1.18509277094158210129f, 1.11987160404675912501f};
  const float per_octave = WARPED[s->limiter_bands - 1];
  int16_t borders[7];
  borders[0] = (int16_t)s->kx[1];
  for (int32_t k = 1; k <= s->patches; k++) borders[k] = (int16_t)(borders[k - 1] + s->patch_width[k - 1]);
  memcpy(s->f_lim, s->f_low, (size_t)(s->n[0] + 1) * sizeof *s->f_lim);
  for (int32_t k = 1; k < s->patches; k++) s->f_lim[s->n[0] + k] = (uint16_t)borders[k];
  qsort(s->f_lim, (size_t)(s->patches + s->n[0]), sizeof *s->f_lim, cmp_u16);
  s->n_lim = s->n[0] + s->patches - 1;
  uint16_t *in = s->f_lim + 1, *out = s->f_lim;
  while (out < s->f_lim + s->n_lim) {
    bool in_border = false, out_border = false;
    for (int32_t k = 0; k <= s->patches; k++) {
      in_border |= borders[k] == *in;
      out_border |= borders[k] == *out;
    }
    if (*in >= *out * per_octave) {
      *++out = *in++;
    } else if (*in == *out || !in_border) {
      in++;
      s->n_lim--;
    } else if (!out_border) {
      *out = *in++;
      s->n_lim--;
    } else {
      *++out = *in++;
    }
  }
}

static bool sbr_header_read(Sbr *s, Bits *b) {
  const SbrSpectrum old = s->spectrum;
  const uint32_t old_limiter = s->limiter_bands;
  s->start = true;
  s->ready = false;
  s->amp_res_header = bits_bit(b);
  s->spectrum.start_freq = (uint8_t)bits_get(b, 4);
  s->spectrum.stop_freq = (uint8_t)bits_get(b, 4);
  s->spectrum.xover_band = (uint8_t)bits_get(b, 3);
  bits_get(b, 2);
  const bool extra_1 = bits_bit(b), extra_2 = bits_bit(b);
  if (extra_1) {
    s->spectrum.freq_scale = (uint8_t)bits_get(b, 2);
    s->spectrum.alter_scale = (uint8_t)bits_bit(b);
    s->spectrum.noise_bands = (uint8_t)bits_get(b, 2);
  } else {
    s->spectrum.freq_scale = 2;
    s->spectrum.alter_scale = 1;
    s->spectrum.noise_bands = 2;
  }
  if (memcmp(&old, &s->spectrum, sizeof old)) s->reset = true;
  if (extra_2) {
    s->limiter_bands = bits_get(b, 2);
    s->limiter_gains = bits_get(b, 2);
    s->interpol_freq = bits_get(b, 1);
    s->smoothing_mode = bits_get(b, 1);
  } else {
    s->limiter_bands = 2;
    s->limiter_gains = 2;
    s->interpol_freq = 1;
    s->smoothing_mode = 1;
  }
  if (s->limiter_bands != old_limiter && !s->reset) sbr_limiter_table(s);
  return true;
}

// `num` band widths from `start` to `stop` on a logarithmic scale, as
// FFmpeg computes them in float.
static void sbr_bands(int16_t *bands, int32_t start, int32_t stop, int32_t num) {
  const float base = powf((float)stop / (float)start, 1.0f / (float)num);
  float product = (float)start;
  int32_t previous = start;
  for (int32_t k = 0; k < num - 1; k++) {
    product *= base;
    const int32_t present = (int32_t)lrintf(product);
    bands[k] = (int16_t)(present - previous);
    previous = present;
  }
  bands[num - 1] = (int16_t)(stop - previous);
}

// Section 4.6.18.3.2's master table.
static bool sbr_master(Sbr *s) {
  static const int8_t OFFSETS[6][16] = {
      {-8, -7, -6, -5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7},    {-5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13},
      {-5, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16},     {-6, -4, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16},
      {-4, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16, 20},     {-2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16, 20, 24},
  };
  const SbrSpectrum *sp = &s->spectrum;
  const int32_t rate = s->sample_rate;
  const int8_t *offset;
  switch (rate) {
    case 16000: offset = OFFSETS[0]; break;
    case 22050: offset = OFFSETS[1]; break;
    case 24000: offset = OFFSETS[2]; break;
    case 32000: offset = OFFSETS[3]; break;
    case 44100: case 48000: case 64000: offset = OFFSETS[4]; break;
    case 88200: case 96000: case 128000: case 176400: case 192000: offset = OFFSETS[5]; break;
    default: return false;
  }
  const int32_t floor_hz = rate < 32000 ? 3000 : rate < 64000 ? 4000 : 5000;
  const int32_t start_min = ((floor_hz << 7) + (rate >> 1)) / rate, stop_min = ((floor_hz << 8) + (rate >> 1)) / rate;
  s->k[0] = start_min + offset[sp->start_freq];
  if (sp->stop_freq < 14) {
    int16_t stop_dk[13];
    s->k[2] = stop_min;
    sbr_bands(stop_dk, stop_min, 64, 13);
    qsort(stop_dk, 13, sizeof *stop_dk, cmp_i16);
    for (int32_t k = 0; k < sp->stop_freq; k++) s->k[2] += stop_dk[k];
  } else if (sp->stop_freq == 14) {
    s->k[2] = 2 * s->k[0];
  } else {
    s->k[2] = 3 * s->k[0];
  }
  if (s->k[2] > 64) s->k[2] = 64;
  const int32_t most = rate <= 32000 ? 48 : rate == 44100 ? 35 : rate >= 48000 ? 32 : 0;
  if (s->k[2] - s->k[0] > most) return false;
  if (!sp->freq_scale) {
    const int32_t dk = sp->alter_scale + 1;
    s->n_master = ((s->k[2] - s->k[0] + (dk & 2)) >> dk) << 1;
    if (s->n_master <= 0 || sp->xover_band >= s->n_master) return false;
    for (int32_t k = 1; k <= s->n_master; k++) s->f_master[k] = (uint16_t)dk;
    const int32_t left = s->k[2] - s->k[0] - s->n_master * dk;
    if (left < 0) {
      s->f_master[1]--;
      s->f_master[2] = (uint16_t)(s->f_master[2] - (left < -1));
    } else if (left) {
      s->f_master[s->n_master]++;
    }
    s->f_master[0] = (uint16_t)s->k[0];
    for (int32_t k = 1; k <= s->n_master; k++) s->f_master[k] = (uint16_t)(s->f_master[k] + s->f_master[k - 1]);
    return true;
  }
  const int32_t half_bands = 7 - sp->freq_scale;
  const bool two_regions = 49 * s->k[2] > 110 * s->k[0];
  s->k[1] = two_regions ? 2 * s->k[0] : s->k[2];
  const int32_t bands0 = (int32_t)lrintf((float)half_bands * log2f((float)s->k[1] / (float)s->k[0])) * 2;
  if (bands0 <= 0) return false;
  int16_t vk0[49];
  vk0[0] = 0;
  sbr_bands(vk0 + 1, s->k[0], s->k[1], bands0);
  qsort(vk0 + 1, (size_t)bands0, sizeof *vk0, cmp_i16);
  const int32_t vdk0_max = vk0[bands0];
  vk0[0] = (int16_t)s->k[0];
  for (int32_t k = 1; k <= bands0; k++) {
    if (vk0[k] <= 0) return false;
    vk0[k] = (int16_t)(vk0[k] + vk0[k - 1]);
  }
  if (!two_regions) {
    s->n_master = bands0;
    if (sp->xover_band >= s->n_master) return false;
    for (int32_t k = 0; k <= bands0; k++) s->f_master[k] = (uint16_t)vk0[k];
    return true;
  }
  const float invwarp = sp->alter_scale ? 0.76923076923076923077f : 1.0f;
  const int32_t bands1 = (int32_t)lrintf((float)half_bands * invwarp * log2f((float)s->k[2] / (float)s->k[1])) * 2;
  int16_t vk1[49];
  sbr_bands(vk1 + 1, s->k[1], s->k[2], bands1);
  int32_t vdk1_min = vk1[1];
  for (int32_t k = 2; k <= bands1; k++)
    if (vk1[k] < vdk1_min) vdk1_min = vk1[k];
  if (vdk1_min < vdk0_max) {
    qsort(vk1 + 1, (size_t)bands1, sizeof *vk1, cmp_i16);
    const int32_t move = vdk0_max - vk1[1] < (vk1[bands1] - vk1[1]) >> 1 ? vdk0_max - vk1[1] : (vk1[bands1] - vk1[1]) >> 1;
    vk1[1] = (int16_t)(vk1[1] + move);
    vk1[bands1] = (int16_t)(vk1[bands1] - move);
  }
  qsort(vk1 + 1, (size_t)bands1, sizeof *vk1, cmp_i16);
  vk1[0] = (int16_t)s->k[1];
  for (int32_t k = 1; k <= bands1; k++) {
    if (vk1[k] <= 0) return false;
    vk1[k] = (int16_t)(vk1[k] + vk1[k - 1]);
  }
  s->n_master = bands0 + bands1;
  if (sp->xover_band >= s->n_master) return false;
  for (int32_t k = 0; k <= bands0; k++) s->f_master[k] = (uint16_t)vk0[k];
  for (int32_t k = 1; k <= bands1; k++) s->f_master[bands0 + k] = (uint16_t)vk1[k];
  return true;
}

// Section 4.6.18.6.3's patches.
static bool sbr_patches(Sbr *s) {
  int32_t msb = s->k[0], usb = s->kx[1], k, sb = 0, last_k = -1, last_msb = -1;
  const int32_t goal = ((1000 << 11) + (s->sample_rate >> 1)) / s->sample_rate;
  s->patches = 0;
  if (goal < s->kx[1] + s->m[1]) {
    for (k = 0; s->f_master[k] < goal; k++) {}
  } else {
    k = s->n_master;
  }
  do {
    int32_t odd = 0;
    if (k == last_k && msb == last_msb) return false;
    last_k = k;
    last_msb = msb;
    for (int32_t i = k; i == k || sb > s->k[0] - 1 + msb - odd; i--) {
      sb = s->f_master[i];
      odd = (sb + s->k[0]) & 1;
    }
    // Six patches is one more than the standard allows, and a conformance
    // stream has them, so FFmpeg refuses only a seventh.
    if (s->patches > 5) return false;
    s->patch_width[s->patches] = (uint8_t)(sb - usb > 0 ? sb - usb : 0);
    s->patch_start[s->patches] = (uint8_t)(s->k[0] - odd - s->patch_width[s->patches]);
    if (s->patch_width[s->patches] > 0) {
      usb = sb;
      msb = sb;
      s->patches++;
    } else {
      msb = s->kx[1];
    }
    if (s->f_master[k] - sb < 3) k = s->n_master;
  } while (sb != s->kx[1] + s->m[1]);
  if (s->patches > 1 && s->patch_width[s->patches - 1] < 3) s->patches--;
  return true;
}

// Section 4.6.18.3.2's derived tables.
static bool sbr_derived(Sbr *s) {
  const int32_t xover = s->spectrum.xover_band;
  s->n[1] = s->n_master - xover;
  s->n[0] = (s->n[1] + 1) >> 1;
  memcpy(s->f_high, &s->f_master[xover], (size_t)(s->n[1] + 1) * sizeof *s->f_high);
  s->m[1] = s->f_high[s->n[1]] - s->f_high[0];
  s->kx[1] = s->f_high[0];
  if (s->kx[1] + s->m[1] > 64 || s->kx[1] > 32) return false;
  s->f_low[0] = s->f_high[0];
  const int32_t odd = s->n[1] & 1;
  for (int32_t k = 1; k <= s->n[0]; k++) s->f_low[k] = s->f_high[2 * k - odd];
  s->n_q = (int32_t)lrintf((float)s->spectrum.noise_bands * log2f((float)s->k[2] / (float)s->kx[1]));
  if (s->n_q < 1) s->n_q = 1;
  if (s->n_q > 5) {
    s->n_q = 1;
    return false;
  }
  s->f_noise[0] = s->f_low[0];
  for (int32_t k = 1, at = 0; k <= s->n_q; k++) {
    at += (s->n[0] - at) / (s->n_q + 1 - k);
    s->f_noise[k] = s->f_low[at];
  }
  if (!sbr_patches(s)) return false;
  sbr_limiter_table(s);
  s->ch[0].index_noise = s->ch[1].index_noise = 0;
  return true;
}

static void sbr_reset(Sbr *s) {
  if (!sbr_master(s) || !sbr_derived(s)) sbr_off(s);
}

// Section 4.6.18.3.3's time grid.
static bool sbr_grid_read(Sbr *s, Bits *b, SbrChannel *c, int32_t slots) {
  static const uint8_t CEIL_LOG2[6] = {0, 1, 2, 2, 3, 3};
  int32_t pointer = 0, trail = slots, lead, trailing;
  const int32_t num_env_old = c->num_env;
  c->freq_res[0] = c->freq_res[c->num_env];
  c->amp_res = s->amp_res_header;
  c->t_env_old = c->t_env[num_env_old];
  const int32_t frame_class = (int32_t)bits_get(b, 2);
  switch (frame_class) {
    case SBR_FIXFIX: {
      const int32_t num_env = 1 << bits_get(b, 2);
      if (num_env > 5) return false;
      c->num_env = num_env;
      lead = num_env - 1;
      if (num_env == 1) c->amp_res = false;
      c->t_env[0] = 0;
      c->t_env[num_env] = (uint8_t)trail;
      trail = (trail + (num_env >> 1)) / num_env;
      for (int32_t i = 0; i < lead; i++) c->t_env[i + 1] = (uint8_t)(c->t_env[i] + trail);
      c->freq_res[1] = (uint8_t)bits_bit(b);
      for (int32_t i = 1; i < num_env; i++) c->freq_res[i + 1] = c->freq_res[1];
      break;
    }
    case SBR_FIXVAR:
      trail += (int32_t)bits_get(b, 2);
      trailing = (int32_t)bits_get(b, 2);
      c->num_env = trailing + 1;
      c->t_env[0] = 0;
      c->t_env[c->num_env] = (uint8_t)trail;
      for (int32_t i = 0; i < trailing; i++)
        c->t_env[c->num_env - 1 - i] = (uint8_t)(c->t_env[c->num_env - i] - 2 * (int32_t)bits_get(b, 2) - 2);
      pointer = (int32_t)bits_get(b, CEIL_LOG2[c->num_env]);
      for (int32_t i = 0; i < c->num_env; i++) c->freq_res[c->num_env - i] = (uint8_t)bits_bit(b);
      break;
    case SBR_VARFIX:
      c->t_env[0] = (uint8_t)bits_get(b, 2);
      lead = (int32_t)bits_get(b, 2);
      c->num_env = lead + 1;
      c->t_env[c->num_env] = (uint8_t)trail;
      for (int32_t i = 0; i < lead; i++) c->t_env[i + 1] = (uint8_t)(c->t_env[i] + 2 * (int32_t)bits_get(b, 2) + 2);
      pointer = (int32_t)bits_get(b, CEIL_LOG2[c->num_env]);
      for (int32_t i = 0; i < c->num_env; i++) c->freq_res[i + 1] = (uint8_t)bits_bit(b);
      break;
    default: {
      c->t_env[0] = (uint8_t)bits_get(b, 2);
      trail += (int32_t)bits_get(b, 2);
      lead = (int32_t)bits_get(b, 2);
      trailing = (int32_t)bits_get(b, 2);
      const int32_t num_env = lead + trailing + 1;
      if (num_env > 5) return false;
      c->num_env = num_env;
      c->t_env[num_env] = (uint8_t)trail;
      for (int32_t i = 0; i < lead; i++) c->t_env[i + 1] = (uint8_t)(c->t_env[i] + 2 * (int32_t)bits_get(b, 2) + 2);
      for (int32_t i = 0; i < trailing; i++)
        c->t_env[num_env - 1 - i] = (uint8_t)(c->t_env[num_env - i] - 2 * (int32_t)bits_get(b, 2) - 2);
      pointer = (int32_t)bits_get(b, CEIL_LOG2[num_env]);
      for (int32_t i = 0; i < num_env; i++) c->freq_res[i + 1] = (uint8_t)bits_bit(b);
      break;
    }
  }
  c->frame_class = frame_class;
  if (pointer > c->num_env + 1) return false;
  for (int32_t i = 1; i <= c->num_env; i++)
    if (c->t_env[i - 1] >= c->t_env[i]) return false;
  c->num_noise = (c->num_env > 1) + 1;
  c->t_q[0] = c->t_env[0];
  c->t_q[c->num_noise] = c->t_env[c->num_env];
  if (c->num_noise > 1) {
    int32_t at;
    if (frame_class == SBR_FIXFIX) at = c->num_env >> 1;
    else if (frame_class & 1) at = c->num_env - (pointer - 1 > 1 ? pointer - 1 : 1);
    else at = !pointer ? 1 : pointer == 1 ? c->num_env - 1 : pointer - 1;
    c->t_q[1] = c->t_env[at];
  }
  c->e_a[0] = -(c->e_a[1] != num_env_old);
  c->e_a[1] = -1;
  if ((frame_class & 1) && pointer) c->e_a[1] = c->num_env + 1 - pointer;
  else if (frame_class == SBR_VARFIX && pointer > 1) c->e_a[1] = pointer - 1;
  return true;
}

// The second channel's grid where coupling shares the first's; what was
// the last frame's stays the second channel's own.
static void sbr_grid_copy(SbrChannel *to, const SbrChannel *from) {
  to->freq_res[0] = to->freq_res[to->num_env];
  to->t_env_old = to->t_env[to->num_env];
  to->e_a[0] = -(to->e_a[1] != to->num_env);
  memcpy(to->freq_res + 1, from->freq_res + 1, sizeof to->freq_res - 1);
  memcpy(to->t_env, from->t_env, sizeof to->t_env);
  memcpy(to->t_q, from->t_q, sizeof to->t_q);
  to->num_env = from->num_env;
  to->amp_res = from->amp_res;
  to->num_noise = from->num_noise;
  to->frame_class = from->frame_class;
  to->e_a[1] = from->e_a[1];
}

static void sbr_dtdf_read(Bits *b, SbrChannel *c) {
  for (int32_t i = 0; i < c->num_env; i++) c->df_env[i] = (uint8_t)bits_bit(b);
  for (int32_t i = 0; i < c->num_noise; i++) c->df_noise[i] = (uint8_t)bits_bit(b);
}

static void sbr_invf_read(const Sbr *s, Bits *b, SbrChannel *c) {
  memcpy(c->invf[1], c->invf[0], 5);
  for (int32_t i = 0; i < s->n_q; i++) c->invf[0][i] = (uint8_t)bits_get(b, 2);
}

enum {
  BOOK_ENV_15_TIME = 12, BOOK_ENV_15_FREQ, BOOK_BALANCE_15_TIME, BOOK_BALANCE_15_FREQ, BOOK_ENV_30_TIME,
  BOOK_ENV_30_FREQ, BOOK_BALANCE_30_TIME, BOOK_BALANCE_30_FREQ, BOOK_NOISE_TIME, BOOK_NOISE_BALANCE_TIME,
  BOOK_PS_IID_TIME, BOOK_PS_IID_FREQ, BOOK_PS_ICC_TIME, BOOK_PS_ICC_FREQ, BOOK_PS_IID_FINE_TIME,
  BOOK_PS_IID_FINE_FREQ, BOOK_PS_IPD_TIME, BOOK_PS_IPD_FREQ, BOOK_PS_OPD_TIME, BOOK_PS_OPD_FREQ, BOOK_COUNT,
};

// The least delta each book codes, which its index is offset by.
static const int8_t BOOK_LEAST[BOOK_COUNT] = {
    [BOOK_ENV_15_TIME] = -60, [BOOK_ENV_15_FREQ] = -60, [BOOK_BALANCE_15_TIME] = -24, [BOOK_BALANCE_15_FREQ] = -24,
    [BOOK_ENV_30_TIME] = -31, [BOOK_ENV_30_FREQ] = -31, [BOOK_BALANCE_30_TIME] = -12, [BOOK_BALANCE_30_FREQ] = -12,
    [BOOK_NOISE_TIME] = -31,  [BOOK_NOISE_BALANCE_TIME] = -12, [BOOK_PS_IID_TIME] = -14, [BOOK_PS_IID_FREQ] = -14,
    [BOOK_PS_ICC_TIME] = -7,  [BOOK_PS_ICC_FREQ] = -7, [BOOK_PS_IID_FINE_TIME] = -30, [BOOK_PS_IID_FINE_FREQ] = -30,
};

static inline int32_t delta_read(Bits *b, int32_t book) { return book_read(b, BOOKS[book]) + BOOK_LEAST[book]; }

// Section 4.6.18.3.4's envelope, each value in FFmpeg's unsigned byte and
// held to 0..127.
static bool sbr_envelope_read(Sbr *s, Bits *b, SbrChannel *c, int32_t ch) {
  const bool balance = s->coupling && ch;
  const int32_t delta = balance + 1, odd = s->n[1] & 1;
  int32_t bits, time, freq;
  if (balance) {
    bits = c->amp_res ? 5 : 6;
    time = c->amp_res ? BOOK_BALANCE_30_TIME : BOOK_BALANCE_15_TIME;
    freq = c->amp_res ? BOOK_BALANCE_30_FREQ : BOOK_BALANCE_15_FREQ;
  } else {
    bits = c->amp_res ? 6 : 7;
    time = c->amp_res ? BOOK_ENV_30_TIME : BOOK_ENV_15_TIME;
    freq = c->amp_res ? BOOK_ENV_30_FREQ : BOOK_ENV_15_FREQ;
  }
  for (int32_t i = 0; i < c->num_env; i++) {
    const int32_t count = s->n[c->freq_res[i + 1]];
    if (c->df_env[i]) {
      for (int32_t j = 0; j < count; j++) {
        int32_t k = j;
        if (c->freq_res[i + 1] != c->freq_res[i]) k = c->freq_res[i + 1] ? (j + odd) >> 1 : j ? 2 * j - odd : 0;
        const int32_t v = c->env_q[i][k] + delta * delta_read(b, time);
        if ((uint32_t)(uint8_t)v > 127) return false;
        c->env_q[i + 1][j] = (uint8_t)v;
      }
    } else {
      c->env_q[i + 1][0] = (uint8_t)(delta * (int32_t)bits_get(b, bits));
      for (int32_t j = 1; j < count; j++) {
        const int32_t v = c->env_q[i + 1][j - 1] + delta * delta_read(b, freq);
        if ((uint32_t)(uint8_t)v > 127) return false;
        c->env_q[i + 1][j] = (uint8_t)v;
      }
    }
  }
  memcpy(c->env_q[0], c->env_q[c->num_env], sizeof c->env_q[0]);
  return true;
}

static bool sbr_noise_read(Sbr *s, Bits *b, SbrChannel *c, int32_t ch) {
  const bool balance = s->coupling && ch;
  const int32_t delta = balance + 1;
  const int32_t time = balance ? BOOK_NOISE_BALANCE_TIME : BOOK_NOISE_TIME;
  const int32_t freq = balance ? BOOK_BALANCE_30_FREQ : BOOK_ENV_30_FREQ;
  for (int32_t i = 0; i < c->num_noise; i++) {
    if (c->df_noise[i]) {
      for (int32_t j = 0; j < s->n_q; j++) {
        const int32_t v = c->noise_q[i][j] + delta * delta_read(b, time);
        if ((uint32_t)(uint8_t)v > 30) return false;
        c->noise_q[i + 1][j] = (uint8_t)v;
      }
    } else {
      c->noise_q[i + 1][0] = (uint8_t)(delta * (int32_t)bits_get(b, 5));
      for (int32_t j = 1; j < s->n_q; j++) {
        const int32_t v = c->noise_q[i + 1][j - 1] + delta * delta_read(b, freq);
        if ((uint32_t)(uint8_t)v > 30) return false;
        c->noise_q[i + 1][j] = (uint8_t)v;
      }
    }
  }
  memcpy(c->noise_q[0], c->noise_q[c->num_noise], sizeof c->noise_q[0]);
  return true;
}

static void sbr_harmonics_read(const Sbr *s, Bits *b, SbrChannel *c) {
  if ((c->add_harmonic_flag = bits_bit(b)))
    for (int32_t i = 0; i < s->n[1]; i++) c->add_harmonic[i] = (uint8_t)bits_bit(b);
}

// ---- SBR: the processing ----------------------------------------------------------------------------

// Section 4.6.18.3.5's dequantisation, each power of two exact and each
// odd half-step FFmpeg's float times a double root of two.
static void sbr_dequantise(Sbr *s, int32_t id) {
  static const double HALF_STEP[2] = {1.0, 1.41421356237309504880};
  if (id == EL_CPE && s->coupling) {
    SbrChannel *l = &s->ch[0], *r = &s->ch[1];
    const int32_t pan = l->amp_res ? 12 : 24;
    for (int32_t e = 1; e <= l->num_env; e++)
      for (int32_t k = 0; k < s->n[l->freq_res[e]]; k++) {
        float t1, t2;
        const int32_t q0 = l->env_q[e][k], q1 = r->env_q[e][k];
        if (l->amp_res) {
          t1 = ldexpf(1.0f, q0 + 7);
          t2 = ldexpf(1.0f, pan - q1);
        } else {
          t1 = (float)((double)ldexpf(1.0f, (q0 >> 1) + 7) * HALF_STEP[q0 & 1]);
          t2 = (float)((double)ldexpf(1.0f, (pan - q1) >> 1) * HALF_STEP[(pan - q1) & 1]);
        }
        if (t1 > 1e20f) t1 = 1;
        const float f = t1 / (1.0f + t2);
        l->env[e][k] = f;
        r->env[e][k] = f * t2;
      }
    for (int32_t e = 1; e <= l->num_noise; e++)
      for (int32_t k = 0; k < s->n_q; k++) {
        const float t1 = ldexpf(1.0f, 6 - l->noise_q[e][k] + 1), t2 = ldexpf(1.0f, 12 - r->noise_q[e][k]);
        const float f = t1 / (1.0f + t2);
        l->noise[e][k] = f;
        r->noise[e][k] = f * t2;
      }
    return;
  }
  for (int32_t ch = 0; ch < (id == EL_CPE) + 1; ch++) {
    SbrChannel *c = &s->ch[ch];
    for (int32_t e = 1; e <= c->num_env; e++)
      for (int32_t k = 0; k < s->n[c->freq_res[e]]; k++) {
        const int32_t q = c->env_q[e][k];
        float v = c->amp_res ? ldexpf(1.0f, q + 6) : (float)((double)ldexpf(1.0f, (q >> 1) + 6) * HALF_STEP[q & 1]);
        if (v > 1e20f) v = 1;
        c->env[e][k] = v;
      }
    for (int32_t e = 1; e <= c->num_noise; e++)
      for (int32_t k = 0; k < s->n_q; k++) c->noise[e][k] = ldexpf(1.0f, 6 - c->noise_q[e][k]);
  }
}

// Section 4.6.18.4.1's analysis bank over one channel's slots of input,
// arranged as FFmpeg arranges it: the window, the five-fold sum, a shuffle
// into a DCT-IV, and the complex subbands shuffled back out.
static void sbr_analysis(SbrChannel *c, const float *in, int32_t slots) {
  float *x = c->analysis;
  const int32_t n = slots * 64;
  memmove(x, x + n, (320 - 32) * sizeof(float));
  memcpy(x + 288, in, (size_t)n * sizeof(float));
  float(*W)[32][2] = c->W[c->y_pos];
  for (int32_t l = 0; l < slots * 2; l++, x += 32) {
    float z[128], u[64], windowed[320];
    for (int32_t i = 0; i < 320; i++) windowed[i] = SBR_WINDOW[2 * i] * x[319 - i];
    for (int32_t k = 0; k < 64; k++)
      z[k] = windowed[k] + windowed[k + 64] + windowed[k + 128] + windowed[k + 192] + windowed[k + 256];
    z[64] = z[0];
    z[65] = z[1];
    for (int32_t k = 1; k < 31; k += 2) {
      z[64 + 2 * k] = -z[64 - k];
      z[64 + 2 * k + 1] = z[k + 1];
      z[64 + 2 * k + 2] = -z[63 - k];
      z[64 + 2 * k + 3] = z[k + 2];
    }
    z[64 + 62] = -z[64 - 31];
    z[64 + 63] = z[32];
    dct4(&QMF_ANALYSIS, u, z + 64);
    for (int32_t k = 0; k < 32; k++) {
      W[l][k][0] = -u[k];
      W[l][k][1] = u[63 - k];
    }
  }
}

// The low band the HF generator reads: this frame's slots from 8 on, and
// the last frame's last eight before them.
static void sbr_low_band(Sbr *s, const SbrChannel *c, int32_t slots) {
  const int32_t frame = slots * 2;
  memset(s->X_low, 0, sizeof s->X_low);
  for (int32_t k = 0; k < s->kx[1]; k++)
    for (int32_t i = 8; i < frame + 8; i++) {
      s->X_low[k][i][0] = c->W[c->y_pos][i - 8][k][0];
      s->X_low[k][i][1] = c->W[c->y_pos][i - 8][k][1];
    }
  for (int32_t k = 0; k < s->kx[0]; k++)
    for (int32_t i = 0; i < 8; i++) {
      s->X_low[k][i][0] = c->W[1 - c->y_pos][i + frame - 8][k][0];
      s->X_low[k][i][1] = c->W[1 - c->y_pos][i + frame - 8][k][1];
    }
}

// Section 4.6.18.6.2's covariance, summed as FFmpeg's SSE kernel sums it:
// each product's real and imaginary halves in lanes of their own, the edge
// terms added lane by lane, and the lanes combined last. SBR's prediction
// amplifies a change in the last bit of these to the sixth decimal of the
// output, so the order is kept rather than the C one.
static void sbr_covariance(const float x[40][2], float phi[3][2][2]) {
  float s0[2], s1[4], s2[4];
  s2[0] = x[0][0] * x[2][0];
  s2[1] = x[0][1] * x[2][1];
  s2[2] = x[0][0] * x[2][1];
  s2[3] = x[0][1] * x[2][0];
  s1[0] = x[1][0] * x[2][0];
  s1[1] = x[1][1] * x[2][1];
  s1[2] = x[1][0] * x[2][1];
  s1[3] = x[1][1] * x[2][0];
  s2[0] += x[1][0] * x[3][0];
  s2[1] += x[1][1] * x[3][1];
  s2[2] += x[1][0] * x[3][1];
  s2[3] += x[1][1] * x[3][0];
  s0[0] = x[1][0] * x[1][0];
  s0[1] = x[1][1] * x[1][1];
  for (int32_t i = 2; i < 38; i++) {
    s1[0] += x[i][0] * x[i + 1][0];
    s1[1] += x[i][1] * x[i + 1][1];
    s1[2] += x[i][0] * x[i + 1][1];
    s1[3] += x[i][1] * x[i + 1][0];
    s2[0] += x[i][0] * x[i + 2][0];
    s2[1] += x[i][1] * x[i + 2][1];
    s2[2] += x[i][0] * x[i + 2][1];
    s2[3] += x[i][1] * x[i + 2][0];
    s0[0] += x[i][0] * x[i][0];
    s0[1] += x[i][1] * x[i][1];
  }
  phi[0][0][0] = (s1[0] + x[38][0] * x[39][0]) + (s1[1] + x[38][1] * x[39][1]);
  phi[0][0][1] = (s1[2] + x[38][0] * x[39][1]) - (s1[3] + x[38][1] * x[39][0]);
  phi[0][1][0] = s2[0] + s2[1];
  phi[0][1][1] = s2[2] - s2[3];
  phi[1][1][0] = (s1[0] + x[0][0] * x[1][0]) + (s1[1] + x[0][1] * x[1][1]);
  phi[1][1][1] = (s1[2] + x[0][0] * x[1][1]) - (s1[3] + x[0][1] * x[1][0]);
  phi[2][1][0] = (s0[0] + x[0][0] * x[0][0]) + (s0[1] + x[0][1] * x[0][1]);
  phi[1][0][0] = (s0[0] + x[38][0] * x[38][0]) + (s0[1] + x[38][1] * x[38][1]);
}

// The prediction coefficients for each low subband. FFmpeg divides the
// determinant's second term by 1.000001 and drops a filter whose
// coefficients reach a magnitude of four.
static void sbr_inverse_filter(Sbr *s) {
  for (int32_t k = 0; k < s->k[0]; k++) {
    float phi[3][2][2];
    sbr_covariance((const float(*)[2])s->X_low[k], phi);
    float *a0 = s->alpha0[k], *a1 = s->alpha1[k];
    const float dk = phi[2][1][0] * phi[1][0][0] - (phi[1][1][0] * phi[1][1][0] + phi[1][1][1] * phi[1][1][1]) / 1.000001f;
    if (!dk) {
      a1[0] = a1[1] = 0;
    } else {
      const float re = phi[0][0][0] * phi[1][1][0] - phi[0][0][1] * phi[1][1][1] - phi[0][1][0] * phi[1][0][0];
      const float im = phi[0][0][0] * phi[1][1][1] + phi[0][0][1] * phi[1][1][0] - phi[0][1][1] * phi[1][0][0];
      a1[0] = re / dk;
      a1[1] = im / dk;
    }
    if (!phi[1][0][0]) {
      a0[0] = a0[1] = 0;
    } else {
      const float re = phi[0][0][0] + a1[0] * phi[1][1][0] + a1[1] * phi[1][1][1];
      const float im = phi[0][0][1] + a1[1] * phi[1][1][0] - a1[0] * phi[1][1][1];
      a0[0] = -re / phi[1][0][0];
      a0[1] = -im / phi[1][0][0];
    }
    if (a1[0] * a1[0] + a1[1] * a1[1] >= 16.0f || a0[0] * a0[0] + a0[1] * a0[1] >= 16.0f) a1[0] = a1[1] = a0[0] = a0[1] = 0;
  }
}

static void sbr_chirp(const Sbr *s, SbrChannel *c) {
  static const float LEVELS[4] = {0.0f, 0.75f, 0.9f, 0.98f};
  for (int32_t i = 0; i < s->n_q; i++) {
    float bw = c->invf[0][i] + c->invf[1][i] == 1 ? 0.6f : LEVELS[c->invf[0][i]];
    bw = bw < c->bw[i] ? 0.75f * bw + 0.25f * c->bw[i] : 0.90625f * bw + 0.09375f * c->bw[i];
    c->bw[i] = bw < 0.015625f ? 0.0f : bw;
  }
}

// Section 4.6.18.6.3's high band: each patch's subbands filtered from the
// low band over the frame's envelopes.
static bool sbr_high_band(Sbr *s, const SbrChannel *c) {
  int32_t k = s->kx[1], g = 0;
  const int32_t start = 2 * c->t_env[0] + 2, end = 2 * c->t_env[c->num_env] + 2;
  for (int32_t j = 0; j < s->patches; j++)
    for (int32_t x = 0; x < s->patch_width[j]; x++, k++) {
      const int32_t p = s->patch_start[j] + x;
      while (g <= s->n_q && k >= s->f_noise[g]) g++;
      g--;
      if (g < 0) return false;
      const float bw = c->bw[g];
      const float a[4] = {s->alpha1[p][0] * bw * bw, s->alpha1[p][1] * bw * bw, s->alpha0[p][0] * bw, s->alpha0[p][1] * bw};
      float(*hi)[2] = s->X_high[k];
      const float(*lo)[2] = (const float(*)[2])s->X_low[p];
      // Associated as FFmpeg's SSE kernel associates it.
      for (int32_t i = start; i < end; i++) {
        hi[i][0] = ((-lo[i - 1][1] * a[3] + -lo[i - 2][1] * a[1]) + lo[i][0]) + (lo[i - 2][0] * a[0] + lo[i - 1][0] * a[2]);
        hi[i][1] = ((lo[i - 1][0] * a[3] + lo[i - 2][0] * a[1]) + lo[i][1]) + (lo[i - 2][1] * a[0] + lo[i - 1][1] * a[2]);
      }
    }
  if (k < s->m[1] + s->kx[1]) memset(s->X_high + k, 0, (size_t)(s->m[1] + s->kx[1] - k) * sizeof *s->X_high);
  return true;
}

// Section 4.6.18.7.2's mapping of the envelopes, noise floors and added
// sinusoids onto the high band's subbands.
static bool sbr_map(Sbr *s, SbrChannel *c) {
  memset(c->s_indexmapped[1], 0, 7 * sizeof c->s_indexmapped[1]);
  for (int32_t e = 0; e < c->num_env; e++) {
    const int32_t count = s->n[c->freq_res[e + 1]];
    const uint16_t *table = c->freq_res[e + 1] ? s->f_high : s->f_low;
    if (s->kx[1] != table[0]) {
      sbr_off(s);
      return false;
    }
    for (int32_t i = 0; i < count; i++)
      for (int32_t m = table[i]; m < table[i + 1]; m++) s->e_origmapped[e][m - s->kx[1]] = c->env[e + 1][i];
    const int32_t k = c->num_noise > 1 && c->t_env[e] >= c->t_q[1];
    for (int32_t i = 0; i < s->n_q; i++)
      for (int32_t m = s->f_noise[i]; m < s->f_noise[i + 1]; m++) s->q_mapped[e][m - s->kx[1]] = c->noise[k + 1][i];
    for (int32_t i = 0; i < s->n[1]; i++)
      if (c->add_harmonic_flag) {
        const int32_t mid = (s->f_high[i] + s->f_high[i + 1]) >> 1;
        c->s_indexmapped[e + 1][mid - s->kx[1]] =
            (uint8_t)(c->add_harmonic[i] * (e >= c->e_a[1] || c->s_indexmapped[0][mid - s->kx[1]] == 1));
      }
    for (int32_t i = 0; i < count; i++) {
      uint8_t present = 0;
      for (int32_t m = table[i]; m < table[i + 1]; m++)
        if (c->s_indexmapped[e + 1][m - s->kx[1]]) {
          present = 1;
          break;
        }
      memset(&s->s_mapped[e][table[i] - s->kx[1]], present, (size_t)(table[i + 1] - table[i]));
    }
  }
  memcpy(c->s_indexmapped[0], c->s_indexmapped[c->num_env], sizeof c->s_indexmapped[0]);
  return true;
}

// The energy of `n` complex values, in the four lanes and two accumulators
// FFmpeg's SSE kernel sums them in.
static float sum_square(const float (*x)[2], int32_t n) {
  const float *f = &x[0][0];
  float a[4] = {0}, b[4] = {0};
  int32_t at = 0;
  for (int32_t block = 0; block < n >> 3; block++, at += 16)
    for (int32_t j = 0; j < 4; j++) {
      a[j] += f[at + j] * f[at + j];
      b[j] += f[at + 4 + j] * f[at + 4 + j];
      a[j] += f[at + 8 + j] * f[at + 8 + j];
      b[j] += f[at + 12 + j] * f[at + 12 + j];
    }
  for (int32_t rest = (n & 7) >> 1; rest > 0; rest--, at += 4)
    for (int32_t j = 0; j < 4; j++) a[j] += f[at + j] * f[at + j];
  for (int32_t j = 0; j < 4; j++) a[j] += b[j];
  return (a[1] + a[3]) + (a[0] + a[2]);
}

// Section 4.6.18.7.3's estimate of the high band's energy.
static void sbr_estimate(Sbr *s, const SbrChannel *c) {
  const int32_t kx = s->kx[1];
  for (int32_t e = 0; e < c->num_env; e++) {
    const int32_t lo = c->t_env[e] * 2 + 2, hi = c->t_env[e + 1] * 2 + 2;
    if (lo >= 40) return;
    if (s->interpol_freq) {
      const float per = 0.5f / (float)(c->t_env[e + 1] - c->t_env[e]);
      for (int32_t m = 0; m < s->m[1]; m++) s->e_curr[e][m] = sum_square((const float(*)[2])s->X_high[m + kx] + lo, hi - lo) * per;
    } else {
      const uint16_t *table = c->freq_res[e + 1] ? s->f_high : s->f_low;
      const int32_t size = 2 * (c->t_env[e + 1] - c->t_env[e]);
      for (int32_t p = 0; p < s->n[c->freq_res[e + 1]]; p++) {
        float sum = 0.0f;
        const int32_t den = size * (table[p + 1] - table[p]);
        for (int32_t k = table[p]; k < table[p + 1]; k++) sum += sum_square((const float(*)[2])s->X_high[k] + lo, hi - lo);
        sum /= (float)den;
        for (int32_t k = table[p]; k < table[p + 1]; k++) s->e_curr[e][k - kx] = sum;
      }
    }
  }
}

// Section 4.6.18.7.4's gains, with FFmpeg's guards: FLT_MIN added to each
// gain, FLT_EPSILON either side of a limiter band's ratio, and the limit
// held under 100000.
static void sbr_gains(Sbr *s, const SbrChannel *c) {
  static const float LIMITS[4] = {0.70795f, 1.0f, 1.41254f, 10000000000.0f};
  for (int32_t e = 0; e < c->num_env; e++) {
    const bool delta = !(e == c->e_a[1] || e == c->e_a[0]);
    for (int32_t k = 0; k < s->n_lim; k++) {
      const int32_t from = s->f_lim[k] - s->kx[1], to = s->f_lim[k + 1] - s->kx[1];
      for (int32_t m = from; m < to; m++) {
        const float t = s->e_origmapped[e][m] / (1.0f + s->q_mapped[e][m]);
        s->q_m[e][m] = sqrtf(t * s->q_mapped[e][m]);
        s->s_m[e][m] = sqrtf(t * (float)c->s_indexmapped[e + 1][m]);
        if (!s->s_mapped[e][m])
          s->gain[e][m] = sqrtf(s->e_origmapped[e][m] / ((1.0f + s->e_curr[e][m]) * (1.0f + s->q_mapped[e][m] * (float)delta)));
        else
          s->gain[e][m] = sqrtf(s->e_origmapped[e][m] * s->q_mapped[e][m] / ((1.0f + s->e_curr[e][m]) * (1.0f + s->q_mapped[e][m])));
        s->gain[e][m] += FLT_MIN;
      }
      float orig = 0.0f, curr = 0.0f;
      for (int32_t m = from; m < to; m++) {
        orig += s->e_origmapped[e][m];
        curr += s->e_curr[e][m];
      }
      float gain_max = LIMITS[s->limiter_gains] * sqrtf((FLT_EPSILON + orig) / (FLT_EPSILON + curr));
      if (gain_max > 100000.f) gain_max = 100000.f;
      for (int32_t m = from; m < to; m++) {
        const float q_max = s->q_m[e][m] * gain_max / s->gain[e][m];
        if (q_max < s->q_m[e][m]) s->q_m[e][m] = q_max;
        if (gain_max < s->gain[e][m]) s->gain[e][m] = gain_max;
      }
      orig = curr = 0.0f;
      for (int32_t m = from; m < to; m++) {
        orig += s->e_origmapped[e][m];
        curr += s->e_curr[e][m] * s->gain[e][m] * s->gain[e][m] + s->s_m[e][m] * s->s_m[e][m] +
                (float)(delta && !s->s_m[e][m]) * s->q_m[e][m] * s->q_m[e][m];
      }
      float boost = sqrtf((FLT_EPSILON + orig) / (FLT_EPSILON + curr));
      if (boost > 1.584893192f) boost = 1.584893192f;
      for (int32_t m = from; m < to; m++) {
        s->gain[e][m] *= boost;
        s->q_m[e][m] *= boost;
        s->s_m[e][m] *= boost;
      }
    }
  }
}

// Section 4.6.18.7.5's assembly: the gains smoothed over time where the
// smoothing mode asks, the high band scaled by them, and noise or a
// sinusoid added in each subband.
static void sbr_assemble(Sbr *s, SbrChannel *c) {
  static const float SMOOTH[5] = {0.33333333333333f, 0.30150283239582f, 0.21816949906249f, 0.11516383427084f,
                                  0.03183050093751f};
  const int32_t h_sl = 4 * !s->smoothing_mode, kx = s->kx[1], m_max = s->m[1];
  float(*Y)[64][2] = c->Y[c->y_pos];
  uint32_t noise = c->index_noise, sine = c->index_sine;
  if (s->reset) {
    for (int32_t i = 0; i < h_sl; i++) {
      memcpy(c->g_temp[i + 2 * c->t_env[0]], s->gain[0], (size_t)m_max * sizeof(float));
      memcpy(c->q_temp[i + 2 * c->t_env[0]], s->q_m[0], (size_t)m_max * sizeof(float));
    }
  } else if (h_sl) {
    for (int32_t i = 0; i < 4; i++) {
      memcpy(c->g_temp[i + 2 * c->t_env[0]], c->g_temp[i + 2 * c->t_env_old], sizeof c->g_temp[0]);
      memcpy(c->q_temp[i + 2 * c->t_env[0]], c->q_temp[i + 2 * c->t_env_old], sizeof c->q_temp[0]);
    }
  }
  for (int32_t e = 0; e < c->num_env; e++)
    for (int32_t i = 2 * c->t_env[e]; i < 2 * c->t_env[e + 1]; i++) {
      memcpy(c->g_temp[h_sl + i], s->gain[e], (size_t)m_max * sizeof(float));
      memcpy(c->q_temp[h_sl + i], s->q_m[e], (size_t)m_max * sizeof(float));
    }
  for (int32_t e = 0; e < c->num_env; e++)
    for (int32_t i = 2 * c->t_env[e]; i < 2 * c->t_env[e + 1]; i++) {
      float g_smooth[48], q_smooth[48];
      const float *g_filt, *q_filt;
      const bool edge = e == c->e_a[0] || e == c->e_a[1];
      if (h_sl && !edge) {
        for (int32_t m = 0; m < m_max; m++) {
          g_smooth[m] = q_smooth[m] = 0.0f;
          for (int32_t j = 0; j <= h_sl; j++) {
            g_smooth[m] += c->g_temp[i + h_sl - j][m] * SMOOTH[j];
            q_smooth[m] += c->q_temp[i + h_sl - j][m] * SMOOTH[j];
          }
        }
        g_filt = g_smooth;
        q_filt = q_smooth;
      } else {
        g_filt = c->g_temp[i + h_sl];
        q_filt = c->q_temp[i];
      }
      for (int32_t m = 0; m < m_max; m++) {
        Y[i][kx + m][0] = s->X_high[kx + m][i + 2][0] * g_filt[m];
        Y[i][kx + m][1] = s->X_high[kx + m][i + 2][1] * g_filt[m];
      }
      if (!edge) {
        // The sinusoid's phase turns a quarter each slot, and its imaginary
        // half alternates sign with the subband.
        static const float PHASE[4][2] = {{1.0f, 0.0f}, {0.0f, 1.0f}, {-1.0f, 0.0f}, {0.0f, -1.0f}};
        const float sign0 = PHASE[sine][0];
        float sign1 = PHASE[sine][1] * (float)(1 - 2 * (kx & 1));
        uint32_t at = noise;
        for (int32_t m = 0; m < m_max; m++) {
          at = (at + 1) & 0x1ff;
          if (s->s_m[e][m]) {
            Y[i][kx + m][0] += s->s_m[e][m] * sign0;
            Y[i][kx + m][1] += s->s_m[e][m] * sign1;
          } else {
            Y[i][kx + m][0] += q_filt[m] * SBR_NOISE[at][0];
            Y[i][kx + m][1] += q_filt[m] * SBR_NOISE[at][1];
          }
          sign1 = -sign1;
        }
      } else {
        const int32_t odd = (int32_t)(sine & 1);
        const int32_t a = 1 - (((int32_t)sine + (kx & 1)) & 2);
        const int32_t b = (a ^ -odd) + odd;
        float *out = &Y[i][kx][odd];
        const float *in = s->s_m[e];
        int32_t m = 0;
        for (; m + 1 < m_max; m += 2) {
          out[2 * m] += in[m] * (float)a;
          out[2 * m + 2] += in[m + 1] * (float)b;
        }
        if (m_max & 1) out[2 * m] += in[m] * (float)a;
      }
      noise = (noise + (uint32_t)m_max) & 0x1ff;
      sine = (sine + 1) & 3;
    }
  c->index_noise = noise;
  c->index_sine = sine;
}

// The subbands the synthesis bank takes: the low band, and the high band
// from the last frame's output until its envelopes end and this frame's
// after.
static void sbr_combine(Sbr *s, int32_t ch, int32_t slots) {
  const SbrChannel *c = &s->ch[ch];
  float(*X)[38][64] = s->X[ch];
  const float(*Y0)[64][2] = (const float(*)[64][2])c->Y[1 - c->y_pos];
  const float(*Y1)[64][2] = (const float(*)[64][2])c->Y[c->y_pos];
  const int32_t frame = slots * 2;
  const int32_t carried = 2 * c->t_env_old - frame > 0 ? 2 * c->t_env_old - frame : 0;
  memset(X, 0, 2 * sizeof *X);
  int32_t k = 0;
  for (; k < s->kx[0]; k++)
    for (int32_t i = 0; i < carried; i++) {
      X[0][i][k] = s->X_low[k][i + 2][0];
      X[1][i][k] = s->X_low[k][i + 2][1];
    }
  for (; k < s->kx[0] + s->m[0]; k++)
    for (int32_t i = 0; i < carried; i++) {
      X[0][i][k] = Y0[i + frame][k][0];
      X[1][i][k] = Y0[i + frame][k][1];
    }
  for (k = 0; k < s->kx[1]; k++)
    for (int32_t i = carried; i < 38; i++) {
      X[0][i][k] = s->X_low[k][i + 2][0];
      X[1][i][k] = s->X_low[k][i + 2][1];
    }
  for (; k < s->kx[1] + s->m[1]; k++)
    for (int32_t i = carried; i < frame; i++) {
      X[0][i][k] = Y1[i][k][0];
      X[1][i][k] = Y1[i][k][1];
    }
}

// Section 4.6.18.4.2's synthesis bank, 64 subbands to 64 samples a slot,
// or 32 to 32 where the output stays at the core's rate, each through
// DCT-IVs arranged as FFmpeg arranges them, whose downsampled bank sits
// half a sample from the standard's.
static void sbr_synthesis(SbrChannel *c, float *out, float X[2][38][64], int32_t slots, bool half) {
  const int32_t bands = half ? 32 : 64, step = 2 * bands;
  for (int32_t l = 0; l < slots * 2; l++) {
    if (c->synthesis_offset < step) {
      const int32_t saved = (1280 - 128) >> half;
      memcpy(&c->synthesis[SBR_SYNTHESIS_SIZE - saved], c->synthesis, (size_t)saved * sizeof(float));
      c->synthesis_offset = SBR_SYNTHESIS_SIZE - saved - step;
    } else {
      c->synthesis_offset -= step;
    }
    float *v = c->synthesis + c->synthesis_offset;
    if (half) {
      float h[64], u[64];
      for (int32_t n = 0; n < 32; n++) {
        h[n] = -X[0][l][n];
        h[32 + n] = X[1][l][31 - n];
      }
      dct4(&QMF_SYNTHESIS, u, h);
      for (int32_t i = 0; i < 32; i++) {
        v[i] = u[2 * i];
        v[63 - i] = -u[2 * i + 1];
      }
    } else {
      float odd[64], re[64], im[64];
      for (int32_t k = 0; k < 64; k++) odd[k] = k & 1 ? -X[1][l][k] : X[1][l][k];
      dct4(&QMF_SYNTHESIS, re, X[0][l]);
      dct4(&QMF_SYNTHESIS, im, odd);
      for (int32_t i = 0; i < 64; i++) {
        v[i] = im[63 - i] - re[i];
        v[127 - i] = im[63 - i] + re[i];
      }
    }
    static const int32_t OFFSETS[10] = {0, 192, 256, 448, 512, 704, 768, 960, 1024, 1216};
    const int32_t wstep = half ? 2 : 1;
    for (int32_t n = 0; n < bands; n++) {
      float sum = v[n] * SBR_WINDOW[n * wstep];
      for (int32_t j = 1; j < 10; j++) sum = v[(OFFSETS[j] >> half) + n] * SBR_WINDOW[64 * j + n * wstep] + sum;
      out[n] = sum;
    }
    out += bands;
  }
}

// ---- parametric stereo ------------------------------------------------------------------------------

enum {
  PS_ENVELOPES = 5, PS_PARAMETERS = 34, PS_SUBBANDS = 91, PS_ALLPASS = 50, PS_SLOTS = 32, PS_DELAY = 14,
  PS_LINKS = 3, PS_LINK_DELAY = 5,
};

// Section 8.6.4, with every choice the baseline decoder is allowed made the
// way FFmpeg makes it: 34 stereo bands, mixing procedure B and the phase
// parameters are all built, and a frame's parameters persist into the next
// frame's where the bitstream leaves them unsaid.
typedef struct Ps {
  bool start, iid_on, icc_on, ext_on, phase_on, is34, is34_old;
  int32_t iid_fine, iid_count, phase_count, icc_mode, icc_count;
  int32_t envelopes, envelopes_old;
  int32_t border[PS_ENVELOPES + 1];
  int8_t iid[PS_ENVELOPES][PS_PARAMETERS], icc[PS_ENVELOPES][PS_PARAMETERS];
  int8_t ipd[PS_ENVELOPES][PS_PARAMETERS], opd[PS_ENVELOPES][PS_PARAMETERS];
  int8_t ipd_hist[PS_PARAMETERS], opd_hist[PS_PARAMETERS];
  float in[5][44][2];
  float delay[PS_SUBBANDS][PS_SLOTS + PS_DELAY][2];
  float ap_delay[PS_ALLPASS][PS_LINKS][PS_SLOTS + PS_LINK_DELAY][2];
  float peak_decay[PS_PARAMETERS], power_smooth[PS_PARAMETERS], peak_diff_smooth[PS_PARAMETERS];
  // H11, H12, H21 and H22, real and imaginary, at the end of each envelope,
  // the first being the last frame's last.
  float H[4][2][PS_ENVELOPES + 1][PS_PARAMETERS];
  float L[PS_SUBBANDS][PS_SLOTS][2], R[PS_SUBBANDS][PS_SLOTS][2];
} Ps;

static float PS_PD_RE[512], PS_PD_IM[512];
static float PS_HA[46][8][4], PS_HB[46][8][4];
static float PS_Q_FRACT[2][PS_ALLPASS][PS_LINKS][2], PS_PHI_FRACT[2][PS_ALLPASS][2];
static float PS_F20[8][8][2], PS_F34_12[12][8][2], PS_F34_8[8][8][2], PS_F34_4[4][8][2];

static const float PS_G1_Q2[7] = {0.0f, 0.01899487526049f, 0.0f, -0.07293139167538f, 0.0f, 0.30596630545168f, 0.5f};

// Tables 8.48 and 8.49: the stereo band each hybrid subband takes its
// parameters from.
static const int8_t PS_K_TO_I_20[71] = {
    1,  0,  0,  1,  2,  3,  4,  5,  6,  7,  8,  9,  10, 11, 12, 13, 14, 14, 15, 15, 15, 16, 16, 16,
    16, 17, 17, 17, 17, 17, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 19, 19, 19, 19, 19, 19,
    19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19, 19,
};
static const int8_t PS_K_TO_I_34[91] = {
    0,  1,  2,  3,  4,  5,  6,  6,  7,  2,  1,  0,  10, 10, 4,  5,  6,  7,  8,  9,  10, 11, 12,
    9,  14, 11, 12, 13, 14, 15, 16, 13, 16, 17, 18, 19, 20, 21, 22, 22, 23, 23, 24, 24, 25, 25,
    26, 26, 27, 27, 27, 28, 28, 28, 29, 29, 29, 30, 30, 30, 31, 31, 31, 31, 32, 32, 32, 32, 33,
    33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33,
};

static void ps_filters(float (*filter)[8][2], const float *proto, int32_t bands) {
  for (int32_t q = 0; q < bands; q++)
    for (int32_t n = 0; n < 7; n++) {
      const double theta = 2 * M_PI * (q + 0.5) * (n - 6) / bands;
      filter[q][n][0] = (float)((double)proto[n] * cos(theta));
      filter[q][n][1] = (float)((double)proto[n] * -sin(theta));
    }
}

typedef void PsHybrid(float (*out)[2], ptrdiff_t stride, const float (*in)[2], const float (*filter)[8][2], int32_t n);
static PsHybrid *PS_HYBRID;

// FFmpeg's SSE kernel for the complex hybrid filters: each tap folded with
// its mirror, the even taps and the odd summed in lanes of their own, the
// two combined, and the centre tap added last. Its FMA3 kernel fuses each
// multiply after the first into the add that follows, and a page on a
// machine with FMA3 runs that one.
__attribute__((always_inline)) static inline void ps_hybrid_lanes(float (*out)[2], ptrdiff_t stride,
                                                                  const float (*in)[2], const float (*filter)[8][2],
                                                                  int32_t n, bool fused) {
  float re0[6], re1[6], im0[6], im1[6];
  for (int32_t j = 0; j < 6; j++) {
    re0[j] = in[j][0] + in[12 - j][0];
    re1[j] = in[j][1] - in[12 - j][1];
    im0[j] = in[j][1] + in[12 - j][1];
    im1[j] = in[j][0] - in[12 - j][0];
  }
  for (int32_t i = 0; i < n; i++) {
    const float(*f)[2] = filter[i];
    float re[2], im[2];
    for (int32_t p = 0; p < 2; p++) {
      float a = f[p][1] * re1[p], b = f[p][0] * re0[p], c = f[p][1] * im1[p], d = f[p][0] * im0[p];
      for (int32_t j = p + 2; j < 6; j += 2) {
        if (fused) {
          a = __builtin_fmaf(f[j][1], re1[j], a);
          b = __builtin_fmaf(f[j][0], re0[j], b);
          c = __builtin_fmaf(f[j][1], im1[j], c);
          d = __builtin_fmaf(f[j][0], im0[j], d);
        } else {
          a = a + f[j][1] * re1[j];
          b = b + f[j][0] * re0[j];
          c = c + f[j][1] * im1[j];
          d = d + f[j][0] * im0[j];
        }
      }
      re[p] = b - a;
      im[p] = d + c;
    }
    const float r = re[1] + re[0], m = im[1] + im[0];
    out[i * stride][0] = fused ? __builtin_fmaf(in[6][0], f[6][0], r) : r + in[6][0] * f[6][0];
    out[i * stride][1] = fused ? __builtin_fmaf(in[6][1], f[6][0], m) : m + in[6][1] * f[6][0];
  }
}

static void ps_hybrid_plain(float (*out)[2], ptrdiff_t stride, const float (*in)[2], const float (*filter)[8][2],
                            int32_t n) {
  ps_hybrid_lanes(out, stride, in, filter, n, false);
}

#if defined(__x86_64__) || defined(__i386__)
__attribute__((target("fma"))) static void ps_hybrid_fused(float (*out)[2], ptrdiff_t stride, const float (*in)[2],
                                                           const float (*filter)[8][2], int32_t n) {
  ps_hybrid_lanes(out, stride, in, filter, n, true);
}
#endif

// FFmpeg's tables, computed in the precision and the order FFmpeg computes
// them in, since the mixing matrices reach the output unrounded.
static void ps_tables_build(void) {
#if defined(__x86_64__) || defined(__i386__)
  PS_HYBRID = __builtin_cpu_supports("fma") ? ps_hybrid_fused : ps_hybrid_plain;
#else
  PS_HYBRID = ps_hybrid_plain;
#endif
  static const float SIN8[8] = {0, M_SQRT1_2, 1, M_SQRT1_2, 0, -M_SQRT1_2, -1, -M_SQRT1_2};
  static const float COS8[8] = {1, M_SQRT1_2, 0, -M_SQRT1_2, -1, -M_SQRT1_2, 0, M_SQRT1_2};
  for (int32_t p0 = 0; p0 < 8; p0++)
    for (int32_t p1 = 0; p1 < 8; p1++)
      for (int32_t p2 = 0; p2 < 8; p2++) {
        const float re = 0.25f * COS8[p0] + 0.5f * COS8[p1] + COS8[p2];
        const float im = 0.25f * SIN8[p0] + 0.5f * SIN8[p1] + SIN8[p2];
        const float mag = (float)(1 / hypot((double)im, (double)re));
        PS_PD_RE[p0 * 64 + p1 * 8 + p2] = re * mag;
        PS_PD_IM[p0 * 64 + p1 * 8 + p2] = im * mag;
      }
  // Table 8.25's dequantised intensity differences, coarse then fine, and
  // table 8.28's coherences.
  static const float IID[46] = {
      0.05623413251903, 0.12589254117942, 0.19952623149689, 0.31622776601684, 0.44668359215096, 0.63095734448019,
      0.79432823472428, 1,                1.25892541179417, 1.58489319246111, 2.23872113856834, 3.16227766016838,
      5.01187233627272, 7.94328234724282, 17.7827941003892, 0.00316227766017, 0.00562341325190, 0.01,
      0.01778279410039, 0.03162277660168, 0.05623413251903, 0.07943282347243, 0.11220184543020, 0.15848931924611,
      0.22387211385683, 0.31622776601684, 0.39810717055350, 0.50118723362727, 0.63095734448019, 0.79432823472428,
      1,                1.25892541179417, 1.58489319246111, 1.99526231496888, 2.51188643150958, 3.16227766016838,
      4.46683592150963, 6.30957344480193, 8.91250938133745, 12.5892541179417, 17.7827941003892, 31.6227766016838,
      56.2341325190349, 100,              177.827941003892, 316.227766016837,
  };
  static const float ICC[8] = {1, 0.937, 0.84118, 0.60092, 0.36764, 0, -0.589, -1};
  static const float ACOS_ICC[8] = {0, 0.35685527, 0.57133466, 0.92614472, 1.1943263, M_PI / 2, 2.2006171, M_PI};
  for (int32_t iid = 0; iid < 46; iid++) {
    const float c = IID[iid];
    const float c1 = (float)M_SQRT2 / sqrtf(1.0f + c * c);
    const float c2 = c * c1;
    for (int32_t icc = 0; icc < 8; icc++) {
      const float alpha_a = 0.5f * ACOS_ICC[icc];
      const float beta = alpha_a * (c1 - c2) * (float)M_SQRT1_2;
      PS_HA[iid][icc][0] = c2 * cosf(beta + alpha_a);
      PS_HA[iid][icc][1] = c1 * cosf(beta - alpha_a);
      PS_HA[iid][icc][2] = c2 * sinf(beta + alpha_a);
      PS_HA[iid][icc][3] = c1 * sinf(beta - alpha_a);
      const float rho = ICC[icc] > 0.05f ? ICC[icc] : 0.05f;
      float alpha_b = 0.5f * atan2f(2.0f * c * rho, c * c - 1.0f);
      float mu = c + 1.0f / c;
      mu = sqrtf(1 + (4 * rho * rho - 4) / (mu * mu));
      const float gamma = atanf(sqrtf((1.0f - mu) / (1.0f + mu)));
      if (alpha_b < 0) alpha_b = (float)((double)alpha_b + M_PI / 2);
      const double ac = (double)cosf(alpha_b), as = (double)sinf(alpha_b);
      const double gc = (double)cosf(gamma), gs = (double)sinf(gamma);
      PS_HB[iid][icc][0] = (float)(M_SQRT2 * ac * gc);
      PS_HB[iid][icc][1] = (float)(M_SQRT2 * as * gc);
      PS_HB[iid][icc][2] = (float)(-M_SQRT2 * as * gs);
      PS_HB[iid][icc][3] = (float)(M_SQRT2 * ac * gs);
    }
  }
  static const int8_t CENTER_20[10] = {-3, -1, 1, 3, 5, 7, 10, 14, 18, 22};
  static const int8_t CENTER_34[32] = {2,  6,  10, 14, 18, 22, 26, 30, 34, -10, -6, -2, 51, 57,  15, 21,
                                       27, 33, 39, 45, 54, 66, 78, 42, 102, 66, 78, 90, 102, 114, 126, 90};
  static const float LINKS[PS_LINKS] = {0.43f, 0.75f, 0.347f};
  const float gain = 0.39f;
  for (int32_t is34 = 0; is34 < 2; is34++)
    for (int32_t k = 0; k < (is34 ? 50 : 30); k++) {
      double centre;
      if (!is34)
        centre = k < 10 ? CENTER_20[k] * 0.125 : (double)((float)k - 6.5f);
      else
        centre = k < 32 ? CENTER_34[k] / 24.0 : (double)((float)k - 26.5f);
      for (int32_t m = 0; m < PS_LINKS; m++) {
        const double theta = -M_PI * (double)LINKS[m] * centre;
        PS_Q_FRACT[is34][k][m][0] = (float)cos(theta);
        PS_Q_FRACT[is34][k][m][1] = (float)sin(theta);
      }
      const double theta = -M_PI * (double)gain * centre;
      PS_PHI_FRACT[is34][k][0] = (float)cos(theta);
      PS_PHI_FRACT[is34][k][1] = (float)sin(theta);
    }
  static const float G0_Q8[7] = {0.00746082949812f, 0.02270420949825f, 0.04546865930473f, 0.07266113929591f,
                                 0.09885108575264f, 0.11793710567217f, 0.125f};
  static const float G0_Q12[7] = {0.04081179924692f, 0.03812810994926f, 0.05144908135699f, 0.06399831151592f,
                                  0.07428313801106f, 0.08100347892914f, 0.08333333333333f};
  static const float G1_Q8[7] = {0.01565675600122f, 0.03752716391991f, 0.05417891378782f, 0.08417044116767f,
                                 0.10307344158036f, 0.12222452249753f, 0.125f};
  static const float G2_Q4[7] = {-0.05908211155639f, -0.04871498374946f, 0.0f, 0.07778723915851f,
                                 0.16486303567403f,  0.23279856662996f,  0.25f};
  ps_filters(PS_F20, G0_Q8, 8);
  ps_filters(PS_F34_12, G0_Q12, 12);
  ps_filters(PS_F34_8, G1_Q8, 8);
  ps_filters(PS_F34_4, G2_Q4, 4);
}

// ---- parametric stereo: the bitstream ----

// One envelope's parameters, each coded as a delta from the band below it
// or from the same band in the envelope before, which for the first
// envelope is the last frame's last.
static bool ps_par_read(Ps *ps, Bits *b, int8_t (*par)[PS_PARAMETERS], int32_t count, int32_t book, int32_t e,
                        bool dt, int32_t kind) {
  int32_t prev = e ? e - 1 : ps->envelopes_old - 1;
  if (prev < 0) prev = 0;
  int32_t val = 0;
  for (int32_t k = 0; k < count; k++) {
    const int32_t delta = delta_read(b, book);
    val = dt ? par[prev][k] + delta : val + delta;
    if (kind == 2) val &= 7;
    par[e][k] = (int8_t)val;
    if (kind == 0 && abs(par[e][k]) > 7 + 8 * ps->iid_fine) return false;
    if (kind == 1 && (uint32_t)par[e][k] > 7u) return false;
  }
  return true;
}

static int32_t ps_extension_read(Ps *ps, Bits *b, int32_t id) {
  if (id) return 0;
  const int64_t start = b->at;
  ps->phase_on = bits_bit(b);
  if (ps->phase_on)
    for (int32_t e = 0; e < ps->envelopes; e++) {
      bool dt = bits_bit(b);
      ps_par_read(ps, b, ps->ipd, ps->phase_count, dt ? BOOK_PS_IPD_TIME : BOOK_PS_IPD_FREQ, e, dt, 2);
      dt = bits_bit(b);
      ps_par_read(ps, b, ps->opd, ps->phase_count, dt ? BOOK_PS_OPD_TIME : BOOK_PS_OPD_FREQ, e, dt, 2);
    }
  bits_bit(b);
  return (int32_t)(b->at - start);
}

static void ps_clear(Ps *ps) {
  memset(ps->iid, 0, sizeof ps->iid);
  memset(ps->icc, 0, sizeof ps->icc);
  memset(ps->ipd, 0, sizeof ps->ipd);
  memset(ps->opd, 0, sizeof ps->opd);
}

// Section 8.4.2's ps_data, read from a copy of the host's reader so that a
// payload that overruns what the SBR extension said it held is taken back
// and skipped whole. Answers the bits it took.
static int64_t ps_read(Ps *ps, Bits *host, int64_t left) {
  static const int8_t ENVELOPES[2][4] = {{0, 1, 2, 4}, {1, 2, 3, 4}};
  static const int8_t PARAMETERS[6] = {10, 20, 34, 10, 20, 34};
  static const int8_t PHASES[6] = {5, 11, 17, 5, 11, 17};
  Bits bits = *host, *b = &bits;
  const bool header = bits_bit(b);
  if (header) {
    ps->iid_on = bits_bit(b);
    if (ps->iid_on) {
      const int32_t mode = (int32_t)bits_get(b, 3);
      if (mode > 5) goto fail;
      ps->iid_count = PARAMETERS[mode];
      ps->iid_fine = mode > 2;
      ps->phase_count = PHASES[mode];
    }
    ps->icc_on = bits_bit(b);
    if (ps->icc_on) {
      ps->icc_mode = (int32_t)bits_get(b, 3);
      if (ps->icc_mode > 5) goto fail;
      ps->icc_count = PARAMETERS[ps->icc_mode];
    }
    ps->ext_on = bits_bit(b);
  }
  const bool variable = bits_bit(b);
  ps->envelopes_old = ps->envelopes;
  ps->envelopes = ENVELOPES[variable][bits_get(b, 2)];
  ps->border[0] = -1;
  if (variable) {
    for (int32_t e = 1; e <= ps->envelopes; e++) {
      ps->border[e] = (int32_t)bits_get(b, 5);
      if (ps->border[e] < ps->border[e - 1]) goto fail;
    }
  } else {
    static const int8_t LOG2[5] = {0, 0, 1, 1, 2};
    for (int32_t e = 1; e <= ps->envelopes; e++) ps->border[e] = (e * PS_SLOTS >> LOG2[ps->envelopes]) - 1;
  }
  if (ps->iid_on) {
    for (int32_t e = 0; e < ps->envelopes; e++) {
      const bool dt = bits_bit(b);
      const int32_t book = dt ? (ps->iid_fine ? BOOK_PS_IID_FINE_TIME : BOOK_PS_IID_TIME)
                              : (ps->iid_fine ? BOOK_PS_IID_FINE_FREQ : BOOK_PS_IID_FREQ);
      if (!ps_par_read(ps, b, ps->iid, ps->iid_count, book, e, dt, 0)) goto fail;
    }
  } else {
    memset(ps->iid, 0, sizeof ps->iid);
  }
  if (ps->icc_on) {
    for (int32_t e = 0; e < ps->envelopes; e++) {
      const bool dt = bits_bit(b);
      if (!ps_par_read(ps, b, ps->icc, ps->icc_count, dt ? BOOK_PS_ICC_TIME : BOOK_PS_ICC_FREQ, e, dt, 1)) goto fail;
    }
  } else {
    memset(ps->icc, 0, sizeof ps->icc);
  }
  if (ps->ext_on) {
    int32_t count = (int32_t)bits_get(b, 4);
    if (count == 15) count += (int32_t)bits_get(b, 8);
    count *= 8;
    while (count > 7) {
      const int32_t id = (int32_t)bits_get(b, 2);
      count -= 2 + ps_extension_read(ps, b, id);
    }
    if (count < 0) goto fail;
    b->at += count;
  }
  // An envelope ending before the frame does is carried to its end by a
  // copy of the last one, or of the last frame's where there are none.
  if (!ps->envelopes || ps->border[ps->envelopes] < PS_SLOTS - 1) {
    const int32_t source = ps->envelopes ? ps->envelopes - 1 : ps->envelopes_old - 1;
    if (source >= 0 && source != ps->envelopes) {
      if (ps->iid_on) memcpy(ps->iid[ps->envelopes], ps->iid[source], sizeof ps->iid[0]);
      if (ps->icc_on) memcpy(ps->icc[ps->envelopes], ps->icc[source], sizeof ps->icc[0]);
      if (ps->phase_on) {
        memcpy(ps->ipd[ps->envelopes], ps->ipd[source], sizeof ps->ipd[0]);
        memcpy(ps->opd[ps->envelopes], ps->opd[source], sizeof ps->opd[0]);
      }
    }
    if (ps->iid_on)
      for (int32_t k = 0; k < ps->iid_count; k++)
        if (abs(ps->iid[ps->envelopes][k]) > 7 + 8 * ps->iid_fine) goto fail;
    // FFmpeg bounds the coherences by the count of intensity parameters.
    if (ps->icc_on)
      for (int32_t k = 0; k < ps->iid_count; k++)
        if ((uint32_t)ps->icc[ps->envelopes][k] > 7u) goto fail;
    ps->envelopes++;
    ps->border[ps->envelopes] = PS_SLOTS - 1;
  }
  ps->is34_old = ps->is34;
  if (ps->iid_on || ps->icc_on) ps->is34 = (ps->iid_on && ps->iid_count == 34) || (ps->icc_on && ps->icc_count == 34);
  if (!ps->phase_on) {
    memset(ps->ipd, 0, sizeof ps->ipd);
    memset(ps->opd, 0, sizeof ps->opd);
  }
  if (header) ps->start = true;
  const int64_t used = b->at - host->at;
  if (used <= left) {
    host->at += used;
    return used;
  }
fail:
  ps->start = false;
  host->at += left;
  ps_clear(ps);
  return left;
}

// ---- parametric stereo: the signal ----

static void ps_hybrid2(const float (*in)[2], float (*out)[PS_SLOTS][2], int32_t reverse) {
  for (int32_t i = 0; i < PS_SLOTS; i++, in++) {
    const float re_in = PS_G1_Q2[6] * in[6][0], im_in = PS_G1_Q2[6] * in[6][1];
    float re_op = 0.0f, im_op = 0.0f;
    for (int32_t j = 0; j < 6; j += 2) {
      re_op += PS_G1_Q2[j + 1] * (in[j + 1][0] + in[11 - j][0]);
      im_op += PS_G1_Q2[j + 1] * (in[j + 1][1] + in[11 - j][1]);
    }
    out[reverse][i][0] = re_in + re_op;
    out[reverse][i][1] = im_in + im_op;
    out[!reverse][i][0] = re_in - re_op;
    out[!reverse][i][1] = im_in - im_op;
  }
}

// Section 8.6.4.3's hybrid analysis: the lowest QMF subbands split again,
// and the rest passed through, each delayed by the filters' six slots.
static void ps_hybrid_analysis(Ps *ps, float L[2][38][64], bool is34) {
  float(*out)[PS_SLOTS][2] = ps->L;
  for (int32_t i = 0; i < 5; i++)
    for (int32_t j = 0; j < 38; j++) {
      ps->in[i][j + 6][0] = L[0][j][i];
      ps->in[i][j + 6][1] = L[1][j][i];
    }
  const float(*in[5])[2] = {ps->in[0], ps->in[1], ps->in[2], ps->in[3], ps->in[4]};
  int32_t first;
  if (is34) {
    for (int32_t i = 0; i < PS_SLOTS; i++) {
      PS_HYBRID(&out[0][i], PS_SLOTS, in[0] + i, (const float(*)[8][2])PS_F34_12, 12);
      PS_HYBRID(&out[12][i], PS_SLOTS, in[1] + i, (const float(*)[8][2])PS_F34_8, 8);
      PS_HYBRID(&out[20][i], PS_SLOTS, in[2] + i, (const float(*)[8][2])PS_F34_4, 4);
      PS_HYBRID(&out[24][i], PS_SLOTS, in[3] + i, (const float(*)[8][2])PS_F34_4, 4);
      PS_HYBRID(&out[28][i], PS_SLOTS, in[4] + i, (const float(*)[8][2])PS_F34_4, 4);
    }
    first = 5;
    out += 27;
  } else {
    for (int32_t i = 0; i < PS_SLOTS; i++) {
      float t[8][2];
      PS_HYBRID(t, 1, in[0] + i, (const float(*)[8][2])PS_F20, 8);
      static const int8_t FROM[4] = {6, 7, 0, 1};
      for (int32_t q = 0; q < 4; q++) {
        out[q][i][0] = t[FROM[q]][0];
        out[q][i][1] = t[FROM[q]][1];
      }
      out[4][i][0] = t[2][0] + t[5][0];
      out[4][i][1] = t[2][1] + t[5][1];
      out[5][i][0] = t[3][0] + t[4][0];
      out[5][i][1] = t[3][1] + t[4][1];
    }
    ps_hybrid2(in[1], out + 6, 1);
    ps_hybrid2(in[2], out + 8, 0);
    first = 3;
    out += 7;
  }
  for (int32_t k = first; k < 64; k++)
    for (int32_t j = 0; j < PS_SLOTS; j++) {
      out[k][j][0] = L[0][j][k];
      out[k][j][1] = L[1][j][k];
    }
  for (int32_t i = 0; i < 5; i++) memcpy(ps->in[i], ps->in[i] + PS_SLOTS, 6 * sizeof ps->in[i][0]);
}

static void ps_hybrid_synthesis(float out[2][38][64], const float (*in)[PS_SLOTS][2], bool is34) {
  int32_t first;
  if (is34) {
    for (int32_t n = 0; n < PS_SLOTS; n++) {
      for (int32_t q = 0; q < 5; q++) out[0][n][q] = out[1][n][q] = 0.0f;
      for (int32_t i = 0; i < 12; i++) {
        out[0][n][0] += in[i][n][0];
        out[1][n][0] += in[i][n][1];
      }
      for (int32_t i = 0; i < 8; i++) {
        out[0][n][1] += in[12 + i][n][0];
        out[1][n][1] += in[12 + i][n][1];
      }
      for (int32_t i = 0; i < 4; i++)
        for (int32_t q = 2; q < 5; q++) {
          out[0][n][q] += in[20 + 4 * (q - 2) + i][n][0];
          out[1][n][q] += in[20 + 4 * (q - 2) + i][n][1];
        }
    }
    first = 5;
    in += 27;
  } else {
    for (int32_t n = 0; n < PS_SLOTS; n++)
      for (int32_t c = 0; c < 2; c++) {
        out[c][n][0] = in[0][n][c] + in[1][n][c] + in[2][n][c] + in[3][n][c] + in[4][n][c] + in[5][n][c];
        out[c][n][1] = in[6][n][c] + in[7][n][c];
        out[c][n][2] = in[8][n][c] + in[9][n][c];
      }
    first = 3;
    in += 7;
  }
  for (int32_t k = first; k < 64; k++)
    for (int32_t n = 0; n < PS_SLOTS; n++) {
      out[0][n][k] = in[k][n][0];
      out[1][n][k] = in[k][n][1];
    }
}

// Section 8.6.4.5.2's all-pass chain for one hybrid subband: a fractional
// delay, then three links, each a delay line fed back through its own
// fraction and attenuated as the band rises.
static void ps_allpass(float (*out)[2], const float (*delay)[2], float (*ap)[PS_SLOTS + PS_LINK_DELAY][2],
                       const float phi[2], const float (*q)[2], const float *gain, float slope) {
  static const float A[PS_LINKS] = {0.65143905753106f, 0.56471812200776f, 0.48954165955695f};
  float ag[PS_LINKS];
  for (int32_t m = 0; m < PS_LINKS; m++) ag[m] = A[m] * slope;
  for (int32_t n = 0; n < PS_SLOTS; n++) {
    float re = delay[n][0] * phi[0] - delay[n][1] * phi[1];
    float im = delay[n][0] * phi[1] + delay[n][1] * phi[0];
    for (int32_t m = 0; m < PS_LINKS; m++) {
      const float a_re = ag[m] * re, a_im = ag[m] * im;
      const float link_re = ap[m][n + 2 - m][0], link_im = ap[m][n + 2 - m][1];
      const float apd_re = re, apd_im = im;
      re = link_re * q[m][0] - link_im * q[m][1];
      re -= a_re;
      im = link_re * q[m][1] + link_im * q[m][0];
      im -= a_im;
      ap[m][n + 5][0] = apd_re + ag[m] * re;
      ap[m][n + 5][1] = apd_im + ag[m] * im;
    }
    out[n][0] = gain[n] * re;
    out[n][1] = gain[n] * im;
  }
}

// Section 8.6.4.5's decorrelated signal, with transients in it attenuated
// so the decorrelator's tail does not smear them.
static void ps_decorrelate(Ps *ps, bool is34) {
  float power[PS_PARAMETERS][PS_SLOTS], gain[PS_PARAMETERS][PS_SLOTS];
  memset(power, 0, sizeof power);
  if (is34 != ps->is34_old) {
    memset(ps->peak_decay, 0, sizeof ps->peak_decay);
    memset(ps->power_smooth, 0, sizeof ps->power_smooth);
    memset(ps->peak_diff_smooth, 0, sizeof ps->peak_diff_smooth);
    memset(ps->delay, 0, sizeof ps->delay);
    memset(ps->ap_delay, 0, sizeof ps->ap_delay);
  }
  const int8_t *k_to_i = is34 ? PS_K_TO_I_34 : PS_K_TO_I_20;
  const int32_t bands = is34 ? 91 : 71, params = is34 ? 34 : 20, allpass = is34 ? 50 : 30;
  const int32_t short_delay = is34 ? 62 : 42, cutoff = is34 ? 32 : 10;
  const float(*s)[PS_SLOTS][2] = (const float(*)[PS_SLOTS][2])ps->L;
  float(*out)[PS_SLOTS][2] = ps->R;
  for (int32_t k = 0; k < bands; k++) {
    float *p = power[k_to_i[k]];
    for (int32_t n = 0; n < PS_SLOTS; n++) p[n] = (s[k][n][0] * s[k][n][0] + s[k][n][1] * s[k][n][1]) + p[n];
  }
  for (int32_t i = 0; i < params; i++)
    for (int32_t n = 0; n < PS_SLOTS; n++) {
      const float decayed = 0.76592833836465f * ps->peak_decay[i];
      ps->peak_decay[i] = decayed > power[i][n] ? decayed : power[i][n];
      ps->power_smooth[i] += 0.25f * (power[i][n] - ps->power_smooth[i]);
      ps->peak_diff_smooth[i] += 0.25f * (ps->peak_decay[i] - power[i][n] - ps->peak_diff_smooth[i]);
      const float denom = 1.5f * ps->peak_diff_smooth[i];
      gain[i][n] = denom > ps->power_smooth[i] ? ps->power_smooth[i] / denom : 1.0f;
    }
  for (int32_t k = 0; k < bands; k++) {
    memcpy(ps->delay[k], ps->delay[k] + PS_SLOTS, PS_DELAY * sizeof ps->delay[k][0]);
    memcpy(ps->delay[k] + PS_DELAY, s[k], PS_SLOTS * sizeof ps->delay[k][0]);
    const float *g = gain[k_to_i[k]];
    if (k < allpass) {
      float slope = 1.f - 0.05f * (float)(k - cutoff);
      slope = slope < 0.f ? 0.f : slope > 1.f ? 1.f : slope;
      for (int32_t m = 0; m < PS_LINKS; m++)
        memcpy(ps->ap_delay[k][m], ps->ap_delay[k][m] + PS_SLOTS, PS_LINK_DELAY * sizeof ps->ap_delay[k][m][0]);
      ps_allpass(out[k], (const float(*)[2])ps->delay[k] + PS_DELAY - 2, ps->ap_delay[k], PS_PHI_FRACT[is34][k],
                 (const float(*)[2])PS_Q_FRACT[is34][k], g, slope);
    } else {
      // A delay of 14 slots, then of one from the short-delay band up.
      const float(*d)[2] = (const float(*)[2])ps->delay[k] + (k < short_delay ? 0 : PS_DELAY - 1);
      for (int32_t n = 0; n < PS_SLOTS; n++) {
        out[k][n][0] = d[n][0] * g[n];
        out[k][n][1] = d[n][1] * g[n];
      }
    }
  }
}

// Table 8.46's and 8.47's mappings between 10, 20 and 34 stereo bands.
static void ps_map_10_to_20(int8_t *to, const int8_t *par, bool full) {
  int32_t b = 9;
  if (!full) {
    b = 4;
    to[10] = 0;
  }
  for (; b >= 0; b--) to[2 * b + 1] = to[2 * b] = par[b];
}

static void ps_map_34_to_20(int8_t *to, const int8_t *par, bool full) {
  to[0] = (int8_t)((2 * par[0] + par[1]) / 3);
  to[1] = (int8_t)((par[1] + 2 * par[2]) / 3);
  to[2] = (int8_t)((2 * par[3] + par[4]) / 3);
  to[3] = (int8_t)((par[4] + 2 * par[5]) / 3);
  to[4] = (int8_t)((par[6] + par[7]) / 2);
  to[5] = (int8_t)((par[8] + par[9]) / 2);
  to[6] = par[10];
  to[7] = par[11];
  to[8] = (int8_t)((par[12] + par[13]) / 2);
  to[9] = (int8_t)((par[14] + par[15]) / 2);
  to[10] = par[16];
  if (full) {
    to[11] = par[17];
    to[12] = par[18];
    to[13] = par[19];
    to[14] = (int8_t)((par[20] + par[21]) / 2);
    to[15] = (int8_t)((par[22] + par[23]) / 2);
    to[16] = (int8_t)((par[24] + par[25]) / 2);
    to[17] = (int8_t)((par[26] + par[27]) / 2);
    to[18] = (int8_t)((par[28] + par[29] + par[30] + par[31]) / 4);
    to[19] = (int8_t)((par[32] + par[33]) / 2);
  }
}

static void ps_map_10_to_34(int8_t *to, const int8_t *par, bool full) {
  static const int8_t FROM[34] = {0, 0, 0, 1, 1, 1, 2, 2, 2, 2, 3, 3, 4, 4, 4, 4, 5,
                                  5, 6, 6, 7, 7, 7, 7, 8, 8, 8, 8, 9, 9, 9, 9, 9, 9};
  if (!full) to[16] = 0;
  for (int32_t k = full ? 33 : 15; k >= 0; k--) to[k] = par[FROM[k]];
}

static void ps_map_20_to_34(int8_t *to, const int8_t *par, bool full) {
  static const int8_t FROM[34] = {0,  0,  1,  2,  2,  3,  4,  4,  5,  5,  6,  7,  8,  8,  9,  9,  10,
                                  11, 12, 13, 14, 14, 15, 15, 16, 16, 17, 17, 18, 18, 18, 18, 19, 19};
  for (int32_t k = full ? 33 : 16; k >= 0; k--) to[k] = par[FROM[k]];
  to[1] = (int8_t)((par[0] + par[1]) / 2);
  to[4] = (int8_t)((par[2] + par[3]) / 2);
}

static void ps_val_20_to_34(float *par) {
  static const int8_t FROM[34] = {0,  0,  1,  2,  2,  3,  4,  4,  5,  5,  6,  7,  8,  8,  9,  9,  10,
                                  11, 12, 13, 14, 14, 15, 15, 16, 16, 17, 17, 18, 18, 18, 18, 19, 19};
  for (int32_t k = 33; k > 4; k--) par[k] = par[FROM[k]];
  par[4] = (par[2] + par[3]) * 0.5f;
  par[3] = par[2];
  par[2] = par[1];
  par[1] = (par[0] + par[1]) * 0.5f;
}

static void ps_val_34_to_20(float *par) {
  par[0] = (2 * par[0] + par[1]) * 0.33333333f;
  par[1] = (par[1] + 2 * par[2]) * 0.33333333f;
  par[2] = (2 * par[3] + par[4]) * 0.33333333f;
  par[3] = (par[4] + 2 * par[5]) * 0.33333333f;
  par[4] = (par[6] + par[7]) * 0.5f;
  par[5] = (par[8] + par[9]) * 0.5f;
  par[6] = par[10];
  par[7] = par[11];
  par[8] = (par[12] + par[13]) * 0.5f;
  par[9] = (par[14] + par[15]) * 0.5f;
  par[10] = par[16];
  par[11] = par[17];
  par[12] = par[18];
  par[13] = par[19];
  par[14] = (par[20] + par[21]) * 0.5f;
  par[15] = (par[22] + par[23]) * 0.5f;
  par[16] = (par[24] + par[25]) * 0.5f;
  par[17] = (par[26] + par[27]) * 0.5f;
  par[18] = (par[28] + par[29] + par[30] + par[31]) * 0.25f;
  par[19] = (par[32] + par[33]) * 0.5f;
}

// A frame's parameters at the resolution it is mixed at, or the parameters
// themselves where they already are.
static const int8_t (*ps_remap(int8_t (*to)[PS_PARAMETERS], const int8_t (*par)[PS_PARAMETERS], int32_t count,
                               int32_t envelopes, bool full, bool is34))[PS_PARAMETERS] {
  if (is34 ? count == 20 || count == 11 : count == 34 || count == 17) {
    for (int32_t e = 0; e < envelopes; e++) (is34 ? ps_map_20_to_34 : ps_map_34_to_20)(to[e], par[e], full);
  } else if (count == 10 || count == 5) {
    for (int32_t e = 0; e < envelopes; e++) (is34 ? ps_map_10_to_34 : ps_map_10_to_20)(to[e], par[e], full);
  } else {
    return par;
  }
  return (const int8_t(*)[PS_PARAMETERS])to;
}

static void ps_interpolate(float (*l)[2], float (*r)[2], const float h[2][4], const float step[2][4], int32_t len,
                           bool phase) {
  float h0 = h[0][0], h1 = h[0][1], h2 = h[0][2], h3 = h[0][3];
  float i0 = h[1][0], i1 = h[1][1], i2 = h[1][2], i3 = h[1][3];
  for (int32_t n = 0; n < len; n++) {
    const float l_re = l[n][0], l_im = l[n][1], r_re = r[n][0], r_im = r[n][1];
    h0 += step[0][0];
    h1 += step[0][1];
    h2 += step[0][2];
    h3 += step[0][3];
    if (!phase) {
      l[n][0] = h0 * l_re + h2 * r_re;
      l[n][1] = h0 * l_im + h2 * r_im;
      r[n][0] = h1 * l_re + h3 * r_re;
      r[n][1] = h1 * l_im + h3 * r_im;
      continue;
    }
    i0 += step[1][0];
    i1 += step[1][1];
    i2 += step[1][2];
    i3 += step[1][3];
    l[n][0] = h0 * l_re + h2 * r_re - i0 * l_im - i2 * r_im;
    l[n][1] = h0 * l_im + h2 * r_im + i0 * l_re + i2 * r_re;
    r[n][0] = h1 * l_re + h3 * r_re - i1 * l_im - i3 * r_im;
    r[n][1] = h1 * l_im + h3 * r_im + i1 * l_re + i3 * r_re;
  }
}

// Section 8.6.4.6's mixing: each envelope's matrix from its intensity
// difference and coherence, rotated by the phase parameters where there are
// any, and interpolated from the envelope before across the slots between.
static void ps_stereo(Ps *ps, bool is34) {
  int8_t iid_buf[PS_ENVELOPES][PS_PARAMETERS], icc_buf[PS_ENVELOPES][PS_PARAMETERS];
  int8_t ipd_buf[PS_ENVELOPES][PS_PARAMETERS], opd_buf[PS_ENVELOPES][PS_PARAMETERS];
  const int8_t(*ipd)[PS_PARAMETERS] = (const int8_t(*)[PS_PARAMETERS])ipd_buf;
  const int8_t(*opd)[PS_PARAMETERS] = (const int8_t(*)[PS_PARAMETERS])opd_buf;
  const float(*lut)[8][4] = (const float(*)[8][4])(ps->icc_mode < 3 ? PS_HA : PS_HB);
  float(*H)[2][PS_ENVELOPES + 1][PS_PARAMETERS] = ps->H;
  if (ps->envelopes_old)
    for (int32_t q = 0; q < 4; q++)
      for (int32_t part = 0; part < 2; part++) memcpy(H[q][part][0], H[q][part][ps->envelopes_old], sizeof H[q][part][0]);
  const int8_t(*iid)[PS_PARAMETERS] = ps_remap(iid_buf, (const int8_t(*)[PS_PARAMETERS])ps->iid, ps->iid_count,
                                               ps->envelopes, true, is34);
  const int8_t(*icc)[PS_PARAMETERS] = ps_remap(icc_buf, (const int8_t(*)[PS_PARAMETERS])ps->icc, ps->icc_count,
                                               ps->envelopes, true, is34);
  if (ps->phase_on) {
    ipd = ps_remap(ipd_buf, (const int8_t(*)[PS_PARAMETERS])ps->ipd, ps->phase_count, ps->envelopes, false, is34);
    opd = ps_remap(opd_buf, (const int8_t(*)[PS_PARAMETERS])ps->opd, ps->phase_count, ps->envelopes, false, is34);
  }
  if (is34 != ps->is34_old) {
    for (int32_t q = 0; q < 4; q++)
      for (int32_t part = 0; part < 2; part++) (is34 ? ps_val_20_to_34 : ps_val_34_to_20)(H[q][part][0]);
    memset(ps->ipd_hist, 0, 17);
    memset(ps->opd_hist, 0, 17);
  }
  const int8_t *k_to_i = is34 ? PS_K_TO_I_34 : PS_K_TO_I_20;
  const int32_t params = is34 ? 34 : 20, phases = is34 ? 17 : 11, bands = is34 ? 91 : 71;
  for (int32_t e = 0; e < ps->envelopes; e++) {
    for (int32_t b = 0; b < params; b++) {
      const float *h = lut[iid[e][b] + 7 + 23 * ps->iid_fine][icc[e][b]];
      float h11 = h[0], h12 = h[1], h21 = h[2], h22 = h[3];
      if (ps->phase_on && b < phases) {
        const int32_t o = ps->opd_hist[b] * 8 + opd[e][b], i = ps->ipd_hist[b] * 8 + ipd[e][b];
        const float opd_re = PS_PD_RE[o], opd_im = PS_PD_IM[o], ipd_re = PS_PD_RE[i], ipd_im = PS_PD_IM[i];
        ps->opd_hist[b] = (int8_t)(o & 0x3f);
        ps->ipd_hist[b] = (int8_t)(i & 0x3f);
        const float adj_re = opd_re * ipd_re + opd_im * ipd_im;
        const float adj_im = opd_im * ipd_re - opd_re * ipd_im;
        H[0][1][e + 1][b] = h11 * opd_im;
        h11 = h11 * opd_re;
        H[1][1][e + 1][b] = h12 * adj_im;
        h12 = h12 * adj_re;
        H[2][1][e + 1][b] = h21 * opd_im;
        h21 = h21 * opd_re;
        H[3][1][e + 1][b] = h22 * adj_im;
        h22 = h22 * adj_re;
      }
      H[0][0][e + 1][b] = h11;
      H[1][0][e + 1][b] = h12;
      H[2][0][e + 1][b] = h21;
      H[3][0][e + 1][b] = h22;
    }
    const int32_t start = ps->border[e], stop = ps->border[e + 1];
    if (stop == start) continue;
    const float width = 1.f / (float)(stop - start);
    for (int32_t k = 0; k < bands; k++) {
      const int32_t b = k_to_i[k];
      float h[2][4] = {{0}}, step[2][4] = {{0}};
      // FFmpeg negates the imaginary half of the lowest bands' matrices,
      // which the reference decoder's output agrees with.
      const bool negate = is34 ? k >= 9 && k <= 13 : k <= 1;
      for (int32_t q = 0; q < 4; q++) {
        h[0][q] = H[q][0][e][b];
        step[0][q] = (H[q][0][e + 1][b] - h[0][q]) * width;
        if (ps->phase_on) {
          h[1][q] = negate ? -H[q][1][e][b] : H[q][1][e][b];
          step[1][q] = (H[q][1][e + 1][b] - h[1][q]) * width;
        }
      }
      ps_interpolate(ps->L[k] + 1 + start, ps->R[k] + 1 + start, (const float(*)[4])h, (const float(*)[4])step,
                     stop - start, ps->phase_on);
    }
  }
}

// Section 8.6.4's stereo from one channel: `L` in and both out, over the
// frame's 32 slots whatever its length, as FFmpeg runs it.
static void ps_apply(Ps *ps, float L[2][38][64], float R[2][38][64], int32_t top) {
  const bool is34 = ps->is34;
  const int32_t bands = is34 ? 91 : 71, allpass = is34 ? 50 : 30;
  top += bands - 64;
  memset(ps->delay + top, 0, (size_t)(bands - top) * sizeof ps->delay[0]);
  if (top < allpass) memset(ps->ap_delay + top, 0, (size_t)(allpass - top) * sizeof ps->ap_delay[0]);
  ps_hybrid_analysis(ps, L, is34);
  ps_decorrelate(ps, is34);
  ps_stereo(ps, is34);
  ps_hybrid_synthesis(L, (const float(*)[PS_SLOTS][2])ps->L, is34);
  ps_hybrid_synthesis(R, (const float(*)[PS_SLOTS][2])ps->R, is34);
}

// ---- SBR: a frame's payload and its application -----------------------------------------------------

static bool sbr_single_read(Sbr *s, Bits *b, int32_t slots) {
  SbrChannel *c = &s->ch[0];
  if (bits_bit(b)) bits_get(b, 4);
  if (!sbr_grid_read(s, b, c, slots)) return false;
  sbr_dtdf_read(b, c);
  sbr_invf_read(s, b, c);
  if (!sbr_envelope_read(s, b, c, 0) || !sbr_noise_read(s, b, c, 0)) return false;
  sbr_harmonics_read(s, b, c);
  return true;
}

static bool sbr_pair_read(Sbr *s, Bits *b, int32_t slots) {
  SbrChannel *l = &s->ch[0], *r = &s->ch[1];
  if (bits_bit(b)) bits_get(b, 8);
  if ((s->coupling = bits_bit(b))) {
    if (!sbr_grid_read(s, b, l, slots)) return false;
    sbr_grid_copy(r, l);
    sbr_dtdf_read(b, l);
    sbr_dtdf_read(b, r);
    sbr_invf_read(s, b, l);
    memcpy(r->invf[1], r->invf[0], 5);
    memcpy(r->invf[0], l->invf[0], 5);
    if (!sbr_envelope_read(s, b, l, 0) || !sbr_noise_read(s, b, l, 0)) return false;
    if (!sbr_envelope_read(s, b, r, 1) || !sbr_noise_read(s, b, r, 1)) return false;
  } else {
    if (!sbr_grid_read(s, b, l, slots) || !sbr_grid_read(s, b, r, slots)) return false;
    sbr_dtdf_read(b, l);
    sbr_dtdf_read(b, r);
    sbr_invf_read(s, b, l);
    sbr_invf_read(s, b, r);
    if (!sbr_envelope_read(s, b, l, 0) || !sbr_envelope_read(s, b, r, 1)) return false;
    if (!sbr_noise_read(s, b, l, 0) || !sbr_noise_read(s, b, r, 1)) return false;
  }
  sbr_harmonics_read(s, b, l);
  sbr_harmonics_read(s, b, r);
  return true;
}

enum { SBR_EXTENSION_PS = 2 };

// Section 4.4.2.8's sbr_data, answering the bits it took.
static int64_t sbr_data_read(AacDecoder *d, Sbr *s, Bits *b, int32_t id, int32_t slots) {
  const int64_t start = b->at;
  s->id_aac = id;
  s->ready = true;
  const bool ok = id == EL_SCE || id == EL_CCE ? sbr_single_read(s, b, slots) : id == EL_CPE && sbr_pair_read(s, b, slots);
  if (!ok) {
    sbr_off(s);
    return b->at - start;
  }
  if (bits_bit(b)) {
    int32_t size = (int32_t)bits_get(b, 4);
    if (size == 15) size += (int32_t)bits_get(b, 8);
    int64_t left = 8 * (int64_t)size;
    while (left > 7) {
      left -= 2;
      const int32_t extension = (int32_t)bits_get(b, 2);
      if (extension == SBR_EXTENSION_PS && d->ps) {
        if (!s->ps && !(s->ps = calloc(1, sizeof *s->ps))) return -1;
        left -= ps_read(s->ps, b, left);
        continue;
      }
      b->at += left;
      left = 0;
    }
    if (left > 0) b->at += left;
  }
  return b->at - start;
}

// The SBR payload of a fill element after `e`: the host reads past all of
// it, and a payload that ran over its count turns SBR off.
static bool sbr_extension_read(AacDecoder *d, Element *e, int32_t type, Bits *host, bool crc, int32_t count) {
  if (!e->sbr && !(e->sbr = sbr_new())) return false;
  Sbr *s = e->sbr;
  Bits b = *host;
  host->at += 8 * (int64_t)count - 4;
  s->reset = false;
  if (!s->sample_rate) s->sample_rate = 2 * d->rate;
  if (!d->ext_rate) d->ext_rate = 2 * d->rate;
  int64_t used = 0;
  if (crc) {
    bits_get(&b, 10);
    used += 10;
  }
  s->kx[0] = s->kx[1];
  s->m[0] = s->m[1];
  s->kx_m_pushed = true;
  used++;
  if (bits_bit(&b)) {
    const int64_t at = b.at;
    sbr_header_read(s, &b);
    used += b.at - at;
  }
  if (s->reset) sbr_reset(s);
  if (s->start) {
    const int64_t took = sbr_data_read(d, s, &b, type, d->framing->n == 960 ? 15 : 16);
    if (took < 0) return false;
    used += took;
  }
  const int64_t align = ((int64_t)count * 8 - 4 - used) & 7;
  if ((used + align + 4) >> 3 > count) sbr_off(s);
  return true;
}

static void sbr_apply(AacDecoder *d, Element *e, int32_t type) {
  if (!e->sbr && !(e->sbr = sbr_new())) return;
  Sbr *s = e->sbr;
  const bool half = d->ext_rate < s->sample_rate;
  const int32_t slots = d->framing->n == 960 ? 15 : 16;
  int32_t channels = type == EL_CPE ? 2 : 1;
  if (type != s->id_aac || (s->start && !s->ready)) sbr_off(s);
  if (!s->kx_m_pushed) {
    s->kx[0] = s->kx[1];
    s->m[0] = s->m[1];
  } else {
    s->kx_m_pushed = false;
  }
  if (s->start) {
    sbr_dequantise(s, type);
    s->ready = false;
  }
  for (int32_t ch = 0; ch < channels; ch++) {
    SbrChannel *c = &s->ch[ch];
    sbr_analysis(c, e->ch[ch].out, slots);
    sbr_low_band(s, c, slots);
    c->y_pos ^= 1;
    if (s->start) {
      sbr_inverse_filter(s);
      sbr_chirp(s, c);
      sbr_high_band(s, c);
      if (sbr_map(s, c)) {
        sbr_estimate(s, c);
        sbr_gains(s, c);
        sbr_assemble(s, c);
      }
    }
    sbr_combine(s, ch, slots);
  }
  if (d->ps == 1) {
    if (s->ps && s->ps->start)
      ps_apply(s->ps, s->X[0], s->X[1], s->kx[1] + s->m[1]);
    else
      memcpy(s->X[1], s->X[0], sizeof s->X[0]);
    channels = 2;
  }
  sbr_synthesis(&s->ch[0], e->ch[0].out, s->X[0], slots, half);
  if (channels == 2) sbr_synthesis(&s->ch[1], e->ch[1].out, s->X[1], slots, half);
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

// One payload of a fill element that has `count` bytes left, after the
// channel element `prev` of `prev_type`: the bytes it took, or -1 where it
// stops the frame.
static int32_t extension_read(AacDecoder *d, Bits *b, int32_t count, Element *prev, int32_t prev_type) {
  const int32_t type = (int32_t)bits_get(b, 4);
  switch (type) {
    case EXT_SBR_DATA:
    case EXT_SBR_DATA_CRC:
      // Before any channel element FFmpeg reads nothing past the type; a
      // stream saying it has no SBR, or one whose SBR starts after its first
      // frame, has it passed over.
      if (!prev) return count;
      if (d->sbr == 0 || (d->sbr == -1 && d->locked)) {
        b->at += 8 * (int64_t)count - 4;
        return count;
      }
      if (d->ps == -1 && !d->locked && d->output_count == 1) {
        // Mono HE-AAC comes out as parametric stereo, two channels, whether
        // or not the stream carries any.
        d->sbr = d->ps = 1;
        Placed layout[MAX_LAYOUT];
        memcpy(layout, d->layout, sizeof layout);
        if (!layout_apply(d, layout, d->layout_count)) return -1;
      } else {
        d->sbr = 1;
      }
      return sbr_extension_read(d, prev, prev_type, b, type == EXT_SBR_DATA_CRC, count) ? count : -1;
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
  Element *prev = NULL;
  int32_t prev_type = EL_END;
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
        prev = e;
        prev_type = type;
        break;
      }
      case EL_CCE: {
        Element *e = element_for(d, type, tag);
        if (!e || !cce_read(d, b, e)) return false;
        e->present = true;
        prev = e;
        prev_type = type;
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
          const int32_t took = extension_read(d, b, count, prev, prev_type);
          if (took < 0) return false;
          count -= took;
        }
        break;
      }
    }
    if (bits_left(b) < 3) return false;
  }
  if (!audio) return true;
  const int32_t doubled = d->sbr == 1 && d->ext_rate > d->rate;
  d->frame_samples = d->framing->n << doubled;
  d->out_rate = d->rate << doubled;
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
        if (d->sbr > 0) sbr_apply(d, e, type);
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

static void tables_once(void) {
  tables_build();
  ps_tables_build();
}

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
    for (int32_t tag = 0; tag < MAX_TAGS; tag++) element_free(d->elements[type][tag]);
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
int32_t tsi_aac_rate(const AacDecoder *d) { return d->out_rate ? d->out_rate : d->rate; }
const char *tsi_aac_unbuilt(const AacDecoder *d) { return d->unbuilt; }
