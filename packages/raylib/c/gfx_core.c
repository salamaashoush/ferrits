// `ferrits:raylib/core`, one wrapper per raylib entry point in it.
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

// The window each value struct travels through, read and written field by
// field rather than memcpy'd: the window is `double` and the struct is a
// mix of `float` and `int`, so the conversion is the point of it.

AutomationEvent tsi_gfx_read_automation_event(const double *w, size_t w_len) {
    const double *d = tsi_gfx_window(w, w_len, 6);
    AutomationEvent v;
    v.frame = (unsigned int)d[0];
    v.type = (unsigned int)d[1];
    v.params[0] = (int)d[2];
    v.params[1] = (int)d[3];
    v.params[2] = (int)d[4];
    v.params[3] = (int)d[5];
    return v;
}

void tsi_gfx_write_automation_event(double *w, size_t w_len, AutomationEvent v) {
    double *d = tsi_gfx_window_mut(w, w_len, 6);
    d[0] = (double)v.frame;
    d[1] = (double)v.type;
    d[2] = (double)v.params[0];
    d[3] = (double)v.params[1];
    d[4] = (double)v.params[2];
    d[5] = (double)v.params[3];
}

BoundingBox tsi_gfx_read_bounding_box(const double *w, size_t w_len) {
    const double *d = tsi_gfx_window(w, w_len, 6);
    BoundingBox v;
    v.min.x = (float)d[0];
    v.min.y = (float)d[1];
    v.min.z = (float)d[2];
    v.max.x = (float)d[3];
    v.max.y = (float)d[4];
    v.max.z = (float)d[5];
    return v;
}

void tsi_gfx_write_bounding_box(double *w, size_t w_len, BoundingBox v) {
    double *d = tsi_gfx_window_mut(w, w_len, 6);
    d[0] = (double)v.min.x;
    d[1] = (double)v.min.y;
    d[2] = (double)v.min.z;
    d[3] = (double)v.max.x;
    d[4] = (double)v.max.y;
    d[5] = (double)v.max.z;
}

Camera3D tsi_gfx_read_camera3_d(const double *w, size_t w_len) {
    const double *d = tsi_gfx_window(w, w_len, 11);
    Camera3D v;
    v.position.x = (float)d[0];
    v.position.y = (float)d[1];
    v.position.z = (float)d[2];
    v.target.x = (float)d[3];
    v.target.y = (float)d[4];
    v.target.z = (float)d[5];
    v.up.x = (float)d[6];
    v.up.y = (float)d[7];
    v.up.z = (float)d[8];
    v.fovy = (float)d[9];
    v.projection = (int)d[10];
    return v;
}

void tsi_gfx_write_camera3_d(double *w, size_t w_len, Camera3D v) {
    double *d = tsi_gfx_window_mut(w, w_len, 11);
    d[0] = (double)v.position.x;
    d[1] = (double)v.position.y;
    d[2] = (double)v.position.z;
    d[3] = (double)v.target.x;
    d[4] = (double)v.target.y;
    d[5] = (double)v.target.z;
    d[6] = (double)v.up.x;
    d[7] = (double)v.up.y;
    d[8] = (double)v.up.z;
    d[9] = (double)v.fovy;
    d[10] = (double)v.projection;
}

Color tsi_gfx_read_color(const double *w, size_t w_len) {
    return tsi_gfx_color((int64_t)*tsi_gfx_window(w, w_len, 1));
}

void tsi_gfx_write_color(double *w, size_t w_len, Color v) {
    *tsi_gfx_window_mut(w, w_len, 1) = (double)tsi_gfx_color_out(v);
}

MaterialMap tsi_gfx_read_material_map(const double *w, size_t w_len) {
    const double *d = tsi_gfx_window(w, w_len, 7);
    MaterialMap v;
    v.texture.id = (unsigned int)d[0];
    v.texture.width = (int)d[1];
    v.texture.height = (int)d[2];
    v.texture.mipmaps = (int)d[3];
    v.texture.format = (int)d[4];
    v.color = tsi_gfx_color((int64_t)d[5]);
    v.value = (float)d[6];
    return v;
}

void tsi_gfx_write_material_map(double *w, size_t w_len, MaterialMap v) {
    double *d = tsi_gfx_window_mut(w, w_len, 7);
    d[0] = (double)v.texture.id;
    d[1] = (double)v.texture.width;
    d[2] = (double)v.texture.height;
    d[3] = (double)v.texture.mipmaps;
    d[4] = (double)v.texture.format;
    d[5] = (double)tsi_gfx_color_out(v.color);
    d[6] = (double)v.value;
}

Matrix tsi_gfx_read_matrix(const double *w, size_t w_len) {
    const double *d = tsi_gfx_window(w, w_len, 16);
    Matrix v;
    v.m0 = (float)d[0];
    v.m4 = (float)d[1];
    v.m8 = (float)d[2];
    v.m12 = (float)d[3];
    v.m1 = (float)d[4];
    v.m5 = (float)d[5];
    v.m9 = (float)d[6];
    v.m13 = (float)d[7];
    v.m2 = (float)d[8];
    v.m6 = (float)d[9];
    v.m10 = (float)d[10];
    v.m14 = (float)d[11];
    v.m3 = (float)d[12];
    v.m7 = (float)d[13];
    v.m11 = (float)d[14];
    v.m15 = (float)d[15];
    return v;
}

void tsi_gfx_write_matrix(double *w, size_t w_len, Matrix v) {
    double *d = tsi_gfx_window_mut(w, w_len, 16);
    d[0] = (double)v.m0;
    d[1] = (double)v.m4;
    d[2] = (double)v.m8;
    d[3] = (double)v.m12;
    d[4] = (double)v.m1;
    d[5] = (double)v.m5;
    d[6] = (double)v.m9;
    d[7] = (double)v.m13;
    d[8] = (double)v.m2;
    d[9] = (double)v.m6;
    d[10] = (double)v.m10;
    d[11] = (double)v.m14;
    d[12] = (double)v.m3;
    d[13] = (double)v.m7;
    d[14] = (double)v.m11;
    d[15] = (double)v.m15;
}

NPatchInfo tsi_gfx_read_n_patch_info(const double *w, size_t w_len) {
    const double *d = tsi_gfx_window(w, w_len, 9);
    NPatchInfo v;
    v.source.x = (float)d[0];
    v.source.y = (float)d[1];
    v.source.width = (float)d[2];
    v.source.height = (float)d[3];
    v.left = (int)d[4];
    v.top = (int)d[5];
    v.right = (int)d[6];
    v.bottom = (int)d[7];
    v.layout = (int)d[8];
    return v;
}

void tsi_gfx_write_n_patch_info(double *w, size_t w_len, NPatchInfo v) {
    double *d = tsi_gfx_window_mut(w, w_len, 9);
    d[0] = (double)v.source.x;
    d[1] = (double)v.source.y;
    d[2] = (double)v.source.width;
    d[3] = (double)v.source.height;
    d[4] = (double)v.left;
    d[5] = (double)v.top;
    d[6] = (double)v.right;
    d[7] = (double)v.bottom;
    d[8] = (double)v.layout;
}

