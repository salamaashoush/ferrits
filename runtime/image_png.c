// PNG as Chrome 154 decodes it: Blink's `PngImageDecoder` over Skia's
// `SkPngRustCodec`, which reads the file with the Rust `png` crate. The
// crate's chunk state machine is ported here, because which damaged files a
// page still decodes is its to decide: an ancillary chunk with a bad CRC or a
// malformed body is skipped, a critical one fails the image, the zlib
// checksum is never checked, image data past the last row is ignored, and
// the last `IDAT` must be followed by the header of another chunk. The
// inflating is zlib-ng's where the crate's is `fdeflate`; both stop where
// the frame is full.
//
// What a row becomes is Skia's: the crate expands low bit depths and a
// `tRNS` colour to eight bits and alpha and strips 16-bit gray to its high
// byte, and Skia's swizzler writes BGRA, keeping the high byte of 16-bit
// colour and looking indices up in a table padded with the last colour. No
// colour conversion happens: Blink tags the frame with the file's colour
// space rather than converting its pixels.

#include "image_decode.h"

#include "except.h"

#include <stdlib.h>
#include <string.h>

#include "zlib-ng.h"

// The crate's `ColorType`.
enum { GRAY = 0, RGB = 2, INDEXED = 3, GRAY_ALPHA = 4, RGBA = 6 };

// `ChunkAction`.
enum { PROCESS, SKIP, REJECT };

// The state of `StreamingDecoder`: the u32s it reads, a chunk's body, and
// image data.
enum { S_SIG1, S_SIG2, S_LENGTH, S_TYPE, S_CRC, S_SEQ, S_DATA, S_IMAGE, S_NONE };

// What a step answers, which is `Decoded` and the errors.
enum {
  D_NOTHING, D_CHUNK_BEGIN, D_CHUNK_COMPLETE, D_IMAGE_DATA, D_IMAGE_FLUSHED, D_SKIPPED, D_BAD_ANCILLARY,
  // `UnexpectedEof`, which more data resumes.
  D_EOF,
  // A format error, and one that is not: `IoError(InvalidData)`,
  // `LimitsExceeded` and `Parameter`. Only the first is benign in an
  // ancillary chunk; after either the decoder is done.
  D_FORMAT,
  D_FATAL,
};

// `SkCodec::Result`, the ones decoding answers.
enum { R_SUCCESS, R_INCOMPLETE, R_ERROR };

#define TYPE(a, b, c, d) ((uint32_t)(a) << 24 | (uint32_t)(b) << 16 | (uint32_t)(c) << 8 | (uint32_t)(d))
enum {
  IHDR = TYPE('I', 'H', 'D', 'R'), PLTE = TYPE('P', 'L', 'T', 'E'), IDAT = TYPE('I', 'D', 'A', 'T'),
  IEND = TYPE('I', 'E', 'N', 'D'), FDAT = TYPE('f', 'd', 'A', 'T'), SBIT = TYPE('s', 'B', 'I', 'T'),
  TRNS = TYPE('t', 'R', 'N', 'S'), PHYS = TYPE('p', 'H', 'Y', 's'), GAMA = TYPE('g', 'A', 'M', 'A'),
  ACTL = TYPE('a', 'c', 'T', 'L'), FCTL = TYPE('f', 'c', 'T', 'L'), CHRM = TYPE('c', 'H', 'R', 'M'),
  SRGB = TYPE('s', 'R', 'G', 'B'), CICP = TYPE('c', 'I', 'C', 'P'), MDCV = TYPE('m', 'D', 'C', 'V'),
  CLLI = TYPE('c', 'L', 'L', 'I'), BKGD = TYPE('b', 'K', 'G', 'D'), EXIF = TYPE('e', 'X', 'I', 'f'),
  ICCP = TYPE('i', 'C', 'C', 'P'),
};

static bool critical(uint32_t type) { return !(type & 0x20000000u); }

typedef struct Fctl {
  uint32_t seq, width, height, x, y;
  uint16_t delay_num, delay_den;
  uint8_t dispose, blend;
} Fctl;

// `png::Info`, the parts anything here reads.
typedef struct Info {
  bool present;
  uint32_t width, height;
  uint8_t bit_depth, color_type;
  bool interlaced;
  uint8_t palette[768];
  size_t palette_len;
  bool has_palette;
  uint8_t trns[256];
  size_t trns_len;
  bool has_trns;
  uint8_t sbit[4];
  size_t sbit_len;
  bool has_sbit;
  bool has_gama, has_chrm, has_srgb, has_cicp, has_phys, has_mdcv, has_clli, has_bkgd, has_exif;
  uint32_t gama;
  uint32_t chrm[8];
  uint8_t cicp[4];
  uint8_t *icc;
  size_t icc_len;
  uint8_t *exif;
  size_t exif_len;
  bool has_actl;
  uint32_t num_frames, num_plays;
  bool has_fctl;
  Fctl fctl;
} Info;

