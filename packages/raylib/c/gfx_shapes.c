// `ferrits:raylib/shapes`, one wrapper per raylib entry point in it.
//
// Written by `runtime/vendor/raylib/genshim.py` from `raylib.h`, which is
// the only place to change any of it: the same parse writes the member
// table, the runtime table and the TypeScript over them, so the four cannot
// disagree about arity. `runtime/gfx.c` beside this is the hand-written
// half, and `runtime/gfx.h` carries what they share.
//
// The marshalling is described at the top of the generator. In short: a
// value struct arrives flattened or through a `Float64Array` window and
// leaves through one, a `Color` is one `i64` as 0xRRGGBBAA, and anything
// holding a pointer of its own is malloc'd once and travels as an `i64`.
#include "gfx.h"

void ts_gfx_set_shapes_texture(int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format, double rec_x, double rec_y, double rec_width, double rec_height) {
    Texture texture_v;
    texture_v.id = (unsigned int)texture_id;
    texture_v.width = (int)texture_width;
    texture_v.height = (int)texture_height;
    texture_v.mipmaps = (int)texture_mipmaps;
    texture_v.format = (int)texture_format;
    Rectangle rec_v;
    rec_v.x = (float)rec_x;
    rec_v.y = (float)rec_y;
    rec_v.width = (float)rec_width;
    rec_v.height = (float)rec_height;
    SetShapesTexture(texture_v, rec_v);
}

void ts_gfx_get_shapes_texture(double *out, size_t out_len) {
    Texture r = GetShapesTexture();
    tsi_gfx_write_texture(out, out_len, r);
}

void ts_gfx_get_shapes_texture_rectangle(double *out, size_t out_len) {
    Rectangle r = GetShapesTextureRectangle();
    tsi_gfx_write_rectangle(out, out_len, r);
}

void ts_gfx_draw_pixel(int64_t posX, int64_t posY, int64_t color) {
    DrawPixel((int)(posX), (int)(posY), tsi_gfx_color(color));
}

void ts_gfx_draw_pixel_v(double position_x, double position_y, int64_t color) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    DrawPixelV(position_v, tsi_gfx_color(color));
}

void ts_gfx_draw_line(int64_t startPosX, int64_t startPosY, int64_t endPosX, int64_t endPosY, int64_t color) {
    DrawLine((int)(startPosX), (int)(startPosY), (int)(endPosX), (int)(endPosY), tsi_gfx_color(color));
}

void ts_gfx_draw_line_v(double startPos_x, double startPos_y, double endPos_x, double endPos_y, int64_t color) {
    Vector2 startPos_v;
    startPos_v.x = (float)startPos_x;
    startPos_v.y = (float)startPos_y;
    Vector2 endPos_v;
    endPos_v.x = (float)endPos_x;
    endPos_v.y = (float)endPos_y;
    DrawLineV(startPos_v, endPos_v, tsi_gfx_color(color));
}

