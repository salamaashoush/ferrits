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
} TsiSkiaKind;

extern const TsElemOps ts_elem_skia;

void ts_skia_dup(TsSkiaValue *value);
void ts_skia_drop(TsSkiaValue *value);

TsSkiaValue *ts_canvas_context(TsGpuValue *device);
double ts_canvas_families(TsSkiaValue *context);
TsSkiaValue *ts_canvas_surface(TsSkiaValue *context, TsGpuValue *texture,
    double width, double height);
void ts_canvas_set_fill(TsSkiaValue *surface, double colour);
void ts_canvas_set_stroke(TsSkiaValue *surface, double colour, double width);
void ts_canvas_set_font(TsSkiaValue *surface, TsString *family, double size);
void ts_canvas_clear(TsSkiaValue *surface, double colour);
void ts_canvas_fill_rect(TsSkiaValue *surface, double x, double y, double w, double h);
void ts_canvas_stroke_rect(TsSkiaValue *surface, double x, double y, double w, double h);
void ts_canvas_fill_circle(TsSkiaValue *surface, double x, double y, double radius);
void ts_canvas_fill_round_rect(TsSkiaValue *surface, double x, double y,
    double w, double h, double radius);
void ts_canvas_fill_text(TsSkiaValue *surface, TsString *text, double x, double y);
double ts_canvas_measure_text(TsSkiaValue *surface, TsString *text);
void ts_canvas_save(TsSkiaValue *surface);
void ts_canvas_restore(TsSkiaValue *surface);
void ts_canvas_translate(TsSkiaValue *surface, double x, double y);
void ts_canvas_rotate(TsSkiaValue *surface, double radians);
void ts_canvas_scale(TsSkiaValue *surface, double x, double y);
void ts_canvas_flush(TsSkiaValue *context);
void ts_canvas_forget_textures(TsSkiaValue *context);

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
    double w, double h, double radius);
void ts_canvas_close_path(TsSkiaValue *surface, TsSkiaValue *path);
void ts_canvas_add_path(TsSkiaValue *surface, TsSkiaValue *path, TsSkiaValue *other);
void ts_canvas_fill_path(TsSkiaValue *surface, TsSkiaValue *path, int32_t evenOdd);
void ts_canvas_stroke_path(TsSkiaValue *surface, TsSkiaValue *path);
void ts_canvas_clip_path(TsSkiaValue *surface, TsSkiaValue *path, int32_t evenOdd);
double ts_canvas_point_in_path(TsSkiaValue *surface, TsSkiaValue *path, double x, double y,
    int32_t evenOdd);
double ts_canvas_point_in_stroke(TsSkiaValue *surface, TsSkiaValue *path, double x, double y);
void ts_canvas_set_line_style(TsSkiaValue *surface, double cap, double join, double miter);
void ts_canvas_set_alpha(TsSkiaValue *surface, double alpha);
void ts_canvas_set_text_align(TsSkiaValue *surface, double align, double baseline);
void ts_canvas_stroke_text(TsSkiaValue *surface, TsString *text, double x, double y);
void ts_canvas_text_metrics(TsSkiaValue *surface, TsString *text, TsArray *out);

#endif