typedef struct Png {
  // `StreamingDecoder`.
  int state;
  size_t pos;
  uint32_t length, type, current, crc, remaining;
  int action;
  bool have_idat, have_iccp, ready_idat, ready_fdat, has_seq;
  uint32_t seq;
  Info info;
  // `ZlibStream`: the zlib header fdeflate checks, zlib-ng's raw inflate
  // behind it, and the four checksum bytes after the last block, which
  // fdeflate reads before it calls itself done.
  zng_stream z;
  bool z_open, z_started, z_end, z_done;
  int z_header, z_trailer;
  uint8_t z_bytes[2];
  // `Reader`: the frame being read, its rows, and the row buffers.
  uint32_t frame_width, frame_height;
  size_t rowlen, bpp;
  int pass;
  uint32_t line, pass_lines, pass_samples;
  bool rows_done, consumed_and_flushed;
  uint8_t *cur, *prev;
  size_t filled;
  // The transformations Skia asks for.
  bool expand, strip16;
  // Where Skia puts a decoded row of the frame: the BGRA bitmap Blink gave
  // it, at the frame's offset.
  uint8_t *pixels;
  size_t stride;
  uint32_t x, y;
  // Skia's codec, once `MakeFromStream` succeeded.
  bool codec;
  int out_color_type, out_bits;
  bool opaque;
  uint32_t table[256];
  uint8_t *xform;
} Png;

static Png *png_of(Image *img) { return img->codec; }

// ---- the chunk state machine ------------------------------------------------------

static uint32_t be32(const uint8_t *p) { return (uint32_t)p[0] << 24 | (uint32_t)p[1] << 16 | (uint32_t)p[2] << 8 | p[3]; }

static void z_reset(Png *p) {
  if (p->z_open) zng_inflateReset(&p->z);
  p->z_started = p->z_end = p->z_done = false;
  p->z_header = 0;
  p->z_trailer = 0;
}

// What the inflater does with `in` for the frame's rows: false for a format
// error. `*used` is what it consumed.
static bool z_feed(Png *p, const uint8_t *in, size_t n, size_t *used);

// `start_chunk`: the length a known chunk may have, and what to do with one
// that is unknown.
static int start_chunk(Png *p, uint32_t type, uint32_t length) {
  uint32_t lo, hi;
  switch (type) {
  case IHDR: lo = hi = 13; break;
  case PLTE: lo = 3; hi = 768; break;
  case IEND: lo = hi = 0; break;
  case SBIT: lo = 1; hi = 4; break;
  case TRNS: lo = 1; hi = 256; break;
  case PHYS: lo = hi = 9; break;
  case GAMA: lo = hi = 4; break;
  case ACTL: lo = hi = 8; break;
  case FCTL: lo = hi = 26; break;
  case CHRM: lo = hi = 32; break;
  case SRGB: lo = hi = 1; break;
  case CICP: lo = hi = 4; break;
  case MDCV: lo = hi = 24; break;
  case CLLI: lo = hi = 8; break;
  case BKGD: lo = 1; hi = 6; break;
  case EXIF:
  case ICCP: lo = 0; hi = UINT32_MAX >> 1; break;
  default:
    if (critical(type)) return D_FORMAT;
    p->action = SKIP;
    return D_NOTHING;
  }
  if (length < lo || length > hi) {
    if (type == IHDR || type == PLTE || type == IEND || type == FCTL) return D_FORMAT;
    p->action = REJECT;
  } else {
    p->action = PROCESS;
  }
  return D_NOTHING;
}

// The chunk parsers, each over the chunk's whole body. D_FORMAT is a format
// error, D_FATAL one that is not.
static int parse_ihdr(Png *p, const uint8_t *b) {
  Info *in = &p->info;
  if (in->present) return D_FORMAT;
  const uint32_t w = be32(b), h = be32(b + 4);
  if (!w || !h) return D_FORMAT;
  const uint8_t depth = b[8], color = b[9];
  if (depth != 1 && depth != 2 && depth != 4 && depth != 8 && depth != 16) return D_FORMAT;
  if (color != GRAY && color != RGB && color != INDEXED && color != GRAY_ALPHA && color != RGBA) return D_FORMAT;
  if ((depth < 8 && (color == RGB || color == GRAY_ALPHA || color == RGBA)) || (depth == 16 && color == INDEXED))
    return D_FORMAT;
  if (b[10] != 0 || b[11] != 0 || b[12] > 1) return D_FORMAT;
  in->present = true;
  in->width = w;
  in->height = h;
  in->bit_depth = depth;
  in->color_type = color;
  in->interlaced = b[12] == 1;
  return D_NOTHING;
}

