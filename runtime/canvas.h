#ifndef TS_CANVAS_H
#define TS_CANVAS_H

#include "rt.h"

typedef struct TsSkiaValue TsSkiaValue;
typedef struct TsGpuValue TsGpuValue;

/// What a handle is, the way `TsiGpuKind` says what a WebGPU handle is: one
/// opaque type crosses into TypeScript and the kind is checked here.
typedef enum {
  TSI_SKIA_CONTEXT,
  TSI_SKIA_SURFACE,
  TSI_SKIA_PATH,
  TSI_SKIA_PAINT,
  TSI_SKIA_IMAGE,
} TsiSkiaKind;

extern const TsElemOps ts_elem_skia;

void ts_skia_dup(TsSkiaValue *value);
void ts_skia_drop(TsSkiaValue *value);

double ts_canvas_families(TsSkiaValue *context);
TsSkiaValue *ts_canvas_surface(TsSkiaValue *context, TsGpuValue *texture,
    double width, double height);
void ts_canvas_set_fill(TsSkiaValue *surface, double colour);
void ts_canvas_set_stroke(TsSkiaValue *surface, double colour, double width);
void ts_canvas_set_font(TsSkiaValue *surface, TsString *family, double size, double stretch,
    double weight, double slant);
void ts_canvas_set_text_style(TsSkiaValue *surface, double letterSpacing, double wordSpacing,
    double direction, double kerning, double variantCaps, double rendering);
void ts_canvas_set_lang(TsSkiaValue *surface, TsString *tag);
void ts_canvas_clear(TsSkiaValue *surface, double colour);
void ts_canvas_fill_rect(TsSkiaValue *surface, double x, double y, double w, double h);
void ts_canvas_stroke_rect(TsSkiaValue *surface, double x, double y, double w, double h);
void ts_canvas_fill_circle(TsSkiaValue *surface, double x, double y, double radius);
void ts_canvas_fill_round_rect(TsSkiaValue *surface, double x, double y,
    double w, double h, double radius);
void ts_canvas_fill_text(TsSkiaValue *surface, TsString *text, double x, double y,
    double maxWidth);
double ts_canvas_measure_text(TsSkiaValue *surface, TsString *text);
void ts_canvas_save(TsSkiaValue *surface);
void ts_canvas_restore(TsSkiaValue *surface);
void ts_canvas_translate(TsSkiaValue *surface, double x, double y);
void ts_canvas_rotate(TsSkiaValue *surface, double radians);
void ts_canvas_scale(TsSkiaValue *surface, double x, double y);
void ts_canvas_flush(TsSkiaValue *context);

TsSkiaValue *ts_canvas_path(void);
void ts_canvas_begin_path(TsSkiaValue *surface);
void ts_canvas_move_to(TsSkiaValue *surface, TsSkiaValue *path, double x, double y);
void ts_canvas_line_to(TsSkiaValue *surface, TsSkiaValue *path, double x, double y);
void ts_canvas_quad_to(TsSkiaValue *surface, TsSkiaValue *path, double cx, double cy,
    double x, double y);
void ts_canvas_cubic_to(TsSkiaValue *surface, TsSkiaValue *path, double c1x, double c1y,
    double c2x, double c2y, double x, double y);
void ts_canvas_arc_to(TsSkiaValue *surface, TsSkiaValue *path, double x1, double y1,
    double x2, double y2, double radius);
void ts_canvas_arc(TsSkiaValue *surface, TsSkiaValue *path, double x, double y, double radius,
    double start, double end, int32_t counter);
void ts_canvas_ellipse(TsSkiaValue *surface, TsSkiaValue *path, double x, double y,
    double rx, double ry, double rotation, double start, double end, int32_t counter);
void ts_canvas_path_rect(TsSkiaValue *surface, TsSkiaValue *path, double x, double y,
    double w, double h);
void ts_canvas_path_round_rect(TsSkiaValue *surface, TsSkiaValue *path, double x, double y,
    double w, double h, TsArray *radii);
void ts_canvas_close_path(TsSkiaValue *surface, TsSkiaValue *path);
void ts_canvas_add_path(TsSkiaValue *surface, TsSkiaValue *path, TsSkiaValue *other,
    TsArray *matrix);
TsSkiaValue *ts_canvas_path_from(TsString *svg, TsSkiaValue *other);
void ts_canvas_fill_path(TsSkiaValue *surface, TsSkiaValue *path, int32_t evenOdd);
void ts_canvas_stroke_path(TsSkiaValue *surface, TsSkiaValue *path);
void ts_canvas_clip_path(TsSkiaValue *surface, TsSkiaValue *path, int32_t evenOdd);
double ts_canvas_point_in_path(TsSkiaValue *surface, TsSkiaValue *path, double x, double y,
    int32_t evenOdd);
