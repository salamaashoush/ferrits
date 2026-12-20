// `ferrits:raylib/models`, one wrapper per raylib entry point in it.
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

void ts_gfx_draw_line3_d(double startPos_x, double startPos_y, double startPos_z, double endPos_x, double endPos_y, double endPos_z, int64_t color) {
    Vector3 startPos_v;
    startPos_v.x = (float)startPos_x;
    startPos_v.y = (float)startPos_y;
    startPos_v.z = (float)startPos_z;
    Vector3 endPos_v;
    endPos_v.x = (float)endPos_x;
    endPos_v.y = (float)endPos_y;
    endPos_v.z = (float)endPos_z;
    DrawLine3D(startPos_v, endPos_v, tsi_gfx_color(color));
}

void ts_gfx_draw_point3_d(double position_x, double position_y, double position_z, int64_t color) {
    Vector3 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    position_v.z = (float)position_z;
    DrawPoint3D(position_v, tsi_gfx_color(color));
}

void ts_gfx_draw_circle3_d(double center_x, double center_y, double center_z, double radius, double rotationAxis_x, double rotationAxis_y, double rotationAxis_z, double rotationAngle, int64_t color) {
    Vector3 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    center_v.z = (float)center_z;
    Vector3 rotationAxis_v;
    rotationAxis_v.x = (float)rotationAxis_x;
    rotationAxis_v.y = (float)rotationAxis_y;
    rotationAxis_v.z = (float)rotationAxis_z;
    DrawCircle3D(center_v, (float)radius, rotationAxis_v, (float)rotationAngle, tsi_gfx_color(color));
}

void ts_gfx_draw_triangle3_d(double v1_x, double v1_y, double v1_z, double v2_x, double v2_y, double v2_z, double v3_x, double v3_y, double v3_z, int64_t color) {
    Vector3 v1_v;
    v1_v.x = (float)v1_x;
    v1_v.y = (float)v1_y;
    v1_v.z = (float)v1_z;
    Vector3 v2_v;
    v2_v.x = (float)v2_x;
    v2_v.y = (float)v2_y;
    v2_v.z = (float)v2_z;
    Vector3 v3_v;
    v3_v.x = (float)v3_x;
    v3_v.y = (float)v3_y;
    v3_v.z = (float)v3_z;
    DrawTriangle3D(v1_v, v2_v, v3_v, tsi_gfx_color(color));
}

void ts_gfx_draw_triangle_strip3_d(float *points, size_t points_len, int64_t pointCount, int64_t color) {
    (void)points_len;
    DrawTriangleStrip3D((Vector3 *)(void *)points, (int)(pointCount), tsi_gfx_color(color));
}

void ts_gfx_draw_cube(double position_x, double position_y, double position_z, double width, double height, double length, int64_t color) {
    Vector3 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    position_v.z = (float)position_z;
    DrawCube(position_v, (float)width, (float)height, (float)length, tsi_gfx_color(color));
}

void ts_gfx_draw_cube_v(double position_x, double position_y, double position_z, double size_x, double size_y, double size_z, int64_t color) {
    Vector3 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    position_v.z = (float)position_z;
    Vector3 size_v;
    size_v.x = (float)size_x;
    size_v.y = (float)size_y;
    size_v.z = (float)size_z;
    DrawCubeV(position_v, size_v, tsi_gfx_color(color));
}

void ts_gfx_draw_cube_wires(double position_x, double position_y, double position_z, double width, double height, double length, int64_t color) {
    Vector3 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    position_v.z = (float)position_z;
    DrawCubeWires(position_v, (float)width, (float)height, (float)length, tsi_gfx_color(color));
}

void ts_gfx_draw_cube_wires_v(double position_x, double position_y, double position_z, double size_x, double size_y, double size_z, int64_t color) {
    Vector3 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    position_v.z = (float)position_z;
    Vector3 size_v;
    size_v.x = (float)size_x;
    size_v.y = (float)size_y;
    size_v.z = (float)size_z;
    DrawCubeWiresV(position_v, size_v, tsi_gfx_color(color));
}

void ts_gfx_draw_sphere(double centerPos_x, double centerPos_y, double centerPos_z, double radius, int64_t color) {
    Vector3 centerPos_v;
    centerPos_v.x = (float)centerPos_x;
    centerPos_v.y = (float)centerPos_y;
    centerPos_v.z = (float)centerPos_z;
    DrawSphere(centerPos_v, (float)radius, tsi_gfx_color(color));
}