Ray tsi_gfx_read_ray(const double *w, size_t w_len) {
    const double *d = tsi_gfx_window(w, w_len, 6);
    Ray v;
    v.position.x = (float)d[0];
    v.position.y = (float)d[1];
    v.position.z = (float)d[2];
    v.direction.x = (float)d[3];
    v.direction.y = (float)d[4];
    v.direction.z = (float)d[5];
    return v;
}

void tsi_gfx_write_ray(double *w, size_t w_len, Ray v) {
    double *d = tsi_gfx_window_mut(w, w_len, 6);
    d[0] = (double)v.position.x;
    d[1] = (double)v.position.y;
    d[2] = (double)v.position.z;
    d[3] = (double)v.direction.x;
    d[4] = (double)v.direction.y;
    d[5] = (double)v.direction.z;
}

RayCollision tsi_gfx_read_ray_collision(const double *w, size_t w_len) {
    const double *d = tsi_gfx_window(w, w_len, 8);
    RayCollision v;
    v.hit = (bool)d[0];
    v.distance = (float)d[1];
    v.point.x = (float)d[2];
    v.point.y = (float)d[3];
    v.point.z = (float)d[4];
    v.normal.x = (float)d[5];
    v.normal.y = (float)d[6];
    v.normal.z = (float)d[7];
    return v;
}

void tsi_gfx_write_ray_collision(double *w, size_t w_len, RayCollision v) {
    double *d = tsi_gfx_window_mut(w, w_len, 8);
    d[0] = (double)v.hit;
    d[1] = (double)v.distance;
    d[2] = (double)v.point.x;
    d[3] = (double)v.point.y;
    d[4] = (double)v.point.z;
    d[5] = (double)v.normal.x;
    d[6] = (double)v.normal.y;
    d[7] = (double)v.normal.z;
}

Rectangle tsi_gfx_read_rectangle(const double *w, size_t w_len) {
    const double *d = tsi_gfx_window(w, w_len, 4);
    Rectangle v;
    v.x = (float)d[0];
    v.y = (float)d[1];
    v.width = (float)d[2];
    v.height = (float)d[3];
    return v;
}

void tsi_gfx_write_rectangle(double *w, size_t w_len, Rectangle v) {
    double *d = tsi_gfx_window_mut(w, w_len, 4);
    d[0] = (double)v.x;
    d[1] = (double)v.y;
    d[2] = (double)v.width;
    d[3] = (double)v.height;
}

RenderTexture tsi_gfx_read_render_texture(const double *w, size_t w_len) {
    const double *d = tsi_gfx_window(w, w_len, 11);
    RenderTexture v;
    v.id = (unsigned int)d[0];
    v.texture.id = (unsigned int)d[1];
    v.texture.width = (int)d[2];
    v.texture.height = (int)d[3];
    v.texture.mipmaps = (int)d[4];
    v.texture.format = (int)d[5];
    v.depth.id = (unsigned int)d[6];
    v.depth.width = (int)d[7];
    v.depth.height = (int)d[8];
    v.depth.mipmaps = (int)d[9];
    v.depth.format = (int)d[10];
    return v;
}

void tsi_gfx_write_render_texture(double *w, size_t w_len, RenderTexture v) {
    double *d = tsi_gfx_window_mut(w, w_len, 11);
    d[0] = (double)v.id;
    d[1] = (double)v.texture.id;
    d[2] = (double)v.texture.width;
    d[3] = (double)v.texture.height;
    d[4] = (double)v.texture.mipmaps;
    d[5] = (double)v.texture.format;
    d[6] = (double)v.depth.id;
    d[7] = (double)v.depth.width;
    d[8] = (double)v.depth.height;
    d[9] = (double)v.depth.mipmaps;
    d[10] = (double)v.depth.format;
}

Texture tsi_gfx_read_texture(const double *w, size_t w_len) {
    const double *d = tsi_gfx_window(w, w_len, 5);
    Texture v;
    v.id = (unsigned int)d[0];
    v.width = (int)d[1];
    v.height = (int)d[2];
    v.mipmaps = (int)d[3];
    v.format = (int)d[4];
    return v;
}

void tsi_gfx_write_texture(double *w, size_t w_len, Texture v) {
    double *d = tsi_gfx_window_mut(w, w_len, 5);
    d[0] = (double)v.id;
    d[1] = (double)v.width;
    d[2] = (double)v.height;
    d[3] = (double)v.mipmaps;
    d[4] = (double)v.format;
}

Vector2 tsi_gfx_read_vector2(const double *w, size_t w_len) {
    const double *d = tsi_gfx_window(w, w_len, 2);
    Vector2 v;
    v.x = (float)d[0];
    v.y = (float)d[1];
    return v;
}

void tsi_gfx_write_vector2(double *w, size_t w_len, Vector2 v) {
    double *d = tsi_gfx_window_mut(w, w_len, 2);
    d[0] = (double)v.x;
    d[1] = (double)v.y;
}

Vector3 tsi_gfx_read_vector3(const double *w, size_t w_len) {
    const double *d = tsi_gfx_window(w, w_len, 3);
    Vector3 v;
    v.x = (float)d[0];
    v.y = (float)d[1];
    v.z = (float)d[2];
    return v;
}

void tsi_gfx_write_vector3(double *w, size_t w_len, Vector3 v) {
    double *d = tsi_gfx_window_mut(w, w_len, 3);
    d[0] = (double)v.x;
    d[1] = (double)v.y;
    d[2] = (double)v.z;
}

Vector4 tsi_gfx_read_vector4(const double *w, size_t w_len) {
    const double *d = tsi_gfx_window(w, w_len, 4);
    Vector4 v;
    v.x = (float)d[0];
    v.y = (float)d[1];
    v.z = (float)d[2];
    v.w = (float)d[3];
    return v;
}

void tsi_gfx_write_vector4(double *w, size_t w_len, Vector4 v) {
    double *d = tsi_gfx_window_mut(w, w_len, 4);
    d[0] = (double)v.x;
    d[1] = (double)v.y;
    d[2] = (double)v.z;
    d[3] = (double)v.w;
}

VrDeviceInfo tsi_gfx_read_vr_device_info(const double *w, size_t w_len) {
    const double *d = tsi_gfx_window(w, w_len, 15);
    VrDeviceInfo v;
    v.hResolution = (int)d[0];
    v.vResolution = (int)d[1];
    v.hScreenSize = (float)d[2];
    v.vScreenSize = (float)d[3];
    v.eyeToScreenDistance = (float)d[4];
    v.lensSeparationDistance = (float)d[5];
    v.interpupillaryDistance = (float)d[6];
    v.lensDistortionValues[0] = (float)d[7];
    v.lensDistortionValues[1] = (float)d[8];
    v.lensDistortionValues[2] = (float)d[9];
    v.lensDistortionValues[3] = (float)d[10];
    v.chromaAbCorrection[0] = (float)d[11];
    v.chromaAbCorrection[1] = (float)d[12];
    v.chromaAbCorrection[2] = (float)d[13];
    v.chromaAbCorrection[3] = (float)d[14];
    return v;
}

