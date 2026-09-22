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

#endif