static int parse_chunk(Png *p, uint32_t type, const uint8_t *b, uint32_t n) {
  Info *in = &p->info;
  switch (type) {
  case IHDR: return parse_ihdr(p, b);
  case PLTE:
    if (in->has_palette) return D_FORMAT;
    memcpy(in->palette, b, n);
    in->palette_len = n;
    in->has_palette = true;
    return D_NOTHING;
  case IEND:
  case IDAT:
  case FDAT: return D_NOTHING;
  case SBIT: {
    if (in->has_palette || p->have_idat || in->has_sbit) return D_FORMAT;
    const unsigned depth = in->color_type == INDEXED ? 8 : in->bit_depth;
    const size_t expected = in->color_type == GRAY ? 1 : in->color_type == GRAY_ALPHA ? 2 : in->color_type == RGBA ? 4 : 3;
    if (n != expected) return D_FORMAT;
    for (uint32_t i = 0; i < n; i++)
      if (b[i] < 1 || b[i] > depth) return D_FORMAT;
    memcpy(in->sbit, b, n);
    in->sbit_len = n;
    in->has_sbit = true;
    return D_NOTHING;
  }
  case TRNS:
    if (in->has_trns) return D_FORMAT;
    if (in->color_type == GRAY) {
      if (n < 2) return D_FORMAT;
      memcpy(in->trns, b, n);
      in->trns_len = n;
      if (in->bit_depth < 16) {
        in->trns[0] = in->trns[1];
        in->trns_len = 1;
      }
    } else if (in->color_type == RGB) {
      if (n < 6) return D_FORMAT;
      memcpy(in->trns, b, n);
      in->trns_len = n;
      if (in->bit_depth < 16) {
        in->trns[0] = b[1];
        in->trns[1] = b[3];
        in->trns[2] = b[5];
        in->trns_len = 3;
      }
    } else if (in->color_type == INDEXED) {
      if (!in->has_palette || p->have_idat) return D_FORMAT;
      memcpy(in->trns, b, n);
      in->trns_len = n;
    } else {
      return D_FORMAT;
    }
    in->has_trns = true;
    return D_NOTHING;
  case PHYS:
    if (p->have_idat || in->has_phys || b[8] > 1) return D_FORMAT;
    in->has_phys = true;
    return D_NOTHING;
  case GAMA:
    if (p->have_idat || in->has_gama || !be32(b)) return D_FORMAT;
    in->gama = be32(b);
    in->has_gama = true;
    return D_NOTHING;
  case ACTL:
    if (p->have_idat || in->has_actl) return D_FORMAT;
    {
      const uint32_t frames = be32(b), plays = be32(b + 4);
      // A count of nought is not valid and more than 2^31-1 is not either;
      // both leave the chunk ignored.
      if (!frames || frames > 0x7FFFFFFF || plays > 0x7FFFFFFF) return D_NOTHING;
      in->num_frames = frames;
      in->num_plays = plays;
      in->has_actl = true;
    }
    return D_NOTHING;
  case FCTL: {
    const uint32_t seq = be32(b);
    if (p->has_seq ? seq != p->seq + 1 : seq != 0) return D_FORMAT;
    p->seq = seq;
    p->has_seq = true;
    z_reset(p);
    p->ready_fdat = p->have_idat;
    Fctl f = {seq, be32(b + 4), be32(b + 8), be32(b + 12), be32(b + 16), (uint16_t)(b[20] << 8 | b[21]),
              (uint16_t)(b[22] << 8 | b[23]), b[24], b[25]};
    if (f.dispose > 2 || f.blend > 1) return D_FORMAT;
    if (!f.width || !f.height) return D_FORMAT;
    if (f.x > in->width || f.width > in->width - f.x || f.y > in->height || f.height > in->height - f.y) return D_FORMAT;
    if (!p->have_idat && (f.x || f.y || f.width != in->width || f.height != in->height)) return D_FORMAT;
    in->fctl = f;
    in->has_fctl = true;
    return D_NOTHING;
  }
  case CHRM:
    if (p->have_idat || in->has_chrm) return D_FORMAT;
    for (int i = 0; i < 8; i++) in->chrm[i] = be32(b + 4 * i);
    in->has_chrm = true;
    return D_NOTHING;
  case SRGB:
    if (p->have_idat || in->has_srgb || b[0] > 3) return D_FORMAT;
    in->has_srgb = true;
    return D_NOTHING;
  case CICP:
    if (in->has_cicp || in->has_palette || p->have_idat) return D_FORMAT;
    if (b[3] > 1 || b[2] != 0) return D_FATAL;
    memcpy(in->cicp, b, 4);
    in->has_cicp = true;
    return D_NOTHING;
  case MDCV:
    if (in->has_mdcv || in->has_palette || p->have_idat) return D_FORMAT;
    in->has_mdcv = true;
    return D_NOTHING;
  case CLLI:
    if (in->has_clli) return D_FORMAT;
    in->has_clli = true;
    return D_NOTHING;
  case BKGD: {
    if (in->has_bkgd || p->have_idat) return D_FORMAT;
    size_t expected = 6;
    if (in->color_type == INDEXED) {
      if (!in->has_palette) return D_FATAL;
      expected = 1;
    } else if (in->color_type == GRAY || in->color_type == GRAY_ALPHA) {
      expected = 2;
    }
    if (n != expected) return D_FORMAT;
    in->has_bkgd = true;
    return D_NOTHING;
  }
  case EXIF:
    if (in->has_exif) return D_FORMAT;
    in->exif = malloc(n ? n : 1);
    if (!in->exif) return D_FATAL;
    memcpy(in->exif, b, n);
    in->exif_len = n;
    in->has_exif = true;
    return D_NOTHING;
  case ICCP: {
    if (p->have_idat || p->have_iccp) return D_FORMAT;
    p->have_iccp = true;
    // A profile that fails to parse is dropped, never the image.
    uint32_t i = 0;
    for (; i <= 80 && i < n; i++) {
      if ((b[i] == 0 && i == 0) || (b[i] != 0 && i == 80)) return D_NOTHING;
      if (b[i] == 0) break;
    }
    if (i >= n || i + 1 >= n || b[i + 1] != 0) return D_NOTHING;
    zng_stream s = {0};
    if (zng_inflateInit(&s) != Z_OK) return D_FATAL;
    size_t cap = 4096, len = 0;
    uint8_t *out = malloc(cap);
    s.next_in = b + i + 2;
    s.avail_in = n - i - 2;
    int rc = Z_OK;
    while (out && rc == Z_OK) {
      if (len == cap) {
        uint8_t *grown = realloc(out, cap *= 2);
        if (!grown) break;
        out = grown;
      }
      s.next_out = out + len;
      s.avail_out = (uint32_t)(cap - len);
      rc = zng_inflate(&s, Z_NO_FLUSH);
      len = cap - s.avail_out;
      if (rc == Z_BUF_ERROR && s.avail_in) rc = Z_OK;
    }
    zng_inflateEnd(&s);
    if (rc != Z_STREAM_END || !out) {
      free(out);
      return D_NOTHING;
    }
    in->icc = out;
    in->icc_len = len;
    return D_NOTHING;
  }
  }
  return D_NOTHING;
}