double ts_canvas_point_in_stroke(TsSkiaValue *surface, TsSkiaValue *path, double x, double y);
void ts_canvas_set_line_style(TsSkiaValue *surface, double cap, double join, double miter);
void ts_canvas_set_alpha(TsSkiaValue *surface, double alpha);
void ts_canvas_set_text_align(TsSkiaValue *surface, double align, double baseline);
void ts_canvas_stroke_text(TsSkiaValue *surface, TsString *text, double x, double y,
    double maxWidth);
void ts_canvas_text_metrics(TsSkiaValue *surface, TsString *text, TsArray *out);

void ts_canvas_transform(TsSkiaValue *surface, double a, double b, double c, double d,
    double e, double f);
void ts_canvas_set_transform(TsSkiaValue *surface, double a, double b, double c, double d,
    double e, double f);
void ts_canvas_reset_transform(TsSkiaValue *surface);
void ts_canvas_get_transform(TsSkiaValue *surface, TsArray *out);
void ts_canvas_set_line_dash(TsSkiaValue *surface, TsArray *segments, double offset);
void ts_canvas_set_composite(TsSkiaValue *surface, double mode);
void ts_canvas_set_shadow(TsSkiaValue *surface, double colour, double blur,
    double x, double y);
void ts_canvas_reset(TsSkiaValue *surface);
void ts_canvas_set_filter(TsSkiaValue *surface, TsArray *functions);
void ts_canvas_clear_rect(TsSkiaValue *surface, double x, double y, double w, double h);
void ts_canvas_set_smoothing(TsSkiaValue *surface, double enabled, double quality);

TsSkiaValue *ts_canvas_gradient(double kind, TsArray *geometry);
void ts_canvas_add_stop(TsSkiaValue *paint, double offset, double colour);
TsSkiaValue *ts_canvas_pattern(TsSkiaValue *image, double repeat);
void ts_canvas_set_fill_paint(TsSkiaValue *surface, TsSkiaValue *paint);
void ts_canvas_set_stroke_paint(TsSkiaValue *surface, TsSkiaValue *paint);
void ts_canvas_pattern_transform(TsSkiaValue *paint, TsArray *matrix);

TsSkiaValue *ts_canvas_image(TsArray *bytes);
TsSkiaValue *ts_canvas_image_pixels(TsArray *bytes, double width, double height);
TsSkiaValue *ts_canvas_image_pixels_cs(TsArray *bytes, double width, double height, double displayP3);
TsSkiaValue *ts_canvas_image_pixels_f16(TsArray *pixels, double width, double height, double displayP3);
double ts_canvas_image_width(TsSkiaValue *image);
double ts_canvas_image_height(TsSkiaValue *image);
void ts_canvas_draw_image(TsSkiaValue *surface, TsSkiaValue *image,
    double sx, double sy, double sw, double sh,
    double dx, double dy, double dw, double dh);
void ts_canvas_put_pixels(TsSkiaValue *surface, TsSkiaValue *image, double dx, double dy,
    double sx, double sy, double sw, double sh);
double ts_canvas_read_pixels(TsSkiaValue *surface, double x, double y, double width,
    double height, TsArray *out, double displayP3);
double ts_canvas_read_pixels_f16(TsSkiaValue *surface, double x, double y, double width,
    double height, TsArray *out, double displayP3);

TsSkiaValue *ts_canvas_shared_context(void);
TsGpuValue *ts_canvas_context_device(TsSkiaValue *context);
TsGpuValue *ts_canvas_context_adapter(TsSkiaValue *context);
TsSkiaValue *ts_canvas_offscreen(TsSkiaValue *context, double width, double height,
    int32_t raster, double flags);
void ts_canvas_retarget(TsSkiaValue *context, TsSkiaValue *surface, TsGpuValue *texture,
    double width, double height);
void ts_canvas_resize(TsSkiaValue *surface, double width, double height);
TsSkiaValue *ts_canvas_snapshot(TsSkiaValue *surface);
TsSkiaValue *ts_canvas_transfer(TsSkiaValue *surface);
void ts_canvas_show(TsSkiaValue *surface, TsSkiaValue *image);
void ts_canvas_draw_canvas(TsSkiaValue *surface, TsSkiaValue *from, double sx, double sy,
    double sw, double sh, double dx, double dy, double dw, double dh);
TsArray *ts_canvas_encode(TsSkiaValue *surface, double type, double quality);
TsArray *ts_canvas_encode_image(TsSkiaValue *image, double type, double quality);
TsSkiaValue *ts_canvas_texture_image(TsGpuValue *texture, double opaque);
double ts_canvas_copy_to_texture(TsSkiaValue *image, TsGpuValue *texture, double sx, double sy,
    double width, double height, double dx, double dy, double flip, double premultiply,
    double displayP3);
TsArray *ts_canvas_image_read(TsSkiaValue *image, double sx, double sy, double width,
    double height, double type, double premultiply, double flip, double displayP3);
TsSkiaValue *ts_canvas_image_derive(TsSkiaValue *context, TsSkiaValue *image, TsArray *crop,
    double width, double height, double flip, double quality, double premultiply);

#endif
