/* box3d_abi.h — Compile-time ABI verification header for `@ferrits/box3d`.
 *
 * Included by both `c/shim.c` and `ferrits`'s `abi-headers` verifier so the C
 * definitions and `src/raw.d.ts` declarations are statically checked to match.
 *
 * Handle encoding: Box3D body/shape/joint IDs pack losslessly into a 53-bit
 * signed integer (`int64_t` / TS `i53`):
 *   bits  0..29: index1 (30 bits, >1B handles)
 *   bits 30..36: world0 (7 bits, B3_MAX_WORLDS = 128)
 *   bits 37..52: generation (16 bits)
 */
#ifndef FERRITS_BOX3D_ABI_H
#define FERRITS_BOX3D_ABI_H

#include <ferrits.h>

FERRITS_EXTERN_C_BEGIN

/* Diagnostics & version */
ferrits_str b3w_version(void);
int32_t    b3w_simd_width(void);
int32_t    b3w_alive_worlds(void);

/* World lifecycle & stepping */
ferrits_ext b3w_world_create(float gx, float gy, float gz, int32_t worker_count);
uint32_t   b3w_world_get_id(ferrits_ext world);
void       b3w_world_destroy(ferrits_ext world);
bool       b3w_world_is_valid(ferrits_ext world);
void       b3w_world_step(ferrits_ext world, float time_step, int32_t sub_step_count);
void       b3w_world_set_gravity(ferrits_ext world, float gx, float gy, float gz);
void       b3w_world_get_gravity(ferrits_ext world, float *out_xyz, size_t out_xyz_len);

/* Closest 3D raycast (takes cached u32 world_id to skip handle unwrap):
 * returns packed i53 hit body id (0 if no hit);
 * writes [px, py, pz, nx, ny, nz, fraction] to out7. */
int64_t b3w_world_cast_ray_closest(uint32_t world_id,
                                   float ox, float oy, float oz,
                                   float tx, float ty, float tz,
                                   float *out7, size_t out7_len);

/* Bodies (unboxed i53 handles, single-lookup validated nounwind fast paths) */
int64_t b3w_body_create(ferrits_ext world,
                        int32_t body_type,
                        float x, float y, float z,
                        float qx, float qy, float qz, float qw,
                        bool fixed_rotation,
                        float linear_damping,
                        float angular_damping,
                        float gravity_scale,
                        bool is_bullet);
void    b3w_body_destroy(int64_t body_id);
bool    b3w_body_is_valid(int64_t body_id);
bool    b3w_body_is_awake(int64_t body_id);
void    b3w_body_set_awake(int64_t body_id, bool awake);
float   b3w_body_get_mass(int64_t body_id);
float   b3w_body_get_x(int64_t body_id);
float   b3w_body_get_y(int64_t body_id);
float   b3w_body_get_z(int64_t body_id);
void    b3w_body_get_position(int64_t body_id, float *out3, size_t out3_len);
void    b3w_body_get_transform(int64_t body_id, float *out7, size_t out7_len);
void    b3w_body_set_transform(int64_t body_id,
                               float x, float y, float z,
                               float qx, float qy, float qz, float qw);
void    b3w_body_get_linear_velocity(int64_t body_id, float *out3, size_t out3_len);
void    b3w_body_set_linear_velocity(int64_t body_id, float vx, float vy, float vz);
void    b3w_body_get_angular_velocity(int64_t body_id, float *out3, size_t out3_len);
void    b3w_body_set_angular_velocity(int64_t body_id, float wx, float wy, float wz);
void    b3w_body_apply_force_to_center(int64_t body_id, float fx, float fy, float fz, bool wake);
void    b3w_body_apply_linear_impulse_to_center(int64_t body_id, float ix, float iy, float iz, bool wake);
void    b3w_body_apply_linear_impulse(int64_t body_id,
                                      float ix, float iy, float iz,
                                      float px, float py, float pz,
                                      bool wake);
void    b3w_body_apply_torque(int64_t body_id, float tx, float ty, float tz, bool wake);

/* Shapes */
int64_t b3w_shape_add_box(int64_t body_id,
                          float hx, float hy, float hz,
                          float density, float friction, float restitution,
                          bool is_sensor);
int64_t b3w_shape_add_sphere(int64_t body_id,
                             float cx, float cy, float cz, float radius,
                             float density, float friction, float restitution,
                             bool is_sensor);
int64_t b3w_shape_add_capsule(int64_t body_id,
                              float c1x, float c1y, float c1z,
                              float c2x, float c2y, float c2z,
                              float radius,
                              float density, float friction, float restitution,
                              bool is_sensor);
int64_t b3w_shape_add_convex_hull(int64_t body_id,
                                  const float *points_xyz, size_t points_xyz_len,
                                  int32_t max_vertices,
                                  float density, float friction, float restitution,
                                  bool is_sensor);
void    b3w_shape_destroy(int64_t shape_id, bool update_body_mass);

/* Joints */
int64_t b3w_joint_create_distance(ferrits_ext world,
                                  int64_t body_a, int64_t body_b,
                                  float ax, float ay, float az,
                                  float bx, float by, float bz,
                                  float length,
                                  bool enable_spring, float hertz, float damping_ratio,
                                  bool collide_connected);
int64_t b3w_joint_create_spherical(ferrits_ext world,
                                   int64_t body_a, int64_t body_b,
                                   float ax, float ay, float az,
                                   float bx, float by, float bz,
                                   bool enable_cone_limit, float cone_angle,
                                   bool collide_connected);
void    b3w_joint_destroy(int64_t joint_id, bool wake_attached);

/* Zero-copy batched readbacks */
int32_t b3w_read_positions(const double *body_ids, size_t body_ids_len,
                           float *out_xyz, size_t out_xyz_len);
int32_t b3w_read_transforms(const double *body_ids, size_t body_ids_len,
                            float *out_pq, size_t out_pq_len);

FERRITS_EXTERN_C_END

#endif /* FERRITS_BOX3D_ABI_H */
