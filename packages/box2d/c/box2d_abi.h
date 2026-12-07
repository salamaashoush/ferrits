/* box2d_abi.h — Compile-time ABI verification header for `@tsllvm/box2d`.
 *
 * Included by both `c/shim.c` and `tsllvm`'s `abi-headers` verifier so the C
 * definitions and `src/raw.d.ts` declarations are statically checked to match.
 */
#ifndef TSLLVM_BOX2D_ABI_H
#define TSLLVM_BOX2D_ABI_H

#include <tsllvm.h>

TSLLVM_EXTERN_C_BEGIN

/* Diagnostics & version */
tsllvm_str b2w_version(void);
int32_t    b2w_simd_width(void);
int32_t    b2w_alive_worlds(void);

/* World lifecycle & stepping */
tsllvm_ext b2w_world_create(float gx, float gy, int32_t worker_count);
void       b2w_world_destroy(tsllvm_ext world);
bool       b2w_world_is_valid(tsllvm_ext world);
void       b2w_world_step(tsllvm_ext world, float time_step, int32_t sub_step_count);
void       b2w_world_set_gravity(tsllvm_ext world, float gx, float gy);
void       b2w_world_get_gravity(tsllvm_ext world, float *out_xy, size_t out_xy_len);

/* Closest raycast: returns hit body id (0 if no hit); writes [px, py, nx, ny, fraction] to out5. */
uint64_t b2w_world_cast_ray_closest(tsllvm_ext world,
                                    float ox, float oy,
                                    float tx, float ty,
                                    float *out5, size_t out5_len);

/* Bodies */
uint64_t b2w_body_create(tsllvm_ext world,
                         int32_t body_type,
                         float x, float y, float angle,
                         bool fixed_rotation,
                         float linear_damping,
                         float angular_damping,
                         float gravity_scale,
                         bool is_bullet);
void     b2w_body_destroy(uint64_t body_id);
bool     b2w_body_is_valid(uint64_t body_id);
bool     b2w_body_is_awake(uint64_t body_id);
void     b2w_body_set_awake(uint64_t body_id, bool awake);
float    b2w_body_get_mass(uint64_t body_id);
float    b2w_body_get_x(uint64_t body_id);
float    b2w_body_get_y(uint64_t body_id);
float    b2w_body_get_angle(uint64_t body_id);
void     b2w_body_get_transform(uint64_t body_id, float *out3, size_t out3_len);
void     b2w_body_set_transform(uint64_t body_id, float x, float y, float angle);
void     b2w_body_get_linear_velocity(uint64_t body_id, float *out2, size_t out2_len);
void     b2w_body_set_linear_velocity(uint64_t body_id, float vx, float vy);
float    b2w_body_get_angular_velocity(uint64_t body_id);
void     b2w_body_set_angular_velocity(uint64_t body_id, float omega);
void     b2w_body_apply_force_to_center(uint64_t body_id, float fx, float fy, bool wake);
void     b2w_body_apply_linear_impulse_to_center(uint64_t body_id, float ix, float iy, bool wake);
void     b2w_body_apply_linear_impulse(uint64_t body_id, float ix, float iy, float px, float py, bool wake);
void     b2w_body_apply_torque(uint64_t body_id, float torque, bool wake);

/* Shapes */
uint64_t b2w_shape_add_box(uint64_t body_id,
                           float hx, float hy,
                           float density, float friction, float restitution,
                           bool is_sensor);
uint64_t b2w_shape_add_circle(uint64_t body_id,
                              float cx, float cy, float radius,
                              float density, float friction, float restitution,
                              bool is_sensor);
uint64_t b2w_shape_add_capsule(uint64_t body_id,
                               float c1x, float c1y, float c2x, float c2y, float radius,
                               float density, float friction, float restitution,
                               bool is_sensor);
void     b2w_shape_destroy(uint64_t shape_id, bool update_body_mass);

/* Joints */
uint64_t b2w_joint_create_distance(tsllvm_ext world,
                                   uint64_t body_a, uint64_t body_b,
                                   float ax, float ay, float bx, float by,
                                   float length,
                                   bool enable_spring, float hertz, float damping_ratio,
                                   bool collide_connected);
uint64_t b2w_joint_create_revolute(tsllvm_ext world,
                                   uint64_t body_a, uint64_t body_b,
                                   float ax, float ay, float bx, float by,
                                   bool enable_limit, float lower_angle, float upper_angle,
                                   bool enable_motor, float max_motor_torque, float motor_speed,
                                   bool collide_connected);
void     b2w_joint_destroy(uint64_t joint_id);

/* Zero-copy batched transform readback: writes [x, y, angle] per body id. */
int32_t  b2w_read_transforms(const uint64_t *body_ids, size_t body_ids_len,
                             float *out_xya, size_t out_xya_len);

TSLLVM_EXTERN_C_END

#endif /* TSLLVM_BOX2D_ABI_H */
