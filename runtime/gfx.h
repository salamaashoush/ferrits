// What the halves of `tsllvm:raylib` share.
//
// The window readers and writers are generated, one pair per value struct;
// everything else here is `runtime/gfx.c`'s and is written by hand.
#ifndef TS_GFX_H
#define TS_GFX_H

#include "rt.h"
#include "text.h"

#include "raylib.h"

// Which profile `rlgl.h` declares against. raylib's own units are
// compiled with this on the command line; the shim is one of this
// project's and is not, so it is said here rather than in
// `crates/tsllvm/src/main.rs`, where it would have to be repeated for the ABI
// check as well as for the build.
#ifndef GRAPHICS_API_OPENGL_33
#define GRAPHICS_API_OPENGL_33 1
#endif
#include "rlgl.h"

#include <stdint.h>

// A `Color` is 0xRRGGBBAA in one `i64`, in both directions. The order is
// picked once here and `lib/@tsllvm/math/colors.ts` writes the same one.
Color tsi_gfx_color(int64_t rgba);
int64_t tsi_gfx_color_out(Color c);

// A struct raylib holds by value but that holds a pointer of its own, kept
// where a pointer can point at it. `RL_MALLOC` rather than `ts_alloc`,
// because raylib's own `Unload*` frees what it holds and the block has to
// outlive the call that made it.
int64_t tsi_gfx_box(const void *v, size_t n);

// The other end. Frees only a pointer `tsi_gfx_box` handed out, so a
// borrowed interior one -- `model.meshes[0]`, `sound.stream` -- survives
// being passed to the `unload` raylib names for its type. That is what
// makes every handle a program can hold safe to unload exactly once.
void tsi_gfx_unbox(int64_t h);

// The `Float64Array` a value struct travels through, checked for length.
const double *tsi_gfx_window(const TsArray *w, int64_t n);
double *tsi_gfx_window_mut(TsArray *w, int64_t n);

// A typed array's payload, for the runs of bytes and floats raylib takes.
void *tsi_gfx_data(TsArray *a);

// raylib's answer as a string. `_owned` frees what it copied, which is what
// a non-const `char *` from raylib means.
TsString *tsi_gfx_str(const char *s);
TsString *tsi_gfx_str_owned(char *s);

// A loader that did not load, named.
[[noreturn]] void tsi_gfx_fail(const char *what);

AutomationEvent tsi_gfx_read_automation_event(const TsArray *w);
void tsi_gfx_write_automation_event(TsArray *w, AutomationEvent v);
BoundingBox tsi_gfx_read_bounding_box(const TsArray *w);
void tsi_gfx_write_bounding_box(TsArray *w, BoundingBox v);
Camera3D tsi_gfx_read_camera3_d(const TsArray *w);
void tsi_gfx_write_camera3_d(TsArray *w, Camera3D v);
Color tsi_gfx_read_color(const TsArray *w);
void tsi_gfx_write_color(TsArray *w, Color v);
MaterialMap tsi_gfx_read_material_map(const TsArray *w);
void tsi_gfx_write_material_map(TsArray *w, MaterialMap v);
Matrix tsi_gfx_read_matrix(const TsArray *w);
void tsi_gfx_write_matrix(TsArray *w, Matrix v);
NPatchInfo tsi_gfx_read_n_patch_info(const TsArray *w);
void tsi_gfx_write_n_patch_info(TsArray *w, NPatchInfo v);
Ray tsi_gfx_read_ray(const TsArray *w);
void tsi_gfx_write_ray(TsArray *w, Ray v);
RayCollision tsi_gfx_read_ray_collision(const TsArray *w);
void tsi_gfx_write_ray_collision(TsArray *w, RayCollision v);
Rectangle tsi_gfx_read_rectangle(const TsArray *w);
void tsi_gfx_write_rectangle(TsArray *w, Rectangle v);
RenderTexture tsi_gfx_read_render_texture(const TsArray *w);
void tsi_gfx_write_render_texture(TsArray *w, RenderTexture v);
Texture tsi_gfx_read_texture(const TsArray *w);
void tsi_gfx_write_texture(TsArray *w, Texture v);
Vector2 tsi_gfx_read_vector2(const TsArray *w);
void tsi_gfx_write_vector2(TsArray *w, Vector2 v);
Vector3 tsi_gfx_read_vector3(const TsArray *w);
void tsi_gfx_write_vector3(TsArray *w, Vector3 v);
Vector4 tsi_gfx_read_vector4(const TsArray *w);
void tsi_gfx_write_vector4(TsArray *w, Vector4 v);
VrDeviceInfo tsi_gfx_read_vr_device_info(const TsArray *w);
void tsi_gfx_write_vr_device_info(TsArray *w, VrDeviceInfo v);
VrStereoConfig tsi_gfx_read_vr_stereo_config(const TsArray *w);
void tsi_gfx_write_vr_stereo_config(TsArray *w, VrStereoConfig v);

#endif
