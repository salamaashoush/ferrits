/* box3d_abi.h — Compile-time ABI verification header for `@tsllvm/box3d`.
 *
 * Included by both `c/shim.c` and `tsllvm`'s `abi-headers` verifier so the C
 * definitions and `src/raw.d.ts` declarations are statically checked to match.
 */
#ifndef TSLLVM_BOX3D_ABI_H
#define TSLLVM_BOX3D_ABI_H

#include <tsllvm.h>

TSLLVM_EXTERN_C_BEGIN

/* Diagnostics & version */
tsllvm_str b3w_version(void);
int32_t    b3w_simd_width(void);
int32_t    b3w_alive_worlds(void);

/* World lifecycle & stepping */
tsllvm_ext b3w_world_create(float gx, float gy, float gz, int32_t worker_count);
void       b3w_world_destroy(tsllvm_ext world);
bool       b3w_world_is_valid(tsllvm_ext world);
void       b3w_world_step(tsllvm_ext world, float time_step, int32_t sub_step_count);
void       b3w_world_set_gravity(tsllvm_ext world, float gx, float gy, float gz);
void       b3w_world_get_gravity(tsllvm_ext world, float *out_xyz, size_t out_xyz_len);

/* Closest 3D raycast: returns hit body id (0 if no hit);
 * writes [px, py, pz, nx, ny, nz, fraction] to out7. */
uint64_t b3w_world_cast_ray_closest(tsllvm_ext world,
                                    float ox, float oy, float oz,
                                    float tx, float ty, float tz,
                                    float *out7, size_t out7_len);

/* Bodies */
uint64_t b3w_body_create(tsllvm_ext world,
                         int32_t body_type,
                         float x, float y, float z,
                         float qx, float qy, float qz, float qw,
                         bool fixed_rotation,
                         float linear_damping,
                         float angular_damping,
                         float gravity_scale,
                         bool is_bullet);
void     b3w_body_destroy(uint64_t body_id);
bool     b3w_body_is_valid(uint64_t body_id);
bool     b3w_body_is_awake(uint64_t body_id);
void     b3w_body_set_awake(uint64_t body_id, bool awake);
float    b3w_body_get_mass(uint64_t body_id);
float    b3w_body_get_x(uint64_t body_id);
float    b3w_body_get_y(uint64_t body_id);
float    b3w_body_get_z(uint64_t body_id);
void     b3w_body_get_transform(uint64_t body_id, float *out7, size_t out7_len);
void     b3w_body_set_transform(uint64_t body_id,
                                float x, float y, float z,
                                float qx, float qy, float qz, float qw);
void     b3w_body_get_linear_velocity(uint64_t body_id, float *out3, size_t out3_len);
void     b3w_body_set_linear_velocity(uint64_t body_id, float vx, float vy, float vz);
void     b3w_body_get_angular_velocity(uint64_t body_id, float *out3, size_t out3_len);
void     b3w_body_set_angular_velocity(uint64_t body_id, float wx, float wy, float wz);
void     b3w_body_apply_force_to_center(uint64_t body_id, float fx, float fy, float fz, bool wake);
void     b3w_body_apply_linear_impulse_to_center(uint64_t body_id, float ix, float iy, float iz, bool wake);
void     b3w_body_apply_linear_impulse(uint64_t body_id,
                                       float ix, float iy, float iz,
                                       float px, float py, float pz,
                                       bool wake);
void     b3w_body_apply_torque(uint64_t body_id, float tx, float ty, float tz, bool wake);

/* Shapes */
uint64_t b3w_shape_add_box(uint64_t body_id,
                           float hx, float hy, float hz,
                           float density, float friction, float restitution,
                           bool is_sensor);
uint64_t b3w_shape_add_sphere(uint64_t body_id,
                              float cx, float cy, float cz, float radius,
                              float density, float friction, float restitution,
                              bool is_sensor);
uint64_t b3w_shape_add_capsule(uint64_t body_id,
                               float c1x, float c1y, float c1z,
                               float c2x, float c2y, float c2z,
                               float radius,
                               float density, float friction, float restitution,
                               bool is_sensor);
uint64_t b3w_shape_add_convex_hull(uint64_t body_id,
                                   const float *points_xyz, size_t points_xyz_len,
                                   int32_t max_vertices,
                                   float density, float friction, float restitution,
                                   bool is_sensor);
void     b3w_shape_destroy(uint64_t shape_id, bool update_body_mass);

/* Joints */
uint64_t b3w_joint_create_distance(tsllvm_ext world,
                                   uint64_t body_a, uint64_t body_b,
                                   float ax, float ay, float az,
                                   float bx, float by, float bz,
                                   float length,
                                   bool enable_spring, float hertz, float damping_ratio,
                                   bool collide_connected);
uint64_t b3w_joint_create_spherical(tsllvm_ext world,
                                    uint64_t body_a, uint64_t body_b,
                                    float ax, float ay, float az,
                                    float bx, float by, float bz,
                                    bool enable_cone_limit, float cone_angle,
                                    bool collide_connected);
void     b3w_joint_destroy(uint64_t joint_id, bool wake_attached);

/* Zero-copy batched transform readback: writes [x, y, z, qx, qy, qz, qw] per body id. */
int32_t  b3w_read_transforms(const uint64_t *body_ids, size_t body_ids_len,
                             float *out_pq, size_t out_pq_len);

TSLLVM_EXTERN_C_END

#endif /* TSLLVM_BOX3D_ABI_H */