void ts_gfx_draw_line_ex(double startPos_x, double startPos_y, double endPos_x, double endPos_y, double thick, int64_t color) {
    Vector2 startPos_v;
    startPos_v.x = (float)startPos_x;
    startPos_v.y = (float)startPos_y;
    Vector2 endPos_v;
    endPos_v.x = (float)endPos_x;
    endPos_v.y = (float)endPos_y;
    DrawLineEx(startPos_v, endPos_v, (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_line_strip(float *points, size_t points_len, int64_t pointCount, int64_t color) {
    (void)points_len;
    DrawLineStrip((Vector2 *)(void *)points, (int)(pointCount), tsi_gfx_color(color));
}

void ts_gfx_draw_line_bezier(double startPos_x, double startPos_y, double endPos_x, double endPos_y, double thick, int64_t color) {
    Vector2 startPos_v;
    startPos_v.x = (float)startPos_x;
    startPos_v.y = (float)startPos_y;
    Vector2 endPos_v;
    endPos_v.x = (float)endPos_x;
    endPos_v.y = (float)endPos_y;
    DrawLineBezier(startPos_v, endPos_v, (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_line_dashed(double startPos_x, double startPos_y, double endPos_x, double endPos_y, int64_t dashSize, int64_t spaceSize, int64_t color) {
    Vector2 startPos_v;
    startPos_v.x = (float)startPos_x;
    startPos_v.y = (float)startPos_y;
    Vector2 endPos_v;
    endPos_v.x = (float)endPos_x;
    endPos_v.y = (float)endPos_y;
    DrawLineDashed(startPos_v, endPos_v, (int)(dashSize), (int)(spaceSize), tsi_gfx_color(color));
}

void ts_gfx_draw_triangle(double v1_x, double v1_y, double v2_x, double v2_y, double v3_x, double v3_y, int64_t color) {
    Vector2 v1_v;
    v1_v.x = (float)v1_x;
    v1_v.y = (float)v1_y;
    Vector2 v2_v;
    v2_v.x = (float)v2_x;
    v2_v.y = (float)v2_y;
    Vector2 v3_v;
    v3_v.x = (float)v3_x;
    v3_v.y = (float)v3_y;
    DrawTriangle(v1_v, v2_v, v3_v, tsi_gfx_color(color));
}

void ts_gfx_draw_triangle_gradient(double v1_x, double v1_y, double v2_x, double v2_y, double v3_x, double v3_y, int64_t c1, int64_t c2, int64_t c3) {
    Vector2 v1_v;
    v1_v.x = (float)v1_x;
    v1_v.y = (float)v1_y;
    Vector2 v2_v;
    v2_v.x = (float)v2_x;
    v2_v.y = (float)v2_y;
    Vector2 v3_v;
    v3_v.x = (float)v3_x;
    v3_v.y = (float)v3_y;
    DrawTriangleGradient(v1_v, v2_v, v3_v, tsi_gfx_color(c1), tsi_gfx_color(c2), tsi_gfx_color(c3));
}

void ts_gfx_draw_triangle_lines(double v1_x, double v1_y, double v2_x, double v2_y, double v3_x, double v3_y, int64_t color) {
    Vector2 v1_v;
    v1_v.x = (float)v1_x;
    v1_v.y = (float)v1_y;
    Vector2 v2_v;
    v2_v.x = (float)v2_x;
    v2_v.y = (float)v2_y;
    Vector2 v3_v;
    v3_v.x = (float)v3_x;
    v3_v.y = (float)v3_y;
    DrawTriangleLines(v1_v, v2_v, v3_v, tsi_gfx_color(color));
}

void ts_gfx_draw_triangle_lines_ex(double v1_x, double v1_y, double v2_x, double v2_y, double v3_x, double v3_y, double thick, int64_t color) {
    Vector2 v1_v;
    v1_v.x = (float)v1_x;
    v1_v.y = (float)v1_y;
    Vector2 v2_v;
    v2_v.x = (float)v2_x;
    v2_v.y = (float)v2_y;
    Vector2 v3_v;
    v3_v.x = (float)v3_x;
    v3_v.y = (float)v3_y;
    DrawTriangleLinesEx(v1_v, v2_v, v3_v, (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_triangle_fan(float *points, size_t points_len, int64_t pointCount, int64_t color) {
    (void)points_len;
    DrawTriangleFan((Vector2 *)(void *)points, (int)(pointCount), tsi_gfx_color(color));
}

void ts_gfx_draw_triangle_strip(float *points, size_t points_len, int64_t pointCount, int64_t color) {
    (void)points_len;
    DrawTriangleStrip((Vector2 *)(void *)points, (int)(pointCount), tsi_gfx_color(color));
}

void ts_gfx_draw_rectangle(int64_t posX, int64_t posY, int64_t width, int64_t height, int64_t color) {
    DrawRectangle((int)(posX), (int)(posY), (int)(width), (int)(height), tsi_gfx_color(color));
}

void ts_gfx_draw_rectangle_v(double position_x, double position_y, double size_x, double size_y, int64_t color) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    Vector2 size_v;
    size_v.x = (float)size_x;
    size_v.y = (float)size_y;
    DrawRectangleV(position_v, size_v, tsi_gfx_color(color));
}

void ts_gfx_draw_rectangle_rec(double rec_x, double rec_y, double rec_width, double rec_height, int64_t color) {
    Rectangle rec_v;
    rec_v.x = (float)rec_x;
    rec_v.y = (float)rec_y;
    rec_v.width = (float)rec_width;
    rec_v.height = (float)rec_height;
    DrawRectangleRec(rec_v, tsi_gfx_color(color));
}

void ts_gfx_draw_rectangle_pro(double rec_x, double rec_y, double rec_width, double rec_height, double origin_x, double origin_y, double rotation, int64_t color) {
    Rectangle rec_v;
    rec_v.x = (float)rec_x;
    rec_v.y = (float)rec_y;
    rec_v.width = (float)rec_width;
    rec_v.height = (float)rec_height;
    Vector2 origin_v;
    origin_v.x = (float)origin_x;
    origin_v.y = (float)origin_y;
    DrawRectanglePro(rec_v, origin_v, (float)rotation, tsi_gfx_color(color));
}

void ts_gfx_draw_rectangle_gradient_v(int64_t posX, int64_t posY, int64_t width, int64_t height, int64_t top, int64_t bottom) {
    DrawRectangleGradientV((int)(posX), (int)(posY), (int)(width), (int)(height), tsi_gfx_color(top), tsi_gfx_color(bottom));
}

void ts_gfx_draw_rectangle_gradient_h(int64_t posX, int64_t posY, int64_t width, int64_t height, int64_t left, int64_t right) {
    DrawRectangleGradientH((int)(posX), (int)(posY), (int)(width), (int)(height), tsi_gfx_color(left), tsi_gfx_color(right));
}

void ts_gfx_draw_rectangle_gradient_ex(double rec_x, double rec_y, double rec_width, double rec_height, int64_t col1, int64_t col2, int64_t col3, int64_t col4) {
    Rectangle rec_v;
    rec_v.x = (float)rec_x;
    rec_v.y = (float)rec_y;
    rec_v.width = (float)rec_width;
    rec_v.height = (float)rec_height;
    DrawRectangleGradientEx(rec_v, tsi_gfx_color(col1), tsi_gfx_color(col2), tsi_gfx_color(col3), tsi_gfx_color(col4));
}

void ts_gfx_draw_rectangle_lines(int64_t posX, int64_t posY, int64_t width, int64_t height, int64_t color) {
    DrawRectangleLines((int)(posX), (int)(posY), (int)(width), (int)(height), tsi_gfx_color(color));
}

void ts_gfx_draw_rectangle_lines_ex(double rec_x, double rec_y, double rec_width, double rec_height, double thick, int64_t color) {
    Rectangle rec_v;
    rec_v.x = (float)rec_x;
    rec_v.y = (float)rec_y;
    rec_v.width = (float)rec_width;
    rec_v.height = (float)rec_height;
    DrawRectangleLinesEx(rec_v, (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_rectangle_rounded(double rec_x, double rec_y, double rec_width, double rec_height, double roundness, int64_t segments, int64_t color) {
    Rectangle rec_v;
    rec_v.x = (float)rec_x;
    rec_v.y = (float)rec_y;
    rec_v.width = (float)rec_width;
    rec_v.height = (float)rec_height;
    DrawRectangleRounded(rec_v, (float)roundness, (int)(segments), tsi_gfx_color(color));
}

void ts_gfx_draw_rectangle_rounded_lines(double rec_x, double rec_y, double rec_width, double rec_height, double roundness, int64_t segments, int64_t color) {
    Rectangle rec_v;
    rec_v.x = (float)rec_x;
    rec_v.y = (float)rec_y;
    rec_v.width = (float)rec_width;
    rec_v.height = (float)rec_height;
    DrawRectangleRoundedLines(rec_v, (float)roundness, (int)(segments), tsi_gfx_color(color));
}

void ts_gfx_draw_rectangle_rounded_lines_ex(double rec_x, double rec_y, double rec_width, double rec_height, double roundness, int64_t segments, double thick, int64_t color) {
    Rectangle rec_v;
    rec_v.x = (float)rec_x;
    rec_v.y = (float)rec_y;
    rec_v.width = (float)rec_width;
    rec_v.height = (float)rec_height;
    DrawRectangleRoundedLinesEx(rec_v, (float)roundness, (int)(segments), (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_poly(double center_x, double center_y, int64_t sides, double radius, double rotation, int64_t color) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    DrawPoly(center_v, (int)(sides), (float)radius, (float)rotation, tsi_gfx_color(color));
}

void ts_gfx_draw_poly_lines(double center_x, double center_y, int64_t sides, double radius, double rotation, int64_t color) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    DrawPolyLines(center_v, (int)(sides), (float)radius, (float)rotation, tsi_gfx_color(color));
}

void ts_gfx_draw_poly_lines_ex(double center_x, double center_y, int64_t sides, double radius, double rotation, double thick, int64_t color) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    DrawPolyLinesEx(center_v, (int)(sides), (float)radius, (float)rotation, (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_circle(int64_t centerX, int64_t centerY, double radius, int64_t color) {
    DrawCircle((int)(centerX), (int)(centerY), (float)radius, tsi_gfx_color(color));
}

void ts_gfx_draw_circle_v(double center_x, double center_y, double radius, int64_t color) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    DrawCircleV(center_v, (float)radius, tsi_gfx_color(color));
}

void ts_gfx_draw_circle_gradient(double center_x, double center_y, double radius, int64_t inner, int64_t outer) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    DrawCircleGradient(center_v, (float)radius, tsi_gfx_color(inner), tsi_gfx_color(outer));
}

void ts_gfx_draw_circle_sector(double center_x, double center_y, double radius, double startAngle, double endAngle, int64_t segments, int64_t color) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    DrawCircleSector(center_v, (float)radius, (float)startAngle, (float)endAngle, (int)(segments), tsi_gfx_color(color));
}

void ts_gfx_draw_circle_sector_lines(double center_x, double center_y, double radius, double startAngle, double endAngle, int64_t segments, int64_t color) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    DrawCircleSectorLines(center_v, (float)radius, (float)startAngle, (float)endAngle, (int)(segments), tsi_gfx_color(color));
}

void ts_gfx_draw_circle_sector_lines_ex(double center_x, double center_y, double radius, double startAngle, double endAngle, int64_t segments, double thick, int64_t color) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    DrawCircleSectorLinesEx(center_v, (float)radius, (float)startAngle, (float)endAngle, (int)(segments), (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_circle_lines(int64_t centerX, int64_t centerY, double radius, int64_t color) {
    DrawCircleLines((int)(centerX), (int)(centerY), (float)radius, tsi_gfx_color(color));
}

void ts_gfx_draw_circle_lines_v(double center_x, double center_y, double radius, int64_t color) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    DrawCircleLinesV(center_v, (float)radius, tsi_gfx_color(color));
}

void ts_gfx_draw_circle_lines_ex(double center_x, double center_y, double radius, double thick, int64_t color) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    DrawCircleLinesEx(center_v, (float)radius, (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_ellipse(int64_t centerX, int64_t centerY, double radiusH, double radiusV, int64_t color) {
    DrawEllipse((int)(centerX), (int)(centerY), (float)radiusH, (float)radiusV, tsi_gfx_color(color));
}

void ts_gfx_draw_ellipse_v(double center_x, double center_y, double radiusH, double radiusV, int64_t color) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    DrawEllipseV(center_v, (float)radiusH, (float)radiusV, tsi_gfx_color(color));
}

void ts_gfx_draw_ellipse_lines(int64_t centerX, int64_t centerY, double radiusH, double radiusV, int64_t color) {
    DrawEllipseLines((int)(centerX), (int)(centerY), (float)radiusH, (float)radiusV, tsi_gfx_color(color));
}

void ts_gfx_draw_ellipse_lines_v(double center_x, double center_y, double radiusH, double radiusV, int64_t color) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    DrawEllipseLinesV(center_v, (float)radiusH, (float)radiusV, tsi_gfx_color(color));
}

void ts_gfx_draw_ellipse_lines_ex(double center_x, double center_y, double radiusH, double radiusV, double thick, int64_t color) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    DrawEllipseLinesEx(center_v, (float)radiusH, (float)radiusV, (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_ring(double center_x, double center_y, double innerRadius, double outerRadius, double startAngle, double endAngle, int64_t segments, int64_t color) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    DrawRing(center_v, (float)innerRadius, (float)outerRadius, (float)startAngle, (float)endAngle, (int)(segments), tsi_gfx_color(color));
}

void ts_gfx_draw_ring_lines(double center_x, double center_y, double innerRadius, double outerRadius, double startAngle, double endAngle, int64_t segments, int64_t color) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    DrawRingLines(center_v, (float)innerRadius, (float)outerRadius, (float)startAngle, (float)endAngle, (int)(segments), tsi_gfx_color(color));
}

void ts_gfx_draw_ring_lines_ex(double center_x, double center_y, double innerRadius, double outerRadius, double startAngle, double endAngle, int64_t segments, double thick, int64_t color) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    DrawRingLinesEx(center_v, (float)innerRadius, (float)outerRadius, (float)startAngle, (float)endAngle, (int)(segments), (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_spline_linear(float *points, size_t points_len, int64_t pointCount, double thick, int64_t color) {
    (void)points_len;
    DrawSplineLinear((Vector2 *)(void *)points, (int)(pointCount), (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_spline_basis(float *points, size_t points_len, int64_t pointCount, double thick, int64_t color) {
    (void)points_len;
    DrawSplineBasis((Vector2 *)(void *)points, (int)(pointCount), (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_spline_catmull_rom(float *points, size_t points_len, int64_t pointCount, double thick, int64_t color) {
    (void)points_len;
    DrawSplineCatmullRom((Vector2 *)(void *)points, (int)(pointCount), (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_spline_bezier_quadratic(float *points, size_t points_len, int64_t pointCount, double thick, int64_t color) {
    (void)points_len;
    DrawSplineBezierQuadratic((Vector2 *)(void *)points, (int)(pointCount), (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_spline_bezier_cubic(float *points, size_t points_len, int64_t pointCount, double thick, int64_t color) {
    (void)points_len;
    DrawSplineBezierCubic((Vector2 *)(void *)points, (int)(pointCount), (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_spline_segment_linear(double p1_x, double p1_y, double p2_x, double p2_y, double thick, int64_t color) {
    Vector2 p1_v;
    p1_v.x = (float)p1_x;
    p1_v.y = (float)p1_y;
    Vector2 p2_v;
    p2_v.x = (float)p2_x;
    p2_v.y = (float)p2_y;
    DrawSplineSegmentLinear(p1_v, p2_v, (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_spline_segment_basis(double p1_x, double p1_y, double p2_x, double p2_y, double p3_x, double p3_y, double p4_x, double p4_y, double thick, int64_t color) {
    Vector2 p1_v;
    p1_v.x = (float)p1_x;
    p1_v.y = (float)p1_y;
    Vector2 p2_v;
    p2_v.x = (float)p2_x;
    p2_v.y = (float)p2_y;
    Vector2 p3_v;
    p3_v.x = (float)p3_x;
    p3_v.y = (float)p3_y;
    Vector2 p4_v;
    p4_v.x = (float)p4_x;
    p4_v.y = (float)p4_y;
    DrawSplineSegmentBasis(p1_v, p2_v, p3_v, p4_v, (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_spline_segment_catmull_rom(double p1_x, double p1_y, double p2_x, double p2_y, double p3_x, double p3_y, double p4_x, double p4_y, double thick, int64_t color) {
    Vector2 p1_v;
    p1_v.x = (float)p1_x;
    p1_v.y = (float)p1_y;
    Vector2 p2_v;
    p2_v.x = (float)p2_x;
    p2_v.y = (float)p2_y;
    Vector2 p3_v;
    p3_v.x = (float)p3_x;
    p3_v.y = (float)p3_y;
    Vector2 p4_v;
    p4_v.x = (float)p4_x;
    p4_v.y = (float)p4_y;
    DrawSplineSegmentCatmullRom(p1_v, p2_v, p3_v, p4_v, (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_spline_segment_bezier_quadratic(double p1_x, double p1_y, double c2_x, double c2_y, double p3_x, double p3_y, double thick, int64_t color) {
    Vector2 p1_v;
    p1_v.x = (float)p1_x;
    p1_v.y = (float)p1_y;
    Vector2 c2_v;
    c2_v.x = (float)c2_x;
    c2_v.y = (float)c2_y;
    Vector2 p3_v;
    p3_v.x = (float)p3_x;
    p3_v.y = (float)p3_y;
    DrawSplineSegmentBezierQuadratic(p1_v, c2_v, p3_v, (float)thick, tsi_gfx_color(color));
}

void ts_gfx_draw_spline_segment_bezier_cubic(double p1_x, double p1_y, double c2_x, double c2_y, double c3_x, double c3_y, double p4_x, double p4_y, double thick, int64_t color) {
    Vector2 p1_v;
    p1_v.x = (float)p1_x;
    p1_v.y = (float)p1_y;
    Vector2 c2_v;
    c2_v.x = (float)c2_x;
    c2_v.y = (float)c2_y;
    Vector2 c3_v;
    c3_v.x = (float)c3_x;
    c3_v.y = (float)c3_y;
    Vector2 p4_v;
    p4_v.x = (float)p4_x;
    p4_v.y = (float)p4_y;
    DrawSplineSegmentBezierCubic(p1_v, c2_v, c3_v, p4_v, (float)thick, tsi_gfx_color(color));
}

void ts_gfx_get_spline_point_linear(double startPos_x, double startPos_y, double endPos_x, double endPos_y, double t, double *out, size_t out_len) {
    Vector2 startPos_v;
    startPos_v.x = (float)startPos_x;
    startPos_v.y = (float)startPos_y;
    Vector2 endPos_v;
    endPos_v.x = (float)endPos_x;
    endPos_v.y = (float)endPos_y;
    Vector2 r = GetSplinePointLinear(startPos_v, endPos_v, (float)t);
    tsi_gfx_write_vector2(out, out_len, r);
}

void ts_gfx_get_spline_point_basis(double p1_x, double p1_y, double p2_x, double p2_y, double p3_x, double p3_y, double p4_x, double p4_y, double t, double *out, size_t out_len) {
    Vector2 p1_v;
    p1_v.x = (float)p1_x;
    p1_v.y = (float)p1_y;
    Vector2 p2_v;
    p2_v.x = (float)p2_x;
    p2_v.y = (float)p2_y;
    Vector2 p3_v;
    p3_v.x = (float)p3_x;
    p3_v.y = (float)p3_y;
    Vector2 p4_v;
    p4_v.x = (float)p4_x;
    p4_v.y = (float)p4_y;
    Vector2 r = GetSplinePointBasis(p1_v, p2_v, p3_v, p4_v, (float)t);
    tsi_gfx_write_vector2(out, out_len, r);
}

void ts_gfx_get_spline_point_catmull_rom(double p1_x, double p1_y, double p2_x, double p2_y, double p3_x, double p3_y, double p4_x, double p4_y, double t, double *out, size_t out_len) {
    Vector2 p1_v;
    p1_v.x = (float)p1_x;
    p1_v.y = (float)p1_y;
    Vector2 p2_v;
    p2_v.x = (float)p2_x;
    p2_v.y = (float)p2_y;
    Vector2 p3_v;
    p3_v.x = (float)p3_x;
    p3_v.y = (float)p3_y;
    Vector2 p4_v;
    p4_v.x = (float)p4_x;
    p4_v.y = (float)p4_y;
    Vector2 r = GetSplinePointCatmullRom(p1_v, p2_v, p3_v, p4_v, (float)t);
    tsi_gfx_write_vector2(out, out_len, r);
}

void ts_gfx_get_spline_point_bezier_quadratic(double p1_x, double p1_y, double c2_x, double c2_y, double p3_x, double p3_y, double t, double *out, size_t out_len) {
    Vector2 p1_v;
    p1_v.x = (float)p1_x;
    p1_v.y = (float)p1_y;
    Vector2 c2_v;
    c2_v.x = (float)c2_x;
    c2_v.y = (float)c2_y;
    Vector2 p3_v;
    p3_v.x = (float)p3_x;
    p3_v.y = (float)p3_y;
    Vector2 r = GetSplinePointBezierQuadratic(p1_v, c2_v, p3_v, (float)t);
    tsi_gfx_write_vector2(out, out_len, r);
}

void ts_gfx_get_spline_point_bezier_cubic(double p1_x, double p1_y, double c2_x, double c2_y, double c3_x, double c3_y, double p4_x, double p4_y, double t, double *out, size_t out_len) {
    Vector2 p1_v;
    p1_v.x = (float)p1_x;
    p1_v.y = (float)p1_y;
    Vector2 c2_v;
    c2_v.x = (float)c2_x;
    c2_v.y = (float)c2_y;
    Vector2 c3_v;
    c3_v.x = (float)c3_x;
    c3_v.y = (float)c3_y;
    Vector2 p4_v;
    p4_v.x = (float)p4_x;
    p4_v.y = (float)p4_y;
    Vector2 r = GetSplinePointBezierCubic(p1_v, c2_v, c3_v, p4_v, (float)t);
    tsi_gfx_write_vector2(out, out_len, r);
}

bool ts_gfx_check_collision_recs(double rec1_x, double rec1_y, double rec1_width, double rec1_height, double rec2_x, double rec2_y, double rec2_width, double rec2_height) {
    Rectangle rec1_v;
    rec1_v.x = (float)rec1_x;
    rec1_v.y = (float)rec1_y;
    rec1_v.width = (float)rec1_width;
    rec1_v.height = (float)rec1_height;
    Rectangle rec2_v;
    rec2_v.x = (float)rec2_x;
    rec2_v.y = (float)rec2_y;
    rec2_v.width = (float)rec2_width;
    rec2_v.height = (float)rec2_height;
    return CheckCollisionRecs(rec1_v, rec2_v);
}

bool ts_gfx_check_collision_circles(double center1_x, double center1_y, double radius1, double center2_x, double center2_y, double radius2) {
    Vector2 center1_v;
    center1_v.x = (float)center1_x;
    center1_v.y = (float)center1_y;
    Vector2 center2_v;
    center2_v.x = (float)center2_x;
    center2_v.y = (float)center2_y;
    return CheckCollisionCircles(center1_v, (float)radius1, center2_v, (float)radius2);
}

bool ts_gfx_check_collision_circle_rec(double center_x, double center_y, double radius, double rec_x, double rec_y, double rec_width, double rec_height) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    Rectangle rec_v;
    rec_v.x = (float)rec_x;
    rec_v.y = (float)rec_y;
    rec_v.width = (float)rec_width;
    rec_v.height = (float)rec_height;
    return CheckCollisionCircleRec(center_v, (float)radius, rec_v);
}

bool ts_gfx_check_collision_circle_line(double center_x, double center_y, double radius, double p1_x, double p1_y, double p2_x, double p2_y) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    Vector2 p1_v;
    p1_v.x = (float)p1_x;
    p1_v.y = (float)p1_y;
    Vector2 p2_v;
    p2_v.x = (float)p2_x;
    p2_v.y = (float)p2_y;
    return CheckCollisionCircleLine(center_v, (float)radius, p1_v, p2_v);
}

bool ts_gfx_check_collision_point_rec(double point_x, double point_y, double rec_x, double rec_y, double rec_width, double rec_height) {
    Vector2 point_v;
    point_v.x = (float)point_x;
    point_v.y = (float)point_y;
    Rectangle rec_v;
    rec_v.x = (float)rec_x;
    rec_v.y = (float)rec_y;
    rec_v.width = (float)rec_width;
    rec_v.height = (float)rec_height;
    return CheckCollisionPointRec(point_v, rec_v);
}

bool ts_gfx_check_collision_point_circle(double point_x, double point_y, double center_x, double center_y, double radius) {
    Vector2 point_v;
    point_v.x = (float)point_x;
    point_v.y = (float)point_y;
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    return CheckCollisionPointCircle(point_v, center_v, (float)radius);
}

bool ts_gfx_check_collision_point_triangle(double point_x, double point_y, double p1_x, double p1_y, double p2_x, double p2_y, double p3_x, double p3_y) {
    Vector2 point_v;
    point_v.x = (float)point_x;
    point_v.y = (float)point_y;
    Vector2 p1_v;
    p1_v.x = (float)p1_x;
    p1_v.y = (float)p1_y;
    Vector2 p2_v;
    p2_v.x = (float)p2_x;
    p2_v.y = (float)p2_y;
    Vector2 p3_v;
    p3_v.x = (float)p3_x;
    p3_v.y = (float)p3_y;
    return CheckCollisionPointTriangle(point_v, p1_v, p2_v, p3_v);
}

bool ts_gfx_check_collision_point_line(double point_x, double point_y, double p1_x, double p1_y, double p2_x, double p2_y, int64_t threshold) {
    Vector2 point_v;
    point_v.x = (float)point_x;
    point_v.y = (float)point_y;
    Vector2 p1_v;
    p1_v.x = (float)p1_x;
    p1_v.y = (float)p1_y;
    Vector2 p2_v;
    p2_v.x = (float)p2_x;
    p2_v.y = (float)p2_y;
    return CheckCollisionPointLine(point_v, p1_v, p2_v, (int)(threshold));
}

bool ts_gfx_check_collision_point_poly(double point_x, double point_y, float *points, size_t points_len, int64_t pointCount) {
    Vector2 point_v;
    point_v.x = (float)point_x;
    point_v.y = (float)point_y;
    (void)points_len;
    return CheckCollisionPointPoly(point_v, (Vector2 *)(void *)points, (int)(pointCount));
}

bool ts_gfx_check_collision_lines(double startPos1_x, double startPos1_y, double endPos1_x, double endPos1_y, double startPos2_x, double startPos2_y, double endPos2_x, double endPos2_y, float *collisionPoint, size_t collisionPoint_len) {
    Vector2 startPos1_v;
    startPos1_v.x = (float)startPos1_x;
    startPos1_v.y = (float)startPos1_y;
    Vector2 endPos1_v;
    endPos1_v.x = (float)endPos1_x;
    endPos1_v.y = (float)endPos1_y;
    Vector2 startPos2_v;
    startPos2_v.x = (float)startPos2_x;
    startPos2_v.y = (float)startPos2_y;
    Vector2 endPos2_v;
    endPos2_v.x = (float)endPos2_x;
    endPos2_v.y = (float)endPos2_y;
    (void)collisionPoint_len;
    return CheckCollisionLines(startPos1_v, endPos1_v, startPos2_v, endPos2_v, (Vector2 *)(void *)collisionPoint);
}

void ts_gfx_get_collision_rec(double rec1_x, double rec1_y, double rec1_width, double rec1_height, double rec2_x, double rec2_y, double rec2_width, double rec2_height, double *out, size_t out_len) {
    Rectangle rec1_v;
    rec1_v.x = (float)rec1_x;
    rec1_v.y = (float)rec1_y;
    rec1_v.width = (float)rec1_width;
    rec1_v.height = (float)rec1_height;
    Rectangle rec2_v;
    rec2_v.x = (float)rec2_x;
    rec2_v.y = (float)rec2_y;
    rec2_v.width = (float)rec2_width;
    rec2_v.height = (float)rec2_height;
    Rectangle r = GetCollisionRec(rec1_v, rec2_v);
    tsi_gfx_write_rectangle(out, out_len, r);
}
