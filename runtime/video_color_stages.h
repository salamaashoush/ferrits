// Skia's highp raster pipeline stages for one image drawn into another,
// included by `video_color.c` once for each way a multiply-add is made.
// `STAGES_NAME` names the function this defines and `MAD` and `NMAD` are
// `f * m + a` and `a - f * m`, fused or not. Every comparison and clamp is
// written the way `_mm_max_ps` and `_mm_min_ps` answer it, which is what a
// NaN comes out of.

#define STAGES_CAT2(a, b) a##_##b
#define STAGES_CAT(a, b) STAGES_CAT2(a, b)
#define H(n) STAGES_CAT(STAGES_NAME, n)

STAGES_ATTR static inline float H(mx)(float a, float b) { return a > b ? a : b; }
STAGES_ATTR static inline float H(mn)(float a, float b) { return a < b ? a : b; }

STAGES_ATTR static inline uint32_t H(bits)(float f) {
  uint32_t u;
  memcpy(&u, &f, sizeof u);
  return u;
}

STAGES_ATTR static inline float H(float_of)(uint32_t u) {
  float f;
  memcpy(&f, &u, sizeof f);
  return f;
}

STAGES_ATTR static inline float H(log2)(float x) {
  const float e = (float)(int32_t)H(bits)(x) * (1.0f / (1 << 23));
  const float m = H(float_of)((H(bits)(x) & 0x007fffffu) | 0x3f000000u);
  return NMAD(m, 1.498030302f, e - 124.225514990f) - 1.725879990f / (0.3520887068f + m);
}

STAGES_ATTR static inline float H(pow2)(float x) {
  const float f = x - floorf(x);
  float approx = NMAD(f, 1.490129070f, x + 121.274057500f);
  approx += 27.728023300f / (4.84252568f - f);
  approx *= 1.0f * (1 << 23);
  approx = H(mn)(H(mx)(approx, 0.0f), 2139095040.0f);
  return H(float_of)((uint32_t)(int32_t)lrintf(approx));
}

STAGES_ATTR static inline float H(powf)(float x, float y) {
  return x == 0 || x == 1 ? x : H(pow2)(H(log2)(x) * y);
}

STAGES_ATTR static inline float H(exp)(float x) { return H(pow2)(1.4426950408889634074f * x); }

// A transfer function of whichever kind `appendTransferFunction` picks for
// it, with the sign of `v` carried through.
STAGES_ATTR static inline float H(transfer)(const skcms_TransferFunction *t, skcms_TFType type, float v) {
  const uint32_t sign = H(bits)(v) & 0x80000000u;
  v = H(float_of)(H(bits)(v) ^ sign);
  float r;
  if (type == skcms_TFType_PQish) {
    const float p = H(powf)(v, t->c);
    r = H(powf)(H(mx)(MAD(t->b, p, t->a), 0.0f) / MAD(t->e, p, t->d), t->f);
  } else if (type == skcms_TFType_HLGish) {
    const float R = t->a, G = t->b, a = t->c, b = t->d, c = t->e, K = t->f + 1.0f;
    const float h = v * R <= 1 ? H(powf)(v * R, G) : H(exp)((v - c) * a) + b;
    return K * H(float_of)(sign | H(bits)(h));
  } else if (t->a == 1 && t->b == 0 && t->c == 0 && t->d == 0 && t->e == 0 && t->f == 0) {
    r = H(powf)(v, t->g);
  } else {
    r = v <= t->d ? MAD(t->c, v, t->f) : H(powf)(MAD(t->a, v, t->b), t->g) + t->e;
  }
  return H(float_of)(sign | H(bits)(r));
}

STAGES_ATTR static inline void H(ootf)(const float *y, float *r, float *g, float *b) {
  float lum = y[0] * *r + y[1] * *g + y[2] * *b;
  const uint32_t sign = H(bits)(lum) & 0x80000000u;
  lum = H(float_of)(H(bits)(lum) ^ sign);
  const float k = H(float_of)(sign | H(bits)(H(powf)(lum, y[3])));
  *r = *r * k;
  *g = *g * k;
  *b = *b * k;
}