void tsi_gfx_write_vr_device_info(double *w, size_t w_len, VrDeviceInfo v) {
    double *d = tsi_gfx_window_mut(w, w_len, 15);
    d[0] = (double)v.hResolution;
    d[1] = (double)v.vResolution;
    d[2] = (double)v.hScreenSize;
    d[3] = (double)v.vScreenSize;
    d[4] = (double)v.eyeToScreenDistance;
    d[5] = (double)v.lensSeparationDistance;
    d[6] = (double)v.interpupillaryDistance;
    d[7] = (double)v.lensDistortionValues[0];
    d[8] = (double)v.lensDistortionValues[1];
    d[9] = (double)v.lensDistortionValues[2];
    d[10] = (double)v.lensDistortionValues[3];
    d[11] = (double)v.chromaAbCorrection[0];
    d[12] = (double)v.chromaAbCorrection[1];
    d[13] = (double)v.chromaAbCorrection[2];
    d[14] = (double)v.chromaAbCorrection[3];
}

VrStereoConfig tsi_gfx_read_vr_stereo_config(const double *w, size_t w_len) {
    const double *d = tsi_gfx_window(w, w_len, 76);
    VrStereoConfig v;
    v.projection[0].m0 = (float)d[0];
    v.projection[0].m4 = (float)d[1];
    v.projection[0].m8 = (float)d[2];
    v.projection[0].m12 = (float)d[3];
    v.projection[0].m1 = (float)d[4];
    v.projection[0].m5 = (float)d[5];
    v.projection[0].m9 = (float)d[6];
    v.projection[0].m13 = (float)d[7];
    v.projection[0].m2 = (float)d[8];
    v.projection[0].m6 = (float)d[9];
    v.projection[0].m10 = (float)d[10];
    v.projection[0].m14 = (float)d[11];
    v.projection[0].m3 = (float)d[12];
    v.projection[0].m7 = (float)d[13];
    v.projection[0].m11 = (float)d[14];
    v.projection[0].m15 = (float)d[15];
    v.projection[1].m0 = (float)d[16];
    v.projection[1].m4 = (float)d[17];
    v.projection[1].m8 = (float)d[18];
    v.projection[1].m12 = (float)d[19];
    v.projection[1].m1 = (float)d[20];
    v.projection[1].m5 = (float)d[21];
    v.projection[1].m9 = (float)d[22];
    v.projection[1].m13 = (float)d[23];
    v.projection[1].m2 = (float)d[24];
    v.projection[1].m6 = (float)d[25];
    v.projection[1].m10 = (float)d[26];
    v.projection[1].m14 = (float)d[27];
    v.projection[1].m3 = (float)d[28];
    v.projection[1].m7 = (float)d[29];
    v.projection[1].m11 = (float)d[30];
    v.projection[1].m15 = (float)d[31];
    v.viewOffset[0].m0 = (float)d[32];
    v.viewOffset[0].m4 = (float)d[33];
    v.viewOffset[0].m8 = (float)d[34];
    v.viewOffset[0].m12 = (float)d[35];
    v.viewOffset[0].m1 = (float)d[36];
    v.viewOffset[0].m5 = (float)d[37];
    v.viewOffset[0].m9 = (float)d[38];
    v.viewOffset[0].m13 = (float)d[39];
    v.viewOffset[0].m2 = (float)d[40];
    v.viewOffset[0].m6 = (float)d[41];
    v.viewOffset[0].m10 = (float)d[42];
    v.viewOffset[0].m14 = (float)d[43];
    v.viewOffset[0].m3 = (float)d[44];
    v.viewOffset[0].m7 = (float)d[45];
    v.viewOffset[0].m11 = (float)d[46];
    v.viewOffset[0].m15 = (float)d[47];
    v.viewOffset[1].m0 = (float)d[48];
    v.viewOffset[1].m4 = (float)d[49];
    v.viewOffset[1].m8 = (float)d[50];
    v.viewOffset[1].m12 = (float)d[51];
    v.viewOffset[1].m1 = (float)d[52];
    v.viewOffset[1].m5 = (float)d[53];
    v.viewOffset[1].m9 = (float)d[54];
    v.viewOffset[1].m13 = (float)d[55];
    v.viewOffset[1].m2 = (float)d[56];
    v.viewOffset[1].m6 = (float)d[57];
    v.viewOffset[1].m10 = (float)d[58];
    v.viewOffset[1].m14 = (float)d[59];
    v.viewOffset[1].m3 = (float)d[60];
    v.viewOffset[1].m7 = (float)d[61];
    v.viewOffset[1].m11 = (float)d[62];
    v.viewOffset[1].m15 = (float)d[63];
    v.leftLensCenter[0] = (float)d[64];
    v.leftLensCenter[1] = (float)d[65];
    v.rightLensCenter[0] = (float)d[66];
    v.rightLensCenter[1] = (float)d[67];
    v.leftScreenCenter[0] = (float)d[68];
    v.leftScreenCenter[1] = (float)d[69];
    v.rightScreenCenter[0] = (float)d[70];
    v.rightScreenCenter[1] = (float)d[71];
    v.scale[0] = (float)d[72];
    v.scale[1] = (float)d[73];
    v.scaleIn[0] = (float)d[74];
    v.scaleIn[1] = (float)d[75];
    return v;
}

