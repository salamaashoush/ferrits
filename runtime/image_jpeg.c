// JPEG as Blink's `JPEGImageDecoder` decodes it: libjpeg-turbo, Chromium's
// build of it, driven by a port of `JPEGImageReader`'s state machine, so the
// same bytes come to the same pixels and the same bytes fail the same way.
// A file whose data is all there and whose chroma is 4:2:0, 4:2:2 or 4:4:4
// is decoded to its planes as they are, which is the frame a page gets; any
// other comes out as BGRA through libjpeg-turbo's upsampling and colour
// conversion, CMYK converted by Blink's own formula.
//
// The reader suspends where the data runs out and restarts from the last
// marker libjpeg-turbo had reached, which is what lets the same machine read
// a file arriving from a stream.

#define MANGLE_JPEG_NAMES

#include "image_decode.h"

#include "except.h"

#include <math.h>
#include <setjmp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "jpeglib.h"

// JPEG only supports a denominator of 8.
enum { SCALE_DENOMINATOR = 8 };

// `jstate`.
enum { JPEG_HEADER, JPEG_START_DECOMPRESS, JPEG_DECOMPRESS_BUFFERED, JPEG_DECOMPRESS_SEQUENTIAL, JPEG_DONE };

// `JPEGImageDecoder::DecodingMode`.
enum { MODE_HEADER, MODE_BITMAP, MODE_YUV };

typedef struct Reader Reader;

typedef struct ErrorManager {
  struct jpeg_error_mgr pub;
  int corrupt_warnings;
  jmp_buf jump;
} ErrorManager;

typedef struct SourceManager {
  struct jpeg_source_mgr pub;
  Reader *reader;
} SourceManager;

struct Reader {
  Image *img;
  struct jpeg_decompress_struct info;
  ErrorManager err;
  SourceManager src;
  struct jpeg_progress_mgr progress;
  // Where the next read starts unless the reader must go back to the last
  // restart point, which is where libjpeg-turbo resumes after suspending.
  bool needs_restart;
  size_t restart_position, next_read_position;
  const JOCTET *last_set_byte;
  int state;
  JSAMPARRAY samples;
  uint32_t uv_height;
  // Where `decode_to_yuv` asked the planes to go.
  uint8_t *planes[3];
  size_t stride[3];
};

typedef struct Jpeg {
  Reader *reader;
  bool allow_yuv;
  // `ImagePlanes::HasCompleteScan`, which outlives the reader.
  bool planes_complete;
  uint32_t decoded_width, decoded_height;
} Jpeg;

static Jpeg *jpeg_of(Image *img) { return img->codec; }

// ---- the source and error managers ----------------------------------------

static void clear_buffer(Reader *r) {
  r->info.src->bytes_in_buffer = 0;
  r->info.src->next_input_byte = NULL;
  r->last_set_byte = NULL;
}

static void update_restart_position(Reader *r) {
  if (r->last_set_byte != r->info.src->next_input_byte)
    r->restart_position = r->next_read_position - r->info.src->bytes_in_buffer;
}

static void init_source(j_decompress_ptr jd) { (void)jd; }

static boolean fill_input_buffer(j_decompress_ptr jd) {
  Reader *r = ((SourceManager *)jd->src)->reader;
  if (r->needs_restart) {
    r->needs_restart = false;
    r->next_read_position = r->restart_position;
  } else {
    update_restart_position(r);
  }
  const Image *img = r->img;
  if (r->next_read_position >= img->len) {
    r->needs_restart = true;
    clear_buffer(r);
    return FALSE;
  }
  const size_t size = img->len - r->next_read_position;
  const JOCTET *next = img->data + r->next_read_position;
  r->next_read_position += size;
  r->info.src->bytes_in_buffer = size;
  r->info.src->next_input_byte = next;
  r->last_set_byte = next;
  return TRUE;
}

