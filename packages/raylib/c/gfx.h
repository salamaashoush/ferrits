// Shared declarations for `@ferrits/raylib` C shims over `<ferrits.h>`.
#ifndef TS_GFX_H
#define TS_GFX_H

#include <ferrits.h>
#include "raylib.h"

#if !defined(GRAPHICS_API_OPENGL_33) && !defined(GRAPHICS_API_OPENGL_ES3)
#define GRAPHICS_API_OPENGL_33 1
#endif
#include "rlgl.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

Color tsi_gfx_color(int64_t rgba);
int64_t tsi_gfx_color_out(Color c);
int64_t tsi_gfx_box(const void *v, size_t n);
void tsi_gfx_unbox(int64_t h);
const double *tsi_gfx_window(const double *w, size_t len, size_t n);
double *tsi_gfx_window_mut(double *w, size_t len, size_t n);
ferrits_str tsi_gfx_str(const char *s);
ferrits_str tsi_gfx_str_owned(char *s);
FERRITS_NORETURN void tsi_gfx_fail(const char *what);

AutomationEvent tsi_gfx_read_automation_event(const double *w, size_t w_len);
void tsi_gfx_write_automation_event(double *w, size_t w_len, AutomationEvent v);
BoundingBox tsi_gfx_read_bounding_box(const double *w, size_t w_len);
void tsi_gfx_write_bounding_box(double *w, size_t w_len, BoundingBox v);
Camera3D tsi_gfx_read_camera3_d(const double *w, size_t w_len);
void tsi_gfx_write_camera3_d(double *w, size_t w_len, Camera3D v);
Color tsi_gfx_read_color(const double *w, size_t w_len);
void tsi_gfx_write_color(double *w, size_t w_len, Color v);
MaterialMap tsi_gfx_read_material_map(const double *w, size_t w_len);
void tsi_gfx_write_material_map(double *w, size_t w_len, MaterialMap v);
Matrix tsi_gfx_read_matrix(const double *w, size_t w_len);
void tsi_gfx_write_matrix(double *w, size_t w_len, Matrix v);
NPatchInfo tsi_gfx_read_n_patch_info(const double *w, size_t w_len);
void tsi_gfx_write_n_patch_info(double *w, size_t w_len, NPatchInfo v);
Ray tsi_gfx_read_ray(const double *w, size_t w_len);
void tsi_gfx_write_ray(double *w, size_t w_len, Ray v);
RayCollision tsi_gfx_read_ray_collision(const double *w, size_t w_len);
void tsi_gfx_write_ray_collision(double *w, size_t w_len, RayCollision v);
Rectangle tsi_gfx_read_rectangle(const double *w, size_t w_len);
void tsi_gfx_write_rectangle(double *w, size_t w_len, Rectangle v);
RenderTexture tsi_gfx_read_render_texture(const double *w, size_t w_len);
void tsi_gfx_write_render_texture(double *w, size_t w_len, RenderTexture v);
Texture tsi_gfx_read_texture(const double *w, size_t w_len);
void tsi_gfx_write_texture(double *w, size_t w_len, Texture v);
Vector2 tsi_gfx_read_vector2(const double *w, size_t w_len);
void tsi_gfx_write_vector2(double *w, size_t w_len, Vector2 v);
Vector3 tsi_gfx_read_vector3(const double *w, size_t w_len);
void tsi_gfx_write_vector3(double *w, size_t w_len, Vector3 v);
Vector4 tsi_gfx_read_vector4(const double *w, size_t w_len);
void tsi_gfx_write_vector4(double *w, size_t w_len, Vector4 v);
VrDeviceInfo tsi_gfx_read_vr_device_info(const double *w, size_t w_len);
void tsi_gfx_write_vr_device_info(double *w, size_t w_len, VrDeviceInfo v);
VrStereoConfig tsi_gfx_read_vr_stereo_config(const double *w, size_t w_len);
void tsi_gfx_write_vr_stereo_config(double *w, size_t w_len, VrStereoConfig v);

#endif