// One step of `StreamingDecoder::update` over the data from `p->pos`: what
// it decoded, D_NOTHING where it only moved on. `image` says whether image
// data goes to the rows or is skipped.
static int step(Png *p, const Image *img, bool image) {
  const uint8_t *data = img->data;
  const size_t avail = img->len - p->pos;
  switch (p->state) {
  case S_NONE: return D_FATAL;
  case S_SIG1:
  case S_SIG2:
  case S_LENGTH:
  case S_TYPE:
  case S_CRC:
  case S_SEQ: {
    if (avail < 4) return D_EOF;
    const uint8_t *b = data + p->pos;
    const uint32_t v = be32(b);
    switch (p->state) {
    case S_SIG1:
      if (v != 0x89504E47u) goto format;
      p->pos += 4;
      p->state = S_SIG2;
      return D_NOTHING;
    case S_SIG2:
      if (v != 0x0D0A1A0Au) goto format;
      p->pos += 4;
      p->state = S_LENGTH;
      return D_NOTHING;
    case S_LENGTH:
      p->length = v;
      p->pos += 4;
      p->state = S_TYPE;
      return D_NOTHING;
    case S_TYPE: {
      const uint32_t type = v;
      if (!p->info.present && type != IHDR) goto format;
      if (type != p->current && (p->current == IDAT || p->current == FDAT)) {
        // The end of a run of image data, which is where the inflater has
        // to have made every row, or have more to give.
        bool finished = true;
        if (image && p->z_started && !p->z_done && !p->rows_done) {
          size_t used;
          if (!z_feed(p, NULL, 0, &used)) goto format;
          if (!p->rows_done && !p->z_done) goto format;
        }
        if (!finished) return D_IMAGE_DATA;
        p->current = type;
        p->ready_idat = p->ready_fdat = false;
        return D_IMAGE_FLUSHED;
      }
      p->current = type;
      p->crc = (uint32_t)zng_crc32_z(0, b, 4);
      p->remaining = p->length;
      p->pos += 4;
      if (type == FDAT) {
        if (!p->ready_fdat || p->length < 4) goto format;
        p->action = PROCESS;
        p->state = S_SEQ;
      } else if (type == IDAT) {
        if (!p->ready_idat) goto format;
        p->have_idat = true;
        p->action = PROCESS;
        p->state = S_IMAGE;
      } else {
        const int r = start_chunk(p, type, p->length);
        if (r != D_NOTHING) goto format;
        p->state = S_DATA;
      }
      return D_CHUNK_BEGIN;
    }
    case S_SEQ:
      if (p->has_seq ? v != p->seq + 1 : true) goto format;
      p->seq = v;
      p->remaining -= 4;
      p->crc = (uint32_t)zng_crc32_z(p->crc, b, 4);
      p->pos += 4;
      p->state = S_IMAGE;
      return D_NOTHING;
    case S_CRC: {
      const uint32_t type = p->current;
      p->pos += 4;
      if (v != p->crc) {
        if (!critical(type)) {
          p->state = S_LENGTH;
          return D_BAD_ANCILLARY;
        }
        goto format;
      }
      if (p->action == SKIP) {
        p->state = S_LENGTH;
        return D_SKIPPED;
      }
      if (p->action == REJECT) {
        p->state = S_LENGTH;
        return D_BAD_ANCILLARY;
      }
      if (type == IDAT || type == FDAT) {
        p->state = S_LENGTH;
        return D_CHUNK_COMPLETE;
      }
      const uint8_t *body = data + p->pos - 4 - p->length;
      const int r = parse_chunk(p, type, body, p->length);
      if (r == D_FATAL) {
        p->state = S_NONE;
        return D_FATAL;
      }
      if (r == D_FORMAT) {
        if (type != FCTL && !critical(type)) {
          p->state = S_LENGTH;
          return D_BAD_ANCILLARY;
        }
        goto format;
      }
      p->state = type == IEND ? S_NONE : S_LENGTH;
      return D_CHUNK_COMPLETE;
    }
    }
    break;
  }
  case S_DATA:
    // A chunk's body is read whole before anything looks at it, so this
    // waits for all of it; the crate reads it piecemeal and parses it at
    // the checksum, which is the same answer.
    if (avail < p->remaining) return D_EOF;
    p->crc = (uint32_t)zng_crc32_z(p->crc, data + p->pos, p->remaining);
    p->pos += p->remaining;
    p->remaining = 0;
    p->state = S_CRC;
    return D_NOTHING;
  case S_IMAGE: {
    if (!p->remaining) {
      p->state = S_CRC;
      return D_NOTHING;
    }
    if (!avail) return D_EOF;
    const size_t n = avail < p->remaining ? avail : p->remaining;
    size_t used = n;
    if (image && !p->rows_done && !p->z_done) {
      if (!z_feed(p, data + p->pos, n, &used)) goto format;
    }
    p->crc = (uint32_t)zng_crc32_z(p->crc, data + p->pos, used);
    p->pos += used;
    p->remaining -= (uint32_t)used;
    if (!p->remaining) p->state = S_CRC;
    return D_IMAGE_DATA;
  }
  }
format:
  p->state = S_NONE;
  return D_FORMAT;
}

// `decode_next` until something other than nothing.
static int next(Png *p, const Image *img, bool image) {
  for (;;) {
    const int r = step(p, img, image);
    if (r != D_NOTHING) return r;
  }
}

// `read_header_info`.
static int read_header(Png *p, const Image *img) {
  while (!p->info.present) {
    const int r = next(p, img, false);
    if (r >= D_EOF) return r;
  }
  return D_NOTHING;
}