void ts_gfx_draw_sphere_ex(double centerPos_x, double centerPos_y, double centerPos_z, double radius, int64_t rings, int64_t slices, int64_t color) {
    Vector3 centerPos_v;
    centerPos_v.x = (float)centerPos_x;
    centerPos_v.y = (float)centerPos_y;
    centerPos_v.z = (float)centerPos_z;
    DrawSphereEx(centerPos_v, (float)radius, (int)(rings), (int)(slices), tsi_gfx_color(color));
}

void ts_gfx_draw_sphere_wires(double centerPos_x, double centerPos_y, double centerPos_z, double radius, int64_t rings, int64_t slices, int64_t color) {
    Vector3 centerPos_v;
    centerPos_v.x = (float)centerPos_x;
    centerPos_v.y = (float)centerPos_y;
    centerPos_v.z = (float)centerPos_z;
    DrawSphereWires(centerPos_v, (float)radius, (int)(rings), (int)(slices), tsi_gfx_color(color));
}

void ts_gfx_draw_cylinder(double position_x, double position_y, double position_z, double radiusTop, double radiusBottom, double height, int64_t sides, int64_t color) {
    Vector3 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    position_v.z = (float)position_z;
    DrawCylinder(position_v, (float)radiusTop, (float)radiusBottom, (float)height, (int)(sides), tsi_gfx_color(color));
}

void ts_gfx_draw_cylinder_ex(double startPos_x, double startPos_y, double startPos_z, double endPos_x, double endPos_y, double endPos_z, double startRadius, double endRadius, int64_t sides, int64_t color) {
    Vector3 startPos_v;
    startPos_v.x = (float)startPos_x;
    startPos_v.y = (float)startPos_y;
    startPos_v.z = (float)startPos_z;
    Vector3 endPos_v;
    endPos_v.x = (float)endPos_x;
    endPos_v.y = (float)endPos_y;
    endPos_v.z = (float)endPos_z;
    DrawCylinderEx(startPos_v, endPos_v, (float)startRadius, (float)endRadius, (int)(sides), tsi_gfx_color(color));
}

void ts_gfx_draw_cylinder_wires(double position_x, double position_y, double position_z, double radiusTop, double radiusBottom, double height, int64_t sides, int64_t color) {
    Vector3 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    position_v.z = (float)position_z;
    DrawCylinderWires(position_v, (float)radiusTop, (float)radiusBottom, (float)height, (int)(sides), tsi_gfx_color(color));
}

void ts_gfx_draw_cylinder_wires_ex(double startPos_x, double startPos_y, double startPos_z, double endPos_x, double endPos_y, double endPos_z, double startRadius, double endRadius, int64_t sides, int64_t color) {
    Vector3 startPos_v;
    startPos_v.x = (float)startPos_x;
    startPos_v.y = (float)startPos_y;
    startPos_v.z = (float)startPos_z;
    Vector3 endPos_v;
    endPos_v.x = (float)endPos_x;
    endPos_v.y = (float)endPos_y;
    endPos_v.z = (float)endPos_z;
    DrawCylinderWiresEx(startPos_v, endPos_v, (float)startRadius, (float)endRadius, (int)(sides), tsi_gfx_color(color));
}

void ts_gfx_draw_capsule(double startPos_x, double startPos_y, double startPos_z, double endPos_x, double endPos_y, double endPos_z, double radius, int64_t rings, int64_t slices, int64_t color) {
    Vector3 startPos_v;
    startPos_v.x = (float)startPos_x;
    startPos_v.y = (float)startPos_y;
    startPos_v.z = (float)startPos_z;
    Vector3 endPos_v;
    endPos_v.x = (float)endPos_x;
    endPos_v.y = (float)endPos_y;
    endPos_v.z = (float)endPos_z;
    DrawCapsule(startPos_v, endPos_v, (float)radius, (int)(rings), (int)(slices), tsi_gfx_color(color));
}

void ts_gfx_draw_capsule_wires(double startPos_x, double startPos_y, double startPos_z, double endPos_x, double endPos_y, double endPos_z, double radius, int64_t rings, int64_t slices, int64_t color) {
    Vector3 startPos_v;
    startPos_v.x = (float)startPos_x;
    startPos_v.y = (float)startPos_y;
    startPos_v.z = (float)startPos_z;
    Vector3 endPos_v;
    endPos_v.x = (float)endPos_x;
    endPos_v.y = (float)endPos_y;
    endPos_v.z = (float)endPos_z;
    DrawCapsuleWires(startPos_v, endPos_v, (float)radius, (int)(rings), (int)(slices), tsi_gfx_color(color));
}