static void skip_input_data(j_decompress_ptr jd, long num_bytes) {
  Reader *r = ((SourceManager *)jd->src)->reader;
  if (num_bytes <= 0) return;
  const size_t skip = (size_t)num_bytes;
  if (skip < r->info.src->bytes_in_buffer) {
    r->info.src->bytes_in_buffer -= skip;
    r->info.src->next_input_byte += skip;
  } else {
    r->next_read_position = r->next_read_position + skip - r->info.src->bytes_in_buffer;
    r->info.src->bytes_in_buffer = 0;
    r->info.src->next_input_byte = NULL;
  }
  r->restart_position = r->next_read_position - r->info.src->bytes_in_buffer;
  r->last_set_byte = r->info.src->next_input_byte;
}

static void jpeg_complete(Image *img);

static void term_source(j_decompress_ptr jd) { jpeg_complete(((SourceManager *)jd->src)->reader->img); }

[[noreturn]] static void error_exit(j_common_ptr cinfo) { longjmp(((ErrorManager *)cinfo->err)->jump, -1); }

// Blink leaves libjpeg-turbo's default, which prints a warning to the
// renderer's stderr; a program's stderr is the program's, so it is said
// nowhere instead.
static void output_message(j_common_ptr cinfo) { (void)cinfo; }

// Counts the "Corrupt JPEG" warnings, which stop a progressive file's input
// where the first one was.
static void emit_message(j_common_ptr cinfo, int msg_level) {
  if (msg_level >= 0) return;
  ErrorManager *err = (ErrorManager *)cinfo->err;
  err->pub.num_warnings++;
  const char *warning = NULL;
  const int code = err->pub.msg_code;
  if (code > 0 && code <= err->pub.last_jpeg_message) warning = err->pub.jpeg_message_table[code];
  if (warning && !strncmp("Corrupt JPEG", warning, 12)) err->corrupt_warnings++;
}

// Progressive files with a very large number of scans can make the decoder
// hang, so a hundred scans is where it stops.
static void progress_monitor(j_common_ptr info) {
  if (((j_decompress_ptr)info)->input_scan_number >= 100) error_exit(info);
}

static Reader *reader_new(Image *img) {
  Reader *r = calloc(1, sizeof *r);
  if (!r) return NULL;
  r->img = img;
  r->state = JPEG_HEADER;
  r->info.err = jpeg_std_error(&r->err.pub);
  r->err.pub.error_exit = error_exit;
  r->err.pub.output_message = output_message;
  jpeg_create_decompress(&r->info);
  r->info.src = &r->src.pub;
  r->src.pub.init_source = init_source;
  r->src.pub.fill_input_buffer = fill_input_buffer;
  r->src.pub.skip_input_data = skip_input_data;
  r->src.pub.resync_to_restart = jpeg_resync_to_restart;
  r->src.pub.term_source = term_source;
  r->src.reader = r;
  r->info.progress = &r->progress;
  r->progress.progress_monitor = progress_monitor;
  // APP1 for EXIF and XMP, APP2 for ICC and MPF, APP11 for JUMBF.
  jpeg_save_markers(&r->info, JPEG_APP0 + 1, 0xFFFF);
  jpeg_save_markers(&r->info, JPEG_APP0 + 2, 0xFFFF);
  jpeg_save_markers(&r->info, JPEG_APP0 + 11, 0xFFFF);
  return r;
}

static void reader_free(Reader *r) {
  if (!r) return;
  jpeg_destroy_decompress(&r->info);
  free(r);
}

// `SetData`: the buffer may have moved, so what libjpeg-turbo holds of it is
// given back and read again from the same place.
static void reader_set_data(Reader *r) {
  if (r->needs_restart) return;
  r->next_read_position -= r->info.src->bytes_in_buffer;
  clear_buffer(r);
}

// ---- metadata ---------------------------------------------------------------

// `read_metadata` for EXIF: the first APP1 segment carrying the signature and
// its one byte of padding, and what follows it.
static int exif_origin(Reader *r) {
  static const uint8_t sig[] = {'E', 'x', 'i', 'f', 0};
  for (jpeg_saved_marker_ptr m = r->info.marker_list; m; m = m->next) {
    if (m->marker != JPEG_APP0 + 1 || m->data_length <= sizeof sig || memcmp(m->data, sig, sizeof sig)) continue;
    if (m->data_length <= sizeof sig + 1) continue;
    return tsi_image_exif_origin(m->data + sizeof sig + 1, m->data_length - sizeof sig - 1);
  }
  return 0;
}