void tsi_gfx_write_vr_stereo_config(double *w, size_t w_len, VrStereoConfig v) {
    double *d = tsi_gfx_window_mut(w, w_len, 76);
    d[0] = (double)v.projection[0].m0;
    d[1] = (double)v.projection[0].m4;
    d[2] = (double)v.projection[0].m8;
    d[3] = (double)v.projection[0].m12;
    d[4] = (double)v.projection[0].m1;
    d[5] = (double)v.projection[0].m5;
    d[6] = (double)v.projection[0].m9;
    d[7] = (double)v.projection[0].m13;
    d[8] = (double)v.projection[0].m2;
    d[9] = (double)v.projection[0].m6;
    d[10] = (double)v.projection[0].m10;
    d[11] = (double)v.projection[0].m14;
    d[12] = (double)v.projection[0].m3;
    d[13] = (double)v.projection[0].m7;
    d[14] = (double)v.projection[0].m11;
    d[15] = (double)v.projection[0].m15;
    d[16] = (double)v.projection[1].m0;
    d[17] = (double)v.projection[1].m4;
    d[18] = (double)v.projection[1].m8;
    d[19] = (double)v.projection[1].m12;
    d[20] = (double)v.projection[1].m1;
    d[21] = (double)v.projection[1].m5;
    d[22] = (double)v.projection[1].m9;
    d[23] = (double)v.projection[1].m13;
    d[24] = (double)v.projection[1].m2;
    d[25] = (double)v.projection[1].m6;
    d[26] = (double)v.projection[1].m10;
    d[27] = (double)v.projection[1].m14;
    d[28] = (double)v.projection[1].m3;
    d[29] = (double)v.projection[1].m7;
    d[30] = (double)v.projection[1].m11;
    d[31] = (double)v.projection[1].m15;
    d[32] = (double)v.viewOffset[0].m0;
    d[33] = (double)v.viewOffset[0].m4;
    d[34] = (double)v.viewOffset[0].m8;
    d[35] = (double)v.viewOffset[0].m12;
    d[36] = (double)v.viewOffset[0].m1;
    d[37] = (double)v.viewOffset[0].m5;
    d[38] = (double)v.viewOffset[0].m9;
    d[39] = (double)v.viewOffset[0].m13;
    d[40] = (double)v.viewOffset[0].m2;
    d[41] = (double)v.viewOffset[0].m6;
    d[42] = (double)v.viewOffset[0].m10;
    d[43] = (double)v.viewOffset[0].m14;
    d[44] = (double)v.viewOffset[0].m3;
    d[45] = (double)v.viewOffset[0].m7;
    d[46] = (double)v.viewOffset[0].m11;
    d[47] = (double)v.viewOffset[0].m15;
    d[48] = (double)v.viewOffset[1].m0;
    d[49] = (double)v.viewOffset[1].m4;
    d[50] = (double)v.viewOffset[1].m8;
    d[51] = (double)v.viewOffset[1].m12;
    d[52] = (double)v.viewOffset[1].m1;
    d[53] = (double)v.viewOffset[1].m5;
    d[54] = (double)v.viewOffset[1].m9;
    d[55] = (double)v.viewOffset[1].m13;
    d[56] = (double)v.viewOffset[1].m2;
    d[57] = (double)v.viewOffset[1].m6;
    d[58] = (double)v.viewOffset[1].m10;
    d[59] = (double)v.viewOffset[1].m14;
    d[60] = (double)v.viewOffset[1].m3;
    d[61] = (double)v.viewOffset[1].m7;
    d[62] = (double)v.viewOffset[1].m11;
    d[63] = (double)v.viewOffset[1].m15;
    d[64] = (double)v.leftLensCenter[0];
    d[65] = (double)v.leftLensCenter[1];
    d[66] = (double)v.rightLensCenter[0];
    d[67] = (double)v.rightLensCenter[1];
    d[68] = (double)v.leftScreenCenter[0];
    d[69] = (double)v.leftScreenCenter[1];
    d[70] = (double)v.rightScreenCenter[0];
    d[71] = (double)v.rightScreenCenter[1];
    d[72] = (double)v.scale[0];
    d[73] = (double)v.scale[1];
    d[74] = (double)v.scaleIn[0];
    d[75] = (double)v.scaleIn[1];
}

bool ts_gfx_window_should_close(void) {
    return WindowShouldClose();
}

bool ts_gfx_is_window_ready(void) {
    return IsWindowReady();
}

bool ts_gfx_is_window_fullscreen(void) {
    return IsWindowFullscreen();
}

bool ts_gfx_is_window_hidden(void) {
    return IsWindowHidden();
}

bool ts_gfx_is_window_minimized(void) {
    return IsWindowMinimized();
}

bool ts_gfx_is_window_maximized(void) {
    return IsWindowMaximized();
}

bool ts_gfx_is_window_focused(void) {
    return IsWindowFocused();
}

bool ts_gfx_is_window_resized(void) {
    return IsWindowResized();
}

bool ts_gfx_is_window_state(int64_t flag) {
    return IsWindowState((unsigned int)(flag));
}

void ts_gfx_set_window_state(int64_t flags) {
    SetWindowState((unsigned int)(flags));
}

void ts_gfx_clear_window_state(int64_t flags) {
    ClearWindowState((unsigned int)(flags));
}

void ts_gfx_toggle_fullscreen(void) {
    ToggleFullscreen();
}

void ts_gfx_toggle_borderless_windowed(void) {
    ToggleBorderlessWindowed();
}

void ts_gfx_maximize_window(void) {
    MaximizeWindow();
}

void ts_gfx_minimize_window(void) {
    MinimizeWindow();
}

void ts_gfx_restore_window(void) {
    RestoreWindow();
}

void ts_gfx_set_window_icon(int64_t image) {
    SetWindowIcon(*(Image *)(intptr_t)image);
}

void ts_gfx_set_window_icons(int64_t images, int64_t count) {
    SetWindowIcons((Image *)(intptr_t)images, (int)(count));
}

void ts_gfx_set_window_title(const char *title) {
    SetWindowTitle(title);
}

void ts_gfx_set_window_position(int64_t x, int64_t y) {
    SetWindowPosition((int)(x), (int)(y));
}

void ts_gfx_set_window_monitor(int64_t monitor) {
    SetWindowMonitor((int)(monitor));
}

void ts_gfx_set_window_min_size(int64_t width, int64_t height) {
    SetWindowMinSize((int)(width), (int)(height));
}

void ts_gfx_set_window_max_size(int64_t width, int64_t height) {
    SetWindowMaxSize((int)(width), (int)(height));
}

void ts_gfx_set_window_size(int64_t width, int64_t height) {
    SetWindowSize((int)(width), (int)(height));
}

void ts_gfx_set_window_opacity(double opacity) {
    SetWindowOpacity((float)opacity);
}

void ts_gfx_set_window_focused(void) {
    SetWindowFocused();
}

int64_t ts_gfx_get_screen_width(void) {
    return (int64_t)(GetScreenWidth());
}

int64_t ts_gfx_get_screen_height(void) {
    return (int64_t)(GetScreenHeight());
}

int64_t ts_gfx_get_render_width(void) {
    return (int64_t)(GetRenderWidth());
}

int64_t ts_gfx_get_render_height(void) {
    return (int64_t)(GetRenderHeight());
}

int64_t ts_gfx_get_monitor_count(void) {
    return (int64_t)(GetMonitorCount());
}

int64_t ts_gfx_get_current_monitor(void) {
    return (int64_t)(GetCurrentMonitor());
}

void ts_gfx_get_monitor_position(int64_t monitor, double *out, size_t out_len) {
    Vector2 r = GetMonitorPosition((int)(monitor));
    tsi_gfx_write_vector2(out, out_len, r);
}

int64_t ts_gfx_get_monitor_width(int64_t monitor) {
    return (int64_t)(GetMonitorWidth((int)(monitor)));
}

int64_t ts_gfx_get_monitor_height(int64_t monitor) {
    return (int64_t)(GetMonitorHeight((int)(monitor)));
}

int64_t ts_gfx_get_monitor_physical_width(int64_t monitor) {
    return (int64_t)(GetMonitorPhysicalWidth((int)(monitor)));
}

int64_t ts_gfx_get_monitor_physical_height(int64_t monitor) {
    return (int64_t)(GetMonitorPhysicalHeight((int)(monitor)));
}

int64_t ts_gfx_get_monitor_refresh_rate(int64_t monitor) {
    return (int64_t)(GetMonitorRefreshRate((int)(monitor)));
}

void ts_gfx_get_window_position(double *out, size_t out_len) {
    Vector2 r = GetWindowPosition();
    tsi_gfx_write_vector2(out, out_len, r);
}

void ts_gfx_get_window_scale_dpi(double *out, size_t out_len) {
    Vector2 r = GetWindowScaleDPI();
    tsi_gfx_write_vector2(out, out_len, r);
}