// `read_until_image_data`.
static int read_until_image_data(Png *p, const Image *img) {
  for (;;) {
    const int r = next(p, img, false);
    if (r >= D_EOF) return r;
    if (r == D_CHUNK_BEGIN && (p->current == IDAT || p->current == FDAT)) return D_NOTHING;
    if (r == D_CHUNK_COMPLETE && p->current == IEND) return D_FORMAT;
  }
}

// ---- rows -------------------------------------------------------------------------

static const struct {
  uint8_t xs, xo, ys, yo;
} PASSES[7] = {{8, 0, 8, 0}, {8, 4, 8, 0}, {4, 0, 8, 4}, {4, 2, 4, 0}, {2, 0, 4, 2}, {2, 1, 2, 0}, {1, 0, 2, 1}};

static size_t raw_row_length(const Info *in, uint32_t width) {
  const unsigned samples = in->color_type == RGB ? 3 : in->color_type == GRAY_ALPHA ? 2 : in->color_type == RGBA ? 4 : 1;
  const uint64_t bits = (uint64_t)width * samples * in->bit_depth;
  return (size_t)((bits + 7) / 8) + 1;
}

static uint32_t count(uint32_t n, uint8_t offset, uint8_t sampling) {
  return n > offset ? (n - offset + sampling - 1) / sampling : 0;
}

// The next pass with rows, from `p->pass`, or false where there is none.
static bool next_pass(Png *p) {
  const Info *in = &p->info;
  while (p->pass < 7) {
    const int i = p->pass++;
    p->pass_samples = count(p->frame_width, PASSES[i].xo, PASSES[i].xs);
    p->pass_lines = count(p->frame_height, PASSES[i].yo, PASSES[i].ys);
    if (p->pass_samples && p->pass_lines) {
      p->line = 0;
      p->rowlen = raw_row_length(in, p->pass_samples);
      return true;
    }
  }
  return false;
}

// `SubframeInfo::new` and `start_frame`.
static bool start_frame(Png *p) {
  const Info *in = &p->info;
  p->frame_width = in->has_fctl ? in->fctl.width : in->width;
  p->frame_height = in->has_fctl ? in->fctl.height : in->height;
  const unsigned samples = in->color_type == RGB ? 3 : in->color_type == GRAY_ALPHA ? 2 : in->color_type == RGBA ? 4 : 1;
  p->bpp = (samples * in->bit_depth + 7) / 8;
  if (!p->bpp) p->bpp = 1;
  p->rows_done = p->consumed_and_flushed = false;
  p->filled = 0;
  p->pass = 0;
  if (in->interlaced) {
    if (!next_pass(p)) p->rows_done = true;
  } else {
    p->pass = 7;
    p->pass_samples = p->frame_width;
    p->pass_lines = p->frame_height;
    p->line = 0;
    p->rowlen = raw_row_length(in, p->frame_width);
  }
  const size_t full = raw_row_length(in, p->frame_width);
  free(p->cur);
  free(p->prev);
  p->cur = calloc(full, 1);
  p->prev = calloc(full, 1);
  return p->cur && p->prev;
}

// The zlib header fdeflate checks: deflate, a window it can hold, no preset
// dictionary, and the check bits.
static bool z_header_ok(const uint8_t b[2]) {
  return (b[0] & 0x0f) == 0x08 && (b[0] & 0xf0) <= 0x70 && !(b[1] & 0x20) && ((b[0] << 8 | b[1]) % 31) == 0;
}

static bool row_complete(Png *p);

static bool z_feed(Png *p, const uint8_t *in, size_t n, size_t *used) {
  *used = 0;
  if (!p->z_open) {
    if (zng_inflateInit2(&p->z, -15) != Z_OK) return false;
    p->z_open = true;
  }
  p->z_started = true;
  while (p->z_header < 2 && *used < n) {
    p->z_bytes[p->z_header++] = in[(*used)++];
    if (p->z_header == 2 && !z_header_ok(p->z_bytes)) return false;
  }
  if (p->z_header < 2) return true;
  while (!p->rows_done) {
    if (p->z_end) {
      // The checksum, read and never compared.
      while (p->z_trailer < 4 && *used < n) {
        p->z_trailer++;
        (*used)++;
      }
      if (p->z_trailer == 4) {
        p->z_done = true;
        *used = n;
      }
      return true;
    }
    p->z.next_in = in ? in + *used : NULL;
    p->z.avail_in = (uint32_t)(n - *used);
    p->z.next_out = p->cur + p->filled;
    p->z.avail_out = (uint32_t)(p->rowlen - p->filled);
    const int rc = zng_inflate(&p->z, Z_NO_FLUSH);
    *used = n - p->z.avail_in;
    p->filled = p->rowlen - p->z.avail_out;
    if (rc == Z_STREAM_END) p->z_end = true;
    else if (rc != Z_OK && rc != Z_BUF_ERROR) return false;
    if (p->filled == p->rowlen) {
      if (!row_complete(p)) return false;
      continue;
    }
    if (!p->z_end && (p->z.avail_in == 0 || rc == Z_BUF_ERROR)) return true;
  }
  // The frame is full: what is left of the stream is ignored.
  *used = n;
  return true;
}

// ---- Skia's side --------------------------------------------------------------------

static void pack(uint8_t *d, unsigned a, unsigned r, unsigned g, unsigned b) {
  d[0] = (uint8_t)b;
  d[1] = (uint8_t)g;
  d[2] = (uint8_t)r;
  d[3] = (uint8_t)a;
}

