/* box2d_abi.h — Compile-time ABI verification header for `@ferrits/box2d`.
 *
 * Included by both `c/shim.c` and `ferrits`'s `abi-headers` verifier so the C
 * definitions and `src/raw.d.ts` declarations are statically checked to match.
 *
 * Handle encoding: Box2D body/shape/joint IDs pack losslessly into a 53-bit
 * signed integer (`int64_t` / TS `i53`):
 *   bits  0..29: index1 (30 bits, >1B handles)
 *   bits 30..36: world0 (7 bits, B2_MAX_WORLDS = 128)
 *   bits 37..52: generation (16 bits)
 */
#ifndef FERRITS_BOX2D_ABI_H
#define FERRITS_BOX2D_ABI_H

#include <ferrits.h>

FERRITS_EXTERN_C_BEGIN

/* Diagnostics & version */
ferrits_str b2w_version(void);
int32_t    b2w_simd_width(void);
int32_t    b2w_alive_worlds(void);

/* World lifecycle & stepping */
ferrits_ext b2w_world_create(float gx, float gy, int32_t worker_count);
uint32_t   b2w_world_get_id(ferrits_ext world);
void       b2w_world_destroy(ferrits_ext world);
bool       b2w_world_is_valid(ferrits_ext world);
void       b2w_world_step(ferrits_ext world, float time_step, int32_t sub_step_count);
void       b2w_world_set_gravity(ferrits_ext world, float gx, float gy);
void       b2w_world_get_gravity(ferrits_ext world, float *out_xy, size_t out_xy_len);

/* Closest raycast (takes cached u32 world_id to skip handle unwrap):
 * returns packed i53 hit body id (0 if no hit); writes [px, py, nx, ny, fraction] to out5. */
int64_t b2w_world_cast_ray_closest(uint32_t world_id,
                                   float ox, float oy,
                                   float tx, float ty,
                                   float *out5, size_t out5_len);

/* Bodies (unboxed i53 handles, single-lookup validated nounwind fast paths) */
int64_t b2w_body_create(ferrits_ext world,
                        int32_t body_type,
                        float x, float y, float angle,
                        bool fixed_rotation,
                        float linear_damping,
                        float angular_damping,
                        float gravity_scale,
                        bool is_bullet);
void    b2w_body_destroy(int64_t body_id);
bool    b2w_body_is_valid(int64_t body_id);
bool    b2w_body_is_awake(int64_t body_id);
void    b2w_body_set_awake(int64_t body_id, bool awake);
float   b2w_body_get_mass(int64_t body_id);
float   b2w_body_get_x(int64_t body_id);
float   b2w_body_get_y(int64_t body_id);
float   b2w_body_get_angle(int64_t body_id);
void    b2w_body_get_position(int64_t body_id, float *out2, size_t out2_len);
void    b2w_body_get_transform(int64_t body_id, float *out3, size_t out3_len);
void    b2w_body_set_transform(int64_t body_id, float x, float y, float angle);
void    b2w_body_get_linear_velocity(int64_t body_id, float *out2, size_t out2_len);
void    b2w_body_set_linear_velocity(int64_t body_id, float vx, float vy);
float   b2w_body_get_angular_velocity(int64_t body_id);
void    b2w_body_set_angular_velocity(int64_t body_id, float omega);
void    b2w_body_apply_force_to_center(int64_t body_id, float fx, float fy, bool wake);
void    b2w_body_apply_linear_impulse_to_center(int64_t body_id, float ix, float iy, bool wake);
void    b2w_body_apply_linear_impulse(int64_t body_id, float ix, float iy, float px, float py, bool wake);
void    b2w_body_apply_torque(int64_t body_id, float torque, bool wake);

/* Shapes */
int64_t b2w_shape_add_box(int64_t body_id,
                          float hx, float hy,
                          float density, float friction, float restitution,
                          bool is_sensor);
int64_t b2w_shape_add_circle(int64_t body_id,
                             float cx, float cy, float radius,
                             float density, float friction, float restitution,
                             bool is_sensor);
int64_t b2w_shape_add_capsule(int64_t body_id,
                              float c1x, float c1y, float c2x, float c2y, float radius,
                              float density, float friction, float restitution,
                              bool is_sensor);
void    b2w_shape_destroy(int64_t shape_id, bool update_body_mass);

/* Joints */
int64_t b2w_joint_create_distance(ferrits_ext world,
                                  int64_t body_a, int64_t body_b,
                                  float ax, float ay, float bx, float by,
                                  float length,
                                  bool enable_spring, float hertz, float damping_ratio,
                                  bool collide_connected);
int64_t b2w_joint_create_revolute(ferrits_ext world,
                                  int64_t body_a, int64_t body_b,
                                  float ax, float ay, float bx, float by,
                                  bool enable_limit, float lower_angle, float upper_angle,
                                  bool enable_motor, float max_motor_torque, float motor_speed,
                                  bool collide_connected);
void    b2w_joint_destroy(int64_t joint_id);

/* Zero-copy batched readbacks */
int32_t b2w_read_positions(const double *body_ids, size_t body_ids_len,
                           float *out_xy, size_t out_xy_len);
int32_t b2w_read_transforms(const double *body_ids, size_t body_ids_len,
                            float *out_xya, size_t out_xya_len);

FERRITS_EXTERN_C_END

#endif /* FERRITS_BOX2D_ABI_H */