ferrits_str ts_gfx_get_monitor_name(int64_t monitor) {
    return tsi_gfx_str(GetMonitorName((int)(monitor)));
}

void ts_gfx_set_clipboard_text(const char *text) {
    SetClipboardText(text);
}

ferrits_str ts_gfx_get_clipboard_text(void) {
    return tsi_gfx_str(GetClipboardText());
}

int64_t ts_gfx_get_clipboard_image(void) {
    Image r = GetClipboardImage();
    return tsi_gfx_box(&r, sizeof r);
}

void ts_gfx_enable_event_waiting(void) {
    EnableEventWaiting();
}

void ts_gfx_disable_event_waiting(void) {
    DisableEventWaiting();
}

void ts_gfx_show_cursor(void) {
    ShowCursor();
}

void ts_gfx_hide_cursor(void) {
    HideCursor();
}

bool ts_gfx_is_cursor_hidden(void) {
    return IsCursorHidden();
}

void ts_gfx_enable_cursor(void) {
    EnableCursor();
}

void ts_gfx_disable_cursor(void) {
    DisableCursor();
}

bool ts_gfx_is_cursor_on_screen(void) {
    return IsCursorOnScreen();
}

void ts_gfx_clear_background(int64_t color) {
    ClearBackground(tsi_gfx_color(color));
}

void ts_gfx_begin_drawing(void) {
    BeginDrawing();
}

void ts_gfx_end_drawing(void) {
    EndDrawing();
}

void ts_gfx_begin_mode2_d(double camera_offset_x, double camera_offset_y, double camera_target_x, double camera_target_y, double camera_rotation, double camera_zoom) {
    Camera2D camera_v;
    camera_v.offset.x = (float)camera_offset_x;
    camera_v.offset.y = (float)camera_offset_y;
    camera_v.target.x = (float)camera_target_x;
    camera_v.target.y = (float)camera_target_y;
    camera_v.rotation = (float)camera_rotation;
    camera_v.zoom = (float)camera_zoom;
    BeginMode2D(camera_v);
}

void ts_gfx_end_mode2_d(void) {
    EndMode2D();
}

void ts_gfx_begin_mode3_d(double *camera, size_t camera_len) {
    Camera3D camera_v = tsi_gfx_read_camera3_d(camera, camera_len);
    BeginMode3D(camera_v);
}

void ts_gfx_end_mode3_d(void) {
    EndMode3D();
}

void ts_gfx_begin_texture_mode(double *target, size_t target_len) {
    RenderTexture target_v = tsi_gfx_read_render_texture(target, target_len);
    BeginTextureMode(target_v);
}

void ts_gfx_end_texture_mode(void) {
    EndTextureMode();
}

void ts_gfx_begin_shader_mode(int64_t shader) {
    BeginShaderMode(*(Shader *)(intptr_t)shader);
}

void ts_gfx_end_shader_mode(void) {
    EndShaderMode();
}

void ts_gfx_begin_blend_mode(int64_t mode) {
    BeginBlendMode((int)(mode));
}

void ts_gfx_end_blend_mode(void) {
    EndBlendMode();
}

void ts_gfx_begin_scissor_mode(int64_t x, int64_t y, int64_t width, int64_t height) {
    BeginScissorMode((int)(x), (int)(y), (int)(width), (int)(height));
}

void ts_gfx_end_scissor_mode(void) {
    EndScissorMode();
}

void ts_gfx_begin_vr_stereo_mode(double *config, size_t config_len) {
    VrStereoConfig config_v = tsi_gfx_read_vr_stereo_config(config, config_len);
    BeginVrStereoMode(config_v);
}

void ts_gfx_end_vr_stereo_mode(void) {
    EndVrStereoMode();
}

void ts_gfx_load_vr_stereo_config(double *device, size_t device_len, double *out, size_t out_len) {
    VrDeviceInfo device_v = tsi_gfx_read_vr_device_info(device, device_len);
    VrStereoConfig r = LoadVrStereoConfig(device_v);
    tsi_gfx_write_vr_stereo_config(out, out_len, r);
}

void ts_gfx_unload_vr_stereo_config(double *config, size_t config_len) {
    VrStereoConfig config_v = tsi_gfx_read_vr_stereo_config(config, config_len);
    UnloadVrStereoConfig(config_v);
}

int64_t ts_gfx_load_shader(const char *vsFileName, const char *fsFileName) {
    Shader r = LoadShader(vsFileName, fsFileName);
    if (r.id == 0) tsi_gfx_fail("LoadShader");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_shader_from_memory(const char *vsCode, const char *fsCode) {
    Shader r = LoadShaderFromMemory(vsCode, fsCode);
    if (r.id == 0) tsi_gfx_fail("LoadShaderFromMemory");
    return tsi_gfx_box(&r, sizeof r);
}

bool ts_gfx_is_shader_valid(int64_t shader) {
    return IsShaderValid(*(Shader *)(intptr_t)shader);
}

int64_t ts_gfx_get_shader_location(int64_t shader, const char *uniformName) {
    return (int64_t)(GetShaderLocation(*(Shader *)(intptr_t)shader, uniformName));
}

int64_t ts_gfx_get_shader_location_attrib(int64_t shader, const char *attribName) {
    return (int64_t)(GetShaderLocationAttrib(*(Shader *)(intptr_t)shader, attribName));
}

void ts_gfx_set_shader_value(int64_t shader, int64_t locIndex, uint8_t *value, size_t value_len, int64_t uniformType) {
    (void)value_len;
    SetShaderValue(*(Shader *)(intptr_t)shader, (int)(locIndex), (unsigned char *)(void *)value, (int)(uniformType));
}

void ts_gfx_set_shader_value_v(int64_t shader, int64_t locIndex, uint8_t *value, size_t value_len, int64_t uniformType, int64_t count) {
    (void)value_len;
    SetShaderValueV(*(Shader *)(intptr_t)shader, (int)(locIndex), (unsigned char *)(void *)value, (int)(uniformType), (int)(count));
}

void ts_gfx_set_shader_value_matrix(int64_t shader, int64_t locIndex, double *mat, size_t mat_len) {
    Matrix mat_v = tsi_gfx_read_matrix(mat, mat_len);
    SetShaderValueMatrix(*(Shader *)(intptr_t)shader, (int)(locIndex), mat_v);
}

void ts_gfx_set_shader_value_texture(int64_t shader, int64_t locIndex, int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format) {
    Texture texture_v;
    texture_v.id = (unsigned int)texture_id;
    texture_v.width = (int)texture_width;
    texture_v.height = (int)texture_height;
    texture_v.mipmaps = (int)texture_mipmaps;
    texture_v.format = (int)texture_format;
    SetShaderValueTexture(*(Shader *)(intptr_t)shader, (int)(locIndex), texture_v);
}

void ts_gfx_unload_shader(int64_t shader) {
    UnloadShader(*(Shader *)(intptr_t)shader);
    tsi_gfx_unbox(shader);
}

void ts_gfx_get_screen_to_world_ray(double position_x, double position_y, double *camera, size_t camera_len, double *out, size_t out_len) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    Camera3D camera_v = tsi_gfx_read_camera3_d(camera, camera_len);
    Ray r = GetScreenToWorldRay(position_v, camera_v);
    tsi_gfx_write_ray(out, out_len, r);
}