static bool has_icc_profile(Reader *r) {
  static const uint8_t sig[] = {'I', 'C', 'C', '_', 'P', 'R', 'O', 'F', 'I', 'L', 'E', 0};
  for (jpeg_saved_marker_ptr m = r->info.marker_list; m; m = m->next)
    if (m->marker == JPEG_APP0 + 2 && m->data_length > sizeof sig && !memcmp(m->data, sig, sizeof sig)) return true;
  return false;
}

// ---- sizes --------------------------------------------------------------------

// `JPEGImageDecoder::DesiredScaleNumerator`.
static unsigned desired_scale_numerator(const Image *img) {
  const size_t original = (size_t)img->width * img->height * 4;
  if (original <= img->max_decoded_bytes) return SCALE_DENOMINATOR;
  return (unsigned)floor(sqrt((double)img->max_decoded_bytes / (double)original) * SCALE_DENOMINATOR);
}

static int yuv_subsampling_of(const struct jpeg_decompress_struct *info) {
  if (info->jpeg_color_space == JCS_YCbCr && info->num_components == 3 && info->comp_info &&
      info->comp_info[1].h_samp_factor == 1 && info->comp_info[1].v_samp_factor == 1 &&
      info->comp_info[2].h_samp_factor == 1 && info->comp_info[2].v_samp_factor == 1) {
    const int h = info->comp_info[0].h_samp_factor, v = info->comp_info[0].v_samp_factor;
    if (v == 1 && h == 1) return SUBSAMPLING_444;
    if (v == 1 && h == 2) return SUBSAMPLING_422;
    if (v == 2 && h == 2) return SUBSAMPLING_420;
  }
  return SUBSAMPLING_UNKNOWN;
}

// ---- output -------------------------------------------------------------------

static bool output_raw_data(Reader *r) {
  struct jpeg_decompress_struct *info = &r->info;
  JSAMPARRAY bufferraw[3];
  JSAMPROW bufferraw2[32];
  bufferraw[0] = &bufferraw2[0];
  bufferraw[1] = &bufferraw2[16];
  bufferraw[2] = &bufferraw2[24];
  const JDIMENSION y_height = info->output_height;
  const int v = info->comp_info[0].v_samp_factor;
  const JDIMENSION uv_height = r->uv_height;
  const int y_scanlines = DCTSIZE * v;
  JSAMPROW dummy = *r->samples;
  while (info->output_scanline < info->output_height) {
    for (int i = 0; i < y_scanlines; i++) {
      const JDIMENSION scanline = info->output_scanline + (JDIMENSION)i;
      bufferraw2[i] = scanline < y_height ? r->planes[0] + scanline * r->stride[0] : dummy;
    }
    const JDIMENSION scaled = info->output_scanline / (JDIMENSION)v;
    for (int i = 0; i < 8; i++) {
      const JDIMENSION scanline = scaled + (JDIMENSION)i;
      bufferraw2[16 + i] = scanline < uv_height ? r->planes[1] + scanline * r->stride[1] : dummy;
      bufferraw2[24 + i] = scanline < uv_height ? r->planes[2] + scanline * r->stride[2] : dummy;
    }
    if (!jpeg_read_raw_data(info, bufferraw, (JDIMENSION)y_scanlines)) return false;
  }
  if (info->output_scanline > info->output_height) info->output_scanline = info->output_height;
  jpeg_of(r->img)->planes_complete = true;
  return true;
}

// `SetRGBARaw` into a `kN32` pixel, which is B, G, R, A in memory.
static void set_bgra(uint8_t *p, unsigned red, unsigned green, unsigned blue) {
  p[0] = (uint8_t)blue;
  p[1] = (uint8_t)green;
  p[2] = (uint8_t)red;
  p[3] = 255;
}