// `compute_transformations`, and what `output_color_type` says comes out.
static void transformations(Png *p) {
  const Info *in = &p->info;
  const int c = in->color_type;
  p->expand = ((c == RGBA || c == GRAY_ALPHA) && in->bit_depth < 8) || c == RGB || c == GRAY;
  p->strip16 = in->bit_depth == 16 && (c == GRAY || c == GRAY_ALPHA);
}

static void output_color(Png *p) {
  const Info *in = &p->info;
  int c = in->color_type;
  int bits = in->bit_depth;
  if (p->expand) {
    if (bits < 8) bits = 8;
    if (in->has_trns && c == GRAY) c = GRAY_ALPHA;
    else if (in->has_trns && c == RGB) c = RGBA;
  }
  if (p->strip16 && bits == 16) bits = 8;
  p->out_color_type = c;
  p->out_bits = bits;
  p->opaque = c == GRAY || c == RGB || (c == INDEXED && !in->has_trns);
}

// `createColorTable` for an unpremultiplied BGRA destination.
static bool color_table(Png *p) {
  const Info *in = &p->info;
  if (!in->has_palette) return false;
  size_t colors = in->palette_len / 3;
  if (colors > 256) colors = 256;
  size_t with_alpha = in->has_trns ? in->trns_len : 0;
  if (with_alpha > colors) with_alpha = colors;
  for (size_t i = 0; i < colors; i++) {
    const uint8_t *e = in->palette + 3 * i;
    const unsigned a = i < with_alpha ? in->trns[i] : 255;
    p->table[i] = (uint32_t)a << 24 | (uint32_t)e[0] << 16 | (uint32_t)e[1] << 8 | e[2];
  }
  const size_t max = (size_t)1 << in->bit_depth;
  const uint32_t last = colors ? p->table[colors - 1] : 0xFF000000u;
  for (size_t i = colors; i < max; i++) p->table[i] = last;
  return true;
}

// One unfiltered row of `samples` pixels through the crate's transform and
// Skia's swizzle, into `out` as BGRA.
static void convert_row(Png *p, const uint8_t *row, uint32_t samples, uint8_t *out) {
  const Info *in = &p->info;
  const int depth = in->bit_depth;
  switch (in->color_type) {
  case INDEXED:
    for (uint32_t x = 0; x < samples; x++) {
      unsigned index;
      if (depth == 8) index = row[x];
      else {
        const unsigned bits = (unsigned)depth, per = 8 / bits, shift = 8 - bits * (1 + x % per);
        index = (row[x / per] >> shift) & ((1u << bits) - 1);
      }
      memcpy(out + 4 * x, &p->table[index], 4);
    }
    return;
  case GRAY: {
    const bool trns = in->has_trns;
    if (depth < 8) {
      const unsigned bits = (unsigned)depth, scale = 255 / ((1u << bits) - 1), per = 8 / bits;
      for (uint32_t x = 0; x < samples; x++) {
        const unsigned v = (row[x / per] >> (8 - bits * (1 + x % per))) & ((1u << bits) - 1);
        const unsigned g = (uint8_t)(v * scale);
        pack(out + 4 * x, trns ? (v == in->trns[0] ? 0 : 255) : 255, g, g, g);
      }
    } else if (depth == 8) {
      for (uint32_t x = 0; x < samples; x++)
        pack(out + 4 * x, trns ? (row[x] == in->trns[0] ? 0 : 255) : 255, row[x], row[x], row[x]);
    } else {
      // The crate compares the pixel with the chunk as a slice, so a chunk
      // longer than a pixel never matches.
      const bool match = trns && in->trns_len == 2;
      for (uint32_t x = 0; x < samples; x++) {
        const uint8_t *s = row + 2 * x;
        pack(out + 4 * x, match && s[0] == in->trns[0] && s[1] == in->trns[1] ? 0 : 255, s[0], s[0], s[0]);
      }
    }
    return;
  }
  case GRAY_ALPHA:
    if (depth == 8) {
      for (uint32_t x = 0; x < samples; x++) pack(out + 4 * x, row[2 * x + 1], row[2 * x], row[2 * x], row[2 * x]);
    } else {
      for (uint32_t x = 0; x < samples; x++) pack(out + 4 * x, row[4 * x + 2], row[4 * x], row[4 * x], row[4 * x]);
    }
    return;
  case RGB: {
    const bool trns = in->has_trns;
    if (depth == 8) {
      for (uint32_t x = 0; x < samples; x++) {
        const uint8_t *s = row + 3 * x;
        pack(out + 4 * x, trns ? (s[0] == in->trns[0] && s[1] == in->trns[1] && s[2] == in->trns[2] ? 0 : 255) : 255,
             s[0], s[1], s[2]);
      }
    } else {
      const bool match = trns && in->trns_len == 6;
      for (uint32_t x = 0; x < samples; x++) {
        const uint8_t *s = row + 6 * x;
        pack(out + 4 * x, match && !memcmp(s, in->trns, 6) ? 0 : 255, s[0], s[2], s[4]);
      }
    }
    return;
  }
  case RGBA:
    if (depth == 8) {
      for (uint32_t x = 0; x < samples; x++) {
        const uint8_t *s = row + 4 * x;
        pack(out + 4 * x, s[3], s[0], s[1], s[2]);
      }
    } else {
      for (uint32_t x = 0; x < samples; x++) {
        const uint8_t *s = row + 8 * x;
        pack(out + 4 * x, s[6], s[0], s[2], s[4]);
      }
    }
    return;
  }
}

// ---- unfiltering --------------------------------------------------------------------