STAGES_ATTR static inline void H(unpremul)(float *r, float *g, float *b, float a) {
  const float inv = 1.0f / a;
  const float scale = inv < INFINITY ? inv : 0.0f;
  *r *= scale;
  *g *= scale;
  *b *= scale;
}

STAGES_ATTR static inline float H(clamp01)(float v) { return H(mn)(H(mx)(0.0f, v), 1.0f); }

STAGES_ATTR static inline uint8_t H(unorm)(float v) {
  return (uint8_t)(uint32_t)(int32_t)lrintf(H(mn)(H(mx)(0.0f, MAD(v, 255.0f, 0.0f)), 255.0f));
}

STAGES_ATTR static void STAGES_NAME(const Steps *s, const uint8_t *src, int src_stride, uint8_t *dst,
                                    int dst_stride, int w, int h, bool rgba) {
  const skcms_TFType src_type = s->linearize ? skcms_TransferFunction_getType(&s->src_tf) : skcms_TFType_Invalid;
  const skcms_TFType dst_type = s->encode ? skcms_TransferFunction_getType(&s->dst_inv) : skcms_TFType_Invalid;
  const float *m = s->matrix;
  for (int y = 0; y < h; y++) {
    const uint8_t *in = src + (int64_t)y * src_stride;
    uint8_t *out = dst + (int64_t)y * dst_stride;
    for (int x = 0; x < w; x++, in += 4, out += 4) {
      // `load_8888` and `swap_rb`, the image being BGRA in memory.
      float r = (float)in[2] * (1 / 255.0f), g = (float)in[1] * (1 / 255.0f);
      float b = (float)in[0] * (1 / 255.0f), a = (float)in[3] * (1 / 255.0f);
      if (s->unpremul) H(unpremul)(&r, &g, &b, a);
      if (s->linearize) {
        r = H(transfer)(&s->src_tf, src_type, r);
        g = H(transfer)(&s->src_tf, src_type, g);
        b = H(transfer)(&s->src_tf, src_type, b);
      }
      if (s->src_ootf) H(ootf)(s->src_ootf_y, &r, &g, &b);
      if (s->gamut) {
        const float R = MAD(r, m[0], MAD(g, m[3], b * m[6]));
        const float G = MAD(r, m[1], MAD(g, m[4], b * m[7]));
        const float B = MAD(r, m[2], MAD(g, m[5], b * m[8]));
        r = R;
        g = G;
        b = B;
      }
      if (s->tone_map) {
        const float v = H(mx)(r, H(mx)(g, b));
        if (v > 0.0f) {
          const float k = MAD(v, s->tone_map_inv_peak2, 1.0f) / (1.0f + v);
          r *= k;
          g *= k;
          b *= k;
        }
      }
      if (s->dst_ootf) H(ootf)(s->dst_ootf_y, &r, &g, &b);
      if (s->encode) {
        r = H(transfer)(&s->dst_inv, dst_type, r);
        g = H(transfer)(&s->dst_inv, dst_type, g);
        b = H(transfer)(&s->dst_inv, dst_type, b);
      }
      if (s->premul) {
        r = r * a;
        g = g * a;
        b = b * a;
      }
      r = H(clamp01)(r);
      g = H(clamp01)(g);
      b = H(clamp01)(b);
      a = H(clamp01)(a);
      H(unpremul)(&r, &g, &b, a);
      const uint8_t R8 = H(unorm)(r), G8 = H(unorm)(g), B8 = H(unorm)(b), A8 = H(unorm)(a);
      out[0] = rgba ? R8 : B8;
      out[1] = G8;
      out[2] = rgba ? B8 : R8;
      out[3] = A8;
    }
  }
}

#undef H
#undef STAGES_CAT
#undef STAGES_CAT2