void ts_gfx_get_screen_to_world_ray_ex(double position_x, double position_y, double *camera, size_t camera_len, int64_t width, int64_t height, double *out, size_t out_len) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    Camera3D camera_v = tsi_gfx_read_camera3_d(camera, camera_len);
    Ray r = GetScreenToWorldRayEx(position_v, camera_v, (int)(width), (int)(height));
    tsi_gfx_write_ray(out, out_len, r);
}

void ts_gfx_get_world_to_screen(double position_x, double position_y, double position_z, double *camera, size_t camera_len, double *out, size_t out_len) {
    Vector3 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    position_v.z = (float)position_z;
    Camera3D camera_v = tsi_gfx_read_camera3_d(camera, camera_len);
    Vector2 r = GetWorldToScreen(position_v, camera_v);
    tsi_gfx_write_vector2(out, out_len, r);
}

void ts_gfx_get_world_to_screen_ex(double position_x, double position_y, double position_z, double *camera, size_t camera_len, int64_t width, int64_t height, double *out, size_t out_len) {
    Vector3 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    position_v.z = (float)position_z;
    Camera3D camera_v = tsi_gfx_read_camera3_d(camera, camera_len);
    Vector2 r = GetWorldToScreenEx(position_v, camera_v, (int)(width), (int)(height));
    tsi_gfx_write_vector2(out, out_len, r);
}

void ts_gfx_get_world_to_screen2_d(double position_x, double position_y, double camera_offset_x, double camera_offset_y, double camera_target_x, double camera_target_y, double camera_rotation, double camera_zoom, double *out, size_t out_len) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    Camera2D camera_v;
    camera_v.offset.x = (float)camera_offset_x;
    camera_v.offset.y = (float)camera_offset_y;
    camera_v.target.x = (float)camera_target_x;
    camera_v.target.y = (float)camera_target_y;
    camera_v.rotation = (float)camera_rotation;
    camera_v.zoom = (float)camera_zoom;
    Vector2 r = GetWorldToScreen2D(position_v, camera_v);
    tsi_gfx_write_vector2(out, out_len, r);
}

void ts_gfx_get_screen_to_world2_d(double position_x, double position_y, double camera_offset_x, double camera_offset_y, double camera_target_x, double camera_target_y, double camera_rotation, double camera_zoom, double *out, size_t out_len) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    Camera2D camera_v;
    camera_v.offset.x = (float)camera_offset_x;
    camera_v.offset.y = (float)camera_offset_y;
    camera_v.target.x = (float)camera_target_x;
    camera_v.target.y = (float)camera_target_y;
    camera_v.rotation = (float)camera_rotation;
    camera_v.zoom = (float)camera_zoom;
    Vector2 r = GetScreenToWorld2D(position_v, camera_v);
    tsi_gfx_write_vector2(out, out_len, r);
}

void ts_gfx_get_camera_matrix(double *camera, size_t camera_len, double *out, size_t out_len) {
    Camera3D camera_v = tsi_gfx_read_camera3_d(camera, camera_len);
    Matrix r = GetCameraMatrix(camera_v);
    tsi_gfx_write_matrix(out, out_len, r);
}

void ts_gfx_get_camera_matrix2_d(double camera_offset_x, double camera_offset_y, double camera_target_x, double camera_target_y, double camera_rotation, double camera_zoom, double *out, size_t out_len) {
    Camera2D camera_v;
    camera_v.offset.x = (float)camera_offset_x;
    camera_v.offset.y = (float)camera_offset_y;
    camera_v.target.x = (float)camera_target_x;
    camera_v.target.y = (float)camera_target_y;
    camera_v.rotation = (float)camera_rotation;
    camera_v.zoom = (float)camera_zoom;
    Matrix r = GetCameraMatrix2D(camera_v);
    tsi_gfx_write_matrix(out, out_len, r);
}

void ts_gfx_set_target_fps(int64_t fps) {
    SetTargetFPS((int)(fps));
}

double ts_gfx_get_frame_time(void) {
    return (double)(GetFrameTime());
}

double ts_gfx_get_time(void) {
    return (double)(GetTime());
}

int64_t ts_gfx_get_fps(void) {
    return (int64_t)(GetFPS());
}

void ts_gfx_swap_screen_buffer(void) {
    SwapScreenBuffer();
}

void ts_gfx_poll_input_events(void) {
    PollInputEvents();
}

void ts_gfx_wait_time(double seconds) {
    WaitTime((double)seconds);
}

void ts_gfx_set_random_seed(int64_t seed) {
    SetRandomSeed((unsigned int)(seed));
}

int64_t ts_gfx_get_random_value(int64_t min, int64_t max) {
    return (int64_t)(GetRandomValue((int)(min), (int)(max)));
}

void ts_gfx_unload_random_sequence(int32_t *sequence, size_t sequence_len) {
    (void)sequence_len;
    UnloadRandomSequence((int *)(void *)sequence);
}

void ts_gfx_take_screenshot(const char *fileName) {
    TakeScreenshot(fileName);
}

void ts_gfx_set_config_flags(int64_t flags) {
    SetConfigFlags((unsigned int)(flags));
}

void ts_gfx_open_url(const char *url) {
    OpenURL(url);
}

void ts_gfx_set_trace_log_level(int64_t logLevel) {
    SetTraceLogLevel((int)(logLevel));
}

void ts_gfx_unload_file_data(uint8_t *data, size_t data_len) {
    (void)data_len;
    UnloadFileData((unsigned char *)(void *)data);
}

bool ts_gfx_save_file_data(const char *fileName, uint8_t *data, size_t data_len, int64_t dataSize) {
    (void)data_len;
    return SaveFileData(fileName, (unsigned char *)(void *)data, (int)(dataSize));
}

bool ts_gfx_export_data_as_code(uint8_t *data, size_t data_len, int64_t dataSize, const char *fileName) {
    (void)data_len;
    return ExportDataAsCode((unsigned char *)(void *)data, (int)(dataSize), fileName);
}

ferrits_str ts_gfx_load_file_text(const char *fileName) {
    return tsi_gfx_str_owned(LoadFileText(fileName));
}

bool ts_gfx_save_file_text(const char *fileName, const char *text) {
    return SaveFileText(fileName, text);
}

int64_t ts_gfx_file_rename(const char *fileName, const char *fileRename) {
    return (int64_t)(FileRename(fileName, fileRename));
}

int64_t ts_gfx_file_remove(const char *fileName) {
    return (int64_t)(FileRemove(fileName));
}

int64_t ts_gfx_file_copy(const char *srcPath, const char *dstPath) {
    return (int64_t)(FileCopy(srcPath, dstPath));
}

int64_t ts_gfx_file_move(const char *srcPath, const char *dstPath) {
    return (int64_t)(FileMove(srcPath, dstPath));
}

int64_t ts_gfx_file_text_replace(const char *fileName, const char *search, const char *replacement) {
    return (int64_t)(FileTextReplace(fileName, search, replacement));
}