static bool output_scanlines(Reader *r, int mode) {
  Image *img = r->img;
  if (mode == MODE_YUV) return output_raw_data(r);
  if (img->frame_count == 0) return false;
  struct jpeg_decompress_struct *info = &r->info;
  ImageFrame *frame = &img->frames[0];
  if (frame->status == FRAME_EMPTY) {
    if (!tsi_image_frame_allocate(frame, info->output_width, info->output_height)) return tsi_image_fail(img);
    // Transparent outside what has been decoded until `jpeg_complete`.
    frame->status = FRAME_PARTIAL;
    frame->has_alpha = true;
  }
  const size_t row_bytes = (size_t)jpeg_of(img)->decoded_width * 4;
  if (info->out_color_space == JCS_EXT_BGRA) {
    while (info->output_scanline < info->output_height) {
      JSAMPROW row = frame->pixels->bytes + info->output_scanline * row_bytes;
      if (jpeg_read_scanlines(info, &row, 1) != 1) return false;
      frame->pixels_changed = true;
    }
    return true;
  }
  // Inverted CMYK, which is what Adobe writes: each channel times K.
  const JDIMENSION width = info->output_width;
  while (info->output_scanline < info->output_height) {
    const JDIMENSION y = info->output_scanline;
    if (jpeg_read_scanlines(info, r->samples, 1) != 1) return false;
    const JSAMPLE *s = *r->samples;
    uint8_t *p = frame->pixels->bytes + y * row_bytes;
    for (JDIMENSION x = 0; x < width; x++, s += 4, p += 4) {
      const unsigned k = s[3];
      set_bgra(p, s[0] * k / 255, s[1] * k / 255, s[2] * k / 255);
    }
    frame->pixels_changed = true;
  }
  return true;
}

static void jpeg_complete(Image *img) {
  if (img->frame_count == 0) return;
  img->frames[0].has_alpha = false;
  img->frames[0].status = FRAME_COMPLETE;
}

static JSAMPARRAY allocate_sample_array(Reader *r) {
  struct jpeg_decompress_struct *info = &r->info;
  if (info->out_color_space == JCS_EXT_BGRA) return NULL;
  if (info->out_color_space != JCS_YCbCr)
    return (*info->mem->alloc_sarray)((j_common_ptr)info, JPOOL_IMAGE, 4 * info->output_width, 1);
  // The Y plane's width rounded up to whole blocks, which is wide enough for
  // the chroma planes too; the rows past the image's height land here.
  return (*info->mem->alloc_sarray)((j_common_ptr)info, JPOOL_IMAGE, info->comp_info[0].width_in_blocks * DCTSIZE, 1);
}

static bool all_components_seen(struct jpeg_decompress_struct *info) {
  if (info->coef_bits) {
    for (int c = 0; c < info->num_components; c++)
      if (info->coef_bits[c][0] == -1) return false;
    return true;
  }
  return jpeg_input_complete(info);
}