void ts_gfx_draw_plane(double centerPos_x, double centerPos_y, double centerPos_z, double size_x, double size_y, int64_t color) {
    Vector3 centerPos_v;
    centerPos_v.x = (float)centerPos_x;
    centerPos_v.y = (float)centerPos_y;
    centerPos_v.z = (float)centerPos_z;
    Vector2 size_v;
    size_v.x = (float)size_x;
    size_v.y = (float)size_y;
    DrawPlane(centerPos_v, size_v, tsi_gfx_color(color));
}

void ts_gfx_draw_ray(double ray_position_x, double ray_position_y, double ray_position_z, double ray_direction_x, double ray_direction_y, double ray_direction_z, int64_t color) {
    Ray ray_v;
    ray_v.position.x = (float)ray_position_x;
    ray_v.position.y = (float)ray_position_y;
    ray_v.position.z = (float)ray_position_z;
    ray_v.direction.x = (float)ray_direction_x;
    ray_v.direction.y = (float)ray_direction_y;
    ray_v.direction.z = (float)ray_direction_z;
    DrawRay(ray_v, tsi_gfx_color(color));
}

void ts_gfx_draw_grid(int64_t slices, double spacing) {
    DrawGrid((int)(slices), (float)spacing);
}

int64_t ts_gfx_load_model(const char *fileName) {
    Model r = LoadModel(fileName);
    if (r.meshCount == 0) tsi_gfx_fail("LoadModel");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_model_from_mesh(int64_t mesh) {
    Model r = LoadModelFromMesh(*(Mesh *)(intptr_t)mesh);
    if (r.meshCount == 0) tsi_gfx_fail("LoadModelFromMesh");
    return tsi_gfx_box(&r, sizeof r);
}

bool ts_gfx_is_model_valid(int64_t model) {
    return IsModelValid(*(Model *)(intptr_t)model);
}

void ts_gfx_unload_model(int64_t model) {
    UnloadModel(*(Model *)(intptr_t)model);
    tsi_gfx_unbox(model);
}

void ts_gfx_get_model_bounding_box(int64_t model, double *out, size_t out_len) {
    BoundingBox r = GetModelBoundingBox(*(Model *)(intptr_t)model);
    tsi_gfx_write_bounding_box(out, out_len, r);
}

void ts_gfx_draw_model(int64_t model, double position_x, double position_y, double position_z, double scale, int64_t tint) {
    Vector3 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    position_v.z = (float)position_z;
    DrawModel(*(Model *)(intptr_t)model, position_v, (float)scale, tsi_gfx_color(tint));
}

void ts_gfx_draw_model_ex(int64_t model, double position_x, double position_y, double position_z, double rotationAxis_x, double rotationAxis_y, double rotationAxis_z, double rotationAngle, double scale_x, double scale_y, double scale_z, int64_t tint) {
    Vector3 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    position_v.z = (float)position_z;
    Vector3 rotationAxis_v;
    rotationAxis_v.x = (float)rotationAxis_x;
    rotationAxis_v.y = (float)rotationAxis_y;
    rotationAxis_v.z = (float)rotationAxis_z;
    Vector3 scale_v;
    scale_v.x = (float)scale_x;
    scale_v.y = (float)scale_y;
    scale_v.z = (float)scale_z;
    DrawModelEx(*(Model *)(intptr_t)model, position_v, rotationAxis_v, (float)rotationAngle, scale_v, tsi_gfx_color(tint));
}

void ts_gfx_draw_model_wires(int64_t model, double position_x, double position_y, double position_z, double scale, int64_t tint) {
    Vector3 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    position_v.z = (float)position_z;
    DrawModelWires(*(Model *)(intptr_t)model, position_v, (float)scale, tsi_gfx_color(tint));
}

void ts_gfx_draw_model_wires_ex(int64_t model, double position_x, double position_y, double position_z, double rotationAxis_x, double rotationAxis_y, double rotationAxis_z, double rotationAngle, double scale_x, double scale_y, double scale_z, int64_t tint) {
    Vector3 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    position_v.z = (float)position_z;
    Vector3 rotationAxis_v;
    rotationAxis_v.x = (float)rotationAxis_x;
    rotationAxis_v.y = (float)rotationAxis_y;
    rotationAxis_v.z = (float)rotationAxis_z;
    Vector3 scale_v;
    scale_v.x = (float)scale_x;
    scale_v.y = (float)scale_y;
    scale_v.z = (float)scale_z;
    DrawModelWiresEx(*(Model *)(intptr_t)model, position_v, rotationAxis_v, (float)rotationAngle, scale_v, tsi_gfx_color(tint));
}

void ts_gfx_draw_bounding_box(double box_min_x, double box_min_y, double box_min_z, double box_max_x, double box_max_y, double box_max_z, int64_t color) {
    BoundingBox box_v;
    box_v.min.x = (float)box_min_x;
    box_v.min.y = (float)box_min_y;
    box_v.min.z = (float)box_min_z;
    box_v.max.x = (float)box_max_x;
    box_v.max.y = (float)box_max_y;
    box_v.max.z = (float)box_max_z;
    DrawBoundingBox(box_v, tsi_gfx_color(color));
}

void ts_gfx_draw_billboard(double *camera, size_t camera_len, int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format, double position_x, double position_y, double position_z, double scale, int64_t tint) {
    Camera3D camera_v = tsi_gfx_read_camera3_d(camera, camera_len);
    Texture texture_v;
    texture_v.id = (unsigned int)texture_id;
    texture_v.width = (int)texture_width;
    texture_v.height = (int)texture_height;
    texture_v.mipmaps = (int)texture_mipmaps;
    texture_v.format = (int)texture_format;
    Vector3 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    position_v.z = (float)position_z;
    DrawBillboard(camera_v, texture_v, position_v, (float)scale, tsi_gfx_color(tint));
}

void ts_gfx_draw_billboard_rec(double *camera, size_t camera_len, int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format, double rec_x, double rec_y, double rec_width, double rec_height, double position_x, double position_y, double position_z, double size_x, double size_y, int64_t tint) {
    Camera3D camera_v = tsi_gfx_read_camera3_d(camera, camera_len);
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
    Vector3 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    position_v.z = (float)position_z;
    Vector2 size_v;
    size_v.x = (float)size_x;
    size_v.y = (float)size_y;
    DrawBillboardRec(camera_v, texture_v, rec_v, position_v, size_v, tsi_gfx_color(tint));
}

void ts_gfx_draw_billboard_pro(double *camera, size_t camera_len, int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format, double rec_x, double rec_y, double rec_width, double rec_height, double position_x, double position_y, double position_z, double up_x, double up_y, double up_z, double size_x, double size_y, double origin_x, double origin_y, double rotation, int64_t tint) {
    Camera3D camera_v = tsi_gfx_read_camera3_d(camera, camera_len);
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
    Vector3 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    position_v.z = (float)position_z;
    Vector3 up_v;
    up_v.x = (float)up_x;
    up_v.y = (float)up_y;
    up_v.z = (float)up_z;
    Vector2 size_v;
    size_v.x = (float)size_x;
    size_v.y = (float)size_y;
    Vector2 origin_v;
    origin_v.x = (float)origin_x;
    origin_v.y = (float)origin_y;
    DrawBillboardPro(camera_v, texture_v, rec_v, position_v, up_v, size_v, origin_v, (float)rotation, tsi_gfx_color(tint));
}

void ts_gfx_upload_mesh(int64_t mesh, bool dynamic) {
    UploadMesh((Mesh *)(intptr_t)mesh, dynamic);
}

void ts_gfx_update_mesh_buffer(int64_t mesh, int64_t index, uint8_t *data, size_t data_len, int64_t dataSize, int64_t offset) {
    (void)data_len;
    UpdateMeshBuffer(*(Mesh *)(intptr_t)mesh, (int)(index), (unsigned char *)(void *)data, (int)(dataSize), (int)(offset));
}

void ts_gfx_unload_mesh(int64_t mesh) {
    UnloadMesh(*(Mesh *)(intptr_t)mesh);
    tsi_gfx_unbox(mesh);
}

void ts_gfx_draw_mesh(int64_t mesh, int64_t material, double *transform, size_t transform_len) {
    Matrix transform_v = tsi_gfx_read_matrix(transform, transform_len);
    DrawMesh(*(Mesh *)(intptr_t)mesh, *(Material *)(intptr_t)material, transform_v);
}

void ts_gfx_draw_mesh_instanced(int64_t mesh, int64_t material, float *transforms, size_t transforms_len, int64_t instances) {
    (void)transforms_len;
    DrawMeshInstanced(*(Mesh *)(intptr_t)mesh, *(Material *)(intptr_t)material, (Matrix *)(void *)transforms, (int)(instances));
}

void ts_gfx_get_mesh_bounding_box(int64_t mesh, double *out, size_t out_len) {
    BoundingBox r = GetMeshBoundingBox(*(Mesh *)(intptr_t)mesh);
    tsi_gfx_write_bounding_box(out, out_len, r);
}

void ts_gfx_gen_mesh_tangents(int64_t mesh) {
    GenMeshTangents((Mesh *)(intptr_t)mesh);
}

bool ts_gfx_export_mesh(int64_t mesh, const char *fileName) {
    return ExportMesh(*(Mesh *)(intptr_t)mesh, fileName);
}

bool ts_gfx_export_mesh_as_code(int64_t mesh, const char *fileName) {
    return ExportMeshAsCode(*(Mesh *)(intptr_t)mesh, fileName);
}

int64_t ts_gfx_gen_mesh_poly(int64_t sides, double radius) {
    Mesh r = GenMeshPoly((int)(sides), (float)radius);
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_mesh_plane(double width, double length, int64_t resX, int64_t resZ) {
    Mesh r = GenMeshPlane((float)width, (float)length, (int)(resX), (int)(resZ));
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_mesh_cube(double width, double height, double length) {
    Mesh r = GenMeshCube((float)width, (float)height, (float)length);
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_mesh_sphere(double radius, int64_t rings, int64_t slices) {
    Mesh r = GenMeshSphere((float)radius, (int)(rings), (int)(slices));
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_mesh_hemi_sphere(double radius, int64_t rings, int64_t slices) {
    Mesh r = GenMeshHemiSphere((float)radius, (int)(rings), (int)(slices));
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_mesh_cylinder(double radius, double height, int64_t slices) {
    Mesh r = GenMeshCylinder((float)radius, (float)height, (int)(slices));
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_mesh_cone(double radius, double height, int64_t slices) {
    Mesh r = GenMeshCone((float)radius, (float)height, (int)(slices));
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_mesh_torus(double radius, double size, int64_t radSeg, int64_t sides) {
    Mesh r = GenMeshTorus((float)radius, (float)size, (int)(radSeg), (int)(sides));
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_mesh_knot(double radius, double size, int64_t radSeg, int64_t sides) {
    Mesh r = GenMeshKnot((float)radius, (float)size, (int)(radSeg), (int)(sides));
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_mesh_heightmap(int64_t heightmap, double size_x, double size_y, double size_z) {
    Vector3 size_v;
    size_v.x = (float)size_x;
    size_v.y = (float)size_y;
    size_v.z = (float)size_z;
    Mesh r = GenMeshHeightmap(*(Image *)(intptr_t)heightmap, size_v);
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_mesh_cubicmap(int64_t cubicmap, double cubeSize_x, double cubeSize_y, double cubeSize_z) {
    Vector3 cubeSize_v;
    cubeSize_v.x = (float)cubeSize_x;
    cubeSize_v.y = (float)cubeSize_y;
    cubeSize_v.z = (float)cubeSize_z;
    Mesh r = GenMeshCubicmap(*(Image *)(intptr_t)cubicmap, cubeSize_v);
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_material_default(void) {
    Material r = LoadMaterialDefault();
    return tsi_gfx_box(&r, sizeof r);
}

bool ts_gfx_is_material_valid(int64_t material) {
    return IsMaterialValid(*(Material *)(intptr_t)material);
}

void ts_gfx_unload_material(int64_t material) {
    UnloadMaterial(*(Material *)(intptr_t)material);
    tsi_gfx_unbox(material);
}

void ts_gfx_set_material_texture(int64_t material, int64_t mapType, int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format) {
    Texture texture_v;
    texture_v.id = (unsigned int)texture_id;
    texture_v.width = (int)texture_width;
    texture_v.height = (int)texture_height;
    texture_v.mipmaps = (int)texture_mipmaps;
    texture_v.format = (int)texture_format;
    SetMaterialTexture((Material *)(intptr_t)material, (int)(mapType), texture_v);
}

void ts_gfx_set_model_mesh_material(int64_t model, int64_t meshId, int64_t materialId) {
    SetModelMeshMaterial((Model *)(intptr_t)model, (int)(meshId), (int)(materialId));
}

void ts_gfx_update_model_animation(int64_t model, int64_t anim, double frame) {
    UpdateModelAnimation(*(Model *)(intptr_t)model, *(ModelAnimation *)(intptr_t)anim, (float)frame);
}

void ts_gfx_update_model_animation_ex(int64_t model, int64_t animA, double frameA, int64_t animB, double frameB, double blend) {
    UpdateModelAnimationEx(*(Model *)(intptr_t)model, *(ModelAnimation *)(intptr_t)animA, (float)frameA, *(ModelAnimation *)(intptr_t)animB, (float)frameB, (float)blend);
}

bool ts_gfx_is_model_animation_valid(int64_t model, int64_t anim) {
    return IsModelAnimationValid(*(Model *)(intptr_t)model, *(ModelAnimation *)(intptr_t)anim);
}

bool ts_gfx_check_collision_spheres(double center1_x, double center1_y, double center1_z, double radius1, double center2_x, double center2_y, double center2_z, double radius2) {
    Vector3 center1_v;
    center1_v.x = (float)center1_x;
    center1_v.y = (float)center1_y;
    center1_v.z = (float)center1_z;
    Vector3 center2_v;
    center2_v.x = (float)center2_x;
    center2_v.y = (float)center2_y;
    center2_v.z = (float)center2_z;
    return CheckCollisionSpheres(center1_v, (float)radius1, center2_v, (float)radius2);
}

bool ts_gfx_check_collision_boxes(double box1_min_x, double box1_min_y, double box1_min_z, double box1_max_x, double box1_max_y, double box1_max_z, double box2_min_x, double box2_min_y, double box2_min_z, double box2_max_x, double box2_max_y, double box2_max_z) {
    BoundingBox box1_v;
    box1_v.min.x = (float)box1_min_x;
    box1_v.min.y = (float)box1_min_y;
    box1_v.min.z = (float)box1_min_z;
    box1_v.max.x = (float)box1_max_x;
    box1_v.max.y = (float)box1_max_y;
    box1_v.max.z = (float)box1_max_z;
    BoundingBox box2_v;
    box2_v.min.x = (float)box2_min_x;
    box2_v.min.y = (float)box2_min_y;
    box2_v.min.z = (float)box2_min_z;
    box2_v.max.x = (float)box2_max_x;
    box2_v.max.y = (float)box2_max_y;
    box2_v.max.z = (float)box2_max_z;
    return CheckCollisionBoxes(box1_v, box2_v);
}

bool ts_gfx_check_collision_box_sphere(double box_min_x, double box_min_y, double box_min_z, double box_max_x, double box_max_y, double box_max_z, double center_x, double center_y, double center_z, double radius) {
    BoundingBox box_v;
    box_v.min.x = (float)box_min_x;
    box_v.min.y = (float)box_min_y;
    box_v.min.z = (float)box_min_z;
    box_v.max.x = (float)box_max_x;
    box_v.max.y = (float)box_max_y;
    box_v.max.z = (float)box_max_z;
    Vector3 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    center_v.z = (float)center_z;
    return CheckCollisionBoxSphere(box_v, center_v, (float)radius);
}

void ts_gfx_get_ray_collision_sphere(double ray_position_x, double ray_position_y, double ray_position_z, double ray_direction_x, double ray_direction_y, double ray_direction_z, double center_x, double center_y, double center_z, double radius, double *out, size_t out_len) {
    Ray ray_v;
    ray_v.position.x = (float)ray_position_x;
    ray_v.position.y = (float)ray_position_y;
    ray_v.position.z = (float)ray_position_z;
    ray_v.direction.x = (float)ray_direction_x;
    ray_v.direction.y = (float)ray_direction_y;
    ray_v.direction.z = (float)ray_direction_z;
    Vector3 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    center_v.z = (float)center_z;
    RayCollision r = GetRayCollisionSphere(ray_v, center_v, (float)radius);
    tsi_gfx_write_ray_collision(out, out_len, r);
}

void ts_gfx_get_ray_collision_box(double ray_position_x, double ray_position_y, double ray_position_z, double ray_direction_x, double ray_direction_y, double ray_direction_z, double box_min_x, double box_min_y, double box_min_z, double box_max_x, double box_max_y, double box_max_z, double *out, size_t out_len) {
    Ray ray_v;
    ray_v.position.x = (float)ray_position_x;
    ray_v.position.y = (float)ray_position_y;
    ray_v.position.z = (float)ray_position_z;
    ray_v.direction.x = (float)ray_direction_x;
    ray_v.direction.y = (float)ray_direction_y;
    ray_v.direction.z = (float)ray_direction_z;
    BoundingBox box_v;
    box_v.min.x = (float)box_min_x;
    box_v.min.y = (float)box_min_y;
    box_v.min.z = (float)box_min_z;
    box_v.max.x = (float)box_max_x;
    box_v.max.y = (float)box_max_y;
    box_v.max.z = (float)box_max_z;
    RayCollision r = GetRayCollisionBox(ray_v, box_v);
    tsi_gfx_write_ray_collision(out, out_len, r);
}

void ts_gfx_get_ray_collision_mesh(double ray_position_x, double ray_position_y, double ray_position_z, double ray_direction_x, double ray_direction_y, double ray_direction_z, int64_t mesh, double *transform, size_t transform_len, double *out, size_t out_len) {
    Ray ray_v;
    ray_v.position.x = (float)ray_position_x;
    ray_v.position.y = (float)ray_position_y;
    ray_v.position.z = (float)ray_position_z;
    ray_v.direction.x = (float)ray_direction_x;
    ray_v.direction.y = (float)ray_direction_y;
    ray_v.direction.z = (float)ray_direction_z;
    Matrix transform_v = tsi_gfx_read_matrix(transform, transform_len);
    RayCollision r = GetRayCollisionMesh(ray_v, *(Mesh *)(intptr_t)mesh, transform_v);
    tsi_gfx_write_ray_collision(out, out_len, r);
}

void ts_gfx_get_ray_collision_triangle(double ray_position_x, double ray_position_y, double ray_position_z, double ray_direction_x, double ray_direction_y, double ray_direction_z, double p1_x, double p1_y, double p1_z, double p2_x, double p2_y, double p2_z, double p3_x, double p3_y, double p3_z, double *out, size_t out_len) {
    Ray ray_v;
    ray_v.position.x = (float)ray_position_x;
    ray_v.position.y = (float)ray_position_y;
    ray_v.position.z = (float)ray_position_z;
    ray_v.direction.x = (float)ray_direction_x;
    ray_v.direction.y = (float)ray_direction_y;
    ray_v.direction.z = (float)ray_direction_z;
    Vector3 p1_v;
    p1_v.x = (float)p1_x;
    p1_v.y = (float)p1_y;
    p1_v.z = (float)p1_z;
    Vector3 p2_v;
    p2_v.x = (float)p2_x;
    p2_v.y = (float)p2_y;
    p2_v.z = (float)p2_z;
    Vector3 p3_v;
    p3_v.x = (float)p3_x;
    p3_v.y = (float)p3_y;
    p3_v.z = (float)p3_z;
    RayCollision r = GetRayCollisionTriangle(ray_v, p1_v, p2_v, p3_v);
    tsi_gfx_write_ray_collision(out, out_len, r);
}

void ts_gfx_get_ray_collision_quad(double ray_position_x, double ray_position_y, double ray_position_z, double ray_direction_x, double ray_direction_y, double ray_direction_z, double p1_x, double p1_y, double p1_z, double p2_x, double p2_y, double p2_z, double p3_x, double p3_y, double p3_z, double p4_x, double p4_y, double p4_z, double *out, size_t out_len) {
    Ray ray_v;
    ray_v.position.x = (float)ray_position_x;
    ray_v.position.y = (float)ray_position_y;
    ray_v.position.z = (float)ray_position_z;
    ray_v.direction.x = (float)ray_direction_x;
    ray_v.direction.y = (float)ray_direction_y;
    ray_v.direction.z = (float)ray_direction_z;
    Vector3 p1_v;
    p1_v.x = (float)p1_x;
    p1_v.y = (float)p1_y;
    p1_v.z = (float)p1_z;
    Vector3 p2_v;
    p2_v.x = (float)p2_x;
    p2_v.y = (float)p2_y;
    p2_v.z = (float)p2_z;
    Vector3 p3_v;
    p3_v.x = (float)p3_x;
    p3_v.y = (float)p3_y;
    p3_v.z = (float)p3_z;
    Vector3 p4_v;
    p4_v.x = (float)p4_x;
    p4_v.y = (float)p4_y;
    p4_v.z = (float)p4_z;
    RayCollision r = GetRayCollisionQuad(ray_v, p1_v, p2_v, p3_v, p4_v);
    tsi_gfx_write_ray_collision(out, out_len, r);
}

// The fields of the structs raylib keeps behind a handle. A pointer one
// answers is borrowed: it points into what the outer handle owns.

ferrits_str ts_gfx_get_bone_info_name(int64_t h) {
    return tsi_gfx_str(((BoneInfo *)(intptr_t)h)->name);
}

int64_t ts_gfx_get_bone_info_parent(int64_t h) {
    return (int64_t)(((BoneInfo *)(intptr_t)h)->parent);
}

void ts_gfx_set_bone_info_parent(int64_t h, int64_t v) {
    ((BoneInfo *)(intptr_t)h)->parent = (int)v;
}

int64_t ts_gfx_get_material_shader(int64_t h) {
    return (int64_t)(intptr_t)&((Material *)(intptr_t)h)->shader;
}

void ts_gfx_get_material_maps_at(int64_t h, int64_t i, double *out, size_t out_len) {
    tsi_gfx_write_material_map(out, out_len, ((Material *)(intptr_t)h)->maps[i]);
}

int64_t ts_gfx_get_mesh_vertex_count(int64_t h) {
    return (int64_t)(((Mesh *)(intptr_t)h)->vertexCount);
}

void ts_gfx_set_mesh_vertex_count(int64_t h, int64_t v) {
    ((Mesh *)(intptr_t)h)->vertexCount = (int)v;
}

int64_t ts_gfx_get_mesh_triangle_count(int64_t h) {
    return (int64_t)(((Mesh *)(intptr_t)h)->triangleCount);
}

void ts_gfx_set_mesh_triangle_count(int64_t h, int64_t v) {
    ((Mesh *)(intptr_t)h)->triangleCount = (int)v;
}

int64_t ts_gfx_get_mesh_bone_count(int64_t h) {
    return (int64_t)(((Mesh *)(intptr_t)h)->boneCount);
}

void ts_gfx_set_mesh_bone_count(int64_t h, int64_t v) {
    ((Mesh *)(intptr_t)h)->boneCount = (int)v;
}

int64_t ts_gfx_get_mesh_vao_id(int64_t h) {
    return (int64_t)(((Mesh *)(intptr_t)h)->vaoId);
}

void ts_gfx_set_mesh_vao_id(int64_t h, int64_t v) {
    ((Mesh *)(intptr_t)h)->vaoId = (unsigned int)v;
}

void ts_gfx_set_model_transform(int64_t h, const double *v, size_t v_len) {
    ((Model *)(intptr_t)h)->transform = tsi_gfx_read_matrix(v, v_len);
}

void ts_gfx_get_model_transform(int64_t h, double *out, size_t out_len) {
    tsi_gfx_write_matrix(out, out_len, ((Model *)(intptr_t)h)->transform);
}

int64_t ts_gfx_get_model_mesh_count(int64_t h) {
    return (int64_t)(((Model *)(intptr_t)h)->meshCount);
}

void ts_gfx_set_model_mesh_count(int64_t h, int64_t v) {
    ((Model *)(intptr_t)h)->meshCount = (int)v;
}

int64_t ts_gfx_get_model_material_count(int64_t h) {
    return (int64_t)(((Model *)(intptr_t)h)->materialCount);
}

void ts_gfx_set_model_material_count(int64_t h, int64_t v) {
    ((Model *)(intptr_t)h)->materialCount = (int)v;
}

int64_t ts_gfx_get_model_meshes_at(int64_t h, int64_t i) {
    return (int64_t)(intptr_t)&((Model *)(intptr_t)h)->meshes[i];
}

int64_t ts_gfx_get_model_materials_at(int64_t h, int64_t i) {
    return (int64_t)(intptr_t)&((Model *)(intptr_t)h)->materials[i];
}

int64_t ts_gfx_get_model_mesh_material_at(int64_t h, int64_t i) {
    return (int64_t)((Model *)(intptr_t)h)->meshMaterial[i];
}

int64_t ts_gfx_get_model_skeleton(int64_t h) {
    return (int64_t)(intptr_t)&((Model *)(intptr_t)h)->skeleton;
}

void ts_gfx_get_model_bone_matrices_at(int64_t h, int64_t i, double *out, size_t out_len) {
    tsi_gfx_write_matrix(out, out_len, ((Model *)(intptr_t)h)->boneMatrices[i]);
}

ferrits_str ts_gfx_get_model_animation_name(int64_t h) {
    return tsi_gfx_str(((ModelAnimation *)(intptr_t)h)->name);
}

int64_t ts_gfx_get_model_animation_bone_count(int64_t h) {
    return (int64_t)(((ModelAnimation *)(intptr_t)h)->boneCount);
}

void ts_gfx_set_model_animation_bone_count(int64_t h, int64_t v) {
    ((ModelAnimation *)(intptr_t)h)->boneCount = (unsigned int)v;
}

int64_t ts_gfx_get_model_animation_keyframe_count(int64_t h) {
    return (int64_t)(((ModelAnimation *)(intptr_t)h)->keyframeCount);
}

void ts_gfx_set_model_animation_keyframe_count(int64_t h, int64_t v) {
    ((ModelAnimation *)(intptr_t)h)->keyframeCount = (int)v;
}

int64_t ts_gfx_get_model_skeleton_bone_count(int64_t h) {
    return (int64_t)(((ModelSkeleton *)(intptr_t)h)->boneCount);
}

void ts_gfx_set_model_skeleton_bone_count(int64_t h, int64_t v) {
    ((ModelSkeleton *)(intptr_t)h)->boneCount = (unsigned int)v;
}

int64_t ts_gfx_get_model_skeleton_bones_at(int64_t h, int64_t i) {
    return (int64_t)(intptr_t)&((ModelSkeleton *)(intptr_t)h)->bones[i];
}

int64_t ts_gfx_get_shader_id(int64_t h) {
    return (int64_t)(((Shader *)(intptr_t)h)->id);
}

void ts_gfx_set_shader_id(int64_t h, int64_t v) {
    ((Shader *)(intptr_t)h)->id = (unsigned int)v;
}