static bool unfilter(uint8_t *cur, const uint8_t *prev, size_t len, size_t bpp) {
  const uint8_t filter = cur[0];
  uint8_t *c = cur + 1;
  const uint8_t *u = prev + 1;
  switch (filter) {
  case 0: return true;
  case 1:
    for (size_t i = bpp; i < len; i++) c[i] = (uint8_t)(c[i] + c[i - bpp]);
    return true;
  case 2:
    for (size_t i = 0; i < len; i++) c[i] = (uint8_t)(c[i] + u[i]);
    return true;
  case 3:
    for (size_t i = 0; i < bpp && i < len; i++) c[i] = (uint8_t)(c[i] + (u[i] >> 1));
    for (size_t i = bpp; i < len; i++) c[i] = (uint8_t)(c[i] + ((c[i - bpp] + u[i]) >> 1));
    return true;
  case 4:
    for (size_t i = 0; i < bpp && i < len; i++) c[i] = (uint8_t)(c[i] + u[i]);
    for (size_t i = bpp; i < len; i++) {
      const int a = c[i - bpp], b = u[i], cc = u[i - bpp];
      const int pa = abs(b - cc), pb = abs(a - cc), pc = abs(a + b - 2 * cc);
      const int pred = pa <= pb && pa <= pc ? a : pb <= pc ? b : cc;
      c[i] = (uint8_t)(c[i] + pred);
    }
    return true;
  default: return false;
  }
}

// ---- the frame being decoded ----------------------------------------------------------

// Adam7's `splat_interlaced_row`: each pixel of a pass written over the
// block later passes will overwrite, clipped to the frame.
static void place_row(Png *p, const uint8_t *bgra) {
  const uint32_t w = p->frame_width, h = p->frame_height;
  if (!p->info.interlaced) {
    memcpy(p->pixels + (size_t)(p->y + p->line) * p->stride + (size_t)p->x * 4, bgra, (size_t)w * 4);
    return;
  }
  const int i = p->pass - 1;
  const uint32_t y0 = p->line * PASSES[i].ys + PASSES[i].yo;
  const uint32_t rep_y = PASSES[i].ys - PASSES[i].yo;
  const uint32_t rows = h - y0 < rep_y ? h - y0 : rep_y;
  const uint32_t rep_x = PASSES[i].xs - PASSES[i].xo;
  for (uint32_t s = 0; s < p->pass_samples; s++) {
    const uint32_t x0 = s * PASSES[i].xs + PASSES[i].xo;
    const uint32_t cols = w - x0 < rep_x ? w - x0 : rep_x;
    for (uint32_t r = 0; r < rows; r++) {
      uint8_t *d = p->pixels + (size_t)(p->y + y0 + r) * p->stride + (size_t)(p->x + x0) * 4;
      for (uint32_t c = 0; c < cols; c++) memcpy(d + 4 * c, bgra + 4 * s, 4);
    }
  }
}

static bool row_complete(Png *p) {
  const size_t len = p->rowlen - 1;
  if (p->line == 0) memset(p->prev, 0, p->rowlen);
  if (!unfilter(p->cur, p->prev, len, p->bpp)) return false;
  convert_row(p, p->cur + 1, p->pass_samples, p->xform);
  place_row(p, p->xform);
  uint8_t *t = p->prev;
  p->prev = p->cur;
  p->cur = t;
  p->filled = 0;
  if (++p->line == p->pass_lines) {
    if (!p->info.interlaced || !next_pass(p)) p->rows_done = true;
  }
  return true;
}

// ---- the codec ---------------------------------------------------------------------------

// `CreateColorProfile`, then Blink's `ColorProfile::Make` over it.
static void read_color_profile(Image *img, Png *p) {
  const Info *in = &p->info;
  ImageProfile profile;
  bool have = false;
  if (in->has_cicp)
    tsi_throw_named("NotSupportedError", "ImageDecoder: a PNG with a cICP chunk is not decoded yet");
  if (in->icc) {
    skcms_ICCProfile parsed;
    if (skcms_Parse(in->icc, in->icc_len, &parsed)) {
      (void)parsed;
      tsi_throw_named("NotSupportedError", "ImageDecoder: a PNG with an embedded ICC profile is not decoded yet");
    }
  }
  if (!have && !in->has_srgb && in->has_gama) {
    const float gamma = 0.00001f * (float)in->gama;
    if (gamma > 0) {
      const float tmp = gamma * 2.2f;
      const bool neutral = 0.95f < tmp && tmp < 1.05f;
      if (in->has_chrm || !neutral) {
        skcms_Matrix3x3 to_xyz = {{{0}}};
        bool ok = true;
        if (in->has_chrm) {
          float v[8];
          for (int i = 0; i < 8; i++) v[i] = 0.00001f * (float)in->chrm[i];
          ok = skcms_PrimariesToXYZD50(v[2], v[3], v[4], v[5], v[6], v[7], v[0], v[1], &to_xyz);
        } else {
          // `SkNamedGamut::kSRGB`, skcms's fixed-point values.
          to_xyz = (skcms_Matrix3x3){{
              {(float)0x6FA2 * 1.52587890625e-5f, (float)0x6299 * 1.52587890625e-5f, (float)0x24A0 * 1.52587890625e-5f},
              {(float)0x38F5 * 1.52587890625e-5f, (float)0xB785 * 1.52587890625e-5f, (float)0x0F84 * 1.52587890625e-5f},
              {(float)0x0390 * 1.52587890625e-5f, (float)0x18DA * 1.52587890625e-5f, (float)0xB6CF * 1.52587890625e-5f},
          }};
        }
        if (ok) {
          skcms_TransferFunction fn = {1.0f / gamma, 1.0f, 0, 0, 0, 0, 0};
          tsi_image_profile_parametric(&profile.icc, &fn, &to_xyz);
          have = true;
        }
      }
    }
  }
  if (img->ignore_color) return;
  if (!have) {
    // No profile, which with a tagging decoder is sRGB.
    img->has_color = true;
    img->color = (ImageColor){TSI_PRIMARIES_BT709, TSI_TRANSFER_SRGB, TSI_MATRIX_RGB, TSI_RANGE_FULL};
    return;
  }
  tsi_image_profile_compute(&profile);
  if (!profile.exact)
    tsi_throw_named("NotSupportedError", "ImageDecoder: a PNG whose colour space has to be converted is not decoded yet");
  const ImageColor c = tsi_image_profile_color(&profile);
  img->has_color = c.matrix != 0;
  img->color = c;
}