// `JPEGImageReader::Decode`: as far as the data goes, false where it stopped
// short or failed.
static bool reader_decode(Reader *r, int mode) {
  Image *img = r->img;
  Jpeg *j = jpeg_of(img);
  struct jpeg_decompress_struct *info = &r->info;
  if (setjmp(r->err.jump)) return tsi_image_fail(img);
  switch (r->state) {
  case JPEG_HEADER:
    if (jpeg_read_header(info, TRUE) == JPEG_SUSPENDED) return false;
    switch (info->jpeg_color_space) {
    case JCS_YCbCr:
    case JCS_GRAYSCALE:
    case JCS_RGB: info->out_color_space = JCS_EXT_BGRA; break;
    case JCS_CMYK:
    case JCS_YCCK: info->out_color_space = JCS_CMYK; break;
    default: return tsi_image_fail(img);
    }
    r->state = JPEG_START_DECOMPRESS;
    if (!tsi_image_set_size(img, info->image_width, info->image_height)) return false;
    {
      const unsigned max_numerator = desired_scale_numerator(img);
      if (!max_numerator) return tsi_image_fail(img);
      info->scale_denom = SCALE_DENOMINATOR;
      info->scale_num = max_numerator;
      jpeg_calc_output_dimensions(info);
      j->decoded_width = info->output_width;
      j->decoded_height = info->output_height;
    }
    img->origin = exif_origin(r);
    if (!img->ignore_color && has_icc_profile(r))
      tsi_throw_named("NotSupportedError", "ImageDecoder: a JPEG with an embedded ICC profile is not decoded yet");
    info->buffered_image = jpeg_has_multiple_scans(info);
    if (info->buffered_image) {
      r->err.pub.emit_message = emit_message;
      r->err.corrupt_warnings = 0;
    }
    if (mode == MODE_HEADER) {
      // The buffer may move before the next call, so the reader restarts
      // from the latest restart point rather than keep a pointer into it.
      r->needs_restart = true;
      update_restart_position(r);
      clear_buffer(r);
      return true;
    }
    // fall through
  case JPEG_START_DECOMPRESS:
    if (mode == MODE_YUV) {
      info->out_color_space = JCS_YCbCr;
      info->raw_data_out = TRUE;
      r->uv_height = info->comp_info[1].downsampled_height;
    }
    info->dct_method = JDCT_ISLOW;
    info->dither_mode = JDITHER_FS;
    info->do_fancy_upsampling = TRUE;
    info->do_block_smoothing = TRUE;
    info->enable_2pass_quant = FALSE;
    info->enable_external_quant = FALSE;
    info->enable_1pass_quant = FALSE;
    info->quantize_colors = FALSE;
    info->colormap = NULL;
    r->samples = allocate_sample_array(r);
    if (!jpeg_start_decompress(info)) return false;
    r->state = info->buffered_image ? JPEG_DECOMPRESS_BUFFERED : JPEG_DECOMPRESS_SEQUENTIAL;
    // fall through
  case JPEG_DECOMPRESS_SEQUENTIAL:
    if (r->state == JPEG_DECOMPRESS_SEQUENTIAL) {
      if (!output_scanlines(r, mode)) return false;
      r->state = JPEG_DONE;
    }
    // fall through
  case JPEG_DECOMPRESS_BUFFERED:
    if (r->state == JPEG_DECOMPRESS_BUFFERED) {
      int status = 0;
      int first_scan = all_components_seen(info) ? info->input_scan_number : 0;
      do {
        if (r->err.corrupt_warnings) break;
        status = jpeg_consume_input(info);
        if ((status == JPEG_REACHED_SOS || status == JPEG_REACHED_EOI || status == JPEG_SUSPENDED) && !first_scan &&
            all_components_seen(info))
          first_scan = info->input_scan_number;
      } while (!(status == JPEG_SUSPENDED || status == JPEG_REACHED_EOI));
      if (!first_scan) return false;
      for (;;) {
        if (!info->output_scanline) {
          int scan = info->input_scan_number;
          // Nothing shown yet and a whole scan past the first with every
          // component: show the last whole one.
          if (!info->output_scan_number && scan > first_scan && status != JPEG_REACHED_EOI) --scan;
          if (!jpeg_start_output(info, scan)) return false;
        }
        if (info->output_scanline == 0xffffff) info->output_scanline = 0;
        if (!output_scanlines(r, mode)) {
          if (img->failed) return false;
          // Nothing read: marked, so the same scan is not started twice.
          if (!info->output_scanline) info->output_scanline = 0xffffff;
          return false;
        }
        if (info->output_scanline == info->output_height) {
          if (!jpeg_finish_output(info)) return false;
          if (jpeg_input_complete(info) && info->input_scan_number == info->output_scan_number) break;
          info->output_scanline = 0;
        }
      }
      r->state = JPEG_DONE;
    }
    // fall through
  case JPEG_DONE: return jpeg_finish_decompress(info);
  }
  return true;
}