int64_t ts_gfx_file_text_find_index(const char *fileName, const char *search) {
    return (int64_t)(FileTextFindIndex(fileName, search));
}

bool ts_gfx_file_exists(const char *fileName) {
    return FileExists(fileName);
}

bool ts_gfx_directory_exists(const char *dirPath) {
    return DirectoryExists(dirPath);
}

bool ts_gfx_is_file_extension(const char *fileName, const char *ext) {
    return IsFileExtension(fileName, ext);
}

bool ts_gfx_is_file_hidden(const char *filePath) {
    return IsFileHidden(filePath);
}

int64_t ts_gfx_get_file_length(const char *fileName) {
    return (int64_t)(GetFileLength(fileName));
}

int64_t ts_gfx_get_file_mod_time(const char *fileName) {
    return (int64_t)(GetFileModTime(fileName));
}

ferrits_str ts_gfx_get_file_extension(const char *fileName) {
    return tsi_gfx_str(GetFileExtension(fileName));
}

ferrits_str ts_gfx_get_file_name(const char *filePath) {
    return tsi_gfx_str(GetFileName(filePath));
}

ferrits_str ts_gfx_get_file_name_without_ext(const char *filePath) {
    return tsi_gfx_str(GetFileNameWithoutExt(filePath));
}

ferrits_str ts_gfx_get_directory_path(const char *filePath) {
    return tsi_gfx_str(GetDirectoryPath(filePath));
}

ferrits_str ts_gfx_get_prev_directory_path(const char *dirPath) {
    return tsi_gfx_str(GetPrevDirectoryPath(dirPath));
}

ferrits_str ts_gfx_get_working_directory(void) {
    return tsi_gfx_str(GetWorkingDirectory());
}

ferrits_str ts_gfx_get_application_directory(void) {
    return tsi_gfx_str(GetApplicationDirectory());
}

int64_t ts_gfx_make_directory(const char *dirPath) {
    return (int64_t)(MakeDirectory(dirPath));
}

int64_t ts_gfx_change_directory(const char *dirPath) {
    return (int64_t)(ChangeDirectory(dirPath));
}

bool ts_gfx_is_path_file(const char *path) {
    return IsPathFile(path);
}

bool ts_gfx_is_path_directory(const char *path) {
    return IsPathDirectory(path);
}

bool ts_gfx_is_path_absolute(const char *path) {
    return IsPathAbsolute(path);
}

bool ts_gfx_is_file_name_valid(const char *fileName) {
    return IsFileNameValid(fileName);
}

bool ts_gfx_is_file_dropped(void) {
    return IsFileDropped();
}

int64_t ts_gfx_get_directory_file_count(const char *dirPath) {
    return (int64_t)(GetDirectoryFileCount(dirPath));
}

int64_t ts_gfx_get_directory_file_count_ex(const char *basePath, const char *filter, bool scanSubdirs) {
    return (int64_t)(GetDirectoryFileCountEx(basePath, filter, scanSubdirs));
}

ferrits_str ts_gfx_encode_data_base64(uint8_t *data, size_t data_len, int64_t dataSize, int32_t *outputSize, size_t outputSize_len) {
    (void)data_len;
    (void)outputSize_len;
    return tsi_gfx_str_owned(EncodeDataBase64((unsigned char *)(void *)data, (int)(dataSize), (int *)(void *)outputSize));
}

int64_t ts_gfx_compute_crc32(uint8_t *data, size_t data_len, int64_t dataSize) {
    (void)data_len;
    return (int64_t)(ComputeCRC32((unsigned char *)(void *)data, (int)(dataSize)));
}

int64_t ts_gfx_load_automation_event_list(const char *fileName) {
    AutomationEventList r = LoadAutomationEventList(fileName);
    return tsi_gfx_box(&r, sizeof r);
}

void ts_gfx_unload_automation_event_list(int64_t list) {
    UnloadAutomationEventList(*(AutomationEventList *)(intptr_t)list);
    tsi_gfx_unbox(list);
}

bool ts_gfx_export_automation_event_list(int64_t list, const char *fileName) {
    return ExportAutomationEventList(*(AutomationEventList *)(intptr_t)list, fileName);
}

void ts_gfx_set_automation_event_list(int64_t list) {
    SetAutomationEventList((AutomationEventList *)(intptr_t)list);
}

void ts_gfx_set_automation_event_base_frame(int64_t frame) {
    SetAutomationEventBaseFrame((int)(frame));
}

void ts_gfx_start_automation_event_recording(void) {
    StartAutomationEventRecording();
}

void ts_gfx_stop_automation_event_recording(void) {
    StopAutomationEventRecording();
}

void ts_gfx_play_automation_event(int64_t event_frame, int64_t event_type, int64_t event_params_0, int64_t event_params_1, int64_t event_params_2, int64_t event_params_3) {
    AutomationEvent event_v;
    event_v.frame = (unsigned int)event_frame;
    event_v.type = (unsigned int)event_type;
    event_v.params[0] = (int)event_params_0;
    event_v.params[1] = (int)event_params_1;
    event_v.params[2] = (int)event_params_2;
    event_v.params[3] = (int)event_params_3;
    PlayAutomationEvent(event_v);
}

bool ts_gfx_is_key_pressed(int64_t key) {
    return IsKeyPressed((int)(key));
}

bool ts_gfx_is_key_pressed_repeat(int64_t key) {
    return IsKeyPressedRepeat((int)(key));
}

bool ts_gfx_is_key_down(int64_t key) {
    return IsKeyDown((int)(key));
}

bool ts_gfx_is_key_released(int64_t key) {
    return IsKeyReleased((int)(key));
}

bool ts_gfx_is_key_up(int64_t key) {
    return IsKeyUp((int)(key));
}

int64_t ts_gfx_get_key_pressed(void) {
    return (int64_t)(GetKeyPressed());
}

int64_t ts_gfx_get_char_pressed(void) {
    return (int64_t)(GetCharPressed());
}

ferrits_str ts_gfx_get_key_name(int64_t key) {
    return tsi_gfx_str(GetKeyName((int)(key)));
}

void ts_gfx_set_exit_key(int64_t key) {
    SetExitKey((int)(key));
}

bool ts_gfx_is_gamepad_available(int64_t gamepad) {
    return IsGamepadAvailable((int)(gamepad));
}

ferrits_str ts_gfx_get_gamepad_name(int64_t gamepad) {
    return tsi_gfx_str(GetGamepadName((int)(gamepad)));
}

bool ts_gfx_is_gamepad_button_pressed(int64_t gamepad, int64_t button) {
    return IsGamepadButtonPressed((int)(gamepad), (int)(button));
}

bool ts_gfx_is_gamepad_button_down(int64_t gamepad, int64_t button) {
    return IsGamepadButtonDown((int)(gamepad), (int)(button));
}

bool ts_gfx_is_gamepad_button_released(int64_t gamepad, int64_t button) {
    return IsGamepadButtonReleased((int)(gamepad), (int)(button));
}

bool ts_gfx_is_gamepad_button_up(int64_t gamepad, int64_t button) {
    return IsGamepadButtonUp((int)(gamepad), (int)(button));
}