// `SkPngRustCodec::MakeFromStream` and what Blink's `OnSetData` does with
// the codec it made.
static int make_codec(Image *img, Png *p) {
  int r = read_header(p, img);
  if (r == D_NOTHING) {
    transformations(p);
    r = read_until_image_data(p, img);
  }
  if (r == D_EOF) return R_INCOMPLETE;
  if (r != D_NOTHING) return R_ERROR;
  output_color(p);
  const Info *in = &p->info;
  if (in->width > 1000000 || in->height > 1000000) return R_ERROR;
  // A frame control before the image data describes it, and it has to be
  // the whole image.
  if (in->has_fctl && (in->fctl.x || in->fctl.y || in->fctl.width != in->width || in->fctl.height != in->height))
    return R_ERROR;
  if (in->has_actl)
    tsi_throw_named("NotSupportedError", "ImageDecoder: an animated PNG is not decoded yet");
  if (!tsi_image_set_size(img, in->width, in->height)) return R_ERROR;
  read_color_profile(img, p);
  if (in->has_exif) img->origin = tsi_image_exif_origin(in->exif, in->exif_len);
  p->codec = true;
  return R_SUCCESS;
}

static void png_release_state(Png *p) {
  if (!p) return;
  if (p->z_open) zng_inflateEnd(&p->z);
  free(p->info.icc);
  free(p->info.exif);
  free(p->cur);
  free(p->prev);
  free(p->xform);
  free(p);
}

static void png_set_data(Image *img) {
  Png *p = png_of(img);
  if (!p) {
    p = calloc(1, sizeof *p);
    if (!p) {
      tsi_image_fail(img);
      return;
    }
    p->state = S_SIG1;
    p->ready_idat = true;
    img->codec = p;
  }
  if (p->codec) return;
  switch (make_codec(img, p)) {
  case R_SUCCESS: return;
  case R_INCOMPLETE:
    if (img->complete) tsi_image_fail(img);
    // Nothing kept: the next data starts the codec again from the start.
    else {
      img->codec = NULL;
      png_release_state(p);
    }
    return;
  default: tsi_image_fail(img); return;
  }
}

static void png_decode_size(Image *img) { (void)img; }

// `SkiaImageDecoderBase::Decode` for the one frame of a still image.
static void png_decode(Image *img, uint32_t index) {
  Png *p = png_of(img);
  if (!p || !p->codec || index != 0 || img->failed) return;
  ImageFrame *frame = &img->frames[0];
  if (frame->status == FRAME_COMPLETE) return;
  if (frame->status == FRAME_EMPTY) {
    if (!tsi_image_frame_allocate(frame, img->width, img->height)) {
      tsi_image_fail(img);
      return;
    }
    const Info *in = &p->info;
    if (in->color_type == INDEXED && !color_table(p)) {
      tsi_image_fail(img);
      return;
    }
    if (!start_frame(p)) {
      tsi_image_fail(img);
      return;
    }
    free(p->xform);
    p->xform = malloc((size_t)p->frame_width * 4);
    if (!p->xform) {
      tsi_image_fail(img);
      return;
    }
    frame->status = FRAME_PARTIAL;
  }
  p->pixels = frame->pixels->bytes;
  p->stride = (size_t)img->width * 4;
  p->x = p->y = 0;
  // `read_row` until the frame ends, then `finish_decoding`: every row and
  // the rest of the image data up to the next chunk's header.
  int r = D_NOTHING;
  while (!p->rows_done) {
    if (p->consumed_and_flushed) {
      r = D_FORMAT;
      break;
    }
    r = next(p, img, true);
    frame->pixels_changed = true;
    if (r == D_IMAGE_FLUSHED) {
      p->consumed_and_flushed = true;
      r = D_NOTHING;
    } else if (r >= D_EOF) {
      break;
    }
  }
  while (r == D_NOTHING && !p->consumed_and_flushed) {
    r = next(p, img, false);
    if (r == D_IMAGE_FLUSHED) {
      p->consumed_and_flushed = true;
      r = D_NOTHING;
    } else if (r < D_EOF) {
      r = D_NOTHING;
    }
  }
  if (r == D_NOTHING) {
    frame->status = FRAME_COMPLETE;
    frame->has_alpha = !p->opaque;
    return;
  }
  // Incomplete input with all the data there is the frame failing, as is
  // any error; with more to come the frame stays partial.
  if (r != D_EOF || img->complete) tsi_image_fail(img);
}

static void png_release(Image *img) {
  png_release_state(png_of(img));
  img->codec = NULL;
}

const ImageFormat tsi_image_png = {
  .set_data = png_set_data,
  .decode_size = png_decode_size,
  .decode = png_decode,
  .release = png_release,
};