// `JPEGImageDecoder::Decode(DecodingMode)`.
static void decode_mode(Image *img, int mode) {
  if (img->failed) return;
  Jpeg *j = jpeg_of(img);
  if (!j->reader) {
    j->reader = reader_new(img);
    if (!j->reader) {
      tsi_image_fail(img);
      return;
    }
  }
  if (!reader_decode(j->reader, mode) && img->complete) tsi_image_fail(img);
  const bool complete =
      mode == MODE_YUV || (img->frame_count > 0 && img->frames[0].status == FRAME_COMPLETE);
  if (complete || img->failed) {
    reader_free(j->reader);
    j->reader = NULL;
  }
}

// ---- the format ---------------------------------------------------------------

static void jpeg_set_data(Image *img) {
  Jpeg *j = jpeg_of(img);
  if (!j) {
    j = calloc(1, sizeof *j);
    if (!j) {
      tsi_image_fail(img);
      return;
    }
    img->codec = j;
  }
  if (j->reader) {
    reader_set_data(j->reader);
    // The YUV decision stands once decompression has started.
    if (j->reader->state > JPEG_START_DECOMPRESS) return;
  }
  if (j->allow_yuv) return;
  // Incremental YUV decoding is not supported, nor to a smaller size, nor
  // chroma other than 4:2:0, 4:2:2 and 4:4:4.
  j->allow_yuv = img->complete && tsi_image_size_available(img) && j->reader &&
                 j->reader->info.scale_num == j->reader->info.scale_denom &&
                 yuv_subsampling_of(&j->reader->info) != SUBSAMPLING_UNKNOWN;
}

static void jpeg_decode_size(Image *img) { decode_mode(img, MODE_HEADER); }

static void jpeg_decode(Image *img, uint32_t index) {
  (void)index;
  decode_mode(img, MODE_BITMAP);
}

static bool jpeg_can_decode_to_yuv(Image *img) { return jpeg_of(img)->allow_yuv; }

static int jpeg_yuv_subsampling(Image *img) { return yuv_subsampling_of(&jpeg_of(img)->reader->info); }

static void jpeg_yuv_plane(Image *img, int plane, uint32_t *width, uint32_t *height, size_t *stride) {
  const jpeg_component_info *c = &jpeg_of(img)->reader->info.comp_info[plane];
  *width = c->downsampled_width;
  *height = c->downsampled_height;
  *stride = (size_t)c->width_in_blocks * DCTSIZE;
}

static bool jpeg_decode_to_yuv(Image *img, uint8_t *planes[3], const size_t stride[3]) {
  Reader *r = jpeg_of(img)->reader;
  for (int i = 0; i < 3; i++) {
    r->planes[i] = planes[i];
    r->stride[i] = stride[i];
  }
  jpeg_of(img)->planes_complete = false;
  decode_mode(img, MODE_YUV);
  return !img->failed && jpeg_of(img)->planes_complete;
}

// `kJPEG_Full_SkYUVColorSpace`, with the primaries and transfer of the
// embedded profile or, with none, what `GuessPrimaryAndTransfer` answers.
static ImageColor jpeg_yuv_color(Image *img) {
  ImageColor c = {TSI_PRIMARIES_BT709, TSI_TRANSFER_SRGB, TSI_MATRIX_SMPTE170M, TSI_RANGE_FULL};
  if (img->has_color) {
    c.primaries = img->color.primaries;
    c.transfer = img->color.transfer;
  }
  return c;
}

static void jpeg_release(Image *img) {
  Jpeg *j = jpeg_of(img);
  if (!j) return;
  reader_free(j->reader);
  free(j);
  img->codec = NULL;
}

const ImageFormat tsi_image_jpeg = {
  .set_data = jpeg_set_data,
  .decode_size = jpeg_decode_size,
  .decode = jpeg_decode,
  .can_decode_to_yuv = jpeg_can_decode_to_yuv,
  .yuv_subsampling = jpeg_yuv_subsampling,
  .yuv_plane = jpeg_yuv_plane,
  .decode_to_yuv = jpeg_decode_to_yuv,
  .yuv_color = jpeg_yuv_color,
  .release = jpeg_release,
};