int64_t ts_gfx_get_gamepad_button_pressed(void) {
    return (int64_t)(GetGamepadButtonPressed());
}

int64_t ts_gfx_get_gamepad_axis_count(int64_t gamepad) {
    return (int64_t)(GetGamepadAxisCount((int)(gamepad)));
}

double ts_gfx_get_gamepad_axis_movement(int64_t gamepad, int64_t axis) {
    return (double)(GetGamepadAxisMovement((int)(gamepad), (int)(axis)));
}

int64_t ts_gfx_set_gamepad_mappings(const char *mappings) {
    return (int64_t)(SetGamepadMappings(mappings));
}

void ts_gfx_set_gamepad_vibration(int64_t gamepad, double leftMotor, double rightMotor, double duration) {
    SetGamepadVibration((int)(gamepad), (float)leftMotor, (float)rightMotor, (float)duration);
}

bool ts_gfx_is_mouse_button_pressed(int64_t button) {
    return IsMouseButtonPressed((int)(button));
}

bool ts_gfx_is_mouse_button_down(int64_t button) {
    return IsMouseButtonDown((int)(button));
}

bool ts_gfx_is_mouse_button_released(int64_t button) {
    return IsMouseButtonReleased((int)(button));
}

bool ts_gfx_is_mouse_button_up(int64_t button) {
    return IsMouseButtonUp((int)(button));
}

int64_t ts_gfx_get_mouse_x(void) {
    return (int64_t)(GetMouseX());
}

int64_t ts_gfx_get_mouse_y(void) {
    return (int64_t)(GetMouseY());
}

void ts_gfx_get_mouse_position(double *out, size_t out_len) {
    Vector2 r = GetMousePosition();
    tsi_gfx_write_vector2(out, out_len, r);
}

void ts_gfx_get_mouse_delta(double *out, size_t out_len) {
    Vector2 r = GetMouseDelta();
    tsi_gfx_write_vector2(out, out_len, r);
}

void ts_gfx_set_mouse_position(int64_t x, int64_t y) {
    SetMousePosition((int)(x), (int)(y));
}

void ts_gfx_set_mouse_offset(int64_t offsetX, int64_t offsetY) {
    SetMouseOffset((int)(offsetX), (int)(offsetY));
}

void ts_gfx_set_mouse_scale(double scaleX, double scaleY) {
    SetMouseScale((float)scaleX, (float)scaleY);
}

double ts_gfx_get_mouse_wheel_move(void) {
    return (double)(GetMouseWheelMove());
}

void ts_gfx_get_mouse_wheel_move_v(double *out, size_t out_len) {
    Vector2 r = GetMouseWheelMoveV();
    tsi_gfx_write_vector2(out, out_len, r);
}

void ts_gfx_set_mouse_cursor(int64_t cursor) {
    SetMouseCursor((int)(cursor));
}

int64_t ts_gfx_get_touch_x(void) {
    return (int64_t)(GetTouchX());
}

int64_t ts_gfx_get_touch_y(void) {
    return (int64_t)(GetTouchY());
}

void ts_gfx_get_touch_position(int64_t index, double *out, size_t out_len) {
    Vector2 r = GetTouchPosition((int)(index));
    tsi_gfx_write_vector2(out, out_len, r);
}

int64_t ts_gfx_get_touch_point_id(int64_t index) {
    return (int64_t)(GetTouchPointId((int)(index)));
}

int64_t ts_gfx_get_touch_point_count(void) {
    return (int64_t)(GetTouchPointCount());
}

void ts_gfx_set_gestures_enabled(int64_t flags) {
    SetGesturesEnabled((unsigned int)(flags));
}

bool ts_gfx_is_gesture_detected(int64_t gesture) {
    return IsGestureDetected((unsigned int)(gesture));
}

int64_t ts_gfx_get_gesture_detected(void) {
    return (int64_t)(GetGestureDetected());
}

double ts_gfx_get_gesture_hold_duration(void) {
    return (double)(GetGestureHoldDuration());
}

void ts_gfx_get_gesture_drag_vector(double *out, size_t out_len) {
    Vector2 r = GetGestureDragVector();
    tsi_gfx_write_vector2(out, out_len, r);
}

double ts_gfx_get_gesture_drag_angle(void) {
    return (double)(GetGestureDragAngle());
}

void ts_gfx_get_gesture_pinch_vector(double *out, size_t out_len) {
    Vector2 r = GetGesturePinchVector();
    tsi_gfx_write_vector2(out, out_len, r);
}

double ts_gfx_get_gesture_pinch_angle(void) {
    return (double)(GetGesturePinchAngle());
}

void ts_gfx_update_camera(double *camera, size_t camera_len, int64_t mode) {
    Camera3D camera_v = tsi_gfx_read_camera3_d(camera, camera_len);
    UpdateCamera(&camera_v, (int)(mode));
    tsi_gfx_write_camera3_d(camera, camera_len, camera_v);
}

void ts_gfx_update_camera_pro(double *camera, size_t camera_len, double movement_x, double movement_y, double movement_z, double rotation_x, double rotation_y, double rotation_z, double zoom) {
    Camera3D camera_v = tsi_gfx_read_camera3_d(camera, camera_len);
    Vector3 movement_v;
    movement_v.x = (float)movement_x;
    movement_v.y = (float)movement_y;
    movement_v.z = (float)movement_z;
    Vector3 rotation_v;
    rotation_v.x = (float)rotation_x;
    rotation_v.y = (float)rotation_y;
    rotation_v.z = (float)rotation_z;
    UpdateCameraPro(&camera_v, movement_v, rotation_v, (float)zoom);
    tsi_gfx_write_camera3_d(camera, camera_len, camera_v);
}

// The fields of the structs raylib keeps behind a handle. A pointer one
// answers is borrowed: it points into what the outer handle owns.

int64_t ts_gfx_get_automation_event_list_capacity(int64_t h) {
    return (int64_t)(((AutomationEventList *)(intptr_t)h)->capacity);
}

void ts_gfx_set_automation_event_list_capacity(int64_t h, int64_t v) {
    ((AutomationEventList *)(intptr_t)h)->capacity = (unsigned int)v;
}

int64_t ts_gfx_get_automation_event_list_count(int64_t h) {
    return (int64_t)(((AutomationEventList *)(intptr_t)h)->count);
}

void ts_gfx_set_automation_event_list_count(int64_t h, int64_t v) {
    ((AutomationEventList *)(intptr_t)h)->count = (unsigned int)v;
}

void ts_gfx_get_automation_event_list_events_at(int64_t h, int64_t i, double *out, size_t out_len) {
    tsi_gfx_write_automation_event(out, out_len, ((AutomationEventList *)(intptr_t)h)->events[i]);
}

int64_t ts_gfx_get_file_path_list_count(int64_t h) {
    return (int64_t)(((FilePathList *)(intptr_t)h)->count);
}

void ts_gfx_set_file_path_list_count(int64_t h, int64_t v) {
    ((FilePathList *)(intptr_t)h)->count = (unsigned int)v;
}
